---
doc_id: bridge-and-gaps
title: AirPlay ↔ MiPlay 双向桥接：能力映射、缺口清单与实现路线
audience: AI agent / 协议实现者
status: v1
updated: 2026-11-18
confidence_scale: A | B | C | D
---

# AirPlay ↔ MiPlay 双向桥接：能力映射、缺口清单与实现路线

> **本章回答**：要把 AirPlay 世界（iPhone/Mac/HomePod/Apple TV）与小米妙播世界（小米手机 + 小爱音箱/小米电视/全屋音箱）连起来，有哪些方向、每个方向必须映射什么、哪些东西**根本映射不过去**、以及按什么顺序实现最省力。
>
> 前置阅读：协议细节在 [`02-airplay-protocol.md`](02-airplay-protocol.md) 与 [`04-miplay-protocol.md`](04-miplay-protocol.md)；实现选型在 [`01-airplay-implementations.md`](01-airplay-implementations.md) 与 [`03-miplay-implementations.md`](03-miplay-implementations.md)。本章只做**跨协议映射与工程决策**，不重复线级字段。

---

## 0. 结论速览

1. **两个方向的难度完全不对称**：
   - **MiPlay 手机 → AirPlay 设备**（方向 A）：桥接器扮演「MiPlay 音箱（接收端）」+「AirPlay 发送端」。MiPlay 接收端侧只需实现 legacy-clear 8899 + 反向 WFD + AAC/TS 接收（`CastFabric`/`MiPlayForWindows` 已证可行，B）；AirPlay 发送端侧有 `libraop`（AP1，MIT）与 `pyatv`/`airplay2-sender-cpp`（AP2）可直接用。**推荐先做**。
   - **AirPlay 源 → 小米音箱**（方向 B）：桥接器扮演「AirPlay 接收端」+「MiPlay 发送端」。AirPlay 接收端有成熟开源（`shairport-sync`/`libraop`，B）；**MiPlay 发送端是全报告最大风险点**——唯一公开实现是逆向出来的 `MiPlayForWindows`（无 LICENSE，C 级证据），且「官方 post-auth 首命令」在 S12/LX06 真机上仍未知（D，见 04 §9.1）。建议放到 P2，且必须先真机打通 8899 后认证序列。
2. **能完整映射的只有「音频 + 基础传输控制 + 音量」**：播放/暂停/恢复/关闭/音量在 MiPlay 有命令号（`0x0004/0x0006/0x0002/0x000c`，A 级命令号 + C 级行为），AirPlay 侧由 RTSP（`SET_PARAMETER`/`/command`/DACP）承载。
3. **封面/歌词/进度/按键事件是「结构性不可映射」而不是「还没做」**：
   - **歌词**：AirPlay 没有任何歌词通道（02 §8，D 级负证据）；MiPlay 亦无公开歌词通道（04 §7.7）。**两端都没有 → 桥接无从映射**。
   - **封面**：AirPlay 有（`image/jpeg`/`image/png`，A）；MiPlay 的 `0x0012 SetMediaInfo` 带 `mCoverUrl`（URL）/`mArt`（内联 base64，带屏设备实测 WebP）字段（04 §7.2/§7.6，B），但**仍无真机端到端成功样本**（C/D）。方向 A（MiPlay→AirPlay）可透传；方向 B（AirPlay→MiPlay）只能「尽力而为」。
   - **进度**：AirPlay AP1 用 `text/parameters: progress: start/curr/end`（绝对 RTP ts，A）；AP2 用 event channel 的 `updateInfo`/now-playing（B）。MiPlay 有 `0x0056 SetPosition`/`0x0010 GetPosition`（命令号 A/B，往返语义 C）、`0x0022` 通知承载 `first-audiopcm`/`state`/`mediaInfoEx`（B）。
   - **按键/遥控**：AirPlay AP1 的 DACP 反向控制完整可用（A），但 **AP2 下第三方接收端无法反向控制 iPhone**（MRP/companion-link/DACP 三代通道都需 Apple 私有信任，B）；MiPlay 没有「接收端 → 手机」的按键回传证据（D）。**跨协议遥控只能是「桥接器本地控制」，不能指望透传到手机 UI。**
