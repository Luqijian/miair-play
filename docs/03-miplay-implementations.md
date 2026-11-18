---
doc_id: miplay-implementations
title: 小米妙播（MiPlay）开源实现与 HyperOS 版本差异
audience: AI agent / 协议实现者
status: v1
updated: 2026-11-18
confidence_scale: A | B | C | D
---

# 小米妙播（MiPlay）开源实现与 HyperOS 版本差异

> **本章回答**：MiPlay 有哪些开源实现（发送端 + 接收端）、各自覆盖到哪一步、许可证能不能用；小米官方开放了什么；HyperOS/MIUI 各版本之间到底有哪些**有证据**的差异，哪些是“无公开证据，未知”。
>
> **证据来源**（完整账本见 [`06-sources.md`](06-sources.md)）：小米官方开发者文档（pId=1944/1602/1912/1951、HyperConnect 能力页 ab0006）；四份社区源码（MiPlayForWindows / FusionPlay-Android / miplay-bridge / CastFabric）；MiPlayForWindows 的 40 篇逆向研究文档与真机抓包记录；本仓库 `vendor/castfabric` 副本。
>
> **免责**：文中协议常量均来自社区逆向，可用于互操作研究，不代表小米官方规范，且可能随固件变化。
>
> **与 [`04-miplay-protocol.md`](04-miplay-protocol.md) 的分工**：本章讲“谁实现了、实现到什么程度、版本差异、许可证”；04 章讲“协议线级怎么发包/加密/组播”。协议细节两章交叉引用，不重复展开。

---

## 1. 结论速览

| 问题 | 结论 | 置信度 |
| --- | --- | --- |
| MiPlay 是什么 | 小米私有的**系统级局域网音频投送**，不是 DLNA、不是 AirPlay、也不是标准 Miracast。控制面 = mDNS 私有服务 + 私有二进制命令（TCP 8899 `$` 帧，新栈为 CoAP/Lyra/NetBus）；媒体面 = **反方向** WFD/RTSP + RTP/MPEG-TS + AAC-LC 48 kHz stereo | A |
| 官方开放了什么 | 只有手机/平板**应用侧入口 + 状态查询**：`com.mi.milink:miplay-open-sdk:1.0.0`、`openRoutePicker()`、`Settings.Global "miplay_audio_cast_state"`。协议、接收端 SDK、设备证书均未公开 | A |
| 有开源发送端吗 | **手机侧没有**；桌面侧只有 1 个：`SUlTlUS/MiPlayForWindows`（C#，逆向，**无 LICENSE**）。手机侧发送能力在闭源系统服务 + Binder 系统权限 + Lyra 密钥里 | A/B |
| 有开源接收端吗 | 3 条主线 + 1 个桥接：`FusionPlay-Android`（Rust，AGPL，覆盖最全）、`miplay-bridge`（Go，CC BY-NC-SA，Docker/双协议）、`CastFabric`（Python，MIT，只做 legacy-clear）、`MiXPlay`（下游集成，许可证矛盾） | A |
| 各实现共识 | 四份独立实现的核心认知高度一致：mDNS `_mi-connect`、8899、`0x0028/0x0029` 挑战、`0x1400–0x1403` Safety、`0x0040` + `wfd://`、反向 RTSP/RTP | A |
| HyperOS 版本差异 | 官方**从未发布 MiPlay 变更日志**。可确证的只有“协议栈分代”（`com.milink.service` → `com.xiaomi.mi_connect_service`/NetBus/Lyra）与零散接收端注释；版本×行为矩阵大部分是“无公开证据” | A/D |
| 最大门槛 | **Lyra/Continuity 受信任身份**（`authKey/streamKey/streamIV`）：不 root、非小米系统拿不到 → 这是第三方 MiPlay 发送端的真正门槛（不是 8899 命令表） | A/B |
| 许可证红线 | FusionPlay=AGPL-3.0-only、miplay-bridge=CC BY-NC-SA 4.0（禁商用）、CastFabric=MIT（唯一宽松）、MiPlayForWindows/无 LICENSE、MiXPlay=proprietary | A |

---

## 2. 官方开放能力：只有“入口”，没有“协议”

### 2.1 官方文档与能力边界

