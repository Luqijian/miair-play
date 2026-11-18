---
doc_id: sources
title: 证据来源清单（含抓取失败与复现方式）
audience: AI agent / 工程师
status: final
updated: 2026-11-18
---

# 06 · 证据来源清单

> 本文件是 01–05 章所有事实的“出处账本”。规则：正文只写结论，出处写在这里与正文行内引用；任何**无法在此登记**的命令码、端口、公式，正文不得出现。
> 登记格式：`[编号] 类型 | 名称 | 定位（URL / 本地路径 / 抓包文件） | 许可证/可信度备注 | 用于哪些章节`

## 1. 等级与验证状态约定

- **A**：一手源码行 / 官方文档 / 固件反汇编 / 真机抓包字节，可直接复核。
- **B**：≥2 个独立来源一致，或同一来源多次实测一致。
- **C**：单来源、二手转述或逆向推断。
- **D**：未知、存疑、明确未验证（含负面实验结果）。

本清单标注每个来源属于哪一级的**上限**：官方 README（多为 B）、单篇逆向笔记（C，除非附源码/抓包）、仓库源码（A）。

## 2. 苹果 AirPlay / AirPlay 2

### 2.1 非官方规范与逆向笔记

| 编号 | 名称 | 定位 | 备注 |
| --- | --- | --- | --- |
| AP-SPEC-1 | Unofficial AirPlay Specification（openairplay/airplay-spec） | https://github.com/openairplay/airplay-spec ；站点 https://openairplay.github.io/airplay-spec/ | 85★，HTML 文档；fork 自 `nto/nto.github.com`（2019 创建）。自述基于 **Apple TV 5.0 / iOS 5.1 / iTunes 10.6** 逆向；截至 2026-11 未覆盖 AirPlay 2（AP2）专属机制。已逐页读取的页面见 2.2。 |
| AP-SPEC-2 | Emanuele Cozzi, “AirPlay 2 Internals” | https://emanuelecozzi.net/docs/airplay2/ （直连失败，见 §7；归档入口 `https://web.archive.org/web/2025/https://emanuelecozzi.net/docs/airplay2/`） | 目前公开最完整的 AP2 线级逆向笔记（发现/RTSP/RTP/RTCP/音频格式/时序图）。**`pairing/` 与 `encryption/` 两页正文为 TODO 占位**，配对细节需回到 AP-SPEC-1 的 `pairing/hkp` 与开源实现。 |
| AP-SPEC-3 | metaneutrons/shairplay-rust `AP2-STATUS.md` | https://github.com/metaneutrons/shairplay-rust/blob/master/AP2-STATUS.md | 以“已实现/未实现/阻塞原因”表格记录 AP2 接收端全链路，并给出 Apple 真机行为（sf flags、连接延迟根因）。C→B 级（作者自测 + 引用多实现交叉）。 |
| AP-SPEC-4 | akustikrausch/airplay2-sender-cpp README | https://github.com/akustikrausch/airplay2-sender-cpp | AP2 realtime 发送端“7 步配方”与大量踩坑（加密 RTSP 帧格式、RECORD 顺序、200 OK 极简、Windows UDP 入站、HomePod/MacBook transient HAP 路径）。Apache-2.0。B 级（对 Apple TV 4K/HomePod/macOS 实测）。 |

### 2.2 openairplay/airplay-spec 已读取页面（AP-SPEC-1 的子证据）

`introduction`、`service_discovery`、`features`、`status_flags`、`photos/*`、`video/*`、`audio/rtsp_requests`、`audio/rtp_streams`、`audio/volume_control`、`audio/metadata`、`audio/remote_control`、`screen_mirroring/http_requests`、`screen_mirroring/stream_packets`、`screen_mirroring/time_synchronization`、`pairing/hkp`、`pairing/legacy`（正文 TBD）、`known_implementations`、`resources`。

### 2.3 开源实现（发送端 / 接收端）