4. **多设备协同两边机制完全不同，无法互相「加入组」**：AirPlay 2 是 Apple 主导的 leader/group（组 UUID + PTP 对齐，02 §9）；MiPlay 是「发送端做时钟主 + 组级共享 TIME_OFFSET/RTP 起点 + AU 写完成栅栏」的松同步（04 §8）。桥接只能做**单点桥接 + 本地多设备扇出**（一个逻辑流同时投给 N 个 AirPlay 设备/N 个小米音箱），不能把小米音箱变成 AirPlay group member，反之亦然。
5. **最大工程价值落在「元数据缓存与再分发层」**：AirPlay 侧元数据丰富（DMAP/JPEG/进度/DACP），MiPlay 侧贫瘠；桥接器应把 AirPlay 元数据当权威源缓存并（在目标协议允许时）下发，同时在本地 UI/API 暴露完整 now-playing，而不是指望目标协议承载。
6. **延迟预算**：AP1 源协商 latency ≈ 2.0–2.25 s，AP2 ≈ 0.5 s（`shairport-sync` README，B）；MiPlay 侧按发送端常量：`TIME_OFFSET` 默认 **1 000 000 µs**（其他网络类）/ **800 000 µs**（5 GHz 类）/ **0 µs**（系统音频类），可配范围 **0–2 000 000 µs**；启动预缓冲 **14 AU = 298.7 ms**（迟到成员 47 AU = 1 002.7 ms），编码器输入窗口 12 AU = 256.0 ms（0.2.4.48 起；旧 16 AU = 341.3 ms），采集缓冲 40 ms（`.research/mpfw/docs/miplay-tablet-output-timestamps.md`、`src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:99-103`，A/B）。方向 A 总延迟量级 ≈ **1.0–1.6 s**，方向 B ≈ **2–3 s**（AP 接收缓冲 + AAC 编码 + MiPlay 预缓冲）。两者都属「可接受但不适合视频对口型」。
7. **许可证是这个项目的硬约束**（01 §6.5、03 §7）：方向 A 可用 MIT（libraop）+ Apache-2.0（goplay2/airplay2-sender-cpp）；方向 B 的 MiPlay 发送端没有可复用代码，必须自己写（可参考 `MiPlayForWindows` 只读、`CastFabric` MIT 只覆盖接收端旧式路径）。

---

## 1. 角色与方向定义

AirPlay 与 MiPlay 都是「源（source）主动投给接收端（sink）」模型，但**谁是源、谁发起媒体连接**不同：

| 协议 | 发现 | 控制连接发起者 | 媒体连接方向 | 时钟基准 |
| --- | --- | --- | --- | --- |
| AirPlay 1（RAOP） | 源搜 `_raop._tcp` | 源 → 接收端 RTSP 5000 | 源 → 接收端 UDP（音频）/TCP | 接收端 NTP，源协商 latency |
| AirPlay 2 | 源搜 `_airplay._tcp`/`_raop._tcp` | 源 → 接收端 RTSP 7000（加密） | 源 → 接收端 UDP(96)/TCP(103) | 接收端/组 PTP |
| MiPlay | 源搜 `_mi-connect._udp`（+`_lyra-mdns`；5355 `_miplay_lan._tcp` 为 **C 级待验证**，见 04 §2.4） | **接收端（音箱）→ 源 TCP 8899**（先发挑战） | **接收端反向回连源**的 3 条 TCP（WFD RTSP） | 源做时钟主（`TIME_OFFSET`） |

由此得到四种桥接形态：

| 编号 | 形态 | 桥接器角色 | 场景 | 难度 |
| --- | --- | --- | --- | --- |
| **A** | MiPlay 手机 → AirPlay 设备 | MiPlay **sink** + AirPlay **source** | 小米手机妙播投到 HomePod/Apple TV/支持 AP 的功放 | 中（MiPlay sink 需反向 WFD + AAC 解码；AP source 有成熟库） |
| **B** | AirPlay 源 → 小米音箱 | AirPlay **sink** + MiPlay **source** | iPhone 音乐投到小爱音箱/全屋 | 高（MiPlay source 无可靠开源 + post-auth 序列未解） |
| **C** | 双接收并存 | AP sink + MiPlay sink | 一个盒子同时可被两种生态发现（本仓库 MiAirPlay 形态） | 中（两套发现/端口/时间基准共存，资源与 mDNS 冲突需处理） |
| **D** | 双发送扇出 | AP source + MiPlay source | 一个本地媒体流同时推给 AirPlay 与小米设备（多协议广播） | 中高（两套同步模型都只能「各自本地对齐」，无跨协议组） |

