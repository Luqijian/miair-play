# P12 标准 AP2 audio-only 发送端实现设计

> 状态：设计稿（D1=B 决策的落地方案）。**本文只做设计，不改任何代码**。
> 范围：标准 AP2 audio-only（HAP 配对 + 加密 RTSP + ChaCha20-Poly1305 音频 AEAD）。
> 明确不支持：MFi / FairPlay 内容、视频 URL / buffered 的 DRM 路径、镜像、AirPlay 1 兼容路径（无开源 FairPlay 实现，报告 02 §11.2、审计稿 §3.1-B）。
>
> **置信度约定**
> - **A**：本项目代码可核实、真机实测，或 ≥2 个独立开源实现一致。
> - **B**：权威报告与开源实现交叉印证，但本项目未实测。
> - **C**：单一来源或合理推断，须实验确认。
> - **D**：未验证 / 无标准 / 存疑 / 依赖外部条件（必须标注，不得当事实使用）。
>
> 来源简写：`报告02 §x` = `docs/02-airplay-protocol.md`；`实现01 §x` = `docs/01-airplay-implementations.md`；`计划 §x` = `docs/plan/architecture-review-and-refactor-plan.md`；`审计 §x` = `docs/plan/drafts/01-audit-crypto-wire.md`。

---

## 1. 目标与边界

D1 决策从"A（冻结私有兼容）"升级为 **B（标准 audio-only）**（计划 §7.1 / §P12）。D1=B 的原文要求：按报告 02 §5–§7 实现 HAP / 加密 RTSP / 未压缩 ALAC / 音频 AEAD / `GET /info` / event channel / SETPEERS；验收对象为"非 Apple 的严格 AP2 接收端"，**且需先确认该接收端存在**（计划 §P12）。

交付物边界：

- 新增 `miaird/src/audio/ap2_std/` 模块树；保留现有 `audio/ap2.rs` 私有兼容路径不动，用 Cargo feature 与运行时开关双门控（计划阶段总览 P12 回滚 = 文档/开关，计划 §P12 表）。
- 只覆盖 **realtime type 96（未压缩 ALAC）** 为首个可用闭环；**buffered type 103（AAC）** 与 **SETPEERS 多房间** 列为后续阶段（本报告 §7.2 / §9，计划 §7.1 中 D3 暂缓项）。
- 音频输入契约沿用现有 `mpsc::Receiver<Vec<u8>>`（48 kHz PCM）与 `watch::Receiver<OutputCtrl>`（报告 02 §7.2，`mod.rs`）。

---

## 2. 现状 vs 标准 AP2 逐项差距

