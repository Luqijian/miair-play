---
doc_id: airplay-implementations
title: AirPlay 1 / AirPlay 2 开源实现全景（接收端 + 发送端）
audience: AI agent / 协议实现者
status: v1
updated: 2026-11-18
confidence_scale: A | B | C | D
---

# AirPlay 1 / AirPlay 2 开源实现全景（接收端 + 发送端）

> **本章回答**：要做「iPhone/Mac 能发现的 AirPlay 接收端」或「能把音频投给 AirPlay 设备/HomePod 的发送端」，有哪些开源实现真能跑、各自覆盖到哪一步、加密/多设备/元数据上有什么坑、许可证能不能用。**协议线级细节**见 [`02-airplay-protocol.md`](02-airplay-protocol.md)；MiPlay 侧对应章节是 [`03-miplay-implementations.md`](03-miplay-implementations.md)。
>
> **证据等级**：A=源码/官方文档直证；B=≥2 独立来源或源码+实现行为一致；C=单源/推断；D=未找到公开资料。
>
> **检索方法**：GitHub REST API 取元数据（2026-11-18；未认证 60/h 于当日 20:24 耗尽）→ 改用 `codeload.github.com/.../tar.gz` 全量下载 + `raw.githubusercontent.com` 单文件复核（A，可复现）。本机 `downloads/` 与 `vendor/castfabric/` 的第三方副本作为一手证据交叉核对（见 [`06-sources.md`](06-sources.md)）。

---

## 0. 结论速览

1. **真正具备「AP2 加密音频链路」的开源接收端只有 4 个**：`shairport-sync`（C，5.6+）、`metaneutrons/shairplay-rust`（Rust）、`openairplay/airplay2-receiver`（Python）、`openairplay/goplay2`（Go）。其中**同时具备 buffered AAC + PTP 多设备同步**的成熟实现只有 `shairport-sync` 与 `shairplay-rust`（A）。
2. **`SteeBono/airplayreceiver` 是「名义 AP2」**：TXT 宣告 AP2 feature 位，但源码 `AirPlay/Crypto/` 无 SRP-6a / ChaCha20-Poly1305 / PTP，配对实为 airplay1/IOS9 风格（A 级 grep）。
3. **没有任何开源实现跑真正的「AP2 屏幕镜像」**。所有能用的开源镜像接收端（UxPlay / RPiPlay / apsdk / xenos1337 / KqSMea8）都走 iOS 9 引入的 **legacy mirror 协议**（明文 RTSP + AES-128-CTR 视频）；UxPlay 自述 "supports Apple's AirPlay2 protocol using *Legacy Protocol*"（A）。
4. **加密栈分三层，各实现差异极大**：① 镜像视频 = SHA-1 派生 AES-128 key + AES-128-CTR（UxPlay/RPiPlay 同款）；② AP1 音频 = 可选 AES-128-CBC / FairPlay（`libraop`/`shairplay` 走 OpenSSL）；③ AP2 = HomeKit pair-setup(SRP-6a) + pair-verify(Curve25519/Ed25519) + ChaCha20-Poly1305 加密 RTSP + FairPlay 交换音频 key。**FairPlay 主体几乎都源自同一份公开实现**（Juho Vähä-Herttua 的 `playfair`；UxPlay/RPiPlay/shairplay/xenos 内嵌静态 FPLY blob 一致，A/B）。
5. **多房间/多设备同步的唯一实用开源方案是 `nqptp`**（mikebrady/nqptp，GPL-2.0）：在 UDP **319/320** 监听 PTP 时钟，经共享内存 `/nqptp` 供 AP2 接收端使用；一台主机只能跑一个 nqptp，但可跑多个 shairport-sync 实例（A）。
6. **AP2 发送端真正从配对做到 RTP 发送的只有 4 个**：`akustikrausch/airplay2-sender-cpp`（C++/Apache-2.0）、`postlund/pyatv`（Python/MIT，0.13.0+）、`owntone/owntone-server`（C/GPL-2.0）、`cidermill-airplay`（Rust/GPL-3.0-or-later）。其中可嵌入级别的只有 airplay2-sender-cpp 与 owntone；`openairplay/ap2-sender` 只完成配对 + 加密 RTSP + `POST /play`，**没有 realtime RTP 音频发送路径**（A）。
7. **许可证是选型的硬约束**：MIT（`libraop`、`AirConnect`、`pyatv`、`xenos1337`）与 Apache-2.0（`goplay2`、`airplay2-sender-cpp`）可直接参考/嵌入；`UxPlay`/`RPiPlay`/`apsdk`/`ShairportQt` 为 GPL，`FusionPlay-Android` 为 **AGPL-3.0-only**，`airplay2-receiver` 与 `KqSMea8` **无 LICENSE**（默认保留所有权利，只能读不能抄）。
8. **桥接架构样板是 `philippe44/AirConnect` + `libraop`（MIT）**：它已经把「AirPlay 接收 → ALAC 解码 → 重编码 → 目标协议投递 → 元数据」分层做好，`aircast/Makefile:69` 与 `airupnp/Makefile:64` 链接 `libraop.a` 的方式与本仓库 `miair_play` 同构（A）。

---

## 1. 判定口径与术语

| 代号 | 含义 | 判定依据 |
| --- | --- | --- |
| **AP1 音频** | RAOP/RTSP + ALAC/L16(+AAC) over RTP，mDNS `_raop._tcp`，`et=0/1/3/5` | 能接 iPhone「AirPlay 到音箱」并出声 |
| **AP1 镜像** | iOS 9+ legacy mirror：`/pair-setup` `/pair-verify` `/info` `/play`，H.264 + AAC-ELD | 能接 iPhone 屏幕镜像 |
| **AP2 音频** | HomeKit pair-setup + 加密 RTSP + buffered AAC(type 103) / realtime ALAC(type 96) + PTP | 源码中存在 SRP / ChaCha20-Poly1305 / PTP 中至少一组 |
| **AP2 镜像** | Apple 未公开；本文按「是否在 AP2 配对/加密信令下实现镜像」判 | **结论：开源无真正实现** |
| **HLS/URL 视频** | 发送端 `POST /play` 让接收端自己拉 HLS/HTTP 媒体（不是发送端编码视频） | 需要接收端支持；Apple 设备还需 FairPlay sender auth |

**已确认的 404/改名**（避免重复踩坑）：

- `FD-/UxPlay` → 正确仓库是 **`FDH2/UxPlay`**；
- `dsafa22/AirplayServer` 已删除（RPiPlay README 原话 "seems gone now"）；
- 任务书里的 `abrasive/shairplay` **不存在**，正确是 `juhovh/shairplay`（`abrasive/shairport` 是原版 ShairPort，已停更）；
- `openMiPlay/MiPlayForWindows` 不存在（见 03 章；实为 `SUlTlUS/MiPlayForWindows`）。

---

## 2. 接收端总表

> 图例：✅ 可用；🟡 部分/实验/需额外组件；❌ 不支持；— 不适用。维护状态按最近 push（A）。