| 编号 | 项目 | 角色 | 定位 | 许可证/规模 | 备注 |
| --- | --- | --- | --- | --- | --- |
| AP-RX-1 | openairplay/airplay2-receiver | 接收端（Python，AP2） | https://github.com/openairplay/airplay2-receiver | **无 LICENSE 文件**（2026-11-18 以 `raw.githubusercontent.com/.../LICENSE` 验证 404，A 级负证据；引用时按“未声明”处理） | Python AP2 接收端：HomeKit transient/non-transient 配对、FairPlay v3、REALTIME+BUFFERED 音频、ALAC/AAC/OPUS/PCM、mDNS、多接收端延迟补偿。自述“experimental，未实现全部配对方法”，**不实现 MFi/FairPlay v2/精确 PTP**。 |
| AP-RX-2 | mikebrady/shairport-sync | 接收端（C，AP1+AP2） | https://github.com/mikebrady/shairport-sync | **逐文件混合许可**：`COPYING` 原文仅 “Please refer to the individual source files for licenses.”（2026-11-18 验证，A）；GitHub API 报 `NOASSERTION`；已知 `alac.c` all-rights-reserved、`nqptp-shm-structures.h` GPL、`rtsp.c` MIT 风格 | 最成熟 AP1 接收端，4.x 可作 AP2 播放器（限制见 `AIRPLAY2.md`）；AP2 同步依赖伴随程序 **NQPTP**（PTP）；元数据经 pipe/MQTT/D-Bus/MPRIS。 |
| AP-RX-3 | FDH2/UxPlay | 接收端（C++，AP1+AP2+镜像） | https://github.com/FDH2/UxPlay | **GPL-3.0**（2026-11-18 以 `raw.githubusercontent.com/FDH2/UxPlay/master/LICENSE` 验证，A） | 前身 `FD-/UxPlay`（旧 URL 已 404，见 §7）；AirPlay 1/2 音频 + 屏幕镜像，是“视频/镜像 AES 密钥派生”的主要开源参考。 |
| AP-RX-4 | metaneutrons/shairplay-rust | 接收端（Rust，AP1+AP2） | https://github.com/metaneutrons/shairplay-rust | **LGPL-3.0-or-later**（已核 API） | 纯 Rust、`#![forbid(unsafe_code)]`、tokio；含完整 aPTP client、FairPlay golden vectors、pair_ap 验证向量；AP2-STATUS 详列未接线项。 |
| AP-RX-5 | ejurgensen/pair_ap | 配对库（C） | https://github.com/ejurgensen/pair_ap | MIT（以仓库 `LICENSE` 为准，引用前需复核） | owntone/shairport-sync 使用的 HomeKit 配对实现（SRP-6a、Curve25519、TLV8、HKDF）。 |
| AP-RX-6 | openairplay/ap2-sender | 发送端（ObjC，AP2） | https://github.com/openairplay/ap2-sender | 许可未见明确声明 | 36–39★，2020-09 后停更；AP2 sender 的早期参考。 |
| AP-TX-1 | philippe44/RAOP-Player（本地副本 `downloads/libraop`） | 发送端（C 库，AP1/RAOP） | https://github.com/philippe44/RAOP-Player ；本地 `downloads/libraop/` | 许可见 `downloads/libraop/LICENSE.txt` | 轻量 RAOP 发送端库，含 `doc/auth_protocol.html`（Apple TV 配对说明）、`libcodecs`、`dmap-parser`、`libmdns`。**本地副本可 grep 源码，属 A 级证据来源**。 |
| AP-TX-2 | akustikrausch/airplay2-sender-cpp | 发送端（C++20，AP2 realtime） | https://github.com/akustikrausch/airplay2-sender-cpp | **Apache-2.0**（已核） | AP2 realtime 音频发送端，已量产用于 FXChainPlayer；配方见 AP-SPEC-4。 |
| AP-TX-3 | cidermill-airplay（crates.io） | 发送端+接收端（Rust，sans-io 状态机） | https://crates.io/crates/cidermill-airplay | 以 crate 元数据为准 | 含 pairing、加密控制通道、URL playback、realtime+buffered audio、timing、metadata、screen mirroring 特性。 |
| AP-TX-4 | @lox-audioserver/node-airplay-sender | 发送端（TypeScript） | https://www.npmjs.com/package/@lox-audioserver/node-airplay-sender | 以 npm 包为准 | 0.4.10；RAOP/AirPlay1 + AirPlay2 auth；从 `node_airtunes2` 重构；内置 ALAC 编码与 metadata；无原生依赖。 |
| AP-TX-5 | pyatv | 发送端/协议库（Python） | https://github.com/postlund/pyatv | MIT（已核，见 AP-SPEC-4 致谢） | 大量 AP2 transport 细节被 airplay2-sender-cpp 以 C++ 移植；查 RTSP/RTP 实现与测试向量。 |
| AP-TX-6 | ownTone（原 forked-daapd） | 发送端（C，AP1+AP2 输出） | https://github.com/owntone/owntone-server | GPL-2.0（以仓库 `LICENSE` 为准） | `airplay.c` 中的 `AIRPLAY_AUDIO_KEY_LEN = 32`、RECORD 顺序等是 AP-SPEC-4 的一手依据。 |
| AP-LOCAL-1 | xenos1337/AirPlayServer **1.3.1**（本地发布物 `downloads/AirPlayServer`） | 接收端（Windows 二进制，legacy 镜像） | `downloads/AirPlayServer/extracted/`（含 AirPlayCore.dll、airplay2dll.dll、dnssd.dll、FFmpeg 8.1.2、libplist、playfair）；zip 文件名 `AirPlayServer-Portable-x64.zip`，同目录 `.sha256` = `9a6b381e4f6557463379cec08ceb674b68037069f933d6ed1efcf8da54cc64e6` | 仓库 MIT（`raw.githubusercontent.com/xenos1337/AirPlayServer/master/LICENSE` 取到 MIT，A）；二进制版本以 `extracted/AirPlayServer.deps.json` 的 `AirPlayServer/1.3.1`、`.NETCoreApp v10.0` 为准（A） | 只可作**行为/依赖**旁证（如“playfair、dnssd、FFmpeg H.264/AAC-ELD”、内嵌 `/info` bplist、SETUP plist 键），不可作为 A 级线级协议依据；内嵌 PlayFair 为 GPL-3.0，与本项目 MIT 不兼容。 |

