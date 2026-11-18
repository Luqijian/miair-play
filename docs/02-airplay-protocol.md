---
doc_id: ap-protocol
title: AirPlay 1（RAOP）与 AirPlay 2 协议线级细节
audience: AI agent / 协议实现者
status: v1
updated: 2026-11-18
confidence_scale: A | B | C | D
---

# AirPlay 1（RAOP）与 AirPlay 2 协议线级细节

> **本章回答**：AirPlay 设备如何被发现、如何配对与加解密、投放时设备间如何协商、媒体与元数据是什么格式、设备类型如何区分、封面/歌词/进度/按键如何传递、多设备如何同步。
>
> **证据来源**（详见 [`06-sources.md`](06-sources.md)）：
> - `openairplay/airplay-spec`（Unofficial AirPlay Specification，基于 Apple TV 5.0 / iOS 5.1 / iTunes 10.6 逆向）+ 调研者笔记 [`00-lead-ap1-notes.md`](drafts/00-lead-ap1-notes.md)；
> - Emanuele Cozzi《AirPlay 2 Internals》`https://emanuelecozzi.net/docs/airplay2/`（本机直连失败，经 `web.archive.org` 2024-09 / 2025-01 快照抓取）+ 调研者笔记 [`00-lead-ap2-notes.md`](drafts/00-lead-ap2-notes.md)；
> - 参考实现源码行为：`openairplay/airplay2-receiver`、`metaneutrons/shairplay-rust`（AP2-STATUS.md）、`akustikrausch/airplay2-sender-cpp`（README 的 7 步配方）、`mikebrady/shairport-sync`、`downloads/libraop`。
>
> **置信度**：AP1 骨架 A/B（规范 + 多实现一致）；AP2 线级 B（单逆向站点 + 与 3 个独立实现交叉一致）；标注 C/D 处为单源或未验证。Apple 从未公开 AirPlay 规范（只在 MFi 计划内发布），任何“AirPlay 文档”均为逆向产物。

---

## 1. 结论速览（按调研问题）

| 调研问题 | AirPlay 1（RAOP） | AirPlay 2 |
| --- | --- | --- |
| **设备自动发现** | mDNS/DNS-SD：`_airplay._tcp`（7000）+ `_raop._tcp`（同端口 7000，服务名 `MAC@Name`）；TXT 只有**单组**能力/端口信息；无组/多房间字段 | 同一对服务 + `_airplay-p2p._tcp`（直连）；TXT 扩展出 64 位 `features`、`gid/pgid/hgid/tsid` 组字段、`pi/psi` 配对身份、`rsf`；**可只广播最小 TXT，其余用 `GET /info` 补齐** |
| **加密解密** | 明文 RTSP；音频密钥按 `et` 分四种：`et=1` RSA+AES-CBC、`et=3` FairPlay、`et=4` MFi-SAP（`/auth-setup`）、`et=5` FairPlay SAP v2.5；无控制通道加密 | **全量加密 RTSP**（配对后）+ HomeKit 配对（SRP-6a-3072/SHA-512、Curve25519、Ed25519、TLV8、HKDF-SHA512）+ 音频 RTP 载荷 **ChaCha20-Poly1305**（AAD=Timestamp+SSRC，trailer=tag16+nonce8） |
| **协商流程** | `OPTIONS → ANNOUNCE → SETUP → RECORD`，媒体端口由发送端在 ANNOUNCE/SETUP 协商，接收端监听 7000 | `GET /info(txtAirPlay) → SETUP#1(info/event/timing/keys) → GET /info(补充) → SETUP#2(control/data/audioFormat/shk) → RECORD → SETPEERS → POST /command/feedback`；paused/停止用 `FLUSH`/`TEARDOWN` 区分“保留流/销毁流” |
| **数据格式** | RTP：PT96 音频、PT82/83 timing、PT84 sync、PT85/86 重传；音频 PCM/ALAC/AAC/AAC-ELD（`cn` 声明）；ALAC 默认 44.1k/16/2 | RTP：type 96 realtime（UDP，一包一 RTP）、type 103 buffered（TCP，每包前 uint16 长度前缀）；`audioFormat` 32 位掩码 + `ct` 1/2/4/8/32；AAC/AAC-ELD/OPUS 加入；`spf` 每包帧数（如 352） |
| **设备类型定义** | `am`/`model` 字符串 + `features` 32 位；`sr/ss/ch` 音频参数；`sf` 状态位 | `features` 64 位为主（bit0/1/7/9/18-21/26/27/30/32/40/41/43/46/48/49/50/51/59/60/61 等）+ `model` 前缀 + `flags` 状态位；派生 Subtype（AppleTV/AudioAccessory/ThirdPartySpeaker）与 CanBeRemoteControlled |
| **封面/歌词/进度/按键** | 封面：`SET_PARAMETER image/jpeg`；文本：`application/x-dmap-tagged`（DAAP）；进度：`text/parameters` `progress: start/curr/end`（绝对 RTP ts）；音量：`volume: dB`；按键：**DACP 反向遥控**（`_dacp._tcp` + `/ctrl-int/1/*`）。**无歌词通道** | 同一套 `SET_PARAMETER` 通道 + `RTP-Info: rtptime` 对齐；NowPlaying 可用 bit50 **bplist** 替代 DAAP（覆盖 bit17）；事件用加密 **event channel**（`POST /command` updateInfo）与 `POST /feedback` 心跳；遥控细节见 §8 |
| **多设备协同** | `tsid` tight sync + RTP timing（PT82/83）与 sync 包（PT84）做时钟对齐；Apple 的实现不完全公开 | PTP（`SupportsPTP` bit41）+ RTCP 私有 211/212/215 时间通告；`SETPEERS` 成员表（bplist，IPv4+IPv6 列表）；组 UUID 链 `gid/pgid/hgid`；`audioLatencies` 报每设备延迟 |

**一句话**：**AirPlay 1 = 明文 RTSP + RTP/ALAC + 可选 FairPlay + DACP 遥控**；**AirPlay 2 = 加密 RTSP + HomeKit 配对 + ChaCha20 音频 AEAD + PTP/RTCP 同步 + SETPEERS 多房间**。

---

## 2. 体系与角色

### 2.1 角色与端口

```text
发送端(Sender: iPhone/iPad/Mac/iTunes/第三方)       接收端(Receiver: AppleTV/HomePod/第三方音箱)
   ├─ mDNS 查询 _airplay._tcp/_raop._tcp ──────────▶ 广播服务与 TXT
   ├─ TCP 7000（RTSP/HTTP 混合）──────────────────▶ 控制/事件/配对/元数据
   ├─ UDP 动态端口（SETUP 协商）◀─────────────────▶ 音频 RTP（AP1：发送端→接收端；AP2：同）
   ├─ UDP timing_port / control_port ◀────────────▶ timing(82/83)、sync(84)、重传(85/86)
   ├─ mDNS _dacp._tcp ────────────────────────────▶ AP1 反向遥控（接收端→发送端 3689）
   └─ 屏幕镜像：NTP over UDP 7010/7011；视频 RTP/H.264；AP2 视频走 110/120 流
```

| 端口 | 用途 | 备注 |
| --- | --- | --- |
| 7000/TCP | AirPlay RTSP（`_airplay._tcp` 默认） | 可由 TXT 覆盖；AP2 加密 RTSP 同端口 |
| 7000/TCP（与 `_airplay` **同一端口**） | RAOP RTSP（`_raop._tcp`） | 同一 HTTP/RTSP 服务双发布；49152 只是老固件/Sonos 的 SRV 样本；服务名 `MAC@Name` |
| 3689/TCP | DACP（iTunes 遥控） | `_dacp._tcp`，服务名 `iTunes_Ctrl_<DACP-ID>` |
| 动态 UDP | 音频 RTP | 由 `SETUP` 的 `controlPort`/`dataPort` 协商 |
| 动态 UDP | timing/control | PT82/83/84/85/86；AP2 时由 PTP（319/320）替代 timing |
| 7010/7011 UDP | 屏幕镜像 NTP 客户端/服务端 | Reference ID `'AIRP'`，参考点=镜像会话开始 |
| 319/320 UDP | PTP（AP2，event=319，general=320） | 接收端同时监听 IPv4/IPv6；不绑会致发送端退避 5–11s |

`_raop._tcp` 与 `_airplay._tcp` 由**同一个 HTTP/RTSP 服务**提供、监听**同一端口**（实测通常 7000；49152 是老固件/Sonos 的 SRV 样本，非固定约定）。两服务必须分别发布，缺一发送端不可见。`_raop` 实例名必须是 `<MAC 去冒号大写>@<显示名>`，如 `5855CA1AE288@Apple TV`。

### 2.2 AP1 与 AP2 的本质差异