| 维度 | 现状 `audio/ap2.rs`（759 行） | 标准 AP2 audio-only 要求 | 来源 | 置信度 |
|---|---|---|---|---|
| **配对** | 单向 pair-verify：`step1=[1,0,0,0]‖curve_pub32‖ed_pub32`；响应须 96B 但只取 `[..32]` 当 peer pub，**不校验 Ed25519 签名**；`step2=4×00‖AES-CTR(sign(...))`；`pv_key/iv=SHA512("Pair-Verify-AES-Key/IV"‖shared)[:16]`，CTR 从 `IV+4` 起；随后 `/fp-setup` 发两个固定常量并丢弃响应（`:220-268`）。无 pair-setup、无 SRP、无长期身份。 | HAP TLV8（1B type + 1B len + value）；**pair-setup M1–M6** 用 SRP-6a 3072-bit / SHA-512 / PIN 3939 建身份；**pair-verify M1–M4** 每会话做 X25519 ECDH + 双向 Ed25519 签名校验 + HKDF-SHA512。Transient = 只做 setup（EncryptionKey = SRP shared secret）；normal = setup+verify（EncryptionKey = SessionKey）。 | 代码 `ap2.rs:220-268`；报告02 §5.2（`:386-434`）；实现01 §5.1/§5.2；审计 S1-2 | 现状 A / 标准 B |
| **RTSP 加密** | 全程明文；头含 `Active-Remote: A1B2C3D4E5F60718`、`User-Agent MiAirPlay/0.3`、`X-Apple-Device-Name`；头+body 一次 `write_all`（审计 §①）。无 ChaCha、无 HKDF Control-Key、无双向 counter。 | 配对完成后**整条 RTSP 必须加密**（sender-cpp 实测：不加密约 1 ms 断开）。帧 = `[2B LE len N][cipher N][16B tag]`，N≤1024 可拆多帧；AAD = 2B 长度前缀本身；nonce = `4×0x00 ‖ uint64 LE counter`（从 0 每帧 +1）；C→S / S→C 双向独立 key+counter。 | 报告02 §5.3（`:436-464`）；实现01 §5.1；审计 S1-2 | 现状 A / 标准 B |
| **GET /info** | 无。直接 `OPTIONS /` → pair-verify+fp → `ANNOUNCE` SDP L16/44100/2。 | 先 `GET /info`，body = bplist `{qualifier:["txtAirPlay"]}`；200 返回 `audioLatencies` / `features` / `initialVolume` / `statusFlags` / `pi` / `name` / `sourceVersion` 等。第二次**无 body** `GET /info` 取 `initialVolume`。`SETUP` 前必须 `GET /info`，否则失败。 | 报告02 §6.1/§6.2/§6.4①；实现01 §5.3 | B |
| **SETUP** | `ANNOUNCE` SDP + 两个固定 hex plist（176B / 119B），`SETUP#2={spf:1024, ct:0, audioFormat:0, type:96}`，**无 `shk`/latency 字段**；`control_port=7002`/`data_port=7003` 硬编码；不读响应端口（审计 S2-4/S2-5）。 | 两次 `RTSP SETUP rtsp://host/<sessionId>`（不是 `POST /setup`，404）。#1 会话体含 `deviceID/sessionUUID/timingPeerList/timingProtocol/macAddress/model/osName/sourceVersion/ekey/eiv/et/...`；读 `eventPort`（须立即连）/ `timingPort`。#2 `streams[]={type:96, ct:2, audioFormat:0x40000, spf:352, shk:32B, controlPort, latencyMin/Max, isMedia}`；读响应 `streams[].dataPort/controlPort`。 | 报告02 §6.3/§6.4①③⑨/§7.2；实现01 §5.1/§5.2/§5.3；审计 S2-5 | A（现状）/ B（标准） |
| **AEAD 音频** | UDP `[0x80,0x56]` + `seq`+`ts`+SSRC(`MAP1`) + AES-128-CBC(frame, key, 固定 EIV=0..15)，4096B/帧（1024 样本 × 4B）L16，无 tag / nonce；`audio_key=SHA512(FAIRPLAY_DERIVED_KEY‖shared)[:16]`（`:373-421`）。 | ChaCha20-Poly1305（RFC7539）：`[12B RTP 头][ciphertext][16B tag][8B nonce tail]`；AAD = `Timestamp(4B)‖SSRC(4B)` = RTP 头 `offset 4..12`；nonce = `4×0 ‖ tail8`（tail 逐包递增）；key = `shk`(32B)。**顺序是 tag 后 nonce**（报告 §11.2 更正，旧表写反）。buffered/realtime 同 AEAD，区别在承载。 | 报告02 §5.4/§7.2/§11.2；实现01 §5.2；审计 §3.1-B | 现状 A / 标准 B |
| **event channel** | 无。 | TCP 连 `eventPort`，用 **Events-Salt** 派生双向 key；解密接收端推来的加密 `POST /command`（`updateInfo`）并回**极简 200**，兼作 keep-alive；不回则约 25–30 s 拆会话。 | 报告02 §5.3/§6.1/§6.4⑤；实现01 §5.1/§5.2 | B |
| **同步 / 时钟** | 每 2 s 向硬编码 control_port 发 20B `PT=0xD4 seq=0` sync；无 NTP/PTP 协商。 | `timingProtocol:"NTP"` + `timingPort`/`timingPeerInfo`（sender-cpp/pyatv 路径）；或 PTP（feature bit 41）UDP 319/320 双绑，接收端通常 grandmaster，同机仅一个进程可绑。RTCP 私有 PT 211/212/213/214/215 做时间请求/应答/重传/通告。 | 报告02 §6.3/§7.4/§7.5；实现01 §5.1/§3.9；审计 S3-6 | B（NTP 路径）/ C（细节） |
| **元数据 / 控制** | `SET_PARAMETER` DMAP / `volume` / `progress` / `image/*`；`volume_to_db(p)=0→-144, else 20log10(p/100)`；500 ms 轮询 `web::media_info`。 | 文本 `application/x-dmap-tagged` 或 bit50 bplist NowPlaying；封面 `image/jpeg`；进度 `progress:start/curr/end`（绝对 RTP ts）；音量 dB；事件走加密 event channel。`POST /feedback` 必须 `RTSP/1.0`。200 OK 必须极简——多加 `Audio-Latency:0`/`Content-Length:0` 会"连接正常但静音"。 | 报告02 §8.1/§6.4⑥⑦；实现01 §5.2 | B |

> 差距根因：审计 S1-1/S1-2 已定性——当前"AP2"是 RAOP 风格 + 假 FairPlay 的私有兼容路径，仅对特定第三方接收器（Airplay2OnWindows）工作；`mod.rs:1,34-49` 注释自述真机需 pair-setup + 真 FairPlay 而本桥不支持。**现状 A，标准 B**。

---

## 3. 标准 AP2 audio-only 完整状态机

### 3.1 七步配方总览（实现01 §5.1 `airplay2-sender-cpp`，A；报告02 §6.1，B）

| 步 | 阶段 | 网络动作 | 关键产物 | 失败即止条件 |
|---|---|---|---|---|
| 1 | 发现 | mDNS 查 `_airplay._tcp`，读 TXT（`features` 含 AP2 / 模型等） | host:7000 + TXT | 无 TXT → 退回 AP1 |

| 2 | 配对 | TCP:7000；`POST /pair-setup`（M1–M6，TLV8 SRP）→ 可选 `POST /pair-verify`（M1–M4） | `EncryptionKey`（RTSP 用）、`shared_secret`（音频 `shk` 用） | 签名校验失败 → 中止 |
| 3 | 切加密 | 之后所有 RTSP 请求/响应走 ChaCha20-Poly1305 帧 | 双向 `Control-Write/Read-Encryption-Key` + 各自 counter=0 | 对端仍收明文 → 约 1 ms 断（B） |
| 4 | GET info | `GET /info` body `{qualifier:["txtAirPlay"]}` | `audioLatencies`/`features`/`initialVolume` | 非 200 → 中止 |
| 5 | 会话 SETUP | `SETUP rtsp://host/<sessionId>` body 设备信息 + timing | 响应 `eventPort`/`timingPort` | 无 `eventPort` → 中止 |
| 6 | 事件 + RECORD | TCP 连 `eventPort`；`POST /pair-verify` 无 → 解密 `POST /command` 回极简 200；`GET /info`（无 body）取音量；**`RECORD`** | 加密 event channel 就绪 | 事件通道未连就发 RECORD → 500（B） |
| 7 | 流 SETUP + 推流 | `SETUP rtsp://host/<sessionId>` body `streams[{type96,...}]`；读 `dataPort/controlPort`；`SET_PARAMETER volume`；发未压缩 ALAC RTP（AEAD）；周期 `POST /feedback` + event keep-alive | 音频流 | 端口硬编码 → 静音（A） |