> 本仓库 `miair_play` 当前定位接近 **C + A 的组合**：把局域网 AirPlay 设备虚拟成小米妙播音箱（MiPlay sink 侧），再把收到的音频/元数据投给 AirPlay 设备（AP source 侧）。本章的 A/B 路线对 C 形态同样适用——C 只是把两条链路放进一个进程。

---

## 2. 八维度对照总表

> 用户调研问题逐项对照；每行「桥接可行性」是本章核心结论。

| 维度 | AirPlay 1 | AirPlay 2 | MiPlay | 桥接可行性 |
| --- | --- | --- | --- | --- |
| **自动发现** | mDNS `_raop._tcp`（TXT：`ch/cn/et/md/sr/ss/vs/vn/sf/am`），`_airplay._tcp`，`_dacp._tcp` | 同上 + `_airplay-p2p._tcp`；TXT 增 `pi/pk/gid/pgid/tsid/flags/features` | mDNS `_mi-connect._udp`（SRV 56666）、`_lyra-mdns._udp`；另传 UDP 5355 单播 DNS-SD `_miplay_lan._tcp`（SRV 8899），但**此路线无本机证据，C 级待验证**；无 SSDP | ✅ 都可在同一局域网共存；桥接器需**同时发布/同时浏览**两套服务，注意 mDNS 实例名唯一与 5353 端口共存；5355 路线不要作为第一阶段依赖（A/B；5355 为 C） |
| **加密解密** | 可选 AES-128-CBC（RSA-OAEP 传 key）；FairPlay 可选 | HomeKit pair-setup/pair-verify + ChaCha20-Poly1305 加密 RTSP + FairPlay 换音频 key | legacy HMAC-SHA1 挑战；现代 SafetyData（AES-128-CBC+CRC32）；Lyra（第三方不可得） | 🟡 两端加密各自实现即可，**桥接器内部是明文 PCM**，不跨域传递密钥；注意不要试图「翻译」FairPlay↔Safety（无意义且不可行） |
| **协商流程** | 15 步：OPTIONS→ANNOUNCE(SDP)→SETUP→RECORD→… | 16 步：GET /info→pair→SETUP(session)→RECORD→SETPEERS→SETUP(stream) | 8899 bootstrap（~20 帧）→Open→接收端反向 RTSP 12 步→TIME_OFFSET | ✅ 两套状态机独立；桥接器需各自超时/重试策略（AP 约 10–30 s，MiPlay 真机每步 5 s 超时） |
| **数据格式** | ALAC/AAC/PCM over RTP；未压缩 ALAC 帧有固定位布局 | realtime(96, ALAC)/buffered(103, AAC+uint16 长度前缀) | AAC-LC/ADTS→PES→TS→RTP(PT33)；PES 可选 AES | 🟡 共同可解码为 PCM（16/24 bit，44.1/48 kHz，stereo）；桥接器统一在 PCM 域转换，**不做容器级透传** |
| **设备类型** | `model`（AppleTV/HomePod/AirPort…）+ features/statusFlags 位 | 同上 + `flags` 状态机 | `GetDeviceInfo`（model/support/romVersion/mirrorMode…）+ TXT 能力位 | 🟡 只能做**能力子集映射**；设备类型不互通，桥接器对两端各自伪装成对方「认识的设备」 |
| **封面** | `image/jpeg`/`image/png`（SET_PARAMETER，A） | 同 AP1 + event channel now-playing（B） | `SetMediaInfo` 的 `mCoverUrl`（URL）/`mArt`（内联 base64，带屏设备实测 WebP）（B），无端到端成功样本（C/D） | 🟡 A 方向可透传；B 方向尽力而为，失败则只保留本地缓存 |
| **歌词** | ❌ 无通道（D） | ❌ 无通道（D） | ❌ 无公开通道（D） | ❌ 结构性不可映射 |
| **进度** | `text/parameters: progress: start/curr/end`（绝对 RTP ts，A） | event channel `updateInfo`/progress（B） | `0x0056 SetPosition`/`0x0010 GetPosition` 命令号存在，往返语义未观测（C） | 🟡 A 方向可换算 RTP ts↔PCM 采样数；B 方向不可靠，只在本地记录 |
| **按键事件** | DACP `/ctrl-int/1/{play,pause,nextitem,…}` + `_dacp._tcp`（A） | AP2 下第三方接收端**无法回控 iPhone**（B/D） | 无接收端→手机按键回传证据（D） | 🟡 桥接器可以提供**本地 HTTP/WebSocket 控制面**；不要承诺透传到手机 |
| **多设备协同** | 单流；多设备=多连接/多实例 | group（`gid/pgid/tsid`）+ PTP 对齐 + SETPEERS（A/B） | 发送端时钟主 + 组级共享 TIME_OFFSET/RTP 起点 + AU 写完成栅栏；协议上限 **63** 台；仅 Pause/Resume 组代广播、Close 逐成员；迟到成员突发 47 AU（B/C） | 🟡 只能「桥接器本地扇出」；不能跨协议入组（见 §4.4） |