| 维度 | AirPlay 1（RAOP） | AirPlay 2 |
| --- | --- | --- |
| 控制面 | 明文 RTSP，HTTP Digest（`da=true`） | 配对后**整条 RTSP 加密**（ChaCha20-Poly1305，`N:n_bytes:tag` 帧） |
| 身份/配对 | 无（只有可选 RSA/FairPlay 音频密钥交换） | HomeKit/CoreUtils 配对（TLV8），`pi/psi` 持久身份，PIN 3939 默认 |
| 音频流 | 无缓冲，发送端推流，固定 latency ~2.0–2.25s | realtime(96) 或 buffered(103)，latency 可短至 ~0.5s |
| 同步 | RTP timing/sync 包 + `tsid` tight sync | PTP（IEEE1588/aPTP）+ RTCP 211/212/215 + `SETPEERS` |
| 多房间 | 非设计目标（只有 tight sync 伙伴） | 核心特性（组成员表、组 UUID 链、每设备音量/延迟） |
| 元数据 | DAAP DMAP（`x-dmap-tagged`） | 同 AP1 + bit50 bplist NowPlaying + event channel |
| 遥控 | DACP（`_dacp._tcp`） | HomeKit/CoreUtils 会话内 `POST /command`；第三方接收端通常只能看不能控（见 §8.4） |

> **兼容策略**：AP2 发送端会自动回退到 AP1（plain RTSP）当接收端 `features` 不满足 AP2 条件（如 `srcvers<354.54.6` 无 buffered audio，或未置 bit46/48 无法配对）。第三方接收端要“同时被 iPhone/Mac 识别”，通常做法是**同时发布 `_airplay._tcp` 与 `_raop._tcp`**，让发送端按能力位选路。

---

## 3. 设备自动发现（mDNS / DNS-SD）

### 3.1 服务与 TXT 总览

| 服务类型 | 默认端口 | 谁发布 | 作用 |
| --- | --- | --- | --- |
| `_airplay._tcp` | 7000 | AppleTV/HomePod/第三方接收端 | AP1/AP2 主控制服务；AP2 核心字段都在这里 |
| `_raop._tcp` | 7000（与 `_airplay` 同端口；49152 为老样本） | 同上 | RAOP 音频服务，AP1 发送端优先；服务名 `MAC@Name` |
| `_airplay-p2p._tcp` | 7000 | AppleTV | 点对点（不需同一局域网）场景 |
| `_dacp._tcp` | 3689 | iTunes/Mac/部分设备 | AP1 反向遥控（DACP），服务名 `iTunes_Ctrl_<ID>` |

`_airplay._tcp` TXT 键（AP2 全量，按 [AP-SPEC-1] 与 Emanuele Cozzi 字段表）：

| TXT 键 | 含义 | 类型 |
| --- | --- | --- |
| `deviceid` | 设备 ID（通常 MAC，如 `58:55:CA:1A:E2:88`） | String |
| `features` | **能力位图**，两个 32 位 hex、逗号分隔，**低 32 位在前**（如 `0x5A7FFEE6,0x1C340`） | Int64 |
| `rsf` | required sender features（要求发送端具备的位） | Int64 |
| `flags` | 系统状态位（配对/播放状态，见 §3.3） | Int64 |
| `model` | 设备型号（`AppleTV2,1`/`AudioAccessory1,1`/`One`…） | String |
| `manufacturer` / `serialNumber` | 厂商 / 序列号 | String |
| `fv` / `srcvers` / `osvers` / `protovers` / `vv` | 固件/AirPlay 版本/OS 版本/协议版本/Vodka 版本 | String |
| `pk` | 公钥：AP2 = 32B Ed25519；AP1 = RSA（供 `rsaaeskey`；bit32 置位时不作 FairPlay key） | String |
| `pi` / `psi` | CoreUtils AirPlay / System 配对身份（公钥 UUID） | String |
| `gid` / `pgid` / `hgid` | 组 / 父组 / 家庭组 UUID | String |
| `gpn` | 组公开展示名 | String |
| `igl` / `gcgl` / `pgcgl` | 是否组 leader / 组内是否含可发现 leader / 父组同理 | Bool |
| `tsid` | tight-sync UUID（AP1 紧同步/AP2 组同步） | String |
| `hmid` / `hkid` | householdID / HomeKit home UUID | String |
| `acl` | 访问控制级别 | Int64 |
| `btaddr` | 蓝牙地址 | String |
| `pw` | 是否需要密码 | Bool |
| `sf`（`_raop`） | 系统状态位（同 `flags` 语义） | Int64 |

`_raop._tcp` TXT 键（AP1 音频参数）：

```text
txtvers=1 ch=2 cn=0,1,2,3 da=true et=0,3,5 md=0,1,2 pw=false sv=false
sr=44100 ss=16 tp=UDP vn=65537 vs=130.14 am=AppleTV2,1 sf=0x4
```

| 键 | 含义 | 取值语义 |
| --- | --- | --- |
| `ch` / `sr` / `ss` | 声道 / 采样率 / 位深 | 如 2 / 44100 / 16 |
| `cn` | 支持的音频编码 | 0=PCM, 1=ALAC, 2=AAC, 3=AAC-ELD |
| `et` | 支持的加密/认证 | 0=不加密, 1=RSA(AirPort Express), 3=FairPlay, 4=MFiSAP, 5=FairPlay SAP v2.5 |
| `md` | 支持的元数据 | 0=text(bit17), 1=artwork(bit15), 2=progress(bit16) |
| `da` | 是否需要 HTTP Digest 认证 | true/false |
| `tp` / `vn` / `vs` | 传输 / AirTunes 协议版本 / 服务版本 | `UDP`/`TCP`、65537、130.14 |
| `am` | 设备型号（= `_airplay` 的 `model`） | String |
| `sf` | 系统状态位 | 0x4=transient（见 §3.3） |

- `_airplay.ov`：OS 版本（AP2 真机常见 `15.6`、`26.5`），与 `osvers` 并存。
- `_raop.ft`：features 64 位，编码同 `_airplay.features`：`0x{低32:X},0x{高32:X}`，如 `0x40000a00,0x80300`。
- `pk`：AP2 为 **32B Ed25519 公钥**；AP1/AirPort 为 **RSA 公钥**（供 `rsaaeskey`，长度随实现）。features **bit32**（IsCarPlay/SupportsVolume）置位时，发送端不应从 `pk` 取 FairPlay key。
- features 的 mDNS 编码：两个 32 位 hex 逗号分隔、**低 32 位在前**，第二段可省略（单值即低 32 位；编码规则见 §3.2）。

**真实样本**（Sonos One `_airplay._tcp`，[AP-SPEC-1]）：

```text
acl=0, deviceid=AA:BB:CC:DD:EE:FF, features=0x445F8A00,0x1C340, rsf=0x0,
fv=p20.53.3-71050, flags=0x404, model=One, manufacturer=Sonos,
serialNumber=..., protovers=1.1, srcvers=366.0, pi=<UUID>, gid=<UUID>, gcgl=0, pk=<32B hex>
```

> **TXT 不完整是合法行为**：发送端可先用 mDNS 的最小 TXT 发现设备，再 `GET /info` 取 `txtAirPlay` 补全（§6.1）。第三方接收端实现时，**建议 mDNS 只放稳定字段**（deviceid/features/model/pi/flags），动态字段（volume/progress/name）走 `/info` 与 RTSP。

### 3.2 features 能力位图（64 位）

编码规则：`features=0xAAAAAAAA,0xBBBBBBBB` 中**低 32 位在前**（`0xAAAAAAAA` 是 bit0–31，`0xBBBBBBBB` 是 bit32–63）。例：内部值 `0x1111111122222222` → TXT `"0x22222222,0x11111111"`。

| bit | 属性 | 生效条件 | 含义 |
| --- | --- | --- | --- |
| 0 | SupportsAirPlayVideoV1 | | 视频 v1 |
| 1 | SupportsAirPlayPhoto | | 照片 |
| 5 | SupportsAirPlaySlideshow | | 幻灯片 |
| 7 | SupportsAirPlayScreen | | 屏幕镜像 |
| 9 | SupportsAirPlayAudio | | 音频（**必须有**） |
| 11 | AudioRedundant | | 音频冗余（RFC2198） |
| 14 | Authentication_4 | | FairPlay 认证（`/fp-setup`） |
| 15 | MetadataFeatures_0 | | 接收封面 |
| 16 | MetadataFeatures_1 | | 接收进度 |
| 17 | MetadataFeatures_2 | | DAAP NowPlaying |
| 18–21 | AudioFormats_0..3 | | 音频格式位（PCM/ALAC/AAC/AAC-ELD，见 §4.3） |
| 23 | Authentication_1 | | RSA 认证（**Apple 已禁用**，会报 “Not supported for AirPlay sessions”） |
| 26 | Authentication_8 | `26\|51` | MFi 认证 |
| 27 | SupportsLegacyPairing | | 旧式 PIN 配对 |
| 30 | HasUnifiedAdvertiserInfo | | 统一广播信息（多房间必置） |
| 32 | IsCarPlay / SupportsVolume | 二选一（`!32`） | CarPlay / 支持音量控制 |
| 33 | SupportsAirPlayVideoPlayQueue | | 视频播放队列 |
| 34 | SupportsAirPlayFromCloud | `34 && flags bit6` | 云端播放 |
| 35 | SupportsTLS_PSK | | TLS-PSK |
| 38 | SupportsUnifiedMediaControl | | 统一媒体控制（系统级“正在播放”集成） |
| 40 | SupportsBufferedAudio | `srcvers >= 354.54.6 && 40` | **缓冲音频（type 103）** |
| 41 | SupportsPTP | `srcvers >= 366 && 41` | **PTP 时钟同步** |
| 42 | SupportsScreenMultiCodec | | 屏幕多编解码器 |
| 43 | SupportsSystemPairing | | System 配对 |
| 44 | IsAPValeriaScreenSender | | Valeria 投屏发送端 |
| 46 | SupportsHKPairingAndAccessControl | | **HomeKit 配对 + 访问控制** |
| 47 | SupportsTransientPairing | `48\|43` | 临时配对（HAP transient） |
| 48 | SupportsCoreUtilsPairingAndEncryption | `38\|46\|43\|48` | CoreUtils 配对与（外层）加密 |
| 49 | SupportsAirPlayVideoV2 | | 视频 v2 |
| 50 | MetadataFeatures_3 | | **bplist NowPlaying（覆盖 bit17）** |
| 51 | SupportsUnifiedPairSetupAndMFi | | 统一 pair-setup + MFi |
| 52 | SupportsSetPeersExtendedMessage | | SETPEERS 扩展消息 |
| 54 | SupportsAPSync | | AP 同步 |
| 55/56 | SupportsWoL | `55\|56` | 网络唤醒 |
| 58 | SupportsHangdogRemoteControl | 条件见原表 | 遥控扩展 |
| 59 | SupportsAudioStreamConnectionSetup | `59 && !disableStreamConnectionSetup` | **stream connection 建立音频流**（AP2） |
| 60 | SupportsAudioMediaDataControl | `59 && 60 && !disableMediaDataControl` | 媒体数据控制 |
| 61 | SupportsRFC2198Redundancy | | RTP 冗余（AP2 音频丢包保护） |

