# P7 进展：Python 下线 / 镜像换底座 / 音量控制 / 双实例（2026-11-16 20:23–21:00）

## 1. Python 0.2.0 已下线

- 停止并 `restart=no`：`miair-play`（Python 0.2.0）、`relaxed_solomon`（Python 0.2.0）、`shairport-test`、`nifty_knuth`。
- `docker-compose.yml` 移除 `miair-play` 服务与 `profiles: rollback`；注释里保留手工回滚命令。
- **镜像 `miair-play:0.2.0` 未删除**（631MB），作为最后回滚手段：
  ```bash
  docker run -d --name miair-play-rollback --network host \
    -v /root/docker/miair_play/data:/data miair-play:0.2.0 \
    --name MiAirPlay-Test --address 192.168.50.250 \
    --raop-mode classic --raop-target 192.168.50.2:5000 --capture-dir /data
  ```
- 当前只剩 `miaird`（0.3.0）一个本项目容器。

## 2. 镜像换底座：不再依赖 Python 镜像

`Dockerfile.p1` 的 runtime 从 `FROM miair-play:0.2.0` 改为 `FROM debian:bookworm-slim` + Debian ffmpeg。

```dockerfile
FROM debian:bookworm-slim
RUN sed -i 's|deb.debian.org|mirrors.aliyun.com|g; s|security.debian.org|mirrors.aliyun.com|g' \
        /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends ffmpeg \
    && rm -rf /var/lib/apt/lists/*
```

关键事实：
- `deb.debian.org` 在该网络**不可达**（不是 GPG 问题，实测 `Connection timed out`）；阿里云镜像源 1.3MB/s 可用。
- bookworm-slim 的源文件是 `/etc/apt/sources.list.d/debian.sources`（deb822），**没有** `/etc/apt/sources.list`。
- builder 是 `rust:1.83-slim`（同 bookworm / glibc 2.36），与 runtime ABI 一致。
- 容器内 **无 Python**，`ffmpeg 5.1.9`。

体积：**637MB → 543MB**（移除 Python 运行时）。剩余 463MB 是 Debian ffmpeg 的全套编解码器依赖（libavcodec 15MB + libavfilter 13MB + 大量 libx264/x265/vpx 等）；静态 ffmpeg 源（johnvansickle / ffmpeg.org）在该网络不可达，进一步瘦身需用阿里云 Debian pool 的 ffmpeg 源码自编译最小版本（`--disable-everything --enable-demuxer=mpegts --enable-decoder=aac --enable-muxer=s16le`），属于独立优化项。

## 3. 音量控制（手机音量键 → PC 音箱）

此前 `SetVolume(0x000C)` 只记录并 ACK，Python 版也不下发，接收端音量恒为 1.0。

实现：
- `audio.rs`：`static REQUESTED_VOLUME: AtomicI32`（-1 表示未收到过 SetVolume，此时不覆盖接收端音量）；
  `volume_to_db(pct)` = `20*log10(pct/100)`，0% → -144dB（接收端判静音）；
  `Ap2Sender::set_volume()` 发 `SET_PARAMETER /stream` + `Content-Type: text/parameters`，body `volume: -7.123456\r\n`；
  `run_ap2_output` 每帧比对，变化时下发（失败也置位，避免 43 次/秒重试刷日志）。
- `control.rs::set_volume`：存 `self.volume` 后调 `crate::audio::set_requested_volume()` 并打日志。
- 新增单测 `volume_percent_maps_to_airplay_db`（100%→0dB、50%≈-6.02dB、10%≈-20dB、0%→-144dB、越界按 100%）。

真机验证（`192.168.50.252` 投送中按音量键）：
```
MiPlay SetVolume: 44%
AP2 音量已同步到接收端: 44%
```
无错误。接收端源码按 `10^(dB/20)` 还原线性增益，与我们的换算一一对应。

**行为变化**：手机音量键现在控制 PC 音箱音量（AirPlay 语义）；未按过音量键前不改变接收端原音量。

## 4. 双实例门禁（`.252` + `.253`）

启动方式（同一容器内两实例，各自绑虚拟 IP）：
```bash
MIAIR_INSTANCES="MiAirPlay-Rust@192.168.50.252@192.168.50.10:5000;MiAirPlay-Rust-2@192.168.50.253@192.168.50.10:5000" \
  docker compose up -d --force-recreate miaird
```
结果：`192.168.50.252:8899` 与 `192.168.50.253:8899` 各自 LISTEN；手机妙播面板并列显示
`MiAirPlay-Rust` / `MiAirPlay-Rust-2`（device_id `A95000FC` / `A95000FD`）；两台可分别投送并各自出声。

### 这一步暴露并修掉了 3 个单实例测不到的真 bug

1. **RTSP 请求 CSeq 硬编码校验**：手机切换投送目标时会延续上一条 WFD 会话的 CSeq，
   第二台首个 OPTIONS 已是 CSeq 6，`expected OPTIONS CSeq 1` 直接失败。
   → 改为 `expect_method()`：只校验方法、回显实际 CSeq。
