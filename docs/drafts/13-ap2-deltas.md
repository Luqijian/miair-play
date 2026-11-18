# 13 · `docs/02-airplay-protocol.md` 增量补丁清单（12 号稿交叉核对）

> 核对基准：现行 `docs/02-airplay-protocol.md`（771 行 / 47094 字节 / 12 节）。**只改本文件，不改 02**，由 lead 统一套用。
> 每条：目标位置 → 动作 → 拟插入 Markdown（可粘贴）→ 冲突旧说法 → 证据。证据等级 **A**=源码/官方文档直接证实、**B**=≥2 独立来源一致、**C**=单源/逆向推断、**D**=未知。
> 节号说明：任务所称“02 §10 缺口”在现文件实际为 **§11.1**（§10 是镜像/视频）。

**索引**：P1–P4 发现层（§2/§3）｜P5–P13 加密/配对（§5）｜P14–P16 协商（§6/§7/§9）｜P17 元数据遥控（§8）｜P18–P19 镜像视频（§10）。

## 一、补丁（19 条）

### P1 §2.1+§3.1：`_raop._tcp` 与 `_airplay._tcp` 同端口双发布
**动作** 改 §2.1/§3.1 表中 `_raop` 端口列，表下加注。

```md
`_raop._tcp` 与 `_airplay._tcp` 由**同一个 HTTP/RTSP 服务**提供、监听**同一端口**（实测通常 7000；49152 是老固件/Sonos 的 SRV 样本，非固定约定）。两服务必须分别发布，缺一发送端不可见。`_raop` 实例名必须是 `<MAC 去冒号大写>@<显示名>`，如 `5855CA1AE288@Apple TV`。
```
**冲突** §2.1/§3.1 表把 `_raop._tcp` 端口写为 `49152（可协商）`。
**证据** A — FDH2/airplay-internal `src/discovery.md:14`（“PORT_A 与 PORT_B 在真实实现中是同一端口”）https://github.com/FDH2/airplay-internal/blob/main/src/discovery.md ；shairplay-rust `src/net/mdns.rs:97-99`（`raop_name="{hw_raop}@{name}"`）https://github.com/metaneutrons/shairplay-rust/blob/main/src/net/mdns.rs

### P2 §3.1：TXT 键补 `ov`/`_raop.ft`，细化 `pk` 与 features 编码
**动作** §3.1 两张 TXT 表后追加说明（或按现有列加行）。

```md
- `_airplay.ov`：OS 版本（AP2 真机常见 `15.6`、`26.5`），与 `osvers` 并存。
- `_raop.ft`：features 64 位，编码同 `_airplay.features`：`0x{低32:X},0x{高32:X}`，如 `0x40000a00,0x80300`。
- `pk`：AP2 为 **32B Ed25519 公钥**；AP1/AirPort 为 **RSA 公钥**（供 `rsaaeskey`，长度随实现）。features **bit32**（IsCarPlay/SupportsVolume）置位时，发送端不应从 `pk` 取 FairPlay key。
- features 的 mDNS 编码：两个 32 位 hex 逗号分隔、**低 32 位在前**，第二段可省略（单值即低 32 位）。
```
**冲突** §3.1 `pk` 行只写“公钥（32B hex）”，未区分 AP1 RSA/AP2 Ed25519，也无 bit32 例外。
**证据** A — shairplay-rust `src/net/mdns.rs:158,172,188`；B — Emanuele Cozzi AirPlay 2 Internals `features/` https://emanuelecozzi.net/docs/airplay2/features/

### P3 新增 §3.6：AP1/AP2 判别决策表
**动作** §3.5 后新增子节（编号不便可并入 §2.2）。

