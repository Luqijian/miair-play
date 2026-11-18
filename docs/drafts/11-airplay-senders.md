# 11 · AirPlay 1 / AirPlay 2 发送端（sender）开源实现调研

> **调研日期**：2026-11-18　**范围**：公开开源实现中扮演 AirPlay **发送端（client）** 的项目；重点 AP1/RAOP 音频、AP2 realtime/buffered 音频、URL/HLS 视频、镜像能力。
> **方法**：源码本地 clone 后逐行核对（pyatv master、owntone 29.3、libraop、node_airtunes、node-airtunes2、lox node-airplay-sender、airplay2-sender-cpp、ap2-sender、rust-raop-player、shairplay-rust、airplay2-receiver）+ 官方 README/文档/issue + 本仓库既有实现（`miaird/src/audio.rs`、`src/miair_play/audio/ap2_sender.py`）对照。
> **置信度**：**A**=源码或官方文档直证；**B**=≥2 个独立来源交叉一致；**C**=单源/推测；**D**=未知。
> **关联文档**：AP1 一手协议证据见 `docs/drafts/00-lead-ap1-notes.md`（openairplay airplay-spec）；AP2 协议证据见 `docs/drafts/00-lead-ap2-notes.md`（Emanuele Cozzi，B 级）；本地 RAOP 上游源码见 `downloads/libraop/`。

## 0. 关键结论

1. **真正把"AP2 realtime 音频"从配对做到 RTP 发送的开源发送端只有 4 个**：`akustikrausch/airplay2-sender-cpp`（C++/Apache-2.0）、`postlund/pyatv`（Python/MIT，0.13.0 起）、`owntone/owntone-server`（C/GPL-2.0）、`cidermill-airplay`（Rust sans-io/GPL-3.0-or-later）。其中只有 airplay2-sender-cpp 与 owntone 是"生产/可嵌入级"实现；openairplay/ap2-sender 只完成配对 + 加密 RTSP + `POST /play`，**没有 realtime RTP 音频发送路径**（A）。
2. **AP1 与 AP2 发送端的分水岭是控制面，不是编码**：AP1 用明文 RTSP(5000) + SDP，加密走 SDP 里的 `rsaaeskey`/`aesiv`（RSA-OAEP 交付 16B AES key）+ AES-128-CBC 音频包；AP2 先 HAP `pair-setup`/`pair-verify`，之后**整条 RTSP 与 RTP/事件通道都用 ChaCha20-Poly1305 加密**，音频 key 是 pairing shared secret 前 32B（transient 为 64B，截断）。见 §4.5（A）。
3. **同步机制**：AP1 sender 既是 RTP 时钟源（sync 包 PT=84，每秒一次，`seq` 强制 7），也是接收端 NTP timing 请求的应答方（PT=82 请求 / PT=83 应答，约每 3s）；AP2 在 session SETUP 里二选一 `timingProtocol: NTP | PTP`，PTP 需要 `timingPeerInfo(ID, ClockID)` 且 Apple TV 4 以上才支持（A/B，libraop 与 owntone 源码、lead AP1/AP2 笔记互证）。
4. **本次新增的一手证据补齐了"排序分歧"**：owntone 的 AP2 顺序是 `SETUP(session) → RECORD → SETPEERS → SETUP(stream)`（`src/outputs/airplay.c:4174-4177`），而 pyatv 是 `SETUP(session) → SETUP(stream) → RECORD`（`protocols/raop/protocols/airplayv2.py:51-156` + `stream_client.py:438`）。两派都在真机可用，说明接收端对 RECORD 位置宽容；**移植时应以目标接收端抓包为准**（A/B）。
5. **复用选型**：跨语言协议参考首选 **pyatv（MIT，代码最短、AP1+AP2 双路径完整）**；C++ 嵌入首选 **airplay2-sender-cpp（Apache-2.0，但 2026 新项目、需安全审阅）**；Rust sans-io 选 **cidermill-airplay（GPL-3.0-or-later，FairPlay sender auth 缺失）**；AP1 轻量嵌入选 **libraop/RAOP-Player（MIT）**。**GPL/AGPL 项目（owntone、cidermill、node-airtunes2、lox）不适合闭源桥接直接复用**（A）。
6. **本仓库既有实现属于"RAOP + 假 FairPlay"路线**：`miaird/src/audio.rs` 走 `OPTIONS → pair-verify×2 → /fp-setup×2 → ANNOUNCE → SETUP(ekey/eiv) → SETUP(streams) → RECORD`，UDP 7003 发 L16 RTP(0x56) + AES-128-CBC，**不是** HAP 加密的 AP2 realtime 路径；它证明了经典接收设备可接受该路线，但缺 ALAC、加密控制通道与事件通道（A，见 §3.11）。

## 1. 判定口径与术语

| 术语 | 含义 | 来源/置信度 |
|---|---|---|
| 发送端 sender | 主动向接收端（ATV/HomePod/第三方音箱）推送媒体、控制播放的 client 角色 | 定义，A |
| AP1 / RAOP | AirTunes 协议：RTSP（端口由 mDNS SRV 通告，Apple TV 常见 5000/TCP；协议文档默认 49152）+ RTP/UDP 音频 + SDP；ALAC/L16 | libraop、pyatv、lead AP1 笔记，A |
| AP2 / HAP | AirPlay 2：RTSP/HTTP(TCP 7000) + HAP pair-setup/pair-verify + 加密 RTSP + event channel + stream SETUP plist + ChaCha20-Poly1305 RTP | pyatv/owntone/lead AP2 笔记，A |
| `cn`（AP1 TXT） | 音频编码：0=PCM，1=ALAC，2=AAC，3=AAC-ELD | lead AP1 笔记，B |
| `et`（AP1 TXT） | 加密/认证类型：0=不加密，1=RSA(AirPort Express)，3=FairPlay，4=MFiSAP，5=FairPlay SAP v2.5 | lead AP1 笔记，B |
| `md`（AP1 TXT） | 元数据位：0=text，1=artwork，2=progress；bit50=bplist NowPlaying | lead AP1 笔记，B |
| stream `type`（AP2 SETUP） | 96=realtime 音频，103=buffered 音频，110=屏幕镜像，120=playback/relay，130=remote control | owntone `airplay.c:87,3152`、Cozzi 笔记，B |
| stream `ct`（AP2 SETUP） | 1=LPCM，2=ALAC，4=AAC，8=AAC-ELD，32=OPUS | Cozzi 笔记 + pyatv `airplayv2.py:112-156`，B |
| AP1 timing/sync PT | 82/83=timing req/reply（3s），84=sync（1s），85/86=retransmit req/reply，96=audio | lead AP1 笔记 + libraop `raop_streamer.c`，A/B |
| FairPlay | `POST /fp-setup` 的 Apple 私有认证（`Authentication_4` bit14）；AP2 的 URL 视频/镜像需要 FairPlay sender auth | Cozzi 笔记、cidermill README，B |
| MFi-SAP (et=4) | 配件侧 MFi 认证，`POST /auth-setup`；shairplay-rust 明确"未实现" | shairplay-rust AP2-STATUS.md，A |

能力列定义（本报告统一）：
- **AP1 音频**：能对接收端完成 RAOP 握手并推送音频 RTP。
- **AP2 音频**：能完成 HAP 配对 + 加密控制通道并推送 realtime（type 96）或 buffered（type 103）音频。
- **镜像**：能把本机屏幕编码后经 AirPlay 镜像协议推送（需要 FairPlay/HAP 之外的大量私有扩展）。
- **HLS/URL 视频**：能发 `POST /play` 让接收端自己拉 HLS/HTTP 媒体（不是 sender 编码视频）。

