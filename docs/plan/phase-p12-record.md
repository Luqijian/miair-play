---
title: "P12 阶段记录：标准 AP2 audio-only（D1=B）"
status: in-progress
updated: 2026-11-19
goal: goal-8354756f
---

# P12 阶段记录：标准 AP2 audio-only（D1=B）

> 本记录固化 P12 已完成部分，供后续轮次 / 交接无缝恢复。
> 设计稿：`docs/plan/p12-ap2-standard-design.md`（289 行）；
> 协议依据：`docs/02-airplay-protocol.md` §5.2/§5.3/§5.4/§6/§7；
> bplist golden：`docs/plan/p12-bplist-golden.txt`。

## 1. 当前状态（2026-11-19 23:05）

| 维度 | 状态 |
|---|---|
| 协议原语层 | ✅ 完成，9 模块 / 108 单测全绿（`cargo test --offline --features ap2_std --lib`） |
| feature 门控 | `ap2_std`，**默认关**；默认构建 60 单测全绿，不受影响 |
| 依赖 | 全部离线 vendored（chacha20poly1305 0.10.1 / chacha20 0.9.1 / poly1305 0.8.0 / srp 0.6.0 + num-*），无 OpenSSL / 网络依赖 |
| S0 验收环境（严格 AP2 接收端） | ✅ **PASS**：官方镜像 `mikebrady/shairport-sync:5.6.3`（内置 AirPlay2 + NQPTP），PTP timing + realtime ALAC type 96 控制面与 RTP 全通（pyatv 触发验证）；**前提 sender 必须发 `timingProtocol:"PTP"`** |
| 编排层（7 步串接） | ✅ 完成 `orchestrator.rs`（pair-setup→加密 RTSP→GET info→SETUP#1→event+RECORD→SETUP#2→UDP ALAC 推送 + pause/resume/volume/teardown）；mock e2e 测试中 |
| event channel 保活 / PTP 同步 | ⏳ event 通道已连（保活逻辑待接）；PTP 由接收端 NQPTP 提供，sender 只需声明 PTP |
| 真机端到端验证（我们的 ALAC sender） | ⏳ 待做：S0 已通，需把编排层接到运行入口后打 shairport 5.6.3 |
| 与 OutputCtrl 对接 / classic 式 `MIAIR_AP2_STD_NATIVE` 分支 | ❌ 未实现 |

**结论：P12 协议栈 + 编排层 + S0 验收环境均就绪，剩运行时对接与真机验证。**

## 2. 已完成模块（按提交顺序）

| 提交 | 模块 | 内容 | 单测 |
|---|---|---|---|
| `020140e` | vendor | S1 依赖：chacha20poly1305 / chacha20 / poly1305（zeroize 锁 1.8.1） | — |
| `158ee84` | `rtsp_crypto.rs` | S3 加密 RTSP 帧层：`[2B LE len][ct][16B tag]`、AAD=长度前缀、nonce=`4×0+u64_le(counter)`、HKDF-SHA512 Control/Events key、`KeyPair`、分片 ≤1024B | 9 |
| `780eff9` | `tlv8.rs` / `audio_aead.rs` | S2/S6 prep：TLV8 (>255B 分片/重组)、音频 AEAD（RTP `12B头‖ct‖16B tag‖8B nonce_tail`，AAD=Timestamp‖SSRC） | 7+7 |
| `eb1f6f7` | `hap.rs` | S2 HAP SRP 控制器（G_3072 + SHA-512、PIN 3939、`SrpServer` 本地成对验握手） | 4 |
| `2df1310` | Cargo.lock | num-bigint 直接依赖 | — |
| `8c0dd9d` | `plist.rs` | S4 bplist00 编解码：**pre-order 对象表**（与 plistlib 一致，根恒 obj0）+**偏移相对文件开头含 8B 头**；与 golden vector 逐字节一致 | 7 |
| `77224f5` | `sender.rs` | S5 协议核心：Phase 状态机、RTSP req/resp、GET /info、SETUP#1/#2 body、`EncryptedChannel`、`AudioStream::seal_alac` | 8 |
| `6f8b3ce` | `hap.rs` | shk 派生：`derive_audio_shk(S)=SHA-512(S)[0..32]`（**不经 HKDF**，与 `derive_session_key` 明确区分） | +1 |
| `935f0ce` | `hap.rs` | **修 bug**：`HapSetupResult.expected_m2` 之前是 client proof 占位；改为保存 `SrpClientVerifier` + `verify_m4()` 委托 `verify_server()`，新增真 M4 通过/错误 M4 拒绝测试 | +1 |
| `3b031fb` | `transport.rs` | S5 网络层：`EncryptedSession{connect/from_stream/send_request}`、帧边界读写、多帧响应重组（Content-Length）；mock TcpListener 加密帧交互 | 1 |
| `6f87c0c` | `pairing.rs` | S5 HAP transient pair-setup M1→M4 over HTTP/TLV8；mock accessory 真 SRP 握手 + 错误 PIN 拒绝 | 3 |
| `c8a483b` | `orchestrator.rs` | S5 七步编排：`establish()` 串起全部步骤 + `push_alac/pause/resume/set_volume/teardown` | — |
| `f49e21a` | `sender.rs`/`orchestrator.rs` | S0 校准：`timingProtocol` 可配置、**默认 PTP**（shairport 5.6.3 拒绝 Ntp→501） | — |

