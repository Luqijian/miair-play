# 30 · 本机第三方源码线级协议证据清单

> 任务：`task-6`（子代理 local-ev）。仅使用本机三份**第三方开源/发布物**取证，明确**忽略本仓库自身实现**（`miaird/`、`src/miair_play/`、`tests/`、`webui/`、`scripts/`、`config/` 一律不作证据）。
>
> 证据源：
> 1. `downloads/libraop/` —— philippe44/RAOP-Player 的上游副本（C 源码，`src/`），MIT。
> 2. `downloads/AirPlayServer/extracted/` —— xenos1337/AirPlayServer 发布物（Windows x64 二进制 + 许可文件），MIT（内含 LGPL/GPL 第三方）。
> 3. `vendor/castfabric/` —— DjangoAILab/CastFabric 的第三方副本（Python，MIT），MiPlay 接收端 + AirPlay 接收端。
>
> 所有行号均相对仓库根目录；二进制证据给**文件内偏移**（`0x...`）。文档不复制任何本仓库实现细节。

## 0. 五条最重要的精确事实（Top 5）

| # | 精确事实 | 出处 | 置信度 |
|---|---|---|---|
| 1 | RAOP/AirPlay1 音频包 = **12 B RTP 头 + 加密 payload**：`proto=0x80`、`type=0x60`（首包 `0xE0`）、seq/timestamp/ssrc 全大端；密钥 = 16 B 随机 AES-128 key + 16 B IV，key 用 **RSA-2048/PKCS#1 OAEP** 加密后放 SDP 的 `a=rsaaeskey:`（base64 **去掉 `=`**），IV 放 `a=aesiv:` | `downloads/libraop/src/raop_client.c:549-586`、`:726-731`、`:877-892`、`downloads/libraop/src/raop_client.h:102-119` | A |
| 2 | RAOP SETUP 的 Transport 精确串为 `RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=%d;timing_port=%d`，接收端回 `...;control_port=%u;timing_port=%u;server_port=%u` 且 `Session: DEADBEEF`；ALAC 的 fmtp 固定为 `a=fmtp:96 %d 0 %d 40 10 14 %d 255 0 0 %d`（chunk_len, 0, sample_size, 40, 10, 14, channels, 255, 0, 0, sample_rate） | `downloads/libraop/src/rtsp_client.c:246`、`downloads/libraop/src/raop_server.c:499-521`、`downloads/libraop/src/raop_client.c:852-856` | A |
| 3 | MiPlay 控制帧 = `0x24`（ASCII `$`）+ **u16 command + u16 sequence + u32 payload_len**（全大端，共 9 B）；挑战应答 = `HMAC-SHA1(key=md5("0.0.0.0").hexdigest() 的 ASCII, msg=challenge).hexdigest()` 的 ASCII 小写；Open 载荷 = `wfd://<ipv4>:<port>?mirrorMode=<n>` + 1 个 NUL | `vendor/castfabric/miair/miplay/protocol.py:15-16`、`:114-118`、`:186-224` | A |
| 4 | MiPlay 媒体面 = **3 条 TCP 连接**（RTSP 控制 / 辅助 / 媒体）；媒体帧 = `$` + 3 B 大端长度 + RTP(pt=33) + MPEG-TS；RTP 头 12 B（`0x80, marker\|33, seq, ts, ssrc`），每包 ≤7×188 B，`timestamp += 1920`/包，下游解码为 48 kHz/2ch/s16le；RTSP 序列含 `TimeOffset: <us>` | `vendor/castfabric/miair/miplay/receiver.py:339-357`、`media.py:14-20`、`:84-106`、`rtsp.py:168-253`、`simulator.py:222-244` | A |
| 5 | AirPlayServer 的 `airplay2dll.dll` 是 AP1+AP2 接收端原生实现：含 `/info`、`/pair-setup`、`/pair-verify`、`/fp-setup`、`/pair-pin-start`、`/pair-setup-pin`、`/feedback`、`/play`、`/playback-info`、`/reverse`、`/rate`、`/setProperty`；SETUP 的 plist 键 `streams/eiv/ekey/streamConnectionID/audioFormat/timingPort/dataPort/eventPort/controlPort`；内嵌 `/info` bplist 模板 features=`0x5A7FFEE6`、model=`AppleTV6,2` | `downloads/AirPlayServer/extracted/airplay2dll.dll` 偏移 `0x524b0-0x52940`、bplist `0x548a0`（832 B） | B |

---

## 1. 证据源与置信度标尺

| 源 | 形态 / 版本 | 许可 | 能证明什么 | 不能证明什么 |
|---|---|---|---|---|
| `downloads/libraop/` | C 源码（RAOP-Player 上游副本），`CHANGELOG:1` 最新条目 2026-10-28 | MIT（`downloads/libraop/LICENSE.txt:1-5`） | 发送端时序、RTSP/SDP/RTP 精确字节、RSA/AES 用法 | 不实现 AirPlay2 媒体面（仅 pairing 子集），不覆盖 MiPlay |
| `downloads/AirPlayServer/extracted/` | Windows x64 发布物，`AirPlayServer.deps.json:9` 版本 1.3.1、.NET 10；协议在原生 `airplay2dll.dll` | MIT（`LICENSE:1-21`，© 2025 xenos1337）；第三方 FFmpeg LGPL-2.1+、libplist LGPL-2.1+、PlayFair **GPL-3.0** | 端点/plist 键/TXT 键/常量字符串、内嵌响应模板 | 无源码，控制流与字段语义只能靠字符串+近邻推断 |
| `vendor/castfabric/` | Python 第三方副本（MiPlay 接收端 + AirPlay 接收端） | MIT（`vendor/castfabric/LICENSE:1-3`，© 2026 KiriChen-Wind / CastFabric contributors） | MiPlay 线级协议、WFD/RTSP 序列、Safety 通道、可运行 simulator 中**实抓常量** | 无 MiPlay 官方文档；部分字段为社区观察结果 |

**置信度定义**

| 级别 | 含义 |
|---|---|
| A | 源码语句直接可见，可逐行复核（给出精确 `file:line`） |
| B | 二进制/内嵌数据字符串证据 + 上下文自洽（给出偏移），或源码中字符串常量语义明确但无调用方上下文 |
| C | 文档断言（仓库内设计/研究文档），无源码或二进制佐证 |
| D | 由跨源拼接或命名推断，需真机验证 |

**冲突处理原则**：同一条事实若源码与文档冲突，以源码为准并在“交叉核对”标注。

---

## 2. `downloads/libraop`：RAOP（AirPlay1）发送端协议事实

### 2.1 RTSP 方法序列与请求头

建立连线的顺序（`raop_client.c:962-1084`）：`timing socket → (可选) ANNOUNCE → ctrl/audio socket → SETUP → RECORD`；AppleTV 认证在 ANNOUNCE 之前插入 pair-verify/auth-setup。

