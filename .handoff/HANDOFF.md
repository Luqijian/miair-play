# Work Handoff → DeepSeek Harness

| 项 | 值 |
|---|---|
| 交接时间 | 2026-11-20 00:35（Asia/Shanghai） |
| 来源工具 | DeepSeek Harness（dsh web，deepseek-flash；历史链：Qoder 11-15 → WorkBuddy 11-16 → ZCode 11-17/18 → DSH 11-18～11-20） |
| 项目路径 | `E:\Project\miair_play`（**已是 git 仓库**，origin `git@github.com:Luqijian/miair_play.git`） |
| git 分支 | `main` @ `4cbbe8e`（工作区仅剩 ` m vendor/castfabric`（gitlink 子模块，正常）；`.handoff/` 已随仓库入库） |
| 交接轮次 | 第 8 轮（增量：继承第 1–7 轮仍然有效的协议硬事实与用户偏好；本轮主题 = P8–P11 完成、P12 标准 AP2 真机门禁收尾） |
| 设备指纹 | `958efb4bdf2e` · windows_nt-x86_64（算法见文末） |
| 服务器 | `192.168.50.2` iStoreOS，SSH 别名 `Home-PVE-iStoreOS`（root 免密），项目目录 `/root/docker/miair_play` |
| 当前目标 | goal `goal-8354756f-820c-43ae-b57a-fbc3eae8a854`（phase=paused/disarmed，roundsStarted=7，max 12）。**接续后先 `update_goal action=resume` 再继续** |
| 运行态（11-20 00:30 实测） | 容器 `miaird`（主桥，Up）、`miair-p12`（P12 门禁，Up）、`miair-p11`（P11 门禁，Up）、`sp-ap2b`（shairport-sync 5.6.3 AP2 验收端，Up）、`shairtest`（shairport 3.3.8，对照用） |

## 0. 给接手模型的指令

1. **设备判定**：按文末算法重算本机指纹，与「设备指纹」比对。一致 → 本机接续（服务器/手机/容器都在现场）；不一致 → 按 7.1 清单逐条检测，缺环境先向用户报告（停止 / 安装后继续 / 提供路径），**不要自行安装**。
2. **核对现状**：`cd /e/Project/miair_play && git status --short && git log --oneline -3`，HEAD 应为 `4cbbe8e`（或其后提交）。与本文不一致先向用户说明再动手。
3. **先读附件**：`.handoff/attachments/p12-real-device-gate-evidence.md`（P12 失败→修复链、部署命令、S0 接收端事实、服务器运行态），这是本轮唯一新增附件。
4. **长耗时任务一律后台**（编译、`docker compose build`、真机投送、抓包）用后台任务 + 轮询，不要前台空等；用户明确没时间陪等。
5. **不要凭空改协议**：协议细节以 `docs/02-airplay-protocol.md`、`docs/04-miplay-protocol.md`、`docs/01/03` 为准；本地有第三方参考副本（`downloads/libraop`、`.research/mpfw`、`downloads/AirPlayServer`）。
6. **续 goal**：`get_goal` → `update_goal(action="resume")` → 按「任务规划」从第 1 条未完成项继续；每完成一个阶段写 `docs/plan/phase-pN-record.md` 再提交。

## 1. 任务背景与目标

把局域网 AirPlay 设备桥接进小米妙播：每台 AirPlay 设备虚拟成一个小米妙播接收端（独立 IP），手机妙播列表一键投送，音频经桥解密解码后转发到 AirPlay 设备（AirPlay→小米音箱方向 D4=否，不做）。

用户诉求（贯穿全程）：「全部桥接程序尽可能改用 Rust，Rust 无法满足的部分用 C++」，先出调研/规划文档、审核同意后再改代码。已批准规划：**P8-0 基线 → P8 加固 → P9 控制语义 → P10 结构重构 → P11 原生 Rust RAOP 发送端 → P12 标准 AP2 audio-only → P13 多设备同步**，每阶段带镜像 tag + 真机门禁 + 回滚。

当前阶段验收要点（P12）：手机妙播投虚拟设备 `P12Test@192.168.50.254` → 桥以**标准 AirPlay 2**（HAP 配对 + 加密 RTSP + ALAC/AEAD RTP）推到 `192.168.50.2:7000` 的 shairport-sync 5.6.3 → 接收端真实出声，且音量/暂停恢复/进度/封面四项元数据生效。

## 2. 项目概况

**双轨**：Python 0.2.0（`src/miair_play/`，线上冻结，仅参考/回滚）+ Rust 0.3.0（`miaird/`，迁移目标）+ React WebUI（`webui/`）+ vendor C（`downloads/libraop` 的 `raop_play` 子进程，classic 回退路径）。

```
miaird/                      ★ Rust 0.3.0（当前主线）
  src/main.rs                手写 CLI 多实例装配（--instance；MIAIR_INSTANCES 已移除，自动发现为默认）
  src/miplay/                小米侧：tcp(8899)/rtsp/control/wfd/media/safety/protocol
  src/audio/                 发送端：mod.rs 分发、classic.rs(RAOP 子进程+原生)、ap2.rs(旧私有 AP2)、
                             raop.rs(原生 classic RAOP，P11)、ap2_std/(标准 AP2，P12)
  src/web/                   axum REST + SSE + dist 托管（mod/state/events）
  src/instance.rs            InstanceCtx + TaskRegistry + host_of()
  src/discovery/ devices.rs  mDNS/5355 发现与设备镜像
  tests/                     11 个测试二进制（含 ap2_orchestrator_e2e，门控 ap2_std）
  vendor/crates/             离线 vendored crates（服务器只能离线编译）
docs/                        调研报告七章（README/01–06）
docs/plan/                   重构规划与阶段记录（architecture-review…、phase-p10/p11/p12-record、calibration、p12-*）
webui/                       React 19 + Vite + Tailwind（5 页面）
src/miair_play/              Python 0.2.0（冻结，勿改）
downloads/libraop/           RAOP 参考实现 + raop_play 源码（vendor C）
.research/mpfw/              MiPlayForWindows 只读副本（MiPlay 协议逆向，184 .cs + 40 文档）
.handoff/                    本交接包
docker-compose.yml           主服务 miaird
docker-compose.ap2std.yml    ★ P12 构建 override（CARGO_FEATURES=ap2_std）
```

**常用命令（均已验证，2026-11-20）**：

```bash
cd /e/Project/miair_play/miaird
cargo build --offline --release
cargo test --offline                            # 11 套 110 passed
cargo test --offline --features ap2_std         # 11 套 160 passed（P12 全栈）
cargo test --offline --features ap2_std --lib   # 108 passed
cargo test --offline --features ap2_std --test ap2_orchestrator_e2e   # 2 passed

cd /e/Project/miair_play/webui && npm run build
# Python 回归（仅参考，必须 3.10）：PYTHONPATH=src "C:/Users/luqijian/AppData/Local/Programs/Python/Python310/python.exe" -m pytest tests/ -q
```

## 3. 当前进度

### ✅ 已完成（P8-0～P11，均有真机门禁与提交）