派生规则（选择逻辑，[AP2-COZZI]）：

```text
AudioFormats            = supportedFormats | (18|19|20|21)
SupportsAirPlayVideo     = 0|49
SupportsExtendedWHA      = srcvers>=366 && (41|forceAirPlay2NTP) && 40
ThirdPartySpeaker        = 26|51
ThirdPartyTV             = (26|51) && (0|49)
SupportsTransientPairing = 48|43
SupportsKeepAlive        = srcvers>=0.74.25
SupportsCBCSEncryption   = srcvers>=301.44.30 && len(OSversion)>0
SupportsInitialVolume    = !32 && srcvers>=120.2
SupportsMuteCommand      = srcvers>=370.35
```

**多房间最小能力集**（任何 AP2 多房间接收端都应同时声明）：

```text
bit9 SupportsAirPlayAudio
bit11 AudioRedundant
bit30 HasUnifiedAdvertiserInfo
bit40 SupportsBufferedAudio
bit41 SupportsPTP
bit51 SupportsUnifiedPairSetupAndMFi
→ features = 0x40000a00,0x80300   (= 0x8030040000a00)
```

> 注意：第三方音箱（如 Sonos One）实测 `features=0x445F8A00,0x1C340` 不含 bit40/41（无 buffered/PTP），因此对它的 AP2 会话实际走 realtime/AP1 混合路径。**能力位不是“宣称越多越好”**：置了 bit40 却实现不出 type 103，发送端会按缓冲流发送导致问题。

- **反面清单（A，实测）**：纯音频接收端不要置 15/17/23/27/32/50/52/59/60/61，否则发送端发现失败；置 49 会在 SETUP 后立即 TEARDOWN。
- **已知可用集（A）**：纯音频 `0x0001C340405D4A00`（bits 9,11,14,16,18,19,20,22,30,38,40,41,46,47,48）；PIN 配对清 bit47 → `0x00014340405D4A00`；视频/HLS `0x527FFEE6` 且 **bit27 必须 OFF**（否则 iPhone 走 pair-setup/verify，ECDH hash 破坏 FairPlay key）。
- **命名冲突（B/C）**：bit26/30 在不同实现互换——OpenAirPlay 旧表 26=HasUnifiedAdvertiserInfo、30=RAOP；OwnTone/shairplay/ecc 为 26=Authentication_8(MFi)、30=HasUnifiedAdvertiserInfo。以 ecc 为准。

### 3.3 设备状态位 `flags`（statusFlags，20 位）

| bit | 名称 | 说明/观测 |
| --- | --- | --- |
| 0 | ProblemDetected | CarPlay MFi 定义，未见置位 |
| 1 | DeviceNotConfigured | 同上 |
| 2 | AudioCableAttached | AppleTV/AVR/HomePod/AirPort Express 见过 |
| 3 | PINRequired | 需要 PIN 配对 |
| 6 | SupportsAirPlayFromCloud | 云端播放 |
| 7 | PasswordRequired | 需要密码 |
| 9 | OneTimePairingRequired | 需要一次性配对（配对后清除） |
| 10 | DeviceWasSetupForHKAccessControl | 已为 HomeKit 访问控制配置 |
| 11 | DeviceSupportsRelay | 可中继；置位时 iOS 会连它取当前曲目 |
| 12 | SilentPrimary | 静默主设备 |
| 13 | TightSyncIsGroupLeader | tight-sync 组 leader |
| 14 | TightSyncBuddyNotReachable | tight-sync 伙伴不可达 |
| 15 | IsAppleMusicSubscriber | Apple Music 订阅者 |
| 16 | CloudLibraryIsOn | iCloud 音乐库开启 |
| 17 | ReceiverSessionIsActive | 正在接收 AirPlay |

**实测组合**（[AP-SPEC-1]；shairplay-rust AP2-STATUS）

| 状态 | flags |
| --- | --- |
| 未播放（AppleTV 示例） | `0x10644` |
| 正在接收 AirPlay 音频/视频 | `0x30e44`（bit17 置位） |
| 正在接收屏幕镜像 | `0x30644` |
| 本地播放 | `0x10644` |
| transient（未配对，非 PIN） | `0x004` |
| PIN 未配对 | `0x204`（bit9） |
| PIN 已配对 | `0x604`（bit9+10） |
| AppleTV 真机 | `0x18644`（bit9+10，另含其他位） |

> 发送端靠 `flags` 判断“要不要配对/要不要 PIN/会话是否已占用”。第三方接收端**持久化 pairing 后必须清 bit9**，否则 iPhone 每次都会要求配对，体验与实现都会出问题（shairplay-rust 记录）。

### 3.4 设备类型定义（Subtype 判定）

发送端不靠单一字段判断设备类型，而是 `model` 前缀 + `features` 派生：

| 判定 | 条件 | 含义 |
| --- | --- | --- |
| AppleTV | `model` 前缀 `AppleTV` | 机顶盒，支持 video/screen |
| HomePod | `model` 前缀 `AudioAccessory` | 智能音箱，音频为主，支持 PTP/多房间 |
| ThirdPartySpeaker | `HasUnifiedAdvertiserInfo`(bit30) 或 `SupportsUnifiedPairSetupAndMFi`(bit51) | 第三方音箱（本文档重点） |
| ThirdPartyTV | `(bit26\|bit51) && (bit0\|bit49)` | 第三方电视 |
| Unknown | 其他 | 按最小能力集处理 |

另有 `CanBeRemoteControlled = SupportsBufferedAudio(bit40) && !PINRequired(bit3)`——**第三方接收端若置了 bit40 且无 PIN，iPhone 可能把它当作可反向遥控的接收端**，这是实现遥控能力的入口（§8.4）。

### 3.5 发现流程与实现注意

```text
发送端：
1) 同时 query _airplay._tcp 与 _raop._tcp（PTR/SRV/TXT/A/AAAA）
2) 合并两服务 TXT：_airplay 为主，_raop 补 cn/et/md/sf 等音频字段
3) 判断 features 是否满足目标场景（音频/多房间/缓冲/视频）
4) TCP 连 host:7000（或 TXT 指定端口）→ GET /info
接收端：
1) 广播 _airplay._tcp（必须）+ _raop._tcp（推荐，兼容 AP1 与老 iTunes）
2) TXT 放 deviceid/features/model/srcvers/pi/flags；flags 随配对/播放状态动态更新
3) 收到 RTSP 连接后按 §6 流程处理
```

实现注意（B/C 级，来自参考实现踩坑）：
- **`pi`（pairing identifier）必须稳定且 mDNS/`GET /info` 一致**：随机 `pi` 会让发送端每次重新配对，连接建立慢 5–10s（shairplay-rust：由持久 MAC 派生）。
- **同时发布 `_airplay` 与 `_raop` 并在两者给出一致 `sf/flags`**：不一致会让发送端选路抖动。
- **`features` 要真实**：声明 bit40/41 就必须能收 type 103/PTP；只做 realtime 就只置 bit9/11/15-17/30。
- **mDNS 名称冲突**：同一网段多个第三方接收端要用不同 `deviceid` 与服务实例名，否则 Bonjour 自动改名导致 `_raop` 名字 `MAC@Name` 对不上。
- **TXT 长度上限**：单条 TXT 字符串 ≤255B，整体 ≤1300B 左右；不要把大 JSON 放 TXT（放 `/info`）。

### 3.6 AP1/AP2 判别（先看 `_raop.sf`，再看 `_airplay.features`）

> 注：发送端实际做的是“先排服务，再按位挑路径”；下表是把逆向结论整理成判定顺序，供接收端自查/发送端兼容用。

