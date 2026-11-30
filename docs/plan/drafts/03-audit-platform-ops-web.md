# MiAirPlay 平台 / 运维 / Web 只读审计（草稿 03）

> 对象：`E:\Project\miair_play`（Rust 守护进程 0.3.0 + WebUI + 冻结 Python 0.2.0）；交付物评审草稿，不改主源码。
> 证据分级：**A** = 本轮直读源码/计数；**B** = HANDOFF / docs 记录（本轮未复测）；**C** = 推断，标「待验证」。所有 `file:line` 为审计时快照（2026-11-18）。
> 方法：读 `.handoff/HANDOFF.md`、`docs/05-bridge-and-gaps.md`、`Dockerfile.p1`、`docker-compose.yml`、`miaird/src/{main,instance,web,artwork,devices}.rs`、`miaird/tests/*`、`scripts/*`、`webui/src/**`，并 grep 计数。**未**运行 cargo/npm/测试，**未**连服务器/真机。
> 与任务书描述的两处出入（A）：前端实际 React **18.3.1** + Vite 6 + **Tailwind 4**（`webui/package.json`），非 React19/Tailwind5；`miaird/vendor/crates` 实测 **171** 个（HANDOFF 写 167）。

## ① 现状摘要（关键证据）

### 构建与镜像
- 分层 Docker：`Dockerfile.p1:4` 固定 `rust:1.83-slim`；`:19-30` 依赖层占位编译、`:35-36` 改 src 仅重编（HANDOFF 记 34s，B）；`:39` 前端 `webui/dist` 由镜像外预构建；`:45-64` 运行层 `debian:bookworm-slim`，`:53` 静态 ffmpeg（76MB）直接 COPY，`:48/:58` 手工拷 libstdc++/libssl。无 `USER`、无 `HEALTHCHECK`、无 OCI labels。
- 镜像 `miair-play:0.3.0`（`docker-compose.yml:32`，HANDOFF 记 172MB，B）；`miaird/vendor/crates` 171 个 / 177MB，`.cargo/config.toml:1-5` 用 `vendored-sources`；`:6-7` 的 `[resolver] incompatible-rust-versions` 是 cargo 1.84 才稳定的 key，1.83 上是否生效待验证（C）。全仓无 `rust-toolchain.toml`：本机 rustc 1.100 与构建 1.83 漂移（A）。
- 部署：`docker-compose.yml` 单服务、`network_mode: host`（`:28-31`）、`./data:/data`（`:51`）、日志 `json-file 10m×3`（`:52-56`）；**无** healthcheck / 内存限额 / stop_grace_period / read_only。`scripts/deploy.sh` 手写 `ip addr add` 别名 + `compose up -d --build`，无 preflight、无回滚；交付为手工 tar+scp（HANDOFF §2，B）。

### 配置与状态
- `main.rs:46-130` 手写 CLI 解析；`:47` 自述优先级「CLI > 环境变量 > `/data/settings.json` > 默认值」；全仓 **20 个** `MIAIR_*`/`RUST_LOG` 环境变量（grep），compose 只传其中 **10 个**（`:36-49`）；无 schema、无类型校验、未知字段静默忽略。
- 设置写路径 `web.rs:803-845`：从 `json!({})`（`:808`）起新对象，**整文件覆盖**；无端口范围/枚举校验；`std::fs::write` 非原子（`:843`）；写失败仍返回 HTTP 200 `{ok:false}`（`:845`）。
- 生效面分裂：`webPort` 只读 env（`web.rs:786`，来源 `main.rs:57-60` + `compose:47=18080`）；默认 auto 模式下 saved `speakerName`/`outputTarget` 不参与（`main.rs:107-128`）；`captureEnabled` 是启动恒 true 的 AtomicBool（`web.rs:225`），`put_settings` 只改运行时（`:834-837`），重启不恢复（`:787` 只读运行时）；`controlPort` 是唯一全局生效的 saved 字段且需重启（`Settings.tsx:105`）。
- 实例生命周期：`instance.rs` Manager 为全局 `OnceLock`（`:34-38`），`apply_desired` 按 address 差量收敛并重启变化实例（`:57-129`），`spawn_instance`（`:131-202`），失败 30s 重试（`:222-241`）；`identity.rs` 的 MAC/ID 派生由 `tests/identity.rs` 9 项覆盖（A）。
- `Settings.tsx:73/82/93` 提供上述三字段，无 webPort 输入框；`:93` 提示「逗号分隔，可加 ap2@/classic@ 前缀」与实际不符（实例分隔符 `;`，协议前缀 `classic://`/`ap2://`/`auto://`，见 `main.rs:110`、`miaird/src/miplay/media.rs` 输出分支）；`:182` 硬编码「192.168.50.<n> · Docker 27.3.1」。