---

## 3. 方向 A：MiPlay 手机 → AirPlay 设备（推荐先做）

### 3.1 链路

```
小米手机（妙播 source）
  │ 发现：_mi-connect._udp / _lyra-mdns._udp / 5355 _miplay_lan._tcp
  │ 控制：手机 → 桥接器 TCP 8899（桥接器扮演音箱：先发挑战）
  ▼
桥接器（MiPlay sink）
  ├─ legacy-clear：0x0028 挑战 → 0x0036/0x001e/0x0058/0x0034 → 0x0040 SetPlaySource → 0x0000 Open
  ├─ 现代：SafetyAuth(0x1400/0x1402) + SafetyData 封装
  ▼
反向 WFD：桥接器打开 3 个 TCP 端口（RTSP/辅助/媒体），把 wfd://<bridge-ip>:<port>?mirrorMode=1 回给手机
  ▼
手机回连 → OPTIONS/GET_PARAMETER/SET_PARAMETER/SETUP → TIME_OFFSET → 桥接器收 RTP(PT33)+MPEG-TS(+PES AES)
  ▼
解码 AAC-LC → PCM 48k/16bit/stereo
  ▼
AirPlay source 层：AP1（libraop，ALAC/L16+AES）或 AP2（airplay2-sender-cpp / pyatv，ALAC realtime）
  ▼
HomePod / Apple TV / AirPlay 功放
```

### 3.2 必须映射的字段

| MiPlay 侧 | AirPlay 侧 | 说明 |
| --- | --- | --- |
| `SetPlaySource`（0x0040，JSON：`ref_channel/ref_function/ref_content`） | AP source 会话建立（ANNOUNCE/SETUP） | MiPlay 的「来源」语义在 AirPlay 不存在，仅用于桥接器内部会话命名/日志 |
| `Open`（`wfd://…`） | AP `SETUP(stream)` + `RECORD` | 桥接器收到 Open 后**先建 AirPlay 会话**，再回 WFD 端点；否则手机开始推流时 AP 侧未就绪会丢前几秒 |
| 媒体 RTP（PT33） | AP RTP（PT96/103 或 RAOP PT96） | 只在解码后的 PCM 层对应；时间戳需重映射（见 3.3） |
| `SetVolume`（0x000c，0–100） | AP `SET_PARAMETER volume`（dB，0…-30，-144 静音） | 线性 0–100 → dB 映射：`dB = -30*(1-v/100)`，0 → -144（与 AirConnect/libraop 一致，B） |
| Pause/Resume/Close（0x0004/0x0006/0x0002） | AP `SET_PARAMETER`?/`TEARDOWN`（AP1 无标准 pause，AP2 走 `/command`） | AP1 只能用 FLUSH/TEARDOWN 近似；AP2 可用 `POST /command`（需事件通道，B） |
| `TIME_OFFSET` / 组时间线 | AP latency 协商 + NTP/PTP | 两套时钟不可互转，桥接器只需「本地播放时钟」统一，见 3.3 |

### 3.3 时序与延迟预算（A/B）