```md
### 3.6 AP1/AP2 判别（先看 `_raop.sf`，再看 `_airplay.features`）

| 检查项 | 结论 | 备注 |
| --- | --- | --- |
| `_raop.et` 含 4 或 5 | 支持 MFi-SAP / FairPlay SAP，仍可能是 AP1 | et=4→`/auth-setup`；et=5=FairPlay SAP v2.5 |
| features bit46/48/43 任一 | 支持 HAP 配对，具备 AP2 控制面 | 46=HK、48=CoreUtils、43=System |
| bit26 或 bit51 | 宣称 MFi 能力 | 命名有历史冲突，见 §3.2 注 |
| bit27 | legacy 配对（FairPlay `ekey`） | 视频/HLS 路线需置位 |
| bit40 且 `srcvers≥354.54.6` | 支持 buffered(103) | 多房间还需 bit41 |
| bit41 且 `srcvers≥366` | 支持 PTP，SETUP 可声明 `timingProtocol=PTP` | 否则回退 NTP |
| `_raop.sf` | `0x004` transient / `0x204` PIN 未配对 / `0x604` PIN 已配对 | 真机 AppleTV 常见 `0x18644`（bits 2,6,9,10,15,16），按 bit 解析 |
| 只有 `_raop` | 纯 AP1（RAOP） | 走 ANNOUNCE+SDP |
| 双服务且 HAP 位置位 | 优先 AP2 配对，失败回退 AP1 明文 | 发送端行为，非协议强制 |
```
**冲突** §2.2 只写“同时发布两服务按能力选路”，无判别位表。
**证据** A — shairplay-rust `src/raop/config.rs:127-138`、`src/net/features.rs`；B — Emanuele Cozzi `features/`。

### P4 §3.2：补 bit47、反面清单、实测 features 集
**动作** §3.2 表尾加 bit47 行；表后加三条注记。

```md
| 47 | SupportsTransientPairing | 支持 transient 配对（条件：bit48 或 bit43 置位） | A |

- **反面清单（A，实测）**：纯音频接收端不要置 15/17/23/27/32/50/52/59/60/61，否则发送端发现失败；置 49 会在 SETUP 后立即 TEARDOWN。
- **已知可用集（A）**：纯音频 `0x0001C340405D4A00`（bits 9,11,14,16,18,19,20,22,30,38,40,41,46,47,48）；PIN 配对清 bit47 → `0x00014340405D4A00`；视频/HLS `0x527FFEE6` 且 **bit27 必须 OFF**（否则 iPhone 走 pair-setup/verify，ECDH hash 破坏 FairPlay key）。
- **命名冲突（B/C）**：bit26/30 在不同实现互换——OpenAirPlay 旧表 26=HasUnifiedAdvertiserInfo、30=RAOP；OwnTone/shairplay/ecc 为 26=Authentication_8(MFi)、30=HasUnifiedAdvertiserInfo。以 ecc 为准。
```
**冲突** §3.2 无 bit47、无反面清单/实测集合。
**证据** A — shairplay-rust `src/net/features.rs:82,122,156-160,211,220,281`；B — ecc `features/`。

### P5 §5.1：补 et=4，纠正 et=5 混写
**动作** §5.1 表补 et=4 行、替换 et=5 行；加选择顺序一句。

```md
| 4 | MFi-SAP：配对后走 `POST /auth-setup`（Apple 认证 IC：RSA-1024 签名 + AES-128-CTR），之后音频通常不加密 | 第三方 MFi 音箱 |
| 5 | FairPlay SAP v2.5（SAP=Secure Audio Protocol；**不是**“FairPlay v5”，**也不是** `/auth-setup`） | 老 AirPort Express/ATV |

加密方式选择顺序（PipeWire 实测）：5 → 4 → 1 → 0，**不是取最大**。
```
**冲突** §5.1 缺 et=4；et=5 行把 `/auth-setup` 与 MFiSAP 证书混写在 et=5 名下。
**证据** A — shairplay-rust `docs/protocol/auth-setup.md`；B — PipeWire `raop-sink`（选择顺序、认证后 ANNOUNCE 不带 `rsaaeskey`）。

### P6 §5.5：更正 AP1 AES-128-CBC 行为
**动作** 替换 §5.5 末句（“每个 RTP 音频包的载荷前 16B 是 IV……”）。