收尾：`FLUSH` → `TEARDOWN {streams:[...]}` = 暂停保留流；`TEARDOWN {}` = 结束销毁流（报告02 §6.1/§6.4⑨，B）。

### 3.2 HAP transient pairing 与 pair-verify 的选择

- **TLV8**：`type(1B) ‖ len(1B) ‖ value(len)`；数据用 TLV8 序列，支持分片（报告02 §5.2，B）。
- **pair-setup M1–M6**（报告02 §5.2，B）：SRP-6a 组 3072-bit / SHA-512 / PIN `3939`；M5/M6 加密子 TLV key = `HKDF-SHA512(SRP shared secret, salt="Pair-Setup-Encrypt-Salt", info="Pair-Setup-Encrypt-Info", 32B)`，nonce 为字符串 `"PS-Msg05"`/`"PS-Msg06"`（12B，报告02 §5.2 标签表，B）；Controller/Accessory 签名用 `"Pair-Setup-Controller-Sign-Salt"` / `"Pair-Setup-Accessory-Sign-Salt"` 系列，LTPK/LTSK 由 Ed25519 生成。
- **pair-verify M1–M4**（报告02 §5.2，B；实现01 §5.1，A）：X25519 临时密钥 ECDH → `SessionKey`；子 TLV key = `HKDF(SessionKey, salt="Pair-Verify-Encrypt-Salt", info="Pair-Verify-Encrypt-Info", 32B)`，nonce `"PV-Msg02"/"PV-Msg03"/"PV-Msg04"`；**必须双向校验 Ed25519 签名**（现状缺此项，审计 S1-2）。
- **两种模式**（报告02 §5.2，B）：
  - `Mode::Transient`：只做 pair-setup，不持久化身份，`EncryptionKey = SRP shared secret`；`shk = SHA-512(SRP shared secret)[:32]`（owntone `AIRPLAY_AUDIO_KEY_LEN=32`，实现01 §5.3，A）。
  - `Mode::Paired`：pair-setup + pair-verify，`EncryptionKey = SessionKey`；`shk = SessionKey[:32]`（实现01 §5.1/§5.2，A/B）。
  - **D**：transient 下 RTSP 的 `EncryptionKey` 是否也需先 `SHA-512` 再 HKDF，实现间存在口径差异；须用 pyatv golden vectors 与抓包定案，不得凭推断实现。
- 默认选 `Paired`（sender-cpp 路径，对 ATV/HomePod 更稳）；接收端不支持时由开关切 `Transient`（**D**：切换条件需实测）。

### 3.3 加密 RTSP 帧格式（报告02 §5.3，B；实现01 §5.1，A）

```text
frame = uint16_le(N) ‖ ciphertext(N bytes) ‖ poly1305_tag(16 bytes)
        总长 = 2 + N + 16        N ≤ 1024（超过拆多帧；对端按 length 独立解密）
AAD    = 那 2 字节长度前缀本身（含在 ciphertext 之外，不重复）
nonce  = 0x00 0x00 0x00 0x00 ‖ uint64_le(counter)     counter 从 0 起，每帧 +1
key(C→S) = HKDF-SHA512(EncryptionKey, "Control-Salt", "Control-Write-Encryption-Key", 32)
key(S→C) = HKDF-SHA512(EncryptionKey, "Control-Salt", "Control-Read-Encryption-Key", 32)
counter(C→S) 与 counter(S→C) 独立维护；event channel 用 Events-Salt 同构派生。
```

- event 方向互换：发送端**解密** eventIn 用 `Events-Write-Encryption-Key`，**加密** eventOut 用 `Events-Read-Encryption-Key`（报告02 §5.3，B）。
- `type:130`（MRP）另开加密 DataStream TCP，key = `DataStream-Salt` + `DataStream-Output/Input-Encryption-Key`（报告02 §5.3，B）；audio-only 首版不实现。
- 实现注意：`aead::Aead::encrypt()` 返回 `ciphertext‖tag`，需按末 16B 拆开拼帧；解密反向（**C**，由 crate API 决定，须单测验证）。

### 3.4 `GET /info`（报告02 §6.2，B）

```text
GET /info RTSP/1.0
CSeq: <n>
Content-Type: application/x-plist
Content-Length: <bplist 长度>

bplist { qualifier: ["txtAirPlay"] }
```

响应（200 bplist）关键字段：`audioLatencies[]`（`{inputLatencyMicros, outputLatencyMicros, audioType?}`，实测 `outputLatencyMicros=400000`）、`features`、`deviceID`、`pi`、`name`、`model`/`manufacturer`/`sourceVersion`/`sdk`（如 `AirPlay;2.0.2`）、`statusFlags`（bit17 `ReceiverSessionIsActive`，SETUP 置位 / TEARDOWN 清）、`keepAliveLowPower`、`keepAliveSendStatsAsBody`、`initialVolume`（第二次无 body GET 才返回，dB；`-144` 静音，`-120`/`-100` 常见）、`txtAirPlay`/`txtRAOP`（请求 qualifier 时回）。**解析失败即报错，不得静默降级**（审计 S2-3 教训，A）。

### 3.5 SETUP #1（会话）与 event channel（报告02 §6.3/§6.1，B）

