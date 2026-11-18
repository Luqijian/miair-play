# Lead 笔记：AirPlay 2 协议一手证据（Emanuele Cozzi「AirPlay 2 Internals」镜像）

> 用途：写 `02-airplay-protocol.md` 的骨架/交叉核对材料。所有内容来自
> `https://emanuelecozzi.net/docs/airplay2/`，原站直连在本机 `fetch failed`，
> 因此改用 `web.archive.org` 快照（2024-09 / 2025-01）。引用时标注原站 URL，并注明经 archive 镜像获取。
> 置信度：该站为第三方逆向笔记（对应 iOS 13.x / AirPlay 366.0–409.16 时代），标注为 **B 级（单站多页 + 与 openairplay spec/shairplay-rust/airplay2-sender-cpp 交叉一致）**，与 Apple 官方行为不一致处需实测。

## 1. 服务发现（mDNS / Bonjour）

- `_airplay._tcp`：AirPlay（含 AirPlay 2）主服务。发送端读取其 TXT，并**叠加** `_raop._tcp` 的 TXT；通信端口默认 7000/TCP，也可由接收端 TXT 指定其它端口。
- `_airplay-p2p._tcp`：不要求同一局域网、直连 Apple TV 的场景（点对点）。
- `_raop._tcp`：RAOP = Remote Audio Output Protocol，历史上只做音频；AP1 音频流以它为主。

`_airplay._tcp` TXT 键 → 内部字段（类型）：

| TXT 键 | 字段 | 类型 | 说明 |
|---|---|---|---|
| `fv` | firmwareVersion | String | 固件版本 |
| `acl` | accessControlLevel | Int64 | 访问控制级别 |
| `btaddr` | bluetoothAddress | String | 蓝牙地址 |
| `deviceid` | deviceID | String | 设备 ID（通常是 MAC） |
| `features` | features | Int64 | 能力位图（核心） |
| `rsf` | requiredSenderFeatures | Int64 | 要求发送端具备的能力位 |
| `flags` | systemFlags | Int64 | 系统状态位（配对状态等） |
| `gcgl` | groupContainsDiscoverableLeader | Boolean | 组内是否含可发现 leader |
| `gid` | groupUUID | String | 组 UUID |
| `gpn` | groupPublicName | String | 组公开展示名 |
| `igl` | isGroupLeader | Boolean | 是否组 leader |
| `hgid` | homeGroupUUID | String | 家庭组 UUID |
| `hmid` | householdID | String | 家庭 ID |
| `pgcgl` | parentGroupContainsDiscoverableLeader | Boolean | 父组是否含可发现 leader |
| `pgid` | parentGroupUUID | String | 父组 UUID |
| `tsid` | tightSyncUUID | String | 紧同步 UUID |
| `hkid` | homeKitHomeUUID | String | HomeKit 家庭 UUID |
| `model` | deviceModel | String | 设备型号 |
| `manufacturer` | manufacturer | String | 厂商 |
| `serialNumber` | serialNumber | String | 序列号 |
| `protovers` | protocolVersion | String | 协议版本（如 1.1） |
| `pi` | publicCUAirPlayPairingIdentity | String | CoreUtils AirPlay 配对身份（公钥） |
| `psi` | publicCUSystemPairingIdentity | String | CoreUtils System 配对身份 |
| `pk` | publicKey | String | 公钥（32B hex） |
| `srcvers` | airPlayVersion | String | AirPlay 版本（如 366.0） |
| `osvers` | OSVersion | String | 系统版本 |

`_raop._tcp` TXT 键 → 字段：

| TXT 键 | 字段 | 类型 | 说明 |
|---|---|---|---|
| `cn` | compressionTypes | BitList | 支持的压缩类型（0=PCM,1=ALAC,…） |
| `da` | rfc2617DigestAuthKey | Boolean | 是否需要 HTTP Digest 认证 |
| `et` | encryptionTypes | BitList | 加密类型位（0=none,1=RSA,3=FairPlay,4=MFi,5=FairPlay SAP…） |
| `ft` | features | Int64 | RAOP 侧能力位 |
| `fv` | firmwareVersion | String | 固件版本 |
| `sf` | systemFlags | Int64 | 系统状态位 |
| `md` | metadataTypes | BitList | 元数据类型位（0=text,1=artwork,2=progress…） |
| `am` | deviceModel | String | 型号 |
| `pw` | password | Boolean | 是否需要密码 |
| `pk` | publicKey | String | 公钥 |
| `tp` | transportTypes | String | 传输类型（UDP/TCP） |
| `vn` | airTunesProtocolVersion | String | AirTunes 协议版本 |
| `vs` | airPlayVersion | String | AirPlay 版本 |
| `ov` | OSVersion | String | 系统版本 |
| `vv` | vodkaVersion | Int64 | Vodka（AirPlay2）版本 |