| 检查项 | 结论 | 备注 |
| --- | --- | --- |
| `_raop.et` 含 4 或 5 | 支持 MFi-SAP / FairPlay SAP，仍可能是 AP1 | et=4→`/auth-setup`；et=5=FairPlay SAP v2.5 |
| features bit46/48/43 任一 | 支持 HAP 配对，具备 AP2 控制面 | 46=HK、48=CoreUtils、43=System |
| bit26 或 bit51 | 宣称 MFi 能力 | 命名有历史冲突，见 §3.2 注 |
| bit27 | legacy 配对（FairPlay `ekey`） | 视频/HLS 路线需置位 |
| bit40 且 `srcvers≥354.54.6` | 支持 buffered(103) | 多房间还需 bit41 |
| bit41 且 `srcvers≥366` | 支持 PTP，SETUP 可声明 `timingProtocol=PTP` | 否则回退 NTP |
| `_raop.sf` | `0x004` transient / `0x204` PIN 未配对 / `0x604` PIN 已配对 | 真机 AppleTV 常见 `0x18644`（bits 2,6,9,10,15,16），按 bit 解析 |
| 只有 `_raop` | 纯 AP1（RAOP） | 走 ANNOUNCE+SDP |
| 双服务且 HAP 位置位 | 优先 AP2 配对，失败回退 AP1 明文 | 发送端行为，非协议强制 |

---

## 4. 设备能力与音频格式

### 4.1 `_raop` 音频参数与选择

发送端从 `_raop` TXT 拿到 `cn`（可用编码）、`et`（可用加密）、`sr/ss/ch`（期望采样率/位深/声道），在 `ANNOUNCE` 里把实际 SDP 参数告诉接收端。AP1 典型协商结果：`ALAC 44100/16/2`，`et=0`（不加密）或 `et=3`（FairPlay）。

### 4.2 AP2 `audioFormat` 32 位掩码

`SETUP#2` 的 `streams[].audioFormat` 是位掩码（不是枚举），与 §6.4 的 `ct`（压缩类型）配合：

| bit | 值 | 格式 |
| --- | --- | --- |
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
| 18 | 0x40000 | **ALAC/44100/16/2**（最常见） |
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

### 4.3 `ct` 压缩类型

| ct | 格式 | 说明 |
| --- | --- | --- |
| 1 | LPCM | 未压缩，realtime 场景 |
| 2 | ALAC | 常用（type 96 时由发送端打包未压缩 ALAC 帧） |
| 4 | AAC | AAC-LC |
| 8 | AAC-ELD | 低延迟 AAC（Siri/通话/低延迟场景） |
| 32 | OPUS | HomePod/新版设备 |

---

## 5. 配对与加密

### 5.1 AP1：`et` 各通道与密钥交换

| `et` | 场景 | 密钥交换 | 音频加密 | 置信度 |
| --- | --- | --- | --- | --- |
| 0 | 普通 AirPort Express/第三方 | 无 | 无（明文 ALAC） | A |
| 1 | AirPort Express（RSA） | 发送端用接收端 `pk` 做 RSA-OAEP 封 AES key（`ANNOUNCE` 携带 `rsaaeskey`/`aesiv`） | AES-128-CBC（整块） | B（libraop 源码路径） |
| 3 | FairPlay v3 | `/fp-setup` M1–M6（Apple 私有） | FairPlay 包装的 AES | B |
| 4 | MFi-SAP（第三方 MFi 音箱） | `POST /auth-setup`：Curve25519 ECDH + RSA-1024/SHA-1 签名 | 通常不加密（认证后 ANNOUNCE 不带 `rsaaeskey`） | A |
| 5 | FairPlay SAP v2.5 | SAP=Secure Audio Protocol；**不是**“FairPlay v5”，**也不是** `/auth-setup` | AES | C（第三方难获取） |

加密方式选择顺序（PipeWire 实测）：5 → 4 → 1 → 0，**不是取最大**。

AP1 的关键点：**RTSP 本身不加密**（只有 HTTP Digest 可选），所以抓包能直接看到 ANNOUNCE/SETUP/SET_PARAMETER 的 bplist/文本；音频是否加密取决于 `et` 协商结果。

### 5.2 AP2：HomeKit 配对（HKP）

AP2 复用 HomeKit Accessory Protocol 的配对流程（TLV8），由 bit48（CoreUtils 配对加密）/bit46（HK 配对+访问控制）/bit43（System 配对）声明支持：

```text
pair-setup（M1..M6，一次性，建立长期身份）
  发送端 → 接收端：M1 method=0(Setup)/1(SetupWithAuth)? + identifier
  接收端 → 发送端：M2 salt(16B) + publicKey(SRP, 384B)
  发送端 → 接收端：M3 proof（SRP A + proof）
  接收端 → 发送端：M4 proof（+ MFi 时增加 TLV 0x05 加密数据）
  发送端 → 接收端：M5 encryptedData（Ed25519 签名 + 设备信息 TLV）
  接收端 → 发送端：M6 encryptedData（accessory 签名，含 pi/name 等）
pair-verify（M1..M4，每次会话）
  发送端 → 接收端：M1 publicKey(Curve25519, 32B)
  接收端 → 发送端：M2 publicKey + encryptedData
  发送端 → 接收端：M3 encryptedData
  接收端 → 发送端：M4 encryptedData
  → 双方得到共享 SessionKey（= RTSP 控制通道 / 音频 shk 的基础）
```

密钥学原语与参数（A/B，来自 [AP-SPEC-2] pairing/hkp、参考实现）：

| 用途 | 原语 / 参数 |
| --- | --- |
| SRP | SRP-6a，组 3072-bit，SHA-512；默认配对码 **3939** |
| 密钥协商 | Curve25519 ECDH（X25519） |
| 签名 | Ed25519 |
| 对称 | ChaCha20-Poly1305（控制通道/A RTP AEAD）、AES-128-CBC（部分音频/外层） |
| KDF | HKDF-SHA512 |
| 编码 | HomeKit TLV8（类型 1B + 长度 1B + 值），bplist 用于 RTSP body |

**Transient pairing（临时配对）**：只做 `pair-setup`，不做 `pair-verify`；`EncryptionKey` = **SRP shared secret**。HomePod/MacBook 走这条路（发送端只“临时借用”），PIN 默认 3939。**Normal pairing**：`pair-setup` + `pair-verify`，`EncryptionKey` = 双方协商的 **SessionKey**。

TLV8（`type(1B)+len(1B)+value`）：0 Method、1 Identifier、2 Salt、3 PublicKey、4 Proof、5 EncryptedData、6 State、7 Error、8 RetryDelay、9 Certificate、10 Signature、11 Permissions、13 FragmentData、14 FragmentLast、19 Flags（airplay2_receiver 扩展）、0xFF Separator。
TLV Error：1 Unknown、2 Authentication、3 Backoff、4 MaxPeers、5 MaxTries、6 Unavailable、7 Busy。
端点：`POST /pair-pin-start`、`/pair-setup`、`/pair-verify`、`/pair-add`、`/pair-list`、`/pair-remove`。

**MFi 认证（可选，`/auth-setup`）**：用于 MFi 硬件芯片的第三方设备。M1 用 “Pair Setup with Auth”；M4 除常规 proof 外附加 `TLV 0x05`（`N, ENCRYPTED_DATA_WITH_TAG`），加密密钥 = `HKDF-SHA512(SRP shared key, Salt="Pair-Setup-Encrypt-Salt", Info="Pair-Setup-Encrypt-Info", 32B)`，Nonce=`"PS-Msg04"`；内容为 MFi Signature + MFi 证书（RSA-1024/SHA-1），被签数据 = `HKDF-SHA512(SRP shared key, Salt="MFi-Pair-Setup-Salt", Info="MFi-Pair-Setup-Info", 32B)`。**第三方软件实现拿不到 MFi 私钥，永远无法通过 MFi 认证**（这是 airplay2-receiver 声明“永不实现 MFi”的原因）。

完整 HKDF 标签（`HKDF-SHA512(shared/EncryptionKey, salt, info, L=32)`）：

| 用途 | Salt | Info | 说明 |
| --- | --- | --- | --- |
| pair-setup M5/M6 加密子 TLV | `Pair-Setup-Encrypt-Salt` | `Pair-Setup-Encrypt-Info` | nonce `PS-Msg05`/`PS-Msg06` |
| Controller / Accessory 签名 | `Pair-Setup-Controller/Accessory-Sign-Salt` | `…-Info` | Ed25519 签名输入 |
| pair-verify M2/M3/M4 | `Pair-Verify-Encrypt-Salt` | `Pair-Verify-Encrypt-Info` | nonce `PV-Msg02/03/04` |
| RTSP 控制通道 | `Control-Salt` | `Control-Write/Read-Encryption-Key` | 32B，双向独立 |
| event 通道 | `Events-Salt` | `Events-Write/Read-Encryption-Key` | 32B |
| DataStream（type=130） | `DataStream-Salt` | `DataStream-Output/Input-Encryption-Key` | 32B |

### 5.3 AP2：加密 RTSP 控制通道（关键，不做必被断）

配对（`pair-verify` 或 transient `pair-setup`）成功后，**后续整条 RTSP 连接必须加密**，否则接收端在约 1ms 内断开（airplay2-sender-cpp README 实测）。

帧格式：

