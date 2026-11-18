# 01 · 加密与线路协议审计（AP2 / Lyra / KCP / SafetyData / 身份）

> 审计对象：`miaird` 0.3.0（edition 2021、`rust-version = 1.83`、离线 vendor 171 crates）。只读审计：未改源码、未跑真机/服务器/网络、未执行 git（目录非 git 仓库）。
> 协议权威：`docs/02-airplay-protocol.md` §5/§6/§7、`docs/04-miplay-protocol.md` §4.4/§4.6/§6.7；本地逆向证据：`docs/drafts/30-local-evidence.md`、`docs/drafts/11-airplay-senders.md:151-154`、`docs/drafts/10-airplay-receivers.md:185`；工程事实：`.handoff/HANDOFF.md` §5。
> 结论先行：Rust 端「AP2」实为 **RAOP 风格 + 假 FairPlay 的私有兼容路径**（`audio.rs:789` 自述不支持真 Apple 设备）；Lyra/KCP 是**真机协议复刻**、功能可用但安全边界薄弱。两类路径目前都不具备可对外声明的加密保证。

## ① 现状摘要（代码可核实）

- **AP2 握手（`audio.rs:250-299`）**：X25519 + Ed25519 单向 pair-verify；step1=`[1,0,0,0]‖curve_pub‖ed_pub`，step2=`4×00‖AES-CTR(签名)`；`pv_key/iv = SHA512("Pair-Verify-AES-Key/IV"‖shared)[:16]`，CTR 从 `IV+4` 块起（`audio.rs:277-287`），与 `docs/drafts/30-local-evidence.md:91/111`（libraop）一致。
- **pair-verify 缺口**：响应必须 96B，但只取 `response[..32]` 作为对方 curve pub 后直接算 shared（`audio.rs:265-275`），**从不校验对端 Ed25519 签名、无 pair-setup(SRP)**；随后 `/fp-setup` 发两个固定常量并丢弃响应（`audio.rs:293-295`）。
- **AP2 控制面**：RTSP 全程明文（`audio.rs:150-226`）；请求头固定 `Active-Remote`/相对路径/头+body 单次 `write_all`（`audio.rs:128,159,170-173`）与 HANDOFF §5 事实一致；**不存在** ChaCha20-Poly1305 帧、HKDF Control-Key、双向 counter（`grep` 无 chacha/poly1305/pair-setup 实现）——因此「2B 长度+密文+16B tag、AAD/nonce/trailer」在当前代码中不存在，标准口径只能作为 ③3.1-B 的目标。
- **密码学原语（X25519/Ed25519）**：`x25519-dalek=2.0.1(static_secrets)`/`ed25519-dalek=2.1.1`，每会话 `thread_rng` 生成临时 StaticSecret/SigningKey（不持久化）、无 unsafe、常数时间实现（dalek/AES-GCM）；`StaticSecret`/`SigningKey` 的 zeroize 依赖 dalek 默认特性（构建产物待确认），但 `secret_bytes`/`ed_seed`/`shared_bytes` 栈副本未显式清零，且 shared 前缀进日志（S2-6）。
- **音频面**：`ANNOUNCE` SDP 为 L16/44100/2（`audio.rs:308-311`）；`SETUP#1` 固定 bplist（`ekey 72B`/`eiv 00..0f`/`et=0`，`audio.rs:41-44,314-315`）；`audio_key = SHA512(FairPlay派生常量‖shared)[:16]`（`audio.rs:316-320`）；`SETUP#2` 固定 `{spf:1024, ct:0, audioFormat:0, type:96}`（`audio.rs:45-47,321`）；`RECORD` 后音频走 UDP `[0x80,0x56]` + `AES-128-CBC`（固定 IV=EIV）+ L16 4096B/帧（`audio.rs:403-451`），control=7002/data=7003 硬编码（`audio.rs:76-77,331-332`），sync 包 PT=0xD4、seq=0（`audio.rs:453-470`）。
- **Lyra 传输**：KCP 帧 `[kind 0x04 u16BE 总长]`（`protocol.rs:203`）；KCP conv 与 `MPT_MAGIC` 耦合为 `0x12345678`（`server.rs:29,326`）；会话键 `(conv,ip,port)`，上限 32 条并按 last_activity 淘汰（`server.rs:337-355`）。
- **Lyra 密钥链**：P-256 ECDH + `HKDF-SHA256(SESSION_KEY_SALT, info=client_nonce‖server_nonce) → 32B`（`protocol.rs:50-53,386-405`）；AES-256-GCM 帧加密（随机 12B nonce，`protocol.rs:363-384`）；0x21 通道协商把 f4 的 32B 设为 `control_key`（`protocol.rs:881-892`）。
- **Lyra 日志**：每应用帧打印 hex（`server.rs:362`）、解密 inner/message hex（`protocol.rs:796-800`）、0x21 解密明文 hex（`protocol.rs:881-886`）、0x81 解密明文与含 `authKey` 的 JSON（`server.rs:474-478`）。
- **SafetyData（`miplay/safety.rs`）**：v1 头 9B（`>HBBBI`）+ AES-128-CBC 零填充 + CRC32/MPEG-2；出站 IV 恒 type-1（`safety.rs:4,237`），入站先 type-2 再回退 type-1（`safety.rs:234-241`）；解密失败**不会**当明文继续（`safety.rs:411-443` fail-closed）。
- **身份（`identity.rs`）**：`id_hash` 为进程内 3B 随机（`identity.rs:45-49,172`），**无任何 `/data` 身份/密钥持久化**；`/data` 只写 `settings.json`/`devices.json`、`lyra_probe.json` 探测文件、以及 capture WAV/TS（`media.rs:398-402,543-545`）。
- **KCP FFI（`lyra/kcp.rs`，9 处 unsafe 全在此）**：`KcpSession` 持 `*mut IkcpCb`、`unsafe impl Send`（`kcp.rs:52-66`）；`ikcp_create` 未判空（`kcp.rs:79-80`），C 侧 `ikcp_release` 断言非空（`vendor/kcp/ikcp.c:304`）；`epoch_ms` 用墙钟（`kcp.rs:146-151`）。
- **构建/依赖**：`cc` 编 `vendor/kcp/ikcp.c`（`build.rs`）；`vendor/crates` 无 chacha20poly1305/srp/kcp/kcp2；`Cargo.toml` 无 chacha20poly1305、`srp`。

