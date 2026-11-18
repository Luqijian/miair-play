# Lead 笔记：AirPlay 1 / RAOP 一手证据（Unofficial AirPlay Specification）

> 来源：`https://openairplay.github.io/airplay-spec/`（仓库 openairplay/airplay-spec，fork 自 nto/nto.github.com，2019）。
> 该文档自称基于 Apple TV 5.0 / iOS 5.1 / iTunes 10.6 逆向；**A/B 级**（与 emanuelecozzi、shairplay-rust、shairport-sync 交叉一致；但年代较早，最新 AP2 行为以 Emanuele Cozzi 与实现代码为准）。
> 用途：写 `02-airplay-protocol.md` 的 AP1/RAOP 骨架、`01-airplay-implementations.md` 的对照。

## 1. 服务发现（mDNS）

Apple TV 同时发布 `_airplay._tcp`（照片/视频，后期含音频）与 `_raop._tcp`（音频，后期被 `_airplay` 取代）。

### `_airplay._tcp`（默认端口 7000）

```
name: Apple TV
type: _airplay._tcp
port: 7000
txt: deviceid=58:55:CA:1A:E2:88, features=0x39f7, model=AppleTV2,1, srcvers=130.14
```

TXT 字段：`model`（设备型号）、`manufacturer`、`serialNumber`、`fv`（固件）、`osvers`、`deviceid`（一般 MAC）、`features`（**32 位 hex，可选第二个 32 位**，逗号分隔表示 64 位扩展；逗号+高 32 位可省略）、`pw`（是否密码保护）、`acl`（int64 访问控制级）、`srcvers`、`flags`（20 位 hex 状态位）、`pk`（公钥 hex）、`pi`（group_id / PublicCUAirPlayPairingIdentifier）、`psi`（PublicCUSystemPairingIdentifier）、`gid`（组 UUID）、`gcgl`/`igl`（组 leader 相关）、`gpn`（组公开名）、`hgid`（家庭组 UUID）、`hmid`（家庭 ID）、`pgcgl`/`pgid`（父组）、`tsid`（tight sync UUID）、`rsf`（required sender features，64 位 hex）、`protovers`、`vv`（vodka/AirPlay2 版本）。

### `_raop._tcp`（默认端口 49152）

服务名格式 `MAC@设备名`，例如 `5855CA1AE288@Apple TV`。

```
txtvers=1 ch=2 cn=0,1,2,3 da=true et=0,3,5 md=0,1,2 pw=false sv=false sr=44100 ss=16 tp=UDP vn=65537 vs=130.14 am=AppleTV2,1 sf=0x4
```

| 键 | 值示例 | 含义 |
|---|---|---|
| txtvers | 1 | TXT 版本 |
| ch | 2 | 声道数（立体声） |
| cn | 0,1,2,3 | 支持的音频编码（见下） |
| et | 0,3,5 | 支持的加密类型（见下） |
| md | 0,1,2 | 支持的元数据类型（见下） |
| pw | false | 是否需要密码 |
| sr | 44100 | 采样率 |
| ss | 16 | 位深 |
| tp | UDP | 传输（TCP/UDP） |
| vn | 65537 | AirTunes 协议版本 |
| vs | 130.14 | 服务端版本 |
| am | AppleTV2,1 | 设备型号 |
| sf | 0x4 | 系统状态位 |

**cn 音频编码**：0=PCM；1=ALAC；2=AAC；3=AAC-ELD。
**et 加密/认证类型**：0=不加密；1=RSA（AirPort Express）；3=FairPlay；4=MFiSAP（第三方设备）；5=FairPlay SAP v2.5。
**md 元数据类型**：0→bit17=text；1→bit15=artwork；2→bit16=progress；另有 bit50=bplist（AP2 now-playing）。

**设备子类型判定（Subtype）**：`deviceModel` 前缀 `AppleTV` → AppleTV；前缀 `AudioAccessory` → HomePod；置了 `HasUnifiedAdvertiserInfo` 或 `SupportsUnifiedPairSetupAndMFi` → ThirdPartySpeaker；否则 Unknown。
**可被反向遥控（CanBeRemoteControlled）**：置了 `SupportsBufferedAudio` 且未置 `PINRequired`。

**状态变化**（主要改 `flags`、`gid`、`igl`、`gcgl`、`pgid`、`pgcgl`）：
- 未播放：`flags=0x10644, gid=712F0759-..., igl=1, gcgl=1`
- 正在接收 AirPlay 音频/视频：`flags=0x30e44, gid=19F5D4B2-..., igl=0, gcgl=0, pgid=19F5D4B2-..., pgcgl=0`
- 正在接收 AirPlay 屏幕镜像：`flags=0x30644, gid=712F0759-..., igl=1, gcgl=1`
- 本地播放：`flags=0x10644, gid=FA69F5A2-..., igl=1, gcgl=1`