```text
+--------+-----------------------------+-----------+
| N (2B) |  ciphertext (N bytes)       | tag (16B) |
+--------+-----------------------------+-----------+
 N = uint16 little-endian，单帧 ciphertext ≤ 1024B（可拆多帧）
 AAD = uint16 LE 的长度前缀本身（2 字节）
 ciphertext = ChaCha20-Poly1305(key, nonce, plaintext, AAD)
 nonce = 4×0x00 || uint64 LE(counter)，counter 从 0 起每帧 +1
```

密钥派生（**两个方向独立**）：

```text
C→S（写入）：HKDF-SHA512(EncryptionKey, Salt="Control-Salt",
                        Info="Control-Write-Encryption-Key", L=32)
S→C（读取）：HKDF-SHA512(EncryptionKey, Salt="Control-Salt",
                        Info="Control-Read-Encryption-Key",  L=32)
```

其中 `EncryptionKey`：transient 路径 = SRP shared secret（64B，必须截断/取用前 32B 作音频 shk）；normal 路径 = pair-verify SessionKey（32B）。

- event 通道由**接收端反向连接**发送端：发送端解密 eventIn 用 `Events-Write-Encryption-Key`、加密 eventOut 用 `Events-Read-Encryption-Key`（与 Control 方向互换）。
- `type=130`（MRP 遥控）另开加密 DataStream TCP：用 `DataStream-Salt` 的 Output/Input key，SETUP 响应 `streams:[{streamID:1,type:130,dataPort}]`；第三方接收端一般拿不到 HomeKit seed，无法借此反向控 iPhone。

### 5.4 AP2：音频 RTP 加密（ChaCha20-Poly1305）

音频 RTP 载荷用 **ChaCha20-Poly1305 AEAD（RFC7539）**：

```text
<12B RTP header> <ciphertext(payload)> <16B Poly1305 tag> <8B nonce tail>
AAD        = Timestamp(4B) || SSRC(4B)     # RTP 头 offset 4..12，共 8 字节
nonce(12B) = 0x00 × 4 || nonce_tail(8B)    # tail 逐包递增
key        = shk（32B）
```

- `shk` 由发送端生成，放在 `SETUP#2` 的 `streams[].shk`（32B），**明文传输**（因为 RTSP 已加密）——所以接收端不需要再走 FairPlay 取音频 key（这是 AP2 相对 AP1 简化最大的地方）。
- AP1 发送端（iTunes/Windows）不支持加密 RTSP 时，走 `ANNOUNCE + RSA AES` 非缓冲流（airplay2-receiver 已实现该兼容路径）。
- **buffered(103) 与 realtime(96) 用同一套 AEAD**，区别只在承载（TCP 长度前缀 vs UDP）与时间戳/缓冲行为。

### 5.5 AP1 的兼容路径（ET=1 RSA AES）

`ANNOUNCE` 的 SDP 携带 `a=rsaaeskey:<base64>`、`a=aesiv:<base64>`；发送端生成 16B AES key + 16B IV，用接收端 `pk`（RSA-2048/OAEP）加密后传。接收端解密得到 key/iv。**修正（A）**：`a=aesiv` 给出的 16B IV 对**所有包固定**；每个音频 RTP 包只对 `data[12:]`（12B RTP 头之后）做 AES-128-CBC 解密，且**每包解密前 reset CBC 上下文**（`aes_cbc_reset`），包间不链接；12B RTP 头明文。不存在“每包载荷前 16B IV”的字段。实现参考：`downloads/libraop`（含 `doc/auth_protocol.html` 说明 AppleTV 配对）、shairplay。

- `ANNOUNCE` 头 `Apple-Challenge: <base64 16B 随机>`；接收端用 RSA 私钥对 `challenge ‖ ip(4B) ‖ hwaddr(6B)` 零填充到 32B 签名（PKCS#1 v1.5，**无 hash OID 前缀**），回 `Apple-Response`；发送端用 mDNS `pk` 验签。
- `a=rsaaeskey` = RSA-OAEP(SHA-1) 加密的 16B AES key；`a=aesiv` = 16B 明文 IV（base64）。

### 5.6 AP2 的另一条路：FairPlay v3（`/fp-setup`）

当接收端置 bit14 `Authentication_4`（如 AppleTV 老固件/部分第三方音箱）时，发送端先走 `/fp-setup` M1–M6 取“FairPlay 上下文”，再用它 **解开 SETUP 里的加密音频 key**（`ekey`/`eiv` 的封装）。openairplay/airplay2-receiver 声称是“首个且唯一 Python 实现的 FairPlay v3 + AES key 解密”（credit @systemcrash），但**不做 FairPlay v2**；许多新设备已不再触发 FairPlay（改用 shk 明文）。

`POST /fp-setup`：`Content-Type: application/octet-stream`，头 `X-Apple-ET: 32`；体为 FPLY 消息（`signature[0..4]="FPLY"`、`major[4]` 仅接受 3、`minor[5]` 0..3、`phase[7]`）。

| phase | 请求 | 响应 | 说明 |
| --- | --- | --- | --- |
| 1 | 16B（`body[14]`=mode 0..3） | 142B | 预置应答按 mode 查表 |
| 3 | 164B key message（`body[12]`=mode<4） | 32B = 12B 固定 FairPlay 头 + 请求体 `[144:164]` 回显 | 保存 164B keymsg |

之后用 keymsg 解 SETUP 的 `ekey`(72B) 得 16B AES key；`session_key` 由 320B 常量流（`STATIC_A(64)‖opened(128)‖SAP_DEFAULT(128)‖STATIC_B(64)`）经 MD5 变体 5×64B 派生。参考 playfair（EstebanKubata 2015，GPL-3.0，非 clean-room；shairplay-rust 用 256 组 golden vectors 校验，可编译期关闭）。

### 5.7 MFi-SAP：`POST /auth-setup`（et=4 设备）

| 方向 | 字节布局 |
| --- | --- |
| 请求 | `mode(1B)` + `Curve25519 公钥(32B)`；mode `0x01`=不加密、`0x10`=MFi-SAP 加密 AES key |
| 响应 | `接收端公钥(32B)` + `int32be 证书长度` + `PKCS#7 DER MFi 证书` + `int32be 签名长度` + `加密签名` |

签名输入 = `接收端公钥 ‖ 发送端公钥`；算法 RSA-1024/SHA-1（Apple 认证 IC）。签名保护：AES-128-CTR，`key=SHA-1("AES-KEY"‖ECDH_shared)[0:16]`、`iv=SHA-1("AES-IV"‖ECDH_shared)[0:16]`。与 HAP `/pair-setup`、FairPlay `/fp-setup` 是三条独立认证链；部分实现只校验 200，随后 ANNOUNCE 不带 `rsaaeskey`（音频不加密）。

---

## 6. 投放协商流程

### 6.1 AP2 完整时序（推荐实现顺序）

```text
发送端                                                              接收端
  |--- 1. mDNS 发现 _airplay/_raop，读 TXT ------------------------->|
  |--- 2. TCP 7000 连接 ------------------------------------------->|
  |    （若 features 要求配对）pair-setup / pair-verify（TLV8）      |
  |<-- 3. 之后所有 RTSP 走加密帧 N:n_bytes:tag ---------------------|
  |--- 4. GET /info  body=bplist{qualifier:[txtAirPlay]} ---------->|
  |<-- 5. 200 bplist{audioLatencies, features, pi, name, model, ...}|
  |--- 6. SETUP#1（会话/事件/时钟）--------------------------------->|
  |        body: ekey,eiv,et, sessionUUID, groupUUID, timingProtocol, |
  |              timingPeerInfo/timingPeerList, ...                   |
  |<-- 7. 200 {eventPort, timingPeerInfo?, timingPort?} --------------|
  |--- 8. TCP 连 eventPort，收/发加密 POST /command (updateInfo) ----->|
  |--- 9. GET /info（无 body，取 initialVolume 等补充）-------------->|
  |<-- 10. 200 {initialVolume,...} ----------------------------------|
  |--- 11. RECORD（**必须在流 SETUP 之前**，event 通道已连）-------->|
  |<-- 12. 200 -------------------------------------------------------|
  |--- 13. SETUP#2（流）{streams:[{type:96|103, ct, audioFormat,     |
  |         shk, spf, controlPort, latencyMin/Max, isMedia}]}         |
  |<-- 14. 200 {streams:[{controlPort,dataPort,type}]} ---------------|
  |--- 15. SETPEERS {members:[IPv4/IPv6...]} ------------------------>|（仅多房间/组）
  |<-- 16. 200 -------------------------------------------------------|
  |--- 17. POST /command {updateInfo / 控制} / SET_PARAMETER ... ---->|
  |--- 18. RTP 音频流（UDP 96 或 TCP 103）-------------------------->|
  |--- 19. 循环 POST /feedback（心跳，长连接保活）------------------>|
  |   暂停：FLUSH  →  TEARDOWN{streams:[{streamID,type}]} 保留流     |
  |   结束：TEARDOWN {}  销毁流                                      |
```

### 6.2 `GET /info` 细节

请求 body（bplist）：`{'qualifier': ['txtAirPlay']}` —— 索要接收端完整 TXT 等价信息。

响应 bplist 关键字段：

