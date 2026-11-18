---
doc_id: docs-index
title: AirPlay / AirPlay 2 与小米 MiPlay 协议调研报告（总索引）
audience: AI agent / 工程师
status: final
updated: 2026-11-18
confidence_scale: A | B | C | D
language: zh-CN
---

# AirPlay / AirPlay 2 与小米 MiPlay 协议调研报告

> 目标读者：需要**直接实现协议兼容层**的 AI Agent 与工程师。本文档集刻意写成“事实 + 出处 + 置信度 + 未解缺口”的结构，而不是科普文章；每个可执行结论都能追到源码行号、真机抓包或官方文档。
>
> 调研对象：苹果 AirPlay（AirPlay 1 / RAOP）与 AirPlay 2；小米妙播 MiPlay（含 MiConnect/米连、Lyra/Continuity、WFD 媒体通道）。
> 调研范围：开源实现（发送端 + 接收端）、设备自动发现、加密与密钥派生、投放协商、数据格式、设备类型、封面/歌词/播放进度/按键事件、多设备协同。
> 明确排除：`E:\Project\miair_play` 仓库自身的 `miaird/`、`src/miair_play/` 实现代码（按要求“忽略当前文件夹中已有代码”）；本报告只把它们当作待验证的第三方协议实现的**旁证来源**之一。

## 0. 证据分级与写作约定

| 级别 | 含义 | 典型来源 |
| --- | --- | --- |
| **A** | 一手代码 / 官方文档 / 固件反汇编**直接**证实 | 开源仓库源码行、Apple 官方文档、厂商 APK/固件 disasm、真机抓包字节 |
| **B** | ≥2 个**相互独立**来源一致，或同一来源的多次实测一致 | 两个独立实现 + 抓包一致 |
| **C** | 单来源、二手转述、或逆向推断（未实测） | 单篇博客、单个实现的行为、推断的字段语义 |
| **D** | 未知 / 存疑 / 明确未验证 | 文档中标注 `unknown`、`TODO`、负面实验结果 |

规则：
1. 任何**命令码、端口、mDNS 服务名、密钥派生公式、帧字段偏移**必须给出引用（`path:line`、URL 或抓包文件名）；写不出来的不写。
2. 二手信息（尤其转述“某某许可为 MIT”）必须回原始仓库核对；本报告有已知的许可证相互矛盾案例（见 03 章），一律按原始 `LICENSE` 文件为准并注明冲突。
3. 负面结果（发了但设备断连、抓包没抓到、字段解不出）与正面结果**同等重要**，用“未验证/否定结果”显式记录，避免后续 Agent 重复踩坑。
4. 区分“协议规范”与“某实现的行为策略”。例如“发送端缓冲 1.0s”是某实现策略，不是协议下限。

## 1. 文档索引

| 文档 | 内容 | 主要回答的问题 |
| --- | --- | --- |
| [`01-airplay-implementations.md`](01-airplay-implementations.md) | AirPlay 1/2 开源实现清单：发送端与接收端、语言、许可证、完成度、可复用模块 | 有哪些轮子？各自能干什么、不能干什么？ |
| [`02-airplay-protocol.md`](02-airplay-protocol.md) | AirPlay 1（RAOP）与 AirPlay 2 协议线级细节 | 发现（mDNS/TXT）、配对与加密、RTSP 协商、RTP/RTCP、元数据与遥控、多房间 |
| [`03-miplay-implementations.md`](03-miplay-implementations.md) | MiPlay/MiConnect 开源实现与逆向资料清单 | 有谁实现了？许可证与可信度？有哪些可直接读的证据仓库？ |
| [`04-miplay-protocol.md`](04-miplay-protocol.md) | MiPlay 协议线级细节：发现、8899 控制帧、SafetyAuth/SafetyData 加密、WFD/RTP 媒体、多设备时钟 | 小米妙播到底怎么发包、怎么加密、怎么组多设备？ |
| [`05-bridge-and-gaps.md`](05-bridge-and-gaps.md) | 双向桥接（AirPlay→小米音箱 / 小米手机→AirPlay 设备）的八维度对照表、可映射字段、结构性缺口、延迟预算、P0–P4 实现路线 | 要做桥接，哪些字段能直接映射？哪些映射不过去？先做哪个方向？ |
| [`06-sources.md`](06-sources.md) | 全部引用：URL、仓库 commit、本地目录与抓包文件、抓取失败记录、检索词 | 每个结论从哪里来？怎么复现？ |

### 按调研问题的跨章索引（用户原始 8 问）