MiPlay 发送端的实测节拍（`.research/mpfw`，A/B）：

| 量 | 值 | 含义 |
| --- | --- | --- |
| AAC AU | 1024 samples / 48 kHz = **21.333… ms** | 媒体基本节拍；90 kHz 时间戳每 AU 步进 **1920 ticks** |
| PTS 计算 | `pts_us = floor(AU_index × 1024 × 1e6 / 48000)` | 用绝对索引算，避免逐帧累加 21 333 µs 的舍入漂移 |
| 首包 | 突发（14 AU 预缓冲一次性写入） | 之后回到 ~21.33 ms 稳定节奏 |
| 采集缓冲 | 40 ms（WASAPI 环回启动时） | 真机运行记录值 |
| 编码器输入窗口 | 12 AU = 256.0 ms（0.2.4.48+） | 旧版本 16 AU = 341.3 ms |
| `TIME_OFFSET` | 800 000 / 1 000 000 / 0 µs（5 GHz / 其他 / 系统音频） | 由发送端写入 RTSP；范围 0–2 000 000 µs |
| 启动等待 | 3 条反向 TCP、PLAY/TIME_OFFSET、后置就绪各 **10 s**；命令 ACK **3 s** | 超时即判失败 |

AirPlay 侧：作为 **source** 时 latency 由桥接器自己决定（AP1 用 `latency=frames+11025`、`spf=352`；AP2 realtime 可到 ~0.5 s，`shairport-sync` README 给出源协商值 2.0–2.25 s 作为对照，B）。

桥接总延迟 ≈ MiPlay 预缓冲（≈0.3 s）+ 编码窗口（0.25 s）+ 解码/重采样 + AP 发送缓冲。**建议**：AP 侧 `spf`/latency 取最小合法值，本地 jitter buffer 吸收 MiPlay 21.33 ms 节拍抖动（C）。

首帧顺序（重要）：**先 AP SETUP/RECORD，后 MiPlay `Open` 回 wfd 端点**；`SetPlaySource` 可在 AP SETUP 之前完成（它不触发媒体）。MiPlay 侧真实起播序列不需要 Pause/Resume 三件套：`0x0040 → Open → PLAY ACK → SetMediaInfo → TIME_OFFSET → 首媒体写 → first-audiopcm=1 → mediaInfoEx+state=2 → 普通心跳`（clean 抓包，B）。

### 3.4 实现路径

1. **MiPlay sink 最小闭环**：按 `CastFabric`（MIT）的 `miair/miplay/{mdns,control,media,receiver,rtsp}` 结构做 legacy-clear：mDNS 发布 `_mi-connect._udp` + 8899 监听 → 挑战 → `0x001e/0x0058/0x0034` → `0x0040` → `0x0000 Open` → 3 TCP + RTSP 解析 → RTP/TS 解包 → AAC 解码（ffmpeg）→ PCM 回调。
2. **AirPlay source 最小闭环**：`libraop`（MIT）的 `raop_client.c` 已实现 ANNOUNCE/SETUP/RECORD/AES/RTP/同步包；AP1 只需 ALAC 编码（libraop 的 `alac.c` 解码器可反用或接 ffmpeg）与 `latency=frames+11025`。
3. **桥接层**：PCM 环形缓冲（建议 ≥ 500 ms）+ 音量/暂停状态机 + now-playing 缓存；元数据从 MiPlay 侧能拿到 `mTitle/mArtist/mAlbum/mDuration/mCoverUrl/mArt/mSourceName/mDeviceState` 等字段（04 §7.2，A/B；实际可用性随设备/发送端差异），AirPlay 端应按「封面尽力而为、歌词必无」降级发送。
4. **多设备扇出**：同一 PCM 流同时推给 N 个 AirPlay source 实例（各自独立 RTSP/AES/RTP，共用 PCM 缓冲与音量）。AP1 可多实例并行；AP2 若要「一个组内多台设备同步」，桥接器需模拟 leader 或分别对每台设备各自 PTP 对齐（D，超出 P0）。

### 3.5 陷阱