```md
修正（A）：`ANNOUNCE` 的 `a=aesiv` 给出的 16B IV 对**所有包固定**；每个音频 RTP 包只对 `data[12:]`（12B RTP 头之后的载荷）做 AES-128-CBC 解密，且**每包解密前 reset CBC 上下文**，包间不链接。12B RTP 头明文。不存在“每包载荷前 16B IV”的字段。
```
**冲突** §5.5 现写“之后每个 RTP 音频包的载荷前 16B 是 IV，密文为 AES-128-CBC”。
**证据** A — UxPlay `lib/raop_buffer.c:133-134`：`aes_cbc_decrypt(ctx,&data[12],output,encryptedlen); aes_cbc_reset(ctx);` https://github.com/antimof/UxPlay/blob/master/lib/raop_buffer.c

### P7 §5.5：补 Apple-Challenge/Apple-Response（et=1）
**动作** §5.5 追加两条。

```md
- `ANNOUNCE` 头 `Apple-Challenge: <base64 16B 随机>`；接收端用 RSA 私钥对 `challenge ‖ ip(4B) ‖ hwaddr(6B)` 零填充到 32B 签名（PKCS#1 v1.5，**无 hash OID 前缀**），回 `Apple-Response`；发送端用 mDNS `pk` 验签。
- `a=rsaaeskey`=RSA-OAEP(SHA-1) 加密的 16B AES key；`a=aesiv`=16B 明文 IV（base64）。
```
**冲突** §5.5 只有 rsaaeskey/aesiv，无 challenge/response 与验签方式。
**证据** B/A — shairplay-rust `tests/CAPTURE.md`；philippe44/RAOP-Player `doc/auth_protocol.html` https://github.com/philippe44/RAOP-Player/blob/master/doc/auth_protocol.html

### P8 §5.6：补 FairPlay `fp-setup` 线级格式
**动作** §5.6 追加 FPLY 消息表与 keymsg 用途。

```md
`POST /fp-setup`：`Content-Type: application/octet-stream`，头 `X-Apple-ET: 32`；体为 FPLY 消息（`signature[0..4]="FPLY"`、`major[4]` 仅接受 3、`minor[5]` 0..3、`phase[7]`）。

| phase | 请求 | 响应 | 说明 |
| --- | --- | --- | --- |
| 1 | 16B（`body[14]`=mode 0..3） | 142B | 预置应答按 mode 查表 |
| 3 | 164B key message（`body[12]`=mode<4） | 32B = 12B 固定 FairPlay 头 + 请求体 `[144:164]` 回显 | 保存 164B keymsg |

之后用 keymsg 解 SETUP 的 `ekey`(72B) 得 16B AES key；`session_key` 由 320B 常量流（`STATIC_A(64)‖opened(128)‖SAP_DEFAULT(128)‖STATIC_B(64)`）经 MD5 变体 5×64B 派生。参考 playfair（EstebanKubata 2015，GPL-3.0，非 clean-room；shairplay-rust 用 256 组 golden vectors 校验，可编译期关闭）。
```
**冲突** §5.6 仅“/fp-setup M1–M6”概述，无字节布局、无 16B/142B、164B/32B、keymsg 保存。
**证据** A — shairplay-rust `src/crypto/fairplay.rs:4-7,25-77` 与 `docs/fairplay-provenance.md`；FDH2 `src/pairing_process.md`。

### P9 §5.4：更正音频 AEAD 包布局顺序
**动作** 替换 §5.4 代码块。

```text
<12B RTP header> <ciphertext> <16B Poly1305 tag> <8B nonce tail>

nonce(12B) = 0x00×4 ‖ nonce_tail(8B)
AAD        = RTP Timestamp(4B) ‖ SSRC(4B)   # RTP 头 offset 4..12
key        = shk(32B)
```
**冲突** §5.4 写 `<12B RTP header><ciphertext><8B nonce><16B tag>`（nonce/tag 顺序颠倒，未定义 nonce tail）。
**证据** A — shairplay-rust `src/raop/audio_pipeline.rs:8-10,14-25`（`RTP_HEADER_LEN=12`、`NONCE_TRAIL_LEN=8`、`nonce[4..12]=tail`、`aad=&packet[4..12]`）；B — ecc `rtp/`（包尾 24B=nonce8+tag16）。

