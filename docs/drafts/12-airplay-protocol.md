# 12 · AirPlay 1（RAOP）与 AirPlay 2 协议机制调研
> 草稿 v1 · ap-proto · 2026-11-18 · 面向 MiAirPlay「MiPlay（小米妙播）⇄ AirPlay 双向桥接」
> 关系：本文是协议线级主文档，供 10（接收端实现）、11（发送端实现）、20（MiPlay 实现）、30（本地证据）章引用；术语与 00-lead-ap1-notes.md / 00-lead-ap2-notes.md 对齐。
> 证据标记：**A** = 源码/官方文档直接证实（可复现的代码行或报文）；**B** = ≥2 个独立来源一致；**C** = 单一社区来源/逆向推断；**D** = 未知/未找到公开资料（附检索词）。
> 主要一手来源：openairplay 社区规格（2019，ATV 5.0/iOS 5.1 时代）、Emanuele Cozzi《AirPlay 2 Internals》（iOS 13–14 时代）、`metaneutrons/shairplay-rust`、`mikebrady/shairport-sync`、`antimof/UxPlay`、`openairplay/airplay2-receiver`、`FDH2/airplay-internal`。
## 0. 关键结论（TL;DR）
1. **发现层是「双服务 + 单端口」**：现代设备同时发布 `_airplay._tcp` 与 `_raop._tcp`，两者通常指向**同一个 TCP 端口（7000）**；`_raop._tcp` 实例名必须是 `MAC@显示名`（MAC 去冒号大写 12 hex），否则 Apple 发送端永远发现不了。[FDH2 discovery](https://github.com/FDH2/airplay-internal/blob/main/src/discovery.md)（A）、[shairplay-rust mdns.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/net/mdns.rs)（A）
2. **AP1 是「可选三层加密」**：RAOP 的 `et=0/1/3/4/5` 分别对应无加密、RSA（AirPort Express）、FairPlay、MFi-SAP、FairPlay SAP v2.5；RSA 路径用 `Apple-Challenge`/`Apple-Response` 挑战应答 + `rsaaeskey`/`aesiv` 协商 16B AES key，音频包 **AES-128-CBC、IV 固定取 SDP 的 `aesiv`、逐包重置、12B RTP 头不加密**。[UxPlay raop_buffer.c](https://github.com/antimof/UxPlay/blob/master/lib/raop_buffer.c)（A）、[openairplay spec audio](https://openairplay.github.io/airplay-spec/print.html)（B）
3. **AP2 的控制面是「HAP 配对 + ChaCha20-Poly1305 加密 RTSP」**：`/pair-setup`（SRP-3072/SHA-512，PIN 3939 或持久配对）+ `/pair-verify`（X25519+Ed25519）得到 32B 共享密钥，之后每个 RTSP 帧为 `uint16(len)‖密文‖16B tag`，nonce=4B 零+8B 计数器；音频另由 SETUP 的 `shk`（=配对密钥前 32B）做 AEAD。[shairport-sync pair_ap](https://github.com/mikebrady/shairport-sync/tree/master/pair_ap)（A）、[airplay2-sender-cpp README](https://github.com/akustikrausch/airplay2-sender-cpp)（B）
4. **AP2 的媒体面是「RTP + 分类型通道」**：实时音频 `type=96`（UDP，RTP 头 12B + 密文 + 16B Poly1305 tag + 8B nonce tail），缓冲音频 `type=103`（TCP，每包 2B 大端长度前缀），屏幕 `type=110`（TCP，128B 头 + NAL 4B 长度前缀 + 连续 AES-128-CTR 密钥流），HLS 视频 `type=120` 走 `POST /play` 的 `Content-Location: *.m3u8`。[shairplay-rust audio_pipeline.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/raop/audio_pipeline.rs)、[video_stream.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/raop/video_stream.rs)、[FDH2 media_cast](https://github.com/FDH2/airplay-internal/blob/main/src/media_cast.md)（A）
5. **多房间同步在 AP2 靠 PTP、在 AP1 没有标准实现**：AP2 用 UDP 319/320 的 PTP（Sync/Follow_Up/Announce），接收端通常作为 grandmaster 被发送端单向取样（HomePod 不回 Delay_Req），组内设备用 `gid/pgid/gcgl/igl`（mDNS）与 SETUP 的 `groupUUID/groupContainsGroupLeader/isMultiSelectAirPlay`、SETPEERS 维护成员；AP1 无编组协议，多扬声器靠 iTunes 对每台设备各建一条 RTSP 会话并用 NTP 时间戳对齐。[nqptp](https://github.com/mikebrady/nqptp)（A）、[hex airplay README](https://hex.pm/packages/airplay/0.6.0/files/README.md)（B）、[openairplay spec](https://openairplay.github.io/airplay-spec/print.html)（B）
## 1. 发现层（mDNS/Bonjour DNS-SD）
### 1.1 服务类型与端口
| 服务类型 | 默认端口 | 出现阶段 | 作用 | 证据 |
|---|---|---|---|---|
| `_airplay._tcp` | 7000/TCP（TXT 可指定其他端口） | AP1 后期 + AP2 主入口 | AirPlay 视频/音频/镜像的统一 HTTP/RTSP 入口，TXT 携带完整能力 | （A）[spec](https://openairplay.github.io/airplay-spec/print.html) |
| `_raop._tcp` | 7000 或 49152/TCP（各实现不同） | AP1 音频 | RAOP 音频服务，TXT 携带音频编码/加密/元数据能力 | （A）spec + FDH2 |
| `_airplay-p2p._tcp` | 动态 | AP2 直连/点对点 | 不要求同一局域网的 AirPlay 2 直连场景 | （C）00-lead-ap2 笔记（ecc 镜像），待实测 |
| `_device-info._tcp` | — | 设备信息 | TXT `model=<型号标识>`，如 Apple TV 4K = `J105aAP` | （B）[pyatv#533](https://github.com/postlund/pyatv/issues/533) |
| `_dacp._tcp` | 3689/TCP | AP1 遥控 | 发送端注册 DACP 服务（服务名 `iTunes_Ctrl_$DACP-ID`），接收端据此反向回调 | （B）spec + [MA airplay README](https://github.com/music-assistant/server/blob/main/music_assistant/providers/airplay/README.md) |
| `_mrp._tcp` / `_companion-link._tcp` | 动态 | AP2 控制面 | MediaRemote/Companion 控制，**不属于 AirPlay 媒体面** | （B）pyatv/MA 文档 |

要点：

- **同端口双发布**：FDH2 明确「必须发布两个服务，但由同一 HTTP/RTSP 服务端口提供」；`_raop._tcp` 服务名必须为 `"<MAC>@<airplay 服务名>"`，例：airplay 名 `my-aprecv` → raop 名 `1A2B3C4D5E6F@my-aprecv`。[FDH2 discovery](https://github.com/FDH2/airplay-internal/blob/main/src/discovery.md)（A）
- 老规格示例中 `_airplay._tcp` = 7000、`_raop._tcp` = 49152；实际设备以 TXT/记录为准，端口由 SRV 记录给出。[spec](https://openairplay.github.io/airplay-spec/print.html)（A）
- 发送端会把 `_airplay._tcp` 与 `_raop._tcp` 的 TXT **叠加**读取：`_airplay` 给全量信息，`_raop` 给音频专用项（`cn/et/md/sr/ss`）。[B] ecc 镜像（00-lead-ap2 笔记）
### 1.2 `_airplay._tcp` TXT 键
| TXT 键 | 含义 | 示例 | 证据 |
|---|---|---|---|
| `deviceid` | 设备 ID，通常 MAC | `58:55:CA:1A:E2:88` | A |
| `features` | 64 位能力位图，**低 32 位在前**，逗号分隔 | `0x39f7`；`0x445F8A00,0x1C340`；`0x4A7FCA00,0x3C354BD0` | A |
| `model` | 型号字符串 | `AppleTV2,1` / `AudioAccessory5,1` / `One` | A |
| `pk` | 公钥 hex：AP1 为 RSA 公钥（用于验 `Apple-Response` 签名），AP2 为 32B Ed25519 配对公钥；`bit32` 置位时不要当 FairPlay key 用 | `99FD…FE63` | A/B |
| `pi` | CoreUtils AirPlay 配对身份（UUID，兼作 group UUID） | `b08f5a79-…` | A/B |
| `psi` | CoreUtils System 配对身份 UUID | — | B |
| `srcvers` | AirPlay 版本（决定很多派生能力阈值） | `130.14` / `220.68` / `366.0` | A |
| `flags` | 20 位系统状态位（见 §5.3） | `0x10644` / `0x30e44` / `0x4` | A |
| `vv` | Vodka（AirPlay2）版本 | `2` | A |
| `sf` | RAOP 侧状态位（与 `flags` 同义，出现在 `_raop`） | `0x4` | A |
| `am` | `_raop` 侧型号 | `AppleTV2,1` | A |
| `ft` | `_raop` 侧 features（64 位，低/高顺序同 `features`） | `0x527FFFF7` | A/B |
| `vs` | `_raop` 侧 AirPlay 版本 | `220.68` | A |
| `serialNumber` | 序列号 | — | B |
| `gid` | 组 UUID（多房间） | `712F0759-…` | A/B |
| `ov` | OS 版本 | `15.6` | B |
| `acl` | 访问控制级别（int64） | `0` | B |
| `btaddr` | 蓝牙地址 | `00:00:00:00:00:00` | B |
| `fv` | 固件版本 | `77.40.00` / `p20.53.3-71050` | A |
| `osvers` | 系统版本 | `15.6` | B |
| `manufacturer` | 厂商 | `Apple` / `Sonos` | B |
| `protovers` | 协议版本 | `1.1` | A |
| `pw` | 是否需要密码 | `false` | B |
| `gpn` / `hgid` / `hmid` / `igl` / `gcgl` / `pgid` / `pgcgl` / `tsid` / `rsf` | 组名/家庭组/家庭 ID/是否 leader/组内含 leader/父组/父组含 leader/TightSync UUID/required sender features | — | A/B（spec 有表，实机不常全带） |
| `hkid` | HomeKit 家庭 UUID | — | C |
| `rhd` / `provides` / `cl` / `bt` | **未在已核实来源中出现** | — | D（检索词：`"_airplay._tcp" rhd`、`"provides" airplay TXT`、`AirPlaySender.framework _airplay._tcp`） |
### 1.3 `_raop._tcp` TXT 键
| TXT 键 | 含义 | 示例/取值 | 证据 |
|---|---|---|---|
| `txtvers` | TXT 版本 | `1` | A |
| `ch` | 声道数 | `2` | A |
| `cn` | 支持的压缩类型列表 | `0,1,2,3`：0=PCM、1=ALAC、2=AAC、3=AAC-ELD | A |
| `et` | 支持的加密/认证类型 | `0`=无、`1`=RSA、`3`=FairPlay、`4`=MFi-SAP、`5`=FairPlay SAP v2.5 | A |
| `md` | 元数据类型 | `0,1,2`：0→bit17 文本、1→bit15 封面、2→bit16 进度；bit50=bplist | A/B |
| `da` | 是否需要 HTTP Digest 认证（可带密码） | `true` | B |
| `pw` | 是否需要密码 | `false` | A |
| `sr` | 采样率 | `44100` | A |
| `ss` | 位深 | `16` | A |
| `tp` | 传输类型 | `UDP` / `TCP,UDP` | A |
| `vn` | AirTunes 协议版本 | `65537`（=0x10001） | A |
| `vs` | AirPlay 版本 | `130.14` / `220.68` | A |
| `am` | 型号 | `AppleTV2,1` | A |
| `sf` | 状态位（低） | `0x4` / `0x18644` | A |
| `ft` | features（64 位） | `0x527FFFF7` | A/B |
| `fv` / `ov` / `pk` / `vv` | 固件/OS/公钥/Vodka 版本 | — | A/B |
### 1.4 features 编码与区分 AP1/AP2
`features` 是 **64 位无符号位图**，在 mDNS 中以「低 32 位 hex, 高 32 位 hex」形式给出（第二段可省略）：

- `0x1111111122222222` → `features=0x22222222,0x11111111`
- 多房间最小集 = bit9+11+30+40+41+51 = `0x8030040000a00` → `features=0x40000a00,0x80300`
- Sonos One 实测 `0x445F8A00,0x1C340` → `0x1C340445F8A00`

判定流程（发送端视角，综合 ecc/shairplay-rust/spec）：

| 判据 | 取值 | 结论 | 证据 |
|---|---|---|---|
| `features` bit 38/43/46/48（任一） | 置位 | 支持 CoreUtils/HK 配对，走 `/pair-setup`+`/pair-verify`（AP2） | A eq. `SupportsTransientPairing=38\|43` |
| `features` bit 40（且 `srcvers>=354.54.6`） | 置位 | 支持 buffered audio（AP2 `type=103`） | A |
| `features` bit 41（且 `srcvers>=366`） | 置位 | 支持 PTP（AP2 多房间） | A |
| `flags` bit 9 / bit 10 | 0x200 / 0x400 | 需要一次性配对 / 已做 HK 访问控制配置 | A/B |
| `features` bit 19/20（AudioFormats 1/3） | 置位 | 具备 AP2 音频格式能力（AP2 必需） | A（spec） |
| `et` 含 4 或 5 | — | MFi-SAP / FairPlay SAPv2.5，按 `auth-setup`/`fp-setup` 处理 | A |
| `_raop` 的 `sf` 非 `0x4` | — | 设备处于配对/组状态，非纯 AP1 | B |
| 设备同时有 `_airplay` 与 `_raop`，且 `_airplay.features` bit 40/41 置位 | — | 优先走 AP2（原生） | B [MA airplay README](https://github.com/music-assistant/server/blob/main/music_assistant/providers/airplay/README.md) |

**第三方的经典坑**：UxPlay 早期用的 `features=0x527FFEE6`（bit27=SupportsLegacyPairing 置位）会让 iPhone **跳过 pair-setup/verify，直接发送 SETUP 里的 72B `ekey`**；若 bit27 置位但设备没实现 `/pair-setup`，发送端会反复尝试配对导致「连接卡住」。shairplay-rust 明确注释 bit27 必须 OFF，否则 ECDH hash 会破坏 FairPlay key。[shairplay-rust features.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/net/features.rs)（A）、[AP2-STATUS.md](https://github.com/metaneutrons/shairplay-rust/blob/main/AP2-STATUS.md)（B）
### 1.5 `_airplay._tcp` 子类型与设备族
社区规格给出的子类型（按 TXT/model 推断，**C**）：

| 子类型 | 判定 | 证据 |
|---|---|---|
| `AppleTV` | `model` 前缀 `AppleTV` | C（spec） |
| `HomePod` | `model` 前缀 `AudioAccessory` | C（spec） |
| `ThirdPartySpeaker` | `HasUnifiedAdvertiserInfo`(bit30) 或 `SupportsUnifiedPairSetupAndMFi`(bit51) 置位 | C（spec） |
| `Unknown` | 其他 | C（spec） |
| 可被反向遥控 | `SupportsBufferedAudio`(bit40) 且 `PINRequired`(flags bit3) 未置位 | B（spec + MA 文档） |
### 1.6 实践要点（做桥接时最容易踩）
1. 广播 `_airplay._tcp` 时，**实例名与 `deviceid` 要自洽**，建议 `APS[AA:BB:CC:DD:EE:FF]` 类命名；`_raop._tcp` 实例名严格 `MAC@name`。[FDH2](https://github.com/FDH2/airplay-internal/blob/main/src/discovery.md)（A）
2. TXT 受 DNS-SD 限制（255B/项），`features`/`pk`/组字段会撑大记录；端口由 SRV 记录给出，不要硬编码 7000；同机多实例必须区分实例名，且 PTP 319/320 只能被一个进程独占（见 §7）。[nqptp](https://github.com/mikebrady/nqptp)（A）
4. 会话期间 `flags`/`gid`/`igl`/`gcgl` 会动态变化（如接收中 `flags` 变 `0x30e44`、`igl=0`），桥接需在状态变化时**重新发布** TXT。[spec state changes](https://openairplay.github.io/airplay-spec/print.html)（B）
## 2. 加密与认证
### 2.1 三层模型总览
| 层 | AP1（RAOP） | AP2 | 作用范围 | 证据 |
|---|---|---|---|---|
| L1 传输/控制 | RTSP 明文（可选 HTTP Digest） | HAP 配对后 ChaCha20-Poly1305 加密 RTSP | 整个控制连接 | A |
| L2 媒体密钥协商 | RSA-OAEP（et=1）/ FairPlay（et=3）/ MFi-SAP（et=4）/ FairPlay SAPv2.5（et=5） | 配对共享密钥 `shk`（32B），或 legacy 路径的 FairPlay `ekey` | 音频/视频 AES key | A/B |
| L3 负载加密 | AES-128-CBC（音频）/ AES-128-CTR（镜像视频） | ChaCha20-Poly1305 AEAD（RTP 音频）/ AES-128-CTR（视频） | 每个媒体包 | A |
### 2.2 AP1 RSA 路径（AirPort Express，`et=1`）
流程（ANNOUNCE 阶段内完成）：

| 方向 | 字段/动作 | 说明 | 证据 |
|---|---|---|---|
| C→S | SDP `a=rsaaeskey:<b64>` | RSA-OAEP(SHA-1) 加密的 16B AES key（Base64 无 padding） | [B] spec + shairplay CAPTURE |
| C→S | SDP `a=aesiv:<b64>` | 16B AES-CBC IV | B |
| C→S | RTSP 头 `Apple-Challenge: <b64>` | 16B 随机数 | B |
| S→C | RTSP 头 `Apple-Response: <b64>` | 对 `challenge‖ip‖hwaddr`（零填充到 32B）做 PKCS#1 v1.5 签名，客户端用 mDNS `pk` 验签 | B（shairplay-rust tests/CAPTURE.md） |
| 之后 | 音频 RTP payload | AES-128-CBC，固定 IV=`aesiv`，每包 `aes_cbc_reset`，**只加密 12B RTP 头之后的数据** | A（UxPlay `raop_buffer.c`） |
### 2.3 AP1/AP2 FairPlay（`fp-setup`）
`POST /fp-setup` 的 body 是 `FPLY` 消息，`Content-Type: application/octet-stream`，请求头 `X-Apple-ET: 32`。

公共头（7B）：`signature[4]="FPLY"`、`major_version`（只处理 3）、`minor_version`、`phase`。

| Phase | 请求 | 响应 | 说明 | 证据 |
|---|---|---|---|---|
| 1 | 16B（`body[14]=mode`，0..3） | 142B 预置表 | 能力协商/握手 | A（shairplay-rust `fairplay.rs`，142B 表按 mode 选） |
| 3 | 164B key message（`body[4]=3`、`body[12]=mode<4`） | 32B = 12B 固定头 + 请求 `[144..164]` 共 20B | 服务器保存 164B keymsg 供后续解 ekey | A（同上；[FDH2 pairing](https://github.com/FDH2/airplay-internal/blob/main/src/pairing_process.md)） |

**会话密钥派生（FairPlay 核心）**：由 164B keymsg 解出 16B FairPlay key，再用 72B `ekey` 解出 16B 媒体 AES key。实现公开来源为 Juho Vähä-Herttua 的 `playfair`（shairplay，GPL-3.0），shairplay-rust 注明其**非 clean-room**，靠 256 组 golden vectors 校验；内部由 MDA/白盒常量与 `playfair_decrypt` 完成。[fairplay-provenance.md](https://github.com/metaneutrons/shairplay-rust/blob/main/docs/fairplay-provenance.md)（A/B）

**视频密钥派生**（AP1 镜像与 AP2 video 共用公式）：

```text
seed   = 音频 AES key（stage-3 路径） 或 eaesKey = SHA-512(fairplay_key‖ecdh_shared)[0:16]
key    = SHA-512("AirPlayStreamKey" + decimal(streamConnectionID) ‖ seed)[0:16]
iv     = SHA-512("AirPlayStreamIV"  + decimal(streamConnectionID) ‖ seed)[0:16]
```

`streamConnectionID` 是 **无符号十进制**（来自 SETUP/镜像 SETUP 的 `streamConnectionID`）。已知测试向量：`seed=0x00..0x0f, id=1234567890` → `key=69d267de5cd56e2d2cda2f2d9fc1d5d5`、`iv=ebb81481e427947b5298263fda24fcb9`。[shairplay-rust video_key.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/crypto/video_key.rs)（A）、[UxPlay mirror_buffer.c](https://github.com/antimof/UxPlay/blob/master/lib/mirror_buffer.c)（A）

**视频解密是连续密钥流**：AES-128-CTR，块内残余 keystream 跨包保留（`leftover/leftover_count`），不是每包重置 IV。[shairplay-rust video_cipher.rs](https://github.com/metaneutrons/shairplay-rust/blob/main/src/crypto/video_cipher.rs)（A）、UxPlay `mirror_buffer.c` 同构（A）
### 2.4 AP2 HAP 配对（pair-setup / pair-verify）
端点（均为 bplist/TLV8，走 RTSP/HTTP 语义）：`POST /pair-pin-start`、`/pair-setup`、`/pair-verify`、`/pair-add`、`/pair-list`、`/pair-remove`。[shairport-sync pair_ap README](https://github.com/mikebrady/shairport-sync/blob/master/pair_ap/README.md)（A）

**TLV8 类型（HAP）**：0 Method、1 Identifier、2 Salt、3 PublicKey、4 Proof、5 EncryptedData、6 State、7 Error、8 RetryDelay、9 Certificate、10 Signature、11 Permissions、13 FragmentData、14 FragmentLast、19 Flags（AirPlay 扩展）、0xFF Separator；错误码 1 Unknown、2 Authentication、3 Backoff、4 MaxPeers、5 MaxTries、6 Unavailable、7 Busy。[pair-tlv.h](https://github.com/mikebrady/shairport-sync/blob/master/pair_ap/pair-tlv.h)（A）

**pair-setup（normal，三段）**：M1 State=1+Method（+可选 Flags）→ M2 State=2+SRP B+Salt+Proof → M3 State=3+SRP A+Proof → M4 State=4+EncryptedData(accessory 签名) → M5 State=5+EncryptedData(controller 签名) → M6 State=6。加密材料用 HKDF-SHA512，SRP 为 **SRP-3072 + SHA-512**、username `Pair-Setup`；M5 的明文子 TLV 含 `Identifier`、32B Ed25519 `PublicKey`、64B `Signature`，签名内容 `HKDF(SRP session key, "Pair-Setup-Controller-Sign-Salt/Info")` 派生的 device_x‖identifier‖publickey。

**pair-setup（transient，两段）**：PIN 固定 `3939`，M1→M2→M3→M4 即得共享密钥；无持久化，Apple 的 Mac/HomePod 默认走 transient（`sf=0x4`）。

**pair-verify（两段）**：M1 State=1+客户端 X25519 临时公钥 32B → M2 State=2+接收端临时公钥+`EncryptedData(PV-Msg02)` → M3 State=3+`EncryptedData(PV-Msg03)`；共享密钥 32B。

**HKDF 标签**（A，shairport-sync `pair_homekit.c`）：`Pair-Setup-Encrypt-Salt/Info` + `PS-Msg04/05/06`；`Pair-Setup-Controller-Sign-Salt/Info`；`Pair-Setup-Accessory-Sign-Salt/Info`；`Pair-Verify-Encrypt-Salt/Info` + `PV-Msg02/03`；`Control-Salt` + `Control-Write/Read-Encryption-Key`；`Events-Salt` + `Events-Write/Read-Encryption-Key`；`DataStream-Salt` + `DataStream-Output/Input-Encryption-Key`。

**加密通道分帧**（A）：密钥 `HKDF-SHA512(shared_secret, salt, info)` 32B；每块 = `uint16 block_len`（shairport 源码 TODO：BE/LE 待确认；实测为小端）‖`ciphertext(block_len)`‖`16B tag`；**AAD = 该 2 字节长度前缀**；nonce 12B = 4B 零 ‖ 8B 计数器（每块 +1）；单块上限 `0x400`（1024B）；channel 0=control、1=events、2=data，反向连接时收发 key 互换。

**配对结果**：normal `shared_secret_len=32`；transient `=64`（SRP session key `K=SHA-512(S)`）。音频密钥 `shk` 取共享密钥**前 32B**（transient 需截断；owntone `AIRPLAY_AUDIO_KEY_LEN=32`）。[airplay2-sender-cpp README](https://github.com/akustikrausch/airplay2-sender-cpp)（B）
### 2.5 AP2 媒体密钥与 RTP AEAD
- 首个 SETUP 带 `ekey`（16B 或 72B wrapped）、`eiv`（16B）、`et`；`et=0` 表示无 FairPlay 层。
- 音频帧（type 96）布局（A，shairplay-rust `audio_pipeline.rs`）：

| 偏移 | 长度 | 内容 |
|---|---|---|
| 0 | 12B | RTP 头（V=2、PT=96、seq、timestamp、SSRC） |
| 12+n | 16B | Poly1305 tag |
| 12+n+16 | 8B | nonce tail（小端计数器；完整 nonce = 4B 零 + 这 8B） |

- **AAD = RTP 头 [4..12]（timestamp 4B + SSRC 4B）**；key = SETUP 的 `shk` 32B。（A）
- 若设备启用 MFi/FairPlay，音频**很可能**改用 AES-CBC（ecc 作者未实测）→ **C**；开源实现普遍不实现该分支。
- 缓冲音频（type 103，TCP）每包前加 **2B 大端长度前缀（含长度字段自身）**，包体仍是 RTP 格式并同样 AEAD 解密。（A，shairplay-rust `buffered_audio.rs`）
### 2.6 MFi-SAP `/auth-setup`（`et=4`，第三方设备）
| 项 | 内容 | 证据 |
|---|---|---|
| 触发 | `_raop.et` 含 4；接收端 feature bit26（Authentication_8）或 bit51 置位 | A/B |
| 请求 | 1B mode（0x01 不加密/0x10 MFi-SAP 加密）+ 32B Curve25519 发送端公钥 | A（spr_authsetup_proto.md） |
| 响应 | 32B 接收端公钥 + int32be 证书长度 + PKCS#7 DER MFi 证书 + int32be 签名长度 + 加密签名 | A |
| 签名 | 输入 = 接收端公钥‖发送端公钥；RSA-1024+SHA-1；用 AES-128-CTR 保护，Key=SHA-1("AES-KEY"‖ECDH shared)[0:16]、IV=SHA-1("AES-IV"‖shared)[0:16] | A/B |
| 行为差异 | PipeWire 只检查 200、不读 body，随后 ANNOUNCE 不带 `rsaaeskey/aesiv`（音频不加密）；非 200 中止 | A（PipeWire 源码） |
| 命名冲突 | OpenAirPlay 表 bit26=HasUnifiedAdvertiserInfo、bit30=RAOP；OwnTone/shairplay/ecc 表 bit26=Authentication_8、bit30=HasUnifiedAdvertiserInfo | B（两套表，需按实际行为选一套） |
### 2.7 密码保护
| 机制 | 细节 | 证据 |
|---|---|---|
| AP1 | `_raop.pw=true`/`da=true`；RTSP 请求带 `Authorization: Digest ...`（username/realm/password、MD5）；失败返回 470 "Connection Authorization Required" | A（shairport-sync `rtsp.c` Digest MD5 + 470） |
| AP2 | 密码通过 HAP pairing 的 PIN/凭证体现；未配对时返回 401/403 或要求 `/pair-*` | C（实现差异大） |
| 直连 PK | `bit32`（IsCarPlay/SupportsVolume）置位时，发送端**不**从 `pk` 取 FairPlay key | B（spec） |
## 3. 协商层（RTSP）
### 3.1 AP1 RTSP 概览
- 传输：TCP，默认 7000（RAOP 也可用 49152 等，由 mDNS SRV 决定）；请求行 `METHOD rtsp://host/path RTSP/1.0`（HTTP 风格亦可）。
- 方法表：

| 方法 | 方向 | 作用 | 关键头/字段 | 证据 |
|---|---|---|---|---|
| `OPTIONS` | C→S | 能力探测 | `Public`（方法列表）、`Apple-Challenge` 可选 | B |
| `ANNOUNCE` | C→S | 提交 SDP（媒体描述+密钥） | `Content-Type: application/sdp` | A |
| `SETUP` | C→S | 建立 RTP/控制/计时通道 | `Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=…;timing_port=…` | A |
| `RECORD` | C→S | 开始推流 | `RTP-Info: seq=…;rtptime=…`；响应 `Audio-Latency: 2205` | B |
| `SET_PARAMETER` | C→S | 音量/元数据/封面/进度 | 按 `Content-Type` 分流（见 §6） | A |
| `GET_PARAMETER` | C→S | 取参数（如 `volume`） | body/响应 `text/parameters` | B |
| `FLUSH` | C→S | 清空/重定位 | `RTP-Info: seq=…;rtptime=…` | B |
| `TEARDOWN` | C→S | 结束会话 | — | B |
| `SETPEERS`（AP2） | C→S | 多房间成员列表 | `Content-Type: /peer-list-changed` | B |

- 扩展端点（AP1 后期与视频/照片共用 HTTP 语义）：`GET /info`（能力与初始音量，AP2 为主）、`GET|POST /scrub`（视频定位/取进度）、`POST /volume`（部分实现）、`POST /command`（bplist 命令）、`POST /feedback`（保活）、`PUT /photo`（照片）、`GET /playback-info`（播放信息）。细节见 §4.6、§4.7、§6.3。
### 3.2 AP1 SDP（ANNOUNCE）关键字段
ALAC 示例（A/B，spec §7.1.2）：

```text
m=audio 0 RTP/AVP 96
a=rtpmap:96 AppleLossless
a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100
a=fpaeskey:<base64>      ; FairPlay 加密的 16B AES key（et=3/5）
a=rsaaeskey:<base64>     ; RSA-OAEP 加密的 16B AES key（et=1）
a=aesiv:<base64>         ; 16B AES-CBC IV
a=min-latency:11025      ; 可选，采样数（44.1k 下 250ms）
```

`fmtp` 字段序（ALAC 标准参数）：`spf(352) compatibleVersion(0) bitDepth(16) pb(40) mb(10) kb(14) channels(2) maxRun(255) maxFrameBytes(0) avgBitRate(0) sampleRate(44100)`。（B，RAOP 公开描述）

AAC/AAC-ELD 示例：`a=rtpmap:96 mpeg4-generic/44100/2`、`a=fmtp:96 mode=AAC-eld; constantDuration=480`、`a=min-latency:4410`；带视频时追加 `m=video 0 RTP/AVP 97`、`a=rtpmap:97 H264`。（B，spec）
### 3.3 SETUP/RECORD/FLUSH 行为
| 项 | 细节 | 证据 |
|---|---|---|
| SETUP 请求 | `Transport` 带 `control_port`、`timing_port`（客户端/接收端本地端口），`interleaved=0-1` 表示 TCP 交织模式 | A/B |
| SETUP 响应 | `Transport: RTP/AVP/UDP;unicast;mode=record;server_port=…;control_port=…;timing_port=…`、`Session`、`Audio-Jack-Status: Connected; type=digital` | A |
| 三通道语义 | `server_port`=音频数据（RTP PT=96）；`control_port`=同步/重传（PT=84/85/86）；`timing_port`=NTP 计时（PT=82/83） | A/B |
| RECORD | 首包置 marker；响应带 `Audio-Latency`（经典 2205 samples） | B |
| FLUSH | 带 `RTP-Info: seq=…;rtptime=…`；响应回 `RTP-Info: rtptime=…`；FLUSHBUFFERED（AP2）body 为 bplist `{flushUntilSeq, flushUntilTS[, flushFromSeq, flushFromTS]}` | B |
| TEARDOWN | 结束会话；AP2 中「暂停」= TEARDOWN 带 `streams` 数组，「停止」= 空 bplist | B |
### 3.4 AP2 RTSP-over-HTTP 语义
- 请求行以 `RTSP/1.0` 结尾；`GET /info`、`SETUP`、`RECORD`、`FLUSH`、`TEARDOWN` 等复用 RTSP 方法名，但 body 为 **bplist**。
- 必带头：`CSeq`（每请求 +1，响应同值）、`Content-Length`、`Content-Type: application/x-apple-binary-plist`；常见 `X-Apple-ProtocolVersion: 1`、`DACP-ID`、`Active-Remote`、`User-Agent: AirPlay/409.16`。
- 响应头规则：**必须有 `Date`**；**必须有 `Session`** 且会话内不变；有 `CSeq` 则同值；除 `RECORD` 与 `SET_PARAMETER` 外都带 `Audio-Jack-Status: Connected; type=digital`。[FDH2 pairing](https://github.com/FDH2/airplay-internal/blob/main/src/pairing_process.md)（A）

**GET /info**（两次语义）：

| 次序 | 请求 | 响应要点 | 证据 |
|---|---|---|---|
| 1 | bplist `{'qualifier':['txtAirPlay']}` | 完整能力 plist：`deviceID/features/protocolVersion/sourceVersion/statusFlags/pi/pk/vv/audioFormats[]/audioLatencies[]/displays[]/keepAliveLowPower/keepAliveSendStatsAsBody/macAddress/model/name/manufacturer/nameIsFactoryDefault/sdk/senderAddress/txtAirPlay/txtRAOP/volumeControlType/initialVolume/PTPInfo/build/firmwareRevision/...` | A（spec/FDH2/shairport） |
| 2 | 无 body | 补充信息，如 `{'initialVolume': -120}`（-144..0 dB，-144=静音） | A（ecc） |

`audioLatencies` 示例：`{type:100, audioType:"default", inputLatencyMicros:0, outputLatencyMicros:400000}`（Sonos 400ms 输出延迟）。（A，ecc /info 响应）

**SETUP 第一阶段（info + event/timing）** body 字段：

| 字段 | 类型 | 说明 | 证据 |
|---|---|---|---|
| `deviceID` / `macAddress` / `model` / `name` / `osName` / `osVersion` / `osBuildVersion` / `sourceVersion` | str | 发送端身份 | A |
| `sessionUUID` | str | 会话 UUID | A |
| `groupUUID` | str | 组 UUID（多房间） | A |
| `groupContainsGroupLeader` | bool | 组内是否含 leader | A |
| `isMultiSelectAirPlay` | bool | 是否多选组播 | A |
| `senderSupportsRelay` | bool | 发送端支持 relay | A |
| `timingProtocol` | str | `PTP` 或 `NTP` | A |
| `timingPeerInfo` / `timingPeerList` | dict/array | 计时对等体：`Addresses`[IPv4,IPv6]、`ID`、`SupportsClockPortMatchingOverride` | A |
| `timingPort` | int | 非 PTP 时接收端计时端口 | A |
| `ekey` / `eiv` / `et` | data/int | 媒体密钥/IV/加密类型 | A |

响应：`{'eventPort': <TCP 端口>, 'timingPeerInfo': {...}, 'timingPort': 0}`（PTP 时 `timingPort=0`）。（A）

**SETUP 第二阶段（control + data）**：`streams` 数组，每项字段：

| 字段 | 说明 | 证据 |
|---|---|---|
| `type` | 96=实时音频、103=缓冲音频、110=屏幕、120=播放/HLS、130=远程控制 | A |
| `audioFormat` | 音频格式位掩码（见 §4.2，如 `0x40000`=ALAC/44.1k/16/2） | A |
| `ct` | 压缩类型：1=LPCM、2=ALAC、4=AAC、8=AAC-ELD、32=OPUS | A |
| `spf` | samples per frame（ALAC 352、AAC-ELD 480） | A |
| `audioMode` | 如 `default` | A |
| `controlPort` | 接收端 control 端口（RTCP/重传） | A |
| `isMedia` / `supportsDynamicStreamID` | bool | A |
| `latencyMin` / `latencyMax` | 采样数（如 11025 / 88200 = 0.25s / 2s @44.1k） | A |
| `shk` | 32B 会话共享密钥（音频 AEAD key） | A |
| `streamConnectionID` | 镜像/视频流标识（用于 key/iv 派生） | A/B |

响应 `{'streams':[{'controlPort':…, 'dataPort':…, 'type':96}]}`；`type=96` 的 `dataPort` 是 **UDP**，`type=103/110/120/130` 是 **TCP**。（A）

**其它 AP2 方法**：

| 方法 | 作用 | 证据 |
|---|---|---|
| `POST /fp-setup` | FairPlay 认证 | A |
| `POST /auth-setup` | MFi 认证 | A/B |
| `POST /command` | 控制命令（bplist，如 `updateInfo`、MRP 隧道） | A |
| `POST /feedback` | 心跳保活（CSeq+1，200 OK），直到断开 | A |
| `POST /audioMode` | 设置音频模式 | B |
| `SETPEERS` | 组内成员 IP 列表（bplist 数组，IPv4/IPv6 成对） | B |

**事件通道（event channel）**：SETUP 响应给 `eventPort`，发送端作为 **TCP 客户端**连接收端；之后双向发送加密 RTSP 帧；接收端会向发送端 `POST /command`（如 `updateInfo`），发送端必须回 200，否则 ~25–30s 后会话被拆。反向连接导致收发 key 互换：eventIn 用 `Events-Write` 解、eventOut 用 `Events-Read` 加。（A/B，akustikrausch + shairport ap2_event_receiver.c）
### 3.5 时序总表（AP1/AP2 对照）
| 阶段 | AP1（RAOP） | AP2 |
|---|---|---|
| 发现 | mDNS `_raop`（+`_airplay`） | mDNS `_airplay`（+`_raop`） |
| 认证 | 可选 RSA/FairPlay（ANNOUNCE 内） | HAP pair-setup/verify → 加密 RTSP → 可选 fp/auth-setup |
| 能力 | ANNOUNCE 的 SDP + OPTIONS | `GET /info` ×2 |
| 建链 | SETUP（传输三端口） | SETUP×2（event/timing → streams）+ event 通道连接 |
| 开始 | RECORD | RECORD（在 event 通道之后、stream SETUP 之前） |
| 媒体 | RTP/UDP（PT=96 音频，84 同步，85/86 重传，82/83 计时） | RTP/UDP 或 TCP（96/103/110/120） |
| 元数据 | SET_PARAMETER（DAAP/JPEG/参数） | SET_PARAMETER（同上）+ POST /command（MRP bplist） |
| 保活 | 无（依赖媒体/同步包） | `POST /feedback` + event 通道 |
| 结束 | TEARDOWN | TEARDOWN（暂停/销毁两义） |
## 4. 数据格式
### 4.1 RTP 头（12B，RFC3550）
| 位/字节 | 字段 | 典型值 | 证据 |
|---|---|---|---|
| byte0 | V=2、P=0、X=0、CC=0 | `0x80` | A |
| byte1 | M（marker）、PT | `0x60`（PT=96，首包 M=1） | A |
| bytes2-3 | 序列号（16 位大端） | — | A |
| bytes4-7 | 时间戳（32 位大端） | 采样数 | A |
| bytes8-11 | SSRC | — | A |
### 4.2 音频格式位掩码（AP2 SETUP `audioFormat` / AP1 features 18–22）
`audioFormat` 是位掩码，bit2..32 对应值 `0x4..0x100000000`（A，ecc/lead 笔记）：

| bit | 值 | 格式 | bit | 值 | 格式 |
|---|---|---|---|---|---|
| 2 | 0x4 | PCM/8000/16/1 | 18 | 0x40000 | ALAC/44100/16/2 |
| 3 | 0x8 | PCM/8000/16/2 | 19 | 0x80000 | ALAC/44100/24/2 |
| 4 | 0x10 | PCM/16000/16/1 | 20 | 0x100000 | ALAC/48000/16/2 |
| 5 | 0x20 | PCM/16000/16/2 | 21 | 0x200000 | ALAC/48000/24/2 |
| 6 | 0x40 | PCM/24000/16/1 | 22 | 0x400000 | AAC-LC/44100/2 |
| 7 | 0x80 | PCM/24000/16/2 | 23 | 0x800000 | AAC-LC/48000/2 |
| 8 | 0x100 | PCM/32000/16/1 | 24 | 0x1000000 | AAC-ELD/44100/2 |
| 9 | 0x200 | PCM/32000/16/2 | 25 | 0x2000000 | AAC-ELD/48000/2 |
| 10 | 0x400 | PCM/44100/16/1 | 26 | 0x4000000 | AAC-ELD/16000/1 |
| 11 | 0x800 | PCM/44100/16/2 | 27 | 0x8000000 | AAC-ELD/24000/1 |
| 12 | 0x1000 | PCM/44100/24/1 | 28 | 0x10000000 | OPUS/16000/1 |
| 13 | 0x2000 | PCM/44100/24/2 | 29 | 0x20000000 | OPUS/24000/1 |
| 14 | 0x4000 | PCM/48000/16/1 | 30 | 0x40000000 | OPUS/48000/1 |
| 15 | 0x8000 | PCM/48000/16/2 | 31 | 0x80000000 | AAC-ELD/44100/1 |
| 16 | 0x10000 | PCM/48000/24/1 | 32 | 0x100000000 | AAC-ELD/48000/1 |
| 17 | 0x20000 | PCM/48000/24/2 | — | — | — |
### 4.3 AP1 音频 RTP 包与控制包
| PT | 通道 | 布局 | 证据 |
|---|---|---|---|
| 96 | audio（server_port） | 12B RTP 头 + ALAC/AAC payload（可 AES-CBC 加密） | A |
| 84 | control_port | 8B RTP 头（无 SSRC）+ 8B 当前 NTP 时间 + 4B 下一音频包 RTP 时间戳；每秒 1 个，marker 恒置位 | B（spec） |
| 85 | control_port | 8B RTP 头 + 2B 首丢失序列号 + 2B 丢失数（重传请求） | B |
| 86 | control_port | 8B RTP 头 + 完整音频 RTP 包（重传应答） | B |
| 82 | timing_port | 8B RTP 头 + 3×8B NTP 时间戳（origin/receive/transmit），每 3s 发一次 | B/A（spec + UxPlay `raop_ntp.c`） |
| 83 | timing_port | 同上，作为 82 的应答 | B |

ALAC 参数：spf=352、位深 16、magic cookie 里 `info[24..28]=352`（BE）、`info[29]=16`。（A，shairplay-rust `realtime_audio.rs`）
### 4.4 AP2 音频
| 流 | 承载 | 帧格式 | 证据 |
|---|---|---|---|
| realtime（96） | UDP，`dataPort` | 12B RTP 头 + ChaCha20-Poly1305 密文 + 16B tag + 8B nonce tail | A |
| buffered（103） | TCP，`dataPort` | 2B 大端长度（含自身）+ RTP 格式包（AEAD 同上） | A |

- buffered 由发送端按本地缓冲节奏推送，接收端按 `anchor_rtp + anchor_time_ns` 定时播放；支持 `SetRate`/`Flush{from_seq,until_seq}`/`Stop` 命令。（A，shairplay-rust `buffered_audio.rs`）
- AP2 支持 ALAC/AAC、S16/S24/F24、44.1/48k、立体声/5.1/7.1；**不支持** 96/192k 与 Atmos。（A，shairport-sync `AIRPLAY2.md`）
- AP1 只有 `ALAC/S16/44100/2` 一种格式。（A，同上）
### 4.5 屏幕镜像
**AP1 legacy 镜像（UxPlay 路线，A）**：

- 控制：RTSP `SETUP` 带 `isScreenMirroringSession=1`、`et=32`、`ekey`、`eiv`、`timingPort`（发送端 NTP 端口）、`timingProtocol=NTP`、`sessionUUID`、`model`、`osVersion`；响应 `{eventPort:0, timingPort:<本地>}`。随后接收端作为 TCP 客户端连发送端 `IP:timingPort` 做时钟同步。
- 视频数据：`SETUP streams type=110, streamConnectionID=…, timestampInfo[{name:SubSu},{BePxT},{AfPxT},{BefEn},{EmEnc}]` → 响应 `{eventPort, streams:[{type:110,dataPort}]}`。
- 每包 = **128B 头 + 可选 payload**：

| 偏移 | 长度 | 字段 | 取值 | 证据 |
|---|---|---|---|---|
| 0 | 4B | payload size | 小端 | A |
| 4 | 2B | payload type | `0x0000` 加密非 IDR VCL；`0x0010` 加密 IDR（type5）；`0x0100` 未加密 SPS+PPS；`0x0200` 旧协议心跳；`0x0500` streaming report | A |
| 6 | 2B | option | `0x0000`；`0x1e00`（AirMyPC）；`0x1601`/`0x5601`（h264 SPS+PPS）；`0x1e01`/`0x5e01`（h265 SPS+PPS） | A |
| 8 | 8B | NTP 时间戳 | 纳秒（**无 1900–1970 偏移**，等于开机后纳秒） | A |
| 16 | 112B | 图像尺寸等（SPS/PPS 包） | — | A |
| 末尾 | n | payload | 多个 NAL：每个前面是 **4B 大端长度**（解码后替换为 4B Annex-B 起始码 `00 00 00 01`），AES-128-CTR 连续密钥流解密 | A |

**AP2 镜像**：开源无完整实现；已知 `type=110` + PTP + `ekey/eiv` 的 SETUP 形态，帧格式与 AP1 legacy 同源（128B 头 + NAL 长度前缀 + AES-CTR），H.265 通过 `hvc1`/HvcC 标识。→ **C**（推断；检索词：`AirPlay 2 mirroring type 110 PTP SETUP ekey`、`hvc1 airplay mirror`）
### 4.6 HLS 视频（AP2 `type=120`）
流程（A/B，FDH2 media_cast 抓包 + 实现）：

1. SETUP `streams` 带 `{type:120}`（或触发 `POST /play`）。
2. 发送端 `POST /play`（`Content-Type: application/x-apple-binary-plist`），body 关键键：`Content-Location`（`https://…/index.m3u8`）、`Start-Position`、`Start-Position-Seconds`、`uuid`、`streamType`、`mediaType: "streaming"`、`rate`、`volume`、`clientBundleID`、`model`、`SenderMACAddress`、`osBuildVersion`、`referenceRestrictions` 等。
3. 控制：`POST /scrub?position=<秒>`（bplist `{uuid}`）、`POST /rate?value=0|1`、`PUT /setProperty?actionAtItemEnd`、`PUT /setProperty?forwardEndTime|reverseEndTime`（bplist `{value:{flags,value,epoch,timescale}}`）、`GET /playback-info`、`TEARDOWN`（`Active-Remote`、`DACP-ID`）。
4. 接收端自行拉 HLS（m3u8→ts/fMP4），不经过 AirPlay 的 RTP 通道。
### 4.7 照片/幻灯片（AP1）
`GET /slideshow-features`（XML plist themes）、`PUT /photo`（JPEG body + `X-Apple-AssetKey`/`X-Apple-Transition`/`X-Apple-AssetAction=cacheOnly|displayCached`；缓存未命中 412）、`PUT /slideshows/1`（bplist `settings.slideDuration`/`settings.theme`/`state`）、`POST /stop`；反向 HTTP（`X-Apple-Purpose: slideshow`）拉取资产；`POST /event`（category=photo/slideshow）。（B，spec）
## 5. 设备类型与能力位
### 5.1 model 字符串族
| model 示例 | 设备 | 证据 |
|---|---|---|
| `AppleTV2,1` / `AppleTV3,2` | Apple TV 2/3；FDH2 推荐值 | A（shairplay GLOBAL_MODEL / spec） |
| `AppleTV5,3` / `AppleTV6,2` / `AppleTV11,1` / `AppleTV14,1` | ATV 4/4K 各代 | C（社区命名，未见源码常量） |
| `AudioAccessory1,1` / `AudioAccessory5,1` / `AudioAccessory6,1` | HomePod / HomePod mini / HomePod 2 | B（前缀规则 A；具体后缀 C） |
| `MacBookPro16,1` / `Macmini9,1` / `iPhone10,6` / `iPhone14,3` | Mac/iPhone | A（抓包中出现） |
| `One` / `Sonos One` | Sonos 第三方音箱 | A（ecc /info 与 TXT） |
| `J105aAP` | `_device-info._tcp` 的型号标识（ATV 4K） | B（pyatv#533） |
### 5.2 features 64 位全表
> 两套命名在 bit 26/30 上冲突：下表取 `shairplay-rust features.rs` + ecc 的命名（与 OwnTone 一致）；openairplay 早期表把 bit26 记为 HasUnifiedAdvertiserInfo、bit30 记为 RAOP。[shairplay-rust](https://github.com/metaneutrons/shairplay-rust/blob/main/src/net/features.rs)（A）、[ecc features](https://emanuelecozzi.net/docs/airplay2/features/)（B）

| bit | 名称 | 生效条件/说明 | 证据 |
|---|---|---|---|
| 0 | SupportsAirPlayVideoV1 | 视频 v1 | A |
| 1 | SupportsAirPlayPhoto | 照片 | A |
| 2 | SupportsAirPlayVideoFairPlay | 视频 FairPlay | A |
| 5 | SupportsAirPlaySlideshow | 幻灯片 | A |
| 7 | SupportsAirPlayScreen | 屏幕镜像 | A |
| 9 | SupportsAirPlayAudio | 音频（几乎所有设备） | A |
| 11 | AudioRedundant | RFC2198 冗余（多房间必需） | A |
| 14 | Authentication_4 | FairPlay 认证 | A |
| 15 | MetadataFeatures_0 | 接收封面 | A |
| 16 | MetadataFeatures_1 | 接收进度 | A |
| 17 | MetadataFeatures_2 | DAAP NowPlaying | A |
| 18–21 | AudioFormats_0..3 | AP2 必需（至少 19/20） | A |
| 23 | Authentication_1 | RSA（Apple 已禁用） | A |
| 26 | Authentication_8 | MFi（条件 `26\|51`） | A |
| 27 | SupportsLegacyPairing | 旧式 PIN 配对；**镜像接收端常须置 OFF** | A |
| 30 | HasUnifiedAdvertiserInfo | 统一广播信息（多房间必需） | A |
| 32 | IsCarPlay / SupportsVolume | `!32` 才从 pk 取 key；音量控制 | B |
| 33 | SupportsAirPlayVideoPlayQueue | 视频播放队列 | A |
| 34 | SupportsAirPlayFromCloud | 条件 `34 && flags bit6` | A |
| 38 | SupportsUnifiedMediaControl | 多房间/统一控制 | A |
| 40 | SupportsBufferedAudio | 条件 `srcvers>=354.54.6 && 40`；多房间必需 | A |
| 41 | SupportsPTP | 条件 `srcvers>=366 && 41`；多房间必需 | A |
| 42 | SupportsScreenMultiCodec | 镜像多编解码 | A |
| 43 | SupportsSystemPairing | System 配对 | A |
| 46 | SupportsHKPairingAndAccessControl | HK 配对 + 访问控制 | A |
| 47 | SupportsTransientPairing | 条件 `48\|43`；transient 配对 | A |
| 48 | SupportsCoreUtilsPairingAndEncryption | 条件 `38\|46\|43\|48`；外层加密 | A |
| 49 | SupportsAirPlayVideoV2 | 视频 v2 | A |
| 50 | MetadataFeatures_3 | bplist NowPlaying（覆盖 bit17） | A |
| 51 | SupportsUnifiedPairSetupAndMFi | MFi 统一配对（未实现时勿置） | A |
| 52 | SupportsSetPeersExtendedMessage | SETPEERS 扩展 | A |
| 55/56 | SupportsWoL | `55\|56` | A |
| 59 | SupportsAudioStreamConnectionSetup | 音频流连接建立 | A |
| 60 | SupportsAudioMediaDataControl | 媒体数据控制（需 59） | A |
| 61 | SupportsRFC2198Redundancy | RTP 冗余 | A |

派生：`AudioFormats = supportedFormats | (18|19|20|21)`；`SupportsAirPlayVideo = 0|49`；`SupportsExtendedWHA = srcvers>=366 && (41|forceAirPlay2NTP) && 40`；`ThirdPartySpeaker = 26|51`；`SupportsTransientPairing = 48|43`；`SupportsKeepAlive = srcvers>=0.74.25`；`SupportsCBCSEncryption = srcvers>=301.44.30 && osvers 非空`。

**实测可用的纯音频接收端 features**：`0x0001C340405D4A00`（bits 9,11,14,16,18,19,20,22,30,38,40,41,46,47,48；iOS 18 实测）；PIN 配对时清 bit47 → `0x00014340405D4A00`。（A，shairplay-rust 测试断言）

**视频/HLS 接收端 features**：`0x527FFEE6`（bits 1,2,5,6,7,9,11,14,15,16,17,18–22,30 + 经验位 10,12,13,25,28）；**bit27 必须 OFF**，且视频模式不加 AP2 位 40/41/46/48。（A/B，UxPlay + shairplay-rust）

**反面清单**（纯音频接收端**不得置**）：15/17/23/27/32/50/52/59/60/61（置了会 discovery 失败）；49（置了 SETUP 后立刻被 TEARDOWN）。（A，shairplay-rust features.rs 注释）
### 5.3 status flags（`flags`/`sf`/`statusFlags`，20 位）
| bit | 含义 | 证据 |
|---|---|---|
| 0 | Problem detected | B |
| 1 | Device not configured | B |
| 2 | Audio cable attached | B |
| 3 | PINRequired | B |
| 4/5 | ??? | D |
| 6 | SupportsAirPlayFromCloud | B |
| 7 | PasswordRequired | B |
| 8 | ??? | D |
| 9 | OneTimePairingRequired | A |
| 10 | DeviceWasSetupForHKAccessControl | A |
| 11 | DeviceSupportsRelay | B |
| 12 | SilentPrimary | B |
| 13 | TightSyncIsGroupLeader | B |
| 14 | TightSyncBuddyNotReachable | B |
| 15 | IsAppleMusicSubscriber | B |
| 16 | CloudLibraryIsOn | B |
| 17 | ReceiverSessionIsActive（会话进行中） | A（shairport-sync 置/清） |
| 18/19 | ??? | D |

常见实测值：

| 值 | 位 | 场景 | 证据 |
|---|---|---|---|
| `0x10644` | 2,6,10,15,16 | ATV 空闲/本地播放 | B |
| `0x30e44` | 2,6,9,10,15,16 | 正在接收 AirPlay 音频/视频 | B |
| `0x30644` | 2,6,9,10,15,16 | 正在接收屏幕镜像 | B |
| `0x18644` | 2,6,9,10,15,16 | 真机 AppleTV 实测 | A（shairplay-rust 注释） |
| `0x004` | 2 | transient 配对（Mac/HomePod） | A |
| `0x204` | 2,9 | PIN 未配对 | A |
| `0x604` | 2,9,10 | PIN 已配对 | A |
| `0x4` / `0x404` | 2 / 2,10 | Sonos 类第三方（TXT 示例） | B |
### 5.4 `_device-info._tcp` 的作用
- 独立于 AirPlay 的 Bonjour 服务，TXT 只有 `model=<型号标识>`（如 `J105aAP`），供 macOS/iOS 显示设备图标与型号；pyatv 用它补全 AirPlay 关闭时的设备型号。[pyatv#533](https://github.com/postlund/pyatv/issues/533)（B）
- 与 AirPlay 发现**无直接依赖**；桥接实现可不发布，但若想让 Apple 端显示正确图标，建议发布。型号标识→具体型号映射需查 The iPhone Wiki 表。（C）
## 6. 元数据 / 封面 / 歌词 / 进度 / 按键
### 6.1 AP1：DMAP/DAAP over SET_PARAMETER（A）
- 请求：`SET_PARAMETER`，`Content-Type: application/x-dmap-tagged`（DAAP 标签流），`RTP-Info: rtptime=<该元数据生效的 RTP 时间戳>`；封面用 `Content-Type: image/jpeg` 单独一条 `SET_PARAMETER`。
- DMAP 帧：`4B ASCII code + 4B 大端长度 + data`，递归嵌套；容器 `mlit`（dmap.listingitem）。[airplay2-receiver ap2/dxxp.py](https://github.com/openairplay/airplay2-receiver/blob/master/ap2/dxxp.py)（A）

常用标签（类型：1=UInt8、3=UInt16、5=UInt32、7=UInt64、9=UTF8、10=Date(UNIX 秒)、11=Version）：

| 标签 | 含义 | 类型 |
|---|---|---|
| `minm` | 标题（dmap.itemname） | UTF8 |
| `mlit` | 列表项容器 | dict |
| `mikd` | item kind | UInt8 |
| `mper` | persistent ID | UInt64 |
| `asal` | 专辑 | UTF8 |
| `asar` | 艺术家 | UTF8 |
| `ascp` | 作曲 | UTF8 |
| `asgn` | 流派 | UTF8 |
| `astm` | 时长（ms） | UInt32 |
| `astn` | 音轨号 | UInt16 |
| `asaa` / `asai` | 专辑艺术家 / 专辑 ID | UTF8 / UInt64 |
| `aeMK` / `aeMk` | media kind / extended media kind | UInt8 / UInt32 |
| `aeNV` | 归一化音量 | UInt32 |
| `aeSI` | iTunes song ID | UInt32 |
| `aeXD` | xid | UTF8 |
### 6.2 AP1：进度与音量
| 项 | 格式 | 说明 | 证据 |
|---|---|---|---|
| 进度 | `SET_PARAMETER` + `text/parameters`，body `progress: start/curr/end`（三个绝对 RTP 时间戳） | `position = (curr-start)/rate`、`duration = (end-start)/rate` | B（spec） |
| 音量 | `SET_PARAMETER` + `text/parameters`，body `volume: -11.123877` | 单位 dB，范围约 -30..0，`-144`=静音；`-144..0` 全域被 AP2 使用 | A（spec + ecc） |
| 查询音量 | `GET_PARAMETER` body `volume` → 响应 `text/parameters` `volume: -100` | AP2 | B（ecc） |
| 初始音量 | `/info` 的 `initialVolume` | AP2 | A |
| 音量反馈/源切换 | 接收端→发送端 DACP 查询参数 `dmcp.device-volume=<dB>`、`device-prevent-playback=1/0` | 供 DACP 服务器同步音量、检测外部播放 | B（MA README） |
### 6.3 AP2：MRP 隧道（`POST /command` 的 bplist）
`type` 字段三种（A，shairport-sync `metadata_hub_handle_command_plist.c`）：

| type | params | 含义 |
|---|---|---|
| `updateMRNowPlayingInfo` | `type:"npi-text"`; `mergePolicy`（"replace" 重置，否则递归合并）；`params` 内含 `kMRMediaRemoteNowPlayingInfo*`（含 `…ArtworkData` 二进制图） | 标题/艺术家/专辑/时长/封面 |
| `updateMRSupportedCommands` | `mrSupportedCommandsFromSender`: data 数组，每项 bplist；`kCommandInfoOptionsKey` → `kMRMediaRemoteCommandInfoRepeatMode`(1=OFF/2=ONE/3=ALL)、`ShuffleMode` | 可执行命令/循环/随机 |
| `updateMRPlaybackState` | `mrPlaybackState`: 1=PLAYING、2=PAUSED、3=STOPPED、4=NOT_AVAILABLE | 播放状态 |

接收端 → 发送端：走 event 通道（reverse connection）发 `POST /command`，如 `{"type":"updateInfo"}`；发送端必须回 200 保活。（A，shairport `ap2_event_receiver.c`）
### 6.4 DACP 远程控制（AP1，双向）
- 发送端在 RTSP 请求里带 `DACP-ID`（64 位）与 `Active-Remote`（token）；接收端通过 `_dacp._tcp`（服务名 `iTunes_Ctrl_<DACP-ID>`，端口 3689）找到发送端的 DACP 服务。
- 接收端按键 → `GET /ctrl-int/1/<cmd>`（带 `Active-Remote`，响应 204）：`beginff`、`beginrew`、`mutetoggle`、`nextitem`、`previtem`、`pause`、`playpause`、`play`、`stop`、`playresume`、`shuffle_songs`、`volumedown`、`volumeup`。（B，spec + MA）
- AP2 无 DACP：接收端用 event 通道的 `POST /command`（MRP 隧道）反向控制；`MRP type=130`（远程控制流）需要 HomeKit seed，第三方很难实现。（B/C，shairplay-rust AP2-STATUS）
### 6.5 发送端/接收端处理流程
| 角色 | 流程 |
|---|---|
| 接收端（AP1） | SETUP 后开 UDP 三通道 → RECORD 起播 → 收到 `SET_PARAMETER` 即更新 NowPlaying（按 `RTP-Info` 对齐时间线）→ 每秒发 PT=84 同步包维护时钟 → 需要重传时发 PT=85 → TEARDOWN 清状态 |
| 发送端（AP1） | OPTIONS→ANNOUNCE(SDP+密钥)→SETUP→RECORD→RTP；收到 PT=84 后计算播放进度；收到 PT=85 用缓存包回 PT=86；用 DACP 反向收按键 |
| 接收端（AP2） | pair→加密 RTSP→/info→SETUP×2→连 event 通道→RECORD→收 96/103 RTP（AEAD）→SET_PARAMETER/POST /command 更新元数据→PTP 校时→/feedback 保活；暂停 TEARDOWN(streams)、停止 TEARDOWN({}) |
| 发送端（AP2） | pair→/info→SETUP（event/timing）→SETUP（streams, shk）→RECORD→推 RTP；收到 event 通道的 POST /command 回 200；组变化 SETPEERS；FLUSH 重定位 |
## 7. 多设备协同
### 7.1 AP2 多房间/编组
| 环节 | 机制 | 证据 |
|---|---|---|
| 组标识 | mDNS `gid`（组 UUID）、`pgid/pgcgl`（父组）、`igl/gcgl`（是否 leader/含 leader）、`gpn` | B |
| SETUP 声明 | `groupUUID`、`groupContainsGroupLeader`、`isMultiSelectAirPlay`、`timingPeerInfo/timingPeerList`、`timingProtocol=PTP` | A |
| 成员同步 | `SETPEERS`（`Content-Type: /peer-list-changed`，bplist 数组：每台 IPv4+IPv6，含接收端与发送端；组变化重发） | B |
| 时钟 | PTP：UDP 319/320；接收端常为 grandmaster；发送端用 Sync/Follow_Up 单向取样（HomePod 不回 Delay_Req）；组内所有设备锁同一 grandmaster | A/B（nqptp + hex airplay README） |
| 启动锚点 | 发送端给每组一个共享的「可听时刻」（audioLatencies、latencyMin/Max 决定缓冲深度）；同一流数据分发给所有成员 | A/B |
| 领先者/跟随者 | 组内一台 leader（`igl=1`），`gcgl` 表示组内是否含可发现 leader；发送端以 leader 为基准建流，其余成员按 PTP 对齐 | B/C |
| 迟到加入 | 新设备加入时发送端重新 SETUP/FLUSH，该成员按新锚点插入，不打断其他成员 | B（MA 文档） |

延迟参数：`latencyMin=11025`、`latencyMax=88200`（@44.1k = 0.25s/2s）；`/info.audioLatencies` 里 `outputLatencyMicros` 可达 400000（400ms，Sonos）。（A）
- **Apple 设备在 NTP-timed realtime 会话下渲染静音**（PTP 不可用时不播）；第三方（Sonos 等）可用 NTP。桥接若模拟 Apple 接收端，必须提供 PTP sink。（B，MA README）
### 7.2 AP1 多设备
- AP1/RAOP **没有编组协议**：iTunes/AirPlay 1 的「多扬声器」是对每台设备**各建一条 RTSP 会话**，推相同音频，并用 NTP（timing_port 的 PT=82/83）把各设备时钟对齐到发送端；接收端用 control 通道的 PT=84 同步包把「NTP 时间 ↔ RTP 时间戳」告知发送端，从而各自算播放位置。（B/C，spec time_synchronization + RAOP 常识）
- 因此 AP1 多设备是「尽力同步」（几十 ms 级偏差），AP2 的 PTP 是「采样级同步」。开源里 AP1 多房间几乎没有成熟实现；UxPlay 明确写「AirPlay2 多房间不支持，请用 shairport-sync」。（A，UxPlay README）
### 7.3 对桥接的启示（设计推断，D）
- 协议映射：发现↔服务发布、会话↔RTSP 状态机、音频流↔RTP 解码/重编码、元数据↔DMAP/MRP 互转、遥控↔DACP/event 通道、多房间↔PTP 组。最大风险是时钟域统一（AP1 NTP 精度 vs AP2 PTP）与 PTP 端口独占（319/320 单进程，需 root/CAP_NET_BIND_SERVICE）。
- 实现顺序建议：AP1 接收（UxPlay 路线）→ AP2 接收（shairport-sync 路线）→ AP1 发送 → AP2 发送（最难，开源仅 akustikrausch 示例）。
## 8. 未解决问题（附检索词）
| 问题 | 现状 | 检索词 |
|---|---|---|
| TXT 键 `rhd`/`provides`/`cl`/`bt` 语义 | 未在已核实来源中出现 | `"_airplay._tcp" rhd`、`"provides" airplay TXT`、`AirPlaySender.framework _airplay._tcp` |
| `_device-info._tcp` 的 model 标识总表 | 只找到 `J105aAP` 一例 | `_device-info._tcp model list`、`theiphonewiki model identifier J105aAP` |
| AP2 镜像（type 110 + PTP）的完整 SETUP 字段 | 仅推断与 AP1 同构 | `AirPlay 2 mirroring SETUP type 110 PTP ekey`、`hvc1 airplay mirror h265` |
| AP2 组 UUID 的确切语义（gid/pgid/leader 选举） | 只有观察值 | `AirPlay 2 groupUUID SETPEERS groupContainsGroupLeader` |
| 多房间启动锚点的线级格式 | 只知道共享可听时刻 + latency 字段 | `AirPlay 2 audioLatencies latencyMin latencyMax anchor` |
| `type=130` MRP 远程控制的 bplist 消息格式 | 知道需 HomeKit seed，格式未公开 | `AirPlay MRP tunnel type 130 bplist AirPlaySender` |
| MFi 启用时 AP2 音频是否 AES-CBC | ecc 作者未实测 | `AirPlay 2 MFi-SAP audio AES-CBC`、`/auth-setup et=4 audio encryption` |
| RTCP 215（time announce）完整布局 | 字段部分未知 | `AirPlay RTCP 215 time announce payload` |
| AP1 多设备精确同步精度 | 缺实测数据 | `RAOP multiple speakers sync NTP timestamp` |
| status flags bit4/5/8/18/19 | 未知 | `status_flags.html AirPlay bit4 bit5` |
## 9. 来源与核实方式
| 来源 | 类型 | 用途/核实的点 | 置信 |
|---|---|---|---|
| [openairplay/airplay-spec](https://openairplay.github.io/airplay-spec/) | 社区规格（2019） | AP1 服务发现、TXT、status flags、SDP、RTP、photos/video、镜像、配对 | A/B（年代早） |
| [ecc AirPlay 2 Internals](https://emanuelecozzi.net/docs/airplay2/features/) | 逆向笔记（iOS 13–14） | features 64 位、/info、SETUP 两阶段、RTP/RTCP、audio format 位表（原站证书过期，本次直连抓取；镜像见 archive.org） | B |
| [metaneutrons/shairplay-rust](https://github.com/metaneutrons/shairplay-rust) | Rust 实现源码 | features 常量、FairPlay、AP2 音频/视频帧、video key、PTP、mDNS TXT | A |
| [mikebrady/shairport-sync](https://github.com/mikebrady/shairport-sync) | C 实现源码 | pair_ap（HAP TLV/HKDF/分帧）、RTSP SETUP、statusFlags、MRP /command、Digest 认证 | A |
| [antimof/UxPlay](https://github.com/antimof/UxPlay) | C 实现源码 | AP1 AES-CBC、镜像 128B 头、NAL 长度前缀、视频 key/IV 派生、AES-CTR | A |
| [openairplay/airplay2-receiver](https://github.com/openairplay/airplay2-receiver) | Python 实现源码 | DMAP 标签、AP2 解析、playfair | A |
| [FDH2/airplay-internal](https://github.com/FDH2/airplay-internal) | mdbook 规格 | 服务命名规则、TXT 必需字段、FPLY 细节、SETUP/镜像抓包 | A/B |
| [nqptp](https://github.com/mikebrady/nqptp) | 官方守护进程 | PTP 319/320、AP2 计时 | A |
| [philippe44/RAOP-Player](https://github.com/philippe44/RAOP-Player/blob/master/doc/auth_protocol.html) | AP1 配对文档 | AP1 传统配对 SRP/Ed25519/AES-GCM 全流程 + 测试向量 | B |
| [akustikrausch/airplay2-sender-cpp](https://github.com/akustikrausch/airplay2-sender-cpp) | AP2 发送端示例 | 加密 RTSP 帧、SETUP 顺序、ALAC 位布局、event 保活、200 OK 极简 | B |
| [music-assistant/server airplay README](https://github.com/music-assistant/server/blob/main/music_assistant/providers/airplay/README.md) | 集成实现文档 | DACP 命令、dmcp.*、PTP 单进程/共享时钟、多房间编排 | B |
| [hex.pm airplay 0.6.0](https://hex.pm/packages/airplay/0.6.0/files/README.md) | Elixir 发送端 | AP2 特性清单、HomePod PTP 单向取样、冷启动 ~5s | B/C |
| [pyatv#533](https://github.com/postlund/pyatv/issues/533) | 项目 issue | `_device-info._tcp` model | B |

> 方法：GitHub raw 抓取 + 本地 shallow clone 逐个文件阅读（UxPlay/shairplay-rust/shairport-sync/airplay2-receiver），关键结论以代码行/报文为准；mDNS 字段与位表至少两份独立来源交叉（A/B）。凡单一来源或推断均标 C/D，并给出可继续检索的关键词。