| 步骤 | 方法 / 请求行 | 关键头或 body | 证据 | 置信度 |
|---|---|---|---|---|
| 0 | `OPTIONS * RTSP/1.0`（能力探测） | 无 body | `downloads/libraop/src/rtsp_client.c:375` | A |
| 1 | `POST /pair-verify RTSP/1.0`（AP2 配对验证） | body = `01 00 00 00` + X25519 公钥(32) + Ed25519 公钥(32)；返回 32 B 设备公钥 + atv_data | `downloads/libraop/src/rtsp_client.c:422-426`、`:432-449` | A |
| 2 | `POST /auth-setup RTSP/1.0`（MFi 认证，`et` 含 `4` 时） | body = `0x01` + X25519 公钥(32) | `downloads/libraop/src/rtsp_client.c:501-533`、`raop_client.c:1015` | A |
| 3 | `ANNOUNCE <rtsp-url> RTSP/1.0` | `Content-Type: application/sdp` + SDP；`auth && crypto` 时附 `Apple-Challenge: b64(sac[16]) 去 '='` | `downloads/libraop/src/rtsp_client.c:213`、`:233`、`raop_client.c:1043-1049` | A |
| 4 | `SETUP <rtsp-url>/<sid> RTSP/1.0` | `Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=<n>;timing_port=<n>` | `downloads/libraop/src/rtsp_client.c:245-251`、`raop_client.c:1067` | A |
| 5 | `RECORD <rtsp-url> RTSP/1.0` | `RTP-Info: seq=<seq+1>;rtptime=<NTP2TS(now)>` | `downloads/libraop/src/rtsp_client.c:280-285`、`raop_client.c:1075` | A |
| 6 | `SET_PARAMETER` 音量 | `Content-Type: text/parameters`，body `volume: %f` | `downloads/libraop/src/rtsp_client.c:294` | A |
| 7 | `SET_PARAMETER` 封面图 | `Content-Type: image/jpeg` 等 + `RTP-Info` | `downloads/libraop/src/rtsp_client.c:306-310` | A |
| 8 | `SET_PARAMETER` 元数据 | `Content-Type: application/x-dmap-tagged` | `downloads/libraop/src/rtsp_client.c:326-367` | A |
| 9 | `FLUSH` | `RTP-Info: seq=%u;rtptime=%u` | `downloads/libraop/src/rtsp_client.c:542-547` | A |
| 10 | `TEARDOWN` | — | `downloads/libraop/src/rtsp_client.c:123`、`:556` | A |

请求公共头拼装（`rtsp_client.c:581-629`）：

| 头 | 值与规则 | 证据 | 置信度 |
|---|---|---|---|
| 首行 | `%s %s RTSP/1.0`（方法、URL） | `rtsp_client.c:581` | A |
| `Content-Type` / `Content-Length` | 有 body 时填写 | `rtsp_client.c:588-591` | A |
| `CSeq` | 每条请求自增 | `rtsp_client.c:593` | A |
| `User-Agent` | 默认 `iTunes/7.6.2 (Windows; N;)`；`am` 含 `AudioAccessory`/`AppleTV` 时 `AirPlay/999.0.0` | `raop_client.c:707-708` | A |
| `Session` | SETUP 响应中的会话号 | `rtsp_client.c:605-608` | A |
| `Client-Instance` / `DACP-ID` / `Active-Remote` | `sci = %016llx`；DACP-ID、Active-Remote 来自外部 | `raop_client.c:986-991` | A |
| `Apple-Challenge` | 仅 `auth && crypto`，见 §2.2 | `raop_client.c:1043-1049` | A |
| `Authorization: Digest` | MD5；realm=="raop" 时用户名 `iTunes`，否则 `AirPlay` | `rtsp_client.c:610-629` | A |
| `Audio-Latency` | 从 SETUP 响应解析，发送端携带 | `raop_client.c:1077-1081` | B |
| `RTP-Info` | `seq=%u;rtptime=%u`（RECORD/FLUSH） | `rtsp_client.c:280-285`、`:542-547` | A |

### 2.2 RSA / AES 密钥交换与加密

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 密钥尺寸常量 | `PUBLIC_KEY_SIZE 32`、`SECRET_KEY_SIZE 32`、`PRIVATE_KEY_SIZE 64`、`SIGNATURE_SIZE 64` | `downloads/libraop/src/rtsp_client.c:32-35` | A |
| 会话 AES key | 16 B `RAND_bytes`，`aes_set_key(..., 128)` | `downloads/libraop/src/raop_client.c:726-731` | A |
| 会话 IV | 16 B `RAND_bytes` | 同上 | A |
| key 传递 | 内嵌 RSA-2048 公钥（6 行 base64 modulus，指数 `AQAB`），`RSA_public_encrypt(..., RSA_PKCS1_OAEP_PADDING)` 加密 16 B key | `raop_client.c:286-312` | A |
| SDP 字段 | `a=rsaaeskey:<base64(密文)，去掉 '='>`、`a=aesiv:<base64(iv)，去掉 '='>` | `raop_client.c:877-892` | A |
| 音频加密 | 对 **payload** 逐 16 B 块做 AES-128-CBC（`buf ^= 前一密文块; aes_encrypt`），不足 16 B 的尾块不加密 | `raop_client.c:315-342` | A |
| 接收端解密 | `alac_decode` 中 AES-CBC 解密 `len & ~0xf`，IV 取 SDP 的 `aesiv` | `downloads/libraop/src/raop_streamer.c:421-434` | A |
| AP2 pair-verify 派生 | key = `SHA512("Pair-Verify-AES-Key" + shared_secret)[:16]`，IV = `SHA512("Pair-Verify-AES-IV" + shared_secret)[:16]`；先 AES-CTR 加密并丢弃 atv_data，再加密 64 B Ed25519 签名，body = 4×`0x00` + 64 B 密文 = **68 B** | `rtsp_client.c:452-463`、`:480-487` | A |
| Apple-Challenge 应答（接收端侧同仓库实现，可反推发送端口径） | response = RSA 私钥签名(challenge + host[4] + mac[6]，补零到 32 B) → base64 去 `=` | `downloads/libraop/src/raop_server.c:426-450` | A |
| MFi `auth-setup` | body = `0x01` + X25519 公钥 32 B；`et` TXT 含 `4` 时启用 | `rtsp_client.c:501-533`、`raop_client.c:1015` | A |
| AppleTV PIN 配对（AP2） | `POST /pair-pin-start HTTP/1.1`；`POST /pair-setup-pin`，body 为 bplist `{"method":"pin","user":<UDN>}`，随后用 SRP（`pk`/`salt`/`proof`） | `downloads/libraop/src/pairing.cpp:233`、`:263`、`:272`、`:310`、`:380` | A |

> 注：`curve25519/` 是独立子模块（`.gitmodules`），提供 X25519/Ed25519；libraop 的媒体面仍为 RAOP1，**没有** RAOP2/AirPlay2 的 data-stream 实现（无 `airplay2` 源文件），只有认证子集。据此判断“libraop ≈ AirPlay1 发送端 + AP2 认证片段”，置信度 A。

