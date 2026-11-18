# Work Handoff

| 项 | 值 |
|---|---|
| 交接时间 | 2026-11-18 22:35 |
| 来源工具 | ZCode（GLM，第 7 轮；历史链：Qoder 11-15 → WorkBuddy 11-16 → ZCode 11-17～11-18） |
| 项目路径 | `E:\Project\miair_play`（交出方视角；**非 git 仓库**，不要执行 git 命令） |
| 交接轮次 | 第 7 轮（增量：继承第 1–6 轮全部内容；本轮 = classic RAOP 元数据/进度转发全链路 + 三缺陷修复 + 部署验证，阻塞在 AirCast 渲染器缓存） |
| 设备指纹 | `8211432f84a7` · windows-x86_64（本机实测一致，属本机交接） |
| 技术栈 | **双轨**：Python 3.10.6（线上 0.2.0，行为冻结，仅参考/回滚）+ Rust 0.3.0（迁移目标，本地 1.100 / 服务器编译镜像 1.83）+ vendor C（libraop 发送端，自建控制通道） |
| 服务器 | `192.168.50.2` iStoreOS，SSH 别名 `Home-PVE-iStoreOS`（root 免密），项目目录 `/root/docker/miair_play` |
| 运行态（11-18 22:26 实测） | `miair-play:0.3.0` 容器 `miaird`，**自动桥接模式**：2 实例在线（.253→SHIELD classic://192.168.50.153:32879 / .251→电视 auto://192.168.50.50:47000）；WebUI `http://192.168.50.2:18080`；shairport339（.2:5000）常驻可测；**SHIELD 实体已从 .151 换到 .177**（网络 adb 已开） |
| 当前阻塞 | ⛔ **HAOS(.153) 的 AirCast 插件缓存 SHIELD 旧 IP .151**（ARP 实锤），Cast 腿死 → 需**用户在 HA UI 重启 AirCast 插件**，重启后即可真机验证 SHIELD 歌名/封面/进度显示 |
| 运行模式 | **自动桥接模式（默认）**：发现→设备镜像→实例全自动；WebUI「设备」页只有启用/协议/重命名三控件 |
| 用户工作方式要求 | **长耗时任务放后台跑，不要阻塞、不要占用其它进度**；不要反复等真机/编译验证浪费用户时间 |

## 0. 给接手模型的指令

1. **设备判定**：按文末算法重算本机指纹，与「设备指纹」比对。一致 → 本机交接，跳过环境检查；不一致 → 按 7.1 清单逐条跑检测命令，有缺失先向用户汇报（停止 / 安装后继续 / 提供路径），**不要自行安装**。
2. **本项目不是 git 仓库**：用 `ls`、文件时间戳、`grep` 核对现状，不要跑 `git status`。
3. **长耗时任务一律后台执行**：编译、全量测试、真机投送、抓包等用后台任务 + 轮询结果，不要在前台空等；能并行的并行。用户明确没时间陪等。
4. 依次打开附件索引 ⭐ 项：`classic-raop-metadata-forwarding.md`（本轮 classic 元数据转发/冒烟证据/重编流程）、`auto-bridge-mapping-evidence.md`（发现镜像模型）、`zcode-handoff-round6-evidence.md`（第 6 轮基线）。
5. 从「任务规划」第 1 条未完成项开始。文档未覆盖的问题先问用户，**不要凭空改协议**。
6. **部署前必查**：`ssh Home-PVE-iStoreOS 'ps | grep tcpdump; df -h /tmp'` —— 曾因遗留 tcpdump 占满 1.9G tmpfs 导致内存耗尽、sshd 超时、编译卡 30 分钟（详见 `latency-webui-fix-evidence.md` §3）。
7. 容器由 `docker compose` 管理，勿用临时 `docker run`；`MIAIR_AP2_TARGET` 已废弃，输出目标写在 `MIAIR_INSTANCES` 第三段。
8. **跨设备重建镜像前**：`vendor-bin/` 本地只有 `raop_play`，需先跑 `scripts/fetch-static-ffmpeg.sh`（走 SOCKS5）补齐 ffmpeg/libcrypto/libssl，否则 `docker build` COPY 失败。本机交接可跳过（服务器镜像已含）。

## 1. 任务背景与目标

把局域网 AirPlay 设备桥接进小米妙播协议：每台 AirPlay 设备虚拟成一个小米妙播接收端（独立 IP），手机妙播列表一键投送，音频经桥解密解码后转发到 AirPlay 设备。

**用户诉求（贯穿全程）**：「全部桥接程序尽可能改用 Rust，Rust 无法满足的部分用 C++，保证性能和效率」。已批准 P0–P7 八阶段计划，每阶段过真机门禁才进下一步；Python 0.2.0 镜像保留回滚。后期追加诉求：「透传 AirPlay 音箱名 + 有封面时网页端/接收端都显示封面图」（已完成，见附件）。

**验收要点**：手机妙播选中虚拟设备 → 蓝底勾选、不转圈 → 手机与 PC/音箱同步出声 → WebUI 实时显示真实会话、峰值、日志、封面。