| 字段 | 说明 |
| --- | --- |
| `audioLatencies` | 数组，每项 `{audioType?, inputLatencyMicros, outputLatencyMicros}`；实测 type 100/102、`outputLatencyMicros=400000` |
| `features` | int（= features 位图） |
| `deviceID`/`pi`/`name` | 身份与名称（`pi` 必须与 mDNS 一致） |
| `model`/`manufacturer`/`sourceVersion`/`sdk` | 设备信息（`sdk` 如 `AirPlay;2.0.2`） |
| `statusFlags` | 状态位（与 mDNS `flags` 同义）；bit17 `ReceiverSessionIsActive` 在 SETUP 置位、TEARDOWN 清除 |
| `keepAliveLowPower`/`keepAliveSendStatsAsBody` | 心跳策略 |
| `initialVolume` | 第二次 `GET /info`（无 body）返回；dB，`-144`=静音，常见 `-120`/`-100` |
| `txtAirPlay` / `txtRAOP` | data：原始 mDNS TXT 副本（请求 `qualifier:['txtAirPlay']` 时返回） |
| `protocolVersion`/`nameIsFactoryDefault` | 杂项 |

### 6.3 `SETUP` 两次的字段

**SETUP#1（info/event/timing/keys）** 发送端 body 关键键：

```text
deviceID, model, name, osName, osVersion, osBuildVersion, sourceVersion,
sessionUUID, groupUUID, groupContainsGroupLeader, isMultiSelectAirPlay,
senderSupportsRelay, macAddress,
ekey(72B 封装；et=0 时无), eiv(16B), et,
timingPeerInfo, timingPeerList:[{Addresses:[IPv4,IPv6], ID, SupportsClockPortMatchingOverride}],
timingProtocol
```

接收端 200 响应：`eventPort`（TCP 事件通道端口，**发送端必须立刻连上，否则 RTSP 不再继续**）、`timingPeerInfo`、`timingPort`（NTP 模式下开启 timing 通道时返回；PTP 模式不用）。PTP 时 `timingPeerInfo/timingPeerList` 必填。

**SETUP#2（control/data/audio）** 发送端 `streams[]`：

```text
type(96|103|110|120|130), ct, audioFormat, audioMode(default),
shk(32B), spf(如 352), isMedia, latencyMin, latencyMax,
controlPort, supportsDynamicStreamID
```

接收端响应 `streams[]:{controlPort, dataPort, type}`。

- SETUP#1：`et` 实机常见 `0`；`ekey`（legacy FairPlay 封装的音频 key，72B 包裹）/`eiv`(16B)；PTP 模式响应 `timingPort=0`。
- SETUP#2：type=110 用 `streamConnectionID`（十进制无符号）派生视频 key/iv；`audioFormat` 如 `0x40000`=ALAC/44100/16/2；`ct`：1 LPCM、2 ALAC、4 AAC、8 AAC-ELD、32 OPUS。

### 6.4 关键实现坑（来自 airplay2-sender-cpp 生产经验，A/B）

1. **`SETUP` 是 RTSP `SETUP rtsp://host/sessionId`，不是 `POST /setup`**（后者 404）；且 `SETUP` 前必须 `GET /info`。
2. **eventPort 连接顺序**：先 TCP 连 `eventPort`，再在 **stream SETUP 之前** 发 `RECORD`（owntone 顺序）；顺序错了 `RECORD` 会 500、`FLUSH` 455。
3. **音频 `shk` = 配对共享密钥前 32B，无 HKDF**：pair-verify 路径 32B 直接用；HAP transient 路径是 `K=SHA-512(SRP shared secret)` 64B，**必须截断到 32B**（owntone `airplay.c: AIRPLAY_AUDIO_KEY_LEN = 32`）。同一个 shk 既作音频 AEAD key，也放在 SETUP#2 里明文下发。
4. **realtime(96) 必须发“未压缩 ALAC 帧”**（详见 §7.2 位布局）；`audioFormat=0x40000, ct=2, type=0x60`。
5. **keep-alive 就是加密 event channel**：解密接收端推来的 `POST /command (updateInfo)` 并回 200；否则约 **25–30s** 后接收端拆会话。
6. **`POST /feedback` 必须 RTSP/1.0**（不是 HTTP/1.1）。
7. **200 OK 必须极简**：`RTSP/1.0 200 OK\r\nServer: ...\r\nCSeq: ...\r\n\r\n`；多加 `Audio-Latency: 0` 或 `Content-Length: 0` 会导致“连接正常但静音”。
8. **接收端会向发送端 timing/control 端口发无请求 UDP**（类 NTP 时钟同步、重传请求）；Windows 防火墙默认丢弃导致 SETUP 卡死，需放行入站 UDP（VM 用桥接网络）。
9. **`TEARDOWN` 语义**：带 `streams[]` 是“暂停并保留流”，空 body 是“销毁流”；区分错误会让恢复播放失败。

### 6.5 AP1 时序对照

```text
发送端 → 接收端（TCP 7000，`_raop` 同端口）
OPTIONS  → 200 {Public: ANNOUNCE, SETUP, RECORD, ...}
ANNOUNCE → 200   （SDP：m=audio 0 RTP/AVP 96; a=rtpmap:96 AppleLossless; a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100; a=rsaaeskey/aesiv（et=1））
SETUP    → 200   （Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=;timing_port=）
RECORD   → 200   （开始 RTP）
SET_PARAMETER（volume/progress/artwork/dmap）
FLUSH / TEARDOWN
```

AP1 接收端在 `SETUP` 里报 `control_port`/`timing_port`，发送端向这两个端口发 PT84 sync、PT85 重传请求、PT82 timing。

---

## 7. 数据格式

### 7.1 RTP 封装（AP1）

| PT | 端口 | 用途 | 结构 |
| --- | --- | --- | --- |
| 82 | timing_port | timing 请求 | 8B RTP 头（无 SSRC）+ 3×NTP 时间戳 |
| 83 | timing_port | timing 应答 | 同上；用于 offset/delay 计算 |
| 84 | control_port | 时间同步 | 8B RTP 头（Marker 置位，无 SSRC）+ 8B 当前 NTP + 4B 下一音频 RTP timestamp；**每秒一包** |
| 85 | control_port | 重传请求 | 8B 头 + 2B 首丢序号 + 2B 数量 |
| 86 | control_port | 重传应答 | 8B 头 + 2B 序号 + 完整音频 RTP 包 |
| 96 | data_port | 音频 | 12B RTP 头（可含扩展）+ 载荷 |

- sync(84) 把“RTP 时间轴”映射到“NTP 墙钟”——多设备同步与本地播放对齐的基础。
- timing(82/83) 每 3 秒一次，得到发送端-接收端时钟 offset/delay。
- retransmit(85/86)：接收端发现丢包后按序号请求，发送端重发完整 RTP 包（AP2 里对应 RTCP 213/214）。

### 7.2 AP2 realtime(96) 的 ALAC 帧位布局

`type=96` 时发送端发**未压缩 ALAC 帧**（MSB-first 位流）：

```text
3 bits  stereo-CPE = 1
4 bits  0
12 bits 0
1 bit   hasSize = 0
2 bits  0
1 bit   isNotCompressed = 1
352 × { L 16bit, R 16bit }   (共 1408 字节)
3 bits  END = 7
byte-align
```

- 每包 352 帧（`spf=352`），44.1kHz 下约 7.98ms/包；48kHz 下约 7.33ms/包。
- `audioFormat=0x40000`（bit18 ALAC/44100/16/2）+ `ct=2`。
- 通道顺序/位序错了会“有连接、有包、但全是噪声/静音”。

### 7.3 AP2 buffered(103) 与 TCP 承载

- `type=103`：**RTP over TCP**，每 RTP 包前加 **uint16 大端长度前缀**；接收端按 RTCP/timing 计算 playout 时间，做定时缓冲播放（适合音乐，不是低延迟）。
- realtime(96)：RTP over UDP，一 UDP 包一 RTP 包。
- 110/120：屏幕/视频流（§10）。

### 7.4 RTCP（Apple 私有类型）

8B RTCP 头（V=2, P=0, M 位、PT、Length）。私有 PT：

| PT | 方向 | 用途 |
| --- | --- | --- |
| 211 | C→S | 时间请求（NTP 模式） |
| 212 | S→C | 时间应答 |
| 213 | C→S | 重传请求（对应 AP1 PT85） |
| 214 | S→C | 重传应答 |
| 215 | S→C | 时间通告（RTP Time Remote / net / RTP Time / time base） |

### 7.5 时间同步（AP2 = PTP）

- 接收端置 bit41 时，发送端与接收端走 **PTP（IEEE 1588/aPTP）**：Sync/Follow_Up/Announce 报文，收端用 `OffsetSmoother` 平滑 offset，`PtpAnchor` 记录锚点。
- 端口 319（event）/320（general），IPv4+IPv6 双绑；不绑 319/320 会因 ICMP port-unreachable 让发送端退避 5–11s（shairplay-rust 实测）。
- PTP 替代 AP1 的 RTP timing(82/83)：`timingProtocol` 字段在 SETUP#1 里声明；NTP 模式则接收端返回 `timingPort`。
- 音频 playout：收端根据 PTP 锚点 + RTP timestamp 算出“该包应在何时播放”，多设备因此对齐（shairport-sync 还依赖外部 NQPTP 程序）。