### 2.3 ALAC 打包 / RTP 头 / NTP 同步 / 多设备同步

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| RTP 固定头 | `{u8 proto; u8 type; u8 seq[2]}` = 4 B | `raop_client.h:102-107` | A |
| 同步包结构 | `{rtp_header_t hdr; u32 rtp_timestamp_latency; ntp_t curr_time; u32 rtp_timestamp}` | `raop_client.h:109-114` | A |
| 音频包结构 | `{rtp_header_t hdr; u32 timestamp; u32 ssrc}` = 12 B | `raop_client.h:116-120` | A |
| 音频包字段 | `proto=0x80`；`type = 0x60 │ (first ? 0x80 : 0)`；seq/timestamp/ssrc 用 htonl；payload 加密；`head_ts += chunk_len` | `raop_client.c:549-586` | A |
| 重传预留 | buffer 前多留 4 B（重传时复用）；backlog 存 `rtp_audio_pkt_t + payload` | `raop_client.c:549`、`:582` | A |
| 同步包字段 | `proto = 0x80 │ (first ? 0x10 : 0)`；`type = 0x54 │ 0x80 = 0xD4`；seq 强制 `0,7`；偏移 4 = `rtp_timestamp_latency`（= ts − latency_frames）；偏移 8 = NTP 64 bit；偏移 16 = rtp_timestamp | `raop_client.c:1233-1272`、`raop_streamer.c:661-701` | A |
| 时间同步（NTP） | 请求 32 B，`[0]=0x80`、`[1]=0x52│0x80=0xD2`、seq=7、发送时间落在 `[24:32)`；应答 32 B `[0]=0x80`、`[1]=0x53│0x80=0xD3`、`[4:12]` 回显请求发送时间、`[12:20]` 本地 NTP、`[20:24]` 发送时间 | `raop_client.c:1275-1339`、`raop_streamer.c:788-819`；应答布局另见 `vendor/castfabric/miair/airplay/server.py:1185-1269`（AP1 接收端交叉印证） | B |
| 延迟常量 | `RAOP_LATENCY_MIN 11025`；`latency = latency_frames + 11025`；默认帧 `DEFAULT_FRAMES_PER_CHUNK 352`、`MAX_FRAMES_PER_CHUNK 4096` | `raop_client.h:65-68`、`raop_client.c:203`、`cliraop.c:167` | A |
| 重传请求 | 8 B：`80 D5 00 02 <first_seq u16> <count u16>`（`rtp_lost_pkt_t{hdr, seq_number, n}`，非标准 RTCP NACK） | `raop_client.c:1391-1456`、`raop_streamer.c:822-845` | A |
| 重传应答 | `type = 0x56 │ 0x80 = 0xD6`，后接完整 12 B RTP 音频包 | `raop_client.c:1426`、`raop_streamer.c:633` | A |
| 多设备同步（`-ntp`） | `cliraop -ntp <file>` 把 `raopcl_get_ntp(NULL)` 写入文件后退出；`-n`/`-nf` 指定起播 NTP，使多实例对齐同一时间轴 | `downloads/libraop/src/cliraop.c:185-189`、`:220-229`、`:301-320` | A |
| 起播时间 | 发送端用 `TS2NTP(latency, sample_rate)` 计算 `start_at`；`-w` 为等待毫秒 | `cliraop.c:307-320` | A |

> 结论：多设备同步 = 主实例用 `-ntp` 生成 NTP 基准文件 + 各实例 `-n` 同一基准 + 统一 latency。不是 RAOP2 的 PTP，而是**共享墙钟 + 固定 11025 帧缓冲**。

### 2.4 设备发现

| 事实 | 证据 | 置信度 |
|---|---|---|
| 发送端可手工指定 IP（`raopcl_create(host, port_base, port_range, ...)`），默认端口基数 5000 | `downloads/libraop/src/raop_client.h:124-129`、`cliraop.c:165` | A |
| mDNS 浏览：调用 `mdnssd_query("_raop._tcp.local", ...)` 异步枚举服务 | `downloads/libraop/src/password.c:49` | A |
| 接收端注册 `_raop._tcp.local`，实例名 = 12 位大写 hex MAC + `@` + 名称（≤63 B） | `downloads/libraop/src/raop_server.c:142-155` | A |
| 接收端 TXT：`am=<model>,tp=UDP,sm=false,sv=false,ek=1,et=0,1,md=0,1,2,cn=0,1,ch=2,ss=16,sr=44100,vn=3,txtvers=1` | `raop_server.c:100-103`、`:141` | A |
| 接收端 OPTIONS `Public` 串：`ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER` | `raop_server.c:452-453` | A |

---

## 3. `downloads/AirPlayServer`：AP1/AP2 镜像接收端二进制证据

> 全部为 `downloads/AirPlayServer/extracted/airplay2dll.dll`（470016 B）字符串/内嵌数据，**二进制推断（B）**。协议逻辑不在托管层：`AirPlayServer.dll`/`.exe` 是 .NET 10 WPF GUI（P/Invoke + 控件事件），核心在原生 DLL。

### 3.1 RTSP/HTTP 端点与方法池

| 事实 | 精确值 / 偏移 | 置信度 |
|---|---|---|
| 方法池 | `SETUP`@0x524d0、`POST`@0x524d8、`GET`@0x52500、`OPTIONS`@0x52540、`GET_PARAMETER`@0x52548、`SET_PARAMETER`@0x52558、`RECORD`@0x52574、`FLUSH`@0x5257c、`TEARDOWN`@0x525d8、`PUT`@0x52d90 | B |
| AP2 端点 | `/info`@0x52504、`/pair-setup`@0x52510、`/pair-verify`@0x52520、`/fp-setup`@0x52530、`/feedback`@0x52568、`/play`@0x52cf4、`/playback-info`@0x52db0、`/server-info`@0x52d80、`/setProperty`@0x52d98、`/rate`@0x52da8、`/reverse`@0x52dc0 | B |
| 配对入口 | `/pair-pin-start`@0x524e0、`/pair-setup-pin`@0x524f0 | B |
| 版本/服务串 | `Server: AirTunes/845.5.1`@0x51968、`RTSP/1.0`@0x52340、`RTP/AVP/TCP`@0x51b98 | B |
| 认证 | `Digest realm="raop", nonce="%s"`@0x52310、`WWW-Authenticate`@0x52350、`Authorization`@0x522d0、`Unauthorized`@0x52330、`AirPlay PIN authentication required`@0x52368 | B |
| 支持方法串 | `SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER`@0x51ae0（`Public`@0x51b30） | B |
| 扩展头 | `DACP-ID: %s`@0x51b50、`Active-Remote: %s`@0x51b60、`Audio-Latency`@0x520d0、`Audio-Jack-Status: connected; type=analog`@0x520f8、`x-apple-session-id`@0x52c80、`x-apple-assetaction`@0x52c98、`x-apple-assetkey`@0x52cb0 | B |
| SET_PARAMETER | `text/parameters`@0x51f00、`volume: 0.0\r\n`@0x51f20、`volume: `@0x51f60、`progress: %u/%u/%u`@0x51f70、`image/jpeg`@0x51fb8、`image/png`@0x51fc8、`application/x-dmap-tagged`@0x52028 | B |
| FLUSH | `RTP-Info`@0x52588、`Flush with RTP-Info: %s`@0x52598、`seq=`@0x525b0 | B |
| /play body | `Content-Location`@0x52898、`Start-Position`@0x52910、`Start-Position-Seconds`@0x52920、`volume`@0x52938 | B |

### 3.2 SETUP plist 键与 `/info` 响应模板