## 3. 小米 MiPlay / 妙播

### 3.1 官方文档

| 编号 | 名称 | 定位 | 备注 |
| --- | --- | --- | --- |
| MP-OFF-1 | 小米妙播开发者接入文档 | https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944（更新 2026-06-29） | A 级但**只到 SDK/API 层**：`com.mi.milink:miplay-open-sdk:1.0.0`、`MiplayAudioManager`、`openRoutePicker()` 返回码、`Settings.Global "miplay_audio_cast_state"` 状态监听；无 mDNS/端口/加密/媒体格式。 |
| MP-OFF-2 | Google Media Session 适配要求（小米文档内引用 pId=1602） | https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1602 | 妙播选择器只识别已适配 Media Session 的媒体；启动选择器前须推送最新元数据。 |

### 3.2 开源实现 / 逆向工程（按证据密度排序）

| 编号 | 项目 | 角色 | 定位 | 许可证/规模 | 证据价值 |
| --- | --- | --- | --- | --- | --- |
| MP-REV-1 | **SUlTlUS/MiPlayForWindows** | Windows 发送端（C#/.NET10，MiPlay Cast） | https://github.com/SUlTlUS/MiPlayForWindows ；**本地 sparse clone `.research/mpfw`**（commit `9182c5fe7b63d11f70901d5f6b426adef4dcf215`，2026-09-03） | **仓库无 LICENSE 文件**（按“未声明”处理，不可假设可商用/可复制） | **目前最深的公开 MiPlay 线级逆向**：40 篇 `docs/miplay-*.md`（含真机抓包、静态反汇编、live 验证）+ 184 个 C# 证据类。核心事实见 04 章；本报告大量 A/B 级 MiPlay 事实来自它。19★，97MB 仓库（已 sparse-checkout 只取 docs/ 与 MiPlay 源码）。 |
| MP-REV-2 | Para-Ecoli/miplay-bridge | Go 桥（米连控制+WFD 媒体） | https://github.com/Para-Ecoli/miplay-bridge | **CC BY-NC-SA 4.0**（非商用） | 独立实现：mDNS 应答、TCP 8899 控制、挑战应答 + Safety 通道（AES-128-CBC）、反向 WFD RTSP + RTP/MPEG-TS 接收；与 MP-REV-1 相互独立，可交叉验证（B 级）。0.1.1。 |
| MP-REV-3 | rosienosiesie/FusionPlay-Android | Android 接收端（Rust+Flutter，MiPlay/AirPlay/DLNA） | https://github.com/rosienosiesie/FusionPlay-Android | **AGPL-3.0-only**（已核 API；注意 MP-REV-4 声称其 MIT，属二手错误，见 §7） | 27★，created 2026-08-29；`src/FusionPlay.MiPlaySdk/` 为小米妙播协议与媒体接收，`vendor/shairplay/` 为上游 AirPlay 修补版；不含厂商私有库。 |
| MP-REV-4 | juneix/MiXPlay（PyPI `miplay-hub` / `mixplay-hub`） | 桥接/虚拟音箱（Shell 包装） | https://github.com/juneix/MiXPlay | API 报 **NOASSERTION**（需读 LICENSE 原文；其 README 声称上游 FusionPlay 为 MIT，与 MP-REV-3 的 AGPL 冲突） | 20★；自述桥接 AirPlay 1 / MiPlay 全屋播放 / OwnTone；对 MiPlay 能力的描述为三方转述（C 级），但证明“第三方可用 MiPlay 组多房间”的生态存在。 |
| MP-REV-5 | kbsonlong/miplay、xWyLx-25/miplay | 不明（Python / HTML） | GitHub 搜索命中 | 无许可证 / 未声明 | 内容未核实，暂列低价值（C/D），不要引用其结论。 |

