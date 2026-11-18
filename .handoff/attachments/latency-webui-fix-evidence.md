# 播放延迟 + WebUI 白屏修复证据（2026-11-16 00:16–01:25，WorkBuddy 第 5 轮）

用户反馈两件事：**「音频播放存在好几秒的延迟」**、**「WebUI 打不开」**。均已定位、修复并真机验收。

## 1. WebUI 白屏（确定根因，已修）

- 现象：HTTP 层全通（`/`、`/api/health`、`/api/dashboard`、JS/CSS 全 200，MIME 正确），
  但 Chrome DevTools Protocol 抓到 `Uncaught TypeError: Cannot read properties of undefined (reading 'time')`，
  `#root` 为空 → React 整棵树卸载。
- 根因：`webui/src/pages/Overview.tsx` 里 `const latest = activity[0]`，
  而 `api.ts` 的初始快照 `EMPTY.activity = []`（首帧 fetch 完成前渲染）→ `latest.time` 抛异常。
  后端 dashboard 字段齐全，不是接口字段缺失。
- 修复：
  - `Overview.tsx`：`const latest = activity?.[0]`，展示处改为 `latest ? … : "暂无事件"`。
  - `api.ts`：新增 `normalize()`，对每个数组/对象做兜底（`Array.isArray`、`...EMPTY.nowPlaying`、`...EMPTY.meta`），
    后端任何字段缺失都不会再白屏。
  - 顺手把两块残留假数据改成真值：`活跃会话 = meta.sessions`、`今日播放 12.4 分钟 → PCM 峰值 = meta.pcmPeak`。
- 验证（无头 Chrome + CDP，本地探针 + 线上）：
  - 后端返回 `{}` 的极端场景：`#root` 17KB，显示「最近事件 · 暂无事件」，无 JS 异常。
  - 真实 dashboard：显示「1 台虚拟音箱 / PCM 峰值 25771 / 已运行 15 分钟」。
  - 线上 0.3.0：DOM 18KB、**ERRORS 0**（仅 favicon 404），首页引用 `index-BU6rbuSF.js`。

## 2. 音频延迟（确定根因，已修）

### 根因：无界 channel + 启动握手期间堆积

- `media.rs` 用 `mpsc::unbounded_channel` 把 ffmpeg 的 48k PCM 交给 AP2 任务；
  `audio.rs::run_ap2_output` 按 43.07 帧/s（1024 samples/44100）严格实时发送。
- **AP2 RTSP 握手耗时约 4.2 秒**（真机时间线：`18.386` 任务启动 → `18.434` pair-verify →
  `22.551` 会话就绪；中间是接收端 fp-setup 的 FairPlay 派生，属第三方程序固有开销）。
- 这 4.2 秒里 ffmpeg 持续吐 PCM 进无界队列（≈ 4.2s × 192000 B/s ≈ 800KB），
  握手完成后按实时速度慢慢消化 → **形成永不追平的约 4 秒固定延迟**。
  Python 桥版是同步 `write()` + stale 丢弃（有背压），Rust 换成 channel 后把背压解耦了，才引入此问题。

### 修复

- `media.rs`：`unbounded_channel` → 有界 `mpsc::channel(24)`（24 × 20ms = 480ms）；
  满时用 `try_send` 丢新块并计入 `FULL_DROPS`，**绝不阻塞解码链路**。
- `audio.rs::run_ap2_output`：每轮 `try_recv` 排空队列，重采样后对滞留量做上限裁剪
  `MAX_PENDING_BYTES = 44100*4*0.15`（150ms），按 4 字节对齐 `drain`（防左右声道错位），
  超出部分即「快进丢弃」并打 `AP2 延迟控制` 日志。
- `media.rs` ffmpeg 增 `-fflags +nobuffer -max_delay 0`（已在服务器镜像里验证参数有效）。
- Python 版 `PACE_LEAD_SECONDS=0.05` / `PACE_STALE_THRESHOLD=0.5` 保持不变，sync 包字节布局
  与 `build_sync_packet` 逐字段一致（已复核，不是延迟源）。

### 真机验收（0.3.0 新镜像 `04d0f53ec…`）