| 事实 | 精确值 | 置信度 |
|---|---|---|
| SETUP plist 键 | `streams`@0x51bb8、`eiv`@0x51bc0、`streamConnectionID`@0x51bc8、`audioFormat`@0x51be0、`type`@0x51bec、`ekey`@0x51c10、`timingPort`@0x51c28、`dataPort`@0x51dd8、`eventPort`@0x51de8、`controlPort`@0x51ea0 | B |
| 日志契约 | `SETUP 1`、`SETUP 2 (mirror, type=%llu)`、`SETUP 3 (audio, type=%llu)`、`dport/tport/cport = %d`、`fairplay_decrypt ret = %d`@0x51c50、`eiv_len/ekey_len = %llu`、`timing_rport = %llu` | B |
| `/info` bplist 模板 | 位于 0x548a0，832 B，`plistlib` 可解析；`deviceID`/`macAddress` = `aa:54:01:af:c3:c1`；`model` = `AppleTV6,2`；`name` = `AppleTV`；`sourceVersion` = `220.68`；`features` = 1518337766 = **0x5A7FFEE6**；`statusFlags` = 4；`vv` = 2；`pi` = `2e388006-13ba-4041-9a67-25dd4a43d536`；`keepAliveLowPower` = 1；`keepAliveSendStatsAsBody` = 1 | B |
| `/info` displays | `[{features:14, width:3440, height:1440, widthPixels:3440, heightPixels:1440, maxFPS:60, refreshRate:60, uuid:e0ff8a27-6738-3d56-8a16-cc53aacee925}]` | B |
| `/info` audio | `audioFormats` = `[{type:100,audioInputFormats:33554428,audioOutputFormats:33554428},{type:101,…}]`；`audioLatencies` = `[{type:100,audioType:'default',inputLatencyMicros:False,outputLatencyMicros:False},…]` | B |
| `/info` pk | 32 B：`b0 77 27 d6 f6 cd 6e 08 b5 8e de 52 5e c3 cd ea a2 52 ad 9f 68 3f eb 21 2e f8 a2 05 24 65 54 e7` | B |
| `/playback-info` 响应模板 | XML plist 模板串（0x52940）：`duration`(%f)、`loadedTimeRanges`/`seekableTimeRanges` = `[{duration:%f,start:0.0}]`、`playbackBufferEmpty=true`、`playbackBufferFull=false`、`playbackLikelyToKeepUp=true`、`position`(%f)、`rate`(%f)、`readyToPlay=true` | B |
| 说明 | bplist 值疑为**模板/默认样例**（MAC/pi/uuid 为固定样例值），运行时可能替换；`0x%X,0x%X` 格式串（0x51800）表明 features 动态生成 | D |

### 3.3 FairPlay / 配对 / 加密常量

| 事实 | 精确值 / 偏移 | 置信度 |
|---|---|---|
| FairPlay 符号 | `FPLY` magic 5 处（0x5aaf0 起为查表数据）、`fairplay_decrypt ret = %d`@0x51c50、`Invalid fp-setup data length`@0x51ac0 | B |
| AP2 配对串 | `Pair-Verify-AES-Key`@0x52e28、`Pair-Verify-AES-IV`@0x52e40、`Pair-Setup-AES-Key`@0x53c48、`Pair-Setup-AES-IV`@0x53c60、`AirPlayStreamKey`@0x53f10、`AirPlayStreamIV`@0x53f28 | B |
| GCM 线索 | UTF-16 `ChainingModeGCM`@0x53be8、`ChainingMode`@0x53c08 | B |
| ECDH/Ed25519 线索 | `Error initializing pair-verify handshake`@0x51a30、`Error getting ECDH public key`@0x51a60、`Error getting ED25519 signature`@0x51a80、`Incorrect pair-verify signature`@0x51aa0 | B |
| PIN 配对 | bplist 键 `method`@0x5245c、`user`@0x52464、`pk`@0x5246c、`proof`@0x52470、`epk`@0x52478、`authTag`@0x52480、`pin`@0x52488、`salt`@0x5248c、`conn_request`@0x52498、`OK`@0x524a8；`%04u`（4 位 PIN）；日志 `Apple device PIN pairing approved`@0x52438 | B |
| 未命中 | `/stop`、`/scrub`、`/volume`、`/photo`、`/command`、`/getProperty` 全文件无命中；无字面量端口（7000/7100/49152 等） | B |

### 3.4 媒体编解码与线程模型

| 事实 | 精确值 / 偏移 | 置信度 |
|---|---|---|
| AAC-ELD | `FFmpeg AAC-ELD decoder ready: channels=%d sample_rate=%d frame_size=%d`@0x53df0；`FFmpeg AAC decode error while submitting a packet`@0x53e38 | B |
| H.264 | `Dropped malformed H264 access unit (NAL length %d)`@0x53768；`Mirror video stream paused/resumed by sender (option=0x%04x, payload=%d)`@0x537a0/0x537f0 | B |
| 镜像传输 | `Mirror TCP read timed out after %d ms`@0x532e8、`Mirror data reconnect grace expired`@0x53518、`Invalid mirror payload size %d; resetting data connection`@0x53690 | B |
| 定时线程 | `raop_rtp_thread_time send time 32 bytes, port = %d`@0x53128；镜像 48 B：`raop_rtp_mirror_thread_time send time 48 bytes, port = %d`@0x53370 | B |
| RTP 解析 | `raop_rtp_thread_udp type_c 0x%02x, packetlen = %d`@0x53210、`raop_rtp_parse_remote ip = %s`、`raop_rtp_start_audio` | B |
| 生命周期 | `RAOP initialized success`@0x51d58、`teardown stream %u: type = %llu`@0x52110、`teardown raop/mirror/client` | B |
| 宿主 API | `AirPlayCore.dll` 导出：`ap_pin_answer`、`ap_pin_dismiss`、`ap_is_receiver_name_valid`、`ap_set_config`、`ap_get_monitor_size`、`fgServerStartHeadless`（0x11038-0x1110d） | B |

### 3.5 mDNS TXT 字符串池（NUL 切分所得）

`_raop` 分池（0x51800-0x518c0）：`txtvers`@0x51810、`ch`@0x5181c、`cn`@0x51828、`et`@0x51834、`sv`@0x51840、`da`@0x5184c、`sr`@0x51858、`ss`@0x51860、`pw`@0x51864、`vn`@0x5186c、`tp`@0x51878、`md`@0x51884、`vs`@0x51890、`sm`@0x51894、`ek`@0x51898、`sf`@0x518a8、`ft`@0x518ac、`am`@0x518bc；值/格式串：`0x%X,0x%X`@0x51800、`1`@0x5180c、`2`@0x51818、`0,1,3`@0x51820、`0,3,5`@0x5182c、`false`@0x51838、`true`@0x51844、`44100`@0x51850、`16`@0x5185c、`3`@0x51868、`TCP,UDP`@0x51870、`0,1,2`@0x5187c、`845.5.1`@0x51888、`0x84`@0x5189c、`0x4`@0x518a4、`AppleTV14,1`@0x518b0、`_raop._tcp`@0x518c0。

`_airplay` 分池（0x518d0-0x51908）：`srcvers`@0x518d0、`deviceid`@0x518d8、`features`@0x518e8、`model`@0x518ec、`flags`@0x518f4、`vv`@0x518fc、`_airplay._tcp`@0x51908。

> 偏移相邻仅表示字符串池邻近，**键值配对为推断（D）**；但键集合完整，可作 TXT 键白名单使用。