- 请求：`SETUP rtsp://<host>/<sessionId> RTSP/1.0`，body bplist 含 `deviceID, model, name, osName, osVersion, osBuildVersion, sourceVersion, sessionUUID(UUID v4), groupUUID, groupContainsGroupLeader, isMultiSelectAirPlay, senderSupportsRelay, macAddress, ekey(et=0 时省略), eiv(16B), et(常见 0), timingPeerInfo, timingPeerList([{Addresses:[IPv4,IPv6], ID, SupportsClockPortMatchingOverride}]), timingProtocol`。
- 响应：`eventPort`、`timingPeerInfo`、`timingPort`（NTP 模式给出；PTP 模式为 0）。
- **必须立刻 TCP 连 `eventPort`**，否则 RTSP 后续不再继续（报告02 §6.4②，B）。event channel 上用 §3.3 的 Events-Salt 帧格式：解密收到的 `POST /command`（`updateInfo`）→ 回**极简 200**；同时每 ~20 s 主动发一次轻量 command 保活（间隔 **C**，sender-cpp/owntone 实测约 25–30 s 拆会话）。
- sessionId 由发送端生成并贯穿 #1/#2/RECORD/FLUSH/TEARDOWN（**C**，从 RTSP URI 语义推断）。

### 3.6 RECORD 顺序（报告02 §6.1/§6.4②，B；实现01 §5.3 owntone `airplay.c:4166-4234`，A）

```text
SETUP#1 → eventPort 已连 → [GET /info 无 body 取 initialVolume] → RECORD → SETUP#2 → SET_PARAMETER(volume) → RTP
```

两派（owntone：SETUP→RECORD→SETPEERS→SETUP(stream)；sender-cpp：event→RECORD→stream）一致点：**RECORD 必须在 stream SETUP 之前、event channel 已连之后**。顺序错 → `RECORD 500` / `FLUSH 455`。

### 3.7 SETUP #2（stream）与音频格式（报告02 §6.3/§7.2，B）

```text
streams[0] = {
  type: 96,               // realtime；buffered 为 103（首版不做）
  ct: 2,                  // ALAC（1=LPCM, 2=ALAC, 4=AAC, 8=AAC-ELD, 32=OPUS）
  audioFormat: 0x40000,   // ALAC / 44100 / 16-bit / 2ch
  audioMode: "default",
  shk: <32B>,             // §3.2 派生，因 RTSP 已加密故明文放这里
  spf: 352,               // 44.1k 时 352 帧/包 ≈ 7.98 ms；48k ≈ 7.33 ms
  isMedia: true,
  latencyMin: 11025, latencyMax: 88200,   // pyatv 取值（实现01 §5.2，A）
  controlPort: <本地 UDP>,
  supportsDynamicStreamID: false
}
响应 streams[0] = { controlPort, dataPort, type }   // 必须用响应端口，禁止硬编码 7002/7003
```

**未压缩 ALAC 帧布局**（报告02 §7.2，B）：`3bit stereo-CPE=1, 4bit0, 12bit0, 1bit hasSize=0, 2bit0, 1bit isNotCompressed=1, 352×{L16,R16}=1408B, 3bit END=7, byte-align`。realtime 必须发未压缩 ALAC（不是 L16，不是 AAC）。

### 3.8 音频 RTP AEAD（报告02 §5.4/§11.2，B；实现01 §5.2 pyatv，A）

```text
packet = RTP_header(12B) ‖ ciphertext ‖ tag(16B) ‖ nonce_tail(8B)
AAD    = RTP_header[4..12] = Timestamp(4B) ‖ SSRC(4B)
nonce  = 0x00×4 ‖ nonce_tail(8B)，tail 逐包 uint64 递增（大端尾部语义，与 pyatv nonce[-8:] 一致）
key    = shk（32B）
```

- `ciphertext = ChaCha20-Poly1305.encrypt(key, nonce, aad, pcm_alac_payload)`；crate 返回已含 tag，故 `packet = header ‖ encrypted ‖ nonce_tail`，其中 `encrypted` 末 16B 即 tag（实现01 §5.2，A）。
- RTP 头：`V=2, PT=96, seq++, timestamp += 352`（44.1 kHz 时基），SSRC 随机固定。
- realtime = UDP 一包一 RTP 到响应 `dataPort`；buffered(103) = RTP over TCP 每包前 `uint16 大端`长度前缀（报告02 §7.3，B）。
- 节流策略可复用现有 `PACE_LEAD_SECONDS` / `MAX_PENDING_BYTES` 机制（`ap2.rs:373-421`，A），但时钟基准改为 NTP `timingPort` 对齐（**C**）。

### 3.9 保活与终止

- `POST /feedback` 用 **`RTSP/1.0`**（不是 `HTTP/1.1`），周期 **C**（现有 500 ms 轮询可复用）。
- 每个 200 响应体必须极简：`RTSP/1.0 200 OK\r\nServer:...\r\nCSeq:<n>\r\n\r\n`（报告02 §6.4⑦，B）。
- 关闭顺序：停 RTP → `FLUSH` → `TEARDOWN {streams:[...]}`（暂停保留流）或 `TEARDOWN {}`（结束）→ 关 event TCP → 关 RTSP TCP → 清零所有 nonce counter（报告02 §6.1，B）。

---

## 4. 拟新增 Rust 模块划分

路径：`miaird/src/audio/ap2_std/`（与 `ap2.rs` 并列；不修改后者）。

