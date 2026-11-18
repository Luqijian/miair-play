# 第 6 轮交接补充证据（封面全链路 + 静态 ffmpeg 瘦身 + 代理下载）

> 本附件记录第 5 轮交接（2026-11-16 19:55）之后、第 6 轮交接（2026-11-16 23:20）之前完成的工作。
> 所有行号于 2026-11-16 23:17 用 `grep -n` 实测核对。

## 1. 封面（Artwork）全链路 —— 用户明确要求「透传 AirPlay 音箱名 + 有封面时网页端/接收端都显示」

用户诉求原文：「要求透传 Airplay 音箱名，同时如果有封面图片的话，也应在网页端、接收端显示封面图」。

### 1.1 服务端取回与存储 — `miaird/src/artwork.rs`
- `pub struct Artwork` :23（mime + bytes）
- `subscribe()` :58 / `version()` :66 / `snapshot()` :70 / `clear()` :75
- `submit(&str)` :96 —— 由 `control.rs:433 crate::artwork::submit(&info.cover_url)` 触发
- `fetch_now(&str)` :130 —— 真正 HTTP 取回；失败 10s 去重，避免封面 URL 空/不可达时反复刷

### 1.2 元数据触发 — `miaird/src/miplay/control.rs`
- `set_media_info()` :393；封面双来源：`mCoverUrl`(:562 候选名表) 与 `mArt`(:565 内联 base64 兜底)
- 字段表 :550–551（12 个字段，带 `m` 前缀）；`submit` 在 :433，`web::set_media_info` 在 :435
- 会话结束时 `web.rs:185 artwork::clear()`

### 1.3 WebUI 显示 — `miaird/src/web.rs` + `webui/src`
- `dashboard()` :442–497 —— `artwork_version > 0` 时 cover_url 设为 `/api/artwork?v={version}`（:443–446），写入 JSON `coverUrl`/`artworkVersion`(:497)
- `GET /api/artwork` :512 `artwork_image()` —— 直接把封面字节回给浏览器
- `POST /api/artwork {"url":...}` :537 `set_artwork()` —— 手动指定封面来源，`fetch_now` 取回
- 路由注册 :730 `.route("/api/artwork", get(artwork_image).post(set_artwork))`
- 前端：`webui/src/components/ui.tsx:111 CoverArt({size,src})`；`webui/src/data/api.ts:28-29 coverUrl` 字段 + :64 默认空串；`webui/src/pages/Overview.tsx:53 <CoverArt size="h-16 w-16" src={nowPlaying.coverUrl} />`

### 1.4 PC 接收端显示 — C# `ArtworkPresenter.cs`
- 路径：`C:\Users\luqijian\AppData\Local\Temp\airplay2onwin-src\AirPlay\Listeners\ArtworkPresenter.cs`
- `class ArtworkPresenter` :14；`ShowArtwork(byte[] data)` :23；`ShowMetadata(title,artist)` :39
- `PictureBox _cover` :87/101/107（Zoom）；`image/jpeg`（封面）与 `application/x-dmap-tagged`（曲目信息）汇总 :11
- `AirTunesListener` 已接 `image/jpeg|image/png` 与 DMAP

### 1.5 AirPlay 音箱名透传 — `miaird/src/discovery/airplay_names.rs`
- `cached_name(host)` :29 / `set_name(host,name)` :33 / `resolve(host)` :40
- mDNS `_airplay._tcp` 反查真实音箱名；**唯一实例兜底** :194/232 —— PC 接收端只广播 10.0.0.10，按 IP 匹配不上时若局域网仅一个实例则认作目标
- 透传到 AP2：`audio.rs:135 device_name` 字段 → :139 `connect(host,port,device_name)` → :160 RTSP 头 `X-Apple-Device-Name` → :249 `Ap2Sender::start(host,port,device_name)` → :637/646 `run_ap2_output(target, device_name, rx)`
- `media.rs:374 speaker_name` 参数 → :414 用作 ffmpeg task 名

## 2. 镜像瘦身：543MB → 172MB（任务规划第 2 项已完成）

- `miaird/Dockerfile.p1` runtime 阶段已从「bookworm + apt 装 Debian ffmpeg」改为：
  - `FROM debian:bookworm-slim` + **不跑 apt**（省 ~90MB 层）
  - `COPY --chmod=0755 vendor-bin/ffmpeg` 静态 ffmpeg（单文件自带编解码器；Debian 版拖 460MB 依赖树）
  - `COPY --chmod=0755 vendor-bin/raop_play` + `libcrypto.so.3/libssl.so.3`（bookworm 版，防 raop_play dlopen 段错误）
  - `--chmod` 直接给执行位：用 `RUN chmod` 会因 CoW 把 76MB ffmpeg 复制进新层，实测 247MB→167MB