- MiPlay 手机侧对「伪造源身份」很敏感：`0x0058` 的 `sourceName/mSourceBtMac` 在 S12/LX06 上会触发 10053 断连（04 §5.1，C）；桥接器应如实伪装成「手机」并保持 `pi`/名字稳定。
- MiPlay 媒体是**手机主动回连**桥接器，桥接器必须监听在手机可达的 IP/端口，且防火墙放行（真机验证常卡在这一点，C）。
- AirPlay 侧 `GET /info` 在会话 SETUP 之前、200 OK 必须极简等坑（02 §6、airplay2-sender-cpp 7 步配方，A/B）。
- 音量双写：MiPlay `SetVolume` 与 AirPlay 侧音量会互相覆盖，桥接器需单一权威音量源（建议以 AirPlay 侧为目标音量，MiPlay 侧作为输入事件）。

---

## 4. 方向 B：AirPlay 源 → 小米音箱（P2，风险最高）

### 4.1 链路

```
iPhone/Mac（AirPlay source）
  ▼ mDNS 发现 _raop._tcp / _airplay._tcp（桥接器扮演 AP sink）
桥接器（AP sink）
  ├─ AP1：RTSP 5000 + RTP 音频（ALAC/AAC/PCM，AES optional）+ DMAP/JPEG/DACP
  └─ AP2：RTSP 7000 加密 + buffered AAC(103)/realtime ALAC(96) + event channel
  ▼ 解码 → PCM 44.1/48k stereo
桥接器（MiPlay source，须模仿手机）
  ├─ 发现：`_mi-connect._udp` / 5355 `_miplay_lan._tcp`
  ├─ 控制：TCP 8899（音箱先发挑战）→ legacy 或 Safety → GetDeviceInfo → SetPlaySource → Open(wfd://bridge:port)
  ▼ 音箱反向回连桥接器 → RTSP SETUP → TIME_OFFSET → 桥接器推 AAC/TS/RTP
小米音箱
```

### 4.2 关键缺口（按阻塞度）

| # | 缺口 | 证据 | 阻塞度 | 缓解 |
| --- | --- | --- | --- | --- |
| G1 | **MiPlay source 的 post-auth 首命令未知**：S12/LX06 上 `0x1401 result=0` 后 `0x001e` 无应答、`0x0058` 被断连 | 04 §9.1、mpfw `miplay-research.md`（C） | 🔴 阻塞方向 B | 用 `com.milink.service 12.4.8.13` 的 legacy-clear 路径先试；或抓真实手机（HyperOS 3.0.313.0）8899 全量 pcap 对齐首命令 |
| G2 | **Lyra 会话材料第三方不可得**（`authKey/streamKey/streamIV` 来自小米账号/IDM 云控） | 04 §4.5（C） | 🔴 现代路径阻塞 | 只用 legacy 路径；Lyra 不做 |
| G3 | **PES 层 AES-128-CBC**（key/IV = `SetMirrorKey` 的 16 ASCII 字符）**仅出现在 Lyra/`SetMirrorKey` 分支**；legacy-clear 路径实测为明文 PES（30 个 PES→AAC-LC ≈258 kbit/s） | 04 §6.3/§6.7、`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:337-338`（B） | 🟡 老设备走明文；新机需先拿 Lyra 材料 | 先按 legacy 明文实现；加密分支留接口，切勿假设“MiPlay 媒体一定加密” |
| G4 | **HyperOS 版本差异**：legacy-clear 在 HyperOS 3 是否仍被接受未真机验证 | 03 §6（D） | 🟡 | 以 `com.milink.service` 版本与 TXT 能力位做分支；保留 legacy 回退 |
| G5 | **多音箱组同步**：MiPlay 发送端做时钟主、协议上限 63 台、松同步；桥接器作为 source 必须实现单采集+每声道编码、共享 TIME_OFFSET/RTP 起点、AU 写完成屏障、迟到成员 47 AU 突发、>3 s 阻塞成员移除与 0.5/1/2/3/5 s 退避重连 | 04 §8、`23-mpfw-multidevice-timing.md`（B/C） | 🟡 | 先单音箱（P0），多音箱按 23 号草稿的组会话逻辑实现（P3） |
| G6 | **元数据可用性不稳定**：MiPlay 有 `SetMediaInfo` 文本/封面字段（B）但无真机端到端样本；歌词只有 `needLrc` 能力位（D）；进度往返语义未观测（C） | 04 §7（B/C/D） | 🟡 | 桥接器本地提供 now-playing API；AirPlay 元数据留在本地 UI；封面按「尽力而为」实现 |
| G7 | **音量双源** | — | 🟢 | 同上 §3.5 |