| 模块 | 职责 | 关键函数签名（提案） | 来源 / 置信度 |
|---|---|---|---|
| `mod.rs` | 模块出口、`feature="ap2_std"` 门控、协议常量（HKDF 标签、PT、SPf、端口 7000）、`Error` 枚举 | `pub async fn run_ap2_std_output(target:&str, pcm_rx:mpsc::Receiver<Vec<u8>>, ctl:watch::Receiver<OutputCtrl>) -> Result<(), Ap2Error>;` | 对齐 `ap2.rs:502` / `mod.rs` API，A |
| `hap.rs` | TLV8 编解码；SRP-6a-3072/SHA-512 pair-setup M1–M6；X25519+Ed25519 pair-verify M1–M4；双向签名校验；HKDF 派生 | `pub fn tlv8_encode(items:&[(u8,&[u8])]) -> Vec<u8>;` / `pub fn tlv8_decode(buf:&[u8]) -> Result<Vec<(u8,Vec<u8>)>,Ap2Error>;` / `pub async fn pair_setup(stream:&mut TcpStream, mode:PairMode) -> Result<Pairing,Ap2Error>;` / `pub async fn pair_verify(stream:&mut TcpStream, pairing:&Pairing) -> Result<SessionKeys,Ap2Error>;` / `pub fn derive_control_keys(ek:&[u8], salt:&str) -> ([u8;32],[u8;32]);` | 报告02 §5.2；实现01 §5.1/§5.2；B |
| `rtsp_crypto.rs` | 加密 RTSP 帧封/解封、双向 counter、event channel 帧、极简 200 帧 | `pub struct RtspCrypto { write_key:[u8;32], read_key:[u8;32], w_ctr:u64, r_ctr:u64 };` / `pub fn encrypt_frame(&mut self, plain:&[u8]) -> Result<Vec<u8>,Ap2Error>;` / `pub fn decrypt_frame(&mut self, frame:&[u8]) -> Result<Vec<u8>,Ap2Error>;` / `pub async fn send_request(&mut self, s:&mut TcpStream, req:&RtspRequest) -> Result<RtspResponse,Ap2Error>;` | 报告02 §5.3；实现01 §5.1；B |
| `plist.rs` | 最小 bplist writer/reader（dict/array/string/int/data/bool/uid 子集），未知键跳过 | `pub fn to_bplist(v:&PlistValue) -> Vec<u8>;` / `pub fn from_bplist(buf:&[u8]) -> Result<PlistValue,Ap2Error>;` / `pub enum PlistValue { Str(String), Int(i64), Data(Vec<u8>), Array(Vec<PlistValue>), Dict(BTreeMap<String,PlistValue>), Bool(bool) }` | 报告02 §6.2/§6.3；实现01 §5.2；C（最小子集为设计取舍） |
| `alac.rs` | 未压缩 ALAC 帧封装（头位布局 + 352 帧 L/R 交织 + END） | `pub fn pack_uncompressed_alac(pcm_stereo_s16le:&[u8]) -> Result<Vec<u8>,Ap2Error>;`（输入恰 1408B） | 报告02 §7.2；B |
| `aead.rs` | 音频 RTP AEAD 封装、AAD/nonce 构造、包尾顺序 | `pub struct AudioAead { key:[u8;32], nonce_tail:u64, seq:u16, ts:u32, ssrc:u32 };` / `pub fn seal(&mut self, alac_payload:&[u8]) -> Result<Vec<u8>,Ap2Error>;` | 报告02 §5.4/§11.2；实现01 §5.2；B |
| `sender.rs` | 状态机、CSeq、7 步配方编排、event keep-alive 任务、OutputCtrl 消费、元数据/音量/进度/封面、TEARDOWN | `enum Phase { Discover, Pair, SetupSession, EventReady, Record, SetupStream, Streaming, Flushed };` / `async fn drive(&mut self, ...) -> Result<(),Ap2Error>;` | 报告02 §6.1；实现01 §5.1/§5.3；B |

### 4.1 依赖 crate 与 vendoring 评估

现有（`Cargo.toml`，A）：`aes-gcm 0.10`, `aes 0.8`, `hkdf 0.12`, `hmac 0.12`, `sha1`, `sha2`, `md-5`, `base64`, `uuid`, `rand`, `tokio`, `x25519-dalek=2.0.1(static_secrets)`, `ed25519-dalek=2.1.1`。`rust-version = 1.83`，edition 2021；`.cargo/config.toml` 把 crates-io 替换为 `vendor/crates`（171 crates），`resolver.incompatible-rust-versions = "fallback"`。

需新增（审计 §3.2，C/D）：

| 用途 | 候选 | vendor 增量 | MSRV / 风险 | 决策 |
|---|---|---|---|---|
| ChaCha20-Poly1305（RTSP + 音频共用） | `chacha20poly1305 0.10.1` | ~6–8 crate：`chacha20 0.9`, `poly1305 0.8`, `universal-hash 0.5`, `crypto-common`, `cpufeatures` 等；`aead`/`cipher`/`zeroize` 已在 vendor | MSRV 1.60（1.83 实测待验证，**D**） | **首选**；联网机 `cargo vendor --locked` 追加 + `.cargo-checksum.json` + 离线 `cargo build --offline --locked` |
| SRP-6a 3072/SHA-512 | `srp 0.6.x`（+ `num-bigint` 等 4–5 crate） | 4–5 crate | 是否内置 HAP 3072/SHA-512 组**未核实（D）** | 先评估；不兼容则**手写 SRP-6a**（仅用 `num-bigint` + 已有 `sha2`/`hmac`），以 pyatv golden vectors 对齐 |
| bplist 编解码 | 手写最小子集（本设计）或 vendor `plist 1.x` | 手写 0；`plist` 闭包未知（含 serde/quick-xml/time 等，**D**） | 未知需实测 | **首选手写**：只需写请求 + 读已知响应键，且现状已硬编码 hex plist；未知 TLV/key 一律跳过（审计 §S2-3 反向教训） |