Sonos One 真实 `_airplay._tcp` TXT 示例：`acl=0, deviceid=AA:BB:CC:DD:EE:FF, features=0x445F8A00,0x1C340, rsf=0x0, fv=p20.53.3-71050, flags=0x404, model=One, manufacturer=Sonos, serialNumber=..., protovers=1.1, srcvers=366.0, pi=<UUID>, gid=<UUID>, gcgl=0, pk=<32B hex>`。

## 2. features 能力位图（64 位）

编码：mDNS TXT 中为两个 32 位十六进制、逗号分隔，**低 32 位在前**：`0x1111111122222222` → `"0x22222222,0x11111111"`。

| Bit | 属性 | 生效条件 | 含义 |
|---|---|---|---|
| 0 | SupportsAirPlayVideoV1 | | 支持 AirPlay 视频 v1 |
| 1 | SupportsAirPlayPhoto | | 支持照片 |
| 5 | SupportsAirPlaySlideshow | | 支持幻灯片 |
| 7 | SupportsAirPlayScreen | | 支持屏幕镜像 |
| 9 | SupportsAirPlayAudio | | 支持音频 |
| 11 | AudioRedundant | | 音频冗余（RFC2198） |
| 14 | Authentication_4 | | FairPlay 认证 |
| 15 | MetadataFeatures_0 | | 接收封面图 |
| 16 | MetadataFeatures_1 | | 接收播放进度 |
| 17 | MetadataFeatures_2 | | 用 DAAP 接收 NowPlaying |
| 18–21 | AudioFormats_0..3 | | 音频格式位（见下） |
| 23 | Authentication_1 | | RSA 认证（已废弃，Apple 端禁用） |
| 26 | Authentication_8 | `26 \| 51` | MFi 认证 |
| 27 | SupportsLegacyPairing | | 支持旧式配对（PIN） |
| 30 | HasUnifiedAdvertiserInfo | | 统一广播信息 |
| 32 | IsCarPlay / SupportsVolume | 二选一（!32） | CarPlay 设备 / 支持音量控制 |
| 33 | SupportsAirPlayVideoPlayQueue | | 视频播放队列 |
| 34 | SupportsAirPlayFromCloud | `34 && flags_6` | 云端播放 |
| 35 | SupportsTLS_PSK | | TLS-PSK |
| 38 | SupportsUnifiedMediaControl | | 统一媒体控制 |
| 40 | SupportsBufferedAudio | `srcvers >= 354.54.6 && 40` | 缓冲音频（type 103） |
| 41 | SupportsPTP | `srcvers >= 366 && 41` | PTP 时钟同步 |
| 42 | SupportsScreenMultiCodec | | 屏幕多编解码器 |
| 43 | SupportsSystemPairing | | System 配对 |
| 44 | IsAPValeriaScreenSender | | Valeria 投屏发送端 |
| 46 | SupportsHKPairingAndAccessControl | | HomeKit 配对 + 访问控制 |
| 48 | SupportsCoreUtilsPairingAndEncryption | `38 \| 46 \| 43 \| 48` | CoreUtils 配对与（外层）加密 |
| 49 | SupportsAirPlayVideoV2 | | 视频 v2 |
| 50 | MetadataFeatures_3 | | 用 bplist 接收 NowPlaying（覆盖 bit 17） |
| 51 | SupportsUnifiedPairSetupAndMFi | | 统一 pair-setup + MFi |
| 52 | SupportsSetPeersExtendedMessage | | SETPEERS 扩展消息 |
| 54 | SupportsAPSync | | AP 同步 |
| 55/56 | SupportsWoL | `55 \| 56` | 网络唤醒 |
| 58 | SupportsHangdogRemoteControl | 条件见原表 | 遥控 |
| 59 | SupportsAudioStreamConnectionSetup | `59 && !disableStreamConnectionSetup` | stream connection 建立音频流 |
| 60 | SupportsAudioMediaDataControl | `59 && 60 && !disableMediaDataControl` | 媒体数据控制 |
| 61 | SupportsRFC2198Redundancy | | RTP 冗余 |