**诚实预期（勿推翻）**：音频码率下 Python 并非 CPU 瓶颈；Rust 收益是单一静态二进制、镜像 631MB→172MB、消除 GIL 抖动。ffmpeg 作为外部静态子进程复用；AP2 发送已纯 Rust，classic RAOP 已用 `raop_play` 子进程实现（出声待健康接收端复测）。

## 2. 项目概况

```
src/miair_play/            Python 0.2.0（线上冻结；仅移植参考与回滚）
  lyra/ discovery/ miplay/  发现(mDNS/KCP)、TCP8899、WFD/RTSP、PES 解密
  audio/                    ap2_sender.py / raop_sink.py(classic 参考)
webui/                      React 19 + Vite 6 + Tailwind（5 页面，已接真实 REST/SSE + 封面）
miaird/                     ★ Rust 0.3.0（迁移目标，已全部实现）
  src/main.rs              手写 CLI 多实例装配 + WebLogger + WebUI 启动
  src/audio.rs             ★AP2 纯 Rust：X25519/Ed25519/假FairPlay/RTSP/UDP/重采样/节流/封面/音量
  src/artwork.rs           ★封面取回与状态（submit/fetch_now/snapshot/version）
  src/web.rs               ★axum REST + SSE + dist 托管 + /api/artwork + /api/settings
  src/miplay/media.rs      ★PES 解密、ffmpeg PCM 泵、WAV、有界队列 → AP2/classic
  src/miplay/{tcp,rtsp,control,wfd,safety,protocol}.rs  三条 TCP / RTSP 状态机 / 控制 / 互信 / 帧
  src/discovery/airplay_names.rs  ★mDNS 反查真实音箱名 + 唯一实例兜底
  src/lyra/{server,protocol,kcp}.rs + discovery/lan5355.rs + identity.rs
  tests/                    6 个测试二进制（identity/lyra_protocol/miplay_media/miplay_protocol/miplay_rtsp/python_parity）
  vendor/crates/            167 个离线 crate；vendor/kcp/ 为 ikcp.c+ikcp.h
  Dockerfile.p1             分层编译（依赖层+源码层）+ bookworm-slim runtime + 静态 ffmpeg
vendor-bin/                 静态二进制：raop_play（本地）/ ffmpeg+libcrypto+libssl（服务器镜像内）
scripts/fetch-static-ffmpeg.sh  走 SOCKS5 取回外部二进制
docker-compose.yml          miaird 服务；0.2.0 已下线（镜像保留手工回滚）
.handoff/                   本交接包
```

**本地命令（均已验证）**：

```bash
cd /e/Project/miair_play/miaird && cargo build --offline --release && cargo test --offline
cd /e/Project/miair_play/webui && npm run build
# Python 回归（仅参考，71 passed；必须用 3.10 解释器）
cd /e/Project/miair_play && PYTHONPATH=src "C:/Users/luqijian/AppData/Local/Programs/Python/Python310/python.exe" -m pytest tests/ -q
```

**服务器部署（/tmp 是 1.9G tmpfs，包要传到项目目录）**：

```bash
cd /e/Project/miair_play && tar czf /tmp/miaird.tgz miaird/src miaird/Cargo.toml miaird/Dockerfile.p1 miaird/Cargo.lock miaird/.cargo miaird/vendor webui/dist
scp /tmp/miaird.tgz Home-PVE-iStoreOS:/root/docker/miair_play/
ssh Home-PVE-iStoreOS 'cd /root/docker/miair_play && tar xzf miaird.tgz && rm -f miaird.tgz && docker compose build miaird && docker compose up -d --force-recreate miaird'
# 只改前端可免重编译：docker cp webui/dist/. miaird:/usr/local/share/miair/webui/（重启会回退）
```

## 3. 当前进度

### ✅ 已完成（Python 轨，线上冻结）

- 端到端：手机妙播 → lyra/KCP → TCP8899 → WFD/RTSP → MPEG-TS → PES 解密 → FFmpeg PCM → AirPlay 出声。
- 延迟优化（5.8s → ~250ms）：发送端时间戳节流 + 切换丢弃-快进；PC 接收器低延迟重编（`.bak` 原件保留）。
- M3 多设备独立 IP/MAC/device_id；`_get_state` 在 OPENED 即报 2（`control.py:332`）。
- pytest 71 passed。

### ✅ 已完成（Rust 轨 P0–P7 全部 + 三轮用户报障修复）