## 2. status flags（`flags` TXT / statusFlags 位）

| bit | 名称 | 说明 |
|---|---|---|
| 0 | Problem detected | CarPlay MFi 定义，未见过置位 |
| 1 | Device not configured | 同上 |
| 2 | Audio cable attached | AppleTV/Denon AVR/HomePod/AirPort Express 见过 |
| 3 | PINRequired | 需要 PIN |
| 4,5 | ??? | 未见过 |
| 6 | SupportsAirPlayFromCloud | 支持云端播放 |
| 7 | PasswordRequired | 需要密码 |
| 8 | ??? | 未见过 |
| 9 | OneTimePairingRequired | 需要一次性配对 |
| 10 | DeviceWasSetupForHKAccessControl | 已为 HomeKit 访问控制配置 |
| 11 | DeviceSupportsRelay | 可中继；置位时 iOS 会连它取当前曲目 |
| 12 | SilentPrimary | |
| 13 | TightSyncIsGroupLeader | 紧同步组 leader |
| 14 | TightSyncBuddyNotReachable | 紧同步伙伴不可达 |
| 15 | IsAppleMusicSubscriber | |
| 16 | CloudLibraryIsOn | iCloud 音乐库开启 |
| 17 | ReceiverSessionIsActive | 正在接收 AirPlay |
| 18,19 | ??? | 未见过 |

真机参考（shairplay-rust）：transient=0x004、PIN 未配对=0x204、PIN 已配对=0x604、AppleTV 真机=0x18644（含 bit9 OneTimePairingRequired + bit10 DeviceWasSetupForHKAccessControl）。

## 3. 配对（HomeKit based pairings）

- **默认配对码 `3939`**。
- **Transient pairing**：只做 `POST /pair-setup`，`EncryptionKey` = **SRP shared secret**。接收端因此能被无 PIN 的临时会话使用（HomePod/MacBook 路径）。
- **Normal pairing**：`POST /pair-setup` + `POST /pair-verify`，`EncryptionKey` = 双方协商出的 **SessionKey**。
- **配对后的控制信道加密**（重要，与 AP2 一致）：帧格式 `N:n_bytes:tag`，`N` 为 16 位小端长度（`n_bytes` 字节数），`n_bytes` 用 **ChaCha20-Poly1305** 加密，`tag` 为 Poly1305 tag，24 字节开销。**每个方向各自独立 key 与 nonce**。
  - 客户端→配件（发送方向）key：`HKDF-SHA512(InputKey=EncryptionKey, Salt="Control-Salt", Info="Control-Write-Encryption-Key", 32B)`
  - 配件→客户端（读方向）key：`HKDF-SHA512(..., Info="Control-Read-Encryption-Key", 32B)`
  - nonce：64 位计数器（完整 96 位 nonce 高 32 位为 0），从 0 起，每个加密块 +1。
- **MFi 认证**（当 bit51 SupportsUnifiedPairSetupAndMFi 且用 HKP）：M1 用 "Pair Setup with Auth" 方法；M4 除常规 PROOF TLV 外增加 `TLV 0x05`（`N, ENCRYPTED_DATA_WITH_TAG`），`ENCRYPTED_DATA` 用 `HKDF-SHA512(SRP shared key, Salt="Pair-Setup-Encrypt-Salt", Info="Pair-Setup-Encrypt-Info", 32B)`、`Nonce="PS-Msg04"`；内容为 MFi Signature + MFi 证书（RSA-1024/SHA-1），被签数据为 `HKDF-SHA512(SRP shared key, Salt="MFi-Pair-Setup-Salt", Info="MFi-Pair-Setup-Info", 32B)`。
- Legacy pairing（RSA/et=1 的 AirPort Express 路径）：原文档 **TBD**（待从 shairplay / RAOP-Player 源码补）。

## 4. RTP 流（AP1 / RAOP 音频）

音频包完全符合 RTP；控制/同步包不完全符合 RTP 标准。payload type 分配：

| PT | 端口 | 用途 |
|---|---|---|
| 82 | timing_port | timing request（时钟查询） |
| 83 | timing_port | timing reply（时钟应答） |
| 84 | control_port | time sync（RTP↔NTP 关联） |
| 85 | control_port | retransmit request（丢包重传请求） |
| 86 | control_port | retransmit reply（重传应答） |
| 96 | server_port | audio data（DynamicRTP-Type-96） |