- 角色：AP2 多房间里通常**接收端**（HomePod/AppleTV）是 PTP grandmaster；发送端只单向采样 `Sync/Follow_Up`（HomePod 不回 `Delay_Req`），offset 逐包取。
- PTP 时钟域基于接收端 uptime（非墙钟）；Apple 设备在 NTP-realtime 会话里可能“有连接、无声音”（静音），NTP 只适合 legacy AP1/镜像。
- 一台主机同一时刻只能有一个进程绑 UDP 319/320（需 root 或 CAP_NET_BIND_SERVICE）；绑不上会退化/回退 NTP（shairport-sync 需先起 NQPTP）。
- PTP 会话由 Sync/Follow_Up + `PtpAnchor` 算 playout；NTP 会话的 RTCP 211/212 只是时间请求/应答，不提供播放锚点。

---

## 8. 元数据、封面、进度与按键事件

### 8.1 通道总表

| 数据 | AP1 载体 | AP2 载体 | 备注 |
| --- | --- | --- | --- |
| 曲目文本 | `SET_PARAMETER` `application/x-dmap-tagged`（DAAP/DMAP） | 同 AP1；或 bit50 的 **bplist NowPlaying** | DMAP 键：`dmap.itemname`（歌名）、`daap.songartist`、`daap.songalbum` |
| 封面 | `SET_PARAMETER` `image/jpeg`（原始 JPEG，示例 34KB） | 同 AP1 | 是否支持看 `md` bit15 / features bit15 |
| 进度 | `SET_PARAMETER` `text/parameters` `progress: start/curr/end` | 同 AP1（采样/帧计数，绝对 RTP ts） | `position = (curr-start)/rate`，`duration = (end-start)/rate` |
| 音量 | `SET_PARAMETER` `text/parameters` `volume: -20.000000`（dB；-144=静音） | 同 AP1；`GET_PARAMETER volume` 可读回；初始音量在 `/info` 的 `initialVolume` | 范围约 -30..0 dB |
| 事件/控制 | AP1：反向 DACP（接收端→发送端 3689） | AP2：加密 event channel 的 `POST /command`（updateInfo/控制） | 见 §8.4 |
| 歌词 | **无标准通道** | **无标准通道** | 见 §8.3（重要结论） |
| 视频/照片 | 视频：`POST /play` + HLS（`/playback-info`）；照片：`PUT /photo` | 视频流 110/120；照片同 AP1 | 取决于 features bit0/1/49 |

`SET_PARAMETER` 的 `RTP-Info: rtptime=<n>` 头表示“该元数据从哪个 RTP 时间点开始有效”，用于音画/歌词时间对齐（progress 也靠它锚定）。

### 8.2 封面与进度（实现细节）

```text
SET_PARAMETER /rtsp://... RTSP/1.0
CSeq: 42
Content-Type: image/jpeg
Content-Length: 34816
RTP-Info: rtptime=1234567890

<JPEG bytes>
```

```text
SET_PARAMETER
Content-Type: text/parameters

progress: 1146221540/1146549156/1195701740
```

`progress` 三个值都是**绝对 RTP 时间戳**（不是秒）：`start`=曲目起点、`curr`=当前播放点、`end`=终点。因此进度条的更新依赖 RTP 时间轴，与音频包严格同源——不会出现“进度与声音不同步”。

### 8.3 歌词（明确结论，C/D 级）

- **AirPlay 1/2 均无标准歌词通道**：openairplay spec 与 Emanuele Cozzi 文档、四份参考实现（airplay2-receiver、shairplay、shairplay-rust、shairport-sync）都没有“lyrics”字段/命令。
- 个别设备（Apple TV/HomePod）的歌词来自 **Apple Music 应用自身 + iCloud/账号**，不是 AirPlay 协议承载。
- 第三方桥接若需要歌词：只能从发送端应用侧（MediaSession/MRP/自建通道）拿，不能指望 AirPlay 协议。
- **标注为 D（协议未定义）**，不是“尚未逆向出来”。

### 8.4 按键/遥控（方向与限制）

**AP1：DACP 反向遥控**（接收端 → 发送端）：

1. 发送端在 RTSP 头带 `DACP-ID`（64 位 DACP 服务 ID）与 `Active-Remote`（认证 token）即宣告“可被遥控”；
2. 接收端浏览 `_dacp._tcp`（服务名 `iTunes_Ctrl_<DACP-ID>`，端口 3689）；
3. 向 `http://<host>:3689/ctrl-int/1/<command>` 发 GET，带 `Active-Remote` 头（无需额外配对）；
4. 成功返回 `HTTP/1.1 204 No Content`。

命令集：

```text
beginff, beginrew, mutetoggle, nextitem, previtem, pause, playpause,
play, stop, playresume, shuffle_songs, volumedown, volumeup
```

DACP 还承载“设备→发送端”的查询式上报：`GET /ctrl-int/1/setproperty?dmcp.device-volume=<float dB>` 与 `device-prevent-playback=1/0`，用于音量回显与“音源被切换”检测（`dmcp` 为设备侧拼写，部分日志写作 `dcmp`）。

**AP2：事件通道 + 遥控限制**：

- 加密 event channel 上接收端会推 `POST /command`（如 `updateInfo`），发送端解密并回 200——既是保活也是事件；
- 但 **第三方 AP2 接收端不能反向控制 iPhone**：
  - MRP（Media Remote Protocol）type 130 需要 HomeKit seed；
  - Companion-link 需要同 Apple ID；
  - AP2 下 iPhone 不发 `Active-Remote`，DACP 路径失效（AP1 则完整可用）；
- 因此“AirPlay 设备虚拟成 MiPlay 音箱/反过来”时，**按键方向只能在 AP1/DACP 或对端协议里解决**，AP2 没有等价开放通道。

---

## 9. 多设备协同（多房间）

### 9.1 组模型

- **组 UUID 链**：`gid`（当前组）、`pgid`（父组，用于多级）、`hgid`（家庭组）、`tsid`（tight sync）；`gpn` 组名，`igl/gcgl` 是否 leader/含可发现 leader。
- **`SETPEERS` 成员表**：发送端把组内所有设备地址（IPv4+IPv6 字符串数组）通过 bplist 发给每个成员；接收端据此建立组内会话与同步关系。组变化时重发（Content-Type `/peer-list-changed`）。
- **组 leader**：`igl=1` 的设备通常是发起同步的锚点；`pgcgl/pgid` 表达“父组”。

### 9.2 时钟与延迟

- AP2：PTP（bit41）提供精确时钟；`SETUP#1` 的 `timingPeerInfo/timingPeerList` 交换 PTP 身份与地址；RTCP 211/212 时间请求/应答、215 时间通告补齐。
- 每设备延迟：`GET /info` 的 `audioLatencies`（`inputLatencyMicros`/`outputLatencyMicros`）+ `SETUP#2` 的 `latencyMin/latencyMax`；发送端据此为每台设备选缓冲量（HomePod 类设备延迟通常显著高于第三方音箱）。
- AP1：RTP timing(82/83) + sync(84) + `tsid` tight sync；精度与功能都弱于 AP2（Apple 未完全公开，第三方实现按自身时钟对齐）。

- 同步细节（grandmaster 归属、单向取样、NTP 静音、319/320 单进程绑定）见 §7.5。

### 9.3 媒体策略

- AP2 buffered(103) 允许每设备独立 playout 定时（音乐型多房间）；realtime(96) 用于低延迟/系统音，不做长缓冲。
- 音量分“组总音量”与“单设备音量”两级（`SET_PARAMETER volume` + `/command`），`db` 值 -144..0。
- 状态事件（暂停/切歌/进度）通过 event channel 广播到组内，接收端各自维护 UI。

### 9.4 与 MiPlay 的对照（详见 05 章映射表）

| 维度 | AirPlay 2 | MiPlay |
| --- | --- | --- |
| 时间基准 | PTP + RTCP 215 + `audioLatencies` | 发送端组时间线 + 40B UDP 校时 + `TIME_OFFSET` |
| 成员管理 | `SETPEERS`（bplist 地址表）+ 组 UUID 链 | 8899 组命令 + 共享 AAC/PTS 时间线（上限 63） |
| 每设备编码 | 可协商不同 audioFormat/缓冲 | 组内统一 AAC-LC/ADTS/TS |
| 严格同步 | 设计目标（ms 级） | 不承诺（实测为“接近不严格”） |

---

## 10. 屏幕镜像与视频（补充）

### 10.1 type 110（屏幕镜像）

- `SETUP#2` 里 `type=110`，视频 H.264（`SupportsScreenMultiCodec` bit42 时可用 HEVC 等），**AES-128-CTR** 加密；
- 视频 key 派生（UxPlay 路线，feature set `0x527FFEE6`、bit27 关闭 legacy pairing）：
  - iPhone 跳过 pair-setup/pair-verify，SETUP 直接带 `ekey`(72B)；
  - `aeskey = FairPlay_unwrap(keymsg_164, ekey_72) -> 16B`；
  - `key = SHA-512("AirPlayStreamKey" || decimal(streamConnectionID) || aeskey)[0:16]`；
  - `iv  = SHA-512("AirPlayStreamIV"  || decimal(streamConnectionID) || aeskey)[0:16]`；
  - `streamConnectionID` 用**无符号十进制**（PRIu64）格式化。
- 时间同步：NTP over UDP 7010（客户端）/7011（服务端），参考点 = 镜像会话开始；Reference ID `'AIRP'`，stratum=1，每 3 秒一次。
- HTTP 侧：`POST /stream`（或 `/stream.xml`）建立镜像会话，`GET /stream.xml` 取参数。