| 阶段 | 状态 |
|---|---|
| P0–P3 | ✅ 骨架 / lyra 传输 / 控制子集 / WFD+媒体（三条 TCP、RTSP READY、PES 解密、非静音 PCM） |
| P4 | ✅ 纯 Rust AP2：自实现 X25519+Ed25519+假FairPlay+RTSP+UDP；10 项跨语言加密单测；真机 `PairVerified: True` |
| P5 | ✅ 手写 CLI、`MIAIR_INSTANCES` per-instance 目标、compose `miair-play:0.3.0` |
| P6 | ✅ axum REST `/api/dashboard` + SSE `/api/events` + dist 托管；5 页面接真数据；WebLogger 采集真实日志 |
| 报障①转圈 | ✅ P3 未实现（OPEN 后须主动回连 3 条 TCP），已修 |
| 报障②WebUI 白屏 | ✅ `activity[0].time` 空数组崩溃 → 可选链 + `normalize()` 兜底 |
| 报障③延迟 | ✅ 无界 channel 握手期堆积 4s → 有界 `mpsc::channel(24)` + 150ms 滞留丢弃 |
| 报障④PC 没声音 | ✅ 两层：接收器 Windows 音频会话异常（重启）+ 手机 `state=2` 暂停投纯静音（`keyevent 126`） |
| P7-① 构建分层 | ✅ 依赖层占位预编译，改 src 重建 **34 秒**（原 30–50 分钟） |
| P7-② Python 下线 | ✅ 4 个旧容器停止 + compose 移除 rollback；镜像 0.2.0 保留回滚 |
| P7-③ 镜像瘦身 | ✅ **543MB → 172MB**：bookworm-slim + 静态 ffmpeg，无 Python/无 apt（详见附件） |
| P7-④ 音量控制 | ✅ 手机音量键 → `SET_PARAMETER volume`（dB）→ PC 音箱，真机 44% 同步 |
| P7-⑤ 歌曲元数据 | ✅ `mTitle/mArtist/mAlbum/mDuration(ms)/mCoverUrl/mSourceName` 接入 WebUI，新增 5 单测 |
| P7-⑥ 双实例 | ✅ `.252/.253` 各自 LISTEN + 分别出声；修 3 个 RTSP CSeq/SETUP bug |
| P7-⑦ WebUI 操作项 | ✅ 三按钮接真实接口（rediscover / capture stop|start / 跳日志） |
| P7-⑧ classic RAOP | ✅ 已过真机出声验收（2026-11-17 用户确认 OK；根因=shairport 4.x 接收端，换 bookworm apt 版 3.3.8 后精确还原，见附件） |
| 追加：封面全链路 | ✅ 服务端取回(`artwork.rs`) + WebUI 显示(`/api/artwork` + `CoverArt`) + PC 接收端显示(`ArtworkPresenter.cs`) |
| 追加：音箱名透传 | ✅ mDNS 反查(`airplay_names.rs`) + 唯一实例兜底 → RTSP 头 `X-Apple-Device-Name` |
| 追加：classic 元数据转发 | ✅ cliraop.c 控制文件通道(`-C`) + 桥侧 500ms 驱动 DAAP/ART/PROGRESS；shairport-sync 冒烟三条全 accepted；真机会话 DAAP/ART 均被 AirCast 200 接受（2026-11-18，见附件 `classic-raop-metadata-forwarding.md`） |
| 追加：WebP→JPEG 转码 | ✅ 手机 mArt=WebP 被 AirConnect 静默无视（raop_server.c:612 只认 image/jpeg）→ `artwork.rs:167 to_jpeg()` 入库前统一转码（image-webp+jpeg-encoder，已 vendor）；PC/AP2 路径同步受益 |
| 追加：本轮三缺陷修复 | ✅ ① raop_play stderr 改 spawn 即并发读取（管道 64KB 满会锁死流）+ 周期 "played" 行过滤不再吃掉转发额度；② 元数据 tick 由 select! 内每次重建 sleep 改为循环外 `interval`（biased+音频持续就绪时 sleep 永远轮不到→控制文件一次写不出，真机实锤）；③ 上游 cliraop `-t/-o` 参数映射颠倒顺修 |

### 🔄 进行中 / 未完成（1 项用户操作阻塞 + 低优先收尾）

- ⛔ **AirCast→SHIELD Cast 腿死（等待用户重启 AirCast 插件）**：真机证据链完整——桥→AirCast 腿完全正常（RTSP/RTP/DAAP/ART 全 200），但 SHIELD 端无 Cast 拉起、无 media session、无声；`tcpdump` 实锤 **HAOS(.153) 反复 ARP 查询 192.168.50.151**（SHIELD 旧 IP），SHIELD 现在在 **.177**。修复 = 用户在 HA UI（192.168.50.153:8123）重启 AirCast 插件让其重发现 .177。重启后按 §4 第 1 条验证。
- 🔄 **Settings 配置持久化**：`get_settings`/`put_settings` 已实现，但 webPort 等字段需重启容器生效（前端已提示）。低优先级。
- ⚠️ **延迟边界（非代码缺陷）**：classic RAOP 发送端实测 `player latency is 1250 ms`（libraop 对 AirPort 类固有限制，`raop_play -l` 可调但部分接收端会欠载爆音，默认不动）；AP2 接收端 `StreamingWaveProvider` 稳态 60 帧 ≈1.4s 属第三方 C# 程序。
- ⚠️ **建议用户给 SHIELD 做 DHCP 静态绑定**：IP 再变会复现同样的静默断链（AirCast 缓存）。

## 4. 任务规划（按序，动词开头；长耗时项后台执行）