派生属性：`AudioFormats = supportedFormats | (18|19|20|21)`；`SupportsAirPlayVideo = 0|49`；`SupportsExtendedWHA = srcvers>=366 && (41|forceAirPlay2NTP) && 40`；`ThirdPartySpeaker = 26|51`；`ThirdPartyTV = (26|51) && (0|49)`；`SupportsTransientPairing = 48|43`；`SupportsKeepAlive = srcvers>=0.74.25`；`SupportsCBCSEncryption = srcvers>=301.44.30 && len("OSversion")>0`；`SupportsInitialVolume = !32 && srcvers>=120.2`；`SupportsMuteCommand = srcvers>=370.35`。

**多房间最小能力集**（必须同时声明）：bit 9 SupportsAirPlayAudio、bit 11 AudioRedundant、bit 30 HasUnifiedAdvertiserInfo、bit 40 SupportsBufferedAudio、bit 41 SupportsPTP、bit 51 SupportsUnifiedPairSetupAndMFi → `features=0x40000a00,0x80300`（=0x8030040000a00）。

**元数据能力**由 bit 15/16/17/50 控制（封面 / 进度 / DAAP NowPlaying / bplist NowPlaying）。示例 Sonos One：`0x445F8A00,0x1C340` → bits 9,11,15,16,17,18,19,20,22,26,30,38,40,41,46,47,48（第三方音箱，无 PTP/缓冲音频）。

## 3. 认证与配对

认证优先级（发送端按序选择）：
1. **MFi 认证**：`Authentication_8`(bit26) 或 `SupportsUnifiedPairSetupAndMFi`(bit51) 开启 → `POST /auth-setup`。
2. **FairPlay 认证**：`Authentication_4`(bit14) → `POST /fp-setup`。
3. **RSA 认证**：`Authentication_1`(bit23) → 已被 Apple 禁用（触发 “Not supported for AirPlay sessions”）。

- 若接收端声明 `SupportsHKPairingAndAccessControl`（bit46），认证发生在配对建立之后。
- 若只置 bit51 而未置 bit26，检查通过但发送端实际**不启动**认证流程（作者判断是 Apple 逻辑 bug / 未文档化后门）；iOS 13.3 仍可利用它关闭认证。
- 若未置任何 CoreUtils 位（38/46/43/48）且发送端是 Apple 内部构建或 `avoid_auth`，认证与**外层**加密全部关闭，RTSP 明文，仅音频帧仍加密。
- 配对拓扑：HomeKit pairing / CoreUtils pairing / System pairing / Transient pairing（作者原页为 TODO 占位，细节需从 openairplay spec `pairing/hkp.html`、`pairing/legacy.html` 与 shairplay-rust 文档补）。

## 4. RTSP 层

AirPlay 定制 RTSP ≈ RTSP + HTTP 混合：请求行形如 `GET /info RTSP/1.0`。

常见头：`X-Apple-ProtocolVersion: 1`、`Content-Length`、`Content-Type: application/x-apple-binary-plist`、`CSeq`（每请求 +1，响应原样回）、`DACP-ID`（64 位 DACP 服务 ID，用于反向遥控）、`Active-Remote`（DACP 认证 token）、`User-Agent: AirPlay/409.16`、`RTP-Info`（FLUSH 携带 `seq=X;rtptime=Y`）。

### GET /info
- 发送端 body：bplist `{'qualifier': ['txtAirPlay']}`，即索要接收端 `_airplay._tcp` 的 TXT（表明接收端可只在 mDNS 放最小 TXT，其余在 /info 给全）。
- 接收端 200 响应 bplist（示例字段）：`audioLatencies`（数组：type 100/102，audioType default/media，inputLatencyMicros/outputLatencyMicros，Sonos 例为 400000µs）、`deviceID`、`features`(int)、`keepAliveLowPower`、`keepAliveSendStatsAsBody`、`manufacturer`、`model`、`name`、`nameIsFactoryDefault`、`pi`、`protocolVersion`、`sdk`（如 `AirPlay;2.0.2`）、`sourceVersion`、`statusFlags`。
- 第二次 `GET /info`（无 body）取补充信息，键如 `initialVolume`（-144..0 dB）。