### Web / API
- `web.rs:856-871` 共 11 条 `.route` + fallback（9 个 `/api/*` 路径），监听 `0.0.0.0:port`（`:871`）；无鉴权、无 CORS、无限流、无请求 ID。
- 所有 handler 统一 HTTP 200 + `{ok:false,error}`（`:302/:675/:845`），无错误码枚举；axum 默认 body 上限 2MB（`vendor/crates/axum-core/src/extract/default_body_limit.rs:6,128`），无上传接口。
- `POST /api/artwork` 收任意 URL（`web.rs:661-677`）→ `artwork.rs:261-297` 仅允许 `http://`/`data:`，`:300-332` 是自写 TCP HTTP 客户端（无 TLS/无 host 白名单/无私网限制）→ **SSRF**（盲：POST 只回字节数，结果可经 `GET /api/artwork` 读回）。
- SSE `/api/events` 仅 2s 心跳（`web.rs:679-688`），与 `emit()` 事件无关；KeepAlive 默认 15s（`vendor/crates/axum-0.7.9/src/response/sse.rs:421`）；无 retry/背压/连接上限。
- `dashboard` 每请求同步扫 `/data`（`:609` → `scan_captures :374-419`，取 8 个 wav、各读 44B 头 + 最多 1MB 峰值 `:421-436`）；`online` 恒 true（`:453`）、`latencyMs` 恒 2（`:494`）、`bitrateKbps` 恒 1411（`:560`）、无元数据时 `progress=0.35`（`:537`）；`/api/health` 恒 `{ok:true}`（`:621-633`）。`clock()` 硬编码 UTC+8（`:115-122`）。

### 前端
- `api.ts` 生产代码从 `data/mock.ts` 导入类型；`refresh()` 失败静默保留旧快照（`:163-172`）；`startDashboardSync` 5s 轮询 + SSE `onmessage` 双触发（`:177-194`）。`App.tsx:94-97` 侧栏恒绿「桥运行中 · v{version}」；`Overview.tsx:22/45-47/86-88` 恒「服务运行中/投送中」+ 固定 80% 音量；`Devices.tsx:33` 另有 4s 独立轮询。
- `webui/dist` 共 1.9MB / 14 个资源，但 `index.html` 只引用 2 个，其余 12 个旧 hash（~1.7MB）因 `vite.config.ts:9` `emptyOutDir:false` 残留并被镜像 COPY（A）。

### 可观测性 / 测试 / 交付
- 仅 `log` + `env_logger` 文本输出 + WebLogger 内存环 200 条（`web.rs:27,345-358`）；无 tracing/metrics/healthcheck；`emit` 同时写 events+logs（`:134-156`）。`capture-*.wav` 全仓无清理逻辑（仅 `audio.rs:767` 删 cmdfile），扫描只取 8 个不删除 → `/data` 只增不减。
- Rust 84 项测试（`miaird/tests` 6 个二进制 48 项 + src 内单测 36 项，A 计数）；`miaird/tests` 无任何 web/HTTP/配置合并测试（grep 无命中）；无属性测试/回放 harness；前端 0 测试。Python 冻结侧 HANDOFF 记 71 passed（实际 `def test_` 69，parametrize 可能补足，B/待验证）。
- 无 git、无 CI、无 CHANGELOG/版本 tag（HANDOFF §2/§7，B）；镜像 tag 固定 0.3.0 无 digest/SBOM；0.2.0 回滚仅 `docker-compose.yml:19-24` 注释。

