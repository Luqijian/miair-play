# P3 媒体 + P4 音频输出：端到端真机验收（2026-11-15 22:05–22:47，WorkBuddy 第 4 轮接续）

触发：用户先反馈「手机连接项一直转圈、没连接成功」（诊断为 P3 缺口），随后指令
「继续推进，直到成功」，并补充「PC 端的 airplay 模拟程序没有运行，改好后你实际运行测试下」。

**结果：全链打通。** 手机妙播投送到 `MiAirPlay-Rust` 不再转圈，面板蓝色高亮+勾选+音量条+播放进度；
PC 端 Airplay2OnWindows 接收器 `Audio playback started`，持续解码 2400+ 非静音 PCM 帧。

---

## 1) 新增/修改代码

| 文件 | 作用 |
|---|---|
| `miaird/src/miplay/rtsp.rs`（新） | RTSP 消息编解码 + 接收端状态机：OPTIONS 双向、`authMsgAck = HMAC-SHA256(authKey, challenge)` hex、`wfd_audio_codecs_v2: 15 3 3`、SETUP `MultiPort`、SETUP ACK 即 READY（不发 PLAY）、READY keepalive/TEARDOWN 200 |
| `miaird/src/miplay/media.rs`（新） | 交错帧 u16 BE 拆包、RTP(PT=33)→TS 校验、`TsDecryptor`（PES IV 定位 + AES-128-CBC）、ffmpeg 低延迟泵、WAV 落盘 + 峰值日志、P4 AP2 子进程转发 |
| `miaird/src/miplay/wfd.rs`（新） | `_run_wfd` 移植：出站绑定虚拟 IP、3 条 TCP 回连手机 RTSP 端口、②③ 源端口写进 SETUP MultiPort、image drain、media→解密→PCM、首个媒体帧回传控制层 |
| `miaird/src/miplay/tcp.rs`（改） | `tokio::io::split` + `select!`：OPEN 时启动/替换 WFD 任务；收到媒体帧信号调用 `session.media_started()` 回传播放状态 NOTIFY |
| `miaird/src/miplay/control.rs`（改） | `mirror_key` 改 `Arc<Mutex<…>>` 供 WFD 取快照；`SetMirrorKey 解析` 日志改裸值对齐 Python |
| `miaird/src/miplay/mod.rs`（改） | 注册 rtsp/media/wfd |
| `miaird/scripts/ap2_bridge.py`（新） | P4 过渡桥：stdin 收 48k PCM → ffmpeg 重采样 44.1k → `Ap2Sender` 假 FairPlay 直推 |
| `miaird/Dockerfile.p1`（改） | runtime 底座改为 `miair-play:0.2.0`；COPY bridge 脚本 |
| `tests/miplay_rtsp.rs` / `tests/miplay_media.rs`（新） | 9 项单测；含 Python 独立生成的 PES/CBC 黄金向量与 authMsgAck 跨语言常量 |

本地 `cargo build --offline --release` + `cargo test --offline` 全绿（38 项通过）。

## 2) 部署变更（重要）

- **apt 装 ffmpeg 失败**：`debian:bookworm-slim` 上 `apt-get update` 报
  `At least one invalid signature was encountered`（iStoreOS 侧 GPG 校验异常）。
- 改用 **`FROM miair-play:0.2.0`** 作 runtime 底座（Debian 13 + ffmpeg 7.1.5 + 全套依赖库 +
  Python 3.12 + `miair_play` 包），只覆盖 Rust 二进制。Rust 二进制（bookworm glibc 2.36）
  在 trixie 上运行正常。**镜像临时变大（~1.15GB），P5 再换静态 ffmpeg 瘦身。**
- 上传用增量包（保留 vendor/Cargo.lock）：
  `tar czf /tmp/miaird-p4.tgz miaird/src miaird/Cargo.toml miaird/Dockerfile.p1 miaird/scripts`
- 当前启动命令（**`MIAIR_AP2_TARGET` 是临时环境变量，重启容器必须再带**）：
  ```bash
  ssh Home-PVE-iStoreOS 'docker rm -f miaird-p1; docker run -d --name miaird-p1 --network host \
    -v /root/docker/miair_play/data:/data \
    -e MIAIR_NAME=MiAirPlay-Rust -e MIAIR_ADDRESS=192.168.50.252 \
    -e MIAIR_AP2_TARGET=192.168.50.10:5000 -e RUST_LOG=miaird=debug,info miaird:p1'
  ```

## 3) 真机验收证据（2026-11-15 22:45 投送）

