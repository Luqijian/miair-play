# 小米妙播（MiPlay）开源实现与 HyperOS 版本差异调研

> 调研时间：2026-11-18。范围：MiPlay（小米妙播 / 妙播 / 米连 mi-connect）官方开放能力、公开开源实现、HyperOS 版本差异证据。
> 置信度标记：**A** = 源码或官方文档直接证实；**B** = ≥2 个独立来源一致；**C** = 单源 / 社区推断；**D** = 无公开证据 / 未知。
> 免责：文中出现的协议常量均来自社区逆向工程，可用于互操作研究，但不代表小米官方规范，也可能随固件变化。

## 0. 关键结论（TL;DR）

1. **MiPlay 是小米私有的系统级局域网音频投送协议，不是 DLNA、不是 AirPlay、也不是标准 Miracast。** 控制面 = mDNS 私有服务记录 + 私有二进制命令（TCP 8899 的 `$` 帧，或新版 CoAP/Lyra/NetBus 通道）；媒体面 = 反方向的 WFD/RTSP 会话 + RTP/MPEG-TS + AAC。官方文档只把它描述为"基于局域网的音频流转能力"。[A，官方文档 pId=1944 + 多份社区源码]
2. **官方开放能力只覆盖手机/平板应用侧"入口 + 状态查询"，不开放协议、不开放接收端。** 公开可拿到的只有 Maven 坐标 `com.mi.milink:miplay-open-sdk:1.0.0`、`MiPlayAudioManager.openRoutePicker()`、`Settings.Global` 的 `miplay_audio_cast_state`。协议细节、接收端 SDK、设备证书均未公开。[A，官方文档 pId=1944]
3. **公开的 MiPlay 发送端只有 1 个：`SUlTlUS/MiPlayForWindows`（C#，Windows，逆向实现，仓库无 LICENSE）。** 手机侧（Android/HyperOS）发送端没有开源实现，原因是发送能力位于闭源系统服务（`com.milink.service` / `com.xiaomi.mi_connect_service`）并依赖 Binder 系统权限、Lyra 会话密钥与设备身份同源校验。[A/B，见 §2.9]
4. **接收端有三条主线：`FusionPlay-Android`（Rust，AGPL-3.0，覆盖最全）、`Para-Ecoli/miplay-bridge`（Go，CC BY-NC-SA 4.0，接 DLNA 双协议）、`DjangoAILab/CastFabric`（Python，MIT，本仓库 `vendor/castfabric` 的上游，只实现 legacy-clear 分支）。** 三者对协议的核心认知高度一致（mDNS `_mi-connect`、8899、0x0028/0x0029 挑战、0x1400–0x1403 Safety、0x0040 + `wfd://`、反向 RTSP/RTP）。[A，三份源码]
5. **HyperOS 1.0 / 2.0 / 2.1 / 3.0 与 MIUI 14 之间，MiPlay 的行为差异没有公开官方 changelog；能证实的只有"协议栈分代"与零散接收端注释。** 例如 HyperOS 3.0.313 固件仍保留同一套 16 位命令表，但新系统服务已换成 Continuity/NetBus/Lyra 架构。版本 × 行为矩阵中大部分格子只能写"无公开证据，未知"。[A/D，见 §3]

---

## 1. 概念与定位

### 1.1 官方定义与产品边界