### SETUP（两次）
**第一次：info + event/timing 通道**
- 发送端 body 关键键：`deviceID`、`ekey`(16B)、`eiv`(16B)、`et`(加密类型)、`groupContainsGroupLeader`、`groupUUID`、`isMultiSelectAirPlay`、`macAddress`、`model`、`name`、`osBuildVersion`、`osName`、`osVersion`、`senderSupportsRelay`、`sessionUUID`、`sourceVersion`、`timingPeerInfo`、`timingPeerList`（每项 `Addresses`[IPv4,IPv6]、`ID`、`SupportsClockPortMatchingOverride`）、`timingProtocol`。
- 接收端 200 响应：`eventPort`（TCP event 通道端口，必须连上否则 RTSP 不继续）、`timingPeerInfo`、`timingPort`（PTP 时不用，NTP 时接收端开 timing 通道并报端口）。
- PTP 时 `timingPeerInfo/timingPeerList` 必填；NTP 时用 timing 通道。

**第二次：control + data 通道（音频即将开始）**
发送端 `streams[]` 字段：`audioFormat`、`audioMode`（如 default）、`controlPort`、`ct`、`isMedia`、`latencyMax`、`latencyMin`、`shk`(32B 共享密钥)、`spf`（每包帧数，如 352）、`supportsDynamicStreamID`、`type`。接收端回 `streams[]:{controlPort, dataPort, type}`。
- `type`：96=通用音频实时；103=通用音频缓冲；110=屏幕；120=播放（Playback/relay）；130=远程控制。
- `ct`：1=LPCM，2=ALAC，4=AAC，8=AAC-ELD，32=OPUS。
- 示例：`audioFormat=262144`(0x40000=ALAC/44100/16/2)、`ct=2`、`spf=352`、`type=96`、`shk` 32B。

### 其它 RTSP 方法
- `POST /auth-setup`（MFi）、`POST /fp-setup`（FairPlay）、`POST /pair-setup`、`POST /pair-verify`（bplist/TLV8 流程，细节在 openairplay spec）。
- `POST /command`：控制命令（updateInfo、播放控制等），body bplist。
- `POST /feedback`：心跳，直到断开。
- `POST /audioMode`：设置音频模式。
- `SET_PARAMETER`（按 Content-Type 分流）：
  - `text/parameters` body `volume: -20.000000`（dB）
  - `text/parameters` body `progress: X/Y/Z`（start/current/end，单位采样/帧计数）
  - `image/jpeg`：封面 JPEG 原始数据
  - `application/x-dmap-tagged`：DAAP/DMAP 标签的 NowPlaying 信息
- `GET_PARAMETER`：取参数（如 `volume`），响应 `volume: -100`。
- `SETPEERS`：多房间成员列表（bplist 字符串数组：组内每台设备 IPv4+IPv6，含接收端与发送端）。组变化时重发。Content-Type 为 `/peer-list-changed`。
- `RECORD`：开始推流。
- `FLUSH`：每次音频即将开始/重定位时发，带 `RTP-Info: seq=X;rtptime=Y` 指定首个 RTP 序号与时间戳。
- `TEARDOWN`：暂停时 body `{'streams':[{'streamID':0,'type':96}]}`（流保留）；断开时 body `{}`（流销毁）。

### 典型时序
- 启动：`GET /info`(txtAirPlay) → 200 → `SETUP`(info/event/timing/keys) → 200(eventPort,timingPort) → `GET /info`(补充) → 200 → `RECORD` → 200 → `SETPEERS` → 200 → `POST /command` → （可选 GET_PARAMETER/SET_PARAMETER 音量）→ 循环 `POST /feedback`。
- 播放：`SETUP`(control/data/audioFormat) → 200(controlPort,dataPort) → 若干 `POST /command` → `FLUSH` → `POST /command`。
- 暂停：`TEARDOWN`（流保留）；结束：`TEARDOWN`（销毁）。
- 多房间变化：`SETPEERS`；音量：`SET_PARAMETER volume`。

## 5. RTP 与音频帧加密