### 3.3 本机 MiPlay 证据（第三方副本，非本仓库实现）

| 编号 | 名称 | 定位 | 备注 |
| --- | --- | --- | --- |
| MP-LOCAL-1 | CastFabric 的 MiPlay 实现 | `vendor/castfabric/`（DjangoAILab/CastFabric 第三方副本，MIT，见 `vendor/castfabric/LICENSE`） | `miair/miplay/{protocol,mdns,control,media,receiver,rtsp,safety,simulator}.py` + `miair/airplay/`；`docs/research/miplay-protocol-sources.md` 说明其公开参考来源。用于与 MP-REV-1/2 三方交叉验证。 |
| MP-LOCAL-2 | MiPlayForWindows sparse clone | `.research/mpfw/`（见 MP-REV-1） | 含 `docs/` 40 篇研究文档（`miplay-research.md` 86KB 最核心）、`src/DLNACast.Core/MiPlay/` 184 个 `.cs`；`git log` 可看证据时间线（2026-07 → 2026-09）。 |

### 3.4 真机与抓包证据（由第三方项目公开记录，本报告未自行抓包）

| 编号 | 证据 | 定位（在 MP-REV-1 仓库内） | 内容 |
| --- | --- | --- | --- |
| MP-CAP-1 | S12 小爱音箱（`192.168.10.4` / `.7`）8899 被动/受限探针 | `docs/miplay-research.md` §“实机发现”“2026-07-19 真机最小验证” | `0x0028` 服务端先发挑战、`0x0029` HMAC-SHA1 应答被接受、随后 `0x0022`（`04 6d 6f 64 65 03 02`）；`0x1400` offer 被解析并回 `0x1401 result=0`；`0x1402` 可解密（type-1 IV 方向）。 |
| MP-CAP-2 | 小米 13 Pro（`2210132C`，HyperOS **3.0.313.0**）root 抓包 | `artifacts/phone_live/2210132C_OS3.0.313.0/root-captures/miplay-root-8899-reconnect-20260726-122421.pcap`、`…map-20260726-132653.pcap` | 已认证手机→S12 会话的真实命令顺序：`0x0058 → 0x001e → 0x0059 → 0x0058 → 0x001f → 0x0034/0x0035 → heartbeat → 0x0040`；payload 长度（105/41/25/425 B）；可离线解出正确明文（`{"canAlonePlayCtrl":"1"}`、`GetMirrorMode_Ack 00 00 00 00 02`、`{"ref_channel":"controlcenter",…}`）。 |
| MP-CAP-3 | LX06 音箱固件 **1.88.51** 静态反汇编 | `docs/miplay-lx06-mpas-receiver-evidence.md`、`docs/miplay-lx06-idmruntime-bridge-boundary.md` | 接收端栈 `mpas`/`mpap`、`ServerApp::doMpasCommand` 命令分发、`0x001e→0x001f`、`0x0029` 认证边界、`Cmd_Open`/`0x0058`、`_mi-connect._udp` 与 IDM 身份层。 |
| MP-CAP-4 | LX06 固件 **1.94.13** 真机播放验证 | `docs/miplay-windows-audio-source-transmitter.md`、`README.md` | 单音箱实测出声；多音箱 2–63 台共享采集音频与媒体起点；不承诺严格同步。 |
| MP-CAP-5 | 平板（MI PAD 4 / Plus）与 `com.milink.service 12.4.8.13` 发送端抓包 | `docs/miplay-post-auth-official-command-order.md` §“Route-specific correction from the fresh legacy sender” | 存在**不经过 SafetyAuth 的 legacy-clear** 发送路径：clear `0x001e`、clear 31B `0x0058 {"sourceName":"MI PAD 4\\/Plus"}`、clear heartbeat，仅接收端先发 `0x0028`。证明“现代 SafetyAuth 顺序”不普遍适用于所有发送端/接收端组合。 |