## ② 问题清单

### S1（高：安全/兼容性阻断）

- **S1-1「AP2」名义与实际不符，UI 仍直标 ap2**
  证据：`audio.rs:34-49,250-299,314-333,403-451`；`web.rs:455-456`（mode 输出 `"ap2"`）；`audio.rs:789`（注释自述真机需 pair-setup+真 FairPlay，本桥不支持）；`docs/drafts/11-airplay-senders.md:151-154`。
  影响：仅能对特定第三方接收端（Airplay2OnWindows）工作；对 Apple 真机/RoP 不兼容，且用户界面与文档暗示「AP2 加密」造成错误预期。
  建议：短期改名并隔离为 `legacy-raop-quirk`（feature gate + UI 明示「实验性/非标准」）；中长期按 ③3.1 建标准 AP2 路径。
- **S1-2 AP2 控制通道无加密、无 pair-setup、不认证对端**
  证据：`audio.rs:150-226` 明文 RTSP；`audio.rs:265-275` 只算 shared 不验签；缺 SRP pair-setup 与 ChaCha/HKDF（`grep` 无实现）。
  影响：中间人可读改控制流；任何假接收端都能完成「握手」；与 Apple HAP 要求（`docs/02` §5.2-5.4）不符，是 S1-1 的根因。
  建议：真 AP2 路径用 `hap.rs`（SRP-6a 3072/SHA-512 + 双向签名校验）+ `control.rs`（ChaCha20-Poly1305 RTSP：2B LE len‖密文‖16B tag，AAD=长度前缀，双向 key/counter 独立，nonce=4×00‖u64 LE counter，按 `docs/02` §5.3）。
- **S1-3 Lyra 解密明文与 32B 控制通道密钥写入日志**
  证据：`protocol.rs:881-886`（hex 打印 decrypt 后 plain，其 f4 即控制通道密钥）、`:889-892`（保存密钥）、`server.rs:474-478`（打印含 `authKey` 的 JSON）、`protocol.rs:796-800`、`server.rs:362`。
  影响：日志（容器 stdout/落盘）即泄露会话控制密钥与认证材料，可离线解密/重放，等同凭据泄露。
  建议：删除明文/密钥 hex 日志；只打印长度与固定前缀；审计日志宏默认脱敏，`#[cfg(feature="log-secrets")]` 仅在开发构建开启；上线检查 `grep` 门槛（见 ④）。
