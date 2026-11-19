---
title: "P12 阶段记录：标准 AP2 audio-only（D1=B）"
status: in-progress
updated: 2026-11-19
goal: goal-8354756f
---

# P12 阶段记录：标准 AP2 audio-only（D1=B）

> 本记录固化 P12 已完成部分，供后续轮次 / 交接无缝恢复。
> 设计稿：`docs/plan/p12-ap2-standard-design.md`（289 行）；
> 协议依据：`docs/02-airplay-protocol.md` §5.2/§5.3/§5.4/§6/§7；
> bplist golden：`docs/plan/p12-bplist-golden.txt`。

## 1. 当前状态（2026-11-19 23:05）

| 维度 | 状态 |
|---|---|
| 协议原语层 | ✅ 完成，7 模块 / 108 单测全绿（`cargo test --offline --features ap2_std --lib`） |
| feature 门控 | `ap2_std`，**默认关**；默认构建 60 单测全绿，不受影响 |
| 依赖 | 全部离线 vendored（chacha20poly1305 0.10.1 / chacha20 0.9.1 / poly1305 0.8.0 / srp 0.6.0 + num-*），无 OpenSSL / 网络依赖 |
| S0 验收门（严格 AP2 接收端出声） | ⏳ 进行中：官方镜像 `mikebrady/shairport-sync:5.6.3` 已 pull、`-V` 确认内置 AirPlay2；尚未看到 AP2 连接/SETUP 日志 |
| 编排层（7 步串接） | ❌ 未实现 |
| event channel 保活 / PTP 同步 | ❌ 未实现 |
| 真机端到端验证 | ❌ 未达成（依赖 S0） |
| 与 OutputCtrl 对接 / classic 式 `MIAIR_AP2_STD_NATIVE` 分支 | ❌ 未实现 |

**结论：P12 尚未完成，不能宣告通过。**

## 2. 已完成模块（按提交顺序）

| 提交 | 模块 | 内容 | 单测 |
|---|---|---|---|
| `020140e` | vendor | S1 依赖：chacha20poly1305 / chacha20 / poly1305（zeroize 锁 1.8.1） | — |
| `158ee84` | `rtsp_crypto.rs` | S3 加密 RTSP 帧层：`[2B LE len][ct][16B tag]`、AAD=长度前缀、nonce=`4×0+u64_le(counter)`、HKDF-SHA512 Control/Events key、`KeyPair`、分片 ≤1024B | 9 |
| `780eff9` | `tlv8.rs` / `audio_aead.rs` | S2/S6 prep：TLV8 (>255B 分片/重组)、音频 AEAD（RTP `12B头‖ct‖16B tag‖8B nonce_tail`，AAD=Timestamp‖SSRC） | 7+7 |
| `eb1f6f7` | `hap.rs` | S2 HAP SRP 控制器（G_3072 + SHA-512、PIN 3939、`SrpServer` 本地成对验握手） | 4 |
| `2df1310` | Cargo.lock | num-bigint 直接依赖 | — |
| `8c0dd9d` | `plist.rs` | S4 bplist00 编解码：**pre-order 对象表**（与 plistlib 一致，根恒 obj0）+**偏移相对文件开头含 8B 头**；与 golden vector 逐字节一致 | 7 |
| `77224f5` | `sender.rs` | S5 协议核心：Phase 状态机、RTSP req/resp、GET /info、SETUP#1/#2 body、`EncryptedChannel`、`AudioStream::seal_alac` | 8 |
| `6f8b3ce` | `hap.rs` | shk 派生：`derive_audio_shk(S)=SHA-512(S)[0..32]`（**不经 HKDF**，与 `derive_session_key` 明确区分） | +1 |
| `935f0ce` | `hap.rs` | **修 bug**：`HapSetupResult.expected_m2` 之前是 client proof 占位；改为保存 `SrpClientVerifier` + `verify_m4()` 委托 `verify_server()`，新增真 M4 通过/错误 M4 拒绝测试 | +1 |
| `3b031fb` | `transport.rs` | S5 网络层：`EncryptedSession{connect/from_stream/send_request}`、帧边界读写、多帧响应重组（Content-Length）；mock TcpListener 加密帧交互 | 1 |
| `6f87c0c` | `pairing.rs` | S5 HAP transient pair-setup M1→M4 over HTTP/TLV8；mock accessory 真 SRP 握手 + 错误 PIN 拒绝 | 3 |

## 3. 关键协议事实（已核实 + 来源）