## 3. 关键协议事实（已核实 + 来源）

1. **音频 shk 派生链（A/B）**：HAP transient `S=g^(ab) mod N`（**384B**，3072-bit 模数），
   `shk = SHA-512(S)[0..32]`，**不经 HKDF**；pair-verify 路径 `shk=SessionKey[:32]`。
   `derive_session_key`（HKDF-SHA512, `"Pair-Setup-Encrypt-Salt"/"Pair-Setup-Encrypt-Info"`）
   是**配对消息 key**，与音频 shk 是两条不同的链（owntone `AIRPLAY_AUDIO_KEY_LEN=32`；
   airplay2-sender-cpp 7 步配方第 4 步；报告 02 §5.2）。
2. **SRP `srp` crate 语义**（`vendor/crates/srp/src/client.rs`）：
   `SrpClientVerifier{ m1, m2, key }`；`proof()`→m1(=HAP M3)，`verify_server(reply)`→校验 m2；
   `key()`=premaster secret S 经 `to_bytes_be()`（**可能左侧补零**）。
   注意 `compute_m2` 需 `GenericArray<Output<D>>`，直接重建复杂 → 用保存 verifier 委托方案。
3. **双向 key 方向语义**：Control-Write/Read 是**方向 key**，同一方向收发共享同一个 key
   （C→S 用 Write、S→C 用 Read），不是「一端 Write 加密、另一端 Read 解密」（S3 单测踩坑）。
4. **bplist00 布局**：对象表 **pre-order**（先占位再递归 intern），偏移**相对文件开头含 8B 头**
   （非相对 body）；与 Python `plistlib.dumps(fmt=FMT_BINARY, sort_keys=False)` 逐字节一致。
   Golden：`get_info` 70B / `setup_session` 343B / `setup_stream` 183B / `set_volume` 62B。
5. **Phase 合法转换**（设计稿 §3.6）：`Info→SetupSession→EventReady→Recorded→SetupStream→Streaming`，
   `Streaming↔Flushed`，`Streaming/Flushed→Torndown`。顺序错 → RECORD 500 / FLUSH 455。
6. **RECORD 顺序待定**：owntone 序 `session SETUP→RECORD→SETUP(stream)`，
   pyatv 相反（见 `docs/drafts/11-airplay-senders.md`）；接收端宽容度未验证，须 S0 抓包定案。

## 4. S0 验收门结论（PASS，含关键校准）

- **网络**：服务器 `--network host` 下 DNS 正常（bridge 下 `--dns 114/223.5.5.5` 全失败）；
  宿主 `/etc/resolv.conf` nameserver=127.0.0.1。5353 用 host 网络 + 容器自带 avahi
  （`ENABLE_AVAHI=1`）共存（多个 avahi 实例 SO_REUSEPORT 无报错）。
- **镜像路线**：放弃源码编译（apt 源仅 3.3.8 = AirPlay1），
  直接 pull `mikebrady/shairport-sync:5.6.3`，`-V` 输出
  `5.6.3-dirty-AirPlay2-smi11-OpenSSL-Avahi-...-stdout-pipe-soxr`，确认内置 AP2，
  镜像自带 nqptp + avahi + dbus + run.sh。容器 `sp-ap2b` Up，TCP 7000 LISTEN、
  UDP 319/320 由 nqptp 绑定，`avahi-browse` 见 `P12S0Recv._raop._tcp`。
- **用户指示（m03548）**：容器体积限制取消、上层容器可换，优先保功能。

### S0 关键校准（直接决定发送端实现）

1. **`timingProtocol` 必须是 `"PTP"`**（提交 `f49e21a` 已默认改 PTP）：
   NTP 路径在 shairport 5.6.3 上硬性失败——
   `rtsp.c:2658 ntp stream handling is not implemented!` → SETUP 501，无 RECORD/RTP。
   pyatv 0.18 硬编码 `"timingProtocol":"NTP"`（`pyatv/protocols/raop/protocols/airplayv2.py:61`），
   无公开 PTP 开关；运行时改写为 PTP 后 `stream_file()` 成功。