1. [ ] **等用户重启 AirCast 插件后真机验证 SHIELD 显示**：手机投「SHIELD Android TV of LQJ+」（虚拟 .253）→ 看日志 `DAAP ... accepted` / `ART ... accepted`（应已在流）→ `adb -s 192.168.50.177:5555 exec-out screencap -p` 截 SHIELD 屏确认歌名/封面/进度条显示。投送驱动方法见 §7.2。
2. [ ] **若 SHIELD 显示封面但无进度/歌词**：进度走 `PROGRESS` 命令（LOG_DEBUG 级，`raop_play -d 4` 才可见）；歌词 mLrc 手机有推但 classic 通道未转发（DAAP 无歌词字段，需评估 LRC→third-party 扩展，先问用户）。
3. [ ] **确认 Settings 重启生效**：改端口等字段后重启容器验证，前端提示是否准确；低优先级。
4. [ ] **补 pytest→cargo 对等测试**：把 Python 71 项 pytest 的关键断言继续迁成 cargo test（现 84 项全绿）。
5. [ ] **真机整体验收 + 归档**：SHIELD 出声+显示通过后，手机投电视/PC 各回归一遍（PC 走 AP2 现在也应显示 JPEG 封面），更新本交接包为终版。

> 已完成项（无需再做）：构建分层、镜像瘦身到 172MB、Python 下线、音量、双实例、元数据、封面全链路、音箱名透传、classic RAOP 实现、WebUI 操作项。

## 5. 关键决策与约束（勿推翻）

### 协议硬事实（一轮轮真机验证得来，改了就断）

- **不黑盒试密钥/帧格式**：参考实现本地副本 `C:\Users\luqijian\AppData\Local\Temp\airplay2onwin-src\`。
- 常量：KCP `conv=0x12345678`、cmd `0x51/0x52`、监听 56666+60949、0x21 帧 `ptype=3` 且 f1 回显。
- 身份：`device_id = MAC[2:6]` 大写 hex；`.250–.254` 分配给虚拟音箱（DHCP 池 `.100–.249`）。
- **出站 WFD 必须绑源 IP**（`local_addr=(虚拟IP,0)`），否则手机 `ip not match` → TEARDOWN。
- mDNS/5355 响应源 IP 必须 == 虚拟 IP；**5355 QDCOUNT 必须 0**，SRV 端口 8899；`lyra_txt` AppData 按 240 字符切分。
- PES IV 按 `pes[7]` 标志位跳可选头后取；CBC 必须整 PES 一次解；`streamIV` 是持久状态。
- 现代 Safety 出站 IV 恒用 type-1 材料，入站先试 type-2 再回退；`SafetyAuthAck` 后必须补加密空 mediaInfoEx。
- **`_get_state` 在 OPENED 即报 2**，否则手机保持暂停。
- **AP2 spf 必须 1024**（4096B/帧，44.1k L16 双声道）。

### AP2（`audio.rs`）关键口径

- **RTSP 头 + 二进制 body 必须一次 `write_all`**：分两次写会让接收端把 body 当新请求（`Unrecognized data`）→ `PairVerified: False` → `/fp-setup 401`。
- **WFD RTSP 的 CSeq 不能硬编码**（`miplay/rtsp.rs`）：手机切换目标会延续旧 CSeq 且可能跳过 SETUP 直接 TIME_OFFSET。必须「只校验方法/200、回显实际 CSeq」，并在 TIME_OFFSET 且 `session_id` 空时**补发 SETUP** 重绑 RTP。
- pair-verify step2 的 AES-CTR 从 **IV+4 块**起（接收端先 `ProcessBytes(64B zeros)`）；所有请求同 `Active-Remote`；请求行用相对路径。
- **FairPlay3 派生密钥是常量** `63082ff46b87d13d8211e048a696d914`，无需移植 6178 行表驱动；`eiv` 固定 `00..0f` 使两个 SETUP plist 可硬编码。
- **PCM→AP2 必须用有界队列**：`unbounded_channel` 会在握手 4.2s 堆积数秒音频 → 永不追平延迟。保留 `MAX_PENDING_BYTES=150ms` + 排空队列 + 4 字节对齐快进丢弃。
- 接收端 `StreamingWaveProvider` 稳定 60 帧（≈1.4s），属第三方程序，改需重编 `AirPlay.dll`。

### Classic RAOP 元数据通道（2026-11-18 新增，勿推翻）

- **AirConnect 的 AirPlay 接收端只认 `image/jpeg`**：`downloads/libraop/src/raop_server.c:612` `strcasestr(p,"image/jpeg")` 不匹配即静默无视（还回 200，发送端误以为成功）→ 手机 mArt 的 **WebP 必须在桥侧转码**（`artwork.rs:167 to_jpeg()`，入库时统一 JPEG，重复推送按 JPEG 校验和去重）。
- **cliraop 控制文件协议**（`downloads/libraop/src/cliraop.c:198/273`）：`-C <file>`，多行 `DAAP <dur_ms> <b64标题> <b64歌手> <b64专辑>` / `ART <ctype> <b64图>` / `PROGRESS <elapsed_ms> <dur_ms>`；temp+rename 原子写、读后 unlink；**setter false（设备未就绪）保留 pending 重试，base64 非法丢弃+WARN**（strtok 改写入参 → 每行 malloc 拷贝再喂，pending 缓冲只读）。
- **桥侧 tick 必须用循环外 `tokio::time::interval`**（`audio.rs:706`）：`select!` 里每次迭代重建的 `sleep(500ms)` 在 biased+音频持续就绪时被无限饿死（真机实锤控制文件一次写不出）；interval 的 deadline 跨迭代累计。
- **raop_play stderr 必须 spawn 即并发读取**（`audio.rs:655`）：管道 64KB 满（~18 分钟连续播放的 "played" 行）会阻塞 raop_play 本体锁死音频流；周期行在桥侧过滤计数，其余转发（上限 200 行）。
- 上游 cliraop `-t/-o` 参数映射颠倒（-t 误设 am、-o 误设 md），已顺修为 `-t→et`、`-o→am`。
- `raop_play` stdin EOF 后不自行退出（缓冲排空逻辑），桥靠 `kill_on_drop` 收尾——冒烟脚本必须显式 `kill -9`，否则挂死。

### 构建与部署

- **服务器编译镜像 rust 1.83**（iStoreOS 代理唯一可达版本）；依赖已锁兼容版本（`uuid 1.17.0`/`tokio 1.43.0`/`indexmap 2.7.0`/`zeroize 1.8.1`/`socket2 0.5.9`/`base64ct 1.6.0`/`backtrace 0.3.74`），勿升。
- `clap` 已移除（edition2024 兼容问题），参数用手写解析 + 环境变量。
- `docker build` 必须 `--network host`；首次镜像拉取走 `docker.m.daocloud.io` 再 tag。
- `tar xzf` 只增不删：仅依赖变化时 `rm -rf miaird/vendor miaird/Cargo.lock` 后整包上传。
- `/tmp` 是 1.9G tmpfs：抓包必须 `kill` 进程再删文件，否则空间不回收。
- **静态 ffmpeg 用 `--chmod` COPY**（`RUN chmod` 会因 CoW 让镜像翻倍）；取回脚本 `scripts/fetch-static-ffmpeg.sh` 走 SOCKS5 代理。
- **验证 classic RAOP 勿用 shairport-sync 4.x**：L16 直接 fatal（codec context）、ALAC 解码失真（音调+噪声）。用 `scripts/shairport339-setup.sh` 部署 3.3.8（容器 `shairport339`，`.2:5000` + PCM 经 `.2:9999`，镜像 `miair-shairport339:latest`）；听流/抓流验证用 `scripts/pcm_tcp_player.py`。探测用 440Hz 正弦 FFT 求比值最快最硬。
- 网络：外网下载需 SOCKS5 `socks5://192.168.50.2:7893`（ffmpeg、NuGet 等）；服务器 apt 用阿里云源。