硬约束（计划 §7.10）：新增依赖必须 vendoring + 兼容 rust 1.83；**不引入 GPL**（PlayFair 路线排除）。错误类型用手写枚举，不新增 `thiserror`/`anyhow`/`proptest`（vendor 均无，审计 §3.2）。

---

## 5. 与现有 OutputCtrl 控制语义对接

沿用 `audio/mod.rs` 的 `OutputCtrl{epoch, volume:Option<u32>, paused, stop}` + `watch` + epoch 去重（A）。`run_ap2_std_output` 签名与 `run_ap2_output` 一致，调用方（probe/decide/auto）不改。

| 控制 | 现有 `ap2.rs` 行为 | 标准路径映射 | 备注 |
|---|---|---|---|
| `stop` | `break` 循环 → `TEARDOWN /stream` 空 body | 停 RTP → `TEARDOWN {}`（空 body 销毁流）→ 关两路 TCP → counter 归零 | 报告02 §6.4⑨，B |
| `paused` | `clear pending` + `set_volume(0)` 静音 + 停帧 | `FLUSH` → `TEARDOWN {streams:[...]}`（**保留流**），停 RTP 但保 RTSP/event；`epoch` 不变 | 报告02 §6.1，B；`mod.rs` watch epoch A |
| `resume` | `applied_volume=None` 重锚 | 重锚 RTP `timestamp`（继续累加或按 NTP 重算，**C**）+ 重发 `SET_PARAMETER volume`；暂停超过 event 保活阈值（~25 s）则重建 event channel | 报告02 §6.4⑤，B |
| `ctl_volume` | `set_volume(p)` via `volume_to_db` | `SET_PARAMETER volume: <dB>`；`p=0 → -144` | 音量曲线冲突：报告05 为 `-30*(1-v/100)`，计划 §3.2 倾向 P9 实测校准；**首版保留现有 20log10（C）** |
| 元数据 | 500 ms 轮询 `web::media_info` → DMAP / progress / artwork | 同载体（DMAP 或 bit50 bplist NowPlaying；封面 `image/jpeg`；进度用绝对 RTP ts），但全部经**加密 RTSP** | 报告02 §8.1，B |
| 音频输入 | 48 kHz PCM → `Resampler` → 44.1 kHz → 4096B L16 | 48 kHz → 44.1 kHz（复用 `Resampler`）→ 按 352 帧切块 → `pack_uncompressed_alac` → `AudioAead::seal` → UDP | 报告02 §7.2，B；`mod.rs` Resampler A |

门控策略：Cargo feature `ap2_std` 默认 **off**；运行时 `MIAIR_AP2_STD=1` 且 `probe_ap2_std()` 通过才走新路径，否则保持 `run_ap2_output` 私有兼容路径（审计 §3.1-A 的隔离建议，A）。这样 P12 回滚 = 关 feature / 删文档，不触碰主源码（计划阶段表，A）。

---

## 6. 验收方案

### 6.1 候选接收端对比与选择

| 候选 | AP2 realtime ALAC(type96) | Linux x86_64 | 许可 | 结论 |
|---|---|---|---|---|
| **shairport-sync 5.6+** | ✅（realtime ~2 s / buffered，ALAC/AAC，44.1/48k，实现01 §3.1 A） | ✅ 原生 | 逐文件混合 `NOASSERTION`（`alac.c` all rights reserved、`nqptp` 头 GPL、`rtsp.c` MIT），实现01 §3.1 A | **首选**（唯一同时满足"生产级 + realtime ALAC + Linux 原生 + 活跃维护"） |
| goplay2 | ❌ 仅 buffered AAC（实现01 §3.9 A） | ✅ | Apache-2.0 最干净 | 仅作 buffered-103 专项补充，**不能验收本设计的 type96 主路径** |
| shairplay-rust | ✅ 全支持但溯源风险（实现01 §6.1） | ✅ | LGPL | 源码对照，不作首验收 |
| airplay2-receiver | 有 FairPlay v3（实现01 §6.1） | ✅ | **无 LICENSE，只能读不能抄**（实现01 §7.1 A） | 只读参考 |

**前置门（D）**：计划 §P12 明确"验收对象=非 Apple 的严格 AP2 接收端，需先确认存在"。必须先实跑 shairport-sync 5.6+ 确认它接受我们的 `timingProtocol:"NTP"` + realtime ALAC 组合；若其分支只走 PTP，则需按报告02 §7.5 处理 319/320 独占（同机只能一个进程绑）。**若前置门失败，P12 不能宣告完成，退回 D1=A 或调整设计。**

### 6.2 部署方式（示例，具体参数以发行版 README 为准，**D**）

```bash
# 联网/构建机：独立账号安装 shairport-sync ≥5.6.3（启用 AP2 + ALAC + pipe/stdout backend）
# 配置项（示意）：rtsp_port = 7000；output_backend = pipe/stdout；关闭不需要的 AirPlay 1 端口以免混淆
# 若启用 PTP：确认 UDP 319/320 无其他进程（如 nqptp 自身）占用；或按设计用 NTP timingPort 分支
shairport-sync -c /etc/shairport-sync.conf --ap2 -v   # 日志开到 debug 抓取 RTSP/TLV8
# 在同一 Linux x86_64 主机运行 miaird，target 指向 127.0.0.1:7000，MIAIR_AP2_STD=1
```

抓包：`tcpdump -i lo -w ap2.pcap port 7000 or udp port 319 or udp port 320`；用 tshark 解密需从日志取 shk（仅调试构建，审计 S2-6 禁止生产打印密钥）。

### 6.3 验收清单