2. **PTP 无需 `timingPeerInfo`**：接收端日志 `rtsp.c:2653 SETUP: PTP setup -- no timingPeerInfo plist.`
   （不再 501）。报告 02 §6.3「PTP 时 timingPeerInfo/timingPeerList 必填」的口径
   对 shairport 5.6.3 不成立（C 级校准，仅对该接收端；Apple 设备仍可能要求）。
   → 当前 `setup_session_body_timing` 不臆造 timingPeerInfo 是正确的。
3. **realtime ALAC type 96 全通**：改写 PTP 后第二个 SETUP 收到
   `"type":96,"ct":1,"sr":44100,"spf":352` 的 stream，RTP 包持续到达（1408B/包），
   直到 `TEARDOWN (AP2 PTP)`。
4. **pyatv 的解码错误是发送端限制，非接收端问题**：
   `player.c:1358 error -1094995529 during decoding` 因 pyatv SETUP 声明 ALAC
   却发裸 PCM（`airplayv2.py:134 "ct":1`），接收端按 ALAC 解码自然失败。
   我们的 sender 用 `AudioStream::seal_alac` 发真 ALAC 帧，不受此限——但需真机验证。

环境文档：`docs/plan/p12-s0-environment.md`（p12-s0-env 产出）。

## 5. 下一步（按优先级）

1. **编排层 mock e2e**：子代理 `p12-orch-test` 正在写 `miaird/tests/ap2_orchestrator_e2e.rs`
   （mock accessory 完整 7 步 + UDP RTP 包校验），回收并提交。
2. **OutputCtrl 运行时对接**：仿 classic 的 `MIAIR_CLASSIC_NATIVE` 分支，
   加 `MIAIR_AP2_STD_NATIVE=1` → `run_native_ap2_std(host, port, pcm_rx, ctl)`；
   48k PCM→44.1k（复用 `Resampler`）+ 未压缩 ALAC 帧（复用 `raop.rs::alac_uncompressed_frame`，
   1408B PCM→1412B ALAC）+ `OrchestratedSession::push_alac`；音量/暂停/恢复/停止走 OutputCtrl。
3. **真机门禁**（S0 已通）：手机投送 → 标准 AP2 会话 → shairport 5.6.3 出声/音量/暂停/进度/封面；
   `shairport-sync -o stdout` 的 PCM 增长 + 日志核对 `PTP setup` / `type:96` / 无解码错误。
4. **event channel 保活**：解密接收端 `POST /command`(updateInfo) 并回 200（否则 25–30s 拆会话）；
   events key = HKDF over pair-verify secret 且收发交换（报告 02 §6.4，B）。
5. **D10 镜像 tag + 阶段门禁记录**：按 P8–P11 惯例写 `docs/plan/calibration.md` 补测表 + 真机验收。

## 6. 回滚

`ap2_std` feature 默认关 → 现网 `run_ap2_output`（私有兼容路径）完全不受影响；
删除 `miaird/src/audio/ap2_std/` 并从 `audio/mod.rs` 去掉 `pub mod ap2_std;` 即可整体回退。

## 部署坑（本轮新增）

1. **`.gitignore` 的 `data/` 会吃掉 vendored crate 的 `tests/data/`**，导致 `cargo vendor` 校验
   checksum 失败（`failed to calculate checksum of: .../chacha20poly1305/tests/data/*.blb`），
   Docker 构建在 Step 9 中断。修复：改为根锚定 `/data/`（提交 c1e262b）。
2. **`docker build --chmod=...` 需要 BuildKit**，而服务器 Docker 27.3.1 **没有 buildx 组件**
   （`docker: 'buildx' is not a docker command`），`DOCKER_BUILDKIT=1` 直接报错。
   解法：用 `docker compose build`（compose v2 自带内置 buildkit）。
3. **`docker compose build` 不会把 shell 环境变量当 build arg 传**——必须写
   compose override 的 `build.args` 或 `--build-arg`（`docker build` 路径才有）。因此首次
   "带 ap2_std" 的镜像其实没带 feature，运行时日志暴露
   `ap2std:// 目标需要 ap2_std feature（当前构建未启用）`。
4. 实例端口冲突会静默失败：`MiPlay TCP 启动失败` 是 `TcpListener::bind((address, 8899))` 失败
   （主容器 miaird 已占 .250/.251/.253:8899）。换空闲别名（.254）即可。

### S0/真机门禁第一次失败：470 Connection Authorization Required

真机（<test-phone> → P12Test ap2std://192.168.50.<n>:7000 = shairport-sync 5.6.3）：
`[step2] pair-setup 失败: pair-setup 非 200: "RTSP/1.0 470 Connection Authorization Required"`。