## ② 问题清单（共 20 项：S1×3、S2×10、S3×7）

### S1（阻断类：安全边界 / 状态真相 / 无法验收）
- **S1-1 WebUI 无鉴权 + `/api/artwork` SSRF（LAN 信任边界失效）**
  - 证据：`web.rs:856-871`（0.0.0.0、无中间件）、`:661-677`（任意 url 入参）、`artwork.rs:300-332`（自写 HTTP、无 host/私网限制、仅 http）。
  - 影响：同网任意设备可改设备/设置、停捕获；可让服务端 GET `127.0.0.1`/路由器管理页/内网 HTTP 服务并把响应读回。无 CORS 只挡浏览器 CSRF，不挡直连客户端。
  - 建议：默认 bind `127.0.0.1` + 显式 `MIAIR_WEB_BIND=0.0.0.0` 才暴露；LAN 暴露时加 Bearer token（手写常量时间比较，零新依赖）或 iStoreOS 反代鉴权；artwork 拒绝私网/loopback/link-local、仅 80/443、URL≤256、失败 4xx。
- **S1-2 配置无单一事实源：部分设置不生效 / 重启丢失 / 整文件覆盖**
  - 证据：`main.rs:47`（优先级自述）vs `main.rs:107-128`（auto 模式忽略 saved name/target）、`web.rs:786/808/843-845`（整文件覆盖、无校验、非原子、失败 200）、`web.rs:225/787/834-837`（capture 状态不持久）、`Settings.tsx:93`（协议前缀/分隔符文案错误）。
  - 影响：用户改的值「看起来已保存」但行为不符；重启后回退；一次部分 PUT 会把含其他字段的 settings.json 覆盖成子集；排障成本高（默认模式恰是当前部署模式）。
  - 建议：引入 `Config` serde 结构与唯一 `merge(cli, env, file)`；写 tmp+rename；字段校验返回 422 + 字段错误；`GET /api/config` 回显 `{value,source,restartRequired}`；UI 对需重启字段显式提示；captureEnabled 入文件并在启动恢复。新依赖 0（serde_json 已在 vendor）。
- **S1-3 运行状态是假信号：健康/在线/码率恒真，P1–P4 真机门禁无法可信验收**
  - 证据：`web.rs:453/494/537/560/621-633/679-688`；`App.tsx:94-97`、`Overview.tsx:22/45-47/86-88`；compose 无 healthcheck（`docker-compose.yml:52-56` 仅日志）。docs/05 的 P1–P4 每阶段都过真机门禁。
  - 影响：进程僵死/实例掉线/发现失败时 UI 仍全绿；只能 adb/tcpdump 才能判断，真机实验结论可能建立在假状态上。
  - 建议：状态由真实事件派生（实例进程存活 + 最近收流时间、探测结果、真实字节计数）；`/api/healthz`（liveness）与 `/api/readyz`（实例/监听/发现/data 可写）分离并返回状态码；compose `HEALTHCHECK` 调 `miaird --healthcheck`（运行层无 curl/wget，需内置子命令）。

### S2（重要：运维/安全加固/可测性）
- **S2-1 无 SIGTERM 优雅退出**
  - 证据：`main.rs:235` 只等 `ctrl_c`；捕获 WAV 先写 44B 零占位头 `miaird/src/miplay/media.rs:401`、收尾才回填 RIFF 头 `:518`。
  - 影响：`docker stop` 默认 SIGTERM 直接终止 → 抓包 wav 无有效头、SSE 突断、子进程靠容器整体回收；与「真机门禁靠抓包判 PASS」冲突。
  - 建议：统一 shutdown（SIGTERM/CtrlC）→ 停实例/杀子进程/回填 wav/关 SSE/flush；compose `stop_grace_period: 30s` 与 `init: true`。
- **S2-2 `/data` 无界增长 + dashboard 每请求阻塞扫盘**
  - 证据：`web.rs:374-419`（8 个文件 × 各 1MB 峰值读）、`:609`、无清理（仅 `audio.rs:767`）；SSE 2s + 轮询 5s 触发。
  - 影响：wav 累积占用 `/data`（服务器 3.95GB 内存、`/tmp` 1.9GB tmpfs 有撑爆前科，HANDOFF §8）；每客户端最坏 8MB 读盘、放大 IO。
  - 建议：保留策略（N 天 / 总字节上限）+ 启动后台清理；capture 扫描改缓存（目录 mtime + 30s TTL）或 `spawn_blocking`；把 captures 从 dashboard 拆到 `/api/captures`。