- 投送时间线：`OpenDevice wfd://192.168.50.131:39123` → 3 条 WFD 回连 →
  `RTSP READY` → `首个媒体帧` → `非静音 PCM peak=15636 (输入后 426ms)` →
  `AP2 会话就绪` → `首个音频帧`。
- 稳态：`AP2 节流统计 10000 帧 / 232.1s = 43.08 帧/s`，近 2 分钟 **0 个 ERROR/panic/拒绝**；
  WAV 以精确 192000 B/s（1.0x 实时）增长，上游无突发积压。
- 接收端：`PairVerified: True` → `Audio playback started` → `playing=True`、
  `queued=dequeued`、`socketErrors=0`、持续 `silence=False`。
- 手机面板：`MiAirPlay-Rust` 蓝底 + 白色勾选 + 音量条，《如诗一般的形容妳》01:29/04:26 播放中，无转圈。
- WebUI dashboard：`sessions=1, pcmPeak=15636`，4 条真实活动事件。
- 本地 `cargo test` 48 项全绿；`npm run build` 通过。

### 剩余延迟边界（如实说明，不是本轮代码缺陷）

1. 启动时接收端 fp-setup 派生约 **4.2 秒**（第三方 C# 程序固有），期间新版丢弃旧 PCM，
   所以是「等待出声」而非「播放永久落后」。
2. PC 接收端 `AudioOutputService` 的 `StreamingWaveProvider.QueuedBuffers` 稳态约 **60 帧 ≈ 1.4 秒**
   （`PREBUFFER_PACKETS=4` 后 DirectSound 初始化期间堆积且不回吐），属接收端自身播放缓冲，
   任何 AirPlay 发送端都会有。若要进一步压低，需要改接收端源码/参数，不在 Rust 侧。
3. 手机妙播源端自身的 jitter buffer 无法从接收端消除。

## 3. 服务器事故：内存被遗留 tcpdump 吃满（已处理，必读）

- 症状：`docker compose build` 跑 30+ 分钟不结束、sshd 反复 `Connection timed out during banner exchange`、
  部分 SSH 命令 SIGTERM。
- 诊断：`MemTotal 3.95GB / MemAvailable 130MB / SwapFree 16KB`；`/tmp` tmpfs 1.9G 占 99%。
- 根因：两个**遗留 tcpdump 进程**（PID 361、8302，从 11-15 18:00 一直跑）持有
  `/tmp/miair_neg_all.pcap` (1.1G) 与 `/tmp/miair_tcp.pcap` (720M)。
  文件删了但句柄未释放，tmpfs 空间一直不回收 → 内存耗尽 → rustc 疯狂换页。
- 处理：`kill -TERM/-KILL 361 8302` 后 `/tmp` 降到 17MB、`MemAvailable 2.28GB`、
  `SwapFree 1.5GB`，构建立刻推进并在一分钟内产出镜像。
- **以后部署前先查 `ps | grep tcpdump` 与 `df -h /tmp`**。busybox `find -printf` / `-size +50M`
  不支持，清理请改用 `du -a /tmp | sort -rn | head`。

## 4. Dockerfile 构建陷阱（P7 待优化）

`Dockerfile.p1` 里 `COPY miaird/src ./src` 在 `RUN cargo build --release` 之前，
**任何 src 改动都会让 cargo 层缓存失效，167 crates 全量重编译**（`CARGO_BUILD_JOBS=2`，
内存紧张时 30–50 分钟）。建议改成依赖分层：先用占位 `main.rs`/`lib.rs` 编译依赖并缓存，
再 `COPY src` 做增量编译。本轮未改（避免再触发一次全量编译）。

## 5. 本轮改动文件

| 文件 | 改动 |
|---|---|
| `webui/src/pages/Overview.tsx` | `activity[0]` 空值保护；活跃会话/PCM 峰值改真数据 |
| `webui/src/data/api.ts` | 新增 `normalize()` 响应兜底 |
| `miaird/src/miplay/media.rs` | 有界 channel、`try_send` 丢新块、ffmpeg 低延迟参数 |
| `miaird/src/audio.rs` | `run_ap2_output` 排空队列 + 150ms 滞留上限 + 快进丢弃日志 |
| 服务器 | 最终 dist 拷入容器并打进镜像；镜像 `miair-play:0.3.0` 重建；容器 `miaird` 重启 |