根因（对照 pyatv 客户端 `protocols/airplay/auth/hap_transient.py` 与 `auth/hap_tlv8.py`）：
1. **TLV8 tag 常量写错**：HAP 标准 `State=0x06`、`Error=0x07`，本项目错用 `0x08`/`0x09`
   （`docs/02-airplay-protocol.md` 表格里也照抄了错误值，需一并更正）。
2. **M1 缺 `Flags=0x13 = 0x10`（TransientPairing）**——接收端据此判定允许 transient。
3. **缺 `POST /pair-pin-start` 前置**（pyatv 在 M1 前必发）。
4. **请求头缺 `User-Agent: AirPlay/320.20` 与 `X-Apple-HKP: 4`**。

修复后 `ap2_std` 108 passed、E2E 2 passed（E2E mock 同步改为 tag 0x06 并消费 pin-start）。

## 真机门禁终局（2026-11-26，全部通过）

第二轮真机失败：`pair-setup M4 返回错误 code=0x02`（HAP Authentication failed）。
对照 srptools/pyatv 源码定位 SRP 三处不符（mock 双端自洽掩盖了问题）：

1. **M1 proof**：vendored srp crate 用 `H(A|B|K)`（注释自承不合规范）；
   标准应为 `H( H(N)^H(g) | H(U) | salt | A | B | K )`。
2. **u**：`H(A||B)` 无 padding；标准为 `H(PAD384(A)||PAD384(B))`。
3. **K**：直接用 premaster S；标准为 `K = SHA-512(S)`（64B 摘要）。

⭐ 第四处（Python 数值验证才发现的）：**M1 的 `H(U)` 是 `H(username)` 即 `SHA-512(b"Pair-Setup")`，
不是标准 SRP 的 `H(user ":" password)`** —— srptools/pyatv（即真机接收端）如此实现。
新增 `srp6a.rs` 全自实现（golden vector 由 `docs/plan/_gen_srp_golden.py` 锁定），
`Pairing.encryption_key` 改为 K(64B)，控制通道 HKDF salt=`Control-Salt`、IKM=K；
`shk` = HKDF(`Events-Salt`, K)[0..32]。提交 acba7e6。

### 无声根因：缺 PTP 时钟与缺 `sr`

SRP 修复后链路全通（pair-setup→GET info→SETUP→RECORD→ALAC/元数据/封面）但 sp-ap2b 不出声：
- SETUP body 缺 `sr:44100` → shairport 警告 "No sample rate (sr) property found in setup" 且 player 不跑。已补。
- **nqptp SMI `/dev/shm/nqptp-P12S0Recv` 全零 → 网络无 PTP 时钟 → AP2 拒绝播放**。
  AP2 发送端须当 PTP master（Announce+两步 Sync/Follow_Up）。服务器无法装 python/ptp4l，
  于是实现 `ptp.rs`：`PtpMaster` 后台线程，bind 319/320 失败（nqptp 占用）时回退
  Linux raw socket（IP_HDRINCL，同机场景必须）。nqptp 主循环只处理
  `sender_port == receiver_port` 的单播包且按源 IP 匹配时钟表 → 时钟 IP 必须 =
  RTSP 连接源 IP（192.168.50.<n>）。SETUP 后启动，TEARDOWN 后停止。

### 门禁结果（真机 <test-phone> → P12Test → shairport-sync 5.6.3）

- pair-setup（SRP transient）→ GET /info（initialVolume -24 生效）→ SETUP×2 → RECORD → 200
- `Connection 2: synced by first packet`；audio block 5s 窗口 658→678（44.1kHz 满速持续）
- nqptp SMI：version=0x0b、master_clock_id=9a6944415032fe01、local_time/offset 持续更新
- 暂停：MiPlay Pause → FLUSH → 恢复：`MiPlay Resume → 标准 AP2 恢复` → audio block 立即恢复
- 音量：SET_PARAMETER volume 被接收端解析应用（`Airplay Volume for connection 2 is -24.0`）
- 进度：`MH Progress String set to: "0/184589/252000"`；元数据/封面（26696B）成功
- 已知非致命：`mArt base64 解码失败: Invalid symbol 10, offset 76`（封面另有 AP2 通道，成功）

### 手机投送操作备忘（1080x2340）

`cmd statusbar expand-settings` → 投送图标 tap(456,680) → **设备列表行位置每次不同，
必须先 screencap 定位再 tap**（P12Test 滚动后 y≈1665 有效）。切换目标前先点「本机」可强制重建会话。

### P13 前置事实（nqptp/shairport 源码结论）

- shairport 控制 nqptp 用 `T <ip>`（多时钟空格分隔，"take the first ip and make it the master"）、
  `B`=play/`E`=stop；SMI 每客户端一份（`/dev/shm/nqptp-<name>`）。
- nqptp 每客户端独立时钟表：同一发送端可被多个 SMI 监视 → 多设备同步的时钟基座已具备。