| 阶段 | 内容 | 关键提交 / 证据 |
|---|---|---|
| P8-0 | git init + .gitignore + 基线 | `f7e24ca`（23.4MiB；排除 miaird/target 6.6G） |
| P8 | 稳定性/安全加固（假状态、鉴权、SSRF、超时、TaskRegistry、原子写等） | `720fc7a`；门禁单播 sessions=1 / 组播 sessions=2 |
| P9 | 控制语义（Pause/Resume/Close/Volume 落到音频层）+ 校准 | `98a75c2`→`f6501c6`；长暂停 26879ms 后 Resume 重建会话 |
| P10 | 结构重构（audio/ web/ 拆模块，行为不变） | `88dd34a`/`760f628`/`41564de`/`8a30823`；9 套 92 passed |
| P11 | 原生 Rust classic RAOP 发送端（D2=A），静音保活根治长暂停 453 | `eaa9438`+`23f655d`+`6c29f8d`；暂停 18247ms 恢复无 453、PCM 6274 非静音采样；记录 `docs/plan/phase-p11-record.md` |

### 🔄 进行中（P12 标准 AP2 audio-only，D1=B）

- ✅ 设计稿：`docs/plan/p12-ap2-standard-design.md`（7 步状态机、模块划分、验收方案、12 条风险）。
- ✅ 协议栈（feature `ap2_std`，默认关，全离线 vendored）：`rtsp_crypto.rs`(9 测试)、`tlv8.rs`(7)、`hap.rs`(4)、`plist.rs`(7，与 Python plistlib 逐字节一致)、`audio_aead.rs`(7)、`sender.rs`(8)、`transport.rs`(1 集成)、`pairing.rs`(3)、`orchestrator.rs`(7 步编排)、`output.rs`(运行时对接)。
- ✅ E2E：`tests/ap2_orchestrator_e2e.rs` 2 passed（mock 接收端跑完整 7 步）；已加 `#![cfg(feature = "ap2_std")]` 门控（`dd60b73`），默认 `cargo test` 不再编译失败。
- ✅ S0 验收端 PASS：`mikebrady/shairport-sync:5.6.3` 容器 `sp-ap2b`（host 网络，TCP 7000，**只支持 PTP，NTP 一律 501**）；pyatv 对照确认可收 type 96 ALAC。
- 🔄 **真机门禁（差最后一步）**：已修三个阻塞并把镜像/容器更新到 `45ac651` 之后（详见附件 §3）：
  1. 镜像没带 feature → `docker-compose.ap2std.yml`（已入库，`cb818a2`）；
  2. 470 认证失败 → TLV8 tag 改 `State=0x06/Error=0x07`、M1 加 `Flags=0x10`、先发 `/pair-pin-start`、加 `User-Agent`/`X-Apple-HKP`（`f97ecf4`）；
  3. shairport 用 **`RTSP/1.0 200`** 回 `/pair-setup` → 解析器同时接受 HTTP/RTSP 状态行（`45ac651`）。
  - 容器 `miair-p12` 已重启（`MiAirPlay 0.3.0 就绪: 1 个实例`），**尚未重新投送验证**。

### ❌ P13 多设备同步：真机验收未通过（2026-11-28 复测）

> 代码层（组时间线/40B 校时/组广播/63 上限/多实例扇出）已落地，但**逐腿真机投放全部失败**，且 WebUI 指标全面误报。完整证据与复现见 **`docs/plan/phase-p13-live-test-report.md`**；既有 `phase-p13-record.md` §4 已加"真机复测修正"推翻其乐观判定。

三方客观结论（lead + leg-web/leg-tv/leg-server）：
- **P13A(ap2std)**：picker 转圈"连接中"永不点亮，或仅推 ~60 帧/172KB≈0.98s 即 WFD 会话结束；**未复现持续出声**。
- **P13C(ap2std)**：`settings.target = ap2std://192.168.50.2:{{PASSWORD_i0zd9i8r}}`（端口为未替换占位符）；且与 P13A 共用单 :7000 接收端。
- **P13B(classic)**：`.2:5001` 无监听、sp-ap2b 内无 classic 接收进程（run.sh 只起 :7000）→ 接收端缺失。
- **横塘的电视**：SHIELD 无 AirPlay 端口，真身是 HAOS aircast 插件；投送时 SHIELD `cast_core` 每秒 `Unable to determine which app to bind to` 死循环。
- **AP2 断连僵尸刷屏**：`miaird/src/audio/ap2_std/output.rs:118-156` meta 分支吞传输层错误不 break。
- **WebUI 假健康**：speakers.online/sessions/nowPlaying 全入站口径；airplayTargets.online 与之矛盾。
- 另：接收端 sp-ap2b 无 `/dev/snd`、`-o stdout` 无人 drain（`player.c:1595 payload not freed`）→ 测试环境本身无法真出声。

### ⬜ 未开始

- 遗留低优先：`docs/02-airplay-protocol.md` 的 TLV8 tag 表需同步修正为 `State=0x06/Error=0x07`。

### ⛔ 阻塞

- 无硬阻塞。仅 `miaird` 主容器占 `.250/.251/.253:8899`，P12 实例用 `.254`（`.250–.254` 是分配给虚拟音箱的静态地址，DHCP 池 `.100–.249`）。

## 4. 任务规划（按序，动词开头；长耗时项后台执行）

1. [ ] **重投 P12Test 验证 pair-setup 通过**：`adb shell` 拉控制中心 → 选 `P12Test`（虚拟 `.254`）→ `ssh Home-PVE-iStoreOS 'docker logs miair-p12 2>&1 | grep -E "标准 AP2|step[0-9]|ALAC|RECORD|SETUP|失败" | tail -20'`。重点看是否越过 `[step2]` 进入 GET /info。
2. [ ] **若失败按 `[stepN]` 定位**：step2=配对（`miaird/src/audio/ap2_std/pairing.rs`）、step3/4=加密 RTSP 与 GET /info（`sender.rs`/`orchestrator.rs`）、step5/6=SETUP/RECORD、step7=UDP 推流。对照附件里的日志原文。
3. [ ] **接收端出声确认**：`sp-ap2b` 用 `-o stdout` 时看 `docker logs sp-ap2b | grep -iE "sync|frames|decod"`；更可靠的做法是加 `--statistics` 或改 `-o pipe` 让 PCM 落盘再 `od` 判非静音（P11 用过 `tail -c 20000 /tmp/pcm.bin | od -An -tu2`）。
4. [ ] **P12 门禁四项**：音量（`SET_PARAMETER volume=-7.1`）、暂停/恢复（应发 FLUSH + 静音保活）、进度（`text/parameters progress:`，单位 ms）、封面（WebP→JPEG 后 `SET_PARAMETER image/jpeg`）。
5. [ ] **补 `docs/02-airplay-protocol.md` 的 TLV8 tag 修正** 并更新 `docs/plan/phase-p12-record.md`（失败链、修复、门禁表），提交 `P12: phase record`。
6. [ ] **P13 设计稿**：多设备同步（组时间线/PTP 基准/多实例 8899 端口/WebUI 展示），写入 `docs/plan/p13-*.md`，用户确认后实施。
7. [ ] **收尾**：`git push origin main`；`update_goal` 在 P12/P13 全绿后标 complete。