- **S2-3 镜像不可复现 / 供应链无校验**
  - 证据：`scripts/fetch-static-ffmpeg.sh` 下浮动的 `ffmpeg-release`（无版本、无 sha256）、raop_play 从本机 0.2.0 镜像提取；`Dockerfile.p1` 无 `--locked/--offline`；无 `rust-toolchain.toml`；`.dockerignore` 未排除 `miaird/target`（本机 6.6GB）却排除 `webui/src`。
  - 影响：换机/重装无法复现 172MB 镜像；审计无 digest；本地 build context 巨大。
  - 建议：`scripts/artifacts.lock`（URL/版本/sha256）+ `vendor-bin` 校验；Dockerfile 构建前校验并固定基础镜像 digest；`cargo build --locked --offline`；补 `rust-toolchain.toml`；`.dockerignore` 补 `miaird/target`；产出 SBOM（syft 离线或 `cargo metadata` 生成）。
- **S2-4 无版本化 / CI / 回滚 / 变更记录**
  - 证据：无 git、无 CI（HANDOFF）、镜像 tag 固定 0.3.0（`compose:32`）、回滚仅注释（`:19-24`）、`deploy.sh` 无 preflight/健康检查/回滚；无 CHANGELOG。
  - 影响：P1 迭代后「上一版」只能靠记忆；tar 覆盖只增不删；事故时无法确认线上对应哪份源码。
  - 建议：release 目录 `releases/<ver>/{compose.yml,dist,sha256}` + `current` symlink；镜像 tag=版本+日期；`verify.sh`（fmt/clippy/test/tsc/build/compose config）先落地，git 建立后再接 CI；deploy 记录 image digest 与时间。
- **S2-5 compose/env 面膨胀与运行约束缺失**
  - 证据：10 个 env 内联（`:36-49`）+ 全仓 20 个 env；无 mem_limit/read_only/stop_grace_period/healthcheck；运行层 root（`Dockerfile.p1` 无 USER）。
  - 影响：一屏 env 难审查、易漂移；OOM/异常退出无边界；容器逃逸面增大。
  - 建议：env 收敛到 ≤8 个（data 目录、bind、日志、instances 覆盖、ffmpeg）；其余进配置文件；加 `mem_limit`（实测后定，先 512MB）、`read_only`+可写 /data、非 root 用户；`EXPOSE 18080` 与可配端口脱节，保留仅作文档。
- **S2-6 API 错误语义与契约缺失**
  - 证据：所有 handler 200+`{ok}`（`web.rs:302/675/845`）；前端只判 `response.ok`/`{ok}`（`api.ts:166/245/258/275`）；PUT 字段无 schema。
  - 影响：监控/脚本无法按状态码告警；失败被当成功（保存失败仅 toast）；前端错误处理不可测。
  - 建议：4xx/5xx + `{code,message,fields?}`；serde 结构体解析请求/响应；前端统一 `request()`（超时 + AbortController + 错误态）。
- **S2-7 SSE 与轮询双通道、无背压**
  - 证据：`web.rs:679-688`（固定 tick，与 emit 无关）；`api.ts:181/185`（5s 轮询 + SSE 触发 refresh）；无 `onerror`/退避/可见性暂停；KeepAlive 15s。
  - 影响：多标签页线性放大 dashboard/扫盘；断线后仍每 5s 全量 payload；事件延迟取决于 2s tick。
  - 建议：`emit` 时 `broadcast` 真实事件 + SSE `retry`/last-event-id；前端仅 SSE、`onerror` 指数退避、`visibilitychange` 暂停；payload 拆分/差分。