**Rust 容器 `miaird-p1` 日志**：
```
MiPlay OpenDevice: wfd://192.168.50.166:43369 mirrorMode=1
WFD 回连 192.168.50.166:43369（第 1/2/3 条连接，源 192.168.50.252）
WFD MultiPort: image_port=33811 multi_port=57995
WFD RTSP 握手完成，会话 READY
MiPlay AP2 音频输出已启动 → 192.168.50.10:5000
MiPlay WFD 首个媒体帧: 1128B TS，解密统计 { pes_completed: 1, decrypted_prefixes: 1 }
MiPlay 检测到非静音 PCM: 输入后 389ms, peak=12054
MiPlay 媒体开始：已回传播放状态 NOTIFY
```
RTSP 逐步：`OPTIONS → 200 OK → GET_PARAMETER → SET_PARAMETER → SETUP(trigger) → SETUP 200 → READY → TIME_OFFSET 200 → keepalive 200`，无拒绝。

**手机面板**（物理 1080x2340，点 `(480,1475)` 选中 Rust 行）：
`MiAirPlay-Rust` 蓝色高亮 + 右侧白色勾选；出现音量条；歌曲《如诗一般的形容妳》
00:39 → 01:30 / 04:26 持续播放。无「连接中」指示器。

**PC 接收器** `C:\Users\luqijian\Desktop\AirPlay-win-x64\AirPlay.exe`
（本次按用户要求实际启动，PID 34668，TCP 0.0.0.0:5000）：
```
Client connected: 192.168.50.2:48858
OPTIONS / POST pair-verify ×2 (PairVerified: True) / POST fp-setup ×2 / ANNOUNCE
SETUP #1 (keys) / SETUP #2 (spf=1024, L16/44100/2) / RECORD
[DEBUG-C] AES key decrypted
[DEBUG-AUDIO] Prebuffered 4 packets, calling Init()...
[DEBUG-AUDIO] Audio playback started (4 packets buffered)
[DEBUG-AUDIO] AddSamples #5: ... initialized=True, playing=True
[DEBUG-DECRYPT] #2400: OK decoder=PCM, ... silence=False
[DEBUG-D] Stats: packets=2000, queued=2000, dequeued=2000, pcmDelivered=2000, socketErrors=0
```
开头短暂 `queued=500/dequeued=19` 是 prebuffer 阶段，1500 帧后完全追平，无丢包。

**WAV 断言**（上一轮 P3 会话）：
`PASS ... 54.0s peak=28124 未收尾捕获(占位头)，按裸PCM校验 OK`

## 4) 协议判定（本轮新增硬事实）

- **PC 接收器（Airplay2OnWindows）不吃 classic RAOP**：`raop_play` 的 ANNOUNCE 会让
  `AirTunesListener` 抛 `KeyNotFoundException: 'Active-Remote'`。必须用 AP2 假 FairPlay 直推
  （RTSP 5000 + UDP 7003 音频 / 7002 同步、spf=1024、4096B/帧、每帧独立 AES-128-CBC）。
- AP2 握手次序：OPTIONS → POST /pair-verify ×2 → POST /fp-setup ×2 → ANNOUNCE →
  SETUP(ekey/eiv) → SETUP(streams) → RECORD；所有请求必须带同一个 `Active-Remote` 头。
- 请求行一律用**相对路径**（`/fp-setup`），完整 URI 会匹配失败。
- TEARDOWN 若不带 body，接收器会报 `stream is too short to be a valid binary plist`，**无害**，不影响播放。

## 5) 诚实边界（勿推翻）

- **P4 不是纯 Rust**：AP2 这一跳通过外部 Python 子进程（`miaird/scripts/ap2_bridge.py`）
  复用镜像内已验证的 `Ap2Sender`。原因：`_fairplay3.py` 是 6178 行表驱动混淆算法，
  且离线 vendor 无 X25519/Ed25519 crate。链路形态与 ffmpeg 一样是「外部子进程」，
  但**要真正满足「全部桥接程序尽可能 Rust」还需单独做 AP2 纯 Rust 移植**。
- 未设 `MIAIR_AP2_TARGET` 时只落 WAV（P3 行为），便于回滚与验收。
- runtime 镜像 ~1.15GB，是过渡底座；P5 需换静态 ffmpeg 或精简多阶段。
- `MIAIR_TS_PROBE=1` 的落盘已加 512KB 上限（与 Python 对齐）。
- WAV 头是 44B 占位，会话结束回填 RIFF；`assert_wav.py` 两种都支持。