## 4.1 P13 修复待办（真机复测暴露，按优先级；详见 `phase-p13-live-test-report.md` §6）

> **2026-11-28 动手修复完成情况见 §4.2（6/7 已修并真机验证，第 4 项属第三方阻塞）。**

1. [x] **接收端接真实声卡**（阻断真声验证）：sp-ap2b 改 `-o alsa -- -d null`（ALSA null 后端实时 drain，替代 `-o stdout` 无 drain 堆积）。主机无物理声卡，`/dev/snd` 仅 timer；物理出声需真硬件，但 PCM 实时消费已客观验证（audio block 持续递增 ~262 块/秒）。
2. [x] **修 AP2 输出断连不死**：`output.rs` 加 `is_fatal_transport_error()`，meta_tick 三处 Err 分支命中传输层错误即 `break 'main` 走 teardown；orchestrator `teardown` 无论成败都 `ptp_master.stop()`。真机"下发失败"僵尸刷屏计数归零。
3. [x] **补 classic :5001 接收端**：新增 `sp-classic`（`--service-type=classic -a P13BRecv -o alsa -p 5001 -- -d null`），netstat 确认 :5001 监听；P13B `raop_play connected to .2:5001`，`alsa: write` 1715 次/8s。
4. [ ] **修 TV 腿 aircast↔SHIELD Cast 绑定**（第三方阻塞，仍未通，但已排除一条错误路径）：SHIELD mediashell `Unable to determine which app to bind to` 死循环。根因在 HAOS aircast 插件发的 Cast appId/contentId 与 SHIELD 已装接收 app 不匹配；非本项目代码可修。
   - **2026-11-28 晚已实测排除"SHIELD 装原生 AirPlay app"这条路**：装 `io.github.jqssun.airplay` v0.0.36（pid 13944，mDNS 广播 `9A0C4E3447DD@SHIELD-AirPlay`，`:7000` 监听）后逐条探针，结论是**该 app 协议层不可用**：
     - `OPTIONS *` → `Public: SETUP, RECORD, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER`（**无 ANNOUNCE**）；`ANNOUNCE`（完整 ALAC SDP）→ `RTSP/1.0 501 Not Implemented` → classic RAOP 不可能。
     - `POST /pair-setup` 用 HTTP 语法一律 `404`；改用 RTSP 语法则 `200` 但 **body 0 字节**（假 200，不回 M2）；app logcat 自证 `E AirPlayNative: Invalid pair-setup data` → HAP transient 配对不可能。
     - 跳过配对直接明文 `SETUP#1` → `200` 但 body `{}`（无 eventPort）；`SETUP#2` → `200` 但 `{'streams':[{'dataPort': 0, 'controlPort': 0, 'type': 96}]}`；logcat 逐字 `E/AirPlayNative: RAOP not initialized at SETUP, playing will fail!`。
     - 对照组证明探针本身无误：同一脚本对 shairport-sync `sp-ap2b` 得到标准 M2（409B TLV8）与完整 `/info` plist。
   - 剩余可选路径：换 SHIELD 上其他接收端实现、或走 mirroring/Cast（不在 D4 范围外但需用户决策）；**不要再在 jqssun app 上花时间**。