### P10 §5.2：补 HAP TLV 类型/错误码与端点
**动作** §5.2 追加。

```md
TLV8（`type(1B)+len(1B)+value`）：0 Method、1 Identifier、2 Salt、3 PublicKey、4 Proof、5 EncryptedData、6 State、7 Error、8 RetryDelay、9 Certificate、10 Signature、11 Permissions、13 FragmentData、14 FragmentLast、19 Flags（airplay2_receiver 扩展）、0xFF Separator。
TLV Error：1 Unknown、2 Authentication、3 Backoff、4 MaxPeers、5 MaxTries、6 Unavailable、7 Busy。
端点：`POST /pair-pin-start`、`/pair-setup`、`/pair-verify`、`/pair-add`、`/pair-list`、`/pair-remove`。
```
**冲突** §5.2 只有 M1–M6 文字流程，无 TLV 类型/错误码表，未列 `/pair-add` 等端点。
**证据** A — shairport-sync `pair_ap/pair-tlv.h:31-32` 与 `pair_ap/README.md` https://github.com/mikebrady/shairport-sync/tree/master/pair_ap

### P11 §5.2：补完整 HKDF 标签表
**动作** §5.2 追加表（§5.3 只列 Control 两条，此处汇总全部）。

```md
| 用途 | Salt | Info | 说明 |
| --- | --- | --- | --- |
| pair-setup M5/M6 加密子 TLV | `Pair-Setup-Encrypt-Salt` | `Pair-Setup-Encrypt-Info` | nonce `PS-Msg05`/`PS-Msg06` |
| Controller / Accessory 签名 | `Pair-Setup-Controller/Accessory-Sign-Salt` | `…-Info` | Ed25519 签名输入 |
| pair-verify M2/M3/M4 | `Pair-Verify-Encrypt-Salt` | `Pair-Verify-Encrypt-Info` | nonce `PV-Msg02/03/04` |
| RTSP 控制通道 | `Control-Salt` | `Control-Write/Read-Encryption-Key` | 32B，双向独立 |
| event 通道 | `Events-Salt` | `Events-Write/Read-Encryption-Key` | 32B |
| DataStream（type=130） | `DataStream-Salt` | `DataStream-Output/Input-Encryption-Key` | 32B |
```
**冲突** §5.2 只给 MFi 两条 Salt/Info，缺其余标签。
**证据** A — shairport-sync `pair_ap/pair_homekit.c:54,62-73,109-122,149`。

### P12 §5.3：补 event 反向连接 key 互换与 DataStream
**动作** §5.3 追加两条。

```md
- event 通道由**接收端反向连接**发送端：发送端解密 eventIn 用 `Events-Write-Encryption-Key`、加密 eventOut 用 `Events-Read-Encryption-Key`（与 Control 方向互换）。
- `type=130`（MRP 遥控）另开加密 DataStream TCP：用 `DataStream-Salt` 的 Output/Input key，SETUP 响应 `streams:[{streamID:1,type:130,dataPort}]`；第三方接收端一般拿不到 HomeKit seed，无法借此反向控 iPhone。
```
**冲突** §5.3 只说“双向独立 key”，未说明 event 反向导致 key 互换，未提 type=130。
**证据** A/B — shairport-sync `rtsp.c:2516-2698`；akustikrausch/airplay2-sender-cpp README（event key 互换、keep-alive）。

### P13 新增 §5.7：MFi-SAP `POST /auth-setup`（et=4）
**动作** §5.6 后新增子节。

```md
### 5.7 MFi-SAP：`POST /auth-setup`（et=4 设备）

| 方向 | 字节布局 |
| --- | --- |
| 请求 | `mode(1B)` + `Curve25519 公钥(32B)`；mode `0x01`=不加密、`0x10`=MFi-SAP 加密 AES key |
| 响应 | `接收端公钥(32B)` + `int32be 证书长度` + `PKCS#7 DER MFi 证书` + `int32be 签名长度` + `加密签名` |