## 4. 辅助资料（非协议但影响实现）

| 编号 | 内容 | 定位 | 用途 |
| --- | --- | --- | --- |
| AUX-1 | `metaneutrons/shairplay-rust` 的 `pair_ap`/FairPlay 测试向量 | 同上仓库 | AP2 配对与 FairPlay 的回归测试向量（17 组 pair_ap、256 组 FairPlay golden）。 |
| AUX-2 | Android `MediaSession` 官方文档 | https://developer.android.com/reference/android/media/session/MediaSession | 理解妙播选择器识别的元数据字段来源。 |
| AUX-3 | mDNS/DNS-SD RFC 6762 / 6763 | IETF | 所有 `_xxx._tcp/_udp` 发现行为的基础；本报告不重复解释。 |
| AUX-4 | RFC 7539（ChaCha20-Poly1305）、RFC 2198（RTP 冗余）、RFC 3550（RTP/RTCP）、ISO/IEC 13818-1（MPEG-TS） | IETF / ISO | AirPlay 2 与 MiPlay 媒体封装引用的标准。 |

## 5. 本机目录与副本

| 路径 | 内容 | 已核实 |
| --- | --- | --- |
| `downloads/libraop/` | philippe44/RAOP-Player 源码副本（C，AP1 sender），含 `doc/auth_protocol.html`、`Curve25519.pm`、`libmdns/`、`dmap-parser/` | 是（可 grep） |
| `downloads/AirPlayServer/` | xenos1337/AirPlayServer **1.3.1** 发布物（依据 `extracted/AirPlayServer.deps.json`；`extracted/` 内 DLL + FFmpeg + playfair） | 是（二进制，仅旁证） |
| `vendor/castfabric/` | CastFabric 第三方副本（MIT），`miair/miplay/*`、`miair/airplay/*`、`docs/research/` | 是 |
| `.research/mpfw/` | SUlTlUS/MiPlayForWindows sparse clone（commit `9182c5fe7b63d11f70901d5f6b426adef4dcf215`，2026-09-03） | 是（3.0MB，184 `.cs` + 40 `.md`） |
| `docs/drafts/` | 调研过程稿：`00-lead-ap1-notes.md`、`00-lead-ap2-notes.md`、`1x/2x/3x-*.md` | 是（最终稿合并自这些草稿） |

### 5.1 过程稿索引（可复读的二级证据）