### 代码级坑

- 同时 `use aes::cipher::KeyInit` 与 `use hmac::Mac` 会让 `Hmac::new_from_slice` 歧义 → 写 `<Hmac::<Sha256> as Mac>::new_from_slice(&key)`。
- `self.safety.as_mut()` 的借用必须在 `self.safety_notify()` 前释放（E0499）。
- `TcpListener` 用 `Arc` 共享给 spawn，禁止 `unsafe transmute` 成 `'static`。
- 心跳 `0x001a`/`GetMediaInfo 0x0014` 按设计不打 DEBUG，看不到属正常；用 `netstat` ESTABLISHED 判断存活。
- 容器「非静音 PCM」日志只首次打印一次，判断无声看接收端 `AddSamples allZeros=`。
- `raop_play` 段错误 = dlopen OpenSSL 版本不匹配 → 必须拷 bookworm 版 `libcrypto.so.3/libssl.so.3`。
- classic RAOP 必须给 `raop_play` 传 `-a`（ALAC），否则 shairport 不认。

### 用户偏好

- 动手前先读开源实现/读文档，不黑盒试错。
- 验证尽量 adb 自动化；本机音响做接收端（不拿电视）。
- WebUI「美观便捷且支持响应式」，视觉先确认。
- 回答如实区分「已验证」与「推断」，不夸大进展。
- **长耗时任务放后台，不要阻塞其它进度，不要让用户干等**。

### 封面数据事实（勿推翻，2026-11-17 logcat 实锤）

- **手机妙播元数据不含封面**：MIUI `getMediaMetaData` 返回 `art:null`（QQ音乐场景），桥收到的 `mCoverUrl`/`mArt` 恒为空串——不是桥的 bug，任何「解析修复」都无济于事。
- 封面来源现状：占位图（品牌橙渐变+音符）；**设置页「封面」卡片手动指定 URL**（桥取回并同步 WebUI 与 PC 接收端），留空点应用即清除（`web.rs` POST /api/artwork 路由，实现在 `fetch_now`）。
- 用户已明确**不做**「歌名+歌手在线匹配封面」（不引外部 API）；要改此决策须先问用户。
- 真音箱（.227/.79）在手机投送期间与手机零直连流量（疑似小米云链路），无法抓明文对照。

## 6. 关键文件与代码入口