签名输入 = `接收端公钥 ‖ 发送端公钥`；算法 RSA-1024/SHA-1（Apple 认证 IC）。签名保护：AES-128-CTR，`key=SHA-1("AES-KEY"‖ECDH_shared)[0:16]`、`iv=SHA-1("AES-IV"‖ECDH_shared)[0:16]`。与 HAP `/pair-setup`、FairPlay `/fp-setup` 是三条独立认证链；部分实现只校验 200，随后 ANNOUNCE 不带 `rsaaeskey`（音频不加密）。
```
**冲突** §5.2 把 MFi 写成 HAP pair-setup 的 M4 扩展；§5.1 又把 `/auth-setup` 错记在 et=5 下。
**证据** A — shairplay-rust `docs/protocol/auth-setup.md`；B — PipeWire `raop-sink`。

### P14 §6.1：修正 AP2 时序（RECORD 位置 + 乱码行）
**动作** 替换 §6.1 时序图第 6–13 行，删残留疑问注释。

```text
  |--- 6. SETUP#1（会话/事件/时钟）--------------------------------->|
  |        body: ekey,eiv,et, sessionUUID, groupUUID, timingProtocol, |
  |              timingPeerInfo/timingPeerList, ...                   |
  |<-- 7. 200 {eventPort, timingPeerInfo?, timingPort?} --------------|
  |--- 8. TCP 连 eventPort，收发加密 POST /command (updateInfo) ------>|
  |--- 9. GET /info（无 body，取 initialVolume）-------------------->|
  |--- 10. RECORD（**在流 SETUP 之前**，event 通道必须已连）-------->|
  |<-- 11. 200 -------------------------------------------------------|
  |--- 12. SETUP#2（流）{streams:[{type:96|103, ct, audioFormat, shk, |
  |        spf, controlPort, latencyMin/Max, isMedia}]}              |
  |<-- 13. 200 {streams:[{controlPort,dataPort,type}]} ---------------|
  |--- 14. RTP 音频（96 UDP / 103 TCP）------------------------------>|
```
**冲突** §6.1 现时序把 SETUP#2 放在 RECORD 前，且第 6 步有残留疑问行“eventPort? no: sender sends eventPort?”（`eventPort` 实为接收端响应字段），与 §6.4 第 2 条“RECORD 在 stream SETUP 之前”自相矛盾。
**证据** A/B — akustikrausch/airplay2-sender-cpp README（第③步：RECORD 顺序；未连 event 通道时 RECORD=500/FLUSH=455）；ecc `protocols/`。

### P15 §6.2+§6.3：`/info` 与 SETUP 字段补值
**动作** §6.2 细化 audioLatencies/statusFlags 并加两行；§6.3 追加取值说明。

```md
§6.2 表补充：
| `audioLatencies` | 数组，每项 `{audioType?, inputLatencyMicros, outputLatencyMicros}`；实测 type 100/102、`outputLatencyMicros=400000`。 |
| `initialVolume` | 第二次 `GET /info`（无 body）返回；dB，`-144`=静音，常见 `-120`/`-100`。 |
| `txtAirPlay` / `txtRAOP` | data：原始 mDNS TXT 副本（请求 `qualifier:['txtAirPlay']` 时返回）。 |
| `statusFlags` | 与会话联动：bit17 `ReceiverSessionIsActive` 在 SETUP 置位、TEARDOWN 清除。 |

