# P12 真机门禁证据（2026-11-20 交接时点）

本文件是第 8 轮交接的附件：P8–P12 重构阶段的状态、构建/部署命令、P12 标准 AP2 真机门禁的
失败→修复链、S0 验收接收端事实。正文 HANDOFF.md 只留结论，细节在这里。

## 1. 阶段状态（goal-8354756f，max 12 rounds，当前 round 7）

| 阶段 | 内容 | 状态 | 证据 |
|---|---|---|---|
| P8-0 | git init 基线 | ✅ | 初始提交 `f7e24ca`（23.4MiB，排除 miaird/target 6.6G 等） |
| P8 | 稳定性/安全加固 | ✅ | 提交 `720fc7a`；真机门禁：单播 sessions=1 / 组播 sessions=2 双腿存活 |
| P9 | 控制语义与校准 | ✅ | `98a75c2`→`f6501c6`；门禁：Pause 两日志、暂停 26879ms 后 Resume 重建会话并新 player started |
| P10 | 结构重构 | ✅ | `88dd34a`/`760f628`/`41564de`/`8a30823`；9 套 92 passed；结构 audio/{mod,classic,ap2}.rs、web/{mod,state,events}.rs |
| P11 | 原生 Rust classic RAOP 发送端（D2=A） | ✅ | `eaa9438`（raop.rs 1730 行）+ `23f655d`（静音保活）+ `6c29f8d`（阶段记录）；门禁：长暂停 18247ms 恢复无 453，PCM 非静音 6274 采样；`docs/plan/phase-p11-record.md` |
| P12 | 标准 AP2 audio-only（D1=B） | 🔄 真机门禁中 | 见下节；`docs/plan/p12-ap2-standard-design.md`、`docs/plan/phase-p12-record.md` |
| P13 | 多设备同步（D3=是） | ⬜ 未开始 | — |

## 2. P12 代码与测试基线

feature 门控：`ap2_std`（**默认关**，关闭时行为与之前完全一致）。

```bash
cd miaird
cargo test --offline                          # 默认 feature
cargo test --offline --features ap2_std --lib # AP2 标准栈单测
cargo test --offline --features ap2_std --test ap2_orchestrator_e2e
```

交接时基线：
- `--features ap2_std --lib` = **108 passed**
- 默认 lib = **60 passed**
- `ap2_orchestrator_e2e` = **2 passed**（mock 接收端跑完整 7 步：pair-setup→加密 RTSP→GET /info→SETUP#1→event+RECORD→SETUP#2→UDP AEAD RTP）

模块（`miaird/src/audio/ap2_std/`）：

| 文件 | 内容 |
|---|---|
| `rtsp_crypto.rs` | 加密 RTSP 帧 `[2B LE len][ct][16B tag]`、HKDF 方向 key、分片 |
| `tlv8.rs` | HomeKit TLV8 编解码（>255B 分片、连续同 tag 重组） |
| `hap.rs` | HAP transient SRP-6a-3072/SHA-512、M1–M4、`derive_session_key`、`derive_audio_shk` |
| `plist.rs` | bplist00 编解码（与 Python plistlib 逐字节一致） |
| `audio_aead.rs` | RTP ALAC 的 ChaCha20-Poly1305（AAD=Timestamp‖SSRC） |
| `sender.rs` | Phase 状态机、RTSP 请求/响应、SETUP body、EncryptedChannel、AudioStream::seal_alac |
| `transport.rs` | EncryptedSession（加密 RTSP TCP，按帧重组响应） |
| `pairing.rs` | HAP pair-setup 编排（pin-start→M1→M2→M3→M4） |
| `orchestrator.rs` | 7 步会话编排 + `set_metadata/set_artwork/set_progress` |
| `output.rs` | 运行时对接：48k→44.1k 重采样→ALAC→AEAD，暂停发静音 ALAC 保活 |

## 3. P12 真机门禁失败→修复链（关键）

目标：手机妙播投虚拟设备 `P12Test@192.168.50.254` → 接收端 `ap2std://192.168.50.2:7000`（shairport-sync 5.6.3）。

### 失败 1：镜像没带 feature
日志：`ap2std:// 目标需要 ap2_std feature（当前构建未启用）`
根因：`docker compose build` 不把 shell 环境变量当 build args。
修复：服务器新增 `/root/docker/miair_play/docker-compose.ap2std.yml`：

```yaml
services:
  miaird:
    build:
      args:
        CARGO_FEATURES: ap2_std
```

构建用 `docker compose -f docker-compose.yml -f docker-compose.ap2std.yml build miaird`。

### 失败 2：470 Connection Authorization Required
日志：`标准 AP2 会话建立失败: [step2] pair-setup 失败: pair-setup 非 200: "RTSP/1.0 470 Connection Authorization Required"`
对照 pyatv 0.18（`.../site-packages/pyatv/protocols/airplay/auth/hap_transient.py`、`hap_tlv8.py`）后修 4 点（提交 `f97ecf4`）：
1. TLV8 tag：`State=0x06`、`Error=0x07`（原写 0x08/0x09，`docs/02-airplay-protocol.md` 同错需修）。
2. M1 必须带 `Flags(0x13)=0x10`（TransientPairing）。
3. M1 前必须先 `POST /pair-pin-start`。
4. 请求头必须带 `User-Agent: AirPlay/320.20`、`X-Apple-HKP: 4`。