| 文件 | 作用 |
|---|---|
| `miaird/src/main.rs:21` | `parse_instance_spec()`；`:97` 读 `MIAIR_INSTANCES` 装配多实例 |
| `miaird/src/miplay/tcp.rs:20` | `MiplayTcpReceiver`：监听 `(虚拟IP,8899)`、challenge、帧循环 |
| `miaird/src/miplay/control.rs:461` | `set_media_info()`；`:487` 封面 submit_bytes；`:382` SetVolume；`:192` SetPosition 重锚 |
| `miaird/src/miplay/safety.rs:262/301/418` | `accept_info` / `process` / `decrypt_envelope` 候选 IV |
| `miaird/src/miplay/wfd.rs:44` | `run_wfd()`：3 条 TCP（绑虚拟 IP）、MultiPort、RTSP task、media 循环 |
| `miaird/src/miplay/rtsp.rs:229` | `process()` 按消息类型分发；`:510 expect_method()` 回显实际 CSeq；`:421-434` 补发 SETUP |
| `miaird/src/miplay/media.rs:182/358` | `TsDecryptor` / `FfmpegDecoder`；`:34` 有界队列；`:374 speaker_name` 透传 |
| `miaird/src/audio.rs:227` | `Ap2Sender::start()` 完整 AP2 握手；`:388 send_artwork`；`:599 run_classic_output`（stderr 任务 `:655`、元数据 interval `:706`）；`:925 decide_protocol`；`:974 run_auto_output`；`:586 MAX_PENDING_BYTES` |
| `miaird/src/artwork.rs:131/167/226` | `submit_bytes`（入库即转码）/ `to_jpeg`（WebP→JPEG）/ `fetch_now` |
| `miaird/src/discovery/airplay_names.rs:40` | `resolve()` mDNS 反查音箱名 + 能力判定（features bit38/48；「唯一实例兜底」已删，见 devices.rs 镜像模型） |
| `miaird/src/devices.rs` | 发现镜像模型：`compute()` 产出实例+视图，`/data/devices.json` 偏好（替代 mappings.json） |
| `downloads/libraop/src/cliraop.c:198/273/363/515` | `ctl_apply`（DAAP/ART/PROGRESS 解析）/ `ctl_poll`（500ms 读文件+失败重试）/ `-C` 参数 / 主循环挂接 |
| `downloads/libraop/src/raop_server.c:612` | AirConnect 接收端 artwork 门禁（只认 image/jpeg）——WebP 转码决策的依据 |
| `miaird/src/web.rs:58/192/220/438/636/798` | MediaInfo / set_media_info / media_info / dashboard / artwork_image / get_settings；`:857` 路由 |
| `miaird/Dockerfile.p1` | 分层编译 + bookworm-slim runtime + 静态 ffmpeg，镜像 172MB |
| `webui/src/data/api.ts:89/116` | `normalize()` 兜底 / `startDashboardSync()`；`:28 coverUrl` |
| `webui/src/pages/Overview.tsx:53` | `CoverArt src={nowPlaying.coverUrl}`（封面显示） |
| `scripts/fetch-static-ffmpeg.sh` | SOCKS5 取回静态 ffmpeg / raop_play（跨设备重建必跑） |
| `scripts/pcm_tcp_player.py` | classic 链路听流/抓流验证工具（连 `.2:9999`，sounddevice 播放 + FFT 原料） |
| `scripts/shairport339-setup.sh` | 一键部署 shairport-sync 3.3.8 测试接收端（容器 shairport339） |
| `src/miair_play/audio/raop_sink.py` | classic RAOP 参考实现 |
| `scripts/assert_wav.py` | WAV 非静音断言（`--min-seconds`） |

## 7. 环境与工作流

### 7.1 开发环境需求（跨设备接续时据此检查）

| 类型 | 需求 | 检测命令 | 约束 | 必需 |
|---|---|---|---|---|
| runtime | Rust（本地 1.100 / 编译镜像 1.83） | `rustc --version` | 服务器镜像锁 1.83 | 是 |
| runtime | Node + npm | `node -v` | ≥20，构建 webui | 是 |
| tool | ssh 免密到服务器 | `ssh -o BatchMode=yes -o ConnectTimeout=5 Home-PVE-iStoreOS true` | root@192.168.50.2 | 是 |
| tool | Docker（服务器） | `ssh Home-PVE-iStoreOS docker version` | 构建须 `--network host` | 是 |
| tool | adb | `adb devices` | 手机 `b9106c1`，命令必带 `-s` | 是 |
| runtime | Python 3.10 | `"C:/Users/luqijian/AppData/Local/Programs/Python/Python310/python.exe" --version` | 仅跑 pytest 回滚回归 | - |
| tool | ffmpeg | `ffmpeg -version` | 本地验证 WAV；镜像用 vendor-bin 静态版 | - |
| env-var | `MIAIR_INSTANCES` | `test -n "${MIAIR_INSTANCES:-}"` | 第三段是目标，只记名称 | - |

交出方已验证版本：rustc 1.100.0 / cargo 1.100.0 / node 26.13.1 / npm（随 node）/ Python 3.10.6 / Docker 29.9.3（PC 侧）/ Docker（服务器，镜像 0.3.0）/ 本地 cargo test **84 项**全绿（2026-11-18）