- **音频包**：PT=96，`RECORD`/`FLUSH` 后首包置 Marker；载荷为可选加密的音频数据（AP1：et=1 时 RSA+AES-CBC，et=3 FairPlay，et=5 FairPlay SAP）。
- **sync 包（PT 84）**：每秒一次发到 control_port，Marker 恒置位，`RECORD`/`FLUSH` 后首包置 Extension；头部**不含 SSRC**（8 字节）：8B RTP 头 + 8B 当前 NTP 时间 + 4B 下一音频包的 RTP 时间戳。用于把音频 RTP 时间轴映射到 NTP 墙钟（多设备同步基础）。
- **retransmit（PT 85/86）**：8B RTP 头（无 SSRC）+ 2B 首个丢失包序号 + 2B 丢失数量；应答 PT86 在序号后附完整音频 RTP 包。
- **timing 包（PT 82/83）**：每 3 秒一次，Marker 恒置位，8B RTP 头（无 SSRC）+ 三个 NTP 时间戳（origin/receive/transmit）→ 标准 NTP 四时间戳算 offset/delay，用于时钟恢复与多设备同步。
- 屏幕镜像的时间同步用 **NTP over UDP 7010(客户端)/7011(服务端)**，服务端每 3 秒发 NTP client 请求，回复 mode=4、Reference ID `'AIRP'`；时间戳参考点 = 镜像会话开始（见 6）。

## 5. 元数据 / 封面 / 进度 / 遥控（AP1）

`SET_PARAMETER` 承载元数据；`RTP-Info: rtptime=<n>` 表示该元数据从哪个 RTP 时间点开始有效。`md` 位与 `features` 位对应：text↔bit17，artwork↔bit15，progress↔bit16，bplist↔bit50。

- **曲目文本**：`Content-Type: application/x-dmap-tagged`，DAAP/DMAP 二进制；Apple TV 显示 `dmap.itemname`（歌名）、`daap.songartist`、`daap.songalbum`。（歌词未在该规格中出现 → AP1 无标准歌词通道，C/D 级。）
- **封面**：`Content-Type: image/jpeg`，body 为原始 JPEG（示例 34KB），同样带 `RTP-Info: rtptime=...`。
- **播放进度**：`Content-Type: text/parameters`，body `progress: <start>/<curr>/<end>`，三个值都是**绝对 RTP 时间戳**；换算 `position = rtptime_to_sec(curr-start)`、`duration = rtptime_to_sec(end-start)`。示例 `progress: 1146221540/1146549156/1195701740`。
- **音量**：`SET_PARAMETER` `text/parameters` body `volume: -11.123877`（dB 浮点；-144 表示静音；正常范围 -30..0）。`GET_PARAMETER` 可读回。
- **反向遥控（DACP）**：发送端在 RTSP 头里带 `DACP-ID`（64 位 DACP 服务 ID）与 `Active-Remote`（认证 token）即宣告可被遥控。接收端浏览 mDNS `_dacp._tcp`（服务名 `iTunes_Ctrl_$ID`，默认端口 3689，TXT `txtvers/Ver/DbId/OSsi`），向该端口发 `GET /ctrl-int/1/$CMD` 并带 `Active-Remote` 头（无需额外配对）。命令：`beginff, beginrew, mutetoggle, nextitem, previtem, pause, playpause, play, stop, playresume, shuffle_songs, volumedown, volumeup`；成功返回 `HTTP/1.1 204 No Content`。
- 设备侧按键事件（AirPlay 侧）：即上述 DACP 命令方向（接收端→发送端）；发送端→接收端方向为 RTSP `POST /command` 与 `SET_PARAMETER`。

## 6. 屏幕镜像时间同步（AP1，补充）

- UDP 端口：客户端 7010、服务端 7011。
- AirPlay 接收端（Apple TV）作为 **NTP 客户端**，每 3 秒向发送端发 NTP 请求（mode=3）；发送端回 mode=4，Reference ID `'AIRP'`，stratum=1。
- 时间戳参考基准 = 镜像会话开始时刻（非 Unix epoch）。
- 与音频的 timing 包（PT82/83）机制并行：镜像用 NTP，音频用 RTP timing 包。

## 7. 待补

- AP1 AES 密钥协商细节：et=1 RSA（AirPort Express）、et=3 FairPlay、et=5 FairPlay SAPv2.5 的密钥交换（可从 `downloads/libraop` 源码 + shairplay-sync 源码补）。
- ANNOUNCE/OPTIONS/SETUP/FLUSH 等 RTSP 方法的 bplist 字段细节（openairplay spec `audio/rtsp_requests/*`）。
- photos/video 协议（可选，报告只需简述）。
- 歌词：AirPlay 无专用歌词通道（仅 DAAP 元数据），需在报告里明确标注为未知/不适用。