- **S2-8 时间/日志不一致与日志注入**
  - 证据：`web.rs:115-122` 硬编码 UTC+8，容器默认 UTC，`env_logger` 本地时间；日志无 request-id/结构化；设备名/target 来自网络或用户输入，未转义控制字符。
  - 影响：日志时间与容器/浏览器差 8h，事故时间线误判；换行注入可伪造日志行，破坏后续结构化解析。
  - 建议：统一 UTC RFC3339（无 chrono：手写格式化）；JSON lines（serde_json，零新依赖）；字段白名单 + 控制字符转义；请求/实例上下文进日志。
- **S2-9 前端假数据、双数据源与契约重复**
  - 证据：`api.ts:92` 生产类型来自 `mock.ts`；`Devices.tsx:33` 独立 4s 轮询；`Overview.tsx:79/86-88` 展示后端恒值与前端固定音量；无测试。
  - 影响：后端字段变更被 `normalize` 静默兜底成空数组（看起来正常）；三处数据源互相打脸，UI 不可作为验收依据。
  - 建议：抽 `webui/src/types.ts` 并删除 mock 依赖；单一 SSE 数据源；normalize 缺失字段在 dev 模式告警并计数；关键页面接真实计数。
- **S2-10 测试缺口：Rust 无 web/配置/集成层，无回放与属性测试**
  - 证据：`miaird/tests` 6 个二进制 48 项（identity/lyra/miplay/python_parity），grep 无 `Router`/`/api/` 测试；`python_parity.rs` 只钉跨语言字节事实；前端 0 测试。
  - 影响：本轮 S1-1/S1-2/S1-3 均无自动回归；设置保存/重启、SSRF 拒绝、SSE 断线只能手测。
  - 建议：见 ④；优先 tempdir + `tower::ServiceExt::oneshot` 覆盖 settings/artwork/health，成本低、无需新 crate（tower 已在 vendor，feature 可用性待验证）。

### S3（改进项）
- **S3-1 dist 残留 12 个旧 hash 资源 ~1.7MB**：`vite.config.ts:9` `emptyOutDir:false`；建议发布前清空 dist 或构建脚本清理（保留沙箱 shim 则显式删除旧 assets）。
- **S3-2 文案/脚本硬编码错误**：`Settings.tsx:93`（分隔符/前缀）、`:182`（硬编码服务器 IP 与 Docker 版本）；`deploy.sh:8` 用 `MIAIR_ADDRESS` 而 daemon 读 `MIAIR_IP_BASE`；`deploy.sh:23` `docker logs -f miair-play` 而容器名是 `miaird`。
- **S3-3 镜像 root + 手工拷 .so**：`Dockerfile.p1:48/58` 从 builder 拷 libstdc++/libssl，升级基础镜像易漏拷/版本错配；建议运行层 `apt-get install libssl3`（体积 +~2MB）或构建期校验 SONAME，并加非 root 用户。
- **S3-4 少量 panic/并发隐患**：`artwork.rs:244-260` `&source[..72]` 非 ASCII 边界 panic（待验证可达）；`web.rs:176` `unwrap`；`main.rs:136-137` 在 tokio 多线程启动后 `set_var`（文档标注多线程下不健全）。
- **S3-5 静态资源无缓存、index 每请求读盘**：`web.rs:702-731`；建议 index 启动时读入内存（dev 例外）、assets 加 `Cache-Control: immutable` 并校验 hash 文件名，`..`/`\\` 已有拦截（`:719`）。
- **S3-6 无安全响应头/CSP、无 URL 路由与主题持久化**：`App.tsx:36-52/55`；建议加 `X-Content-Type-Options`/`Referrer-Policy`/CSP（手写 tower 中间件，tower 在 vendor、tower-http 不在）、hash 路由、`localStorage` 主题、`aria-live` 状态提示。
- **S3-7 前端构建链依赖本机 node**：镜像不构建前端、`.dockerignore` 排除 `webui/src`，发布机无 node 时无法重出 dist；建议 release 侧固定 node 版本并校验 dist 的 sha256（或 CI 内构建后校验，不由镜像构建）。

## ③ 改进设计