- [ ] **V1 配对**：抓包可见 `pair-setup` M1–M6 与 `pair-verify` M1–M4；签名校验失败时主动中止（代码可核实 A）；`shared_secret` / `shk` 不进日志。
- [ ] **V2 加密 RTSP**：无明文 `GET/SETUP/RECORD`；首帧 nonce counter=0；拆帧 N≤1024；AAD=长度前缀；双向 counter 独立。
- [ ] **V3 GET info**：请求 qualifier=`txtAirPlay`；正确解析 `audioLatencies`/`initialVolume`；第二次无 body GET 成功。
- [ ] **V4 SETUP/RECORD 顺序**：#1→eventPort 已连→RECORD→#2；无 500/455；响应 `dataPort/controlPort` 被实际使用（无 7002/7003 硬编码）。
- [ ] **V5 音频 AEAD**：shairport-sync 解码**未压缩 ALAC** 输出 440 Hz 探测音，比值 ≈1.0000（沿用 classic 验收法，实现01/classic.rs 注释 A）；包尾为 tag16 + nonce8（报告 §11.2）。
- [ ] **V6 event keep-alive**：≥60 s 不断会话；注入伪造 `POST /command` 能解密并回极简 200。
- [ ] **V7 控制语义**：pause→`FLUSH`+`TEARDOWN{streams}` 后恢复有声；stop→`TEARDOWN{}`；音量 `SET_PARAMETER` 生效；进度/封面/DMAP 元数据到达接收端输出。
- [ ] **V8 回滚**：`MIAIR_AP2_STD=0` 或关闭 feature 后，私有 `ap2.rs` 路径行为与 P12 前完全一致（golden vectors `ap2.rs:673-758` 通过）。

---

## 7. 分步骤实施计划（每步含可验证标志 + 回滚点）

| 步 | 工作 | 可验证标志 | 回滚点 |
|---|---|---|---|
| S0 | 决策门 + 前置验收：确认 D1=B；shairport-sync 5.6+ 实跑接受 NTP+realtime ALAC（§6.1 前置门） | 接收端出声 + 抓包确认 AP2 路径；否则停止 | 不写代码，维持 D1=A 现状 |
| S1 | 依赖 vendoring：`chacha20poly1305` 评估入库；`srp` 或手写 SRP 定案 | `cargo build --offline --locked` 通过；`cargo tree` 无 GPL | 删除新增 vendor 目录与 Cargo.toml 条目 |
| S2 | `hap.rs`：TLV8 + pair-setup + pair-verify（双向验签）+ HKDF 派生 | 单元 golden vectors 与 pyatv / airplay2-sender-cpp 对齐；篡改签名必须失败 | feature `ap2_std` 仍 off，删 `hap.rs` |
| S3 | `rtsp_crypto.rs`：帧封/解封 + 双向 counter + 回环自测 | 自加自解 round-trip；counter 错序/tag 篡改拒绝；N≤1024 拆帧正确 | 同上 |
| S4 | `plist.rs` 最小子集 + `GET /info` | 能编码请求 bplist、解析 200 与 `initialVolume`；未知键跳过不崩 | 同上 |
| S5 | `sender.rs` 编排 #1/event/RECORD/#2 + event keep-alive | 与 shairport-sync 握手抓包符合 §3.6 顺序；事件通道 60 s 存活 | 同上 |
| S6 | `alac.rs` + `aead.rs` + RTP 推送 | 440 Hz 探测比值 ≈1.0000；包尾 tag+nonce 顺序正确 | 同上 |
| S7 | OutputCtrl 对接 + 元数据/音量/进度/封面 + feedback | §6.3 V7 全绿 | 同上 |
| S8 | 集成验收、文档回写（报告 02 矛盾条目定案） | §6.3 V1–V8 全绿；`ap2.rs` golden vectors 仍通过 | 关 feature/删除 `ap2_std/`，只保留设计文档 |

总工期预估 **3–6 周**（计划 §7.1，高工作量，B）。

---

## 7.5 S3 实现记录：加密 RTSP 帧层（rtsp_crypto.rs）

已实现 `miaird/src/audio/ap2_std/rtsp_crypto.rs`（9 单测全绿），关键 API：

```rust
derive_key(ek, salt, info) -> [u8; 32]           // HKDF-SHA512
derive_control_keys(ek, salt) -> (write, read)   // Control-Write/Read-Encryption-Key
KeyPair { seal_frame(&[u8]) -> [2B len][ct][16B tag], open_frame(...) }
seal_message / open_message                       // 自动按 MAX_CHUNK=1024 分片
```

**双向 key 使用澄清（实现中确认，避免后续踩坑）**：`Control-Write-Encryption-Key` 与
`Control-Read-Encryption-Key` 是**方向 key**，同一方向上收发双方共享同一个方向 key：
- C→S 方向：controller 用 Write key 加密，accessory 用 Write key 解密；
- S→C 方向：accessory 用 Read key 加密，controller 用 Read key 解密。

不是"一端加密用 Write、另一端解密用 Read"——这样必然 tag 校验失败（S3 单测踩过）。
event channel 的方向互换（报告 02 §5.3）是相对 accessory 视角的标签互换，
实现 sender 时按"哪个方向用哪个 key"推导，不要机械照搬标签名。

## 7.6 S2/S6 实现记录（纯逻辑层，均已单测）

已实现模块（`--features ap2_std` 下 `--lib` 共 87 passed）：
- `tlv8.rs`（7 测试）：HomeKit TLV8 编解码，>255B 自动分片/重组，连续同 tag 拼接。
- `audio_aead.rs`（7 测试）：音频 RTP AEAD——`12B RTP 头 ‖ ciphertext ‖ 16B tag ‖ 8B nonce_tail`，
  AAD = `Timestamp‖SSRC`（RTP 头 [4..12]），nonce = `4×0 + u64_le(tail)`，key=shk。