- **S1-4 Lyra 控制通道用「全局候选密钥」盲试，未绑定来源 peer**
  证据：`server.rs:453-457`（遍历全部 `lyra_states` 的 `control_key`）、`protocol.rs:836-892`（0x21 帧同样跨 logicals/session 候选）。代码注释自承「多条物理连接不同 control_key，HashMap 顺序随机，逐个试」。
  影响：攻击者重放截获的 0x81 帧即可能命中他人密钥，服务端会以该密钥加密响应并回给攻击者地址；结合 S1-3 可完全冒充控制通道。
  建议：会话与密钥必须绑定 `(peer ip/port, conv, channel_id)`；0x81 只允许该 peer 已协商的 key；未知 peer 直接拒收并告警；增加 counter/replay 检查（协议是否支持待验证）。
- **S1-5 KCP FFI 内存安全契约脆弱（`*mut ikcpcb` + `unsafe impl Send` + 未判空）**
  证据：`kcp.rs:52-66`（unsafe Send，SAFETY 注释依赖「仅持锁调用」）、`:79-80`（create 未判空）、`:40-50`（output_cb 解引用 user 指针）、`vendor/kcp/ikcp.c:304`（release 断言非空）。
  影响：内存分配失败即 C `assert` abort（远端可诱发 DoS）；任何未来重构（把会话移出锁、async spawn）都会变成真实 UB；`Box::into_raw` 生命周期只靠注释约束。
  建议：`NonNull` + 判空 `Result`；把 KCP 收敛为单线程 actor（去掉 `unsafe impl Send`，跨线程只传消息）；补 `Drop`/中断测试；长期评估纯 Rust KCP（见 ③3.2）。

### S2（中：功能/稳健性/部署）

- **S2-1 身份不持久化**：`id_hash` 每进程随机且无 `/data/identity.json`（`identity.rs:45-49,172`）→ 重启后 mDNS/5355 的 idHash 可能变化（手机缓存校验影响待验证），配对身份不可维持。建议新增 0600 原子写身份文件。
- **S2-2 RTSP body 无上限分配**：`audio.rs:212` `vec![0u8; content_length]`，长度来自对端且无 cap → 恶意/异常接收端可致 OOM。建议 cap（如 1MB）并校验。
- **S2-3 RTSP 解析静默降级**：`audio.rs:201-208` 状态码/Content-Length 解析失败 `unwrap_or(0)` → 畸形响应当成功；建议解析失败即 `Err`。
- **S2-4 SETUP 响应被丢弃、端口硬编码**：`audio.rs:331-332,403-451` 不读响应 `dataPort/controlPort`，直接发 7002/7003 → 接收端自选端口时静默错发。建议解析 bplist 响应并校验端口。
- **S2-5 SETUP#2 模板与 `docs/02` §7.2 冲突**：常量 `{spf:1024, ct:0, audioFormat:0}`（`audio.rs:45-47`）而协议要求 realtime 为 `ct:2, audioFormat:0x40000, spf:352`、无 `shk`/latency 字段 → 只能匹配特定接收端。建议按能力生成 plist（Airplay2OnWindows 是否接受标准模板待验证）。
- **S2-6 pair-verify shared 前 8B 进日志**：`audio.rs:290` 打印 ECDH shared 前缀；升级真 AP2 后即泄露会话密钥材料。建议整行删除。
- **S2-7 KCP 时钟用墙钟**：`kcp.rs:146-151` `SystemTime` as u32，非单调 → NTP 跳变/回拨使 RTO、重传异常。建议 `OnceLock<Instant>` 单调基准。
- **S2-8 `lyra_states` 只增不删**：`server.rs:336,408,454` 仅 insert/entry，从无 remove → 每个新源端口新增 PeerState，长期内存增长/DoS。建议 TTL/LRU，与 `sessions` 淘汰联动。
- **S2-9 锁毒化静默停任务**：`server.rs:240,286` `Err(_) => return` → 一次 panic 后对应后台任务永久退出且无告警。建议 recover 重建状态 + 健康检查/日志。
- **S2-10 明文媒体落盘**：`media.rs:398-402` 无条件建 `/data/capture-*.wav`、`:543-545` 写 `ts_probe_raw.bin`/`ts_probe.bin`（原始/解密 TS）→ 隐私与磁盘风险。建议默认关闭、0600、容量上限、文档提示。
- **S2-11 SafetyData 协议固有弱认证（非实现缺陷）**：`auth_key = MD5(公开 IP/端口字符串)`（`safety.rs:78-88`）→ LAN 内可复算；CRC 覆盖密文而非明文（`safety.rs:147,167`）不提供密钥认证。建议文档/注释明确其为 obfuscation，不得作为安全边界；如需机密性用 Lyra 会话密钥。
- **S2-12 运行时探测文件可改协议行为**：`protocol.rs:608-621` 每次读 `/data/lyra_probe.json`，`server.rs:479`、`protocol.rs:896-901` 等开关（ctrl_mode/neg_mode/peer_id/…) → 本地任意可写者改变线上行为。建议仅 debug 构建启用、校验 0600、生产忽略。
- **S2-13 KCP conv 与 magic 耦合**：`server.rs:29,326` 用前 4B 同时判 magic 并当 conv → 无法支持多个 conv，任何含 magic 的 UDP 都被当 KCP。建议 magic 与 conv 解耦、conv 校验白名单/配置化。