| # | 项目 | 语言 | License | AP1 音频 | AP1 镜像 | AP2 音频 | AP2 镜像 | 定位 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | [mikebrady/shairport-sync](https://github.com/mikebrady/shairport-sync) | C | 逐文件混合（API=NOASSERTION） | ✅ | ❌ | ✅（5.6+，需 nqptp） | ❌ | AP2/AP1 音频事实标准 |
| 1b | [mikebrady/nqptp](https://github.com/mikebrady/nqptp) | C | GPL-2.0 | — | — | 🟡（PTP 辅助 daemon） | — | AP2 timing 守护进程 |
| 2 | [FDH2/UxPlay](https://github.com/FDH2/UxPlay) | C/C++ | GPL-3.0 | 🟡 | ✅ | ✅（audio-only，ALAC） | 🟡（legacy） | 镜像 + AP2 音频，功能最全 |
| 3 | [FD-/RPiPlay](https://github.com/FD-/RPiPlay) | C++ | GPL-3.0 | 🟡 | ✅ | ❌ | 🟡（legacy） | 树莓派 legacy 镜像 |
| 4 | [air-display/apsdk-public](https://github.com/air-display/apsdk-public) | C++ | GPL-2.0 | 🟡 | ✅ | ❌ | 🟡（legacy） | 「完整」镜像 SDK（FairPlay 私有） |
| 5 | [xenos1337/AirPlayServer](https://github.com/xenos1337/AirPlayServer) | C + .NET | MIT | 🟡 | ✅ | ❌ | 🟡（legacy） | Windows 镜像（本机 `downloads` 即其 release） |
| 6 | [KqSMea8/AirplayServer](https://github.com/KqSMea8/AirplayServer) | C(NDK) | **无顶层 LICENSE** | 🟡 | ✅ | ❌ | 🟡（legacy） | Android 镜像（dsafa22 血统） |
| 7 | [openairplay/airplay2-receiver](https://github.com/openairplay/airplay2-receiver) | Python | **无 LICENSE** | 🟡 | ❌ | ✅（FairPlay v3） | ❌ | 最完整 Python AP2 接收端 |
| 8 | [SteeBono/airplayreceiver](https://github.com/SteeBono/airplayreceiver) | C# | MIT | 🟡 | ✅ | 🟡（名义 AP2，实为 legacy） | 🟡 | .NET 镜像+音频 |
| 9 | [openairplay/goplay2](https://github.com/openairplay/goplay2) | Go | Apache-2.0 | ❌ | ❌ | ✅（buffered AAC + PTP） | ❌ | 最干净的 AP2 音频实现 |
| 10 | [metaneutrons/shairplay-rust](https://github.com/metaneutrons/shairplay-rust) | Rust | LGPL-3.0-or-later | ✅ | 🟡（WIP） | ✅ | 🟡（legacy，iOS18+） | 纯 Rust AP1+AP2 库，最活跃 |
| 11 | [r4v3n6101/rairplay](https://github.com/r4v3n6101/rairplay) | Rust | GPL-3.0 | ✅ | 🟡 | ✅（FairPlay v3） | 🟡 | Rust AP2 库 |
| 12 | [juhovh/shairplay](https://github.com/juhovh/shairplay) | C | 混合（LIB LGPLv2.1+） | ✅ | ❌ | ❌ | ❌ | 经典 AP1「AirPort Express 模拟」 |
| 13 | [abrasive/shairport](https://github.com/abrasive/shairport) | C | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | 原版 ShairPort（停更） |
| 14 | [Frank-Friemel/ShairportQt](https://github.com/Frank-Friemel/ShairportQt) | C++/Qt | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | 跨平台 AP1 GUI |
| 15 | [Frank-Friemel/Shairport4w](https://github.com/Frank-Friemel/Shairport4w) | C++ | GPL-3.0 | ✅ | ❌ | ❌ | ❌ | Windows AP1（被 Qt 版取代） |
| 16 | [philippe44/AirConnect](https://github.com/philippe44/AirConnect) | C | MIT | ✅（RAOP 入口） | ❌ | ❌ | ❌ | **AirPlay→UPnP/Chromecast 桥（架构样板）** |
| 17 | [philippe44/libraop](https://github.com/philippe44/libraop) | C | MIT | ✅（client+server） | ❌ | ❌ | ❌ | RAOP 库（本机 `downloads/libraop`） |
| 18 | [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | Rust+Flutter | **AGPL-3.0-only** | ✅（vendor/shairplay 0.7.0） | 🟡 | D（未见证据） | D | Android 落地：AirPlay+MiPlay+DLNA |
| 19 | [openairplay/AirPlayAuth](https://github.com/openairplay/AirPlayAuth) | Java | MIT | — | — | — | — | Apple TV 设备核验辅助库 |

---

## 3. 接收端逐项目要点

### 3.1 `mikebrady/shairport-sync`（AP2/AP1 音频事实标准）

- **许可**：逐文件混合——`COPYING` 写「Please refer to the individual source files」；`alac.c` 为 all rights reserved、`nqptp-shm-structures.h` 为 GPL、`rtsp.c` 头部 MIT 文本 → API 只能给 `NOASSERTION`（A）。
- **版本/能力**：5.6.3；AP2 音频 ✅（realtime ~2s 延迟 / buffered 两种流；ALAC 无损或 AAC 有损；S16/S24/F24；44.1/48 kHz；stereo 与 5.1/7.1）；AP1 classic 可回退；**明确不支持 AirPlay 视频/照片**（README）。
- **端口**：RTSP **5000**（AP1）/ **7000**（AP2）——`shairport.c:3056` `config.port = (service_type == APST_airplay2) ? 7000 : 5000`（A）；UDP 音频 6001 起。
- **加密**：AP2 用 libsodium `crypto_aead_chacha20poly1305_ietf_decrypt`（`ap2_buffered_audio_processor.c:326`）；AP1 `EVP_aes_128_cbc`（`player.c:1412`，另有 mbedTLS/PSA/polarSSL 分支）；`pair_ap` 实现 HomeKit/Fruit 配对；**无 FairPlay 代码**（靠 et/feature 协商让 iPhone 走非 FairPlay 路径）。
- **架构**：`rtsp.c`→`rtp.c`→`player.c`（抖动缓冲/解码/AES）→`audio*.c` 后端（alsa/pa/pw/pipe/coreaudio/sndio/stdout/ao/dummy）；AP2 专用 `ap2_buffered_audio_processor.c`、`ap2_event_receiver.c`、`ptp-utilities.c`、`pair_ap/`。
- **元数据/遥控**：最全（artist/title/album/artwork）；出口 MQTT、MPRIS、native D-Bus、Unix pipe、UDP 组播；`dacp.c` 支持遥控（play/pause/next/volume）。
- **多设备**：✅ 与其它 AP2 设备同步；依赖 **nqptp**（独占 UDP 319/320），多实例见 `ADVANCED TOPICS/RunningMultipleInstances.md`。
- **局限**：96/192 kHz 与 Atmos 不支持；Windows iTunes 的 AP2 不支持；macOS <10.15 不支持；无镜像；AP2 必须部署 nqptp。

### 3.2 `FDH2/UxPlay`（镜像 + AP2 音频，功能最全）

- **许可/版本**：GPL-3.0；v1.74 "Experimental"（2026-06），2026-11-17 仍活跃。
- **能力**：AP2 音频 ✅（audio-only 模式；Apple Music ALAC 无损；封面/文字元数据）；AP1/legacy 镜像 ✅（iOS/iPadOS/macOS 屏幕 + 音频）；**AP2 多房间音频 not supported**（README#L107）；HLS/YouTube 部分支持；`-mp4` 录制。
- **关键事实**：README#L230 原话 *"UxPlay supports Apple's AirPlay2 protocol using "Legacy Protocol", but some features are missing… While there is no guarantee that future iOS releases will keep supporting "Legacy Protocol", iOS 17 continues support."*（A）。
- **端口**：默认动态分配；`-p` 无参→legacy 三元组 «UDP 6000:6001:7011 / TCP 7000:7001:7100»（`uxplay.cpp:1142`）；`-p n`→n/n+1/n+2。
- **加密**：镜像 `mirror_buffer_init_aes` 以 SHA-1 派生 `AirPlayStreamKey%llu`/`AirPlayStreamIV%llu` + AES-128-**CTR**（`lib/mirror_buffer.c:41-58`）；FairPlay 静态 FPLY `reply_message`（署名 Juho Vähä-Herttua/Omar Roth）+ `fairplay_v2/`；配对 Curve25519 ECDH + pair-verify AES。
- **架构**：`uxplay.cpp`、`lib/{raop.c,raop_ntp.c,raop_buffer.c,mirror_buffer.c,airplay_video.c,httpd.c,dnssd.c,pairing.c,fairplay_playfair.c}`、`renderers/`。
- **局限**：GStreamer 依赖重；AP2 仅 legacy 语义；无多房间；GPL-3.0。

### 3.3 `FD-/RPiPlay`（legacy 镜像，树莓派专用）

- GPL-3.0，最后 push 2023-04-14（事实停更）；AP1/legacy 镜像 ✅（OpenMAX IL GPU 解码 H.264，FDK-AAC 音频）。
- README#L133 说明 `lib/` 镜像代码来自 dsafa22（LGPLv2.1+）；README#L212 原话 *"all available third-party AirPlay mirroring receivers (servers) are using this legacy protocol… it can be expected to be removed entirely in the future"*（A）。
- TXT：`ft=0x5A7FFEE6`、`features=(0x1E<<32) | 0x5A7FFFF7`（`dnssdint.h`、`raop_handlers.h:54`）；端口动态：`raop_start(&raop,&port)`，mDNS 注册 `port` / `port+1`。
- 局限：树莓派 + 已废弃 OpenMAX；停更；无 AP2。

### 3.4 `air-display/apsdk-public`（自称「complete AirPlay server」）

- C++，GPL-2.0（A）；feature set = **`0x527FFFF7`（legacy 镜像，无 AP2）**（`src/ap_config.cpp:84`）。
- **致命点**：`third-party/fairplay` 是私有子模块（`github.com/air-display/fairplay`），README 明说不做 submodule update 时「apsdk will use empty implementation」→ **开源版无法完成 FairPlay 握手**（A）。
- 架构：`src/{aps.cpp,ap_server.cpp,ap_config.cpp,crypto,mdns,network,service}` + `include/` SDK 头 + `platforms/{android/apple}`；2024-07 后未更新。

### 3.5 `xenos1337/AirPlayServer`（Windows 镜像，本机 `downloads` 即其 release）

- MIT；C 核心 + .NET 10 WPF GUI；2026-11-10 活跃。血统：`fingergit/airplay2-win` → 迁移 `KqSMea8/AirplayServer` + `jevinskie/mDNSResponder`，参考 `juhovh/shairplay`（README，A）。
- 能力：iOS/macOS → Windows 镜像 + 音频；30/60 FPS、YUV→RGB、frame pacing、mDNS 自动广播；**仅 legacy**，无 AP2。
- 信令（`docs/how-it-works.md`）：`CAirServer::start()` → `fgServerStart(name, airplay port 5001, mirror port 7001)`；mDNS `_airplay._tcp` 指向 7001；HTTP `/pair-setup` `/pair-verify` `/server-info` `/play`（A）。
- **本机二进制证据**（`downloads/AirPlayServer/extracted/`，B 级）：版本 1.3.1（`AirPlayServer.deps.json:9`）；`airplay2dll.dll` 含端点 `/info /pair-setup /pair-verify /fp-setup /pair-pin-start /pair-setup-pin /feedback /play /playback-info /server-info /setProperty /rate /reverse`、SETUP plist 键 `streams/eiv/ekey/streamConnectionID/audioFormat/type/timingPort/dataPort/eventPort/controlPort`、内嵌 `/info` bplist（features=`0x5A7FFEE6`、model=`AppleTV6,2`、pk 32B）；内嵌 **PlayFair = GPL-3.0**（与 MIT 不兼容，只能参考协议形状）；FFmpeg 8.1.2 为 LGPL 且禁 GPL 组件（详见 [`30-local-evidence.md`](drafts/30-local-evidence.md) §3、[`06-sources.md`](06-sources.md)）。

### 3.6 `KqSMea8/AirplayServer`（Android 镜像，dsafa22 血统）

- C（NDK 99%），**无顶层 LICENSE**（仅有 fdk-aac/playfair/mDNSResponder 第三方许可文件）→ 默认不可再分发（A/B）。
- 能力：mDNS 发布、握手、接收镜像数据、MediaCodec 硬解、音频 fdk-aac 解码 + AudioTrack；实为 legacy 镜像协议；停更 2023-04。
- `dsafa22/AirplayServer` 仓库已 404，其代码存于三处：RPiPlay `lib/`（LGPLv2.1+ 部分）、KqSMea8（Android）、fingergit→xenos1337（Windows）。

### 3.7 `openairplay/airplay2-receiver`（Python AP2 音频，FairPlay v3 唯一 Python 实现）

- **无 LICENSE 文件**（API license=null）→ 只能读、不可再分发（A）。
- 能力：HomeKit **transient pairing**（SRP/Curve25519/ChaCha20-Poly1305，feature bit 48）、non-transient pairing、HomeKit managed/active flags、设备名持久化（`-m`）、**FairPlay v3 认证 + AES key 解密**（自述 first and only Python implementation，credit @systemcrash）、realtime+buffered 流、ALAC/AAC/OPUS/PCM、输出延迟补偿、`ANNOUNCE`+RSA AES（iTunes/Windows unbuffered）、Spotify(AP2)、RTCP、RFC2198 冗余（bit 61）、`streamConnections`（bit 59）。
- **未实现**：FairPlay v2、PTP/NTP 精确同步；**不可能实现**：MFi（需硬件）。
- 端口 7000（`ap2-receiver.py` L1199/L1463）；依赖 Python3 + `zeroconf==0.38.3`、`srptools`、`cryptography`、`av==8.1.0` 等。

### 3.8 `SteeBono/airplayreceiver`（C#/.NET，名义 AP2）

- MIT，246★，2023-02 后未更新；TXT 宣告 `features=0x5A7FFFF7,0x1E`、`et=0,3,5`、`md=0,1,2`（AP2 位图）。
- **核实结论**：源码中**没有** SRP-6a / ChaCha20-Poly1305 / HomeKit pair-setup / PTP；`AirPlay/Crypto/` 只有 `HandGarble.cs`(FairPlay)、`ModifiedMD5.cs`、`OmgHax*.cs`、`SapHash.cs`；配对用 `org.whispersystems.curve25519` + pair-verify AES（`AirTunesListener.cs:169`）→ **实为 airplay1/IOS9 风格握手，只是宣告了 AP2 feature 位**（A 级源码；「名义 AP2」判断 B）。
- 端口 `_airTunesPort=5000`、`_airPlayPort=7000`；需先编译 fdk-aac + alac C++ 库。

### 3.9 `openairplay/goplay2`（Go，最干净的 AP2 音频实现）

- Apache-2.0，424★，2023-04-21 后停更。
- 能力：AP2 音频 ✅（buffered AAC 44100 Apple Music；play/pause/stop/seek；HomeKit 配对；与 HomePod mini 同步；**PTP**；RPi1 可跑；音量；PulseAudio sink）；不支持 Windows/track information/screen/AirPlay1/NTP。
- 架构：`main.go`（port 7000 @L59、`ptp.NewVirtualClock` @L65）、`rtsp/`、`homekit/`（SRP-6a）、`ptp/`（`github.com/albanseurat/go-ptp`）、`codec/`（fdk-aac 绑定）。
- 多房间精度作者自述 ~1ms（C，未第三方实测）。

### 3.10 `metaneutrons/shairplay-rust`（Rust，AP1+AP2 库，最活跃）

- LGPL-3.0-or-later（`Cargo.toml`）；v0.13.0，crates.io 名 `shairplay`；2026-11-04 push。
- AP1 ✅：ALAC/L16、可选 AES、DACP、元数据（artwork/progress/track info）、默认 `cn=0,1`/`et=0`、RTSP 5000、HTTP Digest。AP2 ✅：buffered AAC type 103 / realtime ALAC type 96、SRP-6a、ChaCha20-Poly1305、FairPlay、PTP、5.1/7.1 AAC→立体声 ITU-R BS.775 mixdown、rubato 重采样、`et=0,3,5`。
- 视频 **WIP**（feature `video` 隐含 ap2+fairplay）：用 legacy feature set `0x527FFEE6` 收 iOS18+ 镜像；video 开启时关闭 AP2 buffered audio；MFi（et=4）未实现。
- **FairPlay 溯源警告**：`docs/fairplay-provenance.md` 说明早期移植自 GPL-3.0 库、现重写但非 clean-room；feature 默认开，可 `--no-default-features` 关闭（A）。
- 端口 AP1 5000 / AP2 7000 组；PTP 319/320；AP2 下 iPhone 不回控的限制见 `AP2-STATUS.md`（见 02 章 §8）。

### 3.11 `r4v3n6101/rairplay`（Rust AP2 库）

- GPL-3.0，2026-07-20 push；库而非成品：RTSP 会话、音频/视频流、**FairPlay v3**（`build.rs` 用 cc 编译 bundle 的 shairplay C 源码，`FAIREPLAY3_SRC` 可覆盖）、legacy + HomeKit pairing、可插拔后端、IPv4/IPv6 双栈。成熟度/文档低（C/D）。

### 3.12 `juhovh/shairplay` / `abrasive/shairport`

- `juhovh/shairplay`：C，混合许可（`src/lib/*` LGPLv2.1+、alac=MIT、crypto=New BSD、apps/bindings=MIT）；**"Currently only AirPort Express emulation is supported"** = 经典 AP1 音频（ALAC/AAC/PCM，et=0/1/3/5）；可选 `--with-playfair`（playfair=GPLv3）实验性 FairPlay，默认 dummy；`-o server_port` 默认 5000；2022-10 停更。
- `abrasive/shairport`：原版 ShairPort，GPL-3.0，README 自述 "no longer maintained"。

### 3.13 `ShairportQt` / `Shairport4w`

- 均 GPL-3.0，**仅 AP1 音频**（README+源码双查无 `airplay2` 命中，B）；Qt6/CMake，Windows 不再依赖 Apple Bonjour；4w 已被 Qt 版取代（README 自述 outdated）。

### 3.14 `philippe44/AirConnect` + `libraop`（**桥接架构样板，与 MiAirPlay 同构**）

- MIT（`LICENSE` 原文「This is under MIT license」，A）；4.2k★；2026-11-08 活跃；子模块 `common/libraop` → `philippe44/libraop`（MIT）。
- 定位：**不是普通接收端**——AirPlay 客户端 → AirConnect 接收（RAOP）→ 解码 ALAC → 转 mp3/aac/flac 或原样送 UPnP/Chromecast。这就是「接收端 + 协议转换 + 输出端」三段式。
- 已核实链接方式：`aircast/Makefile:69`、`airupnp/Makefile:64` 均链接 `$(COMMON)/libraop/.../libraop.a`（A）。
- 核心：`common/libraop/src/{raop_server.c,raop_streamer.c,raop_client.c,rtsp_client.c,aes.c,alac.c}`（`raop_server.c:132` 直接 `listen()` RTSP）；输出 `aircast/src/*`（Chromecast）与 `airupnp/src/*`（UPnP）。
- **本机 `downloads/libraop/` 即该 MIT 源码**，含 `src/raop_server.c`、`cliraop.vcxproj` → 可直接作 AP1 接收端参考/嵌入（A，本地文件核对；协议细节见 02 章与 [`30-local-evidence.md`](drafts/30-local-evidence.md) §2）。

### 3.15 其他项目与相邻案例

| 项目 | 事实 | 置信度 |
| --- | --- | --- |
| [openairplay/AirPlayAuth](https://github.com/openairplay/AirPlayAuth) | Java/MIT，2017；Apple TV `Device verification` 认证辅助库，非接收端 | B |
| [rosienosiesie/FusionPlay-Android](https://github.com/rosienosiesie/FusionPlay-Android) | Flutter+Kotlin+Rust；`src/AirPlayReceiver.Core`、`src/FusionPlay.MiPlaySdk`、`vendor/shairplay` 0.7.0（LGPL-3.0-or-later，个别 GPL 文件）；整体 **AGPL-3.0-only**；Android 5+；**与 MiAirPlay 最接近的现成落地案例** | A（仓库结构）；AP2 能力 D |
| [jqssun/android-airplay-server](https://github.com/jqssun/android-airplay-server) | Kotlin GPL-3.0，1078★，自述 Android 首个开源 AP 镜像接收端；未深读 | C |
| [xfirefly/Airplay-SDK](https://github.com/xfirefly/Airplay-SDK) | 4021★，商业 SDK（卖源码），非开源协议实现 | C |
| [amitv87/PiP](https://github.com/amitv87/PiP) | C MIT，863★，macOS PiP + AirPlay 接收（UxPlay 分支） | C |
| [nicokaiser/rpi-audio-receiver](https://github.com/nicokaiser/rpi-audio-receiver) | Shell 1649★，一键装 shairport-sync(AP2)/Snapcast，部署参考 | C |

---

## 4. 发送端总表

| 项目 | 语言 | License | AP1 音频 | AP2 音频 | 镜像 | URL/HLS | 同步 | 维护 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| [akustikrausch/airplay2-sender-cpp](https://github.com/akustikrausch/airplay2-sender-cpp) | C++20 | Apache-2.0 | ✅（plain RTSP 模式） | ✅ realtime(ALAC) | ❌ | ❌ | NTP | 2026 新项目 |
| [postlund/pyatv](https://github.com/postlund/pyatv) | Python | MIT | ✅（L16/ALAC） | ✅ realtime(raw PCM) | ❌ | ✅ `/play` | NTP | 活跃 |
| [owntone/owntone-server](https://github.com/owntone/owntone-server) | C | GPL-2.0 | ✅ `raop.c` | ✅ `airplay.c` | ❌ | ❌（仅音频输出） | NTP+PTP | 活跃（29.3） |
| [philippe44/RAOP-Player](https://github.com/philippe44/RAOP-Player) / [libraop](https://github.com/philippe44/libraop) | C | MIT | ✅（ALAC/L16 + AES） | ❌ | ❌ | ❌ | NTP | 缓慢 |
| [cidermill-airplay](https://gitlab.com/timrs2998/cidermill-airplay) | Rust sans-io | GPL-3.0-or-later | ✅ et=0/1 | ✅ realtime+buffered | ✅(feature) | ✅ `/play,/rate,/scrub` | NTP/PTP | 0.1.5 早期 |
| [openairplay/ap2-sender](https://github.com/openairplay/ap2-sender) | Objective-C | **无 License** | ❌ | ⚠️ 仅配对+`/play` | ❌ | ⚠️ URL | NTP | 2020 停更 |
| [taiyangc/node_airtunes](https://github.com/taiyangc/node_airtunes) | JS | BSD | ✅ | ❌ | ❌ | ❌ | NTP | 2012 |
| [bertrandda/node-airtunes2](https://github.com/bertrandda/node-airtunes2) | JS | AGPL-3.0 | ✅ | ⚠️ 配对/auth 有，音频待核 | ❌ | ❌ | NTP | 维护中 |
| [lox-audioserver/node-airplay-sender](https://github.com/lox-audioserver/node-airplay-sender) | TypeScript | AGPL-3.0 | ✅ | ⚠️ "best-effort" | ❌ | ❌ | NTP | 活跃 |
| [LinusU/rust-raop-player](https://github.com/LinusU/rust-raop-player) | Rust | **未知（无 LICENSE）** | ✅ | ❌ | ❌ | ❌ | NTP | 低 |
| [Bananz0/WinStream](https://github.com/Bananz0/WinStream) | C#/.NET8 | 待核 | ✅ | ⚠️ 实验 gate | ❌ | ❌ | NTP | 活跃 |
| [chevil/raop2_play](https://github.com/chevil/raop2_play) | C | 待核 | ✅ | ❌ | ❌ | ❌ | NTP | 历史 |
| [nstehr/bobcaygeon](https://github.com/nstehr/bobcaygeon) | Go | 待核 | ✅（库） | ❌ | ❌ | ❌ | NTP | 低 |
| [openairplay/AirplayMirroringGo](https://github.com/openairplay/AirplayMirroringGo) | Go | 待核 | ❌ | ❌ | ✅（client） | ❌ | NTP | 低 |

> 被排除（角色相反，仅作协议对照）：`philippe44/AirConnect`（接收侧桥接）、`metaneutrons/shairplay-rust`（接收端库）、`st3fan/openairplay1`（AP1 接收端）、`SteeBono/airplayreceiver`（接收端）、`nodetunes`/`nodetunes2`（AirTunes v2 server）。

---

## 5. 发送端逐项目要点

### 5.1 `akustikrausch/airplay2-sender-cpp`（C++20，AP2 realtime 首选参考）

- Apache-2.0，76★，2026-06 创建、2026-09 仍在推送；依赖 Mbed TLS 3.6 + orlp/ed25519；作者用于生产播放器 FXChainPlayer（A）。
- 覆盖：AP2 realtime 音频，**强制 ALAC**（`audioFormat 0x40000`、`ct 2`、`type 0x60`、未压缩 ALAC 帧位布局，见 02 章 §7）；另有 `--ap1` 模式走明文 RTSP；不声称镜像/HLS。
- 加密：pair-verify 成功后**所有 RTSP 走 ChaCha20-Poly1305**，帧 `[2B LE len][cipher][16B tag]`，chunk ≤1024，AAD=长度前缀，nonce=`[4×0x00][8B LE counter]`，收发各一套 key/counter；音频 key = pairing shared secret 前 32B（transient 64B 截断），**明文放进 stream SETUP plist 的 `shk`**（A）。
- 同步 `timingProtocol: NTP`；事件通道解密 `POST /command`(updateInfo) 并回极简 200，兼作 keep-alive；`setNowPlaying()`/`sendMetadata_()`（`src/raop_sender.cpp:655/:669`）。
- 源码：`src/raop_sender.cpp`（2156 行；`beginAuthChain:1207`、`onPairingResponse:1268`、`afterAuthOk:1400`、`sendSetup:1096`、`sendRecord:1104`、`startStreaming:1120`、`onEventReadyRead:791`）、`src/airplay_crypto.cpp`（781 行，SRP/X25519/Ed25519/HKDF/TLV8/bplist）、`src/raop_loop.cpp`。
- **平台坑**：接收端会向发送端 timing/control 端口主动发无请求 UDP，Windows 防火墙默认丢弃 → 卡在 session SETUP；默认不校验接收端身份（`--strict` 才 fail-closed）。

### 5.2 `postlund/pyatv`（Python，MIT，AP1+AP2 双路径完整）

- MIT；AP1/RAOP ✅（L16/ALAC，本地解码 MP3/WAV/FLAC/OGG 后推流）；**AP2 realtime 自 0.13.0（2023-06-15）起支持**（`pyatv/CHANGES.md`）；AP2 URL 播放 `POST /play`（bplist）；无镜像/HLS 发送。文档 `supported_features.md` 仍写 "Only legacy pairing is supported for RAOP"，**属文档滞后**（A）。
- AP1 路径：`protocols/raop/protocols/airplayv1.py` pair_verify→`rtsp.announce()`(SDP)→`rtsp.setup(Transport=...;control_port;timing_port)`；`support/rtsp.py:112-115` 的 `POST /auth-setup` body=`b"\x01"`+Curve25519 公钥（et=4/MFi 路径）；无 AES 音频加密。
- AP2 路径：session SETUP（plist 含 `deviceID/sessionUUID/timingPort/timingProtocol "NTP"/isMultiSelectAirPlay/macAddress/model "iPhone14,3"/osName "iPhone OS"/sourceVersion "690.7.1"`）→ 读 `eventPort` → `setup_channel(EventChannel, verifier, ...)`（`EVENTS_SALT/EVENTS_READ_INFO/EVENTS_WRITE_INFO`，失败重试 5 次，注释为兼容 airplay2-receiver）→ stream SETUP `audioFormat 0x800`、`ct 1`（raw PCM）、`type 0x60`、`sr 44100`、`spf 352`、`latencyMin 11025`、`latencyMax 88200`、`shk = shared_secret[0:32]`。
- RTP 加密：`aad = rtp_header[4:12]`（Timestamp+SSRC，8B）；`packet = rtp_header + cipher.encrypt(audio, aad) + nonce[-8:]`（尾部 8B 截断 nonce）——与 02 章 §7 一致（A/B）。
- 同步：`timing.py` `ntp2ts`/`ts2ntp`/`ntp2ms`；`ControlClient` 处理 sync/retransmit。
- 元数据/控制：`set_volume`→`SET_PARAMETER volume`；`progress`/`set_metadata`/`set_artwork`→对应 `SET_PARAMETER`；AP2 用 `rtsp.feedback()` 心跳 + `/play`。
- 可复用性最高（MIT、代码短、两路径同抽象、golden vectors 被 cidermill 引用）；缺点：Python GIL/实时性弱、AP2 音频官方定位 "basic support"。

### 5.3 `owntone/owntone-server`（C，GPL-2.0，生产级双路输出）

- GPL-2.0，29.3；同时实现 AP1（`src/outputs/raop.c`，4792 行）与 AP2（`src/outputs/airplay.c`，4954 行、`airplay_events.c` 664 行、`rtp_common.c` 441 行）；对支持 AP2 的设备默认仍走 RAOP，`withraop_disable=true` 才强制 AP2（issue #1882）。
- 加密：`pair_ap` 做 HAP pair-setup/pair-verify（`airplay.c:59`）；transient key_len=64B，**音频只用前 32B**（`airplay.c:96-98` `AIRPLAY_AUDIO_KEY_LEN 32`）；AP1 对声明 et=4 的 AP2 设备要求 ANNOUNCE 前完成 `auth-setup`，否则 403（`raop.c:3758` 注释）。
- 同步：NTP 或 **PTP**（`ptpd.h`、`use_ptp`、`{41,"SupportsPTP"}`、`payload_make_setup_session_ptp:3239` 含 `timingpeerinfo ID/ClockID`、注释 "If set to None then an ATV4 will not respond to stream SETUP request"）。
- 事件/元数据：`SET_PARAMETER`（volume/progress）、`application/x-dmap-tagged`、`image/*`、MRP `POST /command`（`updateMRNowPlayingInfo/PlaybackState/SupportedCommands/NowPlayingClient`、`DEVICE_INFO`）；event channel 枚举 `PLAY/PAUSE/NEXT/PREV/TOGGLE/VOLUME`（`airplay_events.c:45-53`）。
- **AP2 命令序列（`airplay.c:4166-4234`，A）**：`GET /info` → `auth-setup`(可选) → `SETUP(session)` → **`RECORD`** → `SETPEERS` → `SETUP(stream)` → `SET_PARAMETER(volume)` → 推流 + `POST /feedback` + event channel → `FLUSH`/`TEARDOWN`。
- 可复用性：中（GPL 传染 + 与 player/master_session 深度耦合）；**适合当「协议权威参考 + 抓包对照」**，工程成熟度最高。

### 5.4 `philippe44/RAOP-Player` / `libraop`（C，MIT，AP1 可嵌入库 + 本机一手证据）

- MIT（本机 `downloads/libraop/LICENSE.txt` 明示）；Windows/OSX/Linux x86/ARM；依赖 alac + Curve25519。
- AP1 音频（ALAC 或 L16 PCM）；CLI `raop_play` 支持 `-e` 加密、`-s` AppleTV secret、`-r` 交互配对、`-ntp` 写 NTP 文件、`-l` 延迟帧、`-v` 音量。
- 加密：`raop_client.c:286-311` `RSA_public_encrypt(..., RSA_PKCS1_OAEP_PADDING)` 加密 16B AES key；`raopcl_set_sdp():841-906` 写 `a=rsaaeskey:`/`a=aesiv:`（base64 去 `=`）；音频 `AES-128-CBC`；`rtsp_client.c:379-498` 实现 `/pair-verify`（X25519+Ed25519+SHA512+AES-CTR）；`:501-533` `/auth-setup`（body `0x01` + Curve25519 公钥）；`pairing.cpp` 实现 `/pair-pin-start`、`/pair-setup-pin`（SRP）；`doc/auth_protocol.html` 用 Perl 参考实现完整描述 PIN 流程（A）。
- 同步：`raop_client.c:1230-1272` sync 包 PT=84、`seq` 强制 7、`rtp_timestamp=head_ts`、`latency=head_ts-latency_frames`，每秒发到 control 端口；`_rtp_timing_thread():1275-1359` 监听 timing 端口，对接收端 NTP 请求回 PT=83，`ref=req.send_time`；`raopcl_latency()` = `latency_frames + RAOP_LATENCY_MIN`（默认 352 + 11025）。
- 元数据/控制：`raopcl_set_volume():756-770`（-30..0 dBFS，-144 静音）、`set_progress():787-801`、`set_artwork():821-826`（image + `RTP-Info: rtptime`）、`set_daap():829-838`；`rtsp_client.c:314-370` 手工构造 DMAP `mlit`/`mikd`。
- 同库含接收端 `src/raop_server.c:452`（`Public: ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER`）与 `raop_streamer.c`；**不含 AP2**。

### 5.5 `cidermill-airplay`（Rust sans-io，AP2 全控制面）

- GitLab 托管，crates.io 0.1.5（2026-11-03），GPL-3.0-or-later，24K SLoC，另有 PyPI Python 绑定。
- 覆盖（README）：HAP pairing（PIN/transient/pair-verify）+ 加密 control/event channel；URL playback `/play /rate /scrub /playback-info`；realtime（ALAC、LPCM）与 buffered（PTP）；multi-room 时间线；NTP/PTP；now-playing metadata/artwork/progress/`/command`；MediaRemote data channel；screen mirroring（feature `mirror`）；AP1 et=0 明文、et=1（`raop-rsa`）RSA-OAEP SHA-1 + AES-CBC。
- **限制**：Apple 设备的 URL 视频/buffered audio/mirroring 需要 FairPlay sender auth，本项目未实现；"An Apple TV refuses pair-setup on the AirPlay port, so its credential comes from Companion pairing"；realtime 音频在 ATV/HomePod 可播。
- 可复用性：中（GPL + 0.1.x 早期），但**是 Rust 生态唯一覆盖 AP2 sender 全控制面的 sans-io 实现**。

### 5.6 `openairplay/ap2-sender`（Objective-C，协议样本，无许可证）

- 39★，2020-08 创建、2020-09 停更，`license=null`（不可复用代码）。能力：AP2 PIN pair-setup + pair-verify + 加密 RTSP + SETUP session + `POST /play`（URL 播放）；**未找到 realtime RTP 音频**。
- 一手抓包 `pairing.txt`：`POST /pair-pin-start`（`User-Agent: AirPlay/381.13`、`X-Apple-HKP: 3`）→ `POST /pair-setup`（TLV8 `06 01 01 00 01 01`=state=1/method=1）→ 响应 `06 01 02 02 10 <salt16> ...`（SRP M2）→ `/pair-verify`。
- 源码 `AirPlaySenderConnection.m`（1150 行）：`pairSetup_m2_m3:613`、`pairSetup_m4_m5:655`、`pairVerify_m1:837`、`pairVerify_m2:938`、`pairingDidFinish:407`→`POST /play:408`、SETUP 会话 `:433`；加密帧 `N:n_bytes:tag`（`:315`）。

### 5.7 Node.js 系

- `taiyangc/node_airtunes`（BSD，2012）：AP1 only；`lib/rtsp.js` 状态机（OPTIONS=0…TEARDOWN=6）、音量衰减 `(-30.0)*(100-volume)/100`、`parsePorts`、md5 digest、`alac/`。
- `bertrandda/node-airtunes2`（AGPL-3.0，v2.5.0）：fork 链 ciderapp→openairplay；`lib/rtsp.js:35-46` 状态含 `AUTH_SETUP=13`、`PAIR_PIN_SETUP_1..3=15..17`、`PAIR_SETUP_1..3=18..20`、`SETUP_AP2_1=23`、`SETUP_AP2_2=24`；`homekit/{tlv,encryption,credentials}`、`srp.js`；**AP2 是否真正发送加密 realtime RTP 未逐行证实**（B）。
- `@lox-audioserver/node-airplay-sender`（AGPL-3.0，TS）：node_airtunes2 重构；自述 "RAOP/AirPlay 1; AirPlay 2 control/auth, best-effort audio"；内置 ALAC 编码（16-bit LE stereo 44.1k）、metadata、无原生依赖。

### 5.8 其他

- `LinusU/rust-raop-player`：AP1，libraop 的 Rust 移植（`src/{raop_client,rtsp_client/,ntp,sync_controller,timing_controller,...}.rs`）；**无 LICENSE、Cargo.toml 无 license 字段 → 默认不可商用复用（D）**。
- `Bananz0/WinStream`：C#/.NET8 WinUI3，WASAPI loopback；README 声称 classic RAOP + 多房间 fan-out + 实验性 AP2 "gate"（未生产可用，C）。
- `chevil/raop2_play`（C）：libraop 前身，修正 timing 协议、发非加密帧兼容新版 AirPort Express（B）。
- `nstehr/bobcaygeon`（Go）：AP1/RAOP 库（`EstablishSession`、`EncodeDaap`、`AesDecrypter`），sender 能力不完整（B）。
- `openairplay/AirplayMirroringGo`：Go 的 AirPlay **镜像客户端**（sender 侧），非音频 sender（B/C）。

---

## 6. 横切对比

### 6.1 加密与配对能力矩阵（接收端）

| 项目 | 镜像 AES-128-CTR | AP1 FairPlay/AES | AP2 SRP-6a | AP2 ChaCha20-Poly1305 | AP2 FairPlay | PTP |
| --- | --- | --- | --- | --- | --- | --- |
| shairport-sync | — | AES-CBC（OpenSSL/mbedTLS） | ✅ `pair_ap` | ✅ libsodium | ❌（走 et=0 路径） | ✅（nqptp） |
| UxPlay | ✅ | ✅（playfair 静态 FPLY） | ✅ | ✅ | ✅（v1 + `fairplay_v2/`） | ❌（NTP） |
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
| AirConnect/libraop | ❌ | ✅（AES-128） | ❌ | ❌ | 🟡 | ❌ |

### 6.2 元数据 / 封面 / 进度 / 遥控（接收端）

| 项目 | 文字元数据 | 封面 art | 进度 | 遥控（DACP） | 出口 |
| --- | --- | --- | --- | --- | --- |
| shairport-sync | ✅ | ✅ | ✅ | ✅ | MQTT / D-Bus / MPRIS / pipe / UDP |
| UxPlay | ✅（audio 模式） | ✅（`-ca`） | 🟡 | 🟡 | 屏显/文件 |
| shairplay-rust | ✅ | ✅ | ✅ | ✅（AP1） | 库回调 |
| airplay2-receiver | 🟡（DMAP 解析） | 🟡 | ❌ | 🟡 | stdout |
| ShairportQt/4w | ✅（DMAP） | 🟡 | 🟡 | 🟡 | GUI |
| AirConnect | 🟡（仅 ICY/mp3-aac） | 🟡 | ❌ | ❌ | 转 UPnP/Chromecast |
| 其余镜像类 | ❌ | ❌ | ❌ | ❌ | — |

### 6.3 多设备 / 多房间要点

- **PTP 端口 319/320 被 nqptp 独占**，一台主机只能一个 nqptp 实例；shairport-sync 多实例共享同一个 nqptp（A）。
- **第三方 AP2 接收端无法反向控制 iPhone 播放**：MRP type 130 需 HomeKit seed；companion-link 需同 Apple ID；DACP 在 AP2 下 iPhone 不主动发 `Active-Remote`（`shairplay-rust/AP2-STATUS.md`，B；详见 02 章 §8）。
- AP2 的「多房间」= 同一 group（mDNS `gid/pgid/tsid` + PTP 对齐）；shairport-sync 已支持与其他 AP2 设备同步；goplay2 自述 ~1ms 级（C）。

### 6.4 端口 / 发现速查

| 实现 | `_raop._tcp` | `_airplay._tcp` | UDP |
| --- | --- | --- | --- |
| shairport-sync | 5000 | 7000（AP2） | 6001 起音频；319/320 PTP(nqptp) |
| UxPlay | 动态（`-p` 时 7000 组） | 动态 = raop_port | 动态（`-p` 时 6000/6001/7011） |
| RPiPlay | 临时 `port` | `port+1` | 动态 |
| xenos1337 | — | 7001 | 动态 |
| SteeBono | 5000 | 7000 | 动态 |
| airplay2-receiver | — | 7000 | 动态 |
| 通用 Apple 行为 | 49152 起或实现自选 | 7000 起 | 6000+ |

### 6.5 许可证矩阵（对桥接产品的实际含义）

| 许可 | 项目 | 闭源/商用 | 开源（GPL 兼容） |
| --- | --- | --- | --- |
| MIT | xenos1337、AirConnect、libraop、AirPlayAuth、pyatv | ✅ 可嵌入/参考 | ✅ |
| Apache-2.0 | goplay2、airplay2-sender-cpp | ✅（保留 NOTICE） | ✅ |
| LGPL-2.1+/3.0 | shairplay（lib）、shairplay-rust | 🟡 动态链接/独立进程 + 回馈库修改 | ✅ |
| GPL-2.0/3.0 | apsdk、UxPlay、RPiPlay、rairplay、ShairportQt/4w、abrasive/shairport、owntone、cidermill | ❌ 传染（除非整项目 GPL） | ✅ |
| AGPL-3.0 | FusionPlay-Android、node-airtunes2、lox | ❌（网络服务也触发） | 🟡（网络使用需开源） |
| 混合 | shairport-sync | 🟡 逐文件审计；主体 MIT 风格可参考，GPL 片段（nqptp 头文件）须替换 | 🟡 |
| 无 LICENSE | openairplay/airplay2-receiver、KqSMea8、ap2-sender、rust-raop-player、MiPlayForWindows | ❌ 不可再分发/嵌入，只能阅读 | ❌ |

---

## 7. 对 MiAirPlay / 双向桥接的选型建议

### 7.1 按目标能力推荐

| 目标 | 首选参考 | 理由 | 备选 |
| --- | --- | --- | --- |
| **AP2 音频接收（生产级）** | `shairport-sync` 5.6+ | 最成熟：buffered AAC/多声道/PTP 同步/元数据全出口/长期维护；audio backend 可替换成 MiPlay 输出 | `shairplay-rust`（Rust 整体可用，LGPL 注意） |
| **AP2 音频（轻量/教学）** | `goplay2`（Apache-2.0）+ `airplay2-receiver`（只读） | goplay2 结构最小、许可最好；airplay2-receiver 是 FairPlay v3/HomeKit pairing 最佳教学材料（无 LICENSE，**只能读不能抄**） | `shairplay-rust` |
| **AP1 音频** | `philippe44/libraop`（MIT，本机已有）或 `juhovh/shairplay`（LGPL） | libraop 给出 `raop_server.c`/`raop_streamer.c` 的 RTSP/RTP/AES/ALAC 最小闭环 | shairport-sync classic 模式 |
| **AirPlay 接收 → 非 AirPlay 输出（与 MiPlay 同构）** | `AirConnect` + `libraop`（MIT） | 已解决「接收端 + ALAC 解码 + 重编码 + 目标协议投递 + 元数据」分层，把 UPnP 输出层换成 MiPlay 输出层即可 | shairport-sync 的 pipe/backend（GPL 风险低但耦合高） |
| **AP2 发送（投给 ATV/HomePod）** | `pyatv`（协议参考）+ `airplay2-sender-cpp`（工程实现） | MIT 参考 + Apache-2.0 可嵌入；两派 RECORD 顺序都可用，按目标设备抓包定序 | `owntone/airplay.c`（权威对照，GPL） |
| **镜像（如未来要做）** | `UxPlay` / `RPiPlay` | 共享 dsafa22 legacy 实现，UxPlay 维护活跃 | apsdk（不可用）、xenos1337（Windows-only） |
| **Android 落地** | `FusionPlay-Android`（阅读分层，AGPL 不可闭源复用） | 现成 AirPlay+MiPlay+DLNA 同 App，可验证共存可行性 | KqSMea8（legacy，停更） |

### 7.2 建议实现骨架（与 AirConnect 同构）

```
[AirPlay 客户端 iPhone/Mac]
   │ mDNS: _raop._tcp / _airplay._tcp（TXT: ch/cn/et/md/sr/ss/vs/ft/features/pi/sf）
   ▼
[接收层]  RTSP 5000/7000（HTTP Digest / pair-setup / pair-verify）
   ├─ AP1: RTP 音频（ALAC/AAC/PCM，AES-128-CBC 可选）→ 抖动缓冲
   └─ AP2: 加密 RTSP（ChaCha20-Poly1305）→ buffered AAC / realtime ALAC → PTP 对齐
   ▼
[解码层]  ALAC/AAC(AAC-ELD) 解码 → PCM（16/24bit，44.1/48k，stereo/5.1→stereo mixdown）
   ▼
[元数据/控制层]  DMAP → now-playing/封面/进度；DACP → play/pause/next/volume
   ▼
[输出适配层]  MiPlay 协议（详见 04 章）投递 PCM + 状态回传
```

落地顺序建议：

1. **第一版只做 AP1 音频**：用 `libraop`（MIT）或 `juhovh/shairplay`（LGPL）拿到「iPhone 能发现、能出声」，先打通 MiPlay 输出链路，成本最低、许可最干净。
2. **第二版加 AP2 音频**：以 `shairport-sync` 的 `audio_pipe`/`audio_stdout` backend 或 `shairplay-rust` 为参考接 PTP；若选 shairport-sync 需接受其混合许可（逐文件审计）或整项目开源。
3. **元数据先行**：MiPlay 侧能承载的文本元数据有限（见 04 章 §7）；封面/歌词/进度的权威来源应放在 AirPlay 侧（`x-dmap-tagged`/`image/jpeg`/`text/parameters`/DACP），桥接器自行缓存与转发。
4. **镜像暂不纳入**：MiPlay 是音频投放场景；若未来做镜像，选 UxPlay 分支并接受 GPL-3.0。
5. **避免清单**：`apsdk-public`（FairPlay 私有，开源版不可用）、直接复用 `airplay2-receiver`/`KqSMea8` 代码（无许可证）、`SteeBono`（名义 AP2）、`Shairport4w`（停更）、`dsafa22`（已 404）。

---

## 8. 未解决问题（D / 待实测）

1. **AP2 真镜像**：所有开源实现均走 legacy 镜像；Apple 自 iOS 17 后是否在镜像中启用 AP2 信令（encrypted RTSP + buffered）**无公开资料**（D）。
2. **`SteeBono/airplayreceiver` 真实能力**：TXT 宣告 AP2 但无 SRP/ChaCha/PTP；iOS 16+ 实际能否连上未实测（D）。
3. **`rairplay` 的 AP2 完整度与视频能力**：文档/代码有限（D）。
4. **`FusionPlay-Android` 是否支持 AP2 音频**：README 未声明，`vendor/shairplay` 为 AP1 实现，需真机抓包（D）。
5. **`goplay2` 多房间精度**：作者自述 ~1ms，无第三方实测（C）。
6. **AP2 发送端 RECORD 顺序的接收端宽容度**：owntone（RECORD 在 stream SETUP 前）与 pyatv（后）都可用，但哪些接收端严格未知（C）。
7. **FairPlay sender（fp-setup/MFi-SAP）公开实现缺失**：Apple 设备 URL 视频/镜像仍无开源完整路径（B）。
8. **PTP 可复用库缺失**：只有 owntone 内置 ptpd 与 cidermill 协议层，独立 PTP 同步库未找到（C）。
9. **`abrasive/shairplay` 与 Fabian Lindfors 版本**：任务书引用的仓库不存在/404，历史版本溯源不清（D）。

---

## 9. 与其它章节的关系

- **协议线级细节**（TXT 键表、features 位、RTSP plist、RTP/RTCP 字节布局、加密算法参数、DACP 命令集、多设备 PTP）：[`02-airplay-protocol.md`](02-airplay-protocol.md)。
- **MiPlay 侧实现与 HyperOS 差异**：[`03-miplay-implementations.md`](03-miplay-implementations.md)。
- **MiPlay 协议线级**：[`04-miplay-protocol.md`](04-miplay-protocol.md)。
- **双向桥接的映射缺口与建议**：[`05-bridge-and-gaps.md`](05-bridge-and-gaps.md)。
- **完整来源账本与许可证冲突记录**：[`06-sources.md`](06-sources.md)；本机第三方源码逐条证据：[`30-local-evidence.md`](drafts/30-local-evidence.md)。