### 3.1 配置（单一事实源，零新依赖）
- 定义 `Config`（serde derive，版本 `schemaVersion:1`），唯一函数 `load(cli, env, file)` 返回 `Effective{value, source}`；`/data/settings.json` 保留为文件名以兼容迁移，读入旧文件即视为 v1。
- 写路径：校验（端口 1–65535、bind 枚举、URL allowlist、未知字段报错）→ 序列化 → `tmp+fsync+rename` → 备份上一版；失败返回 422。
- 生效策略：`restartRequired` 仅 bind/instances 端口；其余热更新（含 captureEnabled）；`GET /api/config` 回显来源；UI 保存后显示「已生效 / 需重启」并给出重启命令。
- env 从 20 收敛到 ≤8（`MIAIR_DATA_DIR`、`MIAIR_WEB_BIND`、`MIAIR_LOG`、`MIAIR_INSTANCES`、`MIAIR_IP_BASE`、`MIAIR_FFMPEG`、`RUST_LOG`、`MIAIR_DEVICE_TYPE`）；其余迁入文件。新依赖 0；TOML/YAML 不在 vendor（无 `toml`/`serde_yaml`），引入需 `cargo vendor` 重新同步服务器，收益低 → 建议 JSON。

### 3.2 可观测性（零新依赖优先）
- 日志：`env_logger` 自定义 `Format` 输出 JSON lines（ts/level/target/msg/instance/target/req_id），字段白名单；用户输入转义控制字符。
- 健康：`/api/healthz`（进程）、`/api/readyz`（实例数、监听、最近一次发现成功、`/data` 可写）分开；`miaird --healthcheck` 供 compose `HEALTHCHECK`（运行层无 curl）。
- 指标：手写 Prometheus 文本 `/metrics`（sessions_active、discovered_devices、rtsp_requests_total、pcm_bytes_total、sse_clients、captures_dir_bytes、artwork_fetch_failures）——无需 prometheus crate。
- 前端：Overview 展示 readyz 与真实计数；诊断页拆分事件/日志（当前 `emit` 双写，`web.rs:134-156`）。成本 ~300–500 行；验收：`docker logs | jq` 可解析、`/metrics` 可抓、readyz 30s 内变绿。

### 3.3 安全
- 默认 `127.0.0.1`；LAN 暴露需显式 env + Bearer token（token 存 `/data/secret`，前端 `localStorage`）或反代；不启用 CORS（现状即最安全默认）。
- Artwork：host 白名单 + 拒绝私网/loopback/link-local（含 IPv6）+ 仅 80/443 + 不跟随重定向 + 维持 4MB/6s；https 封面暂不支持（无 rustls），UI 明确仅 `http://`/`data:`；`short_source` 用 char 边界截断。
- 头与限流：CSP（`default-src 'self'; img-src 'self' data:`）、`X-Content-Type-Options`、`Referrer-Policy`；每 IP 并发上限（手写 `Semaphore` + 简单令牌桶）；日志不打印 URL query。

### 3.4 构建 / CI / 交付
- 复现：`rust-toolchain.toml`=1.83；Dockerfile `cargo build --locked --offline`；基础镜像用 digest 固定；`artifacts.lock`（ffmpeg/raop_play 来源+sha256）+ 构建前校验；`.dockerignore` 增 `miaird/target`；运行层 apt 装 libssl3 取代手工 .so。
- 版本：`build.rs` 注入 `VERSION`/`BUILD_ID`（无 git 时读 env/时间戳）；镜像 tag `0.3.0-<date>-<sha8>`；OCI labels（version/revision/source）。
- 校验与 CI：先 `scripts/verify.sh`（`cargo fmt --check`、`clippy -D warnings`、`cargo test`、`tsc -b`、`vite build`、`docker compose config`、`docker build` smoke）单命令跑通；git 建立后再接 Gitea Actions/本地 pre-push；服务器 3.95GB 只做串行构建，不跑并发 CI。
- 发布/回滚：`releases/<ver>/` + `current` symlink + sha256 清单；deploy 流程 = preflight（df/tmpfs/tcpdump/端口/IP 别名）→ build → readyz 轮询 30s → 成功切 current，失败 `compose up` 上一版；保留 2 个 release；`/data` 升级前快照 settings/devices。
- SBOM：syft 离线或 `cargo metadata` 生成 CycloneDX/SPDX，写入 release 目录；镜像 digest 记入 deploy.log。