### S3（低：代码质量/待验证）

- **S3-1 常量散落**：`audio.rs:34-77` 集中了协议/抓包常量，但无来源注释与集中 schema；`spf=1024` 与 `docs/02` §7.2 的 `spf=352` 语义混淆。建议移至 `consts.rs` 并附 §3.7 登记表。
- **S3-2 panic/unwrap 面**：全 src 88 处（`server.rs` 16、`audio.rs` 12、`safety.rs` 11…），无 `#![forbid(unsafe_code)]`。建议网络/协议层 `#![deny(clippy::unwrap_used)]`，全局 forbid unsafe 仅 kcp 模块豁免。
- **S3-3 可达性可疑的 unwrap/panic**：`safety.rs:440` `decoded.unwrap()`（逻辑上 chosen/decoded 同时 Some，安全但脆）、`:468` `panic!("unsupported SafetyAuth key representation")`。建议改 `unreachable!/Err` 并加测试。
- **S3-4 身份长度处理**：`identity.rs:69` `assert!(payload.len()==0x66)`；`:99-105` 名称/JSON 长度 `as u8` 静默截断、`:272` `from_str_radix(...).unwrap()`。建议 Result + 显式长度上限。
- **S3-5 死代码/占位**：`server.rs:505-512`（空 guard、`_unused_parse_helper`）、`:198` 恒空 dead 向量；`kcp.rs:112` 每次 poll 分配 64KB。建议清理并复用缓冲。
- **S3-6 sync 包格式疑点（待验证）**：`audio.rs:463` `[0x80,0xD4,0,0]` 即 seq=0，而 AP1 RAOP sync 规范要求 seq=7、约 1s/次（`docs/drafts/11-airplay-senders.md` §4.1 #7），当前 2s/次（`audio.rs:412`）。对该接收端是否容忍待真机验证。
- **S3-7 RTSP 读头无总超时**：逐字节读头、每字节 8s 超时且头 64KB 上限（`audio.rs:176-193`）→ 慢速发送可长期占用连接；建议加总 deadline。

## ③ 改进设计（兼容 rust 1.83 + 离线 vendor）

### 3.1 AP2 路线（三选一，建议 A+B 并行）

- **A（冻结现状）**：保留现有实现但隔离：`src/ap2/legacy.rs`、Cargo feature `legacy-fairplay`、日志告警「非标准 AP2」、UI 文案改为「兼容模式（实验）」；删除 shared 日志与硬编码兜底。
- **B（标准 AP2，长期）**：新建 `src/ap2/{hap.rs, control.rs, streams.rs, rtp.rs, alac.rs}`：HAP pair-setup（SRP-6a 3072/SHA-512, PIN 3939）→ pair-verify（双向签名校验）→ ChaCha20-Poly1305 加密 RTSP（2B LE 长度前缀 + 16B tag，双向独立 key/counter）→ GET /info → SETUP(session, eventPort+event channel) → SETUP(stream, `type:96, audioFormat:0x40000, ct:2, spf:352, shk 32B`) → RECORD → 加密 RTP（UDP；AAD=Timestamp‖SSRC，trailer=nonce8+tag16）。**FairPlay 不需要**：realtime 音频的 `shk` 与 ChaCha 均不依赖 FairPlay，FairPlay 仅影响 URL/DRM/镜像内容；B 明确「不支持 MFi/FairPlay 内容与镜像」，从而绕开无开源实现的问题。
- **C（回退）**：若 B 不立项，则对外只承诺 AP1/RAOP 兼容能力，删除「AP2」宣传与代码标记。