### 4.3 实现路径（若决定做）

1. **先补协议研究缺口 G1**：用 `.research/mpfw/artifacts/phone_live/2210132C_OS3.0.313.0/**pcap` + `docs/miplay-official-post-auth-sequence-live-validation.md` 复原首命令；或在真机上用 legacy-clear（`com.milink.service`）抓通全序列。**这一步不做，方向 B 不要开工。**
2. **MiPlay source 骨架**：复用 04 §10「最小可行路线」+ `MiPlayForWindows` 的 8899/WFD/AAC-TS 逻辑（只读参考，无 LICENSE，不可复制代码）；AAC 编码用 ffmpeg（`aac_mf` 在 mpfw 是 Windows Media Foundation 路径，Linux/其他平台用 `libfdk_aac`/`aac`）。
3. **AirPlay sink**：AP1 用 `libraop`（MIT）的 `raop_server.c`/`raop_streamer.c`；AP2 若要 buffered AAC 用 `shairport-sync` 的 `ap2_buffered_audio_processor.c` 思路（GPL 风险，或 `shairplay-rust` LGPL）。
4. **PCM 域桥接 + 本地控制面**：同上 §3.4 第 3 步。
5. **验收**：单台 LX06 1.94.13 / S12 各出声 ≥10 min 不断连、音量/暂停可用、延迟 ≤ 3 s（目标）。

---

## 5. 场景 C：双接收并存（本仓库形态）的额外约束

| 约束 | 说明 | 缓解 |
| --- | --- | --- |
| **端口冲突** | AirPlay 5000/7000 与 MiPlay 8899/56666/5353/5355 不重叠，但 mDNS 5353 需共享；AirPlay 的 `_airplay._tcp` 与 MiPlay 的 `_mi-connect._udp` 实例名不能互相覆盖 | 单进程内两个 responder 或让 avahi 统一发布（A/B） |
| **时间基准** | AirPlay sink 需要 NTP/PTP（AP2 需 PTP 319/320）；MiPlay sink 需要时钟主（发送端角色由手机担任，桥接器只应答 `TIME_OFFSET`） | 两者独立，桥接器内部统一用单调时钟 + PCM 缓冲 |
| **资源** | AP2 需要 nqptp（PTP）；同时跑 MiPlay 8899 监听与反向 WFD 端口池 | 端口池预分配 + 防火墙规则（真机最长卡点，B） |
| **设备身份** | AirPlay 需要稳定 `pi`/`deviceID`/`pk`；MiPlay 需要稳定 `sourceName/mSourceBtMac` 与 `appsData.device_id` | 持久化到配置；mDNS TXT 与 `/info`/`GetDeviceInfo` 三处一致（shairplay-rust 的 `pi` 实践，A/B） |
| **元数据出口** | 双端都收到元数据时，以 AirPlay 侧为权威（更丰富） | 统一 now-playing 模型 + 本地 API |

---

## 6. 跨协议缺口清单（与 04 §9.1 互补）

| 编号 | 缺口 | 影响方向 | 级别 | 备注 |
| --- | --- | --- | --- | --- |
| X1 | 无跨协议同步标准：AP2 组与 MiPlay 组互不可加入 | A/B/C/D | 结构 | 只能本地点对点/扇出 |
| X2 | 歌词两端都无通道 | 全部 | 结构 | 本地 UI 自造 |
| X3 | AP2 无法第三方回控 iPhone | B/D | 结构 | 只提供本地控制 |
| X4 | MiPlay 封面/进度无可靠通道 | B | 高 | 尽力而为 + 本地缓存 |
| X5 | MiPlay source post-auth 序列未知 | B | 🔴 阻塞 | 见 G1 |
| X6 | Lyra 材料不可得 | B | 🔴（现代路径） | 只用 legacy |
| X7 | FairPlay sender auth 无开源实现（Apple URL 视频/镜像） | 未来 | 高 | 见 01 §8 |
| X8 | MiPlay「设备类型」只有 model/support 字符串，无统一枚举 | C | 中 | 按 TXT/GetDeviceInfo 能力位做白名单 |
| X9 | 两协议都无标准「本机控制 API」 | 全部 | 中 | 桥接器需自造 HTTP/WebSocket 控制面 |
| X10 | AP2 realtime 与 buffered 语义差异（96/103） | A | 中 | 桥接器只订阅一种，建议 buffered(103) 更稳 |