### 7.2 工作流与环境事实

- 服务器无 `python3`/`timeout`；抓包用 `tcpdump … & PD=$!; sleep N; kill $PD`。
- 服务器 `/tmp` 是 1.9G tmpfs 且易满：上传包写到 `/root/docker/miair_play/`，用完 `rm`。
- busybox `find` 不支持 `-printf`/`-size +50M`：用 `du -a /tmp | sort -rn | head`。
- 外网下载走 SOCKS5 `socks5://192.168.50.2:7893`（ffmpeg、NuGet 等）；服务器 apt 用阿里云源。
- 手机投送自动化（分辨率 1080x2340）：
  ```bash
  adb -s b9106c1 shell 'input keyevent 126'        # 必须先确保音乐在播，否则点投送不发 OPEN
  adb -s b9106c1 shell 'am force-stop com.milink.service'
  adb -s b9106c1 shell 'am force-stop com.xiaomi.mi_connect_service'
  sleep 16                                          # 等 lyra 发现周期
  adb -s b9106c1 shell 'input swipe 1050 60 1050 1000 300'   # 控制中心
  adb -s b9106c1 shell 'input tap 436 626'          # 媒体卡片投送图标（行位会飘，先截图确认）
  adb -s b9106c1 exec-out screencap -p > panel.png  # 每次投送前必截图确认行位（y 从 1475 飘到 1580+）
  adb -s b9106c1 shell 'input tap 480 1475'         # MiAirPlay-Rust 行
  ```
- 选行可靠坐标与误点「书房」教训见 `attachments/p2-open-mirrorkey-evidence.md`；恢复点「本机」`(400,1157)`。
- PC 接收器：`cd /c/Users/luqijian/Desktop/AirPlay-win-x64 && ./AirPlay.exe`，监听 `192.168.50.10:5000`；已替换低延迟版 `AirPlay.dll`（原件 `.bak`）；封面显示见 `ArtworkPresenter.cs`。
- 诊断数据：`/data/capture-*.wav`（容器内 `/data` 挂载服务器 `./data`）、`/data/ts_probe*.bin`（`MIAIR_TS_PROBE=1`）。
- WebUI 端口 18080（8080/8090 被其它服务占用）。
- **adb 设备（2026-11-18 现状）**：手机 `b9106c1`（USB）；**SHIELD `192.168.50.177:5555`**（网络 adb，IP 已从 .151 变更）；电视 `.50:5555` 当前拒连。SHIELD 截屏=`adb -s 192.168.50.177:5555 exec-out screencap -p`。
- **投送驱动（2026-11-18 实测有效路径）**：`input swipe 900 30 900 1400 400` 下拉控制中心 → `input tap 457 681` 投送图标 → `uiautomator dump` 拿 SHIELD 行 bounds（会漂移，必须现查）→ tap 行中心。**本机 `uiautomator dump` 偶尔可用**（先试它，空了再截图换算：显示 922×1999 → 真实 1080×2340）。设备从面板消失时 `am force-stop com.xiaomi.mi_connect_service` 重启即回来。
- **raop_play 重编流程**（改 `downloads/libraop/src/*.c` 后）：`scp` 到服务器 `libraop/src/` → `cd /root/docker/miair_play && docker build -f Dockerfile.libraop --network host .`（**必须 host 网络**，bridge 不通镜像源）→ `docker create`+`docker cp` 出 `build/raop_play-linux-x86_64` 替换 `vendor-bin/raop_play` → `docker compose up -d --build miaird`。
- **加新 Rust 依赖**（vendored 源会挡 `cargo add`）：`mv miaird/.cargo/config.toml{,.bak}` → `cargo add ...` → `cargo vendor vendor/crates` → 恢复 config → `cargo test --offline`；服务器侧要同步 `Cargo.toml/Cargo.lock` + vendor 新 crate 目录（tar 传）。

## 8. 风险与已知坑