| 调研问题 | AirPlay / AirPlay 2 | MiPlay（小米妙播） |
| --- | --- | --- |
| 开源实现（发送端 + 接收端） | 01（接收端 §2–§3、发送端 §4–§5、选型 §7） | 03（官方入口 §2、开源总览 §3、发送端 §4、接收端 §5） |
| 不同澎湃 OS / HyperOS 版本差异 | 不适用（Apple 侧按 features/协议代际区分，见 02 §3/§4） | 03 §6（版本矩阵与协议栈分代）、04 §4.7（认证/加密维度）、04 §2.5（appsData 两代） |
| 设备自动发现机制 | 02 §3（mDNS/DNS-SD、TXT、features/flags/statusFlags） | 04 §2（mDNS `_mi-connect`/`_lyra-mdns`、5355 C 级、appsData、无 SSDP） |
| 加密 / 解密方法 | 02 §5（HAP pair-setup/pair-verify、ChaCha20-Poly1305、FairPlay、RAOP AES） | 04 §4（legacy 挑战、SafetyAuth、SafetyData v1、Lyra、密钥派生） |
| 音视频投放协商流程 | 02 §6（RTSP 全时序、SETUP/RECORD/SETPEERS）+ §10（镜像） | 04 §5（legacy-clear bootstrap、SafetyAuth 插入点）+ §6.1/§6.5（反向 WFD RTSP） |
| 数据格式 | 02 §4（audioFormat 掩码）+ §7（RTP/RTCP/ALAC/镜像包） | 04 §6（AAC/ADTS/PES/TS/RTP、TCP 分帧、PES AES、时钟） |
| 设备类型定义 | 02 §4（model 前缀/ThirdParty*/features 判定） | 04 §4.8（能力字段、0x001F 设备信息、类型/身份陷阱） |
| 封面 / 歌词 / 视频 / 播放进度 / 按键事件 | 02 §8（DMAP/JPEG/progress/DACP/AP2 updateInfo）、§10（视频/镜像） | 04 §7（SetMediaInfo、0x0022、进度、按键、封面、歌词、视频/镜像） |
| 多设备协同播放机制 | 02 §9（PTP/RTCP、SETPEERS、audioLatencies） | 04 §8（发送端时钟主、TIME_OFFSET、组会话、63 台、门控与延迟） |

### 快速答案摘要（Agent 先读这里）

- **AirPlay 2 是加密 RTSP + ChaCha20-Poly1305 控制通道 + HomeKit 配对（SRP-6a/X25519/TLV8）**，音频走 type 96（realtime ALAC/UDP）或 type 103（buffered AAC/TCP 定时）；密钥由配对共享密钥派生/直接截取，见 [`02-airplay-protocol.md`](02-airplay-protocol.md) 第 3–5 节。
- **AirPlay 1 是明文 RTSP + RSA/AES 音频密钥 + FairPlay（可选）+ DACP 反向遥控**，元数据走 `x-dmap-tagged`，进度走 `text/parameters`，见 [`02-airplay-protocol.md`](02-airplay-protocol.md) 第 2、6 节。
- **MiPlay 不是 DLNA**：发现靠 `_mi-connect._udp`（+`_lyra-mdns._udp`）mDNS，控制靠 **TCP 8899 私有 `$` 帧**（命令号 + 序号 + 大端长度 + OPack/JSON/密文），认证有 **legacy `0x0028/0x0029` HMAC-SHA1 挑战** 与 **现代 `0x1400–0x1403` SafetyAuth + SafetyData AES-128-CBC 封装** 两条路径；媒体是**反向 WFD RTSP + RTP/MPEG-TS(AAC-LC)**，见 [`04-miplay-protocol.md`](04-miplay-protocol.md)。
- **多设备协同**：AirPlay 2 靠 PTP/RTCP 时间同步 + `SETPEERS`/`db` 音量；MiPlay 靠**发送端共享时间线 + UDP 40 字节校时 + TIME_OFFSET**，协议上限 63 台，见 02 章第 8 节与 04 章第 8 节。
- **最大的未知**：小米的 Lyra/Continuity 受信任身份（`authKey/streamKey/streamIV`）如何在不 root、非小米系统上取得——这是第三方 MiPlay 发送端的真正门槛，见 04 章“缺口”。
- **桥接可行性一句话**：MiPlay 手机 → AirPlay 设备（方向 A）可先做，MiPlay 接收端已有 MIT 参考 + AirPlay 发送端库成熟；AirPlay 源 → 小米音箱（方向 B）被「MiPlay 发送端 post-auth 首命令未知」阻塞，属 P2 风险项。封面/歌词/进度/按键多数是结构性不可映射，见 [`05-bridge-and-gaps.md`](05-bridge-and-gaps.md) 第 0、2 节。

## 2. 调研方法与证据来源