### 3.6 许可证与构建事实

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 项目许可 | MIT License，© 2025 xenos1337 | `downloads/AirPlayServer/extracted/LICENSE:1-21` | A |
| 版本 | `AirPlayServer/1.3.1`，.NET 10（net10.0 + WindowsDesktop 10.0.0） | `extracted/AirPlayServer.deps.json:9`、`extracted/AirPlayServer.runtimeconfig.json` | A |
| FFmpeg | 8.1.2，LGPL-2.1-or-later，`--disable-everything --enable-avcodec --enable-avutil --enable-swscale --enable-decoder=aac --enable-decoder=h264 --disable-network --disable-gpl --disable-nonfree --disable-version3`；源 sha256 `464beb5e7bf0c311e68b45ae2f04e9cc2af88851abb4082231742a74d97b524c` | `extracted/THIRD_PARTY_NOTICES.md:6-24`、`extracted/licenses/ffmpeg/FFMPEG_BUILD_INFO-x64.txt:1-5` | A |
| libplist | LGPL-2.1-or-later | `extracted/THIRD_PARTY_NOTICES.md:26-35`、`extracted/licenses/libplist/COPYING.LGPLv2.1` | A |
| PlayFair | **GPL-3.0**（内含 FairPlay 解密实现） | `extracted/THIRD_PARTY_NOTICES.md:37-47`、`extracted/licenses/playfair/COPYING.GPLv3.md` | A |
| 发布物完整性 | sha256 `9a6b381e4f6557463379cec08ceb674b68037069f933d6ed1efcf8da54cc64e6`（zip，3964909 B）；zip 内 19 个成员，无源码/README | `downloads/AirPlayServer/AirPlayServer-Portable-x64.sha256` | A |

> ⚠️ **桥接选型提示**：若以本发布物作为参考实现，PlayFair 部分为 GPL-3.0，与本项目 MIT 目标不兼容；只能参考其**协议形状**（端点/plist 键/常量），不可复制其 FairPlay 代码。FFmpeg 为 LGPL 且已禁用 GPL 组件，H.264/AAC-ELD 解码可用动态链接方式参考。

---

## 4. `vendor/castfabric`：MiPlay 接收端与 AirPlay 接收端

### 4.1 mDNS 服务与 appsData

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 服务类型 | `_mi-connect._udp.local.` | `vendor/castfabric/miair/miplay/mdns.py:18` | A |
| MiPlay app id | `5`（TXT `apps="[5]"`） | `mdns.py:19`、`:96-103` | A |
| SRV 端口 | `MICONNECT_COAP_PORT = 56666` | `mdns.py:20`、`:107-110` | A |
| 控制端口默认 | `MiPlayIdentity.control_port = 8899` | `mdns.py:84` | A |
| idHash | `base64(sha256(device_id)[:3])` | `mdns.py:23-27`、`:100` | A |
| appsData 容器 | base64(`0x81 0x00 <len>` + payload)；`decode_app_data` 校验 `0x81 0x00` 与长度 | `mdns.py:30-62` | A |
| appsData payload | 25 B 头 + JSON：`[0:2]=0x0483`(1155)、`[2:4]=control_port`(大端)、`[4]=(sha256(did)[0] & 0xFC) │ 0x02`、`[5:10]=digest[1:6]`、`[24]=0`、`[25:]=JSON {"mico":{"device_id":"<uuid>"}}` | `mdns.py:30-49` | A |
| TXT 键 | `name`、`version="65545"`、`apps="[5]"`、`appsData`、`dev="4"`、`sec="2"`、`flags="Ag=="`、`idHash`、`commonData="0"` | `mdns.py:86-110` | A |
| 实例名 | `<instance>._mi-connect._udp.local.`，server `<host>.local.` | `mdns.py:103-110` | A |
| 发现 | zeroconf `ServiceBrowser` 扫描，`device_from_service_info` 还原 | `mdns.py:150-185`、`:113-142` | A |
| 端口总表（README 断言） | Web 8300/tcp、DLNA+媒体 8200/tcp、妙播控制起始 8899/tcp、SSDP 1900/udp、mDNS 5353/udp | `vendor/castfabric/README.md:109` | C |

### 4.2 控制帧、命令表与挑战应答

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 帧头 | `0x24` + `>BHHI` = magic(u8) + command(u16) + sequence(u16) + payload_len(u32)，共 9 B，大端 | `protocol.py:15-16` | A |
| 上限 | `MAX_PAYLOAD = 4 MiB` | `protocol.py:17` | A |
| 命令表（节选） | OPEN `0x0000`、CLOSE `0x0002`、PAUSE `0x0004`/ACK `0x0005`、RESUME `0x0006`/`0x0007`、SET_VOLUME `0x000C`/`0x000D`、GET_VOLUME `0x000E`/`0x000F`、GET_POSITION `0x0010`/`0x0011`、SET_MEDIA_INFO `0x0012`/`0x0013`、GET_MEDIA_INFO `0x0014`/`0x0015`、HEARTBEAT `0x001A`/`0x001B`、GET_STATE `0x001C`/`0x001D`、GET_DEVICE_INFO `0x001E`/`0x001F`、NOTIFY `0x0022`、LEGACY_CHALLENGE `0x0028`/ACK `0x0029`、ADD_MIRROR `0x002E`/`0x002F`、GET_MIRROR_MODE `0x0034`/`0x0035`、SOURCE_VERSION `0x0036`/`0x0037`、SET_PLAY_SOURCE `0x0040`/`0x0041`、SET_LOCAL_DEVICE_INFO `0x0058`/`0x0059`、SOURCE_CAPABILITY_UPDATE `0x0416`/`0x0417`、SAFETY_INFO `0x1400`/`0x1401`、SAFETY_AUTH `0x1402`/`0x1403` | `protocol.py:25-66` | A |
| 挑战格式 | 12–17 位 ASCII 数字（`challenge.isdigit()`），否则协议错误 | `control.py:53-54` | A |
| 挑战应答 | `HMAC-SHA1(key = md5(b"0.0.0.0").hexdigest() 的 ASCII 32 B, msg = challenge).hexdigest()` 的小写 ASCII，装入 `0x0029` | `protocol.py:114-118` | A |
| 设备信息编码 | 3 B 大端总长 + 每字段 `len(u8)+name(ascii)+0x0C+u16 大端值长+UTF-8 值`；`DEVICE_INFO_STRING=0x0C` | `protocol.py:18`、`:133-154` | A |
| 标量编码 | `b"\x00" + u32 大端`（5 B） | `protocol.py:121-130` | A |
| NOTIFY 编码 | `len(label)(u8) + label(ascii) + 0x03 + value(u8)` | `protocol.py:227-231`、`simulator.py:400-407` | A |
| 版本交换 | source 发 `SOURCE_VERSION`（NUL 结尾 ASCII，实抓 `1.0.1123012`），接收端回 `SOURCE_VERSION_ACK` payload `b"2.1.5091615\0"` | `simulator.py:109-123`、`control.py:196-199` | A |
| 设备信息应答 | `{name, model:"castfabric.gateway", support:"audio", mirrorMode:"2"}` | `control.py:213-224` | A |
| 起播 NOTIFY | 两条：`first-audiopcm`=1、`state`=2 | `control.py:150-159` | A |
| Open 前置 | 必须先见 `SET_PLAY_SOURCE` 或已建立 Safety 通道，否则拒绝 | `control.py:283-294` | A |
| Open URL | 正则 `^wfd://(?P<host>[^:/?]+):(?P<port>[0-9]+)\?mirrorMode=(?P<mode>[0-9]+)$`，payload 末尾必须 1 个 NUL，host 必须是 IPv4 | `protocol.py:186-224` | A |
| 音量 | SET_VOLUME payload = 4 B 大端 0–100 | `control.py:253-260` | A |
| 状态 | GET_STATE_ACK：2=已起播，3=…（内部状态值） | `control.py:262-264` | B |