§6.3 追加：
- SETUP#1：`et` 实机常见 `0`；`ekey`（legacy FairPlay 封装的音频 key，72B 包裹）/`eiv`(16B)；PTP 模式响应 `timingPort=0`。
- SETUP#2：type=110 用 `streamConnectionID`（十进制无符号）派生视频 key/iv；`audioFormat` 如 `0x40000`=ALAC/44100/16/2；`ct`：1 LPCM、2 ALAC、4 AAC、8 AAC-ELD、32 OPUS。
```
**冲突** §6.2 仅一行“audioLatencies 例 Sonos 400000µs”；§6.3 只列字段名无取值语义。
**证据** A/B — ecc `rtsp/`、`audio/`；shairport-sync `rtsp.c:314,384`、`:2759`；FDH2 `src/mirroring.md`。

### P16 §7.5+§9.2：PTP 补充（grandmaster、单向取样、NTP 静音、单进程绑定）
**动作** §7.5 或 §9.2 追加四条。

```md
- 角色：AP2 多房间里通常**接收端**（HomePod/AppleTV）是 PTP grandmaster；发送端只单向采样 `Sync/Follow_Up`（HomePod 不回 `Delay_Req`），offset 逐包取。
- PTP 时钟域基于接收端 uptime（非墙钟）；Apple 设备在 NTP-realtime 会话里可能“有连接、无声音”（静音），NTP 只适合 legacy AP1/镜像。
- 一台主机同一时刻只能有一个进程绑 UDP 319/320（需 root 或 CAP_NET_BIND_SERVICE）；绑不上会退化/回退 NTP（shairport-sync 需先起 NQPTP）。
- PTP 会话由 Sync/Follow_Up + `PtpAnchor` 算 playout；NTP 会话的 RTCP 211/212 只是时间请求/应答，不提供播放锚点。
```
**冲突** §7.5/§9.2 未写 grandmaster 归属、单向取样与 NTP 静音。
**证据** A — shairplay-rust `src/net/ptp.rs:3,162-190`、nqptp README https://github.com/mikebrady/nqptp ；B — hex.pm `airplay` 0.6.0 README（HomePod uptime 时钟、NTP 静音、冷启动 ~5s）https://hex.pm/packages/airplay

### P17 §8.4：DACP 的 `dmcp.*` 查询上报
**动作** §8.4 DACP 段追加。

```md
DACP 还承载“设备→发送端”的查询式上报：`GET /ctrl-int/1/setproperty?dmcp.device-volume=<float dB>` 与 `device-prevent-playback=1/0`，用于音量回显与“音源被切换”检测（`dmcp` 为设备侧拼写，部分日志写作 `dcmp`）。
```
**冲突** §8.4 只列 `/ctrl-int/1/<command>`，未提 `dmcp.*` 查询与 `setproperty`。
**证据** B — music-assistant/server PR #3654（Sonos 以 DACP `dmcp.device-volume` 上报）https://github.com/music-assistant/server/pull/3654 、PR #3817（`device-prevent-playback` 去抖）https://github.com/music-assistant/server/pull/3817 ；owntone issue #855（`/ctrl-int/1/setproperty?dcmp.device-prevent-playback=1`）https://github.com/owntone/owntone-server/issues/855

### P18 §10.1：补镜像流 128B 头字段表
**动作** §10.1 追加表与 payload 处理说明。

```md
TCP 镜像流：每包 = **128B 头 + 可选 payload**（前 64B 有效）：

| 偏移 | 字段 | 取值/说明 |
| --- | --- | --- |
| 0..4 | payload size | uint32 LE |
| 4..6 | payload type | `0x0000` 加密非 IDR VCL；`0x0010` 加密 IDR(type5)；`0x0100` 未加密 SPS(7)+PPS(8)；`0x0200` 旧协议心跳（无 payload，每秒）；`0x0500` streaming report（每秒） |
| 6..8 | option | `0x0000` 加密/streaming report；`0x1e00` AirMyPC 旧协议；`0x1601`/`0x5601` H.264 SPS+PPS；`0x1e01`/`0x5e01` H.265 SPS+PPS |
| 8..16 | 时间戳 | uint64，UxPlay 按 NTP 时间戳解析（`raop_ntp_timestamp_to_nano_seconds`） |
| 16..128 | 图像尺寸 | SPS/PPS 包在 `packet[16:127]` 携带 width/height |

