# P4 纯 Rust + P5 多实例 + P6 WebUI 验收（2026-11-15 22:51–23:??，第 4 轮接续）

用户指令：「P4也要实现纯RUST，然后实现P5和webui」。**三项全部完成并真机验收通过。**

---

## 1) P4：AP2 假 FairPlay 发送端纯 Rust 化

新增 `miaird/src/audio.rs`（约 550 行），删除 `miaird/scripts/ap2_bridge.py` 的镜像加载，
`FfmpegDecoder` 改为进程内 mpsc → `audio::run_ap2_output`，**不再有任何 Python 进程**。

**关键简化（与 Python 侧交叉验证）**：
- `KEY_MSG_MODE3`/`EKEY_MODE3` 是固定真机常量 → FairPlay3 `decryptAESKey` 结果恒为
  `63082ff46b87d13d8211e048a696d914`（交接文档黄金向量），预计算硬编码，
  **无需移植 6178 行表驱动 `_fairplay3.py`**。
- `eiv` 固定 00..0f，两个 SETUP 的 binary plist 完全固定 → 硬编码模板；
  端口恒 7003/7002（Python 也 fallback 到该默认值），无需 plist 解析器。
- 48k→44.1k 重采样用进程内线性插值（`Resampler`），不再依赖外部 ffmpeg 重采样。

**离线依赖**（联网 `cargo add` 后重新 `cargo vendor`，vendor 132 → 167 crates，全部 rust 1.83 兼容）：
`x25519-dalek =2.0.1`（static_secrets）、`ed25519-dalek =2.1.1`、`curve25519-dalek 4.1.3`、
`axum =0.7.9`（+26 crates）、`futures-util =0.3.34`（**必须 `default-features=false, features=["std"]`**，
否则拉不在 vendor 的 `futures-macro`）。

**10 项跨语言黄金向量单测**（`audio.rs` 内联，全绿）：
AES-CBC / AES-CTR(128 位大端 initial_value) / SHA512 派生与 pycryptodome 一致；
X25519 公钥与 DH、Ed25519 公钥与 rfc8032 签名与 pycryptodome / Python `ap2_sender.x25519` 一致。

### 踩坑（必读）
- **`PairVerified: False` → `POST /fp-setup 401`**：最初把 RTSP 头与二进制 body 分两次
  `write_all`，接收端按单次 TCP read 切报文，把随后到达的 body 当成新请求
  （`Unrecognized data ... 01000000...`）。**修复：head+body 拼成一个 Vec 一次写入**
  （Python 版也是一次 `writer.write(head+body)`）。修后 `PairVerified: True`。
- `ACTIVE_REMOTE` 固定 `A1B2C3D4E5F60718`，所有请求必须同一个值；接收端按它索引 session。
- pair-verify step2 的 AES-CTR 必须从 `IV+4` 块起（接收端先 `ProcessBytes(64B zeros)` 消耗 0..3）。
- 请求行必须相对路径（`/fp-setup`），完整 URI 匹配失败。
- TEARDOWN 不带 body 时接收端报 `stream is too short to be a valid binary plist`，**无害**。

## 2) P5：多实例 + CLI + 部署固化

- `main.rs` 重写：手写 CLI（**不用 clap**，clap_lex 需 edition2024），支持
  `--instance NAME@ADDRESS[@AP2_TARGET]` 可重复、`--name/--address/--port/--ap2-target`、
  `--web-port/--web-dir/--log-level`；环境变量 `MIAIR_INSTANCES`（分号分隔）兼容旧变量。
- **per-instance AP2 target**：`WfdConfig.ap2_target` → `FfmpegDecoder::start(..., ap2_target)`，
  不再读全局 `MIAIR_AP2_TARGET`（多实例会串线）。`MIAIR_AP2_TARGET` 已废弃。
- `docker-compose.yml` 切 `miair-play:0.3.0`（service `miaird`，容器 `miaird`），
  Python 0.2.0 移到 `profiles: ["rollback"]` 保留回滚。
