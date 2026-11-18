# 10 · AirPlay 1 / AirPlay 2 接收端（receiver）开源实现调研

> 草稿 v1 · ap-rec · 2026-11-18 · 面向 MiAirPlay「AirPlay ⇄ MiPlay 双向桥接」选型
> 关系：01 章列实现清单、02 章讲协议线级细节、06 章记出处；本篇只回答一个问题：**要做一个「被 iPhone/Mac 发现的 AirPlay 接收端」，哪些开源实现真能跑、各自能跑到哪一步、许可/加密/多设备上有什么坑，拿谁当参考实现最省力。**
> 证据标记：**A**=源码/官方文档直接证实；**B**=≥2 独立来源或源码+实现行为一致；**C**=单一社区来源/推断；**D**=未找到公开资料或存疑。

---

## 0. 关键结论（TL;DR）

1. **具备真实 AP2 加密音频链路的开源接收端只有 4 个**：`shairport-sync`（C，5.6+）、`metaneutrons/shairplay-rust`（Rust）、`openairplay/airplay2-receiver`（Python）、`openairplay/goplay2`（Go）；另有 `SteeBono/airplayreceiver`（C#）宣告 AP2 feature 位但**源码无 SRP/ChaCha/PTP，实为 legacy 配对**（见 §3.8）。其中同时具备 **buffered AAC + PTP 多设备同步** 的成熟实现只有 `shairport-sync` 与 `shairplay-rust`（A，逐个读源码/README/grep 证据见 §3）。[shairport-sync](https://github.com/mikebrady/shairport-sync/blob/master/AIRPLAY2.md#L24)（A）、[shairplay-rust](https://github.com/metaneutrons/shairplay-rust/blob/main/AP2-STATUS.md)（A）
2. **屏幕镜像没有真正的 AP2 实现**。所有能用的开源镜像接收端（UxPlay/RPiPlay/apsdk/xenos1337/KqSMea8）都走 iOS 9 引入的 **legacy mirror 协议**（明文 RTSP + AES-128-CTR 视频）；UxPlay 自述「supports Apple's AirPlay2 protocol using "Legacy Protocol"」，RPiPlay 明言「所有第三方镜像接收端都用 legacy 协议、Apple 可能随时删除」（A，原话引用于 §3.2/§3.3）。[UxPlay README](https://github.com/FDH2/UxPlay/blob/master/README.md#L230)（A）、[RPiPlay README](https://github.com/FD-/RPiPlay/blob/master/README.md#L212)（A）
3. **加密栈分三层、各实现差异极大**：① 镜像视频 = SHA-1 派生 AES-128 key + AES-128-CTR（UxPlay/RPiPlay 同款，A）；② AP1 音频 = 可选 AES-128-CBC/FairPlay，`libraop`/`shairplay` 走 OpenSSL；③ AP2 = HomeKit pair-setup(SRP-6a) + ChaCha20-Poly1305 加密 RTSP + FairPlay 交换音频 key。**FairPlay 主体几乎都源自同一份公开实现**（Juho Vähä-Herttua 的 `playfair`，UxPlay/RPiPlay/shairplay/xenos 内嵌的静态 FPLY blob 一致，A/B）。[mirror_buffer.c](https://github.com/FDH2/UxPlay/blob/master/lib/mirror_buffer.c#L41)（A）
4. **多设备/多房间同步的唯一实用开源方案是 `nqptp`**（mikebrady/nqptp，GPL-2.0）：它在 UDP **319/320** 上监听 PTP 时钟并经共享内存 `/nqptp` 提供给 AP2 接收端；`shairport-sync` 强依赖它，`Shairplay-rust`/`goplay2` 自带 PTP client。**一台主机只能跑一个 nqptp，但可跑多个 shairport-sync 实例**（A，README 与共享内存头文件）。[nqptp](https://github.com/mikebrady/nqptp)（A）
5. **许可证是选型的硬约束**：UxPlay/RPiPlay/apsdk/ShairportQt/Shairport4w = GPL-3.0/2.0，FusionPlay = **AGPL-3.0-only**，`airplay2-receiver` 与 `KqSMea8` **无任何 LICENSE 文件**（默认「保留所有权利」，不可再分发），`shairport-sync` 为**逐文件混合许可**（主体 MIT 风格 + `nqptp-shm-structures.h` 等 GPL 片段），`shairplay-rust` 为 LGPL-3.0。许可最干净、可直接嵌入或参考的是 `philippe44/libraop`（MIT，本机 `downloads/libraop` 已有）、`AirConnect`（MIT）、`goplay2`（Apache-2.0）。[shairport-sync COPYING](https://github.com/mikebrady/shairport-sync/blob/master/COPYING)（A）、[libraop LICENSE](https://github.com/philippe44/libraop/blob/master/LICENSE.txt)（A）

---

## 1. 口径与检索方法

### 1.1 能力口径（全文统一）

| 代号 | 含义 | 判定依据 |
| --- | --- | --- |
| **AP1 音频** | RAOP/RTSP + ALAC/AAC/PCM over RTP，mDNS `_raop._tcp`，`et=0/1/3/5` | 能接 iPhone「AirPlay 到音箱」并出声 |
| **AP1 镜像** | iOS9+ legacy mirror：`/pair-setup` `/pair-verify` `/info` `/play`，H.264/AAC-ELD | 能接 iPhone 屏幕镜像 |
| **AP2 音频** | HomeKit pair-setup + 加密 RTSP + buffered AAC / realtime ALAC + PTP | 源码中存在 SRP/ChaCha20-Poly1305/PTP 之一组 |
| **AP2 镜像** | Apple 未公开；本文按「是否实现 AP2 配对/加密信令下的镜像」判 | 结论：**开源无真正实现**，见 §3.2 |

### 1.2 检索方法与局限

- 仓库元数据：GitHub REST `api.github.com/repos/OWNER/REPO`（2026-11-18 抓取，记录 stars/pushed_at/license/language）。未认证配额 60/h 于当日 20:24 耗尽，后续改用 `codeload.github.com/.../tar.gz` 全量下载 + `raw.githubusercontent.com` 单文件抓取复核（A 级，可复现）。
- 目录/源码证据：所有 `src/...:line` 引用均来自当日下载的 tarball（本地解包目录仅作工作区，不进仓库）。
- **已确认的 404/改名**：`FD-/UxPlay` → **`FDH2/UxPlay`**；`dsafa22/AirplayServer` 已删（RPiPlay README 原话 "seems gone now"）；任务书里的 `abrasive/shairplay` **不存在**，正确仓库是 `juhovh/shairplay`（`abrasive/shairport` 是原版 ShairPort，已停止维护）；`fabianlindfors/shairplay`（FusionPlay 内嵌的 Rust shairplay 0.7.0 上游）GitHub HTML 2026-11-18 返回 404，疑已删除/改名（github.com 页面 404；`api.github.com` 因限流 403，无法进一步判据）→ **D，见 §3.15**。

---

## 2. 能力对比总表

> 图例：✅ 实现可用；🟡 部分/实验/需额外组件；❌ 不支持；`—` 不适用。维护状态按最近 push 时间（A，`api.github.com`）。

| # | 项目 | 语言 | License（仓库/API） | AP1 音频 | AP1 镜像 | AP2 音频 | AP2 镜像 | 最近 push | 定位 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | [mikebrady/shairport-sync](https://github.com/mikebrady/shairport-sync) | C | 混合（逐文件；API=NOASSERTION） | ✅ | ❌ | ✅（5.6+，需 nqptp） | ❌ | 2026-11-16 | AP2/AP1 音频接收端，生态最成熟 |
| 1b | [mikebrady/nqptp](https://github.com/mikebrady/nqptp) | C | GPL-2.0 | — | — | 🟡（PTP 辅助 daemon） | — | 2026-10-14 | AP2 timing 守护进程 |
| 2 | [FDH2/UxPlay](https://github.com/FDH2/UxPlay) | C/C++ | GPL-3.0 | 🟡（有 RAOP 处理代码，未声明 AP1 纯音频） | ✅ | ✅（audio 模式，ALAC） | 🟡（legacy 协议） | 2026-11-17 | Mac/iOS 镜像 + AP2 音频，功能最全 |
| 3 | [FD-/RPiPlay](https://github.com/FD-/RPiPlay) | C++ | GPL-3.0 | 🟡（镜像内音频） | ✅ | ❌ | 🟡（legacy） | 2023-04-14 | 树莓派专用 legacy 镜像 |
| 4 | [air-display/apsdk-public](https://github.com/air-display/apsdk-public) | C++ | GPL-2.0 | 🟡 | ✅ | ❌ | 🟡（legacy） | 2024-07-18 | 跨平台「完整」镜像 SDK（FairPlay 私有） |
| 5 | [xenos1337/AirPlayServer](https://github.com/xenos1337/AirPlayServer) | C + .NET | MIT | 🟡（镜像内音频） | ✅ | ❌ | 🟡（legacy） | 2026-11-10 | Windows 镜像接收端（本次本机 downloads 即其 release） |
| 6 | [KqSMea8/AirplayServer](https://github.com/KqSMea8/AirplayServer) | C（NDK） | 无顶层 LICENSE | 🟡 | ✅ | ❌ | 🟡（legacy） | 2023-04-06 | Android 镜像接收端（dsafa22 血统） |
| 7 | [openairplay/airplay2-receiver](https://github.com/openairplay/airplay2-receiver) | Python | **无 LICENSE** | 🟡（ANNOUNCE/RSA） | ❌ | ✅（FairPlay v3） | ❌ | 2026-06-29 | 最完整的 Python AP2 音频反向实现 |
| 8 | [SteeBono/airplayreceiver](https://github.com/SteeBono/airplayreceiver) | C# | MIT | 🟡 | ✅ | 🟡（名义 AP2，实为 legacy 配对） | 🟡 | 2023-02-07 | .NET 镜像+音频 |
| 9 | [openairplay/goplay2](https://github.com/openairplay/goplay2) | Go | Apache-2.0 | ❌ | ❌ | ✅（buffered AAC + PTP） | ❌ | 2023-04-21 | 最干净的 AP2 音频「可读实现」 |
| 10 | [metaneutrons/shairplay-rust](https://github.com/metaneutrons/shairplay-rust) | Rust | LGPL-3.0-or-later | ✅ | 🟡（video WIP） | ✅ | 🟡（legacy，iOS18+） | 2026-11-04 | 纯 Rust AP1+AP2 库，最活跃 |
| 11 | [r4v3n6101/rairplay](https://github.com/r4v3n6101/rairplay) | Rust | GPL-3.0 | ✅ | 🟡 | ✅（FairPlay v3） | 🟡 | 2026-07-20 | Rust AP2 库（依赖 bundle shairplay C） |
| 12 | [juhovh/shairplay](https://github.com/juhovh/shairplay) | C | 混合（LIB LGPLv2.1+） | ✅ | ❌ | ❌ | ❌ | 2022-10-01 | 经典 AP1 音频「AirPort Express 模拟」 |
| 13 | [abrasive/shairport](https://github.com/abrasive/shairport) | C | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | 2022-01-14 | 原版 ShairPort（已停更） |
| 14 | [Frank-Friemel/ShairportQt](https://github.com/Frank-Friemel/ShairportQt) | C++/Qt | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | 2026-10-01 | 跨平台 AP1 音频 GUI |
| 15 | [Frank-Friemel/Shairport4w](https://github.com/Frank-Friemel/Shairport4w) | C++ | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | 2024-09-21 | Windows AP1（已被 Qt 版取代） |
| 16 | [philippe44/AirConnect](https://github.com/philippe44/AirConnect) | C | MIT | ✅（RAOP 接收入口） | ❌ | ❌ | ❌ | 2026-11-08 | **AirPlay→UPnP/Chromecast 桥**（架构样板） |
| 17 | [philippe44/libraop](https://github.com/philippe44/libraop) | C | MIT | ✅（client+server） | ❌ | ❌ | ❌ | — | RAOP 库（本机 `downloads/libraop` 即此） |
| 18 | [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | Rust+Flutter | **AGPL-3.0-only** | ✅（vendor/shairplay 0.7.0） | 🟡 | D（未见 AP2 证据） | D | — | Android 落地案例：AirPlay+MiPlay+DLNA 同 App |
| 19 | [openairplay/AirPlayAuth](https://github.com/openairplay/AirPlayAuth) | Java | MIT | — | — | — | — | 2017-05-26 | Apple TV Device verification 认证辅助库 |

---

## 3. 逐项目详述

### 3.1 `mikebrady/shairport-sync`（AP2/AP1 音频，事实标准）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/mikebrady/shairport-sync · C · **逐文件混合许可**：`COPYING` 写「Please refer to the individual source files」，`LICENSES` 列第三方（alac.c=all rights reserved、tinysvcmdns、tinyhttp、FFTConvolver=MIT）；`rtsp.c` 头部为 MIT 文本，`nqptp-shm-structures.h` 为 GPL → GitHub API 只能给 `NOASSERTION`（A） |
| 版本 / 维护 | 5.6.3（`configure.ac` AC_INIT）；2026-11-16 仍活跃，9k★ |
| 能力 | AP2 音频 ✅（5.6+）：realtime（~2s 延迟）与 buffered 两种流，ALAC 无损 / AAC 有损，S16/S24/F24，44.1/48 kHz，stereo 与 5.1/7.1；AP1 classic 可回退；**明确不支持 AirPlay 视频/照片**（README） |
| 架构与关键源码 | `rtsp.c`（RTSP 协商/鉴权）→ `rtp.c`（RTP/RTCP 收发、乱序与丢包补偿）→ `player.c`（抖动缓冲、解码调度、AES 解密）→ `audio.c` + 后端 `audio_alsa.c / audio_pa.c / audio_pw.c / audio_pipe.c / audio_coreaudio.c / audio_sndio.c / audio_stdout.c / audio_ao.c / audio_dummy.c`；AP2 专用：`ap2_buffered_audio_processor.c`、`ap2_event_receiver.c`、`ptp-utilities.c`、`nqptp-shm-structures.h`、`pair_ap/{pair.c,pair_fruit.c,pair_homekit.c,evrtsp}`；`alac.c`/`apple_alac.cpp`；`dacp.c`（遥控）、`mqtt.c`+`dbus/`+`remote/`+`metadata/`（元数据出口） |
| 端口 | RTSP **5000**（AP1）/ **7000**（AP2），`config.port = (service_type == APST_airplay2) ? 7000 : 5000`（[shairport.c:3056](https://github.com/mikebrady/shairport-sync/blob/master/shairport.c#L3056)，A）；UDP 音频口 `6001` 起；mDNS 走 Avahi/Bonjour |
| 加密 | AP2：libsodium `crypto_aead_chacha20poly1305_ietf_decrypt`（[ap2_buffered_audio_processor.c:326](https://github.com/mikebrady/shairport-sync/blob/master/ap2_buffered_audio_processor.c#L326)，A）；AP1 音频：`EVP_aes_128_cbc`（`player.c:1412`，另有 mbedTLS/PSA/polarSSL 分支）；`pair_ap` 实现 HomeKit/Fruit 配对；**无 FairPlay 代码**（不碰 FairPlay，靠 et/feature 协商让 iPhone 走非 FairPlay 路径） |
| 元数据/封面/进度 | ✅ 最全：artist/title/album/artwork；出口 MQTT、MPRIS、native D-Bus、Unix pipe、UDP 组播；配合 `dacp.c` 支持远端遥控（play/pause/next/volume） |
| 多设备/PTP | ✅ 与其它 AP2 设备同步播放；依赖 **nqptp**（独占 UDP 319/320）；一台主机多实例见 `ADVANCED TOPICS/RunningMultipleInstances.md` |
| 构建依赖 | autotools、libconfig、libpopt、libsodium、libavahi-client/Bonjour、OpenSSL/mbedTLS（可选）、ALSA/PulseAudio/PipeWire（择一）、mosquitto（可选） |
| 已知局限 | 96/192 kHz 与 Dolby Atmos 不支持；Windows iTunes 的 AP2 不支持；macOS <10.15 不支持；无镜像；AP2 必须配 nqptp（部署复杂度 +1） |
| 置信度 | A（README/AIRPLAY2.md/源码/端口行号均已本地核对） |

### 3.2 `FDH2/UxPlay`（镜像 + AP2 音频，功能最全）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/FDH2/UxPlay（旧链接 `FD-/UxPlay` 已 301 → 404）· C/C++ · **GPL-3.0**（A） |
| 版本 / 维护 | v1.74 “Experimental”（2026-06）；2026-11-17 push，社区非常活跃 |
| 能力 | AP2 音频 ✅（audio-only 模式，Apple Music **ALAC 无损**，封面/文字元数据）；AP1/legacy 镜像 ✅（iOS/iPadOS/macOS 屏幕 + 音频）；**AP2 多房间音频 not supported**（README#L107）；video/HLS(YouTube m3u8) 部分支持；`-mp4` 录制镜像/音频 |
| 关键事实 | README#L230 原话：*“UxPlay supports Apple's AirPlay2 protocol using "Legacy Protocol", but some features are missing… While there is no guarantee that future iOS releases will keep supporting "Legacy Protocol", iOS 17 continues support.”*（A） |
| 架构与源码 | `uxplay.cpp`（CLI/主循环/端口协商）· `lib/raop.c`（RAOP 会话）· `lib/raop_ntp.c`（NTP 时钟）· `lib/raop_buffer.c`（抖动缓冲）· `lib/mirror_buffer.c`（镜像 AES 解密）· `lib/airplay_video.c`（H.264 解析）· `lib/httpd.c`+`lib/http_handlers.h`（/server-info /play /stream.xml 等）· `lib/dnssd.c`+`lib/dnssdint.h`（mDNS/TXT）· `lib/pairing.c`（pair-setup/verify）· `lib/fairplay_playfair.c`+`playfair/`+`fairplay_v2/`（FairPlay v1/v2）· `renderers/`（GStreamer 渲染） |
| 端口 | **默认全部动态分配**：`tcp`/`udp` 三元组初始为 0，`raop_start_httpd` 绑定后回填实际端口并作为 `airplay_port` 注册 mDNS（`uxplay.cpp:3251-3260` 注释 *“ports listed as 0 will be dynamically assigned”*，A）；`-p` 无参 → legacy 组 «UDP 6000:6001:7011 / TCP 7000:7001:7100»（[uxplay.cpp:1142](https://github.com/FDH2/UxPlay/blob/master/uxplay.cpp#L1142)）；`-p n` → n/n+1/n+2；`-p n1,n2,n3` → 显式三元组 |
| 加密 | 镜像：`mirror_buffer_init_aes` 以 SHA-1 派生 `AirPlayStreamKey%llu` / `AirPlayStreamIV%llu`（+ audio AES key），AES-128-**CTR**（[mirror_buffer.c:41-58](https://github.com/FDH2/UxPlay/blob/master/lib/mirror_buffer.c#L41)，A）；FairPlay：4 条静态 FPLY `reply_message`（`fairplay_playfair.c`，署名 Juho Vähä-Herttua/Omar Roth）+ 新版 `fairplay_v2/`；配对：Curve25519 ECDH + pair-verify AES |
| 元数据 | audio-only 模式显示 Apple Music 封面（`-ca` 导出）+ 文字元数据（`-md` 导出）；镜像模式无 |
| 多设备/PTP | `raop_ntp.c` 做 NTP 同步；AP2 多房间 ❌；不做 PTP |
| 构建依赖 | CMake、GStreamer 1.x（plugins-base/good/bad：`libav`、`gstrtp`…）、Avahi/Bonjour（v1.74 可 `-DUSE_MDNS=1` 内置 mDNSResponder）、OpenSSL、libplist；Windows 需 GStreamer MSVC |
| 已知局限 | 音画 GStreamer 依赖重；AP2 仅 legacy 语义；多房间缺失；GPL-3.0 |
| 置信度 | A（README/源码/端口均本地核对） |

### 3.3 `FD-/RPiPlay`（legacy 镜像，树莓派专用）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/FD-/RPiPlay · C++ · **GPL-3.0**（A）；最后 push 2023-04-14（事实停更） |
| 能力 | AP1/legacy 镜像 ✅（iOS 9+）：屏幕 + 音频；H.264 由 OpenMAX IL GPU 解码，音频 FDK-AAC。**非 AP2**：仅 legacy 协议 |
| 关键引文 | README#L133：*“dsafa22: Created an AirPlay 2 mirroring server… This project is basically a port of dsafa22's code to the Raspberry Pi… All code in `lib/` concerning mirroring is dsafa22's work. License: GNU LGPLv2.1+”*；README#L212：*“all available third-party AirPlay mirroring receivers (servers) are using this legacy protocol… it can be expected to be removed entirely in the future”*（A） |
| 架构与源码 | `rpiplay.cpp`（启动/端口/发现）、`lib/raop.c`（RTSP 会话）、`lib/raop_rtp.c`、`lib/raop_rtp_mirror.c`（镜像流解密与分片）、`lib/raop_buffer.c`、`lib/raop_handlers.h`（HTTP/plist 应答）、`lib/fairplay_playfair.c`+`playfair/`、`lib/crypto.c`、`lib/dnssd.c`、`lib/httpd.c`、`lib/llhttp/`、`renderers/{video_renderer,audio_renderer}` |
| 端口 | 动态：`raop_start(&raop, &port)` 取临时口，`dnssd_register_raop(port)` / `dnssd_register_airplay(port+1)`（`rpiplay.cpp:419-433`）；TXT `ft=0x5A7FFEE6`、`features=(0x1E<<32) 按位或 0x5A7FFFF7`（`dnssdint.h`、`raop_handlers.h:54`） |
| 加密 | 镜像 AES-128-CTR（同 UxPlay 派生逻辑，见 `lib/crypto.c`/`raop_rtp_mirror.c`）；FairPlay：静态 FPLY blob（`fairplay_playfair.c`） |
| 元数据/进度 | ❌ 无（镜像场景不需要） |
| 多设备/PTP | ❌ |
| 构建依赖 | CMake；`libavahi-compat-libdnssd-dev`、`libplist-dev`、`libssl-dev`、`ilclient`/OpenMAX（`/opt/vc`）；Pi 上 GPU 硬解；桌面 Linux 走 GStreamer 渲染；需 fdk-aac |
| 已知局限 | 树莓派 + 已废弃 OpenMAX；停更；无 AP2；无 4K/H.265；GPL-3.0 |
| 置信度 | A（README/源码） |

### 3.4 `air-display/apsdk-public`（“complete implementation of Airplay Server”）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/air-display/apsdk-public · C++ · **GPL-2.0**（API）；README 中文原话「请注意本项目所遵循的开源协议-GPL」（A） |
| 能力 | 自称「AirPlay server 完整实现，含 screen mirroring 与 video streaming」，跨 Windows/Android/macOS/iOS/Linux；**feature set = `0x527FFFF7`（legacy 镜像，无 AP2）**（`src/ap_config.cpp:84`，A） |
| 架构与源码 | `src/aps.cpp`（门面/生命周期）、`src/ap_server.cpp`（服务与 RTSP 分发）、`src/ap_config.cpp`（能力/音频格式/显示参数）；`include/{aps.h,ap_server.h,ap_session.h,ap_handler.h,ap_config.h,ap_types.h,ap_export.h}`（对外 SDK API，`ap_config` 含 `features`/`features_hex_string()`）；`src/{crypto,mdns,network,service,utils}`；`platforms/{android/apsdk,apple}`（Android 输出 AAR）；`third-party/{asio,curve25519,ed25519,fairplay,hlsparser,mdnsresponder,opensslaes}`；`demo/`；`generate_*_proj` |
| 加密 | Curve25519/Ed25519（配对）+ OpenSSL AES；**FairPlay 子模块 `third-party/fairplay` 为私有仓库**（`github.com/air-display/fairplay`）：README 明说若不做 submodule update 可编译但「apsdk will use empty implementation」（即开源版**无法完成 FairPlay 握手**，A） |
| 端口 | 由 `ap_config` 配置，示例 Android AAR/Play Store App `com.sheentech.airdisplay`；未见固定端口常量（D，检索 `port` 未命中默认值） |
| 元数据/进度 | 有 audio format/audio latency/display 配置类；元数据能力未见 README 说明（D） |
| 多设备/PTP | ❌（legacy，无 PTP 代码） |
| 构建依赖 | Windows：仅需系统 Bonjour 运行时；Linux：`libavahi-compat-libdnssd-dev` + `avahi-daemon/libavahi-compat-libdnssd1`；Android：系统 Bonjour + Android Studio 出 AAR；macOS/iOS：无额外依赖 |
| 已知局限 | 私有 FairPlay 子模块 = 开源不可用（最致命）；无 AP2；GPL-2.0；2024-07 后未更新；「complete」为营销表述，实际能力受 feature set 限制 |
| 置信度 | A（readme.md、ap_config.cpp、API 头文件） |

### 3.5 `xenos1337/AirPlayServer`（Windows 镜像，本机 `downloads` 即其 release）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/xenos1337/AirPlayServer · C 核心 + .NET 10 UI · **MIT**（A）；2026-11-10 活跃 |
| 能力 | iOS/macOS → Windows 镜像 + 音频；30/60 FPS 预设、GPU 纹理上传（YUV→RGB）、frame pacing、窗口缩放、分辨率 match/custom；mDNS 自动广播；**仅 legacy 协议**，无 AP2，无独立 URL/HLS 播放 |
| 血统 | README#L5：*“This project is an updated fork of fingergit/airplay2-win”*；后者 README：*“Migrate AirplayServer (KqSMea8/AirplayServer) and dnssd (jevinskie/mDNSResponder) to Windows Platform”*，参考 `juhovh/shairplay`、`xindawn-windows-airplay-mirroring-sdk`（A） |
| 架构与源码 | `AirPlayCore/`（C++ 协议核心：`AirPlayCore.cpp`、`CAirServer.cpp`、`CAirServerCallback.cpp`）、`AirPlayServer/`+`AirPlayServerLib/`（.NET/C# UI 与业务）、`airplay2dll/`（导出 DLL）、`dnssd/`（Bonjour 封装）、`MirrorSimAdapter/`、`installer/`、`docs/how-it-works.md` |
| 端口/信令 | `how-it-works.md`：`CAirServer::start()` → `fgServerStart(name, airplay port 5001, mirror port 7001)`；mDNS `_airplay._tcp` 指向 7001；HTTP `/pair-setup` `/pair-verify` `/server-info` `/play`（A） |
| 加密 | `.NET` 侧 `org.whispersystems.curve25519` + BouncyCastle AES（pair-setup/verify）；FairPlay/FPLY 由内嵌 C 核心处理；release 内含 **FFmpeg 8.1.2**（LGPL-2.1-or-later，禁用 GPL/nonfree/v3，仅 avcodec/avutil/swscale + H.264/AAC 解码） |
| 元数据/进度 | ❌（镜像为主） |
| 多设备/PTP | ❌ |
| 构建依赖 | Windows 10+ x64、Apple Bonjour、.NET 10 Desktop Runtime、Visual Studio/CMake；release 打包 SDL2/FFmpeg DLL |
| 已知局限 | Windows-only；legacy 协议；UI 依赖 .NET 10；非 ALAC 音频路径 |
| 本机 artifact | `downloads/AirPlayServer/AirPlayServer-Portable-x64.zip`（+ `.sha256`、`extracted/` 含 `AirPlayCore.dll`、`airplay2dll.dll`、`SDL2.dll`、`avcodec-62.dll`、`LICENSE`、`THIRD_PARTY_NOTICES.md`）→ 与 xenos1337 release 结构一致（A，本地文件清单核对） |

### 3.6 `KqSMea8/AirplayServer`（Android 镜像，dsafa22 血统）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/KqSMea8/AirplayServer · C（NDK，99%）· **无顶层 LICENSE**（只有第三方 `fdk-aac`/`playfair`/`mDNSResponder` 许可文件；API license=null）→ 默认不可再分发（A/B） |
| 能力 | README（中文）：AirPlay2（iOS 11.3 起）接收端；mDNS 发布、握手、接收镜像数据、MediaCodec 硬解显示、接收音频、fdk-aac 解码、AudioTrack 播 PCM；**实为 legacy 镜像协议路径**（见 §3.3 RPiPlay 引文：dsafa22 系「AirPlay 2 mirroring server」本质 legacy） |
| 架构与源码 | `app/src/main/cpp/`（NDK C 源码：airplay/raop/http/dnssd 等，移植自 dsafa22 + shairplay）；`app/src/main/java/`（Activity/MediaCodec/AudioTrack 封装）；`libs/` 预编译 fdk-aac、playfair、mDNSResponder |
| 加密 | legacy：FairPlay FPLY + AES；fdk-aac 解 AAC-ELD |
| 元数据/多设备 | ❌ |
| 构建依赖 | Android Studio/NDK、CMake；用系统 mDNSResponder（`jevinskie/mDNSResponder` 移植） |
| 已知局限 | 停更（2023-04）；无许可证；仅 legacy；无 AP2 音频；Android 版本兼容性差 |
| 置信度 | A（README/目录），血统 B（fingergit README + RPiPlay README 双向指认） |

> **dsafa22/AirplayServer**：任务书要求调研，但仓库 **404 已删除**（RPiPlay README 原话 "seems gone now"）。其代码以三种形式存活：RPiPlay `lib/`（LGPLv2.1+ 部分）、`KqSMea8`（Android）、`fingergit/airplay2-win`→`xenos1337`（Windows）。**B 级**（三条独立路径交叉）。

### 3.7 `openairplay/airplay2-receiver`（Python AP2 音频，FairPlay v3 唯一 Python 实现）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/openairplay/airplay2-receiver · Python · **仓库无 LICENSE 文件**（API license=null）→ 默认「保留所有权利」，只能读、不可再分发（A） |
| 能力 | AP2 音频 ✅：HomeKit **transient pairing**（SRP/Curve25519/ChaCha20-Poly1305，bit 48）、non-transient pairing、HomeKit managed/active flags、持久化设备名（`-m`）、**FairPlay v3 认证 + AES key 解密**（自述「first and only Python implementation」，credit @systemcrash）、realtime+buffered AP2 流、ALAC/AAC/OPUS/PCM 解码、输出延迟补偿、`ANNOUNCE`+RSA AES（iTunes/Windows unbuffered）、Spotify(AP2)、RTCP、RFC2198 冗余（bit61）、`streamConnections`（bit59）；**未实现**：FairPlay v2、PTP/NTP 精确同步；**可能永不实现**：MFi（需硬件） |
| 架构与源码 | `ap2-receiver.py`（主程序，mDNS/RTSP/SETUP/stream 派发，`port=7000` @L1199/L1463）、`ap2/airplay1.py`（AP1Security 兼容旧握手）、`ap2/fairplay3.py`、`ap2/pairing/`（SRP/HomeKit）、`ap2/playfair.py`、`ap2/dxxp.py`（DACP/DMAP 解析）、`ap2/sdphandler.py`（SDP）、`ap2/connections/{audio,control,event,session_properties,stream,stream_connection}.py`、`ap2/bitflags.py`、`fp_decrypt.py`、`ap1_test.py`、`docker/` |
| 端口 | 7000（RTSP），mDNS 用 `zeroconf` |
| 加密 | HomeKit pairing（SRP-6a + Curve25519 + HKDF）+ ChaCha20-Poly1305 加密 RTSP；FairPlay v3（`fp_decrypt.py` 解音频 AES key） |
| 元数据/进度 | 部分（DMAP/DACP 解析存在；未实现完整 now-playing 状态上报） |
| 多设备/PTP | ❌（明确列为 Next：PTP、DACP/MRP、FairPlay v2） |
| 构建依赖 | Python 3 + `requirements.txt`：netifaces、`zeroconf==0.38.3`、biplist、pycryptodome、hexdump、srptools、hkdf、cryptography、requests、`av==8.1.0` |
| 已知局限 | 无许可证（法律风险最高）；性能/线程模型弱；无 PTP 同步；无镜像；作者定位「Experimental」 |
| 置信度 | A（README/源码），FairPlay v3 与 AP2 能力 B（单实现自述，未见第二实现交叉） |

### 3.8 `SteeBono/airplayreceiver`（C#/.NET，名义 AP2）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/SteeBono/airplayreceiver · C#/.NET Core · **MIT**（API）；2023-02 后未更新；246★ |
| 能力 | 自称「Open source implementation of AirPlay 2 Mirroring / Audio protocol in C# .Net Core」，README 测试于 macOS + iPhone 12 Pro iOS14；TXT/feature 宣告 `features=0x5A7FFFF7,0x1E`、`et=0,3,5`、`md=0,1,2`（AP2 位图）（A） |
| **关键核实** | 源码中**没有** SRP-6a / ChaCha20-Poly1305 / HomeKit pair-setup / PTP：`AirPlay/Crypto/` 只有 `HandGarble.cs`(FairPlay)、`ModifiedMD5.cs`、`OmgHax*.cs`、`SapHash.cs`；配对用 `org.whispersystems.curve25519` ECDH + pair-verify AES（`AirPlay/Listeners/AirTunesListener.cs:169`、`Utils/Utilities.cs` 的 `Pair-Verify-AES-Key/IV`）→ **实为 airplay1/IOS9 风格握手**，只是宣告了 AP2 feature 位（A 级源码 grep；「名义 AP2」判断 B） |
| 架构与源码 | `AirPlay/AirPlayReceiver.cs`（mDNS TXT 注册，`_airTunesPort=5000`、`_airPlayPort=7000` @L34-35）、`AirPlayService.cs`、`IAirPlayReceiver.cs`/`IRtspReceiver.cs`、`Listeners/{AirTunesListener,AirPlayListener?...}` 实际为 `AudioListener`、`MirroringListener`、`StreamingListener`、`Bases/`、`Decoders/`（AAC/ALAC）、`DMapTagged/`（DMAP 元数据）、`Crypto/`、`Models/` |
| 加密 | FairPlay（`OmgHax`/`HandGarble`/`SapHash` 静态密钥）+ Curve25519 + AES；**无 AP2 加密 RTSP** |
| 元数据/进度 | `DMapTagged` 有 DMAP 解析；`OnSetVolume(decimal)`；完整 now-playing 未见（C/D） |
| 多设备/PTP | ❌ |
| 构建依赖 | .NET Core SDK；**必须先编译 fdk-aac 与 alac C++ 库**（README 给步骤：`mikebrady/alac` + `GiteKat/LibALAC` 的 extern 文件、改 makefile） |
| 已知局限 | 停更；无真 AP2；Mac 上依赖 dylib；代码质量一般 |
| 置信度 | A（TXT/端口/监听器/加密目录均本地核对） |

### 3.9 `openairplay/goplay2`（Go，最干净的 AP2 音频实现）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/openairplay/goplay2 · Go · **Apache-2.0**（A）；2023-04-21 后停更；424★ |
| 能力 | AP2 音频 ✅：「working Airplay 2 Speaker implementation」：AAC 44100 Apple Music（buffered）、play/pause/stop/seek、HomeKit 配对（iPhone Home App 添加）、与 HomePod mini 同步、**PTP**、RPi1 可跑、音量、PulseAudio sink 选择；**不支持**：Windows、track information、screen/video、AirPlay1、NTP |
| 架构与源码 | `main.go`（`port 7000` @L59，`ptp.NewVirtualClock` @L65）、`rtsp/`（RTSP、SETUP、加密）、`homekit/`（pair-setup SRP-6a、持久配对）、`pairing/`、`ptp/`（`server.go` 用 `github.com/albanseurat/go-ptp`）、`audio/`、`codec/`（fdk-aac 绑定）、`handlers/`、`config/`、`event/`、`globals/` |
| 加密 | HomeKit SRP-6a + ChaCha20-Poly1305 加密 RTSP；AES 解密音频；PTP |
| 元数据/进度 | ❌（README 明示 track information 不支持） |
| 多设备/PTP | ✅ PTP（多房间同步精度 ~1ms 量级，README 自述）；Next 列「multi-room sync、ALAC、Spotify(type96)、NIC hw timestamp」 |
| 构建依赖 | Go；`portaudio-dev`、`pulseaudio`、`libfdk-aac`（Ubuntu：`golang-go libfdk-aac-dev`） |
| 已知局限 | 停更；仅 buffered AAC（无 ALAC）；无 AP1、无元数据；PulseAudio/Linux 绑定 |
| 置信度 | A（README/源码），多房间精度 C（作者自述未实测） |

### 3.10 `metaneutrons/shairplay-rust`（Rust，AP1+AP2 库，最活跃）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/metaneutrons/shairplay-rust · Rust（纯 Rust，tokio）· **LGPL-3.0-or-later**（`Cargo.toml`，A）；v0.13.0，rust 1.94；2026-11-04 push；crates.io 名 `shairplay` |
| 能力 | AP1 音频 ✅（ALAC/L16、可选 AES、DACP、元数据 artwork/progress/track info、默认 `cn=0,1` `et=0`、RTSP 5000、HTTP Digest、max_clients 10）；AP2 音频 ✅（buffered AAC type 103 / realtime ALAC type 96、SRP-6a、ChaCha20-Poly1305 加密 RTSP、FairPlay、PTP、5.1/7.1 AAC → ITU-R BS.775 stereo mixdown、rubato 重采样、`et=0,3,5`）；视频 **WIP**（feature `video` 隐含 ap2+fairplay）：legacy feature set `0x527FFEE6` 收 iOS18+ 镜像，video 开启时 AP2 buffered audio 关闭；MFi（et=4）未实现 |
| 关键文件 | `src/{codec,crypto,dacp,error.rs,lib.rs,net/,proto/,raop/,util/}`；`AP2-STATUS.md`（mDNS `_airplay._tcp`+`_raop._tcp`、`sf` 语义 0x004/0x204/0x604、eventPort、`GET /info`、PTP 319/320）；`docs/fairplay-provenance.md`（**FairPlay 溯源警告**：早期移植自 GPL-3.0 库、现重写但非 clean-room，feature 默认开、可 `--no-default-features` 关） |
| 端口 | AP1 RTSP 5000；AP2 走 7000 组（README/STATUS） |
| 加密 | AP2：SRP-6a + ChaCha20-Poly1305（`chacha_transport`）+ FairPlay；AP1：AES |
| 元数据/进度 | AP1 ✅（artwork/progress）；AP2 now-playing 部分（DACP 在 AP2 下 iPhone 不主动发 Active-Remote，这是**所有第三方 AP2 接收端的共性限制**，见 `AP2-STATUS.md`，B） |
| 多设备/PTP | ✅ 内建 PTP（319/320）；与 HomePod 同步未见实测（D） |
| 构建依赖 | Rust 1.94；默认开 `fairplay`（含 C/静态密钥风险）；无 C 依赖（除可选 FairPlay 代码） |
| 已知局限 | 0.x API 不稳；视频未完成；FairPlay 许可溯源不清（LGPL 声明 vs 源自 GPL 的历史，法律需评估，A `docs/fairplay-provenance.md`） |
| 置信度 | A（Cargo.toml/README/AP2-STATUS.md 本地核对） |

### 3.11 `r4v3n6101/rairplay`（Rust AP2 库）

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/r4v3n6101/rairplay · Rust · **GPL-3.0**（API）；2026-07-20 push |
| 能力 | 库（非成品 app）：RTSP 会话控制、AirPlay 音频/视频流处理、**FairPlay v3 集成**（`build.rs` 用 cc 编译 bundle 的 shairplay C 源码，`FAIREPLAY3_SRC` 可覆盖）、legacy + HomeKit pairing、可插拔 audio/video 播放后端、IPv4/IPv6 双栈（`DualStackListenerWithRtspRemap`） |
| 架构与源码 | `src/{config, crypto.rs, lib.rs, pairing, playback, rtsp, streaming, transport}`；`config::Config`/`ServiceFactory`/`transport` 三层抽象；`build.rs` + 内置 shairplay C 子模块 |
| 加密 | FairPlay v3（C）+ HomeKit pairing（Rust） |
| 元数据/多设备 | 未见 DACP/元数据实现；PTP 未见（D） |
| 构建依赖 | Rust + C 工具链（cc）；需 shairplay 源码 |
| 已知局限 | 文档/成熟度低（28★ 以下级），GPL-3.0，AP2 完整性未知（C/D） |
| 置信度 | B（Cargo/build.rs/目录结构；功能自述无第二来源） |

### 3.12 `juhovh/shairplay`（经典 AP1 音频库）与 `abrasive/shairport`

| 项 | 内容 |
| --- | --- |
| 仓库 / 语言 / 许可 | https://github.com/juhovh/shairplay · C · **混合**：`src/lib/*` = LGPLv2.1+（核心）、`src/lib/alac` = MIT、`src/lib/crypto` = New BSD、`http_parser` = MIT、`src/*`(apps/bindings) = MIT、AirTV-Qt = LGPLv2.1+（`LICENSE` 逐条列出，A）；2022-10 后停更 |
| 能力 | 「Free portable AirPlay server implementation similar to ShairPort」；**“Currently only AirPort Express emulation is supported”** = 经典 AP1 音频（ALAC/AAC/PCM、et=0/1/3/5）；可选 `--with-playfair`（playfair=GPLv3）实现实验性 FairPlay 握手（供镜像类场景用），默认 dummy |
| 架构与源码 | `src/lib/raop.c`（RTSP/鉴权/ANNOUNCE/SETUP）、`raop_rtp.c`、`raop_handlers.h`、`raop_buffer.c`、`src/lib/{alac,crypto,curve25519,ed25519}`、`fairplay_dummy.c`/`fairplay_playfair.c`、`dnssd.c`、`httpd.c`、`http_parser.c`、`base64.c`、`digest.c`；`src/bindings/`（libshairplay 供 C 程序调用） |
| 端口 | `-o server_port` 默认 5000 |
| 元数据 | 元数据回调（application 层实现）；无内建封面出口 |
| 构建依赖 | autoconf/automake/libtool、`libltdl-dev`、`libao-dev`、`libavahi-compat-libdnssd-dev`、avahi-daemon |
| 已知局限 | 无 AP2/PTP/镜像；停更；ALAC 解码为 2013 时代实现 |
| 置信度 | A（README/LICENSE/源码）；**注意任务书里的 `abrasive/shairplay` 不存在**，`abrasive/shairport` 是原版且 README 自述 "no longer maintained"（C/A） |

### 3.13 `Frank-Friemel/ShairportQt` 与 `Shairport4w`

| 项 | 内容 |
| --- | --- |
| 仓库 / 许可 | https://github.com/Frank-Friemel/ShairportQt（C++/Qt，**GPL-3.0**，2026-10-01）；https://github.com/Frank-Friemel/Shairport4w（C++/WTL，**GPL-3.0**，2024-09，README 自述 outdated、后继为 ShairportQt） |
| 能力 | **AP1 音频**（AirPlay Audio-Receiver，PC/ARM；README 全篇无 AP2 声明，源码未见 `airplay2` 命中 → 无 AP2，B） |
| 架构与源码 | Qt 版：`lib/{RaopServer.cpp, RaopEndpoint.cpp, HairTunes.cpp, DmapParser.cpp, LayerCake.cpp, Networking.cpp, dnssd.cpp, crypto.cpp, base64.cpp, audio/, internal_rapidjson/, Bonjour}`、`app/`、`inc/`、`windows/`+`windows_arm64/`+`linux/`、`debian/`、`CMakeLists.txt`；4w：`src/`、`Shairport4w.sln` |
| 加密 | FairPlay+ AES（继承 Shairport 系列）；无 AP2 |
| 元数据 | DMAP 解析（`DmapParser.cpp`）+ 界面显示 |
| 构建依赖 | Qt6、CMake；Windows 不再依赖 Apple Bonjour（用系统发现），Linux 用 Avahi；4w 需 WTL |
| 已知局限 | 仅 AP1；GPL-3.0；无多房间/PTP |
| 置信度 | A（README/文件树），无 AP2 为 B（README+源码双查无命中） |

### 3.14 `philippe44/AirConnect` + `libraop`（**桥接架构样板**，与 MiAirPlay 同构）

| 项 | 内容 |
| --- | --- |
| 仓库 / 许可 | https://github.com/philippe44/AirConnect · C · **MIT**（`LICENSE` 原文「This is under MIT license」，A）；2026-11-08 活跃，4.2k★；子模块 `common/libraop` → https://github.com/philippe44/libraop（MIT） |
| 定位 | **不是普通接收端**：让 UPnP/Sonos/Chromecast 播放器「变成 AirPlay 设备」——AirPlay 客户端 → AirConnect 接收（RAOP）→ 解码 ALAC → 转 mp3/aac/flac 或原样送 UPnP/Chromecast。**这正是 MiAirPlay 需要的「接收端 + 协议转换 + 输出端」三段式** |
| 能力 | AP1 音频 ✅（RAOP server，`et` 支持的加密协商）；无 AP2、无镜像；元数据受限（仅 mp3/aac 重编码 + 支持 ICY 的 UPnP 设备，A README）。**链接方式已核实**：`aircast/Makefile:69`、`airupnp/Makefile:64` 均链接 `$(COMMON)/libraop/.../libraop.a`（A） |
| 架构 | `aircast/src/{aircast.c, castcore.c, cast_parse.c, cast_util.c, castmessage.pb.c, config_cast.c}`（Chromecast 输出）· `airupnp/src/{airupnp.c, avt_util.c, mr_util.c, config_upnp.c}`（UPnP 输出）· `common/libraop/src/{raop_server.c, raop_streamer.c, raop_client.c, rtsp_client.c, aes.c, alac.c}`（**RAOP 接收端核心**，`raop_server.c:132` 直接 `listen()` RTSP）+ `libmdns/libopenssl/libcodecs/libpupnp` 子模块 |
| 端口/加密 | RAOP RTSP 5000 类；AES-128（`aes.c`/`aes_ctr.c`）、ALAC（`alac.c`） |
| 多设备/PTP | 无 PTP；通过配置实现多设备分发；多房间靠 UPnP 侧 |
| 构建依赖 | CMake/autotools、OpenSSL、UPnP（pupnp）、nanoPB/jansson |
| 与本项目关系 | 本机 `downloads/libraop/`（含 `cliraop.vcxproj`、`src/raop_server.c`）即 `philippe44/libraop` 完整源码，MIT → **可直接作为 AP1 接收端实现参考/嵌入**（A，本地文件核对） |
| 置信度 | A（README/LICENSE/子模块/本地源码） |

### 3.15 其他项目与相邻案例（简）

| 项目 | 事实 | 置信度 |
| --- | --- | --- |
| [openairplay/AirPlayAuth](https://github.com/openairplay/AirPlayAuth) | Java/MIT，2017；实现 Apple TV `Device verification`（tla/认证）协议，可作为 Apple TV 类设备鉴权参考；非接收端 | B |
| [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | Flutter + Kotlin 宿主 + Rust 原生库；`src/AirPlayReceiver.Core`（AirPlay/DLNA/音频/JNI 核心）、`src/FusionPlay.MiPlaySdk`（小米妙播协议）、`vendor/shairplay`（上游 shairplay **0.7.0** 带本地补丁，`LGPL-3.0-or-later`，个别 GPL-3.0 文件）；**整体 AGPL-3.0-only**；README 明说「伪装成 Apple TV」；Android 5+，构建需 Flutter 3.32.8/NDK 28.2/JDK21/Rust。**与 MiAirPlay 最接近的现成落地案例** | A（README/LICENSE/THIRD_PARTY_NOTICES）；AP2 能力 D（未找到证据） |
| [jqssun/android-airplay-server](https://github.com/jqssun/android-airplay-server) | Kotlin，GPL-3.0，1078★；自述「First open-source AirPlay receiver implementation for Android with mirroring, video and audio」；未深读 | C |
| [xfirefly/Airplay-SDK](https://github.com/xfirefly/Airplay-SDK) | 4021★，HTML/文档为主，**商业 SDK**（卖源码），支持 Android/Windows 镜像；非开源协议实现 | C |
| [amitv87/PiP](https://github.com/amitv87/PiP) | C，MIT，863★，macOS PiP + AirPlay 接收（基于 UxPlay 分支/协议栈） | C |
| [nicokaiser/rpi-audio-receiver](https://github.com/nicokaiser/rpi-audio-receiver) | Shell，1649★；一键装 shairport-sync(AP2)/shairport-sync(AP1)/Snapcast 等，部署参考 | C |
| `mixplay-hub`（PyPI，2026-08） | 自述整合 FusionPlay-Android(MiPlay) + `shairplay-rust`(AirPlay 1/2) 的项目，方向与 MiAirPlay 高度重叠；**许可证描述与 FusionPlay 实际 AGPL 冲突**，仅作线索 | C |

---

## 4. 横切对比

### 4.1 加密与配对能力矩阵

| 项目 | 镜像 AES-128-CTR | AP1 FairPlay/AES | AP2 SRP-6a | AP2 ChaCha20-Poly1305 | AP2 FairPlay | PTP |
| --- | --- | --- | --- | --- | --- | --- |
| shairport-sync | — | AES-CBC（OpenSSL/mbedTLS） | ✅ `pair_ap` | ✅ libsodium | ❌（走 et=0 路径） | ✅（nqptp） |
| UxPlay | ✅ | ✅（playfair，静态 FPLY） | ✅（`pairing.c`） | ✅ | ✅（v1 静态 + `fairplay_v2/`） | ❌（NTP） |
| RPiPlay | ✅ | ✅（静态 FPLY） | ❌ | ❌ | ✅（握手用） | ❌ |
| apsdk | ✅（私有 fairplay 子模块） | 🟡（空实现除非私有模块） | ❌ | ❌ | 🟡（不可用） | ❌ |
| xenos1337 | ✅ | ✅（BouncyCastle/Curve25519 + C 核心） | ❌ | ❌ | ✅ | ❌ |
| KqSMea8 | ✅ | ✅（playfair+fdk-aac） | ❌ | ❌ | ✅ | ❌ |
| airplay2-receiver | ❌ | 🟡（ANNOUNCE/RSA） | ✅ | ✅ | ✅（v3） | ❌ |
| SteeBono | ✅ | ✅（OmgHax/SapHash） | ❌ | ❌ | ✅ | ❌ |
| goplay2 | ❌ | ❌ | ✅ | ✅ | ❌（播 buffered AAC 不需） | ✅ |
| shairplay-rust | 🟡（legacy 路径 WIP） | ✅ | ✅ | ✅ | ✅（+溯源风险） | ✅ |
| rairplay | 🟡 | 🟡（bundle shairplay） | ✅ | ✅ | ✅（v3） | D |
| juhovh/shairplay | ❌ | 🟡（`--with-playfair` 实验） | ❌ | ❌ | 🟡 | ❌ |
| ShairportQt/4w | ❌ | ✅ | ❌ | ❌ | ❌ | ❌ |
| AirConnect/libraop | ❌ | ✅（AES-128） | ❌ | ❌ | 🟡 | ❌ |

### 4.2 元数据 / 封面 / 进度 / 遥控

| 项目 | 文字元数据 | 封面 art | 进度 | 遥控（DACP） | 出口 |
| --- | --- | --- | --- | --- | --- |
| shairport-sync | ✅ | ✅ | ✅ | ✅ | MQTT/D-Bus/MPRIS/pipe/UDP |
| UxPlay | ✅（audio 模式） | ✅（`-ca`） | 🟡 | 🟡 | 屏显/文件 |
| shairplay-rust | ✅ | ✅ | ✅ | ✅（AP1） | 库回调 |
| airplay2-receiver | 🟡（DMAP 解析） | 🟡 | ❌ | 🟡 | stdout |
| ShairportQt/4w | ✅（DMAP） | 🟡 | 🟡 | 🟡 | GUI |
| AirConnect | 🟡（仅 ICY/mp3-aac） | 🟡 | ❌ | ❌ | 转 UPnP/Chromecast |
| 其余镜像类 | ❌ | ❌ | ❌ | ❌ | — |

### 4.3 多设备 / 多房间要点

- **PTP 端口 319/320 被 nqptp 独占**，nqptp 一台主机只能一个实例；shairport-sync 多实例共享同一个 nqptp（`ADVANCED TOPICS/RunningMultipleInstances.md`，A）。
- 第三方 AP2 接收端无法反向控制 iPhone 播放（MRP type 130 需 HomeKit seed；companion-link 需同 Apple ID；DACP 在 AP2 下 iPhone 不主动发 `Active-Remote`）—— `shairplay-rust/AP2-STATUS.md` 记录，属于协议层限制（B）。
- AP2 的「多房间」= 同一 group（mDNS `gid/pgid/tsid` + PTP 对齐）；shairport-sync 已支持与其他 AP2 设备同步；goplay2 自述 ~1ms 级（C）。

### 4.4 端口/发现速查

| 实现 | `_raop._tcp` | `_airplay._tcp` | UDP |
| --- | --- | --- | --- |
| shairport-sync | 5000 | 7000（AP2） | 6001 起音频；319/320 PTP(nqptp) |
| UxPlay | 动态（`-p` 时 7000 组） | 动态 = raop_port（`-p` 时 7000/7001/7100） | 动态（`-p` 时 6000/6001/7011） |
| RPiPlay | 临时端口 `port` | `port+1` | 动态 |
| xenos1337 | — | 7001 | 动态 |
| SteeBono | 5000 | 7000 | 动态 |
| airplay2-receiver | — | 7000 | 动态 |
| 通用 Apple 行为 | 49152 起或实现自选 | 7000 起 | 6000+ |

> 端口事实与 06-sources.md 的抓包/官方笔记（`_airplay._tcp` 默认 7000、`_raop._tcp` 示例 49152）一致；各实现可自行指定（A）。

### 4.5 许可证可复用性（对桥接产品的实际含义）

| 许可 | 项目 | 若 MiAirPlay 闭源/商用 | 若开源（GPL 兼容） |
| --- | --- | --- | --- |
| MIT | xenos1337、AirConnect、libraop、AirPlayAuth | ✅ 可嵌入/参考 | ✅ |
| Apache-2.0 | goplay2 | ✅（保留 NOTICE） | ✅ |
| LGPL-2.1+/3.0 | shairplay（lib）、shairplay-rust | 🟡 动态链接/独立进程 + 回馈库修改 | ✅ |
| GPL-2.0/3.0 | apsdk、UxPlay、RPiPlay、rairplay、ShairportQt/4w、abrasive/shairport | ❌ 传染（除非整项目 GPL） | ✅ |
| AGPL-3.0 | FusionPlay-Android | ❌ 网络服务也触发 | 🟡（网络使用需开源） |
| 混合 | shairport-sync | 🟡 逐文件审计；主体 MIT 风格可参考，GPL 片段（nqptp 头文件）须替换 | 🟡 |
| 无 LICENSE | openairplay/airplay2-receiver、KqSMea8/AirplayServer | ❌ 不可再分发/嵌入，只能阅读 | ❌ |

---

## 5. 选型建议（作为 MiAirPlay 桥接的参考实现）

### 5.1 按目标能力推荐

| 目标 | 首选参考 | 理由 | 备选 |
| --- | --- | --- | --- |
| **AP2 音频接收（生产级）** | `shairport-sync` 5.6+ | 最成熟：同时具备 buffered AAC/多声道/PTP 同步/元数据全出口/长期维护；接口清晰（audio backend 可替换成 MiPlay 输出） | `shairplay-rust`（Rust 项目可整体使用，LGPL 需注意） |
| **AP2 音频（轻量/教学）** | `goplay2`（Apache-2.0）+ `airplay2-receiver`（读） | goplay2 结构最小、许可最友好；airplay2-receiver 是 FairPlay v3/HomeKit pairing 的最佳教学材料（但无 LICENSE，**只能读不能抄**） | `shairplay-rust` |
| **AP1 音频** | `juhovh/shairplay`（LGPL 库）或 `philippe44/libraop`（MIT，本机已有） | libraop 直接给出 `raop_server.c`/`raop_streamer.c` 的 RTSP/RTP/AES/ALAC 最小闭环，MIT 可商用 | shairport-sync classic 模式 |
| **AirPlay 接收 → 非 AirPlay 输出（与 MiPlay 同构）** | `AirConnect` + `libraop`（MIT） | 它已经解决「接收端 + ALAC 解码 + 重编码 + 目标协议投递 + 元数据」的分层；把 UPnP 输出层换成 MiPlay 输出层即可 | `shairport-sync` 的 pipe/backend 机制（GPL 风险低但架构耦合高） |
| **镜像（若未来要做）** | `UxPlay`（功能最全）/ `RPiPlay`（Pi 专用） | 两者共享 dsafa22 的 legacy 实现，UxPlay 维护活跃 | apsdk（需私有 FairPlay，实际不可用）、xenos1337（Windows-only） |
| **Android 端落地** | `FusionPlay-Android`（阅读其分层，AGPL 不可闭源复用） | 现成 AirPlay+MiPlay+DLNA 三协议同 App，可验证「小米妙播协议栈 + AirPlay 接收」共存可行性 | KqSMea8（legacy，停更） |

### 5.2 建议的实现骨架（与 AirConnect 同构）

```
[AirPlay 客户端 iPhone/Mac]
   │ mDNS: _raop._tcp / _airplay._tcp（TXT: ch/cn/et/md/sr/ss/vs/ft/features）
   ▼
[接收层]  RTSP 5000/7000（HTTP Digest / pair-setup / pair-verify）
   ├─ AP1: RTP 音频（ALAC/AAC/PCM，AES-128-CBC 可选）→ 抖动缓冲
   └─ AP2: 加密 RTSP（ChaCha20-Poly1305）→ buffered AAC / realtime ALAC → PTP 对齐
   ▼
[解码层]  ALAC/AAC(AAC-ELD) 解码 → PCM（16/24bit，44.1/48k，stereo/5.1→stereo mixdown）
   ▼
[元数据/控制层]  DMAP → now-playing/封面/进度；DACP → play/pause/next/volume
   ▼
[输出适配层]  MiPlay 协议（米家/妙播）投递 PCM + 状态回传
```

落地建议：
1. **第一版只做 AP1 音频**：用 `libraop`（MIT）或 `juhovh/shairplay`（LGPL）拿到「iPhone 能发现、能出声」，先打通 MiPlay 输出链路，成本最低、许可最干净。
2. **第二版加 AP2 音频**：以 `shairport-sync` 的 `audio_pipe`/`audio_stdout` backend 或 `shairplay-rust` 为参考接 PTP；若选 shairport-sync 需接受其混合许可（逐文件审计）或整项目开源。
3. **元数据先行**：MiPlay 侧 UI 需要封面/歌词/进度；shairport-sync 的 MQTT/pipe 元数据 schema 与 shairplay-rust 的 `dacp` 模块可直接映射，不要等音频链路稳定后再返工。
4. **镜像暂不纳入**：MiPlay 是音频投放场景；若未来做镜像，选 UxPlay 分支并接受 GPL-3.0。
5. **避免**：`apsdk-public`（FairPlay 私有，已废）、`airplay2-receiver` 代码直接复用（无许可证）、`SteeBono`（名义 AP2）、`Shairport4w`（停更）、`dsafa22`（已 404）。

---

## 6. 未解问题 / 待实测（D 级）

1. **AP2 镜像是否存在真正实现**：目前所有开源实现均走 legacy 镜像协议；Apple 自 iOS 17 后是否已在镜像中启用 AP2 信令（encrypted RTSP + buffered）**未找到公开资料**（检索词：`AirPlay2 mirroring encrypted RTSP buffered mirror iOS 17`）。D
2. **SteeBono/airplayreceiver 的真实能力**：TXT 宣告 AP2 但无 SRP/ChaCha/PTP；在 iOS 16+ 上能否实际连上未实测。D
3. **rairplay 的 AP2 完整度与视频能力**：README 与代码有限，未验证。D
4. **FusionPlay-Android 是否支持 AP2 音频**：README 未声明，`vendor/shairplay` 为 AP1 实现；需要在 Android 真机上抓包确认。D
5. **goplay2 多房间同步精度**：作者自述约 1ms，未见第三方实测。C
6. **shairport-sync 5.6 与 6.x 路线**：5.6 后是否引入 AP2 无损多声道进一步扩展未核对 CHANGELOG。D
7. **`mixplay-hub` 与本项目的关系/许可**：PyPI 自述整合 FusionPlay-Android(MIT 表述) 与 shairplay-rust，但 FusionPlay 实际 AGPL-3.0；其许可声明可信度待核。C

---

## 7. 检索记录与引用索引

### 7.1 仓库元数据（2026-11-18，`api.github.com/repos/...`，A）

```
mikebrady/shairport-sync   C          NOASSERTION  9033★  pushed 2026-11-16  "AirPlay and AirPlay 2 audio player"
mikebrady/nqptp            C          GPL-2.0       163★  pushed 2026-10-14  "Not Quite PTP"
FD-/RPiPlay                C++        GPL-3.0      5232★  pushed 2023-04-14
FDH2/UxPlay                C          GPL-3.0         —   pushed 2026-11-17（FD-/UxPlay 已改名）
air-display/apsdk-public   C++        GPL-2.0       105★  pushed 2024-07-18
xenos1337/AirPlayServer    C          MIT           243★  pushed 2026-11-10
KqSMea8/AirplayServer      C          null            —   pushed 2023-04-06
openairplay/airplay2-receiver Python  null         2449★  pushed 2026-06-29
SteeBono/airplayreceiver   C#         MIT           246★  pushed 2023-02-07
openairplay/goplay2        Go         Apache-2.0    424★  pushed 2023-04-21
metaneutrons/shairplay-rust Rust      LGPL-3.0       28★  pushed 2026-11-04
r4v3n6101/rairplay          Rust       GPL-3.0          —   pushed 2026-07-20
juhovh/shairplay           C          NOASSERTION  1406★  pushed 2022-10-01
abrasive/shairport         C          —           2460★  pushed 2022-01-14（自述不再维护）
Frank-Friemel/ShairportQt  C++        GPL-3.0       259★  pushed 2026-10-01
Frank-Friemel/Shairport4w  C++        GPL-3.0       720★  pushed 2024-09-21
philippe44/AirConnect      C          NOASSERTION  4240★  pushed 2026-11-08（LICENSE=MIT）
philippe44/libraop         C          MIT             —   （本地 downloads/libraop 同源）
openairplay/AirPlayAuth    Java       MIT            97★  pushed 2017-05-26
rosienosiesie/FusionPlay-Android Rust+Flutter AGPL-3.0-only —  （README/LICENSE 本地核对）
```

### 7.2 抓取/复现命令（A 级可复现）

```bash
# 元数据（限额 60/h，注意 X-RateLimit-Remaining）
curl -s https://api.github.com/repos/mikebrady/shairport-sync

# 全量源码（API 配额耗尽后的替代方案）
curl -L -o ss.tgz https://codeload.github.com/mikebrady/shairport-sync/tar.gz/refs/heads/master
curl -L -o ux.tgz https://codeload.github.com/FDH2/UxPlay/tar.gz/refs/heads/master

# 单文件
curl -L https://raw.githubusercontent.com/air-display/apsdk-public/main/readme.md
```

### 7.3 主要引用（正文已行内标注）

- shairport-sync：仓库 https://github.com/mikebrady/shairport-sync ｜ AP2 说明 https://github.com/mikebrady/shairport-sync/blob/master/AIRPLAY2.md ｜ [AIRPLAY2.md:24]（5.6 起）｜ [shairport.c:3056]（端口）｜ [ap2_buffered_audio_processor.c:326]（ChaCha20）｜ [COPYING](https://github.com/mikebrady/shairport-sync/blob/master/COPYING) ｜ nqptp https://github.com/mikebrady/nqptp
- UxPlay：https://github.com/FDH2/UxPlay ｜ [README.md#L230](https://github.com/FDH2/UxPlay/blob/master/README.md#L230)（legacy AP2 原话）｜ [README.md#L107]（多房间不支持）｜ [uxplay.cpp:1142](https://github.com/FDH2/UxPlay/blob/master/uxplay.cpp#L1142)（端口）｜ [mirror_buffer.c:41](https://github.com/FDH2/UxPlay/blob/master/lib/mirror_buffer.c#L41)（AES 派生）
- RPiPlay：https://github.com/FD-/RPiPlay ｜ [README.md#L133](https://github.com/FD-/RPiPlay/blob/master/README.md#L133)（dsafa22 血统）｜ [README.md#L212](https://github.com/FD-/RPiPlay/blob/master/README.md#L212)（legacy 协议断言）
- apsdk：https://github.com/air-display/apsdk-public ｜ readme.md ｜ `src/ap_config.cpp:84`、`include/ap_config.h`
- xenos1337：https://github.com/xenos1337/AirPlayServer ｜ `docs/how-it-works.md`（5001/7001）｜ THIRD_PARTY_NOTICES（FFmpeg 8.1.2）
- KqSMea8：https://github.com/KqSMea8/AirplayServer ｜ fingergit/airplay2-win README（血统）
- airplay2-receiver：https://github.com/openairplay/airplay2-receiver ｜ README.md ｜ `ap2-receiver.py:1199/1463`
- SteeBono：https://github.com/SteeBono/airplayreceiver ｜ `AirPlay/AirPlayReceiver.cs:28-35`、`AirPlay/Listeners/AirTunesListener.cs:169`、`AirPlay/Utils/Utilities.cs`、wiki `AirPlay2-Protocol`
- goplay2：https://github.com/openairplay/goplay2 ｜ `main.go:59`、`ptp/server.go`
- shairplay-rust：https://github.com/metaneutrons/shairplay-rust ｜ `AP2-STATUS.md`、`docs/fairplay-provenance.md`、`Cargo.toml`
- rairplay：https://github.com/r4v3n6101/rairplay
- shairplay：https://github.com/juhovh/shairplay ｜ `LICENSE`、`src/lib/raop.c`、`fairplay_playfair.c`
- ShairportQt：https://github.com/Frank-Friemel/ShairportQt ｜ Shairport4w：https://github.com/Frank-Friemel/Shairport4w
- AirConnect：https://github.com/philippe44/AirConnect ｜ libraop https://github.com/philippe44/libraop ｜ `src/raop_server.c:132`；本地 `downloads/libraop/`
- FusionPlay-Android：https://github.com/rosienosiesie/FusionPlay-Android ｜ `LICENSE`(AGPL-3.0-only)、`THIRD_PARTY_NOTICES.md`（vendor/shairplay 0.7.0）
- 协议参考：openairplay/airplay-spec、emanuelecozzi.net/docs/airplay2、SteeBono wiki（UxPlay README 引用）

---

*草稿完成度：能力矩阵 + 逐项目事实 + 选型建议已闭环；D 级未解项见 §6，待 02/06 章合并时交叉引用。*