---

## 7. 实现路线（建议按 P0→P2）

| 阶段 | 目标 | 范围 | 验收标准 | 依赖 |
| --- | --- | --- | --- | --- |
| **P0** | 方向 A 单设备出声 | MiPlay sink（legacy-clear）+ AAC 解码 + AP1 source（libraop） | 小米手机妙播到 HomePod/Apple TV 连续 10 min 不断连；音量可用；延迟 ≤ 1.5 s | 01 §3.14、04 §5.1/§6、02 §6 |
| **P1** | 方向 A 元数据/控制 + 多设备扇出 | now-playing 缓存、本地 API、AP 多实例 | 元数据在本地 API 可见；2 台 AP 设备同时出声；暂停/恢复 | 02 §8、04 §7 |
| **P2** | 方向 B 可行性验证 | 补 G1（真机抓包）、MiPlay source 原型（legacy-clear） | 单台 LX06/S12 出声 10 min；能拿到 `GetDeviceInfo` | 04 §5.1/§10、03 §4 |
| **P3** | 方向 B 产品化 | 多音箱组（63 上限、47 AU 迟到预填充、AU 栅栏、3 s 阻塞移除）、Safety 路径、PES AES | 2 台音箱 ≥10 min 不断连、组内松同步（听感无回声/漂移）、HyperOS 3 可用 | 04 §4/§8、22/23 号草稿 |
| **P4**（可选） | 方向 D 扇出 | AP source + MiPlay source 并行 | 同一 PCM 同时投 AP 与小米设备 | 全部 |

**不建议做的事**（省时间）：

- 不要尝试把 MiPlay 音箱加入 AirPlay 2 group（协议不互通，只能桥接器扇出）。
- 不要试图「翻译」FairPlay 与 Safety 加密（无意义）。
- 不要基于 `SteeBono/airplayreceiver`（名义 AP2）或 `apsdk-public`（FairPlay 私有）做 AP sink。
- 不要复制 `openairplay/airplay2-receiver`、`KqSMea8`、`MiPlayForWindows` 的代码（无 LICENSE，Copyright 保留）。

---

## 8. 与各章的关系

| 需要… | 看 |
| --- | --- |
| AirPlay 开源实现选型/许可证 | [`01-airplay-implementations.md`](01-airplay-implementations.md) |
| AirPlay 线级字段/时序/加密参数 | [`02-airplay-protocol.md`](02-airplay-protocol.md) |
| MiPlay 开源实现、HyperOS 差异 | [`03-miplay-implementations.md`](03-miplay-implementations.md) |
| MiPlay 线级字段/命令表/状态机 | [`04-miplay-protocol.md`](04-miplay-protocol.md) |
| 来源、403/404 纠错、许可证冲突 | [`06-sources.md`](06-sources.md) |
| 本机第三方源码逐条证据 | [`30-local-evidence.md`](drafts/30-local-evidence.md) |

---

## 9. 开放问题（本章视角，D）

1. **MiPlay post-auth 首命令**：官方 `com.milink.service 12.4.8.13` 走 legacy-clear，而 HyperOS 3 走 Safety；两者在真机上切换条件未知（D）→ 直接决定方向 B 能否落地。
2. **MiPlay 封面/内联图片**：04 记录了 `mCoverUrl`/`mArt` 字段（B）但无端到端成功样本（C/D）→ 影响方向 B 的 UI 完整度。
3. **AP2 buffered 音频在第三方 sink 的稳定性**：`shairport-sync`/`airplay2-receiver` 都实现，但长时播放的漂移/断流数据未公开（C）。
4. **跨设备延迟对齐精度**：AP1 多实例各自 NTP，能否做到「听感同步」无第三方实测（C/D）。
5. **MiPlay 组同步精度**：mpfw 自述「不承诺严格同步」，21 号草稿给出发送端机制但无精度数字（C）。