### 3.2 新增依赖与 vendor 成本

| 用途 | 建议 crate | 版本 | 新增 vendor 闭包（约） | 备注 |
|---|---|---|---|---|
| ChaCha20-Poly1305 | `chacha20poly1305` | 0.10.1 | chacha20 0.9 / poly1305 0.8 / universal-hash 0.5 / crypto-common / cpufeatures 等 ~6-8 个 | MSRV 1.60（rust 1.83 实测待验证）；已有 `aead`/`cipher`/`zeroize` |
| HAP SRP-6a 3072 | `srp` | 0.6.x | num-bigint / num-integer / num-traits 等 ~4-5 个 | 需确认 3072bit/SHA-512 组与 HAP 兼容（待验证）；可复用 pyatv 测试向量 |
| 纯 Rust KCP（可选） | `kcp2` | 0.x | ~1-3 个 | vendor 无现成；API 不兼容，需重写 `kcp.rs` 并与手机互操作回归；建议下一阶段 |
| 其它 | 无（错误类型手写枚举；fuzz 用自写生成器） | — | 0 | 避免新增 thiserror/anyhow/proptest（vendor 均无） |

落地方式：联网机 `cargo vendor --locked` → 追加 `vendor/crates/*` 与 `.cargo-checksum.json` → 离线 `cargo build --offline --locked` 验证；预计新增 ~10-14 个 crate、约 1-2MB，构建镜像 rust 1.83 不变。

### 3.3 Lyra / KCP 加固（不改线上协议）

- 密钥绑定：`control_key`/`session_key` 必须与 `(peer, conv, channel_id)` 关联；0x81 与 0x21 只查本会话候选，禁止全局盲试；未知来源记录并丢弃。
- 日志：新增 `redact!` 宏（长度/前 2B 前缀），S1-3 全部替换；日志级别生产默认 `info` 但不含 hex。
- 探测文件：`probe_config()` 仅 `cfg!(debug_assertions)` 时读取，文件权限检查 `0600`；生产硬编码 `None`。
- KCP：`NonNull` + create 失败返回 `Err`；把 `KcpSession` 收进单线程 actor（`mpsc` 命令 + 自有线程），删除 `unsafe impl Send`；`epoch_ms` 改 `OnceLock<Instant>` 单调；复用 64KB recv buffer。
- 状态：`sessions` 与 `lyra_states` 统一 TTL/LRU 清理；`sessions` 上限可配置。

### 3.4 SafetyData 定位

保持协议忠实实现（对手机兼容最重要），但：① 注释/文档改称「混淆层（obfuscation）」，禁止写「加密安全」；② challenge 由时间戳改 `OsRng`（若对端不校验，待验证）；③ 出站 IV=type-1 标注来源与失效风险（`docs/04` §4.6.1 明确矩阵未解、候选 `SafeForNetworkUse=false`）；④ 清理 `panic!` 与 `unwrap`。

### 3.5 身份与密钥落盘

新增 `/data/identity.json`（`0600`，tmp+rename 原子写）：`mac`、`id_hash`、`device_id`、可选长期握手密钥；启动缺失则生成并迁移；`zeroize::Zeroizing` 包装临时 secret（`secret_bytes`/`ed_seed`/`shared_bytes`）；删除所有密钥/共享密钥日志。`/data` 权限需在 iStoreOS 容器卷上确认（待部署验证）。

### 3.6 常量与错误处理

`src/consts.rs` 集中协议常量并附 §3.7 来源；错误改手写 `enum WireError`（无需新依赖）；协议/网络 handler 禁 `unwrap`；`#![forbid(unsafe_code)]` + `lyra::kcp` 模块 `#[allow(unsafe_code)]`；`#![deny(clippy::panic, clippy::unwrap_used)]` 于新增模块。

### 3.7 真机逆向/抓包自创事实登记表（代码与文档必须标注来源与失效风险）