2. **RTSP 响应 CSeq 硬编码校验**：手机对我方发起的 SETUP 也回显延续的 CSeq，
   `expected RTSP 200 CSeq 2` 失败。→ `require_response()` 只校验 `RTSP/1.0 200`。
3. **手机跳过 SETUP 复用旧 RTP 绑定**：第二台握手成功后 `pes_completed=0`、
   ffmpeg 因无输入退出码 1。→ 收到 `TIME_OFFSET` 且 `session_id` 为空时**补发 SETUP**，
   把 RTP 重新绑到新连接；同时 Ready 阶段忽略迟到的 200（不再回包）。

同时把 `process()` 从「按 phase 严格推进」改为「按消息类型分发」：响应走 phase 分支，
请求按 method 分发（`OPTIONS`/`TIME_OFFSET`/`SET_PARAMETER` trigger/codecs 等），
首包仍强制 OPTIONS 以保留乱包防护。`tests/miplay_rtsp.rs` 的
`rtsp_rejects_out_of_order_and_missing_session` 仍通过。

真机证据：
```
[192.168.50.252] MiPlay OpenDevice: wfd://192.168.50.166:43311
WFD RTSP 握手完成，会话 READY
MiPlay 检测到非静音 PCM: 输入后 161ms, peak=19320
[192.168.50.253] MiPlay OpenDevice: wfd://192.168.50.166:43395
WFD 补发 SETUP（手机复用会话、未重新绑定 RTP）
WFD RTSP 握手完成，会话 READY
MiPlay 检测到非静音 PCM: 输入后 111ms, peak=19912
解密统计 DecryptorStats { pes_completed: 95, ... }
```

日志前缀 `[虚拟IP]` 由 `tcp.rs` 的 OpenDevice 日志输出，用于区分多实例。

## 5. 本轮改动文件

| 文件 | 改动 |
|---|---|
| `docker-compose.yml` | 移除 Python 回滚服务，注释保留手工回滚命令 |
| `miaird/Dockerfile.p1` | runtime 换 `debian:bookworm-slim` + 阿里云源装 ffmpeg |
| `miaird/src/audio.rs` | 全局音量原子变量、`volume_to_db`、`Ap2Sender::set_volume`、每帧同步、单测 |
| `miaird/src/miplay/control.rs` | `set_volume` 转发到 AP2 |
| `miaird/src/miplay/rtsp.rs` | `expect_method` / 放宽响应校验 / method-driven dispatch / 补发 SETUP |
| `miaird/src/miplay/tcp.rs` | OpenDevice 日志加虚拟 IP 前缀 |

## 6. classic RAOP 输出（已实现，接收端受限）

- `audio.rs::run_classic_output`：48k PCM 用内置 `Resampler` 转 44.1k，写入
  `raop_play -p <port> -v 80 -t 0 <host> -` 的 stdin（参数对齐 `raop_sink.py`）。
- 目标写法：`MIAIR_INSTANCES` 第三段加 `classic://` 前缀，例如
  `MiAirPlay-Classic@192.168.50.253@classic://192.168.50.2:5000`；`media.rs` 按前缀分流，
  不需要改配置结构。
- 镜像里 `COPY --from=miair-play:0.2.0 /usr/local/lib/miair/raop_play-linux-x86_64`：
  实测该二进制只依赖 `libstdc++/libm/libgcc_s/libc`，bookworm-slim 装 `libstdc++6` 即可。

真实证据（`.253` 投送）：
```
[192.168.50.253] MiPlay OpenDevice: wfd://192.168.50.166:38691
MiPlay classic RAOP 输出已启动 → 192.168.50.2:5000
classic RAOP 首个 PCM 块已推送 (3528B @44.1k)
shairport-test: connection 1 → *fatal error: could not initialise the codec context
```
即 **raop_play 已连接并推流**，最终出声卡在 `shairport-test` 自身 codec 初始化失败
（交接文档记过的既有问题，重启后仍复现）。SHIELD `192.168.50.153:53205` 当前离线，
因此 classic 的「出声」需换一台健康的 AirPlay 1 接收端复测；代码侧无需再改。

验证后已停 `shairport-test`，恢复单实例 AP2 配置（`.252` → PC 接收端）。

## 7. 剩余

1. classic 最终出声验收（需健康 AirPlay 1 接收端：SHIELD 上线或修好 shairport 的 codec）。
2. 镜像 543MB → 目标 <200MB：静态 ffmpeg 源不可达，需从阿里云 Debian pool 取 ffmpeg 源码
   自编译最小版本（`--disable-everything --enable-demuxer=mpegts --enable-decoder=aac
   --enable-muxer=s16le --enable-filter=aresample --enable-protocol=pipe`）。
3. Settings 页配置持久化。
4. Python pytest 71 项对等迁移 + 正式上线验收（当前线上已是 0.3.0 单实例）。