## 2. 项目总览

| 项目 | 语言 | License | AP1 音频 | AP2 音频 | 镜像 | URL/HLS 视频 | 同步 | 维护度 | 置信度 |
|---|---|---|---|---|---|---|---|---|---|
| [akustikrausch/airplay2-sender-cpp](https://github.com/akustikrausch/airplay2-sender-cpp) | C++20 | Apache-2.0 | ✅(plain RTSP 模式) | ✅ realtime(ALAC) | ❌ | ❌ | NTP | 2026 新项目，活跃 | A |
| [postlund/pyatv](https://github.com/postlund/pyatv) | Python | MIT | ✅ RAOP(L16/ALAC) | ✅ realtime(raw PCM) | ❌ | ✅ `/play` | NTP | 活跃 | A |
| [owntone/owntone-server](https://github.com/owntone/owntone-server) | C | GPL-2.0 | ✅ `src/outputs/raop.c` | ✅ `src/outputs/airplay.c` | ❌ | ❌(仅音频输出) | NTP+PTP | 活跃（29.3） | A |
| [philippe44/RAOP-Player](https://github.com/philippe44/RAOP-Player) / [libraop](https://github.com/philippe44/libraop) | C | MIT | ✅ ALAC/L16+AES | ❌ | ❌ | ❌ | NTP | 维护缓慢 | A |
| [cidermill-airplay](https://gitlab.com/timrs2998/cidermill-airplay) | Rust(sans-io)+Python 绑定 | GPL-3.0-or-later | ✅ et=0/et=1 | ✅ realtime+buffered | ✅(feature) | ✅ `/play,/rate,/scrub` | NTP/PTP | 0.1.5，早期 | A/B |
| [openairplay/ap2-sender](https://github.com/openairplay/ap2-sender) | Objective-C | 无 License | ❌ | ⚠️ 仅配对+`/play` | ❌ | ⚠️ URL 播放 | NTP | 2020 停更 | A |
| [taiyangc/node_airtunes](https://github.com/taiyangc/node_airtunes) | JS | BSD | ✅ | ❌ | ❌ | ❌ | NTP | 2012 老代码 | A |
| [bertrandda/node-airtunes2](https://github.com/bertrandda/node-airtunes2) | JS | AGPL-3.0 | ✅ | ⚠️ 配对/auth 有，音频待核 | ❌ | ❌ | NTP | 维护中 | A/B |
| [lox-audioserver/node-airplay-sender](https://github.com/lox-audioserver/node-airplay-sender) | TypeScript | AGPL-3.0 | ✅ | ⚠️ "best-effort" | ❌ | ❌ | NTP | 活跃 | A |
| [LinusU/rust-raop-player](https://github.com/LinusU/rust-raop-player) | Rust | **未知(无 LICENSE)** | ✅ | ❌ | ❌ | ❌ | NTP | 低 | A |
| [Bananz0/WinStream](https://github.com/Bananz0/WinStream) | C#/.NET 8 | 待核 | ✅ | ⚠️ 实验性 gate | ❌ | ❌ | NTP | 活跃 | B/C |
| [chevil/raop2_play](https://github.com/chevil/raop2_play) | C | 待核 | ✅ | ❌ | ❌ | ❌ | NTP | 历史项目 | B |
| [nstehr/bobcaygeon](https://github.com/nstehr/bobcaygeon) | Go | 待核 | ✅(库) | ❌ | ❌ | ❌ | NTP | 低 | B |
| [openairplay/AirplayMirroringGo](https://github.com/openairplay/AirplayMirroringGo) | Go | 待核 | ❌ | ❌ | ✅(client) | ❌ | NTP | 低 | B/C |

> 被排除（角色相反，仅作协议对照）：[philippe44/AirConnect](https://github.com/philippe44/AirConnect)（AirPlay→UPnP 桥接，接收侧）、[metaneutrons/shairplay-rust](https://github.com/metaneutrons/shairplay-rust)（AP2 接收端库）、[st3fan/openairplay1](https://github.com/st3fan/openairplay1)（AP1 接收端）、[SteeBono/airplayreceiver](https://github.com/SteeBono/airplayreceiver)（C# AP2 接收端）、`nodetunes`/`nodetunes2`（AirTunes v2 **server**，即接收端）。

## 3. 逐项目分析

### 3.1 akustikrausch/airplay2-sender-cpp（C++20，AP2 realtime 首选参考）

- **repo/license**：<https://github.com/akustikrausch/airplay2-sender-cpp>；Apache-2.0；76★；2026-06 创建、2026-09 仍在推送；依赖 Mbed TLS 3.6 + orlp/ed25519；作者用于 FXChainPlayer（A）。
- **覆盖能力**：AP2 realtime 音频，**强制 ALAC**（`audioFormat 0x40000`、`ct 2`、`type 0x60`、未压缩 ALAC 帧位布局）；另有 `--ap1` 模式走明文 RTSP；不声称镜像/HLS（A）。
- **加密实现**：`pair-verify` 成功后所有 RTSP 走 **ChaCha20-Poly1305**，帧格式 `[2B LE len][cipher][16B tag]`，chunk ≤1024，AAD=长度前缀，nonce=`[4×0x00][8B LE counter]`，收发各一套 key/counter；音频 key = pairing shared secret 前 32B（transient 的 64B 需截断），**明文放进 stream SETUP plist 的 `shk` 字段**（A）。
- **同步**：`timingProtocol: NTP`，sender 应答 timing 通道；未实现 PTP（A）。
- **元数据/控制事件**：连接控制面使用加密 event channel；解密接收端发来的 `POST /command`（`updateInfo`）并回极简 `200`，兼作 keep-alive；提供 `setNowPlaying()`/`sendMetadata_()`（`src/raop_sender.cpp:655/:669`）（A）。
- **关键源码路径**：`src/raop_sender.cpp`（2156 行；`start:437`、`beginAuthChain:1207`、`onPairingResponse:1268`、`afterAuthOk:1400`、`sendSetup:1096`、`sendRecord:1104`、`startStreaming:1120`、`onEventReadyRead:791`）、`src/airplay_crypto.cpp`（781 行，SRP/X25519/Ed25519/HKDF/TLV8/bplist）、`src/raop_loop.cpp`（521 行）、`example/airplay_send.cpp`、`test/core_tests.cpp`、`test/loop_tests.cpp`（A）。
- **可复用性**：高。Apache-2.0 + Qt-free 核心（`RaopLoop` 可脱离 Qt 宿主）+ 单测内置 fake receiver 覆盖 AP1/AP2 全握手；transport 部分注明是 pyatv MIT 代码的 C++ 移植，crypto 为 clean-room（A）。**风险**：单作者、2026 新项目；Windows/VM 上接收端会向 sender 的 timing/control 端口主动发 UDP，NAT/防火墙会卡在 session SETUP；默认不校验接收端身份（`--strict` 才 fail-closed）（A）。

### 3.2 postlund/pyatv（Python，MIT，AP1+AP2 双路径完整）

- **repo/license**：<https://github.com/postlund/pyatv>；MIT（`pyatv/LICENSE.md` 首行）；活跃（A）。
- **覆盖能力**：AP1/RAOP 音频（L16/ALAC，MP3/WAV/FLAC/OGG 本地解码后推流）；**AP2 realtime 音频自 0.13.0（2023-06-15，"Basic support for audio streaming using AirPlay 2"）起支持**（`pyatv/CHANGES.md`，A）；AP2 URL 播放（`POST /play` bplist）；无镜像/无 HLS 视频发送；文档 `docs/documentation/supported_features.md` 仍写 "Only legacy pairing is supported for RAOP"，**与 master 代码矛盾，属文档滞后**（A）。
- **加密实现（AP1）**：`protocols/raop/protocols/airplayv1.py`：`pair_verify(...).verify_credentials()` → `rtsp.announce()`（SDP）→ `rtsp.setup(headers={"Transport": ...;control_port;timing_port})`；音频包仅 `rtp_header + audio`；`support/rtsp.py:112-115` 的 `POST /auth-setup` body=`b"\x01"`+Curve25519 公钥（et=4/MFi 路径）；无 AES 音频加密实现（A）。
- **加密实现（AP2）**：`airplayv2.py:51` 先 `verify_connection()`（HAP pair-verify）→ session SETUP（plist 含 `deviceID/sessionUUID/timingPort/timingProtocol "NTP"/isMultiSelectAirPlay/macAddress/model "iPhone14,3"/osName "iPhone OS"/sourceVersion "690.7.1"`）→ 读 `eventPort` → `setup_channel(EventChannel, verifier, ...)`（`EVENTS_SALT/EVENTS_READ_INFO/EVENTS_WRITE_INFO`，失败重试 5 次，注释为兼容 airplay2-receiver）→ stream SETUP：`audioFormat 0x800`、`ct 1`（raw PCM）、`type 0x60`、`sr 44100`、`spf 352`、`latencyMin 11025`、`latencyMax 88200`、`shk = shared_secret[0:32]`、`streamConnectionID` → `Chacha20Cipher8byteNonce(shared_secret, shared_secret)`（A）。
- **RTP 加密细节**：`send_audio_packet()`（`airplayv2.py:183-208`）：`aad = rtp_header[4:12]`（即 Timestamp+SSRC，8B）；`packet = rtp_header + cipher.encrypt(audio, aad) + nonce[-8:]`（尾部 8B 截断 nonce）；与 lead AP2 笔记的 "AAD=Timestamp(4B)+SSRC(4B)、trailer=8B nonce+16B tag" 一致（A/B）。
- **同步**：NTP；`protocols/raop/timing.py`：`ntp2ts(ntp, rate) = int((ntp>>16)*rate)>>16`、`ts2ntp`、`ntp2ms`；`stream_client.py` 的 `ControlClient` 处理 sync/retransmit（A）。
- **元数据/控制**：`stream_client.py` `set_volume:370-372` → `SET_PARAMETER "volume"`；`send_audio:375`（`progress` → `SET_PARAMETER "progress"` :404；`set_metadata:410`；`set_artwork:423`）；AP2 走 `rtsp.feedback()` 周期心跳 + `/play` bplist（A）。
- **关键源码路径**：`pyatv/protocols/raop/protocols/{airplayv1.py(137 行),airplayv2.py(273 行)}`、`pyatv/protocols/raop/{stream_client.py(666 行),timing.py,packets.py}`、`pyatv/support/rtsp.py`（`info:101`、`auth_setup:112`、`announce:129`、`setup:170`、`record:178`、`flush:186`、`set_parameter:194`、`set_metadata:202`、`set_artwork:228`、`feedback:246`、`teardown:250`）、`pyatv/auth/{hap_pairing,hap_srp,hap_tlv8,hap_channel}.py`、`pyatv/protocols/airplay/{pairing.py,auth/hap.py,auth/hap_transient.py}`（A）。
- **可复用性**：**最高（作为协议参考）**：MIT、代码量小、AP1/AP2 两条 sender 路径都在同一 `StreamClient` 抽象下、有 golden vectors 被 cidermill 引用。缺点：Python 实时性弱（GIL/无时钟补偿）、AP2 音频官方定位 "basic support"，真机兼容性靠 5 次 retry（A/B）。

### 3.3 owntone/owntone-server（C，GPL-2.0，生产级双路输出）

- **repo/license**：<https://github.com/owntone/owntone-server>；GPL-2.0（`COPYING`）；版本 29.3（`configure.ac:4`）（A）。
- **覆盖能力**：**同时实现 AP1 与 AP2 音频输出**：`src/outputs/raop.c`（4792 行，AirPlay 1/RAOP）、`src/outputs/airplay.c`（4954 行，AirPlay 2）、`src/outputs/airplay_events.c`（664 行，事件通道）、`rtp_common.c`（441 行）；对支持 AP2 的设备默认仍走 RAOP，`withraop_disable=true` 才强制 AP2（issue #1882，A/B）；无镜像/HLS 视频输出（A）。
- **加密实现**：AP2 使用 `pair_ap` 库做 HAP `pair-setup/pair-verify`（`airplay.c:59` include `pair_ap/pair.h`）；transient 配对 key_len=64B，**音频只用前 32B**（`airplay.c:96-98` `AIRPLAY_AUDIO_KEY_LEN 32`）；加密 RTSP + event channel（`airplay_events.c`）；AP1 走 `raop.c`，对声明 et=4 的 AP2 设备要求在 ANNOUNCE 前完成 `auth-setup`，否则 403（`raop.c:3758` 注释，A）。
- **同步**：NTP 或 **PTP**。`include ptpd.h`（`airplay.c:55`）、`use_ptp`（:211/:233）、`features` 映射 `{41,"SupportsPTP"}`（:456）、`payload_make_setup_session_ptp`（:3239，`timingpeerinfo ID/ClockID` :3259-3261、`timingProtocol "PTP"` :3272，注释 "If set to None then an ATV4 will not respond to stream SETUP request"）、`ptpd_init`（:4878）、"AirPlay PTP daemon unavailable, only NTP will be available"（:4881）、日志 `ams->use_ptp ? "PTP" : "NTP"`（:2709）（A）。
- **元数据/控制事件**：`SET_PARAMETER text/parameters`（volume/progress）、`application/x-dmap-tagged`（DAAP 文本）、`image/*`（封面）、MRP `POST /command` bplist（`updateMRNowPlayingInfo`、`updateMRPlaybackState`、`updateMRSupportedCommands`、`DEVICE_INFO`、`updateMRNowPlayingClient`，`airplay.c:4227-4231`）；事件通道枚举 `PLAY/PAUSE/NEXT/PREV/TOGGLE/VOLUME`（`airplay_events.c:45-53`）（A）。
- **AP2 命令序列（airplay.c:4166-4234，A）**：`GET /info` → `auth-setup`(可选) → `SETUP(session)` → `RECORD` → `SETPEERS`(`/peer-list-changed`) → `SETUP(stream)` → `SET_PARAMETER(volume)` → 推流 + `POST /feedback` + event channel → `FLUSH`/`TEARDOWN`。**注意 RECORD 在 stream SETUP 之前**。
- **关键源码路径**：`src/outputs/airplay.c`（`payload_make_setup_session_ntp:3210`、`payload_make_setup_session_ptp:3239`、`payload_make_setup_stream:3132`、`response_handler_setup_session:3702`、`response_handler_setup_stream:3560`、`handle_timingpeerinfo:3759`、`airplay_events_listen:3751`）、`src/outputs/raop.c`、`src/outputs/airplay_events.c`、`docs/audio-outputs/airplay.md`（A）。
- **可复用性**：中。GPL-2.0 传染，且与 owntone 的 player/master_session 深度耦合；**适合作为"协议权威参考 + 抓包对照"**，不适合直接嵌入闭源桥接。工程成熟度最高（多房间、PTP、事件通道都真实可用）（A）。

### 3.4 philippe44/RAOP-Player 与 libraop（C，MIT，AP1 可嵌入库 + 本地一手证据）

- **repo/license**：<https://github.com/philippe44/RAOP-Player>、<https://github.com/philippe44/libraop>（镜像 NineoneSoftware/libraop）；**MIT**（本仓库 `downloads/libraop/LICENSE.txt` 明示 "(c) Philippe ... under MIT license"）；Windows/OSX/Linux x86/ARM；依赖 macosforge/alac + Curve25519，Windows 需 pthreads-win32（A）。
- **覆盖能力**：AP1 音频，ALAC 或 L16 PCM；CLI `raop_play <options> <server_ip> <filename>` 支持 `-e` 加密、`-s` AppleTV secret、`-r` 交互配对、`-ntp` 写 NTP 文件、`-l` 延迟帧、`-v` 音量（A）。
- **加密实现**：`src/raop_client.c:286-311` `rsa_encrypt()` 用 `RSA_public_encrypt(..., RSA_PKCS1_OAEP_PADDING)` 加密 16B AES key；`raopcl_set_sdp():841-906` 在 SDP 写 `a=rsaaeskey:`、`a=aesiv:`（base64 去掉 `=`）；音频包 `AES-128-CBC`（`src/raop_client.c:574-575`）；`src/rtsp_client.c:379-498` 实现 `POST /pair-verify`（X25519 + Ed25519 + SHA512 + AES-CTR，`Pair-Verify-AES-Key/IV`）；`:501-533` 实现 `POST /auth-setup`（body `0x01` + Curve25519 公钥）；`src/pairing.cpp:233/272/310/380` 实现 `POST /pair-pin-start` 与 `POST /pair-setup-pin`（SRP），`doc/auth_protocol.html` 用 Perl 参考实现完整描述 PIN 流程（A）。
- **同步**：`src/raop_client.c:1230-1272` `_raopcl_send_sync()`：sync 包 `type=0x54|0x80`(PT 84)、`seq` 强制 `7`、`rtp_timestamp=head_ts`、`rtp_timestamp_latency=head_ts-latency_frames`，每秒发到 control 端口；`_rtp_timing_thread():1275-1359` 监听 timing 端口，对接收端 NTP 请求回 `0x53|0x80`(PT 83)，`ref=req.send_time`；`raopcl_latency()` 返回 `latency_frames + RAOP_LATENCY_MIN`；源码注释称设备实际使用 "11025 + sync 包内 latency"（A）。
- **元数据/控制**：`raopcl_set_volume():756-770` → `SET_PARAMETER "volume: %f\r\n"`（-30..0 dBFS，-144 静音）；`set_progress():787-801` → `"progress: %u/%u/%u\r\n"`；`set_artwork():821-826`（image + `RTP-Info: rtptime`）；`set_daap():829-838`；`src/rtsp_client.c:314-370` 手工构造 `mlit`/`mikd` DMAP（`application/x-dmap-tagged`）（A）。
- **关键源码路径**：`src/raop_client.c`（`connect:963`、`set_sdp:841`、`send_sync:1230`、`timing_thread:1275`、`control_thread:1362`）、`src/rtsp_client.c`（`setup:237`、`record:268`、`set_parameter:292`、`pair_verify:379`、`auth_setup:501`、`flush:536`）、`src/pairing.cpp`、`doc/auth_protocol.html`（1022 行）；同库还含接收端 `src/raop_server.c:452`（`Public: ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER`）与 `src/raop_streamer.c`（A）。
- **可复用性**：中高。MIT、纯 C、含发送端+接收端，可直接做子进程或静态库；**缺点**：OpenSSL 1.x RSA API（OpenSSL 3 已弃用）、无 AP2、代码风格老式（A）。

### 3.5 cidermill-airplay（Rust sans-io + Python 绑定，AP2 协议核心）

- **repo/license**：<https://gitlab.com/timrs2998/cidermill-airplay>（非 GitHub）；crates.io `cidermill-airplay` 0.1.5（2026-11-03）；GPL-3.0-or-later；24K SLoC；PyPI 同名 Python 绑定（A）。
- **覆盖能力（sender 侧 README 覆盖表）**：HAP pairing（PIN/transient/pair-verify）+ 加密 control/event channel；URL playback `/play /rate /scrub /playback-info`；realtime audio（ALAC、LPCM）；buffered audio（PTP）；multi-room 时间线；NTP/PTP timing；now-playing metadata/artwork/progress/`/command`；MediaRemote data channel；screen mirroring（feature `mirror`）；AP1 音频 et=0 明文、et=1（AirPort Express 公钥）`raop-rsa`（RSA-OAEP SHA-1 + AES-CBC）（A）。
- **限制（重要）**：Apple 设备的 URL 视频/buffered audio/mirroring 需要 **FairPlay sender auth**，本项目未实现；"An Apple TV refuses pair-setup on the AirPlay port, so its credential comes from Companion pairing"；realtime 音频在 Apple TV/HomePod 上可播（README，A/B）。
- **加密实现**：SRP-6a/X25519/Ed25519 + ChaCha20-Poly1305 framing，sans-io（调用方负责 I/O）；feature flags `legacy`/`mirror`/`raop-rsa`/`test-server`（A）。
- **关键路径**：crate 根 `src/`（lib.rs 文档）；Python 绑定 API：`ap.Request("POST", path, ap.Protocol.RTSP, body)`、`request.set_header("X-Apple-HKP","3")`、`ap.HapCredentials.parse(...)`、`ap.PairVerify(credentials)`、`ap.Decoder()`（README/文档，B）。
- **可复用性**：中。GPL-3.0-or-later + 0.1.x 早期版本；但**是 Rust 生态唯一覆盖 AP2 sender 全控制面的 sans-io 实现**，适合嵌入（MIT/Apache 项目不可用，需评估 GPL 兼容性）（A）。

### 3.6 openairplay/ap2-sender（Objective-C，协议样本，无许可证）

- **repo/元数据**：<https://github.com/openairplay/ap2-sender>；39★；2020-08 创建、2020-09 停更；**license=null（无许可证，不可复用代码）**；README 仅致谢 airplay2-receiver、libssl、csrp、curve25519-donna、ed25519、chachapoly、rfc6234（A）。
- **能力**：AP2 PIN `pair-setup` + `pair-verify` + 加密 RTSP + SETUP session + `POST /play`（URL 播放）；**未找到 realtime RTP 音频发送实现**（A）。
- **一手抓包**：`pairing.txt` 记录真实握手：`POST /pair-pin-start`（`User-Agent: AirPlay/381.13`、`X-Apple-HKP: 3`）→ `POST /pair-setup`（TLV8 body `06 01 01 00 01 01`=state=1/method=1）→ 响应 `06 01 02 02 10 <salt16> ...`（SRP M2 salt+pubkey）→ `/pair-verify`（A）。
- **关键源码路径**：`ap2-sender/AirPlaySenderConnection.m`（1150 行；`pairSetupWithPin:538`、`pairSetup_m2_m3:613`、`pairSetup_m4_m5:655`、`pairVerify_m1:837`、`pairVerify_m2:938`、`pairingDidFinish:407`→`POST /play:408`、SETUP 会话请求 `:433`）；加密后帧格式 `"format N:n_bytes:tag"`（`:315`），解密后按 `"RTSP"` 前缀分流（`:338`）；`TLV8/`、`Discovery/AirPlayService.m`（A）。
- **可复用性**：低（无许可证）；仅作为**配对/加密 RTSP 的协议样本**（A）。

### 3.7 Node.js 系：node_airtunes / node-airtunes2 / lox node-airplay-sender

- **taiyangc/node_airtunes**（BSD；`Copyright (c) 2012 RadioLine SAS`）：AP1 only；`lib/rtsp.js` 状态机（`OPTIONS=0,ANNOUNCE=1,SETUP=2,RECORD=3,...,TEARDOWN=6`，:10-16）；音量衰减 `(-30.0)*(100-volume)/100`（:260-264）；`parsePorts` 解析 SETUP Transport 响应；含 md5 digest auth；`alac/` 编码（A）。**复用性**：BSD 宽松，但 2012 年代码、无 AP2（A）。
- **bertrandda/node-airtunes2**（AGPL-3.0，v2.5.0）：README 自称 "node.js implementation of AirTunes v2 (AirPlay 1) / AirPlay 2"；fork 链 ciderapp→openairplay；测试设备 Apple TV HD 5th gen / HomePod mini（tvOS 15.4.1，带/不带 passcode）；`lib/rtsp.js:35-46` 状态含 `AUTH_SETUP=13`、`PAIR_PIN_SETUP_1..3=15..17`、`PAIR_SETUP_1..3=18..20`、`SETUP_AP2_1=23`、`SETUP_AP2_2=24`；`homekit/{tlv,encryption,credentials}`、`srp.js`；`lib/device_airtunes.js` 为音频设备实现（A）。**AP2 是否真正发送加密 realtime RTP 未逐行证实**（B）。
- **@lox-audioserver/node-airplay-sender**（AGPL-3.0，TS）：node_airtunes2 重构，"owns the RTSP/UDP pipeline, ALAC encoding, and metadata handling with no native dependencies"；README 自述 "RAOP/AirPlay 1; AirPlay 2 control/auth, best-effort audio"；`start({airplay2, mode, forceAlac, inputCodec, volume, ...})`、`setMetadata/setArtwork/setProgress/setVolume/sendPcm/pipeStream`；Node 18+，PCM 16-bit LE stereo 44.1k（A）。
- **复用性**：AGPL 风险最高；若只需 AP1 且要宽松许可，选 node_airtunes（BSD）；若需被 Node 生态集成且可接受 AGPL，选 lox（TS 类型化、维护中）（A）。

### 3.8 LinusU/rust-raop-player（Rust，AP1，许可证未知）

- **repo**：<https://github.com/LinusU/rust-raop-player>；README："AirPlay player for the RAOP v2 protocol with synchronization. It's largely a port of philippe44/RAOP-Player."；测试 macOS x86_64 + Linux mipsel；`cargo install --force --git ...`；Cargo 名 `raop_play`，edition 2024（A）。
- **源码**：`src/{codec,crypto,frames,keepalive_controller,lib,main,meta_data,ntp,raop_client,raop_params,rtp,rtsp_client/,sample_rate,serialization,sync_controller,timing_controller,volume}.rs`；依赖 aes/cbc/ctr/alac-encoder/ed25519-dalek（A）。
- **可复用性**：中。Rust 无 async 生态负担的 AP1 实现，但与 libraop 同源、功能是其子集；**仓库无 LICENSE、Cargo.toml 无 license 字段 → 默认不可商用复用（D）**（A）。

### 3.9 Bananz0/WinStream（C#，Windows，AP1 音频）

- **repo**：<https://github.com/Bananz0/WinStream>；WinUI 3 / .NET 8 / MSIX；WASAPI loopback 采集；README 声称 classic RAOP（RTSP handshake、ALAC、AES、RTP、sync/timing、volume）、多房间 fan-out，以及实验性 AirPlay 2 "gate"（media path 未生产可用）。**证据为 README 级（B/C）**，本次未逐行读源码。
- **复用性**：中低（C# 侧 AP1 参考；AP2 部分不可用）。

### 3.10 其他语言与历史项目

- **chevil/raop2_play**（C）：<https://github.com/chevil/raop2_play>；libraop 的直接前身（libraop README 第 59 行致谢）；修正 timing protocol，发送**非加密**音频帧以兼容新版 AirPort Express（README，B）。
- **Go**：
  - `github.com/nstehr/bobcaygeon`（pkg.go.dev 有 `raop` 子包）：AP1/RAOP 库，含 `EstablishSession`、`EncodeDaap`（DAAP/mlit 元数据）、`AesDecrypter`（AES 解密 + ALAC）；偏服务器/工具链，sender 能力不完整（B）。
  - <https://github.com/openairplay/AirplayMirroringGo>：Go 的 AirPlay **镜像客户端**（sender 侧），约 39★、更新于约 2 年前；镜像协议依赖私有镜像通道，非音频 sender（B/C）。
- **被排除的接收端**：`nodetunes`/`nodetunes2`（"AirTunes v2 Server Implementation"，接收端）、`shairplay-rust`（AP2 接收端库，其 `AP2-STATUS.md` 对 sender 有对照价值：96=realtime、103=buffered、type 110 的 `streamConnectionID` 格式）、`openairplay1`、`SteeBono/airplayreceiver`（A/B）。

### 3.11 本仓库既有实现（本地对照，A）

- **文件**：`miaird/src/audio.rs`（Rust，module doc :3-4）+ `src/miair_play/audio/ap2_sender.py`（Python 参考）。
- **路径**：`OPTIONS → POST /pair-verify ×2 → POST /fp-setup ×2 → ANNOUNCE(SDP) → SETUP(ekey/eiv) → SETUP(streams) → RECORD`；音频走 UDP 7003（RTP payload 0x56，L16 4096B/帧，逐帧 AES-128-CBC），control 端口 7002；
- **关键常量**：`SAMPLES_PER_FRAME=1024`、`SAMPLE_RATE=44100`、`BYTES_PER_FRAME=4096`、`SSRC=0x4D415031`("MAP1")、`PACE_LEAD_SECONDS=0.05`、`NTP_1970_OFFSET_US=2208988800e6`、假 FairPlay 16B（`FP_SETUP_16_HEX`）、`FAIRPLAY_DERIVED_KEY_HEX=63082ff46b87d13d8211e048a696d914`（黄金向量）、`EIV=[0..15]`（:34-75）。
- **函数**：`ap2_pair_verify_and_fp():250`、`start():301`、`SETUP /stream×2:314/321`、`RECORD:323`、`set_volume:359`、`send_metadata:371`、`send_progress:386`、`send_artwork:395`、`write_frame:403`、`send_sync:453`、`stop:475`。
- **定位**：这是**RAOP 风格 + 假 FairPlay** 的发送路径（目标经典接收设备），不是 HAP 加密 AP2 realtime；可复用点是 pair-verify、SETUP plist 模板、AES-CBC 帧加密与 pacing，**不建议**作为 AP2 主路径继续扩展（A）。

## 4. 发送端视角：完整协商时序与命令清单

> 标注格式：**发起方**（S=sender，R=receiver）；来源列给出文件:行或笔记；置信度。
> AP1 一手协议见 `docs/drafts/00-lead-ap1-notes.md`，AP2 见 `docs/drafts/00-lead-ap2-notes.md`。

### 4.1 AP1（RAOP）时序

| # | 发起方 | 消息/动作 | 关键字段与语义 | 来源 | 置信度 |
|---|---|---|---|---|---|
| 1 | S | mDNS 浏览 `_raop._tcp`（`MAC@名称`，端口由 SRV 给出，ATV 常见 5000）与 `_airplay._tcp`(7000) | TXT：`et`(0/1/3/4/5)、`cn`、`md`、`sr=44100`、`ss=16`、`pw`、`vn=65537`、`sf` | lead AP1 笔记；pyatv/owntone 设备发现 | A/B |
| 2 | S→R | `OPTIONS * RTSP/1.0` | `User-Agent: MediaControl/1.0`；兼作 keep-alive（约 25s） | pyatv `airplayv1.py:19-23`；libraop `raop_client.c:1362+` | A |
| 3 | S→R | `ANNOUNCE rtsp://host/sessionid` + SDP | `o=iTunes <sid> 0 IN IP4 <local>`；`m=audio 0 RTP/AVP 96`；ALAC：`a=rtpmap:96 AppleLossless`、`a=fmtp:96 <chunk> 0 <bits> 40 10 14 <ch> 255 0 0 <rate>`；加密：`a=rsaaeskey:<b64>`、`a=aesiv:<b64>`；et=4 时带 `Apple-Challenge` | libraop `raop_client.c:841-906,1019-1050` | A |
| 4 | S→R | `SETUP` | `Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=P;timing_port=P`；响应给 `Session`、`server_port`、`control_port`、`timing_port`、`Audio-Latency` | libraop `rtsp_client.c:237-265`；pyatv `airplayv1.py:62-96` | A |
| 5 | S→R | `RECORD` | `Range: npt=0-`；`RTP-Info: seq=<n>;rtptime=<ts>` | libraop `rtsp_client.c:268-289` | A |
| 6 | S→R | RTP 音频 | PT=96（首包 Marker），`seq`，`timestamp=head_ts`，`SSRC`；载荷 = ALAC/L16（可选 AES-128-CBC） | libraop `raop_client.c:560-600`；lead AP1 笔记 | A |
| 7 | S→R | sync 包 | PT=84（0xD4），**seq 强制 7**，8B RTP 头 + 8B 当前 NTP + 4B 下一音频时间戳；每秒一次 | libraop `raop_client.c:1230-1272`；lead AP1 笔记（PT 表） | A |
| 8 | R→S / S→R | timing（NTP） | R 发 PT=82（0xD2）请求；S 回 PT=83（0xD3），`ref=req.send_time`、`recv/send=now`；约每 3s | libraop `_rtp_timing_thread:1275-1359`；lead AP1 笔记 | A/B |
| 9 | R→S | retransmit 请求 | PT=85（0xD5）+ 首丢序号 + 丢失数；S 从 backlog[512] 重传（PT=86 应答） | libraop `control_thread:1362+`；lead AP1 笔记 | A/B |
| 10 | S→R | `SET_PARAMETER` 音量 | `Content-Type: text/parameters`，body `volume: -xx.xx\r\n`（-30..0 dBFS，-144 静音） | libraop `raop_client.c:756-770`；pyatv `stream_client.py:370` | A |
| 11 | S→R | `SET_PARAMETER` 进度 | `text/parameters`，`progress: <start>/<now>/<end>\r\n`（绝对 RTP 时间戳） | libraop `:787-801`；lead AP1 笔记 | A |
| 12 | S→R | `SET_PARAMETER` 文本元数据 | `application/x-dmap-tagged`，DMAP `mlit`/`mikd`（`dmap.itemname`、`daap.songartist`、`daap.songalbum`） | libraop `rtsp_client.c:314-370` | A |
| 13 | S→R | `SET_PARAMETER` 封面 | `image/jpeg` 原始 JPEG + `RTP-Info: rtptime=<n>` | libraop `:298-311`；pyatv `:228` | A |
| 14 | S→R | `FLUSH` / `TEARDOWN` | FLUSH 带 `RTP-Info: seq;rtptime`；TEARDOWN 结束会话 | libraop `rtsp_client.c:536-557` | A |
| 15 | S→R | 可选 `GET /info` / `POST /play` | `/info` 取能力；`/play` bplist `{Content-Location, Start-Position, X-Apple-Session-ID}` 让接收端自己拉 URL | pyatv `support/rtsp.py:101-107`、`airplayv1.py play_url` | A |

> AP1 没有 `/scrub`、`/command`、`/feedback` 的标准发送端用法：`/feedback` 是 AP2 的 RTSP 心跳；`/command` 是 AP2 控制面（接收端→发送端的 event channel 与 MRP 命令都走它）；反向遥控（接收端→发送端按键）在 AP1 走 **DACP**：发送端在 RTSP 头带 `DACP-ID` + `Active-Remote`，接收端访问 `_dacp._tcp`（3689）的 `GET /ctrl-int/1/<cmd>`（`play/pause/nextitem/volumedown...`，返回 204）——见 lead AP1 笔记，B。

### 4.2 AP2（HAP）时序

| # | 发起方 | 消息/动作 | 关键字段与语义 | 来源 | 置信度 |
|---|---|---|---|---|---|
| 1 | S | mDNS 浏览 `_airplay._tcp`(7000)、`_raop._tcp`、`_airplay-p2p._tcp` | TXT：`features`(64 位，低 32 位在前)、`rsf`、`flags`、`sf`、`pk`、`pi`、`vv`、`srcvers`、`model` | lead AP2 笔记；owntone/airplay2-sender-cpp | A/B |
| 2 | S→R | `POST /pair-pin-start`（可选） | `X-Apple-HKP: 3`；触发接收端显示 PIN | ap2-sender `pairing.txt`；owntone `airplay.c:4194` | A |
| 3 | S→R | `POST /pair-setup`（TLV8） | M1 `state=1,method=1`；M2 返回 salt+pubkey；M3 proof；M4 完成（SRP-6a；HAP 规范 3072-bit/SHA-512，旧 PIN 流程见 libraop doc 为 2048/SHA-1） | ap2-sender `AirPlaySenderConnection.m:567-830`；libraop `doc/auth_protocol.html`；pyatv `auth/hap_srp.py` | A |
| 4 | S→R | `POST /pair-verify`（M1–M4） | M1 TLV8+Curve25519 pub；M2；M3 Ed25519 签名加密（HKDF 派生 AES key，Pair-Verify-AES-Key/IV）；M4 完成，得 shared secret | pyatv `airplayv2.py:51`；libraop `rtsp_client.c:379-498`；ap2-sender `:837/:938` | A |
| 5 | S→R | 加密 RTSP 通道建立 | 此后所有 RTSP 帧 `[2B LE len][ChaCha20-Poly1305 cipher][16B tag]`；AAD=长度前缀；nonce=`[4×0][8B LE counter]`；收发独立 key/counter | airplay2-sender-cpp README；lead AP1 笔记 §3（Control-Salt/Read/Write HKDF）；pyatv `support/chacha20.py` | A |
| 6 | S→R | `GET /info` | body bplist `{qualifier:["txtAirPlay"]}`；响应含 `audioLatencies`、`features`、`deviceID`、`protocolVersion`、`sdk`、`statusFlags` | lead AP2 笔记；owntone `airplay.c:4166` | A/B |
| 7 | S→R | `SETUP(session)` | plist：`deviceID`、`sessionUUID`、`timingPort`、`timingProtocol`(NTP/PTP)、`timingPeerInfo/timingPeerList`(PTP)、`ekey/eiv/et`(外层加密)、`macAddress`、`model`、`name`、`osName/osVersion`、`sourceVersion`、`isMultiSelectAirPlay`、`senderSupportsRelay`；响应给 `eventPort`（必须连上，否则 RTSP 不继续） | pyatv `airplayv2.py:51-105`；owntone `payload_make_setup_session*:3210/3239` | A |
| 8 | S→R | 连接 event channel（TCP eventPort） | 加密；密钥由 `Events-Salt`/`Events-Read`/`Events-Write` HKDF 派生；`setup_channel` 在 pyatv 有 5 次 retry（兼容 airplay2-receiver） | pyatv `:82-105`；owntone `airplay_events.c` | A |
| 9 | S→R | `SETUP(stream)` | plist `streams[{ type:96 realtime/103 buffered/110 screen, audioFormat:0x40000(ALAC)/0x800(PCM), ct:2/1, sr:44100, spf:352, latencyMin:11025, latencyMax:88200, shk:<32B>, controlPort, streamConnectionID }]`；响应 `streams[0].{dataPort, controlPort}` | pyatv `airplayv2.py:112-156`；owntone `payload_make_setup_stream:3132`；lead AP2 笔记 | A |
| 10 | S→R | `RECORD` | 开始推流。**顺序两派**：owntone `session SETUP → RECORD → SETPEERS → stream SETUP`；pyatv `session SETUP → stream SETUP → RECORD`；airplay2-sender-cpp 采用 owntone 顺序 | owntone `airplay.c:4174-4177`；pyatv `stream_client.py:438`；cpp README | A/B |
| 11 | S→R | 加密 RTP 音频 | UDP（type 96）或 TCP（type 103，每包前 uint16 长度前缀）；ChaCha20-Poly1305：AAD=Timestamp(4B)+SSRC(4B)，trailer=Nonce 8B+Tag 16B（pyatv 追加 `nonce[-8:]`） | pyatv `airplayv2.py:183-208`；lead AP2 笔记 | A |
| 12 | S→R | `POST /feedback` | 周期性心跳，直到断开 | pyatv `airplayv2.py:167-172`；owntone `airplay.c:4224` | A |
| 13 | R→S | event channel 上的 `POST /command` | bplist 命令：`updateInfo`（keep-alive 探活）、`updateMRNowPlayingInfo`、`updateMRPlaybackState`、`updateMRSupportedCommands`、`updateMRNowPlayingClient`、`DEVICE_INFO`；发送端回极简 `200` | owntone `airplay.c:4227-4231`；airplay2-sender-cpp README | A/B |
| 14 | S→R | 元数据/音量/进度 | `SET_PARAMETER text/parameters`（volume/progress）；`image/jpeg` 封面；bplist MRP now-playing 经 `POST /command` | lead AP2 笔记 §4；owntone `airplay.c:4179,4200-4206` | A/B |
| 15 | S→R | URL/媒体控制 | `POST /play`（bplist `Content-Location`、`Start-Position-Seconds`）、`/rate`、`/scrub`、`/playback-info`；需接收端支持且（Apple 设备）需 FairPlay | pyatv `airplayv2.py play_url`；cidermill README | A/B |
| 16 | S→R | `FLUSH` / `TEARDOWN` | 暂停：`TEARDOWN` body `streams:[{streamID:0,type:96}]`（流保留）；断开：`TEARDOWN` body `{}`（流销毁） | lead AP2 笔记 §4；owntone `airplay.c:4185-4191` | B |

### 4.3 加密层对照（AP1 vs AP2）

| 层 | AP1/RAOP | AP2/HAP | 来源 | 置信度 |
|---|---|---|---|---|
| 配对 | 可选 HAP pair-verify；et=4 走 `POST /auth-setup`（Curve25519）；PIN 配对见 libraop `pairing.cpp` | 必经 `pair-setup`(SRP)+`pair-verify`(X25519/Ed25519)，或 transient（止于 pair-setup M4） | libraop/pyatv/cpp | A |
| 控制面 | 明文 RTSP | ChaCha20-Poly1305 加密 RTSP；HKDF Control-Salt/Control-Read|Write-Encryption-Key | cpp README；lead AP1 笔记 | A |
| 音频 key 交付 | SDP `rsaaeskey`(RSA-OAEP 加密 16B AES key) + `aesiv` | stream SETUP `shk`（32B shared secret[0:32]，明文放 plist）；transient 64B 截断 | libraop；pyatv/owntone | A |
| 音频加密 | AES-128-CBC（et=1）；et=3/5 FairPlay；et=4 MFiSAP | ChaCha20-Poly1305（nonce 8B counter，AAD=ts+ssrc，tag 16B） | libraop；pyatv `airplayv2.py:183-208` | A |
| 事件通道 | 无 | 加密 event channel（Events-Salt/Read/Write 派生），接收端→发送端命令 | owntone `airplay_events.c`；pyatv | A |
| FairPlay | `POST /fp-setup`（Authentication_4）；MFiSAP et=4 走 auth-setup | 同左；AP2 的 URL 视频/镜像在 Apple 设备上需要 FairPlay sender auth | Cozzi 笔记；cidermill README | B |

### 4.4 同步机制对照

| 维度 | AP1 | AP2 | 来源 | 置信度 |
|---|---|---|---|---|
| 时钟协议 | NTP（1900 epoch，32.32 定点）；sender 是 timing authority | session SETUP `timingProtocol: NTP`（默认）或 `PTP` | libraop `raop_client.c:55-111,1275-1359`；owntone `airplay.c:3210/3239` | A |
| RTP↔NTP 映射 | sync 包 PT=84 每秒一次，`seq=7`，`rtp_timestamp=head_ts`、`latency=head_ts-latency_frames` | 加密 RTP + 接收端按 `latencyMin/Max` 与 NTP/PTP 时钟回放；buffered 流（type 103）走 TCP + PTP 时间线 | libraop；lead AP2 笔记 | A/B |
| 时钟源 | sender 应答 R 的 NTP 请求（PT=82→83）；设备侧固定叠加 11025 帧延迟 | PTP 需 `timingPeerInfo(ID, ClockID)`；ATV4 以下/未置 bit41 时只能 NTP | libraop；owntone `:3259-3272`、`:456` | A/B |
| 多房间 | 无标准；靠各自 sync 包对齐 | `SETPEERS`（`/peer-list-changed`，bplist IPv4+IPv6 列表）+ multi-room 时间线 | owntone `:4176,4227`；cidermill README | B |

### 4.5 元数据与控制事件发送方式对照

| 内容 | AP1 发送方式 | AP2 发送方式 | 来源 | 置信度 |
|---|---|---|---|---|
| 音轨文本 | `SET_PARAMETER application/x-dmap-tagged`（mlit/mikd） | `POST /command` bplist（MRP now-playing）或 DMAP | libraop；owntone | A/B |
| 封面 | `SET_PARAMETER image/jpeg` + `RTP-Info: rtptime` | `SET_PARAMETER image/jpeg` 或 MRP artwork | libraop；lead AP2 笔记 | A/B |
| 进度 | `SET_PARAMETER text/parameters` `progress: start/now/end` | `SET_PARAMETER text/parameters` 或 `updateMRNowPlayingInfo` | libraop；lead AP2 笔记 | A/B |
| 音量 | `SET_PARAMETER "volume: -xx"`（-30..0，-144 静音）；`GET_PARAMETER` 读回 | `SET_PARAMETER text/parameters volume`；`/command` 控制 | libraop；owntone `:4179` | A |
| 按键/事件（R→S） | DACP（`_dacp._tcp` 3689，`GET /ctrl-int/1/<cmd>`，204） | event channel 上加密 `POST /command`（PLAY/PAUSE/NEXT/PREV/TOGGLE/VOLUME） | lead AP1 笔记；owntone `airplay_events.c:45-53` | A/B |
| 保活 | OPTIONS *（约 25s） | `POST /feedback` + event channel `updateInfo` | libraop；pyatv/cpp | A |

### 4.6 镜像 / HLS / FairPlay 能力边界（发送端）

- **镜像**：开源 sender 中只有 `cidermill-airplay` 声称 `mirror` feature、`AirplayMirroringGo` 是 Go 镜像客户端；Apple 镜像需要 HAP 之外的私有 screen 流（type 110）+ FairPlay，**没有可直接复用的完整开源 sender**（B/C）。
- **HLS/URL 视频**：AP1/AP2 的 `POST /play` 可让接收端自己拉 URL（HLS m3u8）；但 Apple TV/HomePod 对视频 URL 需要 FairPlay sender auth，`cidermill-airplay` 明确未实现，故**开源 sender 实际只能对第三方接收器/URL 音频可用**（B）。
- **音频侧的 FairPlay/et=4**：AP1 对 AirPort Express（et=1 RSA）与 et=4 MFiSAP 有 libraop/owntone 两条实现路径；`shairplay-rust` 明确未实现 et=4，可作为"不要踩的坑"参考（A）。

## 5. 可复用发送端组件/库选型表

| 需求场景 | 首选 | 备选 | License | 关键理由/风险 |
|---|---|---|---|---|
| 通读/移植 AP1+AP2 协议（任何语言） | **pyatv** | airplay2-sender-cpp | MIT / Apache-2.0 | 两条路径完整、代码短；Python 实时性弱 |
| C++ 嵌入 AP2 realtime 音频 | **airplay2-sender-cpp** | owntone `airplay.c`（参考） | Apache-2.0 / GPL-2.0 | 需 Mbed TLS 3.6；2026 新项目，需审阅；C++ 宿主为 Qt，核心 RaopLoop 可脱 Qt |
| C 生产环境多设备/多房间（含 PTP） | **owntone** | — | GPL-2.0 | 成熟度最高；**GPL 传染**，耦合播放器 |
| Rust sans-io AP2 全控制面 | **cidermill-airplay** | pyatv（参考） | GPL-3.0-or-later | 0.1.x 早期；缺 FairPlay sender auth；GitLab 托管 |
| Rust AP1 快速嵌入 | **rust-raop-player**（仅参考） | libraop 绑定 | **未知（无 LICENSE）** | 默认不可商用；功能是 libraop 子集 |
| C 嵌入式 AP1（MIT） | **libraop / RAOP-Player** | chevil/raop2_play | MIT | OpenSSL 1.x RSA API、需换 3.x EVP；无 AP2 |
| Node AP1（宽松许可） | **node_airtunes**（BSD） | lox（AGPL，TS） | BSD / AGPL-3.0 | BSD 老代码；lox 类型化但 AGPL |
| Node AP2 控制面参考 | **node-airtunes2** | lox | AGPL-3.0 | AP2 音频完整度待逐行核实 |
| Go 侧 AP1 | **bobcaygeon**（参考） | — | 待核 | sender 能力不完整 |
| C# / Windows AP1 | **WinStream**（参考） | — | 待核 | AP2 gate 非生产 |
| 本仓库演进 | `miaird/src/audio.rs`（RAOP+fake FairPlay） | `src/miair_play/audio/ap2_sender.py` | 项目内 | 适合经典接收器；AP2 主路径建议按 §4.2 重写为 HAP+ChaCha20 |

**许可证风险速查**：MIT（pyatv、libraop）> Apache-2.0（airplay2-sender-cpp）> BSD（node_airtunes）> GPL-2.0（owntone）> GPL-3.0-or-later（cidermill）> AGPL-3.0（node-airtunes2、lox）；**无许可证：ap2-sender、rust-raop-player**（默认保留所有权利，不可复用）。

## 6. 未解决问题与后续验证建议

1. **pyatv AP2 音频对非 Apple 接收端的兼容性**：代码对 event channel 有 5 次 retry（注释称兼容 airplay2-receiver），推测存在时序/端口兼容问题（B/C），需用 airplay2-receiver + Wireshark 实测。
2. **RECORD 顺序的接收端宽容度**：owntone（RECORD 在 stream SETUP 前）与 pyatv（后）都可用，但未确认哪些接收端严格；建议对目标设备抓包后固定顺序（C）。
3. **node-airtunes2 是否真的发 AP2 加密 realtime RTP**：仅见 pairing/SETUP_AP2 状态，未见音频加密路径的逐行证据（B）。
4. **WinStream AP2 "gate" 的实际完成度**：README 级信息，未读源码（C）。
5. **FairPlay sender（fp-setup/MFi-SAP）公开实现缺失**：Apple 设备 URL 视频/镜像仍无开源完整路径（B）。
6. **PTP 可复用库缺失**：目前只有 owntone 内置 ptpd 与 cidermill 协议层；独立 PTP 同步库（用于 sender 侧多房间）未找到（C）。
7. **"AirPlay 2 Sender ☆34" 开源项目**：libraop 相关仓库列表中出现，但未定位到确切 URL（D），可能即 openairplay/ap2-sender（39★，时间相近）——待确认。

## 7. 参考来源

**源码/仓库（A 级证据主要来源）**
- pyatv：<https://github.com/postlund/pyatv>（`pyatv/protocols/raop/protocols/airplayv1.py`、`airplayv2.py`、`pyatv/protocols/raop/stream_client.py`、`pyatv/support/rtsp.py`、`pyatv/CHANGES.md`、`docs/documentation/supported_features.md`）
- owntone：<https://github.com/owntone/owntone-server>（`src/outputs/airplay.c`、`raop.c`、`airplay_events.c`、`docs/audio-outputs/airplay.md`、issue #1882、#1939）
- libraop：<https://github.com/philippe44/libraop>（`src/raop_client.c`、`rtsp_client.c`、`pairing.cpp`、`doc/auth_protocol.html`；本仓库 `downloads/libraop/` 同源）
- RAOP-Player：<https://github.com/philippe44/RAOP-Player>
- airplay2-sender-cpp：<https://github.com/akustikrausch/airplay2-sender-cpp>（`src/raop_sender.cpp`、`src/airplay_crypto.cpp`、`README.md`）
- cidermill-airplay：<https://gitlab.com/timrs2998/cidermill-airplay> / <https://crates.io/crates/cidermill-airplay>
- ap2-sender：<https://github.com/openairplay/ap2-sender>（`AirPlaySenderConnection.m`、`pairing.txt`）
- node_airtunes：<https://github.com/taiyangc/node_airtunes>（`lib/rtsp.js`）
- node-airtunes2：<https://github.com/bertrandda/node-airtunes2>（`lib/rtsp.js`、`lib/homekit/`）
- lox node-airplay-sender：<https://github.com/lox-audioserver/node-airplay-sender>
- rust-raop-player：<https://github.com/LinusU/rust-raop-player>
- chevil/raop2_play：<https://github.com/chevil/raop2_play>
- WinStream：<https://github.com/Bananz0/WinStream>
- AirplayMirroringGo：<https://github.com/openairplay/AirplayMirroringGo>
- bobcaygeon：<https://github.com/nstehr/bobcaygeon>
- shairplay-rust（接收端对照）：<https://github.com/metaneutrons/shairplay-rust>（`AP2-STATUS.md`）
- airplay2-receiver（接收端对照）：<https://github.com/openairplay/airplay2-receiver>
- AirConnect（排除项）：<https://github.com/philippe44/AirConnect>

**协议文档（B 级，经镜像/第三方逆向）**
- openairplay airplay-spec：<https://openairplay.github.io/airplay-spec/>
- Emanuele Cozzi, "AirPlay 2 Internals"：<https://emanuelecozzi.net/docs/airplay2/>
- pyatv 文档：<https://pyatv.dev/development/stream>
- owntone AirPlay 输出文档：<https://owntone.github.io/owntone-server/audio-outputs/airplay/>