5. [x] **修 P13C 配置**：`MIAIR_INSTANCES` P13C 端口占位符→`:7001`；新增独立接收端 `sp-ap2c`（`ENABLE_NQPTP=0` 复用共享 nqptp shm，avahi 独立）。P13C 隔离投放成功持续 12s+。遗留：多成员组切换时 deadline 复用旧组提交致 165s 同步误差（`group.rs:444-465`），属组调度边界，另案跟进。
6. [x] **闭合手机侧时序**：`wfd.rs` connect 超时 5s→12s（消除偶发回连超时）；P13A 真机持续投放 40s+，`audio block` 计数持续增长，未再 1s 即断。音量根因（手机全程不发 SetVolume）以建连即下发 100% 满音量基线修复。
7. [x] **修 WebUI 可观测性**：health/online/nowPlaying 改为以真实输出为准（新增 `outputAlive`/`lastOutputSecondsAgo`/`playing`/`controlSessions`）；`OutputGuard` + `note_output_activity()` 覆盖 AP2/原生 classic/**classic 子进程三条路径**；`set_session(false)` 会话归零时 `reset_outputs()` 兜底强制清零，修复 guard 迟到 Drop 导致的 outputAlive 泄漏。真机：投送中 `ok=true/sessions=1/outputAlive=1`，切回本机 3s 内 `outputAlive=0`。

## 4.2 修复验证回执（2026-11-28）

- **代码改动**（本地 `E:\Project\miair_play`，已 scp 同步服务器 `/root/docker/miair_play`）：`audio/ap2_std/output.rs`、`audio/ap2_std/orchestrator.rs`、`audio/classic.rs`、`miplay/wfd.rs`、`web/{events,state,mod}.rs`。新增 2 个单测（`detects_transport_death`/`keeps_protocol_errors_non_fatal`）。
- **编译/单测**：`cargo check --features ap2_std` 通过；`cargo test --features ap2_std --lib` 134 passed / 0 failed。
- **镜像**：服务器 Docker 无 buildx，用 `Dockerfile.p1.nobuildkit`（`COPY --chmod` 拆为 `COPY`+`RUN chmod`）重建，最终 `miair_play-miaird:latest` = `84796c9223ad`；`docker rm -f miair-p12 && docker run --env-file` 重建生效（`restart` 不换镜像）。
- **接收端部署**：`sp-ap2b`(:7000, ENable_NQPTP=1)、`sp-ap2c`(:7001, `ENABLE_NQPTP=0` 共享 `/tmp/nqptp-shared:/dev/shm`)、`sp-classic`(:5001) 均 `-o alsa -- -d null`。
- **真机复测**（手机 b9106c1 / 1080×2340）：P13A 持续 40s+（audio block 3356 递增）、P13B classic 真推流、音量满档（`Output Level 0.00 dB`，修复前 -54.89 dB）、切回本机 outputAlive 3s 内归零、僵尸刷屏 0。
- **遗留**：①第 4 项 TV 腿第三方阻塞（待用户决策）；②P13C 多成员组 165s 同步误差（`group.rs` deadline 复用，另案）；③物理出声需真声卡（当前 ALSA null 仅证明 PCM 被实时 drain）。

## 4.3 classic RAOP `et=1` 加密落地 + 物理音响真声验证通过（2026-11-29）

> 回应 m02458「任何修改前先想清楚是在真做 AirPlay→MiPlay 适配，还是在糊弄事完成当前环境投放任务」：补 `et=1` 加密属 **D2a/P11 既定范围**（`docs/plan/architecture-review-and-refactor-plan.md:477` 明列 "RTSP/SDP/AES-CBC/RSA-OAEP"），是补完既有决策；**未改任何第三方接收端源码**。

- **缺口**：`raop.rs` 只发明文 ALAC（et=0）。严格实现的接收端在 SETUP 阶段 `m_AES.Open()` 失败即 `503`（Shairport4w `HairTunes.cpp:183-193`），与 `docs/02-airplay-protocol.md:483/:486` 的 et=1 规格不符。
- **新增 `miaird/src/audio/raop_crypto.rs`（286 行）**：`vendor/crates/` 无 `rsa`/`cbc`（`.cargo/config.toml` 强制离线 vendored），故用 `num_bigint::BigUint`+`sha1` 手写 RSA-OAEP-SHA1（MGF1，EM=0x00||maskedSeed||maskedDB，`modpow` 后左补零到 256B）；`aes128_cbc_encrypt`/`encrypt_audio_payload` 固定 IV、逐块 XOR 前密文、**只加密 `len/16*16`，尾块 <16B 明文**（与 libraop `raop_client.c:315-343`、Shairport4w `HairTunes.cpp:120-135` 的 `len & ~0xf` 完全一致）；`AIRPORT_MODULUS_HEX` 为 AirPort Express 公开标准 RSA-2048（与 libraop `char n[]`、Shairport4w 内置私钥 modulus 逐字节相同）。
- **`raop.rs` 接线**：`RaopEncryption{rsaaeskey,iv,key}` + `generate()`（每会话重新随机）；`build_sdp` 增 `encryption: Option<&RaopEncryption>` 在 `a=fmtp:96` 与 `a=control:` 之间插入 `a=rsaaeskey:`/`a=aesiv:`（base64 去 `=`）；`write_frames` 在 `alac_uncompressed_frame` 之后、写 RTP 包之前加密 payload（12B RTP 头明文）；开关 `MIAIR_RAOP_ENCRYPT=1`（与 `classic.rs` 子进程路径同一变量），**默认关闭走明文**，et=0 接收端不受影响。
- **验证**：`cargo test --features ap2_std --lib` → **144 passed / 0 failed**（新增 8 个）。OAEP 双向交叉验证：用 Shairport4w 内置私钥 CRT 解密 Rust 测试密文得原文 AES key；Python 独立实现加密同一 key 亦被还原。
- **镜像/部署**：`46e8c6bc7c9f`，容器 `miair-p12` env 增 `MIAIR_RAOP_ENCRYPT=1`；P13C target = `classic://192.168.50.10:5000`（Windows 本机 Shairport4w）。
- **真机端到端（决定性通过）**：ANNOUNCE(200)/SETUP(200, `session=DEADBEEF`, server_port/control_port/timing_port 全给)/RECORD(200) 全通；音频持续推送 **23284800 帧 ≈ 8.8 分钟**；组同步误差 **1266 µs**（修复前 165 s）。
- **真声客观验证**：`IAudioMeterInformation` 采样 DELL U2723QX（NVIDIA HDA，本机唯一 ACTIVE 真实输出）端点峰值 **0.999869 / 0.727 / 0.688 / 0.694 / 0.43 / 0.15 / 0.51 / 0.53**，随音乐起伏。对照实验（播 440Hz 正弦 WAV）峰值 ~0.80，证明该表可信；播放暂停时恒 0（此前误判"接收端不渲染"即因媒体卡处于暂停态）。
- **提交**：`ce11bc3`（5 files, 427+/9-）。
- **遗留**：本机无独立物理音响，能出声的只有 ①DELL U2723QX 显示器内建音箱（ACTIVE）②Steam Streaming 虚拟设备；名为 `Mi TV` 的 NVIDIA HDMI 端点未连接。TV 腿仍见 §4.1 第 4 项。

## 4.4 进度条 + 播放控制按键（DACP 服务端，2026-11-29）

> 回应 m03519「并不完美，进度条有问题，且播放控制按键都无法点击」+ m03520 选择「实现 DACP 服务端」。

- **进度条（修 `raop.rs::set_progress`）**：`progress:` 行三数单位是 **44100Hz RTP 采样帧时间戳**，非毫秒（接收端 `Shairport4w.cpp:625` 用 `(end-start)/m_lfFreq`，libraop `raopcl_set_progress` 用 `NTP2TS`）。改为 `to_frames(ms)=ms*44100/1000`、`started=now.wrapping_sub(to_frames(cur_ms))`、`end=started+to_frames(end_ms)`。测试 `tests/raop_proto.rs:338` 断言改 `progress: 4294923196/0/2601900`。子进程路径（cliraop 用毫秒）本就正确，未动。真机面板从 `--:--` → `-01:20 / 02:43` 随时间推进。
- **DACP 服务端（新 `miaird/src/dacp.rs`，约 300 行）**：`dacp_id()` = device_id FNV-1a 取 8 位 hex（稳定）；`DacpServer` 以 axum 提供 `/ctrl-int/1/*cmd`，**绑实例虚拟 IP**（不是 0.0.0.0，否则三实例 `Address already in use`）；`dispatch`：`play|playresume|resume`→`group::control_all(false)`、`pause|playpause|stop`→`control_all(true)`、跳曲/快进仅日志（MiPlay sink 无反向控制源能力，诚实边界）；`build_dacp_mdns()` 手写 PTR/SRV/TXT/A。mDNS 由 `lyra/server.rs` 统一随 announce 广播 + `handle_dns_query` 识别 `_dacp`（避免多 socket 抢 5353）。`group.rs` 增 `control_all(paused)` 遍历 `ctls()` 全局表。`DACP-ID` 头经 tcp→wfd→media→classic→raop 逐层注入 RAOP 请求，使接收端 `HasMultimediaControl` 通过、按钮点亮。
- **验证**：`cargo test --features ap2_std --lib` **147 passed**（+3 dacp）、`--test raop_proto` **2 passed**。镜像 `010477c3fe9a`，容器 miair-p12 三实例 DACP 全起（`192.168.50.25{1,2,3}:9499`），avahi 见 `iTunes_Ctrl_0CEA{A5,AC,AB}98`。真机投 P13C 后 `RECORD ... DACP-ID: 0CEAAB98`，curl `/ctrl-int/1/pause` → 200 + `classic RAOP 暂停（原生：停送帧，会话保持）`，`playresume` 恢复、sync ts 持续递增。Shairport4w 面板 7 控制键 `enabled=True`（仅 IDC_MM_PLAY=1033 播放中禁用属正常）。
- **合规客户端端到端**：写与 libraop `raop_server.c:696→search_remote_cb` 同构的客户端（mDNS 查 `_dacp._tcp`→解 SRV target+A 得 IP→直连），解析 P13C `A95000FB.local→192.168.50.251:9499` 并得 `HTTP/1.1 200 OK` ⇒ **DACP 协议层正确，正规动态控制可用**。
- **已知环境限制（非代码）**：Shairport4w DACP 客户端只做 `DNSServiceResolve` 拿 hostname（`sp_bonjour.cpp:390`）再交 Winsock `getaddrinfo`（`MainDlg.cpp:384` `client.Connect(hostname,port)`）；本机 Windows `getaddrinfo` 不走 Bonjour（`dns-sd -G v4` 可查 `A95000FB.local→192.168.50.251`，但 `Dns.GetHostAddresses`/TcpClient `No such host`）→ 面板按钮点亮但点击连接失败。正规实现解析 IP 直连不受影响；本机若要验证面板点击，hosts 加 `192.168.50.251 A95000FB.local`（提权）即可。

## 4.5 HyperOS3 平板发现不了 miair 设备（lyra 控制握手长度，2026-11-29）

> 回应 m05122「HyperOS3 系统的平板搜索不到 miairplay 的设备，请排查」。提交 **`854a372`**。

- **现象**：Xiaomi Pad 6 Pro（HyperOS3 / OS3.0.7.0，adb 49739b98，192.168.50.25）控制中心 picker 只列本机+真音箱，无任何 P13x；同期手机（MIUI）三台全列。
- **取证**：平板 mDNS 层正常（嗅探到 `_lyra-mdns._udp`/`_miot-central._tcp` 查询，miaird 三实例回包合法）；MPT/KCP 会话正常建立（sync→ECDH 安全通道→加密逻辑连接 accepted→0x21 加密帧→54B 控制握手）。**停滞点**：平板发 `0101ffff 0000002e …`（**54B**）控制握手，miaird 的 `control_frame_handler`（`lyra/server.rs:466`）写死 `frame.len() == 30` 才回显（Mi 10 Pro 是 30B），54B 被静默丢弃 → 0x81 控制认证无从发起 → picker 列不出设备。
- **修复**：回显条件放宽为 `frame.len() >= 8 && frame[..4] == b"\x01\x01\xff\xff"`（对任意长度 `0101ffff` 握手原样回显），新增 54B 平板变体回归测试（`control_handshake_54b_tablet_variant_echoed`）。148 单测全过。
- **验证**：镜像重建部署后，平板 picker 列出 **P13A/P13B/P13C 全部三台**；日志 `控制通道握手 54B，回显` + `控制通道 0x81 解密` + 认证响应（wlan0ip=.251/.252）；tcpdump 证实三实例（.251/.252/.253:8899）会话流量完全对称（各 8 包进/8 包出，199/78/24B↔224/78/24B）。注意平板 picker 有**扫描缓存**：偶发只列部分设备时，重开 picker 触发新扫描即可。

## 4.6 平板投送听感卡顿修复（PCM 队列扩容 + 单成员预缓冲，2026-11-29）

> 回应 m05739「平板投送音频会出现电流声、大量丢包、时间错乱」→ §6.8/§10.8（9ea2f87）修成片丢帧后，用户复听仍卡顿（m05958）→ 本节第二轮。提交 **`1494a8d`** + **`152fd7e`**（含 `b61e89e`/`8a5bda8` 迭代）。

- **PCM 队列太浅 + 静默丢块（主因）**：`media.rs` `AP2_QUEUE_CAPACITY=24`（480ms），平板 TS 按 WiFi 突发到达，>480ms 突发即打满队列丢溢出 → 周期性内容空洞。丢弃走 `FULL_DROPS` 计数器但**无人读取、零日志**；PCM 捕获 WAV 写在丢弃点之前，速率看似实时（170472B/s），极具迷惑性。修复：24→**300**（6s@48k）+ Full 告警每 50 次 1 条；真机 queue-full=0。
- **classic 单成员预缓冲 1.5s**：仅组内成员 ≤1 启用（`group::member_count(key)<=1`；组同步是首帧对齐开环，不能单独给 classic 成员加启动延迟）。三轮教训：①启动即填会因 media.rs 组 deadline 门在首块前不供水而填到 0ms；②门控不能用 `group.is_none()`（wfd 恒传 `Some(GroupMember)`）；③**填充必须等第一块 PCM 到达才开始**（`classic.rs` chunk arm 内 `prebuffering` 分支，上限 1.5s）。真机 `预缓冲 1512ms 后开始送流`。
- **验收（90s，平板投 P13C）**：Pause flap=0、queue-full=0、重锚 8 次（不丢帧）、单包丢弃 3 次（8ms 级）、DELL U2723QX 峰值 0.287 持续。详见 `docs/plan/phase-p13-record.md` §6.9 / `phase-p13-live-test-report.md` §10.9。
- 残留：重锚 ~5-6/min 属平板供给结构性停顿（重锚不丢帧）；若复听仍可闻，下一杠杆是动态 pace origin（供给快进时回退 origin 回补缓冲）。

## 4.7 听感卡顿第三轮修复：pace 死区 + 暂停抖动 debounce（2026-11-29）

> 用户复听「仍然卡顿」（m06180）。方法：200ms 粒度端点峰值采样（`.tmp/PeakSample.cs`）与日志事件时间戳关联。提交见 §6.10。

- **pace 判定死区**：批量重锚阈值（无 `PACE_LEAD`）与逐包 Drop 阈值（有 `PACE_LEAD`）差 50ms，滞后 ∈ (450,500]ms 时成片丢帧——真机 6.3s 丢 50 包 ≈ 400ms 内容。修复 `raop.rs` 批量阈值对齐 `PACE_STALE - PACE_LEAD`。
- **暂停抖动**：平板 UI 450ms 内 6×Pause+9×Resume，旧逻辑每次 Pause 立即静音 355ms。修复：输出任务侧 `audio::PAUSE_DEBOUNCE=300ms` 确认窗，窗内 Resume 吞掉（`classic.rs` 原生路径 + `ap2_std/output.rs` 同构）。
- **验收**：`丢弃过时缓冲帧`=0；Pause 风暴全部被吞；播放窗口峰值采样 0 归零（峰值 0.99987）；重锚 4 次不丢帧；同步 787µs。详见 `docs/plan/phase-p13-record.md` §6.10 / `phase-p13-live-test-report.md` §10.10。

## 4.8 丢拍根因：TsDecryptor 跨 RTP 帧不解密加密前缀（2026-11-29，提交 `be1b554`）

> 用户「卡顿没了但是出现了丢拍」（m06344）。受控实验 + 网络级测量逐层剥离定位。

- **测量链**：ffmpeg 对干净 AAC-TS 流 100.05%（参数无罪）→ 平板 TCP/TS/PES/PTS 全 100% 实时（供给无罪）→ ffmpeg 解码输出 90.4-95.3%（缺口在解密层）。
- **根因**：音频 PES（加密前缀 256B）约 20% 跨 `decrypt()` 调用（跨 RTP 帧），旧实现只回写 `span.live` → PES 头部 256B 加密前缀以密文喂给 ffmpeg → AAC 帧解不出 → 输出 ~93% 实时 → 接收端 2.25s 缓冲周期性饥饿（每次 2.2s 静音 = 丢拍）。
- **修复**：`miaird/src/miplay/media.rs` `TsDecryptor.pending_ts` hold-back（未完成 PES 整包 TS 扣留，下次前置重解析，延迟 ≈24ms）；附带修 pes_completed 双计数。
- **验收**：60s WAV 速率 99.98%（前 91.9%）、120s **100.00%**；丢弃/队列满/重锚全 0；峰值 150/150 无静音；straddle 回归测试 ×2（`miaird/tests/miplay_media.rs`）。详见 record §6.11 / report §10.11。

## 4.9 起播延迟优化 6.7s→~3.9s（2026-11-30，提交 `2eb1a23`）

> 用户「延迟目前还比较大」（m07022）。

- **单成员跳过组 deadline 门**（`media.rs`）：`MAX_LEAD_US=3s` clamp 是多设备首帧对齐设计，单成员等满 ~3.3s 是纯起播延迟；`member_count<=1` 时跳过。
- **预缓冲 4s→1.5s**（`classic.rs`）：§4.8 丢拍根因修复后供给恒 100%，1.5s 足够吸收 WiFi 突发。
- **不可再压**：接收端 Shairport4w START_FILL≈2.25s（第三方常量，不碰源码）。
- **验收**：OpenDevice→首帧 2.06s（前 ≈4.9s）、无组门等待、预缓冲 1513ms 生效；镜像 `15439fb2ef94`。详见 record §6.12 / report §10.12。

## 4.10 「很难建立连接」根因：PCM 捕获 ENOSPC（2026-11-30，提交 `6320557`）

> 用户「延迟还是很大，还很难建立连接」（m07142）。

- **根因**：/tmp tmpfs 1.9G 被 27 个 capture-*.wav（1.8G）+ pcap 吃满 → 新会话捕获 WAV 头写入 ENOSPC → `File::create`+`?` 使整个媒体会话在 WFD READY 后秒死（调试产物故障升级为会话失败）。
- **修复**（`media.rs`）：①`prune_old_captures(dir, keep=5)` 每次会话启动清理旧捕获；②捕获创建失败不再致命（`Option<File>`，音频照常）。
- **验收**：OpenDevice→首帧 2.017s；DELL 峰值 120/120 无归零；60s WAV 速率 99.98%；镜像 `7d18fc7db7d7`。运维：zsh glob 无匹配中止整条命令；Shairport4w 端点全 0 但 WAV 在涨 → 重启接收端进程。详见 record §6.13。

## 4.11 WebUI 失效三根因 + 自动发现傻瓜化部署（2026-11-30，提交 `0f1cee6`/`479232b`/`a9a8c23`/`9e6eb4d`）

> 用户「原来能用的webui怎么又不能用的」（m07227）→「不要通过环境变量指定设备，所有设备都要自动发现，程序部署尽可能傻瓜化」（m07527）→「pad端停止投送后，webui仍继续显示」（m07712）。

- **WebUI 三根因（`0f1cee6`）**：①服务器 `webui/dist` 停在 11-18 旧版（dist 被 .gitignore 靠手工 scp；`emptyOutDir:false` 堆积陈旧 hash）→ 本地重建清旧同步；②发现层 0 结果——lyra 每实例 mDNS rx + 浏览 + 事件监听共 7 个 socket 绑 `0.0.0.0:5353` + SO_REUSEPORT，Linux 每数据报只投组内一个 → 改：rx 绑自身虚拟 IP:5353（`lyra/server.rs`）、浏览 socket 绑临时端口（`airplay_names.rs`，RFC 6762 §6.7）；③目标在线判定过严——A 记录==应答源 改为全部私网 A 记录入候选 + 池地址让位；`ap2std://`/`auto://` 前缀剥除（`web/mod.rs`）。
- **自动发现傻瓜化（`479232b`）**：`MIAIR_INSTANCES` 环境变量删除，自动发现桥接为唯一默认；`instance.rs` 新增 `ensure_virtual_alias`（实例自挂虚拟 IP 别名 `ip addr add addr/32`，幂等，需 `--cap-add NET_ADMIN`）；`Dockerfile.p1` 补 iproute2（slim 无 `ip`；apt 走 USTC 镜像，官方源不可达）；README 重写为一条命令部署。
- **nowPlaying 残留（`a9a8c23`）**：会话释放信号只在控制腿（TCP 长连接）退出时发，pad 停止投送不断控制腿 → nowPlaying/outputAlive 永停上一首（sessions=13 残留）。修复：`tcp.rs` WFD 媒体腿（`run_wfd`）结束后立即 `set_session(false)`，与 OpenDevice 配对。真机：投送中 playing=true/sessions=1 → 切回本机 ~12s 后 0/0/暂无投送。
- **设置页清理 + 主题持久化（`9e6eb4d`）**：删「基本」卡（名称/端口/目标在自动模式下无意义或危险）；主题写 `localStorage`，刷新不再回退浅色；后端 `PUT /api/settings` 只留 webPort/captureEnabled。
- 部署验证：148 单测全过；avahi/发现恢复；真机投 LQJ-WORKSTATION 端点峰值 0.58–0.69。

## 5. 关键决策与约束（勿推翻）

### 用户已批准决策（m00958）

- **D1=B**：P12 做标准 AP2 **audio-only**（不做 MFi/FairPlay/视频/buffered DRM）；只覆盖 realtime type 96 首个闭环。
- **D2=A**：P11 用原生 Rust 写 RAOP 发送端（替换 `raop_play` 子进程，保留 `MIAIR_CLASSIC_NATIVE` 开关回退）。
- **D3=是**：P13 做多设备同步。**D4=否**：不做 AirPlay→小米音箱方向。**D5 仅 LAN**。
- **D6** 允许升级工具链；**D7** 允许新增 vendored 依赖；**D8** 允许链接 libav*；**D9** P10 后删除 Python（已完成下线，镜像/源码保留）；**D10** 每阶段镜像 tag + 真机门禁 + 回滚。
- 用户新增（m03548）：「容器体积限制取消，先保证功能，以后再考虑体积，上层容器允许更换」。

### 协议硬事实（一轮轮真机验证得来，改了就断）

- 不黑盒试密钥/帧格式；参考实现优先（`docs/02`、`docs/04`、`.research/mpfw`、`downloads/libraop`）。
- 身份/网络：`device_id = MAC[2:6]` 大写 hex；`.250–.254` 给虚拟音箱；**出站 WFD 必须绑源 IP**（否则手机 `ip not match` → TEARDOWN）；mDNS/5355 响应源 IP 必须 == 虚拟 IP。
- MiPlay 控制：KCP `conv=0x12345678`、cmd `0x51/0x52`、监听 56666+60949、0x21 帧 `ptype=3` 且 f1 回显；**`_get_state` 在 OPENED 即报 2**，否则手机保持暂停。
- MiPlay 媒体：PES IV 按 `pes[7]` 标志位跳可选头后取；CBC 必须整 PES 一次解；`streamIV` 是持久状态；现代 Safety 出站 IV 恒用 type-1 材料、入站先试 type-2 再回退。
- 标准 AP2（`ap2_std`）：HAP transient（PIN 3939）+ 加密 RTSP 帧 `[2B LE len][ct][16B tag]`；`shk = SHA-512(S)[0..32]`（**不经 HKDF**，S 为 SRP premaster，384B）；音频 `spf=352`、`ALAC_PCM_BYTES=1408`、`ALAC_FRAME_BYTES=1412`、`audioFormat=0x40000`、PT=96；`timingProtocol` 默认 **PTP**（`MIAIR_AP2_TIMING` 可回退）。
- 旧私有 AP2 路径（`ap2.rs`，`ap2://` 前缀）：RTSP 头 + 二进制 body 必须一次 `write_all`；FairPlay3 派生密钥常量 `63082ff46b87d13d8211e048a696d914`；`spf` 必须 **1024**（4096B/帧）——**不要**把这个值套到 `ap2_std`。
- classic RAOP（`raop.rs`/`classic.rs`）：AirConnect 只认 `image/jpeg`（WebP 必须桥侧转码）；`cliraop -C` 控制文件协议（DAAP/ART/PROGRESS）；长暂停必须**静音保活**，不要 teardown/reconnect（shairport 以连接为单位判 playing，会一直 453）。

### 构建与部署

- 服务器编译镜像 **rust 1.83**，依赖已锁兼容版本，勿随意升；新增依赖需 `cargo vendor` 后整目录同步（离线编译）。
- 服务器 Docker 27.3.1 **无 buildx**：`docker build --chmod`、`DOCKER_BUILDKIT=1` 不可用，**必须 `docker compose build`**；`compose build` 不自动传 shell 环境变量为 build args → 用 `docker-compose.ap2std.yml`。
- `docker restart` **不会换镜像**：必须 `docker rm -f <name> && docker run -d ...`。
- 源码同步走 `git archive HEAD | ssh … tar -xf - -C /mnt/vault/pNN` 再合并到 `/root/docker/miair_play`，**不要用 `/tmp`**（1.9G tmpfs 易满导致内存耗尽/sshd 超时）。
- `vendor/castfabric` 是 **gitlink 子模块**（无 `.gitmodules`），`git status` 常显 ` m vendor/castfabric`，属正常，不要试图 `git add` 它。

### 用户偏好

- 动手前先读开源实现/文档，不黑盒试错；回答如实区分「已验证」与「推断」，不夸大进展。
- 长耗时任务放后台，不阻塞其它进度，不让用户干等。
- WebUI「美观便捷且支持响应式」；视觉改动先确认。
- 手机妙播元数据 **不含封面**（MIUI `getMediaMetaData` 的 `art:null`），封面靠 `mArt` WebP 转码或设置页手动 URL；**不做**在线匹配封面（已明确否决）。

## 6. 关键文件与代码入口

| 文件 | 作用 |
|---|---|
| `miaird/src/audio/ap2_std/pairing.rs` | HAP transient pair-setup（pin-start → M1–M4，TLV8 tag 0x06/0x07、Flags 0x13=0x10、状态行兼容） |
| `miaird/src/audio/ap2_std/orchestrator.rs:189/202/237/255/269` | 7 步编排 + `push_alac`/`pause`/`set_metadata`/`set_artwork`/`set_progress` |
| `miaird/src/audio/ap2_std/output.rs:26/71/119` | 运行时对接（48k→44.1k→ALAC→AEAD）、`meta_tick` 500ms 元数据/封面/进度 |
| `miaird/src/audio/ap2_std/sender.rs` | Phase 状态机、RTSP 请求/响应、SETUP body、`EncryptedChannel`、`AudioStream::seal_alac` |
| `miaird/src/audio/ap2_std/plist.rs` | bplist00（pre-order 对象表、偏移含文件头） |
| `miaird/src/audio/ap2_std/hap.rs` | SRP-6a-3072/SHA-512、`derive_session_key`(HKDF)、`derive_audio_shk`(SHA-512 前 32B)、M4 校验 |
| `miaird/src/audio/ap2_std/rtsp_crypto.rs` | 加密 RTSP 帧、HKDF 方向 key、1024B 分片 |
| `miaird/src/audio/raop.rs:200/527/618/1038/1305` | 原生 classic RAOP：ALAC 帧编码 / DMAP / connect / write_frames / teardown |
| `miaird/src/audio/classic.rs:16/269/287/310` | classic 输出；`run_native_classic` 与静音保活 `pause_tick`=100ms |
| `miaird/src/miplay/media.rs:514/522/533` | `ap2std://` 目标分支（未带 feature 时 warn 提示） |
| `miaird/src/instance.rs:352` | `host_of` 去掉 `ap2std://` 前缀 |
| `miaird/Dockerfile.p1` | 分层编译 + `ARG CARGO_FEATURES` + bookworm-slim + 静态 ffmpeg |
| `docker-compose.ap2std.yml` | P12 构建 override（`build.args.CARGO_FEATURES: ap2_std`） |
| `docs/plan/architecture-review-and-refactor-plan.md` | 总规划（P8–P13、决策、验收） |
| `docs/plan/phase-p11-record.md` / `phase-p12-record.md` | 阶段记录（P12 含部署坑与 470 根因，待补最新门禁） |
| `docs/plan/p12-ap2-standard-design.md` / `p12-s0-environment.md` / `p12-bplist-golden.txt` | P12 设计、S0 环境事实、bplist 逐字节基准 |
| `docs/plan/calibration.md` | 校准表（progress 单位、音量曲线、P11 补测） |
| `miaird/tests/ap2_orchestrator_e2e.rs` | 7 步 mock E2E（`#![cfg(feature="ap2_std")]` 门控） |
| `.handoff/attachments/p12-real-device-gate-evidence.md` | ⭐ 本轮附件：失败链、部署命令、S0 事实、服务器运行态 |

## 7. 环境与工作流

### 7.1 开发环境需求（跨设备接续时据此检查）

| 类型 | 需求 | 检测命令 | 约束 | 必需 |
|---|---|---|---|---|
| runtime | Rust | `rustc --version` | 本地 1.100 / 服务器镜像锁 **1.83** | 是 |
| runtime | Node + npm | `node -v` | ≥20（构建 webui） | 是 |
| tool | ssh 免密 | `ssh -o BatchMode=yes -o ConnectTimeout=5 Home-PVE-iStoreOS true` | root@192.168.50.2 | 是 |
| tool | Docker（服务器） | `ssh Home-PVE-iStoreOS docker version` | 27.3.1，**无 buildx** | 是 |
| tool | adb | `adb devices` | 手机 `b9106c1`，命令带 `-s` | 是 |
| runtime | Python 3.10 | `"C:/Users/luqijian/AppData/Local/Programs/Python/Python310/python.exe" --version` | 仅 pytest/plistlib 基准 | - |
| tool | ffmpeg | `ffmpeg -version` | 本地 WAV 验证；镜像用 vendor-bin 静态版 | - |
| env-var | ~~`MIAIR_INSTANCES`~~ | 已移除（2026-11-30） | 自动发现桥接为唯一默认；多实例由 mDNS 发现 + `devices.json` 偏好驱动，虚拟 IP 别名实例自挂 | - |
| env-var | `MIAIR_AP2_STD_NATIVE` / `MIAIR_CLASSIC_NATIVE` | `test -n "${MIAIR_AP2_STD_NATIVE:-}"` | 只记名称，值=1 启用原生发送端 | - |

交出方已验证版本：rustc 1.100.0 / cargo 1.100.0 / node 26.13.1 / Python 3.10.6 / Docker 29.9.3（PC）、27.3.1（服务器）；本地 `cargo test --offline` 11 套 **110 passed**（feature 关）、`--features ap2_std` 11 套 **160 passed**。

### 7.2 工作流与环境事实

- 服务器无 `python3`/`getent`/`timeout`；抓包 `tcpdump … & PD=$!; sleep N; kill $PD`；`find` 是 busybox（无 `-printf`）。
- **DNS**：服务器宿主 `/etc/resolv.conf` nameserver=127.0.0.1；容器 **必须 `--network host`** 才有 DNS（bridge 下 `--dns 114.114.114.114` 也失败）。
- 镜像拉取走 `docker.m.daocloud.io` 再 tag；外网下载走 SOCKS5 `socks5://192.168.50.2:7893`。
- **P12 部署一条龙**（详见附件 §4）：本地测试 → commit/push → `git archive | ssh tar -xf` 到 `/mnt/vault/p12` → 合并到 `/root/docker/miair_play` → `docker compose -f docker-compose.yml -f docker-compose.ap2std.yml build miaird` → `docker rm -f miair-p12 && docker run -d --network host -e MIAIR_INSTANCES="P12Test@192.168.50.254@ap2std://192.168.50.2:7000" -e MIAIR_AP2_STD_NATIVE=1 -e MIAIR_WEB_PORT=18082 -e RUST_LOG=miaird=info miair-play:0.3.0`。
- **S0 接收端**：`docker run -d --network host --name sp-ap2b -e ENABLE_AVAHI=1 mikebrady/shairport-sync:5.6.3 --service-type=airplay2 -a P12S0Recv -v -o stdout -p 7000`；日志锚点 `Startup in AirPlay 2 mode, with features 0x401c4a00,0x5c340`、`NQPTP service found`。
- **手机投送（1080×2340）**：`adb shell input swipe 1000 30 1000 900 400` 拉控制中心 → tap 媒体卡投送图标（约 456,673）→ `uiautomator dump /sdcard/w.xml` 现查 `P12Test` 行 bounds（会漂移；行高 2px=隐藏需先 `input swipe 500 1600 500 900 400` 滚动）→ tap 行中心。播放/暂停：`miui.systemui.plugin:id/play` ≈ (672,738)；手机内部状态常与音箱不同步，需按日志判定，常连点两次。
- 投送前先确保音乐在播（`input keyevent 126`），否则手机不发 OPEN；投送失败约 53s 自断并从面板隐藏，需 `am force-stop com.xiaomi.mi_connect_service` 再等约 16s。
- 新增 Rust 依赖（vendor 会挡 `cargo add`）：`mv miaird/.cargo/config.toml{,.bak}` → `cargo add` → `cargo vendor vendor/crates` → 恢复 config → `cargo test --offline` → 同步 `Cargo.toml/lock` + 新 crate 目录。

## 8. 风险与已知坑

- **shairport-sync 5.6.3 只支持 PTP**：NTP 一律 501（`rtsp.c:2658/2660`）。`timingPeerInfo` 只检查存在性、不解析；`timingPeerList` 零引用 → 不要臆造这两个字段。
- **shairport 对 `/pair-setup` 回 `RTSP/1.0 200`**（不是 HTTP/1.1），解析器必须兼容（已修 `45ac651`）。
- **470 认证失败三件套**：TLV8 tag 错（0x08/0x09 → 0x06/0x07）、缺 `Flags=0x10`、缺 `/pair-pin-start`、缺 `User-Agent`/`X-Apple-HKP`。
- **compose build 不传环境变量为 build args**：必须用 override 文件；否则镜像无声无息没带 feature。
- **`docker restart` 不换镜像**：改完必须 `rm -f` + `run`（已踩两次）。
- **`.gitignore` 的 `data/` 会吃掉 vendored crate 的 test data**（`cargo vendor` checksum 失败）：必须 `/data/` 根锚定（`c1e262b`）；`windows-sys` 的 `Win32/Data/` 也需强制入库。
- **默认 feature 的 `cargo test` 会编译 `ap2_orchestrator_e2e`**：必须在测试文件顶部 `#![cfg(feature = "ap2_std")]`（`dd60b73`），否则默认构建红。
- **8899 端口冲突静默失败**：`MiPlay TCP 启动失败` = bind 失败（主容器占 .250/.251/.253），换 `.254`。
- **`select!` 饥饿**：周期性任务用循环外 `interval`，不要在 `select!` 里每次重建 `sleep`（P9/P11 均踩）。
- **`raop_play` stderr 管道死锁**：spawn 即并发读，噪声行过滤。
- **手机投送选行易点错**：妙播面板自绘且行位漂移，必须 `uiautomator dump`/截图现查。
- 服务器内存 3.95GB 敏感：`docker compose build` 期间不要并发其它重任务；遗留抓包进程会拖垮 sshd。
- `vendor/castfabric` gitlink 子模块：工作区 185 处修改不影响主仓，不要 `git add -A` 后自责；`.tmp-*`/`.tmp_alac/`/`pnpm-lock.yaml` 已在 `.gitignore`。

## 9. 附件索引

| 附件 | 内容 | 说明 |
|---|---|---|
| `.handoff/attachments/p12-real-device-gate-evidence.md` | ⭐ **本轮新增**：P8–P12 状态表、测试基线、P12 三个失败→修复链（含原始日志）、部署命令、S0 接收端与 PTP 事实、服务器容器表 | 接手先读 |
| `.handoff/attachments/classic-raop-metadata-forwarding.md` | 第 7 轮：classic RAOP 元数据/进度转发、cliraop `-C` 协议、SHIELD 1250ms 延迟 | classic 链路改动前 |
| `.handoff/attachments/auto-bridge-mapping-evidence.md` | 自动发现/自动桥接/名字透传/映射编辑器、6 个过程 bug | 发现链路排查 |
| `.handoff/attachments/real-frame-facts.md` | 真机帧事实（0x21 协商、UDP 认证 JSON、PES 加密布局） | MiPlay 协议层 |
| `.handoff/attachments/p2-open-mirrorkey-evidence.md` | 可靠选行坐标、Open/SetMirrorKey 抓帧 | 真机投送前 |
| `.handoff/attachments/p4-p6-rust-webui-evidence.md` | P4 纯 Rust + P5 多实例 + P6 WebUI 验收 | Rust 侧改动前 |
| `.handoff/attachments/p7-dual-instance-volume-evidence.md` | 音量/双实例/镜像瘦身 | 历史 |
| `.handoff/attachments/latency-webui-fix-evidence.md` | 白屏/延迟/无声修复、tcpdump 内存事故 | 排查 WebUI/延迟 |
| `docs/plan/*.md` | 规划与阶段记录（架构评审、P10/P11/P12 record、P12 设计/S0/bplist 基准、calibration） | 随项目入库，直接读 |

---

## 设备指纹算法（打包与接收两侧必须一致）

```bash
# 本机（MSYS bash）`uname -s` 返回 "Windows_NT"，小写后即 windows_nt；
# 与 Linux/macOS 侧保持一致：不做额外归一，直接用 uname -s 小写值。
fid_os=$(uname -s | tr 'A-Z' 'a-z')
fid_input="$(hostname)|$(whoami)|$fid_os|$(uname -m)"
if command -v sha256sum >/dev/null 2>&1; then
  fid=$(printf '%s' "$fid_input" | sha256sum | cut -c1-12)
elif command -v shasum >/dev/null 2>&1; then
  fid=$(printf '%s' "$fid_input" | shasum -a 256 | cut -c1-12)
else
  fid=$(printf '%s' "$fid_input" | python3 -c 'import sys,hashlib;print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest()[:12])')
fi
echo "$fid"
```