### 4.3 媒体信息字段（对应请求中的 mediaInfo 部分）

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| SET_MEDIA_INFO body | JSON（紧凑分隔符），实抓 `{"mTitle":"Offline tone","mSourceName":"CastFabric Offline Source","mDeviceState":2}` | `simulator.py:207-220` | A |
| ACK | `SET_MEDIA_INFO_ACK`（0x0013），允许无 payload | `control.py:296-303` | A |
| 说明 | 仓库内**不存在** `mediaInfoEx` 字样；上述 `m*` 键是唯一可见的媒体信息字段集 | 全仓 grep 0 命中 | B |

### 4.4 Safety 安全通道（现代通道）

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 值类型 | `_SAFETY_VALUE_TYPE = 30 (0x1E)` | `safety.py:17` | A |
| 信封 | `len(tag)(u8) + tag("cmd"/"ack") + 0x1E + u32 payload 长 + payload` | `safety.py:36` | A |
| 头 | `>HBBBI` = header_len=7, version=1, flags=0xE0, padding, integrity(u32) | `safety.py:18`、`:95` | A |
| 选择 JSON | `result/authKeyType/authAlgorithmType/integrityType/aesKeyType/aesIvType` = `"0"/"1"/"4"/"1"/"1"/"2"` | `safety.py:20-27`、`:192-196` | A |
| type-1 auth key | `md5( (local_ip+local_port+peer_ip+peer_port) 各字符 0-9→a-j 平移后的字符串 )` → 32 B 十六进制 ASCII | `safety.py:60-65` | A |
| 完整性 | CRC32/MPEG-2，多项式 `0x04C11DB7`；`native_integrity` 取反后反转字节 | `safety.py:68-78` | A |
| 加密 | SafetyCipher = AES-128-CBC，padding 1..16 补 `0x00`，IV 链式 = 上一段密文末块 | `safety.py:81-115` | A |
| 密钥切分 | `key = auth_key[:16]`，`nominal_iv = auth_key[16:]`（各 16 B 的 ASCII） | `safety.py:150` | A |
| IV 怪癖 | 出站**用 key 作 IV**（type-1 兼容原生怪癖）；入站同时尝试 type-2(nominal_iv) 与 type-1(key) | `safety.py:151-157` | A |
| 认证消息 | 本地 `authMsg = md5(str(time_ns//1000))` 32 hex；回 `SAFETY_AUTH_ACK` 加密 body `{"result":"0","authMsgAck":HMAC-SHA256(key, peer_msg)}`；比对支持 ascii-full/ascii-half/binary-md5 三形态 | `safety.py:187-212`、`:214-270`、`:315-332` | A |
| 后续业务 | Safety 建立后业务命令整包加密，响应 `wrap_writes` | `safety.py:274-288` | A |

### 4.5 WFD/RTSP 序列（3 条 TCP 连接中的第 1 条）

| 步骤 | 方向 | 报文 | 精确字段 | 证据 | 置信度 |
|---|---|---|---|---|---|
| 0 | source→receiver | `OPTIONS * RTSP/1.0` | `CSeq: 1`、`Require: org.wfa.wfd1.0`、`wfd_timer_server_port: 2130706433:36524` | `simulator.py:275-290` | A |
| 1 | receiver→source | `OPTIONS * RTSP/1.0` | `CSeq: 1`、`Require: org.wfa.wfd1.0`、`lib_version: audio-speaker-mico-cloud 2.1.5091615` | `rtsp.py:168-189` | A |
| 2 | source→receiver | `GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0` | `CSeq: 2`、`Content-Type: text/parameters`，body 三行 `wfd_video_formats`/`wfd_audio_codecs`/`wfd_client_rtp_ports` | `simulator.py:300-320` | A |
| 3 | receiver→source | 200 + capabilities | `wfd_video_formats: none`、`wfd_audio_codecs: AAC 00000001 00`、`wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play`、`wfd_tcp_enable: 1` | `rtsp.py:125-133`、`:196-202` | A |
| 4 | source→receiver | `SET_PARAMETER` | `CSeq: 3`，body `wfd_audio_codecs: AAC 00000001 00` + `wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play` | `simulator.py:322-330`、`rtsp.py:204-209` | A |
| 5 | source→receiver | `SET_PARAMETER` | `CSeq: 4`，body `wfd_trigger_method: SETUP` | `simulator.py:332-336`、`rtsp.py:211-221` | A |
| 6 | receiver→source | `SETUP rtsp://<ip>/wfd1.0/streamid=0 RTSP/1.0` | `CSeq: 2`、`Transport: RTP/AVP/TCP;interleaved=0-1` | `rtsp.py:215-221` | A |
| 7 | source→receiver | 200 | `Session: 588290182;timeout=60`、`Transport: RTP/AVP/TCP;interleaved=0-1;` | `simulator.py:338-344` | A |
| 8 | receiver→source | `PLAY rtsp://<ip>/wfd1.0/streamid=0 RTSP/1.0` | `CSeq: 3`、`Session: <sid>` | `rtsp.py:223-238` | A |
| 9 | source→receiver | 200（CSeq 3, Session） | — | `simulator.py:346-348` | A |
| 10 | source→receiver | `TIME_OFFSET rtsp://localhost/wfd1.0 RTSP/1.0` | `CSeq: 5`、`TimeOffset: 9633364443`（十进制微秒） | `simulator.py:348`、`rtsp.py:245-253` | A |
| 11 | receiver→source | 200（CSeq 5），置 READY | 后续仅接受 keepalive 与 `VIDEO_LATENCY` | `rtsp.py:255-270` | A |

补充：`MAX_RTSP_MESSAGE = 256 KiB`、`WFD_TARGET = rtsp://localhost/wfd1.0`（`rtsp.py:11-12`）；响应头 `Content-Type: text/parameters`，CSeq>2 时回带 `Session`（`rtsp.py:264-270`）。

### 4.6 媒体帧：`$` 交织 + RTP/MPEG-TS

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| 媒体帧头 | `0x24`（`$`）+ 3 B 大端长度 + payload；长度范围 1..0xFFFFFF | `media.py:14-17`、`:44-48` | A |
| RTP 头 | 12 B：`struct.pack(">BBHII", 0x80, (marker?0x80:0)│33, seq, ts, ssrc)` | `media.py:84-106`、`:18` | A |
| payload type | `33`（MPEG-TS），第二字节高位置 marker | `media.py:18`、`:109-127` | A |
| TS 约束 | 每包 payload 为 188 的整数倍且 ≤7×188=1316 B，每 188 B 首字节必须是 `0x47` | `media.py:18-20`、`:109-135` | A |
| 时间戳步进 | 实抓 `timestamp += 1920`/包；`ssrc = 0xDEADBEEF`（simulator 值） | `simulator.py:222-244` | A |
| 帧组装 | `MediaFrameBuffer` 校验 magic、攒满后切帧 | `media.py:51-72` | A |
| 解码 | ffmpeg：`-f mpegts … -vn -acodec pcm_s16le -ar 48000 -ac 2 -f s16le`，期望 48 kHz/2ch/2B | `media.py:167-214` | A |
| 低延迟 | `-flags low_delay -probesize 4096 -analyzeduration 0`；`PCM_READ_SIZE = 48000*2*2//50`（20 ms） | `media.py:29-37` | A |
| 连接拓扑 | 3 条 TCP：第 1 RTSP 控制、第 2 辅助、第 3 媒体；各 5 s 连接超时 | `receiver.py:339-345` | A |
| 媒体读取 | 每 32 KiB 读，切 `$` 帧→`decode_rtp_mpegts`→解码；首帧触发 `media_started` + NOTIFY | `receiver.py:355-374` | A |
| 控制服务 | TCP 8899，`asyncio.start_server`，每帧 16 KiB 读缓冲 | `receiver.py:37`、`:196-230` | A |