- **AirCast 渲染器缓存 IP（当前阻塞根因）**：HAOS AirCast 对 renderer（SHIELD）的 IP 做缓存；实体换 IP 后 AirPlay 腿照常收流、Cast 腿静默死亡（只 ARP 旧 IP 无应答）。诊断：`tcpdump -i br-lan 'src host 192.168.50.153 and arp'` 看它查谁。修复只有重启插件；**不要**在桥侧绕（属第三方基础设施）。
- **手机投送失败 53 秒自断**：接收端无声时手机约 53s 后 TEARDOWN 并把设备从面板隐藏（要 `force-stop com.xiaomi.mi_connect_service` 才回来）——别误判为桥的问题。
- **select! 饥饿模式**：`biased` + 每迭代重建 `sleep` 的分支在另一分支持续就绪时永不执行；周期性任务一律用循环外 `interval`（本轮真机踩坑）。
- **子进程 stderr 管道死锁**：长会话子进程 stderr 不读会填满 64KB 管道缓冲反锁进程本身；并发读 + 噪声行过滤必须 spawn 即启动。
- **冒烟测试挂死**：`raop_play` stdin EOF 后不退出（见 §5）；容器内跑它必须显式 kill，且日志写到挂载卷（容器退出即丢）。
- **投送选行易点错**：妙播面板自绘，行位漂移；盲点会落到「书房」真实音箱组或触发多选模式。必须先 `screencap`/`uiautomator dump` 确认行位。
- **手机暂停时投送 = 静音流**：手机 `state=2` 时投送，接收端 `AddSamples allZeros=True`，看似「PC 没声音」。先 `keyevent 126`。
- **PC 接收器可能被 Steam 残留路由影响**：`HKCU\...\LowRegistry\Audio\PolicyConfig\PropertyStore` 里 AirPlay 有指向 `steamstreamingmicrophone` 的记录（`ec5b2583_0`），「有数据无声」先查它。
- **本机音频端点**：DELL U2723QX（NVIDIA HDMI，接音箱，默认正常）、Steam Streaming Speakers（虚拟）、三个 NVIDIA Output 已拔出、无板载 Realtek——不要按「声卡坏」排查。
- **PC 接收器不吃 classic RAOP**（`Active-Remote` 缺失），只能走 AP2；`raop_play` 探测会污染会话，排查后重启 `AirPlay.exe`。
- **投送失败后设备可能从面板消失**：force-stop 两个服务 + 等 16s 重试。
- **服务器内存敏感**（3.95GB）：`docker compose build` 期间不要并发其它重任务；遗留抓包进程会拖垮 sshd。
- **shairport-test 偶发 codec 初始化失败**：换健康 AirPlay 1 接收端（SHIELD `.153:53205` 当前离线）。
- **跨设备重建镜像**：`vendor-bin/` 本地仅 raop_play，需先跑 fetch 脚本补二进制；本机交接服务器镜像已含，跳过。
- **Rust FFI 边界**：`KcpSession` 持 `*mut ikcpcb`，`unsafe impl Send` 仅保证持锁访问，勿跨线程共享。

## 9. 附件索引

| 附件 | 内容 | 说明 |
|---|---|---|
| `.handoff/attachments/classic-raop-metadata-forwarding.md` | ⭐ **最新**：classic RAOP 元数据/进度转发——cliraop `-C` 控制通道协议、桥侧驱动、失败重试语义、shairport 冒烟证据、raop_play 服务器重编流程、SHIELD 1250ms 延迟说明 | 最新，先读 |
| `.handoff/attachments/auto-bridge-mapping-evidence.md` | 自动发现/自动桥接/名字透传/映射编辑器实现与验证、6 个过程 bug、已知限制 | |
| `.handoff/attachments/classic-raop-receiver-retest-evidence.md` | classic 复测——shairport 4.x 根因（L16 fatal + ALAC 失真）、3.3.8 部署、440Hz/互相关验证数据 | |
| `.handoff/attachments/zcode-handoff-round6-evidence.md` | ⭐ 第 6 轮：封面全链路（服务端/WebUI/PC 接收端）、音箱名透传、镜像 543→172MB、代理下载脚本、后台任务与运行态 | 本轮交接基线 |
| `.handoff/attachments/p7-dual-instance-volume-evidence.md` | ⭐ Python 下线 / 镜像换底座 / 音量 / 双实例：compose 清理、543MB、dB 换算、3 个 RTSP bug 修复 | 上一轮，双实例排查 |
| `.handoff/attachments/p7-build-metadata-evidence.md` | 构建分层 + 歌曲元数据：Dockerfile 两层结构、`SetMediaInfo` 字段表、`mSourceName` 语义 | 构建/元数据排查 |
| `.handoff/attachments/latency-webui-fix-evidence.md` | ⭐ 白屏/延迟/无声修复：CDP 抓 JS 异常、无界队列根因、tcpdump 内存事故、分层无声诊断 | 排查 WebUI/延迟/无声 |
| `.handoff/attachments/p4-p6-rust-webui-evidence.md` | ⭐ P4 纯 Rust + P5 多实例 + P6 WebUI 验收：加密单测、RTSP 一次写入坑、vendor 依赖、端口 | 做 Rust 侧改动前 |
| `.handoff/attachments/p2-open-mirrorkey-evidence.md` | ⭐ P2 收尾：可靠选行坐标、Open/SetMirrorKey 抓帧、「转圈」诊断 | 真机投送前看 |
| `.handoff/attachments/p3-p4-e2e-evidence.md` | P3+P4 首次端到端与 AP2 协议硬事实 | 排查 WFD/PCM |
| `.handoff/attachments/p2-control-handshake.md` | P2 真机握手证据（控制帧序列、deviceInfo 判定） | 控制层排查 |
| `.handoff/attachments/real-frame-facts.md` | 真机帧事实（0x21 协商、UDP 认证 JSON、PES 加密布局） | 协议层排查先看 |
| `.handoff/attachments/phone-log-sample.txt` | 手机发现/lyra 日志样例 | 发现链路排查 |
| `.handoff/attachments/rust-p1-build-state.md` | 上轮 Rust 构建状态与依赖锁定 | 依赖升级前看 |