| 项目 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 官方定义 | "小米妙播是基于局域网的音频流转能力，用户可以将小米手机/平板上的媒体音频，无缝流转至小米音箱、小米电视" | [dev.mi.com pId=1944](https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944)（更新 2026-06-29） | A |
| 两个子能力 | 音频投射（本文主题）；视频投射（2024-11 文档，已支持爱奇艺，投电视/汽车） | pId=1944、pId=1951、[ab0006](https://hyperos.mi.com/continuity/abilities/ab0006) | A |
| 形态 | 系统级投送：控制中心"小米妙播"入口、应用内播放页入口；非 App 级私有投屏 | pId=1944、ab0006 | A |
| 设备范围 | 手机/平板 → 音箱、电视、电脑（需"小米电脑管家"）、汽车（YU7/SU7 全系） | ab0006 | A |
| 多设备 | "勾选多个扬声器可以高精度同步播放，至多支持 8 个设备" | ab0006 | A |
| 系统版本要求 | 手机/平板 Xiaomi HyperOS 1 及以上；视频妙播需 HyperOS 1.0.23.11.8.UNCCNXM+ | ab0006 | A |
| 历史 | 2021-08 随 MIUI 12.5.7.0+ 发布，最初即宣传最多 8 台同步；2021-09 适配 MIX4/平板 5 等 30+ 机型 | 百度百科「小米妙播」（C/D 级百科） | C |
| 组成结构 | 对外是"HyperConnect/融合设备中心"的一个能力；对内是发现 + 鉴权/安全通道 + 控制命令 + 媒体传输四段 | 社区源码（FusionPlay/CastFabric/MiPlayForWindows） | A |

### 1.2 与 DLNA、AirPlay、Miracast/WFD、小米妙享/妙播多设备的关系

| 对比项 | MiPlay（小米妙播） | DLNA/UPnP | AirPlay | Miracast / WFD |
|---|---|---|---|---|
| 归属 | 小米私有，HyperOS/MIUI 系统能力 | 开放标准（UPnP AV） | 苹果私有标准 | Wi-Fi 联盟标准（Wi-Fi Display） |
| 发现 | mDNS `_mi-connect._udp.local.`（新机另见 `_lyra-mdns._udp.local.`），TXT 含 app id 5 / sec / dev / appsData | SSDP（UDP 1900）+ 设备描述 XML | mDNS `_airplay._tcp` / `_raop._tcp` | WFD IE / P2P 或 TDLS 发现 |
| 控制 | 私有 `$` 帧（magic 0x24 + u16 cmd + u16 seq + u32 len），或新版 CoAP/UDP 56666 / Lyra NetBus | SOAP AVTransport / RenderingControl | RTSP + 私有二进制 plist | RTSP（WFD 标准命令） |
| 媒体 | **反方向** WFD RTSP（手机作 source 连接收端）+ RTP/MPEG-TS + AAC-LC 48 kHz stereo；Safety 会话中 AU 再加密 | HTTP 拉流 / RTP | RTP + ALAC/AAC，FairPlay 加密 | MPEG-TS + H.264 视频（异步音频可带） |
| 方向 | 手机（source）→ 音箱/电视（sink）；与标准 WFD/投屏相反 | 控制点 → 渲染器，渲染器拉流 | 发送端 → 接收端 | 发送端 → 接收端 |
| 与 MiPlay 是否互通 | — | 不互通；但同一设备可同时实现二者（MiPlayForWindows、miplay-bridge、CastFabric 都是"双协议"） | 不互通（FusionPlay、MiXPlay 分别实现） | 仅借用 RTSP 会话外形：URL 形如 `rtsp://{host}/wfd1.0/streamid=0`、`wfd_client_rtp_ports`、`?mirrorMode=1`，但不是标准 Miracast（媒体是 AAC 音频而非 H.264 视频） |
| 官方口径 | "小米妙播功能是基于 WIFI"（社区转载的营销页，常被解读为"不走 DLNA"） | — | — | — |
| 置信度 | A（协议要素出自多份源码） | A（标准） | A（标准） | A（RTSP 要素出自 FusionPlay/miplay-bridge 源码；"借用而非标准"为 A/B） |

补充：

- **小米妙享中心 / 融合设备中心**是 UI 层：MIUI 14 叫"小米妙享中心"，只支持部分有屏设备与音箱的画面/音频流转；HyperOS 起改为"融合设备中心"，把多个设备实时组网、一屏查看。妙播是其中的音频投送子能力。[C，社区文章 2024]
- **妙播多设备**：官方至多 8 台同步；公开实现里只有 MiPlayForWindows 做了多音箱"同帧共享"（2–63 台，左右声道分组编码，不承诺严格同步，见 §2.1）。[A/C]
- **"妙播"一词在中文语境有多义**：本文只指小米妙播；腾讯"妙播"（AI 直播）等同名产品无关。

### 1.3 官方开放能力：开发者文档、SDK 与 API

| 能力 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 文档入口 | 开发指南（音频）pId=1944；业务介绍（音频）pId=1912；业务介绍（视频）pId=1951；MediaSession pId=1602 | dev.mi.com | A |
| Maven SDK | `implementation 'com.mi.milink:miplay-open-sdk:1.0.0'`；官方文档中仓库地址被打码为 `xxxxx/仓库地址` | pId=1944 | A |
| 前置条件 | 应用必须适配 Google 原生 MediaSession，妙播才会把其识别为"可投射媒体音频" | pId=1944 → pId=1602 | A |
| 入口 API | `MiplayAudioManager.openRoutePicker()`：拉起系统级附近设备选择器；返回 0 成功 / -1 本机妙播服务不支持 / -2 调用方无权限 | pId=1944 | A |
| 状态 API | `getCastState()`（1 投射中 / 0 非）与 `registerCastStateCallback(CastStateCallback, Handler)` 均标记"即将弃用" | pId=1944 | A |
| 推荐状态监听 | 监听 `Settings.Global` 的 `miplay_audio_cast_state`（0/1），用 ContentObserver | pId=1944 | A |
| 支持查询 | `static boolean supportMiPlay(Context)` | pId=1944 | A |
| 生命周期 | `release()` 必须随页面退出调用；构造为 `MiplayAudioManager(Context, String ref)` | pId=1944 | A |
| 适配建议 | 入口放播放页、功能名用"小米妙播"、拉起选择器前更新 MediaSession Meta | pId=1944 | A |
| 未开放 | 协议帧格式、接收端 SDK、设备证书/信任根、桌面/音箱侧接入、视频妙播 SDK | pId=1944 全文无相应内容；社区逆向亦未发现公开证书链 | A |

最小接入示意（按官方文档归纳，Java）：

```java
MiplayAudioManager mgr = new MiplayAudioManager(context, "your_ref");
boolean supported = MiplayAudioManager.supportMiPlay(context);
mgr.registerCastStateCallback(state -> { /* 1 投射中 / 0 非投射中，已弃用 */ }, handler);
int ret = mgr.openRoutePicker(); // 0 成功 / -1 不支持 / -2 无权限
// 推荐：监听 Settings.Global "miplay_audio_cast_state"
// 退出页面时 mgr.release();
```

> 官方 API 只让应用"拉起系统投送面板 + 读状态"，真正的发现、鉴权、编码、传输全部在系统服务里，因此**仅靠官方 SDK 无法做接收端，也无法自建发送端**。

### 1.4 协议全景（社区逆向结果汇总）

| 层次 | 机制 | 关键细节 | 出处 | 置信度 |
|---|---|---|---|---|
| 发现 | mDNS/DNS-SD | 服务 `_mi-connect._udp.local.`；TXT：`apps=[5]`、`sec=2`、`dev=4`、`devclass`、`version=65545`、`idHash`、`appsData`（base64 容器，含控制端口 + `mico.device_id` UUID）；新机还需同时发布 `_lyra-mdns._udp.local.`（TTL 120 s），二者出现在同一轮扫描 | FusionPlay `discovery.rs`、miplay-bridge `mdns.go`、CastFabric `mdns.py`、MiPlayForWindows `miplay-research.md` | A |
| 控制（legacy） | TCP 8899 私有帧 | `$`(0x24) + cmd u16be + seq u16be + len u32be + payload；最大 payload 4 MB | 同上 | A |
| 鉴权（legacy-clear） | 0x0028 → 0x0029 | 接收端先发 0x0028（16–17 位十进制字符串挑战）；发送端回同序号 0x0029，payload = lowercase hex(HMAC-SHA1(key=ASCII(lowercase hex(MD5("0.0.0.0"))), msg=原始挑战字节)) | FusionPlay/CastFabric/miplay-bridge 三份实现互相印证；MiPlayForWindows 在真机 S12 上验证 | A |
| 鉴权（现代） | 0x1400–0x1403 + SafetyData | 0x1400 SafetyInfo（JSON offer）→ 0x1401 ack → 0x1402 SafetyAuth（`authMsg = MD5(十进制微秒时间戳)`）→ 0x1403 ack；算法号 1=MD5、2=SHA-1、4=SHA-256；S12 实测选择 (authKey=1, authAlgorithm=4, integrity=1, aesKey=1, aesIv=2) | MiPlayForWindows 静态分析 + FusionPlay/miplay-bridge 源码 | A |
| 安全封装 | SafetyData 信封 | 9 字节头：version=1 / flags=0xE0（加密+填充+完整性）/ padding / integrity(CRC32-MPEG2，wire 需字节反转)；AES-128-CBC，密钥取 authKey 前半，IV 声明 type-2 但真机首个出站流量按 type-1 行为使用（"type-1-compat"）；TS 0x1E 标签区分 cmd/ack | FusionPlay `protocol.rs`/`media.rs`、miplay-bridge `safety.go`、CastFabric `safety.py` | A |
| 控制命令族 | 定长命令表 | 0x0000/0x0001 Open；0x000C/0x000D 音量；0x001E/0x001F GetDeviceInfo；0x0028/0x0029 挑战；0x0036/0x0037 版本；0x0040/0x0041 SetPlaySource；0x0058/0x0059 SetLocalDeviceInfo；0x0022 NOTIFY；0x0416/0x0417 源能力更新；0x1400–0x1403 Safety | 四份实现命令表一致（个别命名差异：FusionPlay 把 Safety 记作 0x00/0x01/0x02/0x03 相对 0x14xx 基址） | A |
| 媒体建立 | 0x0040 + `wfd://` | 控制中心发起播放后，发送端发 0x0040（payload 为 JSON，HyperOS 3 固件中字段序 `ref_channel/ref_function/ref_content`），随后发 `wfd://<sender-ip>:<port>?mirrorMode=1\0`；接收端据此发起 3 条反向 TCP（第 1 条 RTSP 握手，第 3 条走媒体，第 2 条辅助） | MiPlayForWindows 手机侧抓包；FusionPlay/miplay-bridge/CastFabric 接收端实现 | A |
| 媒体传输 | 反向 WFD RTSP + RTP | `OPTIONS/SETUP/PLAY`；`transport: rtp_mpegts_tcp`、`source_codec: aac`、`wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play`；RTSP 鉴权 `hmac_sha256_hex(auth_key, challenge)`；RTP PT 33 + MPEG-TS；AAC-LC 48 kHz stereo 约 256 kbps；RTSP 层还承载 `TIME_OFFSET`（媒体时钟）与接收端 4 Hz 遥测 | FusionPlay `media.rs`、miplay-bridge `rtsp.go`/`media.go`、CastFabric `rtsp.py`/`media.py`、MiPlayForWindows 真机记录 | A |
| 媒体加密 | AU 级 AES | Safety 会话内 AAC 访问单元再经 AES-128 加密（`MiPlayAudioAccessUnitCipher`）；非安全会话为明文 ADTS | MiPlayForWindows 源码；FusionPlay `media.rs` | A |
| 新版通道 | CoAP / KCP / Lyra / NetBus | mDNS 中 `_mi-connect` 的 SRV 指向 MiConnect CoAP（UDP 56666，路径 `/32`，protobuf 负载）；新系统服务里由 Lyra/NetBus/Continuity Binder 承载，8899 只是兼容入口 | MiPlayForWindows `MiPlayCoapMessageCodec.cs`/`MiPlayKcpProfile.cs`/docs；`com.xiaomi.mi_connect_service` 静态分析 | A/C |

---

## 2. 开源实现逐一分析

### 2.0 总览

| 项目 | 方向 | 语言 | 许可证 | 覆盖阶段 | 验证设备 | 热度/更新 | 置信度 |
|---|---|---|---|---|---|---|---|
| [SUlTlUS/MiPlayForWindows](https://github.com/SUlTlUS/MiPlayForWindows) | **发送端**（Windows → 小米音箱） | C#（.NET 10，Win11） | **无 LICENSE 文件**（版权保留） | 发现/CoAP/KCP/Safety/legacy/控制/WFD 编码/ADTS/AAC/多设备 | LX06 固件 1.94.13 实测出声；S12 部分命令无响应；Mi 13 Pro OS3.0.313 静态分析 | 2026-08-08 创建、2026-09-03 推送，约 19★ | A |
| [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | **接收端**（Android/Windows/macOS 接收） | Rust 核心 + Flutter/Android | AGPL-3.0-only | mDNS/Lyra+MiConnect/Safety/控制/反向 RTSP/RTP/AAC/媒体解密 | 未记录真机型号；目标平台为 Windows/macOS/Android | VER 1.2.4，约 27★ | A |
| [Para-Ecoli/miplay-bridge](https://github.com/Para-Ecoli/miplay-bridge) | **接收端**（Docker/NAS，双协议） | Go 1.24 | CC BY-NC-SA 4.0（含额外非商业限制） | mDNS/8899/legacy+Safety/反向 RTSP/RTP+TS/ffmpeg+aplay | 无真机型号记录；仅提 ES1371 声卡 | v0.1.x，约 13★ | A |
| [DjangoAILab/CastFabric](https://github.com/DjangoAILab/CastFabric)（本仓库 `vendor/castfabric`） | **接收端**（NAS，接实体 DLNA 音箱） | Python | MIT | mDNS/8899/legacy-clear/Safety 仅诊断/RTSP/RTP/AAC→DLNA | K60+M01 为计划中的真机 gate，尚未完成；模拟器自测不算互通证据 | vendor HEAD 5b7733e，0.10 预发布 | A |
| [juneix/MiXPlay](https://github.com/juneix/MiXPlay) / PyPI `mixplay-hub`、`miplay-hub` | **音频中枢**（服务端；接收端角色借用 FusionPlay） | Shell/Python/Rust | 仓库 LICENSE 为 **proprietary**；PyPI 元数据写 MIT | 通过 FusionPlay 桥接 MiPlay 接收 + 自有 AirPlay/全屋播放 | 无公开真机记录 | 2026-08 创建，约 20★；PyPI 1.4.6 | A（许可证矛盾见 §2.5） |
| [KiriChen-Wind/MiAir](https://github.com/KiriChen-Wind/MiAir) | DLNA/AirPlay（**非 MiPlay**） | Python | 无 LICENSE 文件 | 不覆盖 MiPlay | 小爱音箱 | 约 221★ | A |
| [deerwan/miair-next](https://github.com/deerwan/miair-next) | DLNA/AirPlay/Spotify（**非 MiPlay**） | Python + Vue3 | GPL-3.0 | 不覆盖 MiPlay | 小爱音箱 | 约 89★ | A |

> 星标数为 2026-11-18 抓取时快照，仅用于判断社区活跃度。

### 2.1 SUlTlUS/MiPlayForWindows（发送端，当前最重要）

| 项目 | 内容 |
|---|---|
| 定位 | README 自述名 "MiPlay Cast"：逆向实现 MiPlay（小米妙播）协议，把 Windows 音频投送到小米音箱；同时支持 DLNA（UPnP MediaRenderer）与 MiPlay 私有 AAC/WFD 路径 |
| 平台 | Windows 11 x64 Build 22000+，.NET 10；MSIX 打包，入站仅 TCP 49555–49565 |
| 编码 | MiPlay 路径需要带 `aac_mf` 编码器的 ffmpeg.exe（查找顺序：环境变量 `DLNACAST_FFMPEG` → 应用目录 → PATH）；AAC-LC 48 kHz stereo 约 256 kbit/s |
| 多设备 | 立体声模式支持 2–63 台 MiPlay 音箱共享同一份采集音频与媒体起点；左右组分别编码对应声道，同组共享同一组 AAC 帧；不承诺严格同步 |
| 附加组件 | 虚拟声卡驱动 `drivers/DLNACast.VirtualSpeaker`（测试签名，需开测试签名模式并重启）；`tools/DLNACast.Probe` 协议研究工具（会主动发包） |
| 不支持的 | AirPlay / QPlay；系统级多房间编组；Pause/Resume/AddMirror/切换目标；DLNA fallback |
| 验证 | LX06 固件 1.94.13 单音箱实测出声（用户确认，灯条亮）；S12 两台可完成 legacy 鉴权，但 post-auth 的 0x001E 无响应、8899 被设备主动关闭 |
| 关键源码 | `src/DLNACast.Core/MiPlay/` 下 100+ 文件：`MiPlayCoapMessageCodec.cs`、`MiPlayKcpProfile.cs`、`MiPlaySafetyAuthCodec.cs`、`MiPlaySafetyDataCodec.cs`、`MiPlaySafetyEnvelopeCodec.cs`、`MiPlaySafetyKeyDerivation.cs`、`MiPlayLegacySafetyChallengeCodec.cs`、`MiPlayCommandFrameCodec.cs`、`MiPlayMdnsDiscovery.cs`、`MiPlayMicoAppData.cs`、`MiPlayContinuity*ListenerState.cs`、`MiPlayWfdAudioPacketizer.cs`、`MiPlayWfdInterleavedFrameCodec.cs`、`MiPlayAdtsHeader.cs`、`MiPlayAudioAccessUnitCipher.cs`、`MiPlayCapturePresentationTimeline.cs` 等 |
| 逆向文档 | `docs/` 30+ 篇，如 `miplay-research.md`（86 KB）、`miplay-windows-audio-source-transmitter.md`（42 KB）、`miplay-lx06-mpas-receiver-evidence.md`（60 KB）、`miplay-tablet-output-timestamps.md`（83 KB）、`miplay-post-auth-official-command-order.md`、`miplay-post-auth-safetydata-state-boundary.md` |
| Android 移植 | `android/` 目录为全量移植计划，含 `MiPlayMdnsDiscovery.kt` 与 `docs/android-miplay-full-port-plan.md` |
| 已知问题 | 缓冲量 ≠ 端到端延迟；私有协议不保证所有型号/固件；多音箱不同步；S12 类设备在 post-auth 阶段缺 Binder 侧 AppInfo/NetName/Listener 状态，0x001E 等命令无应答；仓库无 LICENSE，**不可视为可复用开源代码** |

协议覆盖与可复现证据（A 级，来自其文档与真机记录）：

1. 手机侧 normal source 全程可用**明文 legacy `$` 帧**完成 bootstrap，完全不发 0x1400–0x1403：`0x0028 → 0x0036/0x0029 → 0x001E(空) → 0x0037 → 0x0058 → 0x001F/0x0059 → 0x0058/0x0034 → 0x0035/0x000F/0x001D/0x0022 → 0x0040 JSON → wfd://`。
2. 对 LX06：静音 AAC（48 AU / 14,868 B）与 440 Hz 正弦（96 AU / 84,632 B / 2,048 ms）均被接受；系统 loopback 音频"字节送达但无声"的根因是媒体时钟错误（官方 `TIME_OFFSET` 与首 PCR 差约 1 秒），修正后一次会话（938 AU → 964 RTP，848,640 B / 20,010.7 ms）用户确认可听。
3. RTP 时间戳使用 90 kHz 量化：`floor(index * 21,333 µs * 90,000 / 1,000,000)`；大 AU 拆多包共享同一时间戳，marker 只在最后一包；pat/PMT 按 AU 序号 0/13/18/23… 插入；启动需复刻突发 pacing。
4. 新系统栈：HyperOS 3.0.313 固件中 `libmirror-jni.so` 命令名映射完整（Open/GetDeviceInfo/Auth/AddMirror/SetPlaySource/SetDeviceInfo/SafetyInfo/SafetyAuth 及各自 Ack），手机侧源版本串 `3.2.5121919`；`0x0040` 负载由 `StatsUtils.ontrackDataToJson` 生成（字段序 `ref_channel/ref_function/ref_content`，例 `{"ref_channel":"playpage","ref_function":"single_room","ref_content":"music_wangyiyun"}`），`romVersion` 字段存在但为空串。

> 结论：这是目前唯一被真机验证到"出声"的公开 MiPlay 发送端；但它是**逆向工程产物 + 无许可证**，只能作为研究证据，不能直接复用其代码。

### 2.2 rosienosiesie/FusionPlay-Android（接收端，覆盖最全）

| 项目 | 内容 |
|---|---|
| 定位 | 面向全平台的局域网音乐投放**接收器**，支持 MiPlay、AirPlay、DLNA；Android 最低 API 21，适配 Android TV 遥控器 |
| 技术栈 | Flutter 3.32.8 / Dart 3.8.1 / NDK 28.2 / JDK 21 / cargo-ndk；Rust 核心 |
| 目录 | `flutter/`（UI）、`src/AirPlayReceiver.Core/`（AirPlay/DLNA/音频/JNI，Rust）、`src/FusionPlay.MiPlaySdk/`（妙播协议与媒体接收，Rust）、`src/FusionPlay.AndroidIfAddrs/`、`vendor/shairplay/`、`tools/`、`docs/` |
| MiPlay 核心文件 | `discovery.rs`（2,860 行）、`lyra.rs`（1,036）、`media.rs`（3,507）、`protocol.rs`（3,332）、`lib.rs`（381） |
| 目标平台 | Windows x86_64-pc-windows-msvc、macOS aarch64/x86_64、Android armv7/aarch64/x86_64 |
| 能力边界（README 自述） | 纯进程内实现，不启动 MiPCAudio/MAFSvr/小米电脑管家/小米互联服务；不伪造小米账号 ID 或序列号，日志 `vendor_attestation_verified=false`；公开妙播 SDK 只是手机应用侧入口，未公开接收端设备证书、硬件信任根或准入协议 |
| 连接阶段模型 | `transport_connected → secure_channel_established → identity_exchanged → capabilities_exchanged → media_session_established`；前四阶段不视为"正在播放"、不启用播控 |
| 发现策略（源码注释） | 只发 `_mi-connect` 在 current HyperOS 不够：发送端可能把它当 generic TV 或能力校验后拒绝；必须同时发 `_lyra-mdns`（TTL 120 s）与 query-scoped `_mi-connect`（TTL 10 s），且两条记录出现在同一轮 MiPlay 扫描；持久发布 `dev=2/18` 才让融合设备中心把它当作真实电视/平板 |
| 设备类型映射 | HyperOS MiPlay adapter：TV 3→2、automotive 8→5、sound 5→16；Pad 保持 NetBus PAD 2；旧固定值 0x15 会导致同一设备被当成两个逻辑设备 |
| 身份 | IDM 实例 UUID、Lyra 8 位服务实例 ID、媒体层 8 位设备 ID 分开生成并持久化；Windows 存于 `%LOCALAPPDATA%\FusionPlay\Identity\miplay-identity-v1.json`；三个身份字段必须同源，否则"最近发送端会拒绝 `_mi-connect` 身份字段不一致的 Lyra 记录" |
| 协议常量 | `PROTOCOL_VERSION = "2.1.5071614"`（0x0037 返回该串 + `\0`）；`FIRST_ENCRYPTED_NOTIFICATION_SEQUENCE=8`（MiPCAudio 单序号空间；HyperOS 会话的 mode/mediaInfoEx/state 从 5..7 开始，复用固定序号会让 pause/prev/next/seek 被当作重复丢弃） |
| 媒体 | RTSP `presentation_url=rtsp://{host}/wfd1.0/streamid=0`、`source_codec=aac`、`transport=rtp_mpegts_tcp`、`wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play`、`hmac_sha256_hex(auth_key, challenge)`；接收端约 4 Hz 回传 latency / RTP packet number / rolling bitrate；symphonia AAC 解码 + ADTS；AU 级 AES-128 |
| HyperOS 行为注释（C 级） | 消费 NOTIFY `key-pause/key-resume/key-prev/key-next/key-seek` 并转发手机 MediaSession；重放缓存 `SET_MEDIA_STATE=paused`；0x04xx 家族走 companion socket；通常先要 media info 再 OPEN；独立接收端音量缓存（不发 type-7 volume NOTIFY 会恢复旧值）；`sn`/`sourceName` 让 current HyperOS 保留 Lyra 记录；RTSP OPTIONS 中通告 UDP timer server |
| 工具 | `tools/probe_miplay_mdns.py`、`analyze_miplay_mdns.py`（采集/分析脱敏 mDNS）、`miplay-lyrics-sender-probe`（验证 HyperOS 是否通过 SetMediaInfo.mLrc 下发歌词） |
| 已知问题 | 未记录真机型号；Windows 上服务名用 Lyra/Mi Connect 格式但 SRV 目标必须用真实计算机名；只做接收端，不含发送端 |

### 2.3 Para-Ecoli/miplay-bridge（接收端，Docker + 双协议）

| 项目 | 内容 |
|---|---|
| 定位 | "妙播桥"：Docker 容器，把 NAS/小主机（3.5 mm、板载声卡、USB DAC）变成小米妙播 + DLNA 双协议接收器；基于 `WHWgogogo/LyraNest-Local-Output` 修改 |
| 技术 | Go 1.24（module `github.com/miplay-bridge/miplay-bridge`），`internal/miplay/*`：`control.go`（650 行）、`mdns.go`（683）、`media.go`（661）、`protocol.go`（386）、`receiver.go`（1,012）、`rtsp.go`（471）、`safety.go`（643），另有 protocol/control/mdns/media/receiver/rtsp/safety 测试 |
| 运行 | `network_mode: host`（UDP 5353、TCP 8899）；ffmpeg → aplay 实时管线（40 ms ALSA 周期、两级缓冲、预填 1 s）；DLNA 走 MPD，Web 控制台 8092；环境变量 `MIPLAY_ENABLED`、`MIPLAY_CONTROL_PORT=8899`、`MIPLAY_NAME`、`MIPLAY_ADVERTISE_ADDRESS`、`MIPLAY_PREBUFFER_US`、`BRIDGE_DATA_DIR`；设备身份持久化 `/data/miplay-device-id` 与 `/data/dlna-udn` |
| 协议覆盖 | mDNS 发现应答、8899 二进制控制、挑战应答、现代 Safety 加密通道（AES-128-CBC 状态化）、反向 WFD RTSP、RTP/MPEG-TS → PCM |
| 安全实现 | 值类型 0x1E、flags 0xE0、9 字节头、CRC32/MPEG-2、状态化 CBC（同方向 IV 接上一密文块）、`deriveType1AuthKey(localHost, localPort, peerHost, peerPort)`、入站 type-2 并保留 type-1 兼容候选、出站固定 "type-1-compat" |
| HyperOS/MIUI 注释（C 级） | "Current MIUI sources do not wait for an acknowledgement"（0x0416 只收不回）；`SET_VOLUME` 有三种形态（裸 4 字节 BE / 现代 MIUI 的 5 字节 0x00-tagged scalar / SafetyData 包裹）；"HyperOS 按路由缓存接收端音量，除非接收端在状态-only ACK 后发布 applied level，否则会恢复连接时旧值"；发布方式为 receiver-sequenced type-7 `volume` NOTIFY（对齐 MiPCAudio） |
| 验证 | 无真机型号/OS 记录；仅提 ES1371 声卡 + 48 kHz 有欠载风险（400 ms 环缓不足，需 1 s 预填）；飞牛论坛帖称实测 vivo 手机也能用妙播协议（C） |
| 已知问题 | 无 LICENSE 之外的额外限制说明（但 CC BY-NC-SA 已禁止商业转售/付费安装/捆绑硬件）；ALSA 低缓冲易 underrun；无多设备同步 |

### 2.4 DjangoAILab/CastFabric（接收端，MIT；本仓库 vendor 副本）

| 项目 | 内容 |
|---|---|
| 定位 | 跑在 NAS/Home Server 的本地音频投放服务：手机/电脑继续用 DLNA、AirPlay、妙播，声音统一送到实体 DLNA DMR 音箱；另提供 MCP/HTTP 接口给 AI Agent |
| 本地副本 | `vendor/castfabric`，git HEAD `5b7733e`（docs: record alpha.5 release and deployment），MIT |
| MiPlay 代码 | `miair/miplay/` 共 2,660 行：`protocol.py` 231、`mdns.py` 185、`control.py` 351、`receiver.py` 430、`rtsp.py` 293、`media.py` 308、`safety.py` 332、`probe.py` 118、`simulator.py` 407；测试 `tests/test_miplay_*.py` 10 个 |
| 协议来源声明 | `docs/research/miplay-protocol-sources.md`：明确参考 `openMiPlay/MiPlayForWindows`，但因该库无授权许可证，只做**干净室实现**、未 vendor 任何源码；AirPlay/DLNA 组件不作为 MiPlay 协议来源 |
| 实现范围 | 只实现 legacy-clear 分支：0x0028/0x0029 → 版本/设备信息/源身份/账号/镜像模式/音量/状态/心跳 → `setPlaySource` → NUL 结尾 `wfd://…?mirrorMode=1` → 3 条反向 TCP（RTSP + RTP）；只接受 RTP PT 33 + MPEG-TS；ffmpeg 解 48 kHz stereo s16le；SafetyAuth/SafetyData 仅作脱敏诊断，不声称互通 |
| mDNS | `_mi-connect._udp.local.`、app id 5、CoAP 56666、控制口 8899；TXT `name/version=65545/apps/ appsData/dev=4/sec=2/flags/idHash/commonData`；`appsData` = base64(0x81 长度 + 25 字节头 + JSON `{"mico":{"device_id":"<uuid>"}}`) |
| 真机状态 | README 称妙播声路 AAC→48 kHz stereo PCM→HTTP WAV/L16→DLNA DMR，AirPlay/妙播实时桥接听感约 4 秒；`CURRENT_STATE.md` 注明 simulator/self-scan ≠ MIUI 互通证据；真机 gate 计划为 K60 手机 + M01 音箱，尚未完成 |
| 已知问题 | 未处理 Safety 通道；未做多设备；控制端口固定起始 8899；跨设备发现依赖同一子网与组播 |

### 2.5 juneix/MiXPlay 与 PyPI `mixplay-hub` / `miplay-hub`（音频中枢）

| 项目 | 内容 |
|---|---|
| 仓库 | `juneix/MiXPlay`：2026-08-24 创建、2026-10-08 推送，约 20★，语言标注 Shell（实际含 Python/Rust 桥接）；自称"开放式音频中枢"，融合 AirPlay、MiPlay、DLNA、OwnTone、API、全屋播放 |
| 角色 | 服务端音频中枢，不是手机发送端，也不是纯 MiPlay 接收端：**MiPlay 接收能力桥接自 FusionPlay-Android**；README 称"接收端，安卓使用 FusionPlay-Android，支持 AirPlay2、小米妙播、DLNA 接收" |
| 许可证（重要矛盾） | 仓库 LICENSE 实为 **proprietary** 文本："Copyright (c) 2024-2026 juneix. All rights reserved. MiXPlay (MiPlay) is proprietary software."，仅允许个人非商业使用，禁止再分发/修改/逆向/商业转售；但 PyPI 文案称"小米妙播协议（MiPlay）：FusionPlay-Android (MIT)"，而 FusionPlay 上游实为 **AGPL-3.0-only**；三种表述互相冲突，存在许可证合规风险 |
| 依赖（PyPI JSON） | `mixplay-hub` 1.4.6（元数据 MIT）：aiohttp>=3.9、miservice>=3.0.1、zeroconf>=0.38、pycryptodome>=3.15、cryptography>=41、pillow、pystray、sounddevice>=0.5；`miplay-hub` 1.0.6（元数据 MIT）：aiohttp、miservice-fork、zeroconf、pycryptodome、cryptography、pillow、pystray、av>=10（win32） |
| 沿革 | `juneix/miplay`（Docker Hub 同名镜像，旧项目：把小米音箱桥接为 AirPlay 1 设备）→ MiXPlay（加入妙播接收）→ PyPI `mixplay-hub`（新名）、`miplay-hub`（旧名/早期包名） |
| 功能 | AirPlay 1 桥接、全屋多房间同步（付费预览）、Web 虚拟音箱、通用音频 API、OwnTone、Docker/飞牛 fpk；Web 8820；镜像 `ghcr.io/juneix/mixplay`；对比表自称"硬件加密门槛 小米独占 🔒" |
| 验证 | 无公开真机记录；全屋播放/串流节点/AirPlay2 为赞助解锁模块 |
| 结论 | 只能作为"FusionPlay 的下游集成参考"；其 MiPlay 协议实现并非原创，且许可证表述不可依赖 |

### 2.6 MiAir / miair-next（相邻项目，非 MiPlay）

| 项目 | 内容 |
|---|---|
| MiAir（KiriChen-Wind/MiAir，约 221★） | "为小爱音箱添加 DLNA 与 AirPlay 支持"；Python 3.12+，Web 8300，Docker/OpenWrt/macOS；README 引用 XiaoMusic、airplay2-receiver、Macast；**不含 MiPlay**；仓库根目录无 LICENSE 文件 |
| miair-next（deerwan/miair-next，约 89★） | 把音箱变成 DLNA 渲染器 + AirPlay 接收器 + Spotify Connect 设备，FastAPI + Vue3；在 MiAir 协议层上重构；**不含 MiPlay**；GPL-3.0 |
| 与 MiPlay 的关系 | 只是"小爱音箱改造"生态的同域项目；FusionPlay/CastFabric 的文档明确把 AirPlay/DLNA 组件与 MiPlay 协议来源区分开 |

### 2.7 `openMiPlay/MiPlayForWindows` 链接核实

| 疑问 | 核实结果 | 置信度 |
|---|---|---|
| 是否存在 `openMiPlay/MiPlayForWindows` 组织仓库 | **不存在**：原链接 404；GitHub 无 `openMiPlay` 组织下的可用仓库；实际项目为 `SUlTlUS/MiPlayForWindows` | A（HTTP 404 + 直接访问） |
| 为什么会被引用 | CastFabric 的 `docs/research/miplay-protocol-sources.md` 与设计文档写成 `openMiPlay/MiPlayForWindows`（旧称/误记），实际指的是 SUlTlUS 仓库；该引用同时说明"因无授权许可证而只做干净室实现" | A（本地源码） |
| 现状 | SUlTlUS/MiPlayForWindows 仍活跃（2026-09-03 推送），但仓库无 LICENSE，无 releases 说明可商用 | A |

### 2.8 其他线索

| 线索 | 内容 | 置信度 |
|---|---|---|
| GitHub topic `miplay` | 仅 4 个仓库匹配：MiXPlay、一个"竖屏小米电视竖装投射接收器"实验项目（Java，2026-07-19 更新，声明不含 OEM 二进制）等；未见其他独立 MiPlay 发送端/接收端 | A（topic 页）/ C（项目名未完全确认） |
| Gitee | 本次检索未发现 Gitee 上的 MiPlay 协议实现项目 | C/D（检索未命中，不排除存在） |
| ESP32 方案 | 有第三方文章描述 ESP32-S3 + PCM5102A 的 "miplay-mini-amp" 概念，无公开代码仓库，真实性待核 | D |
| 国产厂商手机 | 飞牛论坛帖称除小米手机外，实测 vivo 也能通过妙播协议投射（C）；说明协议可能被其他厂商系统实现，或该测试实际走了 DLNA | C |
| 与鸿蒙的传闻 | 2022 年有"妙播用了鸿蒙推流源码"的传闻，属社区争议，无证据 | D |

### 2.9 是否存在公开的 MiPlay 发送端（手机侧）开源实现？

**结论：不存在手机侧（Android/HyperOS）的公开开源发送端；存在 1 个 Windows 桌面发送端（MiPlayForWindows），但它不是官方 SDK，也没有许可证。**

| 角色 | 是否有开源实现 | 代表项目 | 说明 |
|---|---|---|---|
| 手机/平板发送端 | **否** | 无 | 发送能力内置于闭源系统服务 `com.milink.service` / `com.xiaomi.mi_connect_service`；依赖 Binder 系统权限（`BIND_CONTINUITY_SERVICE` 等）、Lyra/NetBus 连接、设备身份同源校验与 Safety 会话密钥 |
| Windows/桌面发送端 | 是（逆向，无 LICENSE） | SUlTlUS/MiPlayForWindows | 用 root 手机抓取 normal source 流量 + 固件静态分析复现；真机 LX06 出声；命令覆盖不完整（Pause/Resume/AddMirror 未实现） |
| 接收端 | 是（3 个主线 + 1 个桥接） | FusionPlay、miplay-bridge、CastFabric | 均基于公开资料与抓包独立实现；均以 legacy-clear 为最低可用集，Safety 通道完成度不一 |
| 官方 SDK | 仅发送侧入口 | `com.mi.milink:miplay-open-sdk:1.0.0` | 只提供 `openRoutePicker` 与状态查询；Maven 仓库地址在公开文档中被打码 |

手机侧发送端难以开源的根因（有证据支撑的推断，B/C 级）：

1. **系统服务闭源**：协议实现不在开放 AOSP 层，而在小米私有 APK/JNI（`libmirror-jni.so`、`libaudiomirror-jni.so`、`libmicontinuity.so`）中，且 Java 层只是薄封装。
2. **系统权限与 Binder 校验**：新栈的 `DeviceService/NetBusService/ContinuityConnectionManagerService` 要求 `com.xiaomi.permission.BIND_CONTINUITY_*` 系统权限、同进程调用与 medium 权限校验；普通 App 无法注册 NetBus listener/channel。
3. **设备身份与信任**：mDNS `appsData` 中的 `mico.device_id`、Lyra 服务实例 ID、IDM UUID 必须同源；HyperOS 会拒绝身份不一致的记录；官方还要求"分布式安全"层的设备可信验证（FusionPlay README 明确指出公开 SDK 不含接收端证书/信任根）。
4. **会话密钥来源**：`MiPlayAudioService` 只在设备已有 `lyraDeviceId` 且具备 Lyra 客户端时才 `connectCmdSession2`，并把 ProtocolSession JSON 作为参数；离线/缓存分支只从已有 Lyra 记录取 JSON，不会从 8899 或 mDNS TXT 生成密钥。
5. **官方只开放"入口"**：官方文档明确要求适配 MediaSession 后调用 `openRoutePicker()`，设备选择与投送策略由系统 UI 完成；第三方 App 没有"直接指定接收端并发起投送"的公开 API。

---

## 3. HyperOS 版本差异证据

### 3.1 方法与证据边界

- 可检索的证据类型：官方文档更新说明（只有能力介绍/最低版本，无 changelog）、固件与 APK 静态分析（可证"某版本仍存在某个命令/字段"）、接收端源码注释（描述"current HyperOS/MIUI"行为，但**不标版本号**）、社区文章（时间点明确，版本对应弱）。
- 官方从未发布 MiPlay 协议变更日志，因此**没有任何一条"HyperOS x.y 改了 MiPlay 某行为"的 A 级证据**。下表所有"A 级"只表示"该版本固件/文档中直接观察到的事实"，不表示"该版本首次引入"。
- 禁止推断：不能在缺少证据时写"HyperOS 2 改用了 X"。

### 3.2 版本 × 变化点 × 证据 × 置信度（主表）

| 版本/时期 | 发现与设备列表 | 鉴权与 Safety 通道 | 编解码/码率 | 多设备 | 投送入口/UI | 证据来源 | 置信度 |
|---|---|---|---|---|---|---|---|
| MIUI 12.5–13（2021–2022） | 妙播选择器可见小米音箱/电视；设备类型走 legacy `dev` 字段 | 存在 legacy 挑战（0x0028/0x0029）；Safety 通道是否存在无当时样本 | AAC 48 kHz stereo，反向 WFD；无当年固件样本，属"协议整体不变"的推断 | 宣称最多 8 台同步 | 小米妙享中心/控制中心"妙播" | 百度百科（C）；官方历史宣传（C）；协议常量由后续版本反推（B） | C |
| MIUI 14（2023） | 无独立证据 | 无独立证据 | 无独立证据 | 无独立证据 | "小米妙享中心"只支持部分有屏设备/音箱的画面、音频流转（社区文章） | shuajizhijia 等社区文章 | C |
| HyperOS 1.0（2023-10 起） | 官方能力页要求 HyperOS 1+；融合设备中心统一设备列表 | `com.milink.service 18.0.0.3` 已含 `CmdSource` + `DealSafetyDone` 链路（A，但 APK 版本 ↔ OS 版本映射未知，D） | 无公开证据 | 官方"至多 8 台" | 融合设备中心取代妙享中心（C）；PC 端妙播 2024-10 随跨端智联推送（C） | ab0006；MiPlayForWindows 静态分析；mydrivers/shuajizhijia | A（能力页）/ C（UI 变化）/ D（协议 ↔ OS 映射） |
| HyperOS 2.0（2024-10） | 无 MiPlay 专项证据 | 无 MiPlay 专项证据；同期出现 `com.xiaomi.mi_connect_service 5.1.251.10`（Continuity/NetBus/Lyra，apt 映射未知） | 无 | 无 | 澎湃OS 2 功能升级文章只提 CarWith 3.3.6（C），未提妙播 | 官方公众号转载、APKMirror 样本 | D（妙播行为）/ C（无关功能） |
| HyperOS 2.1（2025） | 无公开证据 | 无公开证据 | 无公开证据 | 无公开证据 | 无公开证据 | — | D |
| HyperOS 3.0（2025–2026） | 固件仍含 `MirrorOS3.apk`、`MiLinkOS3Cn.apk`；`libmirror-jni.so` 命令名映射完整（0x0000…0x1403） | 固件仍含 SafetyInfo/SafetyAuth 命令；`libCastSdk-jni.so` 含 `MiPlay_CastSDK` 字符串 | 源版本串 `3.2.5121919`；`0x0040` 负载带 `ref_channel/ref_function/ref_content` 统计 JSON；`romVersion` 为空 | 官方 8 台上限（文档未按版本变化） | 融合设备中心（沿用） | Mi 13 Pro OS3.0.313 固件（`docs/miplay-mi13p-phone-firmware-source-evidence.md`）；ab0006 | A（固件事实）/ D（相对 2.x 的行为差异） |
| 音箱固件（非 HyperOS） | LX06：1.74.1 平台桥 → 1.88.51（`usr/bin/mpas`、`/etc/init.d/miplay`）→ 1.94.13 真机；S12：legacy 鉴权可用但 post-auth 0x001E 无响应 | S12 两台 `lyra=False`，`_lyra-mdns` 0 台，只能走 legacy 8899 | LX06 1.94.13 接受 AAC-LC 48 kHz stereo 256 kbps | 无 | 无 | MiPlayForWindows 真机记录/反汇编 | A |

### 3.3 可确证的"协议栈分代"

| 维度 | 旧栈（legacy command session） | 新栈（Continuity/NetBus/Lyra） | 证据 | 置信度 |
|---|---|---|---|---|
| 系统服务 | `com.milink.service 18.0.0.3.2606041114` | `com.xiaomi.mi_connect_service 5.1.251.10` | APK 静态分析（SHA-256 记录于 MiPlayForWindows 文档） | A（样本级） |
| 控制入口 | TCP 8899 `$` 帧（`CmdSource`） | CoAP/Lyra/NetBus Binder（`DeviceService/NetBusService/ChannelServer`） | 同上 | A |
| 鉴权 | `CmdSource` + SafetyAuth（0x1400–0x1403），有 `DealSafetyDone` 回调链 | Java 层无 `CmdSessionControl/DealSafetyDone` 符号；native 有 `lyra::netbus::mpt::MiplayTransport*` 与 IDM URN | 同上 | A（样本级） |
| 设备身份 | 8899 + mDNS `_mi-connect`（含 `appsData`） | 额外 `_lyra-mdns`、Lyra secret JSON 会话密钥、IDM 服务 URN `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | 同上 + FusionPlay `lyra.rs`/`discovery.rs` | A |
| 对接收端的含义 | 只要实现 8899 + legacy/Safety 即可被老机型发现 | 新机型要求双 mDNS 记录、TTL 255、身份字段同源，且可能把未匹配路由当 generic TV | FusionPlay 注释、MiPlayForWindows 文档 | A/C |
| OS 版本映射 | **未知**（哪一代 HyperOS 开始默认新栈无公开证据） | 同上 | — | D |

### 3.4 音箱固件侧差异（与 HyperOS 无关，但直接影响兼容矩阵）

| 设备/固件 | 观察到的事实 | 证据 | 置信度 |
|---|---|---|---|
| LX06 1.74.1 | 平台桥阶段；无详细记录 | MiPlayForWindows `miplay-lx06-firmware-receiver-stack.md` | C |
| LX06 1.88.51 | `usr/bin/mpas`、`/etc/init.d/miplay`；mpas 含 0x001E handler（0x6825c `cmp #0x1e`、异步 0x65320 发 0x001F） | 同上（反汇编） | A |
| LX06 1.94.13 | 真机可出声（MiPlayForWindows 发送端）；接受静音/正弦/loopback 音频；媒体时钟需按 TIME_OFFSET/PCR 对齐 | 同上（真机记录） | A |
| 小爱音箱 S12 ×2（192.168.10.4 / 192.168.10.7） | legacy 挑战可用（回 0x0022）；`lyra=False`；8899 可连；post-auth 0x001E 无 ACK、8899 被关闭；SafetyAuth 可完成但缺 Binder 侧状态 | 同上 | A |

### 3.5 明确"无公开证据，未知"的清单

1. HyperOS 1.0 → 2.0 → 2.1 之间 MiPlay 发现/设备列表行为是否有变化：**未知（D）**。
2. HyperOS 各版本 SafetyInfo 默认参数（authKey/authAlgorithm/integrity/aesKey/aesIv 默认值）是否不同：**未知（D）**；仅观察到 S12 选择 `(1,4,1,1,2)`。
3. HyperOS 各版本 AAC 码率/声道/采样率是否变化：**未知（D）**；已知实现侧统一按 AAC-LC 48 kHz stereo 约 256 kbps 处理（A）。
4. HyperOS 各版本"至多 8 台"上限是否变化、同步机制细节：**未知（D）**；官方文档只写 8 台。
5. HyperOS 各版本投送入口 UI（控制中心入口位置、设备列表分组、是否支持"多选"）差异：只有 2024 年社区文章描述融合设备中心（C），无逐版本证据。
6. 视频妙播（爱奇艺）是否使用同一协议/端口、HY 各版本差异：**未知（D）**；无公开实现或抓包。
7. `com.milink.service` 与 `com.xiaomi.mi_connect_service` 各自对应哪一代 OS 默认启用：**未知（D）**；只能说 HyperOS 3.0.313 仍在同一固件里同时存在两套候选组件。
8. 新栈下 0x001E 无应答的根因（缺 Binder 状态 vs 固件未映射）：**C 级推断**，非定论。

### 3.6 对本项目 MiAirPlay 的启示

1. **接收端优先做 legacy-clear 分支**：三份开源实现都能用 0x0028/0x0029 + 8899 完成握手，K60/M01 真机 gate 应先跑通该分支（与 `docs/testing/miplay-real-device-checklist.md` 一致）。
2. **必须双服务发布**：只发 `_mi-connect` 在 current HyperOS 可能被当 generic TV；同时发 `_lyra-mdns`（TTL 120 s）与 query-scoped `_mi-connect`（TTL 10 s），并保证身份字段同源。
3. **mDNS IP TTL 必须为 255**，否则 HyperOS 丢弃应答。
4. **媒体时钟是出声关键**：反向 RTSP 的 `TIME_OFFSET` 与首 PCR 必须对齐，否则"字节送达但无声"。
5. **Safety 通道按需实现**：先用 legacy-clear 覆盖老固件；能拿到 K60/M01 的安全分支样本后再实现 0x1400–0x1403 + SafetyData（FusionPlay/miplay-bridge 可作参考）。
6. **多设备/同步先不做承诺**：官方 8 台同步语义未知，公开实现仅 MiPlayForWindows 有多音箱同帧发送（且不保证严格同步）。
7. **许可证红线**：FusionPlay 是 AGPL-3.0-only；miplay-bridge 是 CC BY-NC-SA 4.0（禁商用）；MiPlayForWindows 无 LICENSE；MiXPlay 自述 proprietary。新项目只能做"参考行为、独立实现"。

---

## 4. 未解决问题与验证建议

| 问题 | 当前状态 | 建议下一步 | 置信度 |
|---|---|---|---|
| HyperOS 1.0/2.0/2.1 的 MiPlay 具体行为差异 | 无公开 changelog，只有零散注释 | 用 HyperOS 各版本真机跑同一接收端，逐版本抓 mDNS TXT / 安全参数 / 命令序列 | D |
| 手机侧发送端是否有开源实现 | 不存在 | 不做；如有需要只能基于 root 抓包复刻（研究用途） | A |
| Safety 通道下 0x001E 无响应根因 | C 级推断（缺 Binder AppInfo/ServiceName/listener 状态） | 在 S12/LX06 上补齐 Lyra/NetBus listener 状态后再测 post-auth 命令 | C |
| HyperOS 3 是否仍接受 legacy-clear 接收端 | 未知；MiPlayForWindows 对 S12 的 legacy 握手可用但 post-auth 不完整 | K60 + M01 实测 0x0028/0x0029 + 0x0040 + wfd 全链路 | D |
| 视频妙播协议 | 无开源实现、无抓包 | 仅调研，不实现 | D |
| 8 台同步的具体机制 | 官方只给上限；MiPlayForWindows 用同帧共享近似 | 多音箱真机测量端到端偏差 | D |
| miplay-bridge 真机验证 | 缺失（仅声卡测试） | 与 §4 真机 gate 合并验证 8899/Safety/RTSP | C |
| CastFabric 真机 gate | 本地未执行（只有模拟器/self-scan） | 按 `docs/testing/miplay-real-device-checklist.md` 执行 K60 + M01 | A（状态）/ D（结果） |
| MiXPlay 许可证矛盾 | 仓库 proprietary、PyPI 写 MIT、上游 AGPL | 合规评审；不把其代码/文案当依据 | A |
| MiPlayForWindows 无许可证 | 版权保留 | 不可复用代码；只引用其公开文档结论 | A |

---

## 5. 参考链接

官方：

1. 小米澎湃OS 开发者平台《开发指南（音频）》，更新 2026-06-29：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944 （A）
2. 官方 MediaSession 文档：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1602 （A）
3. 官方《业务介绍（音频）》，更新 2024-09-24：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1912 （A）
4. 官方《业务介绍（视频）》，更新 2024-11-27：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1951 （A）
5. Xiaomi HyperConnect 能力页《小米妙播-音频投射》：https://hyperos.mi.com/continuity/abilities/ab0006 （A；镜像 https://os1.hyperos.mi.com/continuity/abilities/ab0006）

开源实现：

6. SUlTlUS/MiPlayForWindows：https://github.com/SUlTlUS/MiPlayForWindows （A，无 LICENSE）
7. rosienosiesie/FusionPlay-Android：https://github.com/rosienosiesie/FusionPlay-Android （A，AGPL-3.0-only）
8. Para-Ecoli/miplay-bridge：https://github.com/Para-Ecoli/miplay-bridge （A，CC BY-NC-SA 4.0）
9. DjangoAILab/CastFabric：https://github.com/DjangoAILab/CastFabric （A，MIT；本仓库副本 `vendor/castfabric`）
10. CastFabric 项目站：https://djangoailab.github.io/CastFabric/ （A，自述）
11. juneix/MiXPlay：https://github.com/juneix/MiXPlay （A，LICENSE 文本为 proprietary）
12. PyPI `mixplay-hub`：https://pypi.org/project/mixplay-hub/ （A，元数据 MIT）
13. PyPI `miplay-hub`：https://pypi.org/project/miplay-hub/ （A，元数据 MIT）
14. Docker Hub `juneix/miplay`（旧项目）：https://hub.docker.com/r/juneix/miplay
15. KiriChen-Wind/MiAir：https://github.com/KiriChen-Wind/MiAir （A，无 LICENSE 文件）
16. deerwan/miair-next：https://github.com/deerwan/miair-next （A，GPL-3.0）
17. GitHub topic `miplay`：https://github.com/topics/miplay （A）

社区与二手来源：

18. 飞牛论坛《妙播桥：让你的 NAS 变身「小米妙播 + DLNA」双协议网络音箱》（含 vivo 实测说法）：https://club.fnnas.com/forum.php?mod=viewthread&tid=74147 （C）
19. 百度百科《小米妙播》（2021-08 发布、MIUI 12.5.7.0+、8 台等）：https://baike.baidu.com/item/小米妙播/58378062 （C）
20. SaltPlayer 小米 OEM 兼容性页（"需 MIUI 12+，依赖系统投屏组件"）：https://saltplayer.com/android/oem-compatibility.html （C）
21. 快科技《跨端智联覆盖 15 款 PC》（2024-10-11，融合设备中心/妙播/妙享桌面）：mydrivers 报道（C）
22. shuajizhijia 等多篇 MIUI 14「妙享中心」→ HyperOS「融合设备中心」对比文章（2024）：C
23. 知乎问题《如何看待…小米妙播用了鸿蒙推流源码…》（2022，传闻无证据）：https://www.zhihu.com/question/512600031 （D）

本仓库内证据：

24. `vendor/castfabric/miair/miplay/`（protocol/mdns/control/receiver/rtsp/media/safety/probe/simulator）与 `tests/test_miplay_*.py` （A）
25. `vendor/castfabric/docs/research/miplay-protocol-sources.md`（干净室实现与参考来源说明）（A）
26. `vendor/castfabric/docs/plans/2026-08-26-openxiaocast-miplay-design.md`（架构与端口设计）（A）
27. `docs/testing/miplay-real-device-checklist.md`（K60 + M01 真机 gate）（A）
28. `vendor/castfabric/README.md`、`CURRENT_STATE.md`（妙播声路、预发布状态、模拟器边界）（A）