### 4.7 源码内文档断言（非源码事实）

| 断言 | 出处 | 说明 | 置信度 |
|---|---|---|---|
| 生产默认 TCP 8899，而 mDNS SRV 端口仍为观察到的 56666 | `vendor/castfabric/docs/plans/2026-08-26-openxiaocast-miplay-design.md:49-61` | 与源码一致（`mdns.py:20` vs `mdns.py:84`） | C |
| 控制路径 = 数字挑战→HMAC-SHA1→版本/设备/账号/mirrorMode/volume/state/heartbeat→setPlaySource→NUL 结尾 Open→3 条反向 TCP | 同上 `:63-78` | 与源码一致 | C |
| WFD 第 1 条 RTSP、第 2 条辅助、第 3 条 `$`+24bit+RTP；只收 pt 33；TS 188 对齐；48 kHz stereo s16le | 同上 `:80-96` | 与源码一致 | C |
| 称现代 Safety 帧“仅留作脱敏诊断” | 同上 `:78-80` | **与源码冲突**：`control.py:90-118` 已接入 `ModernSafetyReceiver` 并用于业务加密 | C |
| 参考 openMiPlay/MiPlayForWindows，但无许可未复制源码；实现来自观察行为 | `vendor/castfabric/docs/research/miplay-protocol-sources.md:10-23` | 解释本仓协议知识来源 | C |
| 真机联调需 UDP 5353、TCP 8899 与临时反向端口 | `vendor/castfabric/docs/testing/miplay-real-device-checklist.md:9` | 与源码一致 | C |

### 4.8 负证据（避免把不存在的东西写进实现）

| 常被误引的要素 | 本仓库检索结果 | 结论 |
|---|---|---|
| `lyra` / lyra AppData 结构 | 全仓 0 命中 | MiPlay appsData 实际是 `{"mico":{"device_id":<uuid>}}`（`mdns.py:30-49`），**无 lyra 字段** |
| `mediaInfoEx` | 全仓 0 命中 | 媒体信息字段为 `mTitle/mSourceName/mDeviceState`（`simulator.py:207-220`） |
| `SetMirrorKey` | 全仓 0 命中 | mirror 相关命令仅 `ADD_MIRROR 0x002E`、`GET_MIRROR_MODE 0x0034`（`protocol.py:51-54`） |
| PES 封装 / AES-128-CBC 媒体加密 | `PES` 命中均为 `types/responses` 子串；miplay 内无 PES 封装 | 媒体面 = MPEG-TS over RTP，**无 PES、无媒体层 AES**；AES-128-CBC 只用于 Safety 信封（`safety.py:81-115`） |
| u16 交织帧 / 5355 响应器 | `u16` 仅见无关文档；`5355` 2 处为 airplay1 大整数噪声 | 交织帧实际是 `$`+**24 bit 大端长度**（`media.py:44-48`）；无 5355 监听 |
| NOTIFY 5/6/7 编号 | 0 命中 | NOTIFY 载荷是 label+u8 值；起播两条 label 为 `first-audiopcm`、`state`（`control.py:150-159`） |

### 4.9 对照：castfabric 的 AirPlay 接收端（UxPlay Python 移植）

| 事实 | 精确值 | 证据 | 置信度 |
|---|---|---|---|
| `_airplay._tcp` TXT | `deviceid`（带冒号 MAC）、`features`、`flags=0x4`、`model=AirPort4,107`、`name`、`protovers=1.1`、`srcvers=105.1`、`pi=aa5cb8df-7f14-4249-901a-5e748ce57a93`、`pk=b077f0e1…6789`、`gcgl=0`、`gid=5dccfd20-b166-49cc-a593-6abd5f724ddb` | `vendor/castfabric/miair/airplay/mdns.py:79-96` | A |
| features 位 | `(1<<9)│(1<<14)│(1<<18)│(1<<19)│(1<<20)│(1<<22)│(1<<23)│(1<<27)` = `0x8DC4200`，格式 `0xLOW,0xHIGH` | `mdns.py:70-77` | A |
| `_raop._tcp` TXT | `ch=2,cn="0,1,2,3",et="0,1",sv=false,da=true,sr=44100,ss=16,vn=65537,tp=UDP,vs=105.1,am=AirPort4,107,sf=0x4,ft=<features>,md="0,1,2",pw=false,fn=<name>`；实例名 `<MAC去冒号>@<name>._raop._tcp.local.` | `mdns.py:103-125`、`:133-138` | A |
| OPTIONS | `Public: ANNOUNCE, SETUP, RECORD, PAUSE, FLUSH, FLUSHBUFFERED, TEARDOWN, OPTIONS, POST, GET, PUT, SETPEERSX, SETMAGICCOOKIE, GET_PARAMETER, SET_PARAMETER`；`Apple-Jack-Status: connected; type=analog` | `airplay/server.py:612-613` | A |
| fp-setup | 两轮：16 B 请求→142 B 响应；164 B 请求保存为 `_fp_keymsg`→32 B 响应 | `server.py:769-789` | A |
| ANNOUNCE | 解析 SDP `a=rsaaeskey:` / `a=aesiv:`，构造 FairPlayAES | `server.py:857`、`:851-882` | A |
| ALAC | `audio_format==0x2` 时用 ffmpeg `alac`，extradata 36 B magic cookie | `server.py:925-970` | A |
| RTP 重传请求 | 8 B：`80 D5 00 02 <start_seq u16> <count u16>` | `server.py:1097-1119` | A |
| RTCP | `0xd4` TIME_ANNOUNCE：rtp_ts@+4、NTP sec@+8、frac@+12、play_at_rtp_ts@+16；`0xd6` REXMIT_RESPONSE 载荷从 `data[4:]` 注入 | `server.py:1125-1168` | A |
| NTP 定时 | 32 B 请求（`[0]=0x80`、`[1]=0x52`、NTP 放 `[24:32]`），0xd3 应答；`NTP_EPOCH_OFFSET = 2208988800.0` | `server.py:1185-1269`、`:222` | A |
| 起播节拍 | PlaybackPacer 目标延迟 200 ms；jitter buffer 512 条（352 spf ≈ 4.1 s） | `server.py:123-177`、`:49-52` | A |
| 音量映射 | `dB = (volume-6)/94*28.125 - 28.125` | `speaker_airplay.py:196-205` | A |
| AirPlay1 兼容注释 | iTunes4Win 的 ANNOUNCE 以 rsaaeskey 结尾、不做 FPLY 认证 | `bitflags.py:77` | A |

---

## 5. 交叉核对

### 5.1 与其他草稿的关系

| 草稿 | 状态 | 与本文的关系 |
|---|---|---|
| `docs/drafts/20-miplay-implementations.md` | **不存在**（截至本文写作） | 无法比对；若后续出现，重点核对：8899/56666 端口、命令值表、Safety 通道是否被写入 |
| `docs/drafts/21-miplay-protocol.md` | **不存在** | 同上 |
| `docs/drafts/00-lead-ap1-notes.md` | 存在 | 主题为 AirPlay2 Web 逆向，无 MiPlay 内容；本文 §2/§3/§4.9 可补其 RAOP1/AP2 端点细节 |
| `docs/drafts/00-lead-ap2-notes.md` | 存在 | 同上；本文 §3.2 的 AP2 `/info` bplist 字段可补其配对/特性位 |

### 5.2 源内一致性冲突（已在表中标注）