| 事实 | 代码位置 | 来源 | 失效风险 |
|---|---|---|---|
| FairPlay 派生 key `6308…` | `audio.rs:48` | 抓包黄金向量 | 换固件/设备即失效 |
| `/fp-setup` 16B + KeyMsg 164B 常量 | `audio.rs:35-40,293-295` | 抓包重放（mode 3） | 设备相关，真机不可用 |
| `eiv = 00..0f` 固定 IV | `audio.rs:49` | 抓包 | 接收端实现相关 |
| pair-verify CTR 从 `IV+4` 块起 | `audio.rs:277-287` | libraop 兼容（`docs/drafts/30-local-evidence.md:91/111`） | 按接收端实现变化 |
| `Active-Remote` 常量、SSRC "MAP1"、端口 7002/7003 | `audio.rs:34,71,76-77` | 抓包默认值 | 非标准/不通用 |
| SETUP1/SETUP2 plist（`ct:0/audioFormat:0`） | `audio.rs:41-47,314-322` | 抓包 bplist，与 `docs/02` §7.2 冲突 | 仅特定接收端接受 |
| PES IV 按 `pes[7]` 标志推进 | `miplay/media.rs:6-7,110-139` | 真机逆向（FusionPlay） | 固件升级可能变化 |
| Lyra `SESSION_KEY_SALT`、conv=`0x12345678`、ptype=3/f1 回显 | `protocol.rs:50-53,623-687`；`server.rs:29,326` | 真机抓包 | 协议升级即失效 |
| SafetyData 出站 IV 恒 type-1（key 作 IV） | `safety.rs:4,237-241` | 真机 quirks，`docs/04` §4.6.1 未解 | 高风险，需真机矩阵复验 |

## ④ 测试与验收建议

- **黄金向量/单元**：ChaCha20-Poly1305（RFC 8439 §2.8.2）与 Apple 帧布局（AAD=ts‖ssrc、trailer=nonce8+tag16）；HKDF Control-Salt→Read/Write-Key；pair-verify 双向（含对端签名负例）；SETUP plist 生成/解析；加密 RTSP 帧长/ tag/ counter 递增与重放负例；SRP 向量取自 pyatv/HAP（待取）。
- **属性/确定性 fuzz（离线、不加依赖）**：自写 xorshift 生成器，10^5 轮喂 RTSP 头/body、SafetyData envelope、Lyra 帧、bplist 解析，`catch_unwind` 断言不 panic、不超分配；后续可另立 `fuzz/` 目录（需 vendor libfuzzer-sys，另计成本）。
- **集成（loopback 假接收端）**：测试内实现最小接收端，断言明文 RTSP 被拒（B 路线）、加密帧格式、event channel、SETUP 响应端口生效；Lyra 重放/跨 peer 用例必须失败（S1-4 回归）。
- **兼容矩阵**：现网 Airplay2OnWindows（A 路径必须保持可用）；shairport-sync/ownTone 作接收端验证 B 路径；Apple TV/HomePod 真机待用户提供（本审计未执行）。每项记录握手/加密/音频/断连。
- **验收门槛**：`cargo build --offline --locked`（rust 1.83）+ `cargo test` 全绿；`grep -rnE 'hex_(encode|preview)\(.*(key|plain|inner|shared)' src` 为空；S1-1/S1-2 未修复前，UI/文档不得出现「AP2 加密」字样；日志捕获测试断言无 16/32B 密钥 hex；KCP 创建失败/中断测试返回错误而非 abort。
- **基线**：现有 84 项测试（`.handoff/HANDOFF.md` §3）作为回归起点；新增用例需覆盖上述负例。

## ⑤ 需用户决策点

1. **AP2 路线**：A（冻结并明确标注兼容模式）/ B（新立标准 AP2 audio-only，不实现 FairPlay）/ C（退回 AP1）？建议 A 短期 + B 立项。
2. **新增 vendor 与工具链**：是否允许一次联网 `cargo vendor` 引入 ~10-14 crates（chacha20poly1305/srp）？rust 1.83 是否固定（决定 crate 版本上限）。
3. **Lyra 协议增强**：是否允许加 peer 绑定/重放防护/探测文件下线（可能影响手机/固件兼容，需真机回归）。
4. **KCP**：短期保留 C ikcp（按 3.3 加固）还是直接迁 `kcp2`（需 vendor + 重写 + 互操作测试）？
5. **密钥落盘**：是否接受新增 `/data/identity.json`（0600、原子写）及容器卷迁移方案？
6. **对外口径**：是否在 UI/README 明确「实验性兼容路径，不支持 MFi/FairPlay 真机与加密内容」？
7. **调试开关**：`lyra_probe.json` 是否仅 debug 构建保留（现场调试会失去动态开关）？