| 草稿 | 作者 | 行数/体量 | 内容 | 状态 |
| --- | --- | --- | --- | --- |
| `00-lead-ap1-notes.md` | lead | 138 行 | AP1/RAOP：TXT、statusFlags、HKP 配对、RTP/RTCP、元数据、DACP、镜像时间同步 | 已并入 02 |
| `00-lead-ap2-notes.md` | lead | 234 行 | AP2：TXT/features 位表、认证优先级、RTSP 全方法、RTP/RTCP 私有类型、audioFormat、时序图 | 已并入 02 |
| `10-airplay-receivers.md` | ap-rec | 470 行 | 19 个 AirPlay 接收端逐项 + 能力/加密/元数据/端口/许可证矩阵 + 选型 | 已并入 01 |
| `11-airplay-senders.md` | ap-snd | 295 行 | 14 个 AirPlay 发送端逐项 + AP1/AP2 时序 + 同步/元数据对照 + 选型 | 已并入 01 |
| `12-airplay-protocol.md` | ap-proto | 585 行 / 34 表 | AirPlay 协议机制（发现/AP1 加密/AP2 控制面/媒体面/多房间）+ 检索词 | 已并入 02（经 13 号补丁） |
| `20-miplay-implementations.md` | mp-impl | 363 行 | MiPlay 官方 SDK、开源实现、HyperOS 分代、许可证红线、桥接启示 | 已并入 03 |
| `21-miplay-protocol.md` | mp-proto | 835 行 | MiPlay 机制：发现（5355/mDNS）、鉴权加密、反向 WFD、PES AES、设备类型、元数据、多设备、版本差异 | 已并入 04（§4.8/§4.9、§6.5–§6.9 等） |
| `22-mpfw-wire-protocol.md` | mp-wire | 1040 行 | mpfw 线级：40+4 命令表、SafetyData V1、Lyra、WFD、ADTS/TS/RTP、版本差异、18 项未解决 | 已增量并入 04（经 24 号补丁） |
| `23-mpfw-multidevice-timing.md` | mp-timing | 572 行 | mpfw 多设备/时钟/控制：管线节拍、PCR/TIME_OFFSET、40B 校时、组会话、控制广播、16 步门控、延迟表 | 已并入 04/05 |
| `30-local-evidence.md` | local-ev | 446 行 | 本机 `downloads/libraop`、`downloads/AirPlayServer`、`vendor/castfabric` 的逐条证据与负证据 | 已并入 01/02/04 部分 |
| `13-ap2-deltas.md` | ap-proto | 287 行 / 19 补丁 | 12 号 → 02 的补丁清单（发现/加密/协商/元数据/镜像 + 缺口 9–18） | 已套用（19/19） |
| `24-wire-deltas.md` | mp-wire | 274 行 / 18 补丁 | 22 号 → 04 的补丁清单（命令表/SafetyData V1/发现与身份/Lyra/媒体/版本/更正） | 已套用（18/18） |
| `25-timing-deltas.md` | mp-timing | 286 行 / 14 补丁 | 23 号 → 04 的补丁清单（节拍/校时/组模型/门控/延迟/缺口与更正） | 已套用（12 条新套 + 2 条已落地） |

## 6. 引用写法

- 正文行内引用格式：`[AP-SPEC-2]`、`[MP-REV-1 docs/miplay-research.md:50]`、`[MP-CAP-2 §Command ID alignment]`。
- 本仓库外的本地文件：直接写相对路径（如 `.research/mpfw/docs/miplay-research.md:509`），便于 Agent 用 grep/read 复现。
- 网页：写完整 URL；归档页写 `archive_url` + 快照时间戳（见 §7.1）。

## 7. 抓取失败与纠错记录（避免重复踩坑）

### 7.1 网页抓取失败

| 目标 | 现象 | 处理 |
| --- | --- | --- |
| `https://emanuelecozzi.net/docs/airplay2/`、`…/audio/` | 直连 `TypeError: fetch failed` | 改用 `https://web.archive.org/web/<timestamp>id_/https://emanuelecozzi.net/docs/airplay2/<page>/`；成功快照时间戳：features `20250108185834`、discovery `20250108152905`、pairing `20250108085429`（TODO 页）、encryption `20250108111729`（TODO 页）、rtsp `20250108111444`、rtp `20250109003423`、rtcp `20250108120241`、audio `20250108194357`、audio/realtime `20250108092729`、audio/buffered `20250109010853`、authentication `20240901135106`、protocols `20250108185654`。 |
| `openairplay.github.io/airplay-spec/pairing/legacy` | 页面正文 `TBD` | 不能作为证据；legacy 配对（RSA/AES 密钥交换）改由实现源码（RAOP-Player、shairplay、pyatv）补证。 |