| 冲突点 | 源码事实 | 文档/别处说法 | 采信 |
|---|---|---|---|
| Safety 通道用途 | `control.py:90-118` 接入并用于业务加密 | castfabric 设计文档 `:78-80` 称“仅留作脱敏诊断” | 源码（A） |
| appsData 结构 | `{"mico":{"device_id":...}}`（`mdns.py:30-49`） | 若其他草稿写 `lyra` AppData，则为其自身推断 | 源码（A） |
| 帧头语义 | 控制帧 `0x24`+`>BHHI`（9 B）；媒体帧 `0x24`+24 bit 长度（4 B） | 二者共用同一 magic，易误写为同一结构 | 源码（A），必须区分 |

---

## 6. 可直接用于实现的关键常量/序列

### 6.1 RAOP（AirPlay1）发送端

```
SETUP  Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=<n>;timing_port=<n>
SETUP  <- Transport: RTP/AVP/UDP;unicast;mode=record;control_port=<n>;timing_port=<n>;server_port=<n>
SETUP  <- Session: DEADBEEF
RECORD  RTP-Info: seq=<n>;rtptime=<NTP2TS(now)>
SDP     v=0 / o=iTunes <sid> 0 IN IP4 <local> / s=iTunes / c=IN IP4 <peer> / t=0 0
        m=audio 0 RTP/AVP 96
        a=rtpmap:96 AppleLossless
        a=fmtp:96 <chunk_len> 0 <sample_size> 40 10 14 <channels> 255 0 0 <sample_rate>
        a=rsaaeskey:<b64(RSA-OAEP-2048(key16))，去 '='>
        a=aesiv:<b64(iv16)，去 '='>
音频包  80 <60|E0> <seq_be16> <ts_be32> <ssrc_be32> <AES-128-CBC(payload)>
同步包  80 <54|64> 00 <00|07> <ts-latency_be32> <NTP 64bit> <ts_be32>
时间请求 80 D2 00 07 ...（32 B，发送时间在 [24:32)）
时间应答 80 D3 ...（[4:12) 回显、[12:20) 本地 NTP、[20:24) 发送时间）
重传请求 80 D5 00 02 <first_seq_be16> <count_be16>
重传应答 80 D6 + 完整 12 B RTP 音频包
延迟    latency = latency_frames + 11025（默认帧 352，默认 11025）
AP2     pair-verify: POST /pair-verify body=01 00 00 00 + X25519(32) + Ed25519(32)
        key=SHA512("Pair-Verify-AES-Key"+ss)[:16]  iv=SHA512("Pair-Verify-AES-IV"+ss)[:16]
        回复 body = 4×00 + AES-CTR(签名 64 B)  = 68 B
```

### 6.2 AirPlay2 接收端（来自 AirPlayServer 二进制，B 级）

```
端点  /info /pair-setup /pair-verify /fp-setup /pair-pin-start /pair-setup-pin
      /feedback /play /playback-info /server-info /setProperty /rate /reverse
方法  SETUP RECORD PAUSE FLUSH TEARDOWN OPTIONS GET_PARAMETER SET_PARAMETER
      POST GET PUT（Public 串 @0x51ae0）
SETUP plist 键  streams eiv ekey streamConnectionID audioFormat type
                timingPort dataPort eventPort controlPort
/info 模板      features=0x5A7FFEE6  model=AppleTV6,2  sourceVersion=220.68
                statusFlags=4  vv=2  deviceID=aa:54:01:af:c3:c1
                audioFormats[type=100/101, in/out=33554428]
                displays[{features:14,width:3440,height:1440,maxFPS:60,refreshRate:60}]
AP2 密钥串      Pair-Verify-AES-Key/IV、Pair-Setup-AES-Key/IV、AirPlayStreamKey/IV
```

### 6.3 MiPlay 控制/媒体面（A 级）

```
控制帧  24 <cmd_be16> <seq_be16> <len_be32> <payload>
挑战    12..17 位 ASCII 数字；应答 = HMAC-SHA1(md5("0.0.0.0").hexdigest(), challenge).hexdigest()
版本    SOURCE_VERSION_ACK = "2.1.5091615\0"；source 实测 "1.0.1123012\0"
设备    GET_DEVICE_INFO_ACK = {name, model:"castfabric.gateway", support:"audio", mirrorMode:"2"}
NOTIFY  len(label) + label + 0x03 + value(u8)；起播 first-audiopcm=1、state=2
Open    "wfd://<ipv4>:<port>?mirrorMode=1\0"
mDNS    _mi-connect._udp.local.  SRV 56666  TXT: name/version=65545/apps=[5]/appsData/dev=4/sec=2/flags=Ag==/idHash/commonData=0
appsData  b64( 81 00 len + [0x04,0x83][control_port_be16][(sha256(did)[0]&0xFC)|0x02][digest[1:6]] 0000 [25:]={"mico":{"device_id":"<uuid>"}} )
媒体帧  24 <len24_be> <payload>
RTP     80 <marker|33> <seq_be16> <ts_be32> <ssrc_be32> + MPEG-TS(<=7*188，每 188 首字节 47)
TS      ts += 1920/包；解码 48 kHz / 2ch / s16le
WFD     OPTIONS(Require: org.wfa.wfd1.0；wfd_timer_server_port: <ipv4-int>:<port>)
        GET_PARAMETER(CSeq2, text/parameters) -> wfd_video_formats/wfd_audio_codecs/wfd_client_rtp_ports
        SET_PARAMETER(CSeq3: wfd_audio_codecs: AAC 00000001 00 + wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play)
        SET_PARAMETER(CSeq4: wfd_trigger_method: SETUP)
        SETUP rtsp://<ip>/wfd1.0/streamid=0（CSeq2, Transport: RTP/AVP/TCP;interleaved=0-1）
        PLAY  rtsp://<ip>/wfd1.0/streamid=0（CSeq3, Session）
        TIME_OFFSET（CSeq5, TimeOffset: <us>）
Safety  0x1E 信封；AES-128-CBC + CRC32/MPEG-2(0x04C11DB7) 头；key=auth_key[:16]，iv=auth_key[16:]
```

---

## 7. 证据缺口与后续建议

| 缺口 | 影响 | 建议 |
|---|---|---|
| AirPlayServer 无源码、字符串以外的控制流不可见 | AP2 `/info`、`/play`、SETUP 的字段语义只能到 B 级 | 用 AirPlay2 发送端真机抓包对照；或用 REA 反编译 `airplay2dll.dll` 复核（超出本任务范围） |
| MiPlay 无官方协议文档 | 命令值/字段名来自社区实现与 simulator 实抓 | 真机抓包验证 §4.2 的 ACK 语义与 mirrorMode 取值 |
| `wfd_timer_server_port` 的 ipv4 整数编码只在 simulator 出现 | 可能仅联调环境使用 | 真机抓包确认是否必须携带 |
| Safety 出站 IV 用 key 属“原生怪癖” | 实现必须同时兼容两种 IV | 保留 `type-2`/`type-1` 双候选逻辑（`safety.py:151-157`） |
| 多设备同步仅 libraop 的 NTP 文件方案 | 无法覆盖 RAOP2/PTP | 若上游发送端为 Apple 设备，需另找 AP2 timing 证据（`airplay/server.py:1185-1269` 的 0x52/0xd3 仅 AP1） |
| 20/21 草稿未出现 | 交叉核对不完整 | 待 lead 汇总时补做差异比对 |
```