- `hap.rs`（4 测试）：SRP-6a G_3072 + SHA-512 控制器，`Pair-Setup`/PIN 3939；
  用 `srp::server::SrpServer` 本地成对验证 M3→M4 握手与 shared secret 一致性。
  **关键事实修正**：SRP shared secret S = g^(ab) mod N，长度 = 384B（3072bit 群模数），
  不是 SHA-512 输出长度；会话密钥由 HKDF-SHA512 从 384B S 派生。

依赖 vendoring：`srp 0.6.0`（+ num-bigint/num-integer/num-traits/lazy_static/autocfg）、
`chacha20poly1305 0.10.1`（+ chacha20/poly1305），全部离线可构建，零新网络依赖。

**仍未闭合（需 S0 真机门）**：HTTP 传输层（S5 sender.rs）、SETUP plist 构造、
event channel、PTP 同步、真机验证。当前所有模块都在 feature 后、运行时未接线。

## 8. 风险与未决问题（D 级明确标注）

| 编号 | 风险 / 未决 | 等级 | 依据 / 处置 |
|---|---|---|---|
| R1 | **目标接收端是否存在/兼容未证实**：P12 验收对象需先确认；shairport-sync 是否接受 NTP+realtime ALAC 组合未实测 | **D** | 计划 §P12；S0 前置门，失败则 P12 不完成 |
| R2 | **Apple 真机仍可能不可用**：无开源 FairPlay，计划 §7.1 明示"FairPlay 无开源→Apple 硬件仍可能不可用" | **D** | 计划 §7.1；本设计明确不支持 Apple 硬件，验收只针对社区接收端 |
| R3 | `srp 0.6.x` 是否提供 HAP 3072/SHA-512 组未核实；`chacha20poly1305` MSRV 1.83 实测待验证 | **D** | 审计 §3.2；S1 定案，不兼容则手写 SRP |
| R4 | transient 路径 RTSP `EncryptionKey` 是否需先 SHA-512，实现口径差异 | **D** | §3.2；用 pyatv vectors / 抓包定案 |
| R5 | bplist vendor 闭包与 MSRV 未知；手写子集可能漏接收端响应键 | **D** | §4.1；未知键跳过 + 抓包补字段 |
| R6 | 音量曲线冲突：现有 `20log10` vs 报告05 `-30*(1-v/100)` | **C/D** | 计划 §3.2 倾向 P9 实测；首版保留现状 |
| R7 | 歌词无标准通道；第三方 AP2 接收端不能反向控 iPhone（MRP type130 需 HomeKit seed，AP2 不发 Active-Remote） | **D** | 报告02 §8.3/§8.4；不实现 |
| R8 | 多设备 SETPEERS / PTP / RTCP 215 / buffered 每设备 playout 不在 audio-only 首版 | **D** | 报告02 §9；计划 §7.1 D3 暂缓 |
| R9 | PTP 端口 319/320 独占；Windows 防火墙丢弃接收端发来的无请求 UDP 致 SETUP 卡死 | **B/C** | 报告02 §7.5/§6.4⑧；Linux 验收需放行入站 UDP，同机避免双绑 |
| R10 | 200 响应多加了 `Audio-Latency:0`/`Content-Length:0` 会"连接正常但静音" | **B** | 报告02 §6.4⑦；用极简 200 模板单测锁死 |
| R11 | 现状 `SETUP#2={spf:1024,ct:0,audioFormat:0}` 与标准 `spf:352,ct:2,audioFormat:0x40000` 冲突 | **A** | 审计 S2-5 / 报告02 §7.2；新路径按标准，旧路径冻结 |
| R12 | 共享密钥/明文仍写日志（审计 S2-6） | **A** | 新路径禁止打印 `shk`/`EncryptionKey`；生产构建 grep 门槛 |

---

## 9. 来源索引

- 报告02 §5.2（`:386-434`）HAP/TLV8/HKDF 标签；§5.3（`:436-464`）加密 RTSP；§5.4（`:466-479`）音频 AEAD；§6.1（`:514-543`）时序；§6.2（`:545-561`）GET info；§6.3（`:563-589`）SETUP 字段；§6.4（`:591-601`）关键坑；§7.2（`:636-654`）ALAC 帧；§7.3–7.5 RTP/RTCP/PTP；§8.1/§8.3/§8.4 元数据/歌词/反向控制；§9 多设备；§11.2 更正。
- 实现01 §5.1 `airplay2-sender-cpp`（`https://github.com/akustikrausch/airplay2-sender-cpp`，Apache-2.0）7 步配方与 `src/raop_sender.cpp` / `src/airplay_crypto.cpp`；§5.2 `pyatv`（MIT，`https://github.com/postlund/pyatv`）；§5.3 `owntone`（GPL，`airplay.c:4166-4234`）；§5.5 `cidermill-airplay`（Rust sans-io GPL-3.0）；§3.1 `shairport-sync` 5.6.3（`https://github.com/mikebrady/shairport-sync`）；§3.9 `goplay2`（`https://github.com/openairplay/goplay2`）；§6.1/§7.1 选型建议。
- 计划 §7.1（`:460-469`）D1 三路线；§7.9 测试策略；§7.10（`:544-549`）依赖约束；§P12（`:597-602`）阶段目标；阶段总览 `:625` 回滚。
- 审计 §①/§S1-1/S1-2/S2-3/S2-4/S2-5/S2-6/S3-6/§3.1-B/§3.2。

> 本文所有协议事实均标注来源与置信度；未标注 A/B 的推断一律按 D 处理，须经 S0 前置门或 golden vectors 验证后方可进入实现。