## 6. 部署/复现命令

```bash
# 本地
cd /e/Project/miair_play/miaird && cargo test --offline
cd /e/Project/miair_play/webui && npm run build

# 上传（/tmp tmpfs 会满，传到项目目录）
cd /e/Project/miair_play && tar czf /tmp/fix.tgz miaird/src/audio.rs miaird/src/miplay/media.rs webui/dist
scp /tmp/fix.tgz Home-PVE-iStoreOS:/root/docker/miair_play/fix.tgz
ssh Home-PVE-iStoreOS 'cd /root/docker/miair_play && tar xzf fix.tgz && rm -f fix.tgz && docker compose build miaird && docker compose up -d --force-recreate miaird'

# 只改前端时可免重建二进制：
#   docker cp webui/dist/. miaird:/usr/local/share/miair/webui/
# 但重启容器会回退，需把 dist 也打进镜像。
```

## 7. 追加：用户报「PC 端没声音」（01:30–01:36）

### 分层诊断口径（先看接收端 `AddSamples allZeros=`）

| 现象 | 结论 | 处理 |
|---|---|---|
| `allZeros=True`（连续） | **源端就是静音流**：手机播放器处于暂停 `state=2`，投送的是静音帧 | `adb shell input keyevent 126` 恢复播放 |
| `allZeros=False` 但听不到 | **PC 输出侧问题**：应用会话音量/设备路由异常 | 重启 `AirPlay.exe`（重置会话音量 + 重新绑定当前默认设备） |
| 容器无 `非静音 PCM` 日志 | 同上，解码结果全零 | 先查手机 `dumpsys media_session` 的 `state=` |

容器侧的「非静音 PCM」日志只在**首次**检测到 peak≥128 时打印一次，之后转静音不会重复提示 ——
排查时必须看接收端 `AddSamples` 的 `allZeros`，不要只看容器日志。

### 本轮实际发生的是两层叠加

1. 第一次诊断时手机 `state=3` 播放中、接收端 `allZeros=False, playing=True, queue=60`，
   但用户听不到 → **AirPlay.exe 的 Windows 音频会话异常**（应用音量/设备绑定）。
   重启接收器后恢复。
2. 重启后重新投送，手机 `state=2`（暂停），接收端连续 `allZeros=True` → 投送流本身静音。
   `keyevent 126` 恢复播放后出现 `非静音 PCM`，接收端 `allZeros=False`，用户确认有声。

### 隐患：Steam 串流残留的按应用音频路由

`HKCU\Software\Microsoft\Internet Explorer\LowRegistry\Audio\PolicyConfig\PropertyStore` 里
AirPlay.exe 有两条记录：

```
33a1c31_0  → hdaudio#func_01&ven_10de...topo01   （DELL U2723QX / NVIDIA HDMI，正确）
ec5b2583_0 → root#steamstreamingmicrophone...    （Steam 虚拟录音设备，异常残留）
```

第二条是 Steam 串流时把桌面音频接到虚拟麦克风留下的。若再次出现「播放正常但无声」，
可优先怀疑它：在 Windows「设置 → 系统 → 声音 → 应用音量和设备首选项」把 AirPlay 指到
当前扬声器，或删除 `ec5b2583_0` 这个键（删前先导出备份）。

### 本机可用输出端点（供以后排查）

- `DELL U2723QX`（NVIDIA HD Audio，已接音箱，**默认输出，正常**）
- `Steam Streaming Speakers`（虚拟，串流用，本机不发声）
- 三个 `NVIDIA Output` 均为 `DeviceState=8`（已拔出）
- **没有板载 Realtek 端点**（不要按「声卡坏了」方向排查）

### 稳态（恢复后）

`AP2 节流统计 … 42.99 帧/s`（从暂停恢复后有短暂丢帧，逐步收敛回 43.07）、容器 0 错误、
接收端 `playing=True`、`queued=dequeued`、`socketErrors=0`。