| 项目 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 官方定义 | “小米妙播是基于局域网的音频流转能力，用户可以将小米手机/平板上的媒体音频，无缝流转至小米音箱、小米电视” | [dev.mi.com pId=1944](https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944)（更新 2026-06-29） | A |
| 子能力 | 音频投射（本章主题）；视频投射（2024-11 文档，已支持爱奇艺，投电视/汽车） | pId=1944 / pId=1951 / [ab0006](https://hyperos.mi.com/continuity/abilities/ab0006) | A |
| 形态 | 系统级投送：控制中心的“小米妙播”入口、应用内播放页入口；不是 App 自己实现的投屏 | pId=1944、ab0006 | A |
| 设备范围 | 手机/平板 → 音箱、电视、电脑（需小米电脑管家）、汽车（YU7/SU7 全系） | ab0006 | A |
| 多设备 | “勾选多个扬声器可以高精度同步播放，**至多支持 8 个设备**” | ab0006 | A |
| 系统要求 | 手机/平板 HyperOS 1 及以上；视频妙播需 HyperOS 1.0.23.11.8.UNCCNXM+ | ab0006 | A |
| 历史 | 2021-08 随 MIUI 12.5.7.0+ 发布，最初即宣传最多 8 台同步；2021-09 适配 30+ 机型 | 百度百科（C/D 级百科） | C |
| 组成 | 对外是 HyperConnect/融合设备中心的一个能力；对内 = 发现 + 鉴权/安全通道 + 控制命令 + 媒体传输四段 | 社区源码一致 | A |

### 2.2 SDK 与 API（全部是“手机 App 侧”）

| 能力 | 内容 | 置信度 |
| --- | --- | --- |
| Maven SDK | `implementation 'com.mi.milink:miplay-open-sdk:1.0.0'`；官方文档中仓库地址被打码为 `xxxxx/仓库地址` | A |
| 前置条件 | 应用必须适配 Google 原生 **MediaSession**，妙播才会把它识别为“可投射媒体音频”；拉起选择器前须更新 MediaSession 的 Meta | A |
| 入口 | `MiplayAudioManager.openRoutePicker()`：0 成功 / -1 本机妙播服务不支持 / -2 调用方无权限 | A |
| 构造/释放 | `MiplayAudioManager(Context context, String ref)`（文档示例写单参）；`release()` 必须随页面退出调用 | A |
| 状态查询 | `static boolean supportMiPlay(Context)`；`int getCastState()`（1 投射中/0 非，**已弃用**）；`registerCastStateCallback(CastStateCallback, Handler)`（**已弃用**） | A |
| 推荐状态监听 | `Settings.Global "miplay_audio_cast_state"`（0/1）+ `ContentObserver`（`Settings.Global.getUriFor(...)`） | A |
| 未开放 | 协议帧格式、接收端 SDK、设备证书/信任根、桌面/音箱侧接入、视频妙播 SDK | A |

```java
// 按官方文档归纳的最小接入
MiplayAudioManager mgr = new MiplayAudioManager(context, "your_ref");
boolean supported = MiplayAudioManager.supportMiPlay(context);
int ret = mgr.openRoutePicker();                       // 0 / -1 / -2
// 推荐：Settings.Global "miplay_audio_cast_state" 的 ContentObserver
mgr.release();                                          // 退出页面
```

> **关键认知**：官方 SDK 只让 App“拉起系统投送面板 + 读状态”。真正的发现、鉴权、编码、传输全部在系统服务里。**仅靠官方 SDK 无法做接收端，也无法自建发送端。**

---

## 3. 开源实现总览

### 3.1 总表

| 项目 | 方向 | 语言 | 许可证 | 覆盖阶段 | 真机验证 | 活跃度（2026-11） |
| --- | --- | --- | --- | --- | --- | --- |
| [SUlTlUS/MiPlayForWindows](https://github.com/SUlTlUS/MiPlayForWindows) | **发送端**（Windows → 音箱） | C# / .NET 10 | **无 LICENSE**（版权保留） | 发现/CoAP/KCP/Safety/legacy/控制/WFD 编码/ADTS/AAC/多设备 | LX06 1.94.13 实测出声；S12 部分命令无响应；Mi13 Pro OS3.0.313 静态分析 | 2026-08-08 创建，约 19★ |
| [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | **接收端**（Android/Windows/macOS） | Rust + Flutter | **AGPL-3.0-only** | mDNS/Lyra+MiConnect/Safety/控制/反向 RTSP/RTP/AAC/媒体解密 | 未记录真机型号 | VER 1.2.4，约 27★ |
| [Para-Ecoli/miplay-bridge](https://github.com/Para-Ecoli/miplay-bridge) | **接收端**（Docker/NAS，双协议） | Go 1.24 | **CC BY-NC-SA 4.0** | mDNS/8899/legacy+Safety/反向 RTSP/RTP+TS/ffmpeg+aplay | 无真机记录 | v0.1.x，约 13★ |
| [DjangoAILab/CastFabric](https://github.com/DjangoAILab/CastFabric)（本仓库 `vendor/castfabric`） | **接收端**（NAS，桥到 DLNA 音箱） | Python | **MIT** | mDNS/8899/legacy-clear/（Safety 仅诊断）/RTSP/RTP/AAC→DLNA | K60+M01 真机 gate 计划中，未完成 | 0.10 预发布 |
| [juneix/MiXPlay](https://github.com/juneix/MiXPlay) / PyPI `mixplay-hub`、`miplay-hub` | **音频中枢**（接收端角色借用 FusionPlay） | Shell/Python/Rust | **proprietary**（PyPI 元数据写 MIT，冲突） | 桥接 FusionPlay 接收 + 自有 AirPlay/全屋 | 无公开真机记录 | 2026-08 创建，约 20★ |
| [KiriChen-Wind/MiAir](https://github.com/KiriChen-Wind/MiAir) | DLNA/AirPlay（**非 MiPlay**） | Python | 无 LICENSE | 不含 MiPlay | 小爱音箱 | 约 221★ |
| [deerwan/miair-next](https://github.com/deerwan/miair-next) | DLNA/AirPlay/Spotify（**非 MiPlay**） | Python+Vue3 | GPL-3.0 | 不含 MiPlay | 小爱音箱 | 约 89★ |

> 星标数为 2026-11-18 抓取快照，仅用于判断社区活跃度，不代表质量。

### 3.2 覆盖度矩阵（接收端三主线对比）

| 能力 | FusionPlay-Android | miplay-bridge | CastFabric | MiPlayForWindows（发送端） |
| --- | --- | --- | --- | --- |
| mDNS `_mi-connect` 应答 | ✅（含 `appsData`/CoAP 56666） | ✅ | ✅ | ✅（查询侧） |
| `_lyra-mdns` 双广播 | ✅（TTL 120s + query-scoped 10s） | ❌ | ❌ | ✅（发现侧） |
| legacy 挑战 `0x0028/29` | ✅ | ✅ | ✅ | ✅（发送侧） |
| 现代 SafetyAuth `0x1400–03` | ✅（`safety` 完整） | ✅（状态化 CBC） | ⚠️ 仅诊断 | ✅（静态+真机部分） |
| SafetyData v1 容器 | ✅ | ✅（CRC32/MPEG-2 + CBC 链） | ⚠️ 诊断 | ✅ |
| 8899 控制命令表 | ✅（`protocol.rs` 3,332 行） | ✅（`control.go` 650 行） | ✅（`control.py` 351 行） | ✅（完整+真机） |
| 反向 WFD RTSP | ✅ | ✅ | ✅ | ✅（服务端侧） |
| RTP/MPEG-TS/AAC | ✅（symphonia 解码） | ✅（ffmpeg→aplay） | ✅（ffmpeg→DLNA） | ✅（编码→封装） |
| AU 级 AES 加密（Lyra 会话） | ✅ | ✅ | ❌ | ✅ |
| 多设备/组同步 | ❌ | ❌ | ❌ | ⚠️ 2–63 台同帧共享，不承诺严格同步 |
| 真机证明 | ❌ | ❌（仅声卡） | ❌（模拟器） | ✅ LX06 出声 |

---

## 4. 发送端：唯一被真机验证的公开实现

### 4.1 SUlTlUS/MiPlayForWindows（发送端，当前最重要）

| 项目 | 内容 |
| --- | --- |
| 定位 | README 自述名 “MiPlay Cast”：逆向实现 MiPlay，把 Windows 音频投送到小米音箱；同时支持 DLNA（UPnP MediaRenderer）与 MiPlay 私有 AAC/WFD 路径 |
| 平台 | Windows 11 x64 Build 22000+，.NET 10；MSIX 打包，入站仅 TCP 49555–49565 |
| 编码 | MiPlay 路径需带 `aac_mf` 编码器的 ffmpeg.exe（查找顺序：`DLNACAST_FFMPEG` → 应用目录 → PATH）；AAC-LC 48 kHz stereo 约 256 kbit/s |
| 多设备 | 立体声模式支持 **2–63 台** MiPlay 音箱共享同一份采集音频与媒体起点；左右组分别编码对应声道，同组共享同一组 AAC 帧；**不承诺严格同步** |
| 附加组件 | 虚拟声卡驱动 `drivers/DLNACast.VirtualSpeaker`（测试签名）；`tools/DLNACast.Probe` 协议研究工具（会主动发包） |
| 不支持的 | AirPlay / QPlay；系统级多房间编组；Pause/Resume/AddMirror/切换目标；DLNA fallback |
| 验证 | **LX06 固件 1.94.13 单音箱实测出声**（灯条亮）；S12 两台可完成 legacy 鉴权，但 post-auth 的 `0x001E` 无响应、8899 被设备主动关闭 |
| 关键源码 | `src/DLNACast.Core/MiPlay/` 下 100+ 文件：`MiPlayCoapMessageCodec.cs`、`MiPlayKcpProfile.cs`、`MiPlaySafetyAuthCodec.cs`、`MiPlaySafetyDataCodec.cs`、`MiPlaySafetyEnvelopeCodec.cs`、`MiPlaySafetyKeyDerivation.cs`、`MiPlayLegacySafetyChallengeCodec.cs`、`MiPlayCommandFrameCodec.cs`、`MiPlayMdnsDiscovery.cs`、`MiPlayMicoAppData.cs`、`MiPlayWfdAudioPacketizer.cs`、`MiPlayWfdInterleavedFrameCodec.cs`、`MiPlayAdtsHeader.cs`、`MiPlayAudioAccessUnitCipher.cs`、`MiPlayCapturePresentationTimeline.cs` 等 |
| 逆向文档 | `docs/` 40 篇，如 `miplay-research.md`（86KB）、`miplay-windows-audio-source-transmitter.md`（42KB）、`miplay-lx06-mpas-receiver-evidence.md`（60KB）、`miplay-tablet-output-timestamps.md`（83KB）、`miplay-post-auth-official-command-order.md`、`miplay-post-auth-safetydata-state-boundary.md` |
| 已知问题 | 缓冲量 ≠ 端到端延迟；私有协议不保证所有型号/固件；多音箱不同步；S12 类设备 post-auth 缺 Binder 侧状态；**无 LICENSE，不可视为可复用开源代码** |

**可复现的真机事实（A 级，来自其逆向文档与真机记录）**：

1. 手机侧 normal source 全程可用**明文 legacy `$` 帧**完成 bootstrap，完全不发 `0x1400–0x1403`：
   `0x0028 → 0x0036/0x0029 → 0x001E(空) → 0x0037 → 0x0058 → 0x001F/0x0059 → 0x0058/0x0034 → 0x0035/0x000F/0x001D/0x0022 → 0x0040 JSON → wfd://`（逐字节剧本见 [`04-miplay-protocol.md`](04-miplay-protocol.md) §5.1）。
2. 对 LX06：静音 AAC（48 AU / 14,868 B）与 440 Hz 正弦（96 AU / 84,632 B / 2,048 ms）均被接受；系统 loopback “字节送达但无声”的根因是**媒体时钟错误**（官方 `TIME_OFFSET` 与首 PCR 差约 1 秒），修正后一次会话（938 AU → 964 RTP，848,640 B / 20,010.7 ms）用户确认可听。
3. RTP 时间戳 90 kHz 量化：`floor(index * 21,333 µs * 90,000 / 1,000,000)`；大 AU 拆多包共享同一时间戳，marker 只在最后一包；PAT/PMT 按 AU 序号 0/13/18/23… 插入；启动需复刻突发 pacing。
4. 新系统栈：HyperOS 3.0.313 固件中 `libmirror-jni.so` 命令名映射完整（Open/GetDeviceInfo/Auth/AddMirror/SetPlaySource/SetDeviceInfo/SafetyInfo/SafetyAuth 及 Ack），手机侧源版本串 `3.2.5121919`；`0x0040` 负载由 `StatsUtils.ontrackDataToJson` 生成（字段序 `ref_channel/ref_function/ref_content`，例 `{"ref_channel":"playpage","ref_function":"single_room","ref_content":"music_wangyiyun"}`），`romVersion` 字段存在但为空串。

> 结论：目前唯一“真机出声”的公开 MiPlay 发送端；但它是**逆向产物 + 无许可证**，只能作研究证据，不能复用代码。

### 4.2 为什么手机侧没有开源发送端

| 根因 | 证据 | 置信度 |
| --- | --- | --- |
| 系统服务闭源 | 协议不在 AOSP 层，而在小米私有 APK/JNI（`libmirror-jni.so`、`libaudiomirror-jni.so`、`libmicontinuity.so`），Java 层只是薄封装 | A |
| 系统权限 + Binder 校验 | 新栈 `DeviceService/NetBusService/ContinuityConnectionManagerService` 要求 `com.xiaomi.permission.BIND_CONTINUITY_*`、同进程调用与 medium 权限校验；普通 App 无法注册 NetBus listener/channel | A/B |
| 设备身份同源 | mDNS `appsData.mico.device_id`、Lyra 服务实例 ID、IDM UUID 必须同源；HyperOS 拒绝身份不一致的记录；官方还要求“分布式安全”层设备可信验证 | A |
| 会话密钥来源 | `MiPlayAudioService` 只在设备已有 `lyraDeviceId` 且具备 Lyra 客户端时才 `connectCmdSession2`，ProtocolSession JSON 来自 Lyra 记录（不从 8899/mDNS 生成） | B |
| 官方只开“入口” | 官方文档要求适配 MediaSession 后调 `openRoutePicker()`；没有“直接指定接收端并发起投送”的公开 API | A |

---

## 5. 接收端：三主线逐一分析

### 5.1 FusionPlay-Android（覆盖最全，AGPL）

| 项目 | 内容 |
| --- | --- |
| 定位 | 面向全平台的局域网音乐投放**接收器**，支持 MiPlay、AirPlay、DLNA；Android 最低 API 21，适配 Android TV 遥控器 |
| 技术栈 | Flutter 3.32.8 / Dart 3.8.1 / NDK 28.2 / JDK 21 / cargo-ndk；Rust 核心 |
| 目录 | `flutter/`（UI）、`src/AirPlayReceiver.Core/`（AirPlay/DLNA/音频/JNI，Rust）、`src/FusionPlay.MiPlaySdk/`（妙播协议与媒体接收，Rust）、`src/FusionPlay.AndroidIfAddrs/`、`vendor/shairplay/`、`tools/`、`docs/` |
| MiPlay 核心文件 | `discovery.rs`（2,860 行）、`lyra.rs`（1,036）、`media.rs`（3,507）、`protocol.rs`（3,332）、`lib.rs`（381） |
| 连接阶段模型 | `transport_connected → secure_channel_established → identity_exchanged → capabilities_exchanged → media_session_established`；前四阶段不视为“正在播放”、不启用播控 |
| 发现策略（源码注释） | 只发 `_mi-connect` 在 current HyperOS 不够：发送端可能把它当 generic TV 或能力校验后拒绝；必须**同时发 `_lyra-mdns`（TTL 120s）与 query-scoped `_mi-connect`（TTL 10s）**，且两条记录出现在同一轮扫描；持久发布 `dev=2/18` 才让融合设备中心把它当真实电视/平板 |
| 设备类型映射 | HyperOS MiPlay adapter：TV 3→2、automotive 8→5、sound 5→16；Pad 保持 NetBus PAD 2；旧固定值 `0x15` 会让同一设备被当成两个逻辑设备 |
| 身份 | IDM 实例 UUID、Lyra 8 位服务实例 ID、媒体层 8 位设备 ID 分开生成并持久化；三字段必须同源，否则 HyperOS 会拒绝 `_mi-connect` 身份字段不一致的 Lyra 记录 |
| 协议常量 | `PROTOCOL_VERSION = "2.1.5071614"`（`0x0037` 返回该串+NUL）；`FIRST_ENCRYPTED_NOTIFICATION_SEQUENCE = 8`（HyperOS 会话的 mode/mediaInfoEx/state 从 5..7 开始，复用固定序号会让 pause/prev/next/seek 被当重复丢弃） |
| 媒体 | RTSP `presentation_url=rtsp://{host}/wfd1.0/streamid=0`、`source_codec=aac`、`transport=rtp_mpegts_tcp`、`wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play`、`hmac_sha256_hex(auth_key, challenge)`；约 4 Hz 回传 latency/RTP 序号/rolling bitrate；symphonia AAC 解码 + ADTS；AU 级 AES-128 |
| HyperOS 行为注释（C 级） | 消费 NOTIFY `key-pause/key-resume/key-prev/key-next/key-seek` 并转发手机 MediaSession；重放缓存 `SET_MEDIA_STATE=paused`；`0x04xx` 家族走 companion socket；通常先要 media info 再 OPEN；独立接收端音量缓存（不发 type-7 volume NOTIFY 会恢复旧值）；`sn`/`sourceName` 让 current HyperOS 保留 Lyra 记录 |
| 工具 | `tools/probe_miplay_mdns.py`、`analyze_miplay_mdns.py`、`miplay-lyrics-sender-probe`（验证 HyperOS 是否通过 `SetMediaInfo.mLrc` 下发歌词） |
| 已知问题 | 未记录真机型号；Windows 上 SRV 目标必须用真实计算机名；只做接收端 |

> 这是唯一实现了 Lyra 接收 + Safety 全通道 + 媒体解密的开源接收端，是写 MiPlay 接收端的第一参考（但 AGPL，代码只能“参考行为、独立实现”）。

### 5.2 Para-Ecoli/miplay-bridge（Docker + 双协议）

| 项目 | 内容 |
| --- | --- |
| 定位 | “妙播桥”：Docker 容器，把 NAS/小主机（3.5mm、板载声卡、USB DAC）变成小米妙播 + DLNA 双协议接收器；基于 `WHWgogogo/LyraNest-Local-Output` 修改 |
| 技术 | Go 1.24，`internal/miplay/*`：`control.go`(650)、`mdns.go`(683)、`media.go`(661)、`protocol.go`(386)、`receiver.go`(1012)、`rtsp.go`(471)、`safety.go`(643) + 测试 |
| 运行 | `network_mode: host`（UDP 5353、TCP 8899）；ffmpeg → aplay 实时管线（40 ms ALSA 周期、两级缓冲、预填 1 s）；DLNA 走 MPD，Web 控制台 8092；环境变量 `MIPLAY_ENABLED`、`MIPLAY_CONTROL_PORT=8899`、`MIPLAY_NAME`、`MIPLAY_ADVERTISE_ADDRESS`、`MIPLAY_PREBUFFER_US`、`BRIDGE_DATA_DIR`；身份持久化 `/data/miplay-device-id`、`/data/dlna-udn` |
| 协议覆盖 | mDNS 发现应答、8899 二进制控制、挑战应答、现代 Safety 加密通道（AES-128-CBC 状态化）、反向 WFD RTSP、RTP/MPEG-TS → PCM |
| 安全实现 | 值类型 0x1E、flags 0xE0、9 字节头、CRC32/MPEG-2、状态化 CBC（同方向 IV 接上一密文块）、`deriveType1AuthKey(localHost, localPort, peerHost, peerPort)`；入站 type-2 并保留 type-1 兼容候选，出站固定 “type-1-compat” |
| HyperOS/MIUI 注释（C 级） | “Current MIUI sources do not wait for an acknowledgement”（`0x0416` 只收不回）；`SET_VOLUME` 有三种形态（裸 4 字节 BE / 现代 MIUI 的 5 字节 0x00-tagged scalar / SafetyData 包裹）；“HyperOS 按路由缓存接收端音量，除非接收端在状态-only ACK 后发布 applied level，否则会恢复旧值” |
| 验证 | 无真机型号/OS 记录；仅提 ES1371 声卡 + 48 kHz 有欠载风险（400 ms 环缓不足，需 1 s 预填）；飞牛论坛帖称实测 vivo 手机也能用妙播协议（C） |
| 已知问题 | CC BY-NC-SA 禁止商业转售/付费安装/捆绑硬件；ALSA 低缓冲易 underrun；无多设备同步 |

### 5.3 DjangoAILab/CastFabric（MIT；本仓库 `vendor/castfabric` 副本）

| 项目 | 内容 |
| --- | --- |
| 定位 | 跑在 NAS/Home Server 的本地音频投放服务：手机/电脑继续用 DLNA、AirPlay、妙播，声音统一送到实体 DLNA DMR 音箱；另提供 MCP/HTTP 接口给 AI Agent |
| 本地副本 | `vendor/castfabric`，HEAD `5b7733e`，MIT |
| MiPlay 代码 | `miair/miplay/` 共 2,660 行：`protocol.py` 231、`mdns.py` 185、`control.py` 351、`receiver.py` 430、`rtsp.py` 293、`media.py` 308、`safety.py` 332、`probe.py` 118、`simulator.py` 407；测试 `tests/test_miplay_*.py` 10 个 |
| 协议来源声明 | `docs/research/miplay-protocol-sources.md`：明确参考 `openMiPlay/MiPlayForWindows`（旧称，实为 SUlTlUS 仓库），因该库无授权许可证，只做**干净室实现**、未 vendor 任何源码；AirPlay/DLNA 组件不作为 MiPlay 协议来源 |
| 实现范围 | 只实现 legacy-clear 分支：`0x0028/0x0029` → 版本/设备信息/源身份/账号/镜像模式/音量/状态/心跳 → `setPlaySource` → NUL 结尾 `wfd://…?mirrorMode=1` → 3 条反向 TCP（RTSP + RTP）；只接受 RTP PT 33 + MPEG-TS；ffmpeg 解 48 kHz stereo s16le；**SafetyAuth/SafetyData 仅作脱敏诊断，不声称互通** |
| mDNS | `_mi-connect._udp.local.`、app id 5、CoAP 56666、控制口 8899；TXT `name/version=65545/apps/appsData/dev=4/sec=2/flags/idHash/commonData`；`appsData` = base64(0x81 长度 + 25 字节头 + JSON `{"mico":{"device_id":"<uuid>"}}`) |
| 真机状态 | README 称妙播声路 AAC→48 kHz stereo PCM→HTTP WAV/L16→DLNA DMR，实时桥接听感约 4 秒；`CURRENT_STATE.md` 注明 simulator/self-scan ≠ MIUI 互通证据；真机 gate 计划为 K60 手机 + M01 音箱，**尚未完成** |
| 已知问题 | 未处理 Safety 通道；未做多设备；控制端口固定起始 8899；跨设备发现依赖同一子网与组播 |

> MIT 是四份实现里唯一宽松的许可证，但**协议覆盖最浅（只有 legacy-clear）**。若要用它做商业项目底座，需自行补 Safety/多设备。

### 5.4 juneix/MiXPlay（不是独立实现，且许可证矛盾）

| 项目 | 内容 |
| --- | --- |
| 仓库 | `juneix/MiXPlay`：2026-08-24 创建、2026-10-08 推送，约 20★，语言标注 Shell（实际含 Python/Rust 桥接）；自称“开放式音频中枢”，融合 AirPlay、MiPlay、DLNA、OwnTone、API、全屋播放 |
| 角色 | 服务端音频中枢：**MiPlay 接收能力桥接自 FusionPlay-Android**；README 称“接收端，安卓使用 FusionPlay-Android” |
| 许可证矛盾（重要） | 仓库 LICENSE 实为 **proprietary**（“Copyright (c) 2024-2026 juneix. All rights reserved. MiXPlay (MiPlay) is proprietary software.”，仅个人非商业使用、禁止再分发/修改/逆向/商业转售）；但 PyPI 文案称“小米妙播协议（MiPlay）：FusionPlay-Android (MIT)”，而 FusionPlay 上游实为 **AGPL-3.0-only**；三种表述互相冲突 |
| 依赖 | `mixplay-hub` 1.4.6（元数据 MIT）：aiohttp>=3.9、miservice>=3.0.1、zeroconf、pycryptodome、cryptography、pillow、pystray、sounddevice；`miplay-hub` 1.0.6：aiohttp、miservice-fork、zeroconf、pycryptodome、cryptography、pillow、pystray、av>=10 |
| 沿革 | `juneix/miplay`（Docker 镜像，旧项目：把小米音箱桥接为 AirPlay 1 设备）→ MiXPlay（加入妙播接收）→ PyPI `mixplay-hub`/`miplay-hub` |
| 结论 | 只能作为“FusionPlay 的下游集成参考”；MiPlay 协议实现并非原创，许可证表述不可依赖 |

### 5.5 相邻项目与常见误认

| 线索 | 事实 | 置信度 |
| --- | --- | --- |
| `openMiPlay/MiPlayForWindows` | **不存在**（404）；实际是 `SUlTlUS/MiPlayForWindows`。CastFabric 文档里的旧称/误记 | A |
| MiAir / miair-next | “给小爱音箱加 DLNA/AirPlay 支持”，**不含 MiPlay**；MiAir 无 LICENSE，miair-next 为 GPL-3.0 | A |
| GitHub topic `miplay` | 仅 4 个仓库匹配，未见其他独立 MiPlay 发送端/接收端 | A/C |
| Gitee | 本次检索未发现 MiPlay 实现项目（不排除存在） | C/D |
| ESP32 方案 | 有文章描述 “miplay-mini-amp” 概念，无公开代码仓库 | D |
| 其他厂商手机 | 飞牛论坛帖称 vivo 也能通过妙播协议投射（可能实际走 DLNA） | C |
| “妙播用了鸿蒙推流源码” | 2022 社区传闻，无证据 | D |

---

## 6. HyperOS / MIUI 版本差异

### 6.1 方法与证据边界（先读这段）

- 可检索证据：官方文档更新说明（只有能力介绍/最低版本，**无 changelog**）、固件与 APK 静态分析（可证“某版本仍存在某命令/字段”）、接收端源码注释（描述 “current HyperOS/MIUI” 行为，但**不标版本号**）、社区文章（时间点明确，版本对应弱）。
- 官方从未发布 MiPlay 协议变更日志 → **没有任何一条“HyperOS x.y 改了 MiPlay 某行为”的 A 级证据**。下表 “A” 只表示“该版本固件/文档中直接观察到该事实”，不表示“该版本首次引入”。
- **禁止推断**：不能写“HyperOS 2 改用了 X”。矩阵中无证据的格子一律 `D`。

### 6.2 版本 × 变化点矩阵

| 版本/时期 | 发现与设备列表 | 鉴权/Safety | 编解码/码率 | 多设备 | 投送入口/UI | 置信度 |
| --- | --- | --- | --- | --- | --- | --- |
| MIUI 12.5–13（2021–2022） | 选择器可见小米音箱/电视；设备类型走 legacy `dev` 字段 | 存在 legacy 挑战（0x0028/0029）；当时是否有 Safety 无样本 | AAC 48 kHz stereo，反向 WFD（由后续版本反推） | 宣称最多 8 台同步 | 妙享中心/控制中心“妙播” | C |
| MIUI 14（2023） | 无独立证据 | 无独立证据 | 无独立证据 | 无独立证据 | “小米妙享中心”只支持部分有屏设备/音箱的画面、音频流转 | C |
| HyperOS 1.0（2023-10 起） | 官方能力页要求 HyperOS 1+；融合设备中心统一设备列表 | `com.milink.service 18.0.0.3` 已含 `CmdSource` + `DealSafetyDone` 链路（APK 版本↔OS 版本映射未知） | 无公开证据 | 官方“至多 8 台” | 融合设备中心取代妙享中心；PC 端妙播 2024-10 随跨端智联推送 | A（能力页）/C（UI）/D（映射） |
| HyperOS 2.0（2024-10） | 无 MiPlay 专项证据 | 同期出现 `com.xiaomi.mi_connect_service 5.1.251.10`（Continuity/NetBus/Lyra，映射未知） | 无 | 无 | 功能升级文章只提 CarWith 3.3.6，未提妙播 | D |
| HyperOS 2.1（2025） | 无公开证据 | 无公开证据 | 无公开证据 | 无公开证据 | 无公开证据 | D |
| HyperOS 3.0（2025–2026） | 固件仍含 `MirrorOS3.apk`、`MiLinkOS3Cn.apk`；`libmirror-jni.so` 命令名映射完整（0x0000…0x1403） | 固件仍含 SafetyInfo/SafetyAuth；`libCastSdk-jni.so` 含 `MiPlay_CastSDK` | 源版本串 `3.2.5121919`；`0x0040` 负载带 `ref_channel/ref_function/ref_content`；`romVersion` 为空 | 官方 8 台上限（未按版本变化） | 融合设备中心（沿用） | A（固件）/D（相对 2.x 行为） |
| 音箱固件（非 HyperOS） | LX06：1.74.1 平台桥 → 1.88.51（`usr/bin/mpas`、`/etc/init.d/miplay`）→ 1.94.13 真机；S12：legacy 可用但 post-auth 0x001E 无响应 | S12 `lyra=False`，`_lyra-mdns` 0 台，只能走 legacy 8899 | LX06 1.94.13 接受 AAC-LC 48 kHz stereo 256 kbps | 无 | 无 | A |

### 6.3 可确证的“协议栈分代”（这是“版本差异”的真实形态）

| 维度 | 旧栈（legacy command session） | 新栈（Continuity/NetBus/Lyra） | 置信度 |
| --- | --- | --- | --- |
| 系统服务 | `com.milink.service 18.0.0.3.2606041114` | `com.xiaomi.mi_connect_service 5.1.251.10` | A（样本级） |
| 控制入口 | TCP 8899 `$` 帧（`CmdSource`） | CoAP/Lyra/NetBus Binder（`DeviceService/NetBusService/ChannelServer`） | A（样本级） |
| 鉴权 | `CmdSource` + SafetyAuth（0x1400–0x1403），有 `DealSafetyDone` 回调链 | Java 层无 `CmdSessionControl/DealSafetyDone` 符号；native 有 `lyra::netbus::mpt::MiplayTransport*` 与 IDM URN | A（样本级） |
| 设备身份 | 8899 + mDNS `_mi-connect`（含 `appsData`） | 额外 `_lyra-mdns`、Lyra secret JSON、IDM 服务 URN `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | A |
| 对接收端含义 | 实现 8899 + legacy/Safety 即可被老机型发现 | 新机型要求双 mDNS 记录、TTL 255、身份字段同源，且可能把未匹配路由当 generic TV | A/C |
| OS 版本 ↔ 分代映射 | **未知**（哪代 HyperOS 默认新栈无公开证据） | 同上 | D |

### 6.4 音箱固件侧差异（直接决定兼容矩阵）

| 设备/固件 | 观察到的事实 | 置信度 |
| --- | --- | --- |
| LX06 1.74.1 | 平台桥阶段；无详细记录 | C |
| LX06 1.88.51 | `usr/bin/mpas`、`/etc/init.d/miplay`；`mpas` 含 0x001E handler（0x6825c `cmp #0x1e`、异步 0x65320 发 0x001F） | A |
| LX06 1.94.13 | 真机可出声（MiPlayForWindows 发送端）；接受静音/正弦/loopback 音频；媒体时钟需按 TIME_OFFSET/PCR 对齐 | A |
| 小爱音箱 S12 ×2（192.168.10.4 / .7） | legacy 挑战可用（回 0x0022）；`lyra=False`；8899 可连；post-auth 0x001E 无 ACK、8899 被关闭；SafetyAuth 可完成但缺 Binder 侧状态 | A |

### 6.5 明确“无公开证据，未知”的清单

1. HyperOS 1.0 → 2.0 → 2.1 之间 MiPlay 发现/设备列表行为是否变化：**未知**。
2. 各版本 SafetyInfo 默认参数（authKey/authAlgorithm/integrity/aesKey/aesIv）是否不同：**未知**；仅观察到 S12 选择 `(1,4,1,1,2)`。
3. 各版本 AAC 码率/声道/采样率是否变化：**未知**；实现侧统一 AAC-LC 48 kHz stereo ≈256 kbps。
4. 各版本“至多 8 台”上限与同步机制细节：**未知**；官方只写 8 台。
5. 各版本投送入口 UI 差异：只有 2024 年社区文章（C），无逐版本证据。
6. 视频妙播（爱奇艺）是否用同一协议/端口、各版本差异：**未知**。
7. `com.milink.service` 与 `com.xiaomi.mi_connect_service` 各自对应哪代 OS 默认启用：**未知**；只能说 HyperOS 3.0.313 固件里两套候选组件同时存在。
8. 新栈下 0x001E 无应答的根因（缺 Binder 状态 vs 固件未映射）：**C 级推断**，非定论。

---

## 7. 许可证与合规红线

| 项目 | 许可证 | 可复用性 | 风险 |
| --- | --- | --- | --- |
| MiPlayForWindows | **无 LICENSE 文件**（版权保留） | ❌ 不可复用代码 | 只能读其公开文档结论 |
| FusionPlay-Android | **AGPL-3.0-only** | ⚠️ 传染性 | 参考行为、独立实现；不得链接/衍生 |
| miplay-bridge | **CC BY-NC-SA 4.0** | ⚠️ 禁止商业使用 | 禁商业转售/付费安装/捆绑硬件 |
| CastFabric | **MIT** | ✅ 可用 | 唯一宽松；但只做 legacy-clear |
| MiXPlay | **proprietary**（PyPI 自述 MIT，上游 AGPL） | ❌ | 三种表述冲突，存在合规风险 |
| MiAir | 无 LICENSE | ❌ | 且不含 MiPlay |
| miair-next | GPL-3.0 | ⚠️ | 不含 MiPlay |
| shairplay（FusionPlay vendor） | LGPL-3.0 | ⚠️ 动态链接 OK | 与 MiPlay 无关 |

**结论**：想商用或闭源，只能以 **CastFabric（MIT）的 legacy-clear 思路**为起点独立实现，Safety/多设备部分自行逆向；其余项目一律“读行为、不抄代码”。

---

## 8. 对桥接/实现者的启示

1. **接收端优先 legacy-clear**：三份开源实现都能用 `0x0028/0x0029` + 8899 完成握手；真机 gate 先跑通该分支。
2. **必须双服务发布**：只发 `_mi-connect` 在 current HyperOS 可能被当 generic TV；同时发 `_lyra-mdns`（TTL 120s）与 query-scoped `_mi-connect`（TTL 10s），并保证身份字段同源。
3. **mDNS IP TTL 必须为 255**，否则 HyperOS 丢弃应答。
4. **媒体时钟是出声关键**：反向 RTSP 的 `TIME_OFFSET` 与首 PCR 必须对齐，否则“字节送达但无声”。
5. **Safety 通道按需实现**：先 legacy-clear 覆盖老固件；拿到真机 Safety 样本后再实现 0x1400–0x1403 + SafetyData。
6. **多设备/同步先不做承诺**：官方 8 台语义未知，公开实现只有 MiPlayForWindows 做同帧共享（不保证严格同步）。
7. **发送端不要幻想手机侧开源**：第三方要发 MiPlay，现实路径是 Windows/Linux 桌面端逆向（如 MiPlayForWindows 路线），且必须解决 Lyra 密钥或走 legacy-clear 明文路径。

---

## 9. 未解决问题

| 问题 | 当前状态 | 建议下一步 |
| --- | --- | --- |
| HyperOS 1.0/2.0/2.1 的 MiPlay 具体差异 | 无 changelog，只有零散注释 | 各版本真机跑同一接收端，逐版本抓 mDNS TXT / 安全参数 / 命令序列 |
| 手机侧发送端是否有开源实现 | 不存在 | 不做；如需只能 root 抓包复刻（研究用途） |
| Safety 会话下 0x001E 无响应根因 | C 级推断（缺 Binder AppInfo/ServiceName/listener 状态） | 补齐 Lyra/NetBus listener 状态后再测 post-auth |
| HyperOS 3 是否仍接受 legacy-clear 接收端 | 未知；S12 legacy 握手可用但 post-auth 不完整 | K60 + M01 实测全链路 |
| 视频妙播协议 | 无开源实现、无抓包 | 仅调研，不实现 |
| 8 台同步机制 | 官方只给上限 | 多音箱真机测端到端偏差 |
| miplay-bridge 真机验证 | 缺失（仅声卡测试） | 与真机 gate 合并验证 |
| CastFabric 真机 gate | 本地未执行（模拟器/self-scan） | 按 `docs/testing/miplay-real-device-checklist.md` 执行 |
| MiXPlay 许可证矛盾 | 仓库 proprietary / PyPI MIT / 上游 AGPL | 合规评审；不作为依据 |

> 未解缺口对实现的影响与优先级汇总在 [`05-bridge-and-gaps.md`](05-bridge-and-gaps.md)。

---

## 10. 参考链接

官方：

1. 《开发指南（音频）》，更新 2026-06-29：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944 （A）
2. 官方 MediaSession 文档：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1602 （A）
3. 《业务介绍（音频）》，更新 2024-09-24：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1912 （A）
4. 《业务介绍（视频）》，更新 2024-11-27：https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1951 （A）
5. HyperConnect 能力页《小米妙播-音频投射》：https://hyperos.mi.com/continuity/abilities/ab0006 （A）

开源实现：

6. SUlTlUS/MiPlayForWindows（无 LICENSE）：https://github.com/SUlTlUS/MiPlayForWindows
7. rosienosiesie/FusionPlay-Android（AGPL-3.0-only）：https://github.com/rosienosiesie/FusionPlay-Android
8. Para-Ecoli/miplay-bridge（CC BY-NC-SA 4.0）：https://github.com/Para-Ecoli/miplay-bridge
9. DjangoAILab/CastFabric（MIT）：https://github.com/DjangoAILab/CastFabric
10. juneix/MiXPlay（proprietary）：https://github.com/juneix/MiXPlay ；PyPI `mixplay-hub` / `miplay-hub`
11. KiriChen-Wind/MiAir（无 LICENSE）：https://github.com/KiriChen-Wind/MiAir
12. deerwan/miair-next（GPL-3.0）：https://github.com/deerwan/miair-next

本仓库内证据：

13. `vendor/castfabric/miair/miplay/`（protocol/mdns/control/receiver/rtsp/media/safety/probe/simulator）与 `tests/test_miplay_*.py`
14. `vendor/castfabric/docs/research/miplay-protocol-sources.md`（干净室实现与参考来源说明）
15. `downloads/` 与本仓库 `docs/testing/miplay-real-device-checklist.md`（真机 gate）

完整 URL/快照/抓包账本见 [`06-sources.md`](06-sources.md)。