### 3.5 前端
- 维持 React 18 + Vite 6（不迁 WASM：低频控制面板，WASM 只增复杂度与体积；协议/媒体已在 daemon 侧，分工合理）。
- 单数据源：SSE 真实事件 + 命令用 REST；5s 轮询降为兜底一次；`types.ts` 由后端结构体手写镜像（短期），可选生成；删除 `mock.ts` 生产依赖。
- 交互：hash 路由、主题持久化、错误边界、请求超时 + AbortController、保存失败回滚、统一 loading/error/empty；a11y：`aria-live` 状态、焦点可见、按钮原生语义。
- 体积：构建清理 + 路由级 `React.lazy` code-split；当前 dist 1.9MB 含 12 个残留文件，清理后应显著下降（gzip 后体积待实测）。

## ④ 测试与验收建议
- **Rust 单元（零新 crate）**：配置合并优先级表驱动（CLI/env/file 组合 × 缺省）；settings 校验/原子写/坏文件/部分 PUT；artwork URL 解析与 SSRF 拒绝表（127.0.0.1、10/8、172.16/12、192.168/16、::1、fd00::、非 80/443）；`scan_captures`（tempdir）与零头 WAV 判定；dashboard JSON 键集合快照。
- **Rust 集成**：`tower::ServiceExt::oneshot`（tower 已在 vendor，需 dev-dep `features=["util"]`，可用性待验证）或随机端口真实 HTTP；覆盖 GET/PUT settings 全流程（临时 data 目录）、artwork 黑洞地址拒绝、413/405/404、healthz/readyz、SSE 首帧与断线。
- **契约与回放**：dashboard/settings 抽 serde 结构 + golden JSON；复用 `python_parity.rs` 的真实字节向量，扩展到 media/rtsp 帧级回放（fixtures + sha256 清单，无 git 时用 tar+lock）。
- **属性/fuzz**：`proptest` 不在 vendor，先手写表驱动与随机种子循环；引入需 vendor 同步成本，暂缓。
- **前端**：最低 `tsc --noEmit` + build 进 verify.sh；e2e（Playwright 需 npm 依赖，服务器无 node）先手动 checklist，git/CI 建立后再补。
- **发布门禁**：`verify.sh` 全绿；真机 3 类目标（1 classic、1 ap2、1 auto）各 10 分钟；封面/进度/歌词为真实值；重启后 Settings 生效；24h 稳定性（RSS、`/data` 增长曲线）；`/api/readyz` 30s 内绿；tcpdump 无遗留、df 正常；回滚演练 1 次。指标：dashboard p95<20ms（缓存后）、healthz <5ms、SSE 10 客户端无堆积、镜像 <200MB、RSS<150MB（均待实测）。

## ⑤ 需用户决策点
1. **WebUI 暴露与鉴权**：继续 LAN 无鉴权（现状/方便）vs 默认本机 + 反代/Token（推荐）。直接决定 SSRF 与误操作暴露面；手机/电脑访问方式需确认。
2. **配置格式**：JSON 单文件（推荐，零新依赖）/ TOML（须 vendor 新 crate 并同步服务器）/ 继续堆 env（不推荐）；是否保留 `settings.json` 文件名迁移。
3. **是否建立 git + CI**：服务器 3.95GB 是否承载 CI；还是先接受「本地 `verify.sh` + release 目录」的过渡方案。
4. **可观测性投入边界**：零新依赖（JSON 日志 + 手写 metrics + healthz，推荐先做）vs 引入 tracing-subscriber/OpenTelemetry（vendor 与内存成本）。
5. **前端长期路线**：维持 React（推荐）vs 迁 Rust/WASM（不建议，需预算与收益论证）。
6. **镜像与依赖策略**：固定 ffmpeg 版本 + sha256 自托管（推荐）vs 改用 apt 系统 ffmpeg（体积/行为差异待验证）；vendor 171 crates 的刷新与校验周期。
7. **数据保留与备份**：capture wav 保留策略（建议 7 天/总 2GB）、是否保留抓包；`/data`（settings/devices/artwork）备份频率与恢复流程。