- 承载：RTP（RFC3550）。实时音频 type 96 → RTP over **UDP**，一 UDP 包 = 一 RTP 包；缓冲音频 type 103 → RTP over **TCP**，每 RTP 包前加 **uint16 长度前缀**。
- 载荷加密：**ChaCha20-Poly1305 AEAD**（RFC7539）。密钥由发送端生成，经 SETUP 的 `shk`（32B 共享密钥）传给接收端；nonce/AAD/Tag 随每个 RTP 包携带。
- 首次 SETUP 的 `ekey`/`eiv`/`et` 用于外层加密（MFi/FairPlay 时音频包大概率为 AES-CBC，作者未验证）。
- RTP 头 12B：V=2、PT=96（DynamicRTP-Type-96）、16 位 Sequence Number、32 位 Timestamp、32 位 SSRC。
- **AAD = Timestamp(4B) + SSRC(4B)**，共 8B。
- 包尾 trailer 24B：**Nonce 8B + Tag 16B**（N-0x18..N）。

## 6. RTCP（Apple 私有消息类型）

头 8B：V=2、P=0、M 位（每开始新 track 置 1）、PT、Length（整包长度）。私有类型：
- 211：时间请求 C→S（仅 NTP）
- 212：时间应答 S→C（仅 NTP）
- 213：重传请求 C→S
- 214：重传应答 S→C
- 215：时间通告 S→C（字段：RTP Time Remote、Net（8B 整数）、RTP Time、Time base?）

## 7. 音频格式位图（SETUP 的 audioFormat 为位掩码）

| bit | 值 | 格式 |
|---|---|---|
| 2 | 0x4 | PCM/8000/16/1 |
| 3 | 0x8 | PCM/8000/16/2 |
| 4 | 0x10 | PCM/16000/16/1 |
| 5 | 0x20 | PCM/16000/16/2 |
| 6 | 0x40 | PCM/24000/16/1 |
| 7 | 0x80 | PCM/24000/16/2 |
| 8 | 0x100 | PCM/32000/16/1 |
| 9 | 0x200 | PCM/32000/16/2 |
| 10 | 0x400 | PCM/44100/16/1 |
| 11 | 0x800 | PCM/44100/16/2 |
| 12 | 0x1000 | PCM/44100/24/1 |
| 13 | 0x2000 | PCM/44100/24/2 |
| 14 | 0x4000 | PCM/48000/16/1 |
| 15 | 0x8000 | PCM/48000/16/2 |
| 16 | 0x10000 | PCM/48000/24/1 |
| 17 | 0x20000 | PCM/48000/24/2 |
| 18 | 0x40000 | ALAC/44100/16/2 |
| 19 | 0x80000 | ALAC/44100/24/2 |
| 20 | 0x100000 | ALAC/48000/16/2 |
| 21 | 0x200000 | ALAC/48000/24/2 |
| 22 | 0x400000 | AAC-LC/44100/2 |
| 23 | 0x800000 | AAC-LC/48000/2 |
| 24 | 0x1000000 | AAC-ELD/44100/2 |
| 25 | 0x2000000 | AAC-ELD/48000/2 |
| 26 | 0x4000000 | AAC-ELD/16000/1 |
| 27 | 0x8000000 | AAC-ELD/24000/1 |
| 28 | 0x10000000 | OPUS/16000/1 |
| 29 | 0x20000000 | OPUS/24000/1 |
| 30 | 0x40000000 | OPUS/48000/1 |
| 31 | 0x80000000 | AAC-ELD/44100/1 |
| 32 | 0x100000000 | AAC-ELD/48000/1 |

## 8. 待补/需交叉验证

- 配对（HomeKit TLV8 的 M1–M6、CoreUtils SRP/Curve25519/Ed25519、system pairing）线级细节：openairplay spec `pairing/hkp.html`、`pairing/legacy.html`、shairplay-rust。
- PTP 具体报文/端口（shairplay-rust：319/320）与多房间同步算法。
- 屏幕镜像（110）：HTTP requests、stream packets、time synchronization → openairplay spec `screen_mirroring/*`。
- 封面/歌词/进度/按键在 AP1（DMAP/DAAP、DACP、MRP/companion-link）与 AP2（SET_PARAMETER progress、bplist NowPlaying、event channel POST /command）中的差异。
- `statusFlags` 位含义 → openairplay spec `status_flags.html`。