payload 内每个 NAL 前有 **4B 大端长度前缀**，需替换为 Annex-B 起始码 `00 00 00 01`；加密 payload 用 AES-128-CTR、长度不变，且 CTR 是**跨包连续密钥流**（保留未满 16B keystream 残余），不是每包 reset。
```
**冲突** §10.1 未写 128B 头布局、payload type/option 取值、NAL 长度前缀与 CTR 连续性。
**证据** A — UxPlay `lib/raop_rtp_mirror.c:193-197,335,346-360`、`lib/mirror_buffer.c:52-53,67,94-107`；shairplay-rust `src/raop/video_stream.rs:16,30-42`。

### P19 §10.1：补 H.265/CodecData 判别与完整视频 key 派生
**动作** §10.1 追加三条。

```md
- 128B 头 `packet_type=1`（CodecData）：payload `[4:8]=="hvc1"` → HvcC（HEVC），否则 AvcC（H.264）；类型 0/4096 才是加密视频 payload，仅这两类走解密。
- 视频 key 完整派生（A）：`eaesKey = SHA-512(fairplay_key(16B) ‖ ecdh_shared(32B))[0:16]`（完整 FairPlay+ECDH 路径）；`key/iv = SHA-512("AirPlayStreamKey/IV" ‖ decimal(streamConnectionID) ‖ seed)[0:16]`，`seed`=eaesKey 或音频 AES key。
- 已知测试向量（A）：seed=00..0f、id=1234567890 → key=`69d267de5cd56e2d2cda2f2d9fc1d5d5`、iv=`ebb81481e427947b5298263fda24fcb9`。
```
**冲突** §10.1 已有一半公式，但缺 `eaesKey` 中间层、HvcC/AvcC 判别与测试向量。
**证据** A — shairplay-rust `src/crypto/video_key.rs:4-9,24-41,56`、`src/crypto/video_cipher.rs`；UxPlay `lib/mirror_buffer.c:52-53`。

## 二、建议补进 02 §11.1 的缺口（现 8 条 → 追加 9–18）

| # | 缺口 | 影响 | 建议 |
| --- | --- | --- | --- |
| 9 | `rhd`/`provides`/`cl`/`bt` 等 TXT 键语义 | 误判能力 | 未知键忽略；检索词 `AirPlay TXT rhd provides cl bt` |
| 10 | `_device-info._tcp` 的 model 全集 | 设备类型判定 | 现仅知 `model=J105aAP`=AppleTV6,2（ATV 4K）；B（pyatv #533） |
| 11 | AP2 type110 镜像 SETUP 完整字段（PTP/ekey/eiv/timestampInfo） | 自研镜像接收端 | 抓 iOS→Mac 会话对照 FDH2 |
| 12 | AP2 组 UUID 语义与 leader 选举（gid/pgid/igl/gcgl） | 组管理 | 抓 ATV 进出组时 mDNS（C） |
| 13 | 多房间播放启动锚点线级格式 | 严格同步 | 参考 shairport-sync/NQPTP、MA（C） |
| 14 | RTCP 215 `time announce` 完整布局 | PTP 时间通告 | 对照 ecc `rtcp/` 猜测字段（D） |
| 15 | MFi 开启时 AP2 实时音频是否 AES-CBC | 加密实现 | 需真机（D） |
| 16 | AP1 多设备同步精度 | 桥接对齐 | 无公开量化（D） |
| 17 | statusFlags bit4/5/8/18/19 语义 | 状态判定 | 未知位忽略（D） |
| 18 | type=130（MRP）bplist 完整格式 | AP2 反控 | 需 HomeKit seed，仅记录（D） |

## 三、12 号稿勘误（勿反向导入 02）

| 12 号稿位置 | 问题 | 以谁为准 |
| --- | --- | --- |
| §3.4 pair-verify | 只写 M1→M2→M3，漏 M4 | 02 §5.2（M1–M4，正确） |
| §7.3 桥接映射 | 设计推断，不宜进协议规范章 | 留在 05/12 |