TCP 镜像流：每包 = **128B 头 + 可选 payload**（前 64B 有效）：

| 偏移 | 字段 | 取值/说明 |
| --- | --- | --- |
| 0..4 | payload size | uint32 LE |
| 4..6 | payload type | `0x0000` 加密非 IDR VCL；`0x0010` 加密 IDR(type5)；`0x0100` 未加密 SPS(7)+PPS(8)；`0x0200` 旧协议心跳（无 payload，每秒）；`0x0500` streaming report（每秒） |
| 6..8 | option | `0x0000` 加密/streaming report；`0x1e00` AirMyPC 旧协议；`0x1601`/`0x5601` H.264 SPS+PPS；`0x1e01`/`0x5e01` H.265 SPS+PPS |
| 8..16 | 时间戳 | uint64，UxPlay 按 NTP 时间戳解析（`raop_ntp_timestamp_to_nano_seconds`） |
| 16..128 | 图像尺寸 | SPS/PPS 包在 `packet[16:127]` 携带 width/height |

payload 内每个 NAL 前有 **4B 大端长度前缀**，需替换为 Annex-B 起始码 `00 00 00 01`；加密 payload 用 AES-128-CTR、长度不变，且 CTR 是**跨包连续密钥流**（保留未满 16B keystream 残余），不是每包 reset。

- 128B 头 `packet_type=1`（CodecData）：payload `[4:8]=="hvc1"` → HvcC（HEVC），否则 AvcC（H.264）；类型 0/4096 才是加密视频 payload，仅这两类走解密。
- 视频 key 完整派生（A）：`eaesKey = SHA-512(fairplay_key(16B) ‖ ecdh_shared(32B))[0:16]`（完整 FairPlay+ECDH 路径）；`key/iv = SHA-512("AirPlayStreamKey/IV" ‖ decimal(streamConnectionID) ‖ seed)[0:16]`，`seed`=eaesKey 或音频 AES key。
- 已知测试向量（A）：seed=00..0f、id=1234567890 → key=`69d267de5cd56e2d2cda2f2d9fc1d5d5`、iv=`ebb81481e427947b5298263fda24fcb9`。

### 10.2 type 120（video relay / HLS）

- SETUP 只带 `{"type":120}`，真正的视频 URL 通过后续 RTSP `POST /play` 的 HLS URL 转发（`/playback-info` 查询进度/状态）；
- 接收端做 HLS 拉流而不是收 RTP；airplay2-receiver 未实现这条路径（只记录）。

---

## 11. 未解缺口与更正记录

### 11.1 缺口（按影响排序）

| # | 缺口 | 影响 | 建议 |
| --- | --- | --- | --- |
| 1 | Apple 官方规范不存在 | 所有字段语义都来自逆向，固件升级可能变化 | 以实测为准，版本号入配置 |
| 2 | HAP 配对 M1–M6 的**精确 TLV 序列/错误码** | 自研配对层易在 M4/M6 失败 | 用 `pair_ap`（ejurgensen）或 shairplay-rust 的 17 组验证向量 |
| 3 | AP2 buffered 的**精确 playout 算法** | 缓冲流做不好会卡顿/漂移 | 参考 shairport-sync + NQPTP 实现 |
| 4 | PTP profile 细节（domain、announce 周期、clock class） | 与 Apple 设备互通 | 抓包 iOS↔HomePod 的 PTP 报文 |
| 5 | 屏幕镜像 110 的完整 H.264 参数集/帧边界 | 自研镜像接收端难 | 用 UxPlay 路线 + UxPlay 源码 |
| 6 | 遥控能力在 AP2 开放度 | 第三方接收端无法反向控 iPhone | 只能依赖 AP1 DACP 或对端协议 |
| 7 | `features` 位的新增位（>61）语义 | 新固件行为变化 | 灰度：只信已知位，未知位忽略 |
| 8 | 加密 RTSP 的 chunk 分片边界（>1024B 如何切） | 大 bplist（SETPEERS）需要分片 | 参考 airplay2-sender-cpp/owntone 实现 |
| 9 | `rhd`/`provides`/`cl`/`bt` 等 TXT 键语义 | 误判能力 | 未知键忽略；检索词 `AirPlay TXT rhd provides cl bt` |
| 10 | `_device-info._tcp` 的 model 全集 | 设备类型判定 | 现仅知 `model=J105aAP`=AppleTV6,2（ATV 4K）；B（pyatv #533） |
| 11 | AP2 type110 镜像 SETUP 完整字段（PTP/ekey/eiv/timestampInfo） | 自研镜像接收端 | 抓 iOS→Mac 会话对照 FDH2 `src/mirroring.md` |
| 12 | AP2 组 UUID 语义与 leader 选举（gid/pgid/igl/gcgl） | 组管理 | 抓 ATV 进出组时 mDNS（C） |
| 13 | 多房间播放启动锚点线级格式 | 严格同步 | 参考 shairport-sync/NQPTP、MA（C） |
| 14 | RTCP 215 `time announce` 完整布局 | PTP 时间通告 | 对照 ecc `rtcp/` 猜测字段（D） |
| 15 | MFi 开启时 AP2 实时音频是否 AES-CBC | 加密实现 | 需真机（D） |
| 16 | AP1 多设备同步精度 | 桥接对齐 | 无公开量化（D） |
| 17 | statusFlags bit4/5/8/18/19 语义 | 状态判定 | 未知位忽略（D） |
| 18 | type=130（MRP）bplist 完整格式 | AP2 反控 | 需 HomeKit seed，仅记录（D） |

### 11.2 更正记录

1. **`POST /setup` 不是会话 SETUP**：正确是 RTSP `SETUP rtsp://host/sessionId`；`POST /setup` 返回 404（airplay2-sender-cpp 实测）。
2. **200 OK 不要加额外头**：`Audio-Latency`/`Content-Length` 会导致静音（同上）。
3. **“AP2 一定用 FairPlay”不成立**：新设备/新固件多用 shk 明文（SETUP#2 内）；FairPlay v3 只在部分设备触发。
4. **“AirPlay 支持歌词”不成立**：协议无歌词字段（§8.3）。
5. **`flags=0x18644` 不是标准值**：是 AppleTV 真机组合（bit9+10+…），不要硬编码判断设备类型，应按 bit 解析。
6. **AP1 `et=5` 不是“FairPlay v5”**：是 FairPlay SAP v2.5（SAP = Secure Audio Protocol）。
7. **`_raop._tcp` 端口不是固定 49152**：与 `_airplay._tcp` 同一 HTTP/RTSP 服务端口（实测多为 7000），49152 只是老固件/Sonos 的 SRV 样本。
8. **AP1 `et=4` 与 `et=5` 不可混淆**：et=4 = MFi-SAP（`/auth-setup`），et=5 = FairPlay SAP v2.5；旧版本把 `/auth-setup` 记在 et=5 下是错的。
9. **AP1 AES-128-CBC 不是“每包前 16B IV”**：IV 固定取 SDP `a=aesiv`，每包解密前 reset CBC 上下文，12B RTP 头明文（UxPlay `raop_buffer.c` 证实）。
10. **AP2 音频 AEAD 包尾顺序是 tag 后 nonce**：`[12B RTP][密文][16B tag][8B nonce tail]`；旧表把 nonce 写在 tag 之前是错的。

---

## 12. 对实现者的最小可行路线

**写 AirPlay 发送端（投到第三方接收端/AppleTV）**

1. mDNS 发现 + 解析 features/flags；2. 若目标支持 bit48 走 HomeKit 配对（或 transient），否则 AP1 明文；3. 配对后**先实现加密 RTSP 帧**（`N:n_bytes:tag`，双向独立 key/counter）；4. `GET /info` → `SETUP#1` → 连 eventPort → `RECORD` → `SETUP#2`（shk/audioFormat/spf）；5. 按 §7.2 打包未压缩 ALAC（或按 ct 选 AAC）；6. 处理 event channel 的 `POST /command` 回 200；7. 注意 §6.4 的 9 个坑。

**写 AirPlay 接收端（被 iPhone/Mac 投放）**

1. 发布 `_airplay._tcp` + `_raop._tcp`，`features` 真实、`pi` 稳定、`flags` 动态；2. 实现 RTSP 服务器（明文 + 可选加密）；3. 配对（HKP TLV8 + SRP/Curve25519/Ed25519，或至少 transient）；4. `SETUP#1/#2` 响应 eventPort/controlPort/dataPort；5. 收 RTP 解密（ChaCha20-Poly1305）；6. 实现 `SET_PARAMETER` 元数据/封面/进度/音量；7. 多房间先做 `SETPEERS` 解析与 PTP 客户端，再谈同步精度。

> 与 MiPlay 的互操作/桥接映射见 [`05-bridge-and-gaps.md`](05-bridge-and-gaps.md)；开源实现选型见 [`01-airplay-implementations.md`](01-airplay-implementations.md)。

---

**本章证据限制**：Apple 无公开规范；本章所有“协议事实”均来自第三方逆向与参考实现，其中 AP2 内容主要基于 Emanuele Cozzi 2024–2025 笔记（iOS 13.x/AirPlay 366–409 时代）与 3 个独立实现交叉验证。协议随固件变化，落地前应以目标设备实测为准。