- 实测镜像：`miair-play:0.3.0` = **172MB**（0.2.0 回滚镜像 631MB 保留），2026-11-16 23:17 服务器 `docker images` 确认
- 静态二进制取回：`scripts/fetch-static-ffmpeg.sh`，走 SOCKS5 `socks5://192.168.50.2:7893`，源 johnvansickle `ffmpeg-release-amd64-static.tar.xz`（约 41MB 压缩 / 76MB 解压）
- **注意**：`vendor-bin/` 本地目前只有 `raop_play`（ffmpeg/libcrypto/libssl 在服务器镜像内）；跨设备重建需先跑该脚本补齐 3 个二进制，否则 `docker build` 的 COPY 会失败

## 3. 其它本轮确认项（行号核对）

- `web.rs` Settings 接口已实现：`get_settings()` :667 / `put_settings()` :672 / 路由 :731 —— 但**改端口等字段需重启容器才生效**（已有前端提示，非阻塞）
- RTSP 状态机 `rtsp.rs::process()` :229 已改「按消息类型分发」；`expect_method()` :510 只校验方法/200 并回显实际 CSeq；TIME_OFFSET 且无 session 时补发 SETUP :421–434（第二台设备才有 pes_completed）
- 有界队列：`media.rs:34 AP2_QUEUE_CAPACITY=24`、:415 `mpsc::channel(24)`；低延迟 ffmpeg 参数 :380–381；`audio.rs:586 MAX_PENDING_BYTES=150ms`
- 测试二进制 6 个：identity / lyra_protocol / miplay_media / miplay_protocol / miplay_rtsp / python_parity（Windows 本地 `cargo test` 因沙箱文件锁不稳定，改服务器/容器跑；本地此前 48 项全绿，本轮 parity 断言已修正 `device_id="2A2FC8B7"`、hex 文本字节、`needle.len()` 窗口，**待最终跑一遍确认**）

## 4. 封面诊断与手动设置（2026-11-17 补充，重要）

**用户报「封面不显示」→ 深度诊断结论：手机源头就不发封面，桥/WebUI 全链路无错。**

证据链：
- 桥日志 `MiPlay SetMediaInfo 字段`：`mCoverUrl(0)`、`mArt(0)` 恒为空串（真机多轮实测）；
- **手机 logcat 实锤**：`MiPlay: getMediaMetaData, MediaMetaData{…, art:null, …}` —— MIUI 媒体元数据本身无图（QQ音乐场景），妙播卡片上的封面图走应用自己的渲染路径，不经 cast 通道；
- `artworkVersion` 一直 0，`artwork::submit("")` 从未拿到过 URL —— 第 6 轮封面链路（取回/代理/显示/转发接收端）代码正确但从未有数据进来；
- 真音箱对照尝试：手机→书房音箱(.227/.79) 在投送期间**零直连流量**（只有音箱↔小米云 39.156.44.x），疑似云链路，抓不到明文对照。

用户选择**不引入外部依赖**（不做「歌名+歌手」在线匹配封面）。已交付：
- 占位封面本就优雅（品牌橙渐变+音符 SVG，`ui.tsx CoverArt`），保持；
- **设置页新增「封面」卡片**（`Settings.tsx:137`）：手动 URL → 桥取回 → 同步 WebUI 与 PC 接收端；输入留空点应用 = 清除（`web.rs:537 set_artwork` 空 URL 语义改为 `artwork::clear()`）；
- API 端到端验证通过：POST URL → bytes 2026 → artworkVersion=1 → `GET /api/artwork` image/png 200 → POST 空 → v0 恢复占位；
- UI 流程浏览器截图验证：设置页卡片渲染 ✓，概览页「当前播放」真实显示封面 ✓（测试图演示后已清除）；
- 顺手修：`App.tsx` 侧栏页脚硬编码「v0.2.0」→ 动态读 `meta.version`。

**说明**：换一首歌就要手动换一次 URL，此功能适合固定场合/演示；若以后想要自动匹配（网易云接口按歌名+歌手查封面），方案已在本附件留档可随时实现。

## 5. 本轮后台任务与运行态（2026-11-16 23:17 实测）

- 服务器容器：`miaird Up 27分钟`、`shairport-test Up 5分钟`、`mijia-webui Up 2天(healthy)`；`miair-play`/`beautiful_shirley` 已退出
- 内存：total 3.95GB / available 2.66GB（健康，无 tcpdump 占 tmpfs）
- 全量 `cargo test`：服务器无 `miaird-builder` 容器 → 本轮后台跳过；本地 48 项此前全绿，剩余「服务器容器内最终确认一次」列为任务规划