### 7.2 仓库/路径纠错

| 错误假设 | 实际 | 教训 |
| --- | --- | --- |
| `FD-/UxPlay`（旧 URL） | 仓库已迁移为 **`FDH2/UxPlay`**；`FD-/UxPlay` 的 raw README（master/main）与 API 均 404 | 引用前先用 GitHub API 核 `repos/{owner}/{repo}`，不要凭记忆写 raw 链接。 |
| `openMiPlay/MiPlayForWindows`（某二手资料提及的“公开参考实现”） | 该组织/仓库 **404 不存在**；真实项目是 **`SUlTlUS/MiPlayForWindows`** | 二手资料中的仓库名必须回 GitHub 核实；本报告已在 3.2 明确记录。 |
| “FusionPlay-Android 使用 MIT 许可” | 上游 `LICENSE` 实为 **AGPL-3.0-only**（GitHub API 与文件双证）；MiXPlay README 的“MIT”说法与上游冲突 | 许可证以**上游仓库 LICENSE 文件**为准；下游转述一律标冲突，不写死。 |

### 7.3 二手信息冲突清单（正文按保守值处理）

1. FusionPlay-Android 许可：AGPL-3.0-only（上游文件） vs MIT（MiXPlay README 转述）→ 本报告取 **AGPL-3.0-only**。
2. MiPlayForWindows 许可：无 LICENSE 文件 → 本报告标“未声明”，任何复用建议需先联系作者。
3. openairplay/airplay2-receiver 许可：README 未声明 SPDX → 标“未声明”，引用其**行为事实**而非代码。

## 8. 检索路径（可复现）

**英文检索词**：`AirPlay 2 protocol reverse engineering`、`airplay2 receiver open source`、`RAOP protocol specification`、`HomeKit pair-setup TLV8 airplay`、`FairPlay fp-setup airplay`、`realtime audio RTP AirPlay 2 type 96`、`MiPlay protocol`、`miplay 8899`、`MiConnect mdns _mi-connect`。

**中文检索词**：小米妙播 协议、米连 MiConnect、小米音箱 投屏 协议 抓包、妙播 多设备 同步、澎湃OS 妙播、小米妙播 开源。

**检索手段**：GitHub Search API（按 `miplay`、`airplay2`、`airplay receiver` 等关键词 + topics）、GitHub REST API（核实 stars/license/created_at）、GitHub raw README、官方 dev.mi.com、web.archive.org 快照、本地 grep（`.research/mpfw`、`downloads/`、`vendor/`）。

**分析环境**：Windows 11 + DSH（DeepSeek Harness），2026-11-18；工具：`web_fetch`/`web_search`、GitHub API、`grep`/`read`、MSYS bash、sparse git clone。

## 9. 更新记录

- 2026-11-18：初版；建立七章结构、登记 AirPlay 与 MiPlay 全部已知来源、记录 3 类抓取失败与 3 项许可冲突。
- 2026-11-18（v1.1）：补充过程稿索引（§5.1）；把 UxPlay/GPL-3.0、goplay2/Apache-2.0、airplay2-receiver“无 LICENSE（404 验证）”、xenos1337/MIT 的许可证核实结果落到 §2.3；AirPlayServer 本地发布物版本由 `v1.2.5` 更正为 **1.3.1**（`deps.json` 证据）并补 zip SHA-256。
- 2026-11-18（v1.2）：02/04 完成增量合并——13 号补丁 19 条并入 02（02 从 771 行增至 885 行），21 号稿并入 04、24 号补丁 18 条、25 号补丁 12 条并入 04（04 从 624 行增至 1357 行）；§5.1 过程稿状态全部改为“已并入/已套用”。