### 失败 3：pair-setup 返回 RTSP 状态行
日志：`pair-setup 非 200: "RTSP/1.0 200 OK"`
根因：shairport-sync 对 `/pair-setup` 回 **RTSP/1.0** 状态行（同一 TCP 既讲 RTSP 又讲 HTTP），Apple 设备回 HTTP/1.1。
修复（提交 `45ac651`）：`pairing.rs::read_http_response` 同时接受 `HTTP/1.1 200` / `HTTP/1.0 200` / `RTSP/1.0 200`。

### 当前停点
`45ac651` 已提交、推送、同步服务器、`docker compose ... build miaird` 完成（镜像 `sha256:213adc8...`），
容器 `miair-p12` 已于 `2026-11-19T16:22:15Z` 重启并打印 `MiAirPlay 0.3.0 就绪: 1 个实例`。
**尚未做**：用手机重新投送一次 `P12Test`，确认 pair-setup 通过并继续看 GET /info / SETUP / RECORD / ALAC 出声。

## 4. 部署命令（当前版本，可直接复用）

```bash
# 本地
cd /e/Project/miair_play/miaird && cargo test --offline --features ap2_std --lib
cd /e/Project/miair_play && git add -A && git commit -m "..." && git push origin main

# 同步到服务器（/mnt/vault 中转，避免 /tmp tmpfs）
git archive HEAD | ssh Home-PVE-iStoreOS \
  'rm -rf /mnt/vault/p12 && mkdir -p /mnt/vault/p12 && tar -xf - -C /mnt/vault/p12 \
   && cd /mnt/vault/p12 && tar -cf - . | (cd /root/docker/miair_play && tar -xf -) \
   && rm -rf /mnt/vault/p12'

# 构建（必须 compose，服务器无 buildx）+ 重启（restart 不换镜像，必须 rm+run）
ssh Home-PVE-iStoreOS 'cd /root/docker/miair_play \
  && docker compose -f docker-compose.yml -f docker-compose.ap2std.yml build miaird \
  && docker rm -f miair-p12 \
  && docker run -d --name miair-p12 --network host \
       -e MIAIR_INSTANCES="P12Test@192.168.50.254@ap2std://192.168.50.2:7000" \
       -e MIAIR_AP2_STD_NATIVE=1 -e MIAIR_WEB_PORT=18082 \
       -e RUST_LOG=miaird=info miair-play:0.3.0'
```

## 5. S0 验收接收端（shairport-sync 5.6.3）

```bash
ssh Home-PVE-iStoreOS 'docker run -d --network host --name sp-ap2b \
  -e ENABLE_AVAHI=1 mikebrady/shairport-sync:5.6.3 \
  --service-type=airplay2 -a P12S0Recv -v -o stdout -p 7000'
```

关键事实：
- `-V` = `5.6.3-dirty-AirPlay2-smi11-OpenSSL-Avahi-...-stdout-pipe-soxr`，内置 AP2 + nqptp + avahi + dbus。
- 启动日志锚点：`config.service_type is: "airplay2"`、`Startup in AirPlay 2 mode, with features 0x401c4a00,0x5c340`、`NQPTP service found`。
- **只支持 PTP timing，NTP 一律 501**（`rtsp.c:2658` / `:2660`）。我们 sender 默认 `timingProtocol=PTP`。
- `timingPeerInfo` 在 5.6.3 **只检查存在性、不解析内容**；`timingPeerList`/`SupportsClockPortMatchingOverride` 零引用。
- 端口 7000 只讲 RTSP，`curl http://ip:7000/info` 返回 000 属正常，不能作为可达性判据。
- pyatv 报 `error -1094995529 ... Gross data size: 1408` 是 pyatv 自己声明 ALAC 却发裸 PCM（`ct:1`），不是接收端缺陷。

## 6. 服务器运行态（2026-11-20 交接时点）

| 容器 | 用途 | 备注 |
|---|---|---|
| `miaird` | 主桥（c9db639） | 端口 8899 占 .250/.251/.253 |
| `miair-p12` | P12 真机门禁 | .254:8899 → `ap2std://192.168.50.2:7000`，WebUI 18082 |
| `sp-ap2b` | S0 验收接收端 | shairport-sync 5.6.3，host 网络，TCP 7000，PTP |
| `shairtest` | classic 对照接收端 | shairport-sync 3.3.8 手动跑，`-o stdout >/tmp/pcm.bin` |
| `shairport339` | 旧 classic 测试接收端 | 不要与 shairtest 混 |

服务器 Docker 27.3.1 **无 buildx**；`docker build --chmod` / `DOCKER_BUILDKIT=1` 都不可用，必须用 `docker compose build`。