1. **一手代码优先**：GitHub 仓库通过 GitHub API 核对 `stars/license/language/created_at`，再读 README + 源码目录 + 关键文件行；克隆到本地 `.research/` 与 `downloads/`、`vendor/` 以便 grep（见 06 章）。
2. **官方文档**：Apple 未公开 AirPlay 规范（仅 MFi 计划内），因此使用第三方逆向规范（openairplay/airplay-spec、emanuelecozzi 文档）并标注其“基于 Apple TV 5.0 / iOS 5.1 逆向”的局限；小米妙播只有开发者接入文档（`dev.mi.com` pId=1944），无协议细节。
3. **真机/抓包**：本报告引用的第三方证据包含 S12 小爱音箱、LX06 音箱（固件 1.88.51 / 1.94.13）、小米 13 Pro（HyperOS 3.0.313.0）真机 root 抓包、苹果真机（Apple TV/HomePod）行为记录；均为第三方项目公开记录，非本仓库实测。
4. **网页存档**：`emanuelecozzi.net` 直连抓取失败，改用 `web.archive.org` 快照；失败记录集中在 06 章，避免重复尝试。
5. **交叉验证**：同一事实至少找两个独立来源；仅有单来源的写入标注 **C**，并在 05/06 章列为待验证。

## 3. 术语表

| 术语 | 说明 |
| --- | --- |
| RAOP | Remote Audio Output Protocol，AirPlay 1 的音频协议（RTSP + RTP） |
| AP2 | AirPlay 2，支持多房间、缓冲音频、HomeKit 配对、加密控制通道 |
| HomeKit 配对 | HAP 的 TLV8 配对流程（M1–M6），AirPlay 2 复用它做设备身份 |
| FairPlay | 苹果 DRM/密钥交换（`/fp-setup` M1–M6），用于加密音频密钥 |
| DACP | Digital Audio Control Protocol，AirPlay 1 的反向遥控协议（`_dacp._tcp`） |
| mDNS / DNS-SD | 局域网服务发现，`_airplay._tcp`、`_raop._tcp`、`_mi-connect._udp` 等 |
| TXT 记录 | DNS-SD 的服务元数据，AirPlay/MiPlay 的能力位、设备状态都在这里 |
| MiPlay / 小米妙播 | 小米基于局域网的音频投送（开发者文档名），底层是 MiConnect/米连 + WFD 媒体 |
| MiConnect / 米连 | 小米设备互联底层（8899 控制通道、CoAP、Safety 加密、IDM/MPAS） |
| Lyra / Continuity | 小米受信任设备会话体系，提供 `authKey/streamKey/streamIV` |
| WFD | Wi-Fi Display，MiPlay 借用其 RTSP 协商与 RTP 媒体封装 |
| SafetyAuth / SafetyData | MiPlay 现代认证（0x1400–0x1403）与加密容器（v1 头 + AES-128-CBC + CRC32/MPEG-2） |
| OPack | 小米自有的紧凑 TLV 编码，SafetyAuth 命令 JSON 的外层 |
| KCP / MPT | 小米在 WFD `Transport: RTP/AVP/MPT` 下使用的可靠 UDP 传输 |
| PTP / NQPTP | 精确时间协议；shairport-sync 用其伴随程序做 AirPlay 2 同步 |
| TIME_OFFSET | MiPlay 多设备共享时钟的偏移量（发送端组级选值） |
| 置信度 A/B/C/D | 见第 0 节 |

## 4. 阅读顺序建议

- **只要结论/选型**：本页“快速答案摘要” → `05-bridge-and-gaps.md` 的 §2 八维度对照总表与 §3.2 必须映射的字段。
- **要写 AirPlay 接收端**：`01` → `02`（第 2–5 节）→ `06` 的参考实现清单。
- **要写 AirPlay 发送端**：`02`（第 3、5、7 节，尤其加密 RTSP 与 realtime ALAC 的坑）→ `01` 的发送端表。
- **要写 MiPlay 发送端**：`04`（第 3–6 节）→ `03` 的 MiPlayForWindows/FusionPlay 证据仓库 → `05`。
- **要写 MiPlay 接收端**：`04`（第 3–6 节的反向读法）→ LX06 接收端证据（04 章引用 `.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md`）。

## 5. 状态与维护

- **状态：final（2026-11-18）**。七章已全部合并完成：02 由 12 号草稿经 13 号补丁（19 条）并入；04 由 21/22/23 号草稿经 24 号（18 条）与 25 号（12 条）补丁并入；01/03/05 由 10/11/20/30 号草稿与 lead 笔记本合并。
- 过程稿与最终稿的差异保留在 `docs/drafts/`（`00-lead-*` 为调研者手记；`1x/2x/3x-*` 为分工草稿；`*-deltas.md` 为可直接复读的补丁清单，均已套用）。
- 新证据若推翻旧结论：在该章“更正记录”小节追加，不要静默覆盖；同时更新 `06-sources.md`。
- 未知项统一汇总在 `05-bridge-and-gaps.md` 的“未解缺口清单”，按“影响实现程度 × 验证成本”排序。