- `.dockerignore` 原来排除了整个 `webui`，改为只排除 `webui/node_modules` / `webui/src`，
  否则 `COPY webui/dist` 报 `"/webui/dist": not found`。
- WebUI 端口 **18080**（8080 被 frpcdeck 占用、8090 也被占）；`EXPOSE 18080`。
- `RUST_LOG=miaird=info,miaird::lyra=warn`（lyra 每帧 INFO 会刷爆诊断页 200 条环形缓冲）。

## 3) P6：WebUI 后端 + 前端接真数据

- `miaird/src/web.rs`（axum）：`GET /api/dashboard`（对齐 `webui/src/data/mock.ts` 契约）、
  `GET /api/events`（SSE，2s refresh）、`GET /api/health`、`/` + `/assets/*` 托管 `webui/dist`。
- `WebLogger` 包裹 env_logger，把**真实容器日志**同步进环形缓冲（诊断页不是伪造数据）。
- 关键路径埋点：`set_session` / `report_peak` / `emit`（OPEN、WFD READY、非静音 PCM、AP2 就绪、上线）。
- `captures` 实时扫描 `/data/capture-*.wav`（大小/时长/峰值/PASS 判定）。
- 前端新增 `webui/src/data/api.ts`（`useSyncExternalStore` 共享 store + 5s 轮询 + SSE），
  5 个页面从 `mock.ts` 常量改为 `useDashboard()`；`App.tsx` 挂载时 `startDashboardSync()`。
  `npm run build` 成功（171.9KB JS / 30.5KB CSS）。

## 4) 真机验收（0.3.0 容器，2026-11-15 16:06 UTC）

```
MiPlay OpenDevice: wfd://192.168.50.166:39415 mirrorMode=1
WFD RTSP 握手完成，会话 READY
MiPlay AP2 音频输出(纯 Rust)已启动 → 192.168.50.10:5000
AP2 pair-verify 完成
MiPlay 检测到非静音 PCM: 输入后 372ms, peak=25771
AP2 纯 Rust 会话就绪 → 192.168.50.10 (data=7003 control=7002)
AP2 纯 Rust 首个音频帧已发送 (4096B)
```
- **PC 接收器**：`PairVerified: True` → `Audio playback started` → 4000+ 帧
  `silence=False`、`playing=True`、`queued=dequeued`、`socketErrors=0`。
- **WebUI**：`GET /api/health` → `{"ok":true,"version":"0.3.0","instances":1}`；
  `/api/dashboard` → `sessions=1, pcmPeak=25771`，activity 含
  「新投送会话已建立 / WFD RTSP 握手完成 / 检测到非静音 PCM / AP2 纯 Rust 输出就绪」，
  61 条真实日志、8 个 WAV 捕获；静态页与 JS 均 HTTP 200；SSE 收到
  `data: {"type":"refresh","tick":1}`。
- 本地 `cargo test --offline` **48 项全绿**，`cargo build --offline --release` 通过；
  服务器 rust 1.83 构建 `miair-play:0.3.0` 成功。

## 5) 诚实边界（P7 待办）

- **镜像未瘦身**：runtime 仍以 `miair-play:0.2.0` 为底座（内含 Python 运行时，
  但守护进程是纯 Rust、不加载任何 Python 代码），因为 bookworm 的 apt GPG 校验失败
  且 trixie ffmpeg 依赖 glibc 2.41。需换静态 ffmpeg + trixie-slim，才能兑现 ~30MB 目标。
- **双实例未真机验证**：CLI/compose 已支持 `MIAIR_INSTANCES`，但本次只跑单实例；
  5355/组播在多实例下是否冲突待验证（P5 门禁「双音箱双目标」尚未过门）。
- **歌曲元数据**：`nowPlaying` 只有实时状态/峰值，没有解析手机 `SetMediaInfo` 的歌名封面。
- Python 71 项测试尚未镜像为 cargo test；`docker-compose.yml` 默认只起 Rust，
  0.2.0 用 `--profile rollback` 拉起。