1. **音频 shk 派生链（A/B）**：HAP transient `S=g^(ab) mod N`（**384B**，3072-bit 模数），
   `shk = SHA-512(S)[0..32]`，**不经 HKDF**；pair-verify 路径 `shk=SessionKey[:32]`。
   `derive_session_key`（HKDF-SHA512, `"Pair-Setup-Encrypt-Salt"/"Pair-Setup-Encrypt-Info"`）
   是**配对消息 key**，与音频 shk 是两条不同的链（owntone `AIRPLAY_AUDIO_KEY_LEN=32`；
   airplay2-sender-cpp 7 步配方第 4 步；报告 02 §5.2）。
2. **SRP `srp` crate 语义**（`vendor/crates/srp/src/client.rs`）：
   `SrpClientVerifier{ m1, m2, key }`；`proof()`→m1(=HAP M3)，`verify_server(reply)`→校验 m2；
   `key()`=premaster secret S 经 `to_bytes_be()`（**可能左侧补零**）。
   注意 `compute_m2` 需 `GenericArray<Output<D>>`，直接重建复杂 → 用保存 verifier 委托方案。
3. **双向 key 方向语义**：Control-Write/Read 是**方向 key**，同一方向收发共享同一个 key
   （C→S 用 Write、S→C 用 Read），不是「一端 Write 加密、另一端 Read 解密」（S3 单测踩坑）。
4. **bplist00 布局**：对象表 **pre-order**（先占位再递归 intern），偏移**相对文件开头含 8B 头**
   （非相对 body）；与 Python `plistlib.dumps(fmt=FMT_BINARY, sort_keys=False)` 逐字节一致。
   Golden：`get_info` 70B / `setup_session` 343B / `setup_stream` 183B / `set_volume` 62B。
5. **Phase 合法转换**（设计稿 §3.6）：`Info→SetupSession→EventReady→Recorded→SetupStream→Streaming`，
   `Streaming↔Flushed`，`Streaming/Flushed→Torndown`。顺序错 → RECORD 500 / FLUSH 455。
6. **RECORD 顺序待定**：owntone 序 `session SETUP→RECORD→SETUP(stream)`，
   pyatv 相反（见 `docs/drafts/11-airplay-senders.md`）；接收端宽容度未验证，须 S0 抓包定案。

## 4. S0 验收门进展与约束

- **关键突破**：服务器 `--network host` 下 DNS 正常（bridge 下 `--dns 114/223.5.5.5` 全失败）；
  宿主 `/etc/resolv.conf` nameserver=127.0.0.1。
- **镜像路线**：放弃源码编译（apt 源仅 3.3.8 = AirPlay1），
  直接 pull `mikebrady/shairport-sync:5.6.3`，`-V` 输出
  `5.6.3-dirty-AirPlay2-smi11-OpenSSL-Avahi-...-stdout-pipe-soxr`，确认内置 AP2，
  镜像自带 nqptp + avahi + dbus + run.sh。
- **用户指示（m03548）**：容器体积限制取消、上层容器可换，优先保功能。
- **待解决**：host 已有 avahi / miaird 占用 5353，端口规划需避冲突；
  容器启动后确认是否出现 AP2 连接 / SETUP 日志。子代理 `p12-s0-env` 专攻，
  结果写入 `docs/plan/p12-s0-environment.md`。

## 5. 下一步（按优先级）

1. **S0 收敛**（阻塞中）：等 `p12-s0-env` 回报；若 AP2 接收端出声 → 做 sender↔接收端真机验证。
2. **编排层**：新建 `ap2_std/orchestrator.rs`，把 S5 各原语串成 7 步：
   `connect → pair_setup(M1–M4) → GET /info → SETUP#1 → 连 eventPort → RECORD → SETUP#2 → RTP 推送`；
   用 mock accessory 做端到端集成测试（不依赖真机）。
3. **event channel 保活**：解密接收端 `POST /command`(updateInfo) 并回 200（否则 25–30s 拆会话）；
   events key = HKDF over pair-verify secret 且收发交换（报告 02 §6.4，B）。
4. **PTP/NTP 同步**：`timingProtocol`（setup_session_body 已填 `"Ntp"`）；
   PTP 精度真机未测（报告 02 §9，D）。
5. **OutputCtrl 对接**：仿 classic 的 `MIAIR_CLASSIC_NATIVE` 分支，加 `MIAIR_AP2_STD_NATIVE`。
6. **D10 镜像 tag + 真机门禁**：按 P8–P11 惯例写 `docs/plan/calibration.md` 补测表 + 真机验收。

## 6. 回滚

`ap2_std` feature 默认关 → 现网 `run_ap2_output`（私有兼容路径）完全不受影响；
删除 `miaird/src/audio/ap2_std/` 并从 `audio/mod.rs` 去掉 `pub mod ap2_std;` 即可整体回退。
