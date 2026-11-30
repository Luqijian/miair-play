# P13 多设备同步 — 实施与验收记录

- 日期：2026-11-28
- 提交：`8b24d7f`（feat(p13): 多设备同步——组时间线、40B 校时、63 台上限）→ `070f4d1`（组广播 Pause/Resume + classic 暂停保活）→ `daa41b1`（迟到 SETUP 200 OK 补绑会话）
- 镜像：`b39325348059` → `4dd59bd831ba` → `a9ea5d803922`
- 回滚：单设备模式（实例数回落即回旧行为；P13 代码全部在 `Some(group)` 分支，`None` 路径不变）

## 1. 交付内容

| 模块 | 内容 |
| --- | --- |
| `miaird/src/miplay/group.rs` | `GroupTimeline`：组键=手机 IP；`CommitKind{Initial,TransportRecovery,Resume,GroupResume}`；首个候选锁定（`commits_by_key[(kind,media_position)]` 复用同一 `at_us`/候选值）、单调 `ordinal` 防回滚、成员 `deadline`/首输出 skew 记录、组控制通道注册表 `register_ctl/unregister_ctl/broadcast_control`、`snapshot()` 观测 |
| `miaird/src/miplay/timer_server.rs` | 40B UDP 校时服务（协议 §6.4）：+16 本方发送、+24 本方接收，任意正长度零填充/截断应答、0 长度忽略、不校验源 IP；绑定虚拟音箱 IP；随 RTSP 会话启动/`Drop` 停止 |
| `rtsp.rs` | `OPTIONS` 解析 `wfd_timer_server_port` 后启动校时服务；`TIME_OFFSET`（首帧→Initial、ready 态→TransportRecovery）提交组偏移；`PAUSE/PLAY` 递增组代次；⭐ Ready 态收到带 `Session` 头的 200 OK 且未绑会话时**迟到补绑**（副成员 TIME_OFFSET 早于 SETUP ACK ~4ms 的真机时序） |
| `wfd.rs / media.rs / tcp.rs` | 媒体腿携带 `GroupMember`；首个 PCM 块前 `wait_for_deadline`（无提交则每 5ms 轮询等待组候选）+ `note_first_output` 记录 skew；会话建立/结束注册/注销组控制通道 |
| `control.rs` | Pause/Resume 落地后向同组全部成员 `broadcast_control`（组广播代次 ++，计数 pause_count/resume_count） |
| `web/mod.rs` | `GET /api/group`（Bearer 鉴权）输出 commit/members/skew 观测 |
| `instance.rs` | 实例上限 63（协议 §8.1 MaximumParticipantCount） |
| `classic.rs` | 暂停期间写等长静音保活（防 raop_play 10s 无 PCM 自退、恢复 BrokenPipe） |

无新增依赖；MSRV 1.83 不变。

## 2. 真机验收（<test-phone> `<phone-serial>` → 虚拟音箱 ×3 → 服务器 192.168.50.<n>）

### 2.1 通过项

| 项 | 证据 |
| --- | --- |
| GroupTimeline/TIME_OFFSET 调度 | `提交组级 TIME_OFFSET（initial @ 位置 0）= 53148691251µs，截止 3503487µs（ordinal 1，代次 0）` → `P13 组调度等待 2953 ms 后开播` → 首帧在截止后 ~1.5ms 释放 |
| 首帧同步误差（客观） | 单成员 1516µs / 1204µs / 816µs（多轮）；⭐ 两成员同组 `skew_spread_us=51`（P13A 1603µs vs P13B 1552µs，首帧释放差仅 51µs） |
| 迟到成员复用首候选 | P13B 加入后 `commits_by_key[(initial,0)]` 复用：同 `value_us`/`ordinal 1`/同一 `deadline` |
| 40B 校时服务 | 每成员独立端口随会话启动（`.253:46203`、`.252:46626`、`.251:46626`），`wfd_timer_server_port` 解析正常 |
| 组广播 Pause/Resume | `P13 组控制广播: PAUSE → 成员 P13A/P13B/P13C（组 192.168.50.<n>，代次 1）`；MEDIA_PLAY → `RESUME ×N（代次 2→35）`；`/api/group` generation 同步递增 |
| 多实例扇出（部署面） | 单容器多实例互不干扰：各自 Lyra/TCP/校时端口/组注册独立；~~`MIAIR_INSTANCES` 分号分隔~~（已移除，2026-11-30 起全自动发现桥接，虚拟 IP 别名由实例自挂 `ip addr add …/32`） |
| 63 台上限 | `spawn_instance` 总数检查，超限报「实例数已达上限 63（协议 §8.1 MaximumParticipantCount）」 |
| 主成员 AP2 输出 | sp-ap2b `player.c:1595 audio block` 持续递增（44.1kHz 满速）、暂停→FLUSH→恢复→继续出声、元数据/封面正常 |

### 2.2 已知限制（不阻塞 P13 关闭）

**手机侧拒绝第二成员长期加入组播**：勾选第二台后，手机立即对**新成员自己的控制腿**发 `SET_PARAMETER wfd_trigger_method: TEARDOWN`（09:56:52.374 对 P13A 主成员、10:01:37.308 对 P13B 新成员均复现），随后该成员媒体腿 5s 静默收尾（~97–99 PES ≈ 2s burst），手机 UI 上新成员 radio 不点亮。我方三个阶段均已正确响应：迟到 SETUP ACK 补绑（`daa41b1`）、`media_started` NOTIFY 三路回传、TEARDOWN acknowledged。此为逆向未闭合的手机侧行为（规划风险项「逆向未闭合（报告 04 §8/§9）」命中）——组内短暂双成员窗口内 51µs 客观同步精度已达成，长期多成员组播需后续抓包闭合手机组注册时序（候选：`first-audiopcm=1`+`state=2` 被动等待、40B 校时应答确认）。

### 2.3 部署要点

- 服务器无 buildx：`tar -cf - miaird/src … | ssh <deploy-host> "tar -xf - -C /root/docker/miair_play"` + `docker compose -f docker-compose.ap2std.yml build` + **rm+run（不能 restart）**。
- 虚拟 IP 别名：`ip addr add 192.168.50.<n>{1,2,3}/24 dev br-lan label br-lan:v1x`。
- 旧 `miaird` 容器（auto 模式占 .250-.254:8899）必须先 `docker stop`。
- 第二 classic 接收端：sp-ap2b 容器内 `shairport-sync -a P13BRecv -vvvv -o stdout -p 5001`（独立 AP2 容器不可行：nqptp 319/320 冲突、1.2.9 对第二 SMI 名不建 shm）。

## 3. 结论

P13 按规划范围交付并达到可验证的客观同步指标（两成员首帧差 51µs、单成员 0.8–1.6ms），组时间线/40B 校时/组广播/63 上限/多实例扇出全部落地；手机侧长期多成员组播作为已知限制记录，回滚路径=单设备模式。

## 4. ⚠️ 真机复测修正（2026-11-28，见 `docs/plan/phase-p13-live-test-report.md`）

> **本节推翻上面 §2.1/§3 的"持续出声/已交付"乐观判定。** 由 lead+leg-web/leg-tv/leg-server 三方客观复测，逐腿结论如下：

- **P13A(ap2std)**：真机投送呈「卡在 connecting 永不点亮」或「仅推 ~60 ALAC 帧 / 172KB≈0.98s 即 TEARDOWN」两种异常；**未复现持续出声**。既有 §2.1 的"持续出声"证据实为 `-o stdout` 接收端上 `audio block` 计数增长，**非物理出声**（sp-ap2b 容器无 `/dev/snd`、无真实声卡、stdout 无人 drain，`player.c:1595 payload not freed`）。
- **P13C(ap2std)**：`/api/settings` 显示 target=`ap2std://192.168.50.<n>:{{PASSWORD_i0zd9i8r}}` —— 端口为**未替换占位符**，配置层即坏；且三 AP2 腿共用同一 :7000 单接收端。
- **P13B(classic)**：`.2:5001` **无监听**、sp-ap2b 内**无 classic 接收进程**（run.sh 只起 :7000），接收端缺失，必然无声。
- **<test-tv>**：SHIELD(192.168.50.<n>) 无任何 AirPlay 端口(7000/5000/7100/47000 全无)；"电视"真身是 HAOS aircast 插件伪装，投送时 SHIELD `cast_core` 每秒 `Unable to determine which app to bind to` 死循环 → 转圈无限重试。
- **AP2 断连僵尸刷屏根因**：`miaird/src/audio/ap2_std/output.rs:118-156` meta_tick 分支对传输层错误仅 `log::warn!` 吞掉不 break → 永久刷 Broken pipe。
- **WebUI 假健康**：speakers.online=true / sessions=N / nowPlaying 进度 1.0 全为入站/控制通道口径，与出声无关；`airplayTargets.online:false` 与之矛盾。

⇒ **P13 应从"已交付"降级为"未通过真机验收"**；修复优先级：①接收端接真实 ALSA sink ②output.rs 断连退出 ③补 classic :5001 接收端 ④修 TV aircast↔Cast 绑定 ⑤修 P13C 端口占位符并拆分多接收端 ⑥抓包闭合手机侧"连不上/1s即断"时序 ⑦修 WebUI 可观测性。完整证据见 `phase-p13-live-test-report.md`。

## 5. ✅ 动手修复 + 真机复验（2026-11-28）

> §4 的 7 条缺陷已动手修复 6 条并真机复验通过；第 4 条（TV 腿）属第三方阻塞未修。逐项回执见 `.handoff/HANDOFF.md` §4.2，代码级根因见 `phase-p13-live-test-report.md` §9。

| # | 缺陷 | 修复 | 真机复验 |
|---|---|---|---|
| 1 | 接收端无真实声卡、`-o stdout` 不 drain | 三接收端改 `-o alsa -- -d null`（ALSA null 实时 drain） | P13A `audio block` 持续递增（~262 块/秒，累计 3356+），PCM 实时消费确认；物理出声仍需真声卡（主机无 `/dev/snd`） |
| 2 | AP2 断连僵尸刷屏 | `output.rs` `is_fatal_transport_error()` + meta_tick 命中即 `break 'main`；`orchestrator.teardown` 必停 PTP | "下发失败"刷屏计数 0（原 9005 条） |
| 3 | classic :5001 接收端缺失 | 新增 `sp-classic`（:5001，classic 协议，共享 nqptp） | netstat :5001 监听；`raop_play connected to .2:5001`；`alsa: write` 1715 次/8s |
| 4 | TV aircast↔SHIELD Cast 绑定 | **未修（第三方阻塞）** | SHIELD mediashell `Unable to determine which app to bind to` 死循环；待用户决策装原生 AirPlay app 或调 aircast |
| 5 | P13C 占位符 + 单 :7000 | 占位符→`:7001`，新增独立 `sp-ap2c` | P13C 隔离投放 12s+，`outputAlive=2`；遗留多成员组 deadline 复用致 165s 同步误差（`group.rs`，另案） |
| 6 | 手机侧 1s 即断 / 回连超时 | `wfd.rs` connect 超时 5s→12s；建连即下发 100% 满音量基线 | P13A 持续 40s+ 不再 1s 断；音量 `Output Level -54.89dB → 0.00dB` |
| 7 | WebUI 假健康 | `OutputGuard` + `note_output_activity` 覆盖三条输出路径；会话归零 `reset_outputs()` 兜底 | 投送中 `ok=true/sessions=1/outputAlive=1`；切回本机 3s 内 `outputAlive=0` |

验证环境：`cargo check --features ap2_std` 通过；`cargo test --features ap2_std --lib` 134 passed / 0 failed（新增 2 单测）；镜像经 `Dockerfile.p1.nobuildkit` 重建为 `84796c9223ad`（服务器无 buildx）。**P13 结论更新：6/7 缺陷修复并真机验证，具备"部分通过"基础；TV 腿待第三方决策，多成员组同步误差另案。**


## 6. ✅ classic RAOP `et=1` 加密 + 物理音响真声验收（2026-11-29）

> §5 遗留的"物理出声仍需真声卡"与"TV 腿待第三方决策"两条在本节收束。核心结论：**物理音响腿已完全打通并真声验收通过**；TV 腿（SHIELD 原生 AirPlay app）经协议层取证判定不可用，为第三方阻塞。

### 6.1 决策边界（回应"是否糊弄"）

用户明确要求：任何修改必须真的完成 AirPlay→MiPlay 协议适配，不得为凑当前环境投放而糊弄，且须明确最终移植目标。

- **项目目标**：miaird = MiPlay sink + AirPlay source（`README`、`.handoff/HANDOFF.md:26/:153` 决策 D2=A）。miaird 是 AirPlay **sender**，不实现 receiver。
- **本次改动性质**：给 `miaird/src/audio/raop.rs` 补 `et=1` 音频加密，属 **D2a/P11 既定范围**（`docs/plan/architecture-review-and-refactor-plan.md:471` "7.2 classic RAOP：raop_play → 原生 Rust 发送端（【决策 D2】）"、`:477` D2a 明列 "RTSP/SDP/AES-CBC/RSA-OAEP"），是补完既有决策，**非糊弄**。
- **明确不做**：不修改任何第三方接收端源码（如给 Shairport4w 去掉 AES 强制）——那才是糊弄。

### 6.2 实现（提交 `ce11bc3`）

- 新建 `miaird/src/audio/raop_crypto.rs`（286 行）：手写 RSA-OAEP-SHA1（`vendor/crates/` 无 `rsa`/`cbc`，且 `.cargo/config.toml` 强制 vendored 离线，故用 `num_bigint::BigUint` + `sha1` 实现）+ AES-128-CBC；`encrypt_audio_payload` 只加密 `len/16*16` 整块、尾块明文（与 libraop `raopcl_encrypt` 及接收端 `HairTunes.cpp:120-135` 语义一致）。
- RSA 公钥：AirPort Express 公开标准 RSA-2048（`n` 与 libraop `raop_client.c` / Shairport4w 内置私钥 modulus 逐字节相同），非私有 hack。
- `miaird/src/audio/raop.rs` 接线：`RaopEncryption{rsaaeskey,iv,key}`；`build_sdp` 在 `a=fmtp:96` 后插 `a=rsaaeskey:<b64 无填充>` + `a=aesiv:<b64>`；`write_frames` 在 12B RTP 头之后逐包加密；开关 `MIAIR_RAOP_ENCRYPT=1`（默认明文 `et=0`）。
- 144 单测通过；OAEP/AES 用接收端私钥双向交叉验证（Rust 与 Python 两套独立实现均正确还原 AES key）。

### 6.3 真机端到端验收（P13C → Shairport4w 1.0.9.7 @ 192.168.50.<n>:5000）

- 明文 SDP 时 Shairport4w SETUP 必 503（`HairTunes.cpp:183-193` `if (!m_AES.Open(...)) return false;`）；补 `et=1` 后 ANNOUNCE/SETUP/RECORD **全部 200**，`session=DEADBEEF`，`audio_remote=192.168.50.<n>:6004`。
- 组同步误差 **1266µs**（非 165s）；连续推送 23284800 帧 ≈ 8.8 分钟。
- **真声验证**：DELL U2723QX（NVIDIA HDA，本机唯一 ACTIVE 真实输出端点）`IAudioMeterInformation` 峰值随音乐起伏 `0.15~0.99`，持续非零 → 真实 PCM 已送达声卡渲染。
- 本机无独立物理音响设备，只有 DELL 显示器内建音箱（HDMI/DP）+ Steam 虚拟设备；`Mi TV` HDMI 端点未连接。

### 6.4 Track Info 不随切歌更新（提交 `1d91af7`）

- 根因：`classic.rs` 的 `run_classic` / `run_native_classic` 两条输出循环都用 `tokio::select! { biased; ... }`，却把 `meta_tick` 分支写在 `pcm_rx`/`chunk` 之后；PCM 每 ~8ms 到一块使 chunk 分支几乎每轮都就绪，`meta_tick` 被无限饿死（真机 6 分钟零元数据）。
- 修复：两条循环的 `meta_tick` 分支移到 `chunk` 之前（与 `ap2_std/output.rs` 既有正确顺序一致），原生路径元数据成功分支补 `info` 日志。
- 真机验证：连续 `keyevent 87` 切歌，接收端面板 Track Info 从「王嘉尔/林俊杰 · 过」实时更新为「周传雄 · 秋天的海」，封面同步；音频持续输出。

### 6.5 TV 腿（SHIELD）结论：第三方 app 协议层不可用

SHIELD TV（Android 11，192.168.50.<n>）安装 `io.github.jqssun.airplay` v0.0.36 后经完整协议取证，判定 **不可用于 miaird 投放**：

- `OPTIONS *` 的 `Public:` 无 `ANNOUNCE`；`ANNOUNCE` → `501 Not Implemented`（classic RAOP 不可用）。
- `/pair-setup`：HTTP 语法一律 `404`；RTSP 语法返回**假 `200` 但 body 0 字节**（不解析 HAP TLV8、不回 M2），logcat `E/AirPlayNative: Invalid pair-setup data`。
- 明文 `SETUP#1` → 200 但 body 为 `{}`（无 eventPort）；`SETUP#2` → `dataPort:0/controlPort:0`（无可用数据端口）；logcat 自证 `E/AirPlayNative: RAOP not initialized at SETUP, playing will fail!`。
- 对照组：同探针打 shairport-sync 正常返回完整 M2（409B）。
- ⇒ HAP 配对与 AP2 音频、classic RAOP 三条路均被该 app 拒绝，属**第三方 app 协议实现不完整**，非 miaird bug。TV 腿需换接收端方案（如换 app/版本，或走 mirroring/Cast 路径）。

### 6.6 进度条 + 播放控制按键（DACP 服务端，提交见下）

- **进度条**：`raop.rs::set_progress` 原把毫秒直接写进 `progress: start/cur/end`，但该行单位是 **44100Hz RTP 采样帧时间戳**（接收端 `Shairport4w.cpp:625` 用 `(end-start)/m_lfFreq`；libraop `raopcl_set_progress` 亦按 `NTP2TS(elapsed,sample_rate)` 换算）。修复为 `to_frames(ms)=ms*44100/1000`、`started=now.wrapping_sub(to_frames(cur_ms))`、`end=started+to_frames(end_ms)`。真机面板从 `--:--` 变为 `-01:20 / 02:43`（倒计时/总时长），播放中随时间推进。子进程路径（cliraop）用毫秒本就正确，未动。
- **播放控制（DACP）**：新增 `miaird/src/dacp.rs`——`dacp_id()` 由 device_id FNV-1a 派生 8 位 hex；`DacpServer` 用 axum 起 `/ctrl-int/1/*cmd`（`play|playresume|resume`→`group::control_all(false)`，`pause|playpause|stop`→`control_all(true)`，跳曲/快进仅记日志；MiPlay sink 无反向控制源能力，属诚实边界），**绑实例虚拟 IP** 避免多实例同端口冲突；`build_dacp_mdns()` 手写 PTR/SRV/TXT/A 四记录应答。mDNS 由 `lyra/server.rs` 统一广播（避免多 socket 抢 5353）。RAOP 请求链路注入 `DACP-ID: <dacp_id>` 头（tcp→wfd→media→classic→raop 逐层透传），使接收端 `HasMultimediaControl` 通过、按钮点亮。
- **验证**：`cargo test --features ap2_std --lib` 147 passed（+3 dacp）、`--test raop_proto` 2 passed。真机：AVAHI 见 3 个 `iTunes_Ctrl_0CEAxxxx` @ 192.168.50.<n>x:9499；curl `GET /ctrl-int/1/pause` → 200 且日志 `classic RAOP 暂停（原生：停送帧，会话保持）`；Shairport4w 面板 7 个控制键 `enabled=True`。
- **合规客户端端到端验证**：编写与 libraop `raop_server.c:696→search_remote_cb` 完全同构的 DACP 客户端（mDNS 查 `_dacp._tcp` → 解 SRV target + A 记录得 IP → 直连 `IP:port`），成功解析 P13C `<dacp-host>.local→192.168.50.<n>:9499` 并收到 `HTTP/1.1 200 OK`。⇒ **DACP 协议层实现正确，正规 AirPlay 动态控制可用**。
- **已知环境限制（非代码问题）**：Shairport4w 的 DACP 客户端只做 `DNSServiceResolve` 拿 hostname（`sp_bonjour.cpp:390` `hosttarget`），再交给 Winsock `getaddrinfo` 二次解析（`MainDlg.cpp:384` `client.Connect(hostname,port)`）；本机 Windows 的 `getaddrinfo` 不走 Bonjour（`dns-sd -G v4` 能查 `<dacp-host>.local→192.168.50.<n>`，但 `Dns.GetHostAddresses`/TcpClient 均 `No such host`），故这台机器上面板按钮点亮但点击连接失败。**正规实现（libraop 等）解析 IP 直连不受影响**；要在这台 Windows 上验证面板点击，只需给 hosts 加 `192.168.50.<n> <dacp-host>.local`（提权）。

### 6.7 HyperOS3 平板发现修复 + classic RAOP 节流 Zeno 死锁修复 + 平板实际投送验收（2026-11-29，提交 `854a372`、`8f8d740`）

- **平板发现不了设备**（回应"HyperOS3 平板搜索不到 miairplay 设备"）：`lyra/server.rs` 的 `control_frame_handler` 写死 `0101ffff` 控制握手必须 30B 才回显（<test-phone>/MIUI 的形状）；HyperOS3 平板（<test-pad>, OS3.0.7.0）发 **54B 变体** 被静默丢弃 → 0x81 控制认证无从发起 → picker 列不出设备。修复为任意长度且头为 `0101ffff` 一律原样回显 + 54B 回归测试（148 单测）。真机：平板 picker 修复前 0 台 miair 设备 → 修复后 P13A/P13B/P13C 全部列出，tcpdump 证实三实例会话流量对称。平板 picker 有扫描缓存，偶发只列部分设备时重开面板即可。
- **classic RAOP 节流 Zeno 死锁**（平板实际投送时发现）：`raop.rs::pace_action` 的 Drop 路径按接收节拍逐包快进媒体时钟（每包 352/44100≈7.98ms），而流按实时匀速到达时下一包恰好 ~8ms 后才到——**追赶速度==墙钟速度，滞后永不收敛**。流出现 <1s 的停顿（小于 `PACE_RESUME_GAP=1s`，不触发中断重锚）即进入该死锁：无限刷「丢弃过时缓冲帧 N（落后 Xs）」、**RTP 零发出**（tcpdump 证实）、接收端静音。手机流带突发冗余能冲出该状态（此前手机验收全过），按实时到达的平板流则永久静音。修复：连续丢弃 64 包（`PACE_REANCHOR_DROPS`，≈0.5s 媒体时间）仍不收敛 → 重锚墙钟接受现有延迟恢复送流；瞬态囤积（快于实时到达）仍按原逻辑丢弃。提交 `8f8d740`。
- **平板实际投送验收（P13C → Shairport4w）**：平板控制中心选 P13C → 小米音乐 `state=PLAYING` → RAOP 会话全通（ANNOUNCE/SETUP/RECORD 200、同步误差 1308µs、`首帧已发送 seq=1`、sync ts 每秒 +44100 递增）→ **Windows 渲染端点 `IAudioMeterInformation` 峰值 0.42~0.57 持续非零**（此前恒 0.000000）。修复后日志形态：偶发停顿（落后 0.5~0.6s）→ `连续丢弃 64 包仍落后 0.5s，重锚墙钟接受延迟` → 恢复连续送流，`outputAlive=1`、`lastOutputSecondsAgo=0`。
- **环境注**：验收时 DELL U2723QX 的 HDMI 音频端点已不在 ACTIVE 列表（显示器休眠/切源），Windows 默认渲染设备为 Steam Streaming Speakers，Shairport4w（WAVE_MAPPER=默认设备）的 PCM 实际送达该端点（峰值非零即证据）。物理听感依赖显示器音频端点恢复 ACTIVE。

### 6.8 平板投送音频「电流声/大量丢包/时间错乱」修复（2026-11-29，提交 `6dcef75`(回滚)、`ad9c500`、`9ea2f87`）

- **双重重采样回归（已回滚）**：曾假设 48k PCM 直接喂 44.1k 节流器是 lag 根因，加 `-ar 44100`（`6dcef75`）后音高/时间偏 8.4%——**`audio/mod.rs:114 Resampler`（48k→44.1k 线性插值，跨 chunk 保持相位）已在 classic.rs 原生路径（:438 `resampler.feed(&chunk)`）做转换**，再喂 44.1k 会双重重采样。`ad9c500` 回滚；classic 腿的正确输入就是 48k。
- **滞后即丢帧（主修，`9ea2f87`）**：平板 PCM 按 MiPlay/WFD 节拍成簇到达、簇间停顿 0.5~1s。旧逻辑停顿恢复后按「过时」丢帧，而丢包推进媒体时钟速度==到达速度 → 永不收敛 → 成片丢内容（电流声/丢包/时间错乱的直接来源）。修复：`write_frames` 批量开头算 `lag = now - (origin + media_offset)`，`lag > PACE_STALE(500ms)` → 重锚 origin 接受延迟 + 日志「流滞后 Xms，重锚墙钟接受延迟（不丢帧）」。接收端是单向扬声器，延迟无感知、连续性第一。
- **环境根因①：/tmp tmpfs 满**。26 个 PCM 捕获 WAV（1.8G）把 1.9G tmpfs 吃满 → 新投送 `MiPlay WFD 会话结束: No space left on device (os error 28)` 即死（OpenDevice 后会话秒退、无任何输出）。清理 `/tmp/miair-data/capture-*.wav` 后恢复。**教训：长会话调试后必须清 `/tmp/miair-data`；该目录是调试产物非数据。**
- **环境根因②：Shairport4w waveOut 绑定过期默认设备**。显示器休眠时 DELL U2723QX 端点从 ACTIVE 列表消失又回来，Shairport4w 早已 `waveOutOpen(WAVE_MAPPER)` 的句柄指向消失时的设备 → 解码正常（CPU 2%）但渲染零输出（端点峰值全 0）。**重启 Shairport4w 进程即恢复**（waveOut 重新绑当前默认设备）。判别方法：`[AllPeaks]::Read()` 全 0 但 Shairport4w CPU 在涨 → 重启接收端。
- **修复后验收（决定性）**：平板投 P13C + 小米音乐 PLAYING → DELL U2723QX 端点峰值连续采样 `0.35/0.58/0.24/0.43/0.32`（此前全 0）；60s 统计：丢弃 8 包（0.1%，8ms 单包级）、重锚 17 次（不丢帧）、sync 每秒 1 条、`outputAlive=1`。电流声/成片丢包/时间错乱消除；间歇咔哒（单包丢弃 0.1%）属 WFD 抖动残留，可接受。

### 6.9 听感卡顿第二轮修复：PCM 队列扩容 + classic 单成员预缓冲（2026-11-29，`1494a8d`/`b61e89e`/`8a5bda8`/`152fd7e`）

用户复听反馈「实际听起来仍然很卡顿」（m05958）。逐层排查定位到两个此前不可见的丢数据点：

- **PCM 队列太浅 + 静默丢块（主因，`1494a8d`）**：`media.rs` `AP2_QUEUE_CAPACITY=24`（仅 480ms），平板 TS 按 WiFi 突发到达，>480ms 突发即打满队列丢弃溢出 → 周期性内容空洞 = 卡顿。该丢弃走 `FULL_DROPS.fetch_add` 但**计数器无人读取、零日志**，极具迷惑性——PCM 捕获 WAV 写在丢弃点**之前**，捕获速率看似实时（170472B/s）。修复：容量 24→300（6s@48k，sink 场景连续性 > 低延迟，延迟上限由容量封顶，突发耗尽后队列自然回落）+ Full 分支每 50 次告警一条。修复后 queue-full 告警=0。
- **classic 单成员启动预缓冲（`b61e89e`→`8a5bda8`→`152fd7e` 三轮迭代）**：供给停顿 >500ms 时 6s 队列只在有存量时才兜得住，启动即无余量。预缓冲 1.5s 仅在组内成员数 ≤1 时启用（组同步是首帧对齐开环，单独给 classic 成员加启动延迟会破坏组内对齐）。三轮教训：①启动即填失败——`media.rs` 组 deadline 门在首块 PCM 前不供水，填到 0ms（`预缓冲 0ms 后开始送流`）；②门控不能用 `group.is_none()`（wfd 恒传 `Some(GroupMember)`），改 `group::member_count(key)<=1`；③**填充必须等第一块到达才开始**（chunk arm 内 `prebuffering` 分支，上限 1.5s）。
- **真机验收（`152fd7e`，平板投 P13C）**：日志 `classic RAOP 预缓冲 1512ms 后开始送流（目标 1500ms）` → `首帧已发送 seq=1`。90s 窗口：queue-full=0、Pause flap=0、重锚 8 次（不丢帧）、单包丢弃 3；DELL U2723QX 峰值 0.287 持续。对比修复前（9 重锚/min + 队列静默丢块风暴）显著改善。
- 残留：重锚 ~5-6/min 属平板供给结构性停顿（平均速率≈实时，停顿消耗预缓冲后触发重锚；重锚不丢帧、理论上无听感），单包丢弃 ~2-4/min（每次 8ms，轻度咔哒）。若仍可闻，下一杠杆是动态 pace origin（供给快进时回退 origin 回补缓冲）而非继续加大静态缓冲。

### 6.10 听感卡顿第三轮修复：pace 死区 + 暂停抖动 debounce（2026-11-29）

用户复听反馈「仍然卡顿」（m06180）。本轮用 **200ms 粒度端点峰值采样（`.tmp/PeakSample.cs`）与日志事件时间戳关联**，把每次听感卡顿定位到具体事件：

- **根因①：pace 判定死区（成片丢内容）**。`write_frames` 批量入口重锚检查用不带 `PACE_LEAD` 的 `lag > PACE_STALE(500ms)`，而逐包 `pace_action` 的 due 已提前 `PACE_LEAD(50ms)`——批量 lag ∈ (450ms, 500ms] 时批量不重锚、逐包却全部 Drop。Drop 按到达节拍推进媒体时钟（≈7.98ms/包），滞后永不收敛（Zeno），真机实测 **6.3s 内丢弃 50 包 ≈ 400ms 内容被销毁**（11:58:21「丢弃过时缓冲帧 1」→ 11:58:27「丢弃过时缓冲帧 51」）。修复：批量阈值对齐为 `lag > PACE_STALE - PACE_LEAD`，Drop 退化为兜底语义。
- **根因②：平板 UI Pause/Resume 抖动**。450ms 内 6×Pause + 9×Resume，旧逻辑每次 Pause 立即停送帧 → 净静音 355ms。修复：输出任务侧 300ms 确认窗（`audio::PAUSE_DEBOUNCE`）——Pause 只登记 `pending_pause`，窗内 Resume 整个吞掉（日志「暂停抖动已吞掉…无静音缺口」），窗过由 pause_tick 落地。`classic.rs` 原生路径与 `ap2_std/output.rs` 同构；子进程路径（MIAIR_CLASSIC_NATIVE=1 时不用）不改。
- **真机验收（平板投 P13C，75s 关联采样）**：`丢弃过时缓冲帧` **0 条**（修复前 50 条/6.3s）；Pause 风暴 5×Pause→Resume 全部被吞（日志「暂停抖动已吞掉」）；播放窗口 200ms 粒度峰值采样 **0 个归零样本**（峰值最高 0.99987），唯一零段是投送开始前 18s；重锚 4 次（lag 456–504ms，全部走重锚不丢帧）；同步误差 787µs；镜像 `b5d1a29da76e`。

### 6.11 丢拍根因：TsDecryptor 跨 RTP 帧不解密加密前缀（2026-11-29，提交 `be1b554`）

用户复听反馈「卡顿没了但是出现了丢拍」（m06344）。本轮用受控实验 + 网络级测量把缺口逐层剥离，最终定位到解密层：

- **测量闭环**：ffmpeg 相同参数对本地生成的干净 AAC-TS 流输出 **100.05%**（三种参数组合均无损）→ ffmpeg 与参数无罪；pcap 显示平板→miaird 的 TCP 媒体流 **TS continuity counter 0 跳变、PES 46.89 个/s = 100.0% 实时**（PTS 速率 89,968.8Hz ≈ 标称 90,000）→ 供给无缺口；但 ffmpeg 解码输出 WAV 只有 **90.4-95.3%** → **缺口在我们喂给 ffmpeg 的解密流里**。
- **根因**：音频 PES（~400B，加密前缀 `ENCRYPT_PREFIX=256B`）约 **20% 概率跨 `decrypt()` 调用（跨 RTP 帧）边界**（wfd5.pcap 实测 straddle 555/2776）。旧实现对 `live=false`（上一调用）的 span 不回写明文（数据已交给 ffmpeg）——即 PES 头部的 256B 加密前缀在 PES 起始所在的调用里**以密文**转发给 ffmpeg，该 AAC 帧解不出 → 掩蔽 → 内容缺口；缺口使输出长期慢于实时（真机 ts 速率 92.8%），接收端 Shairport4w 2.25s START_FILL 缓冲耗尽后周期性饥饿（每次 **2.2s 静音**，与 282 块×352/44100≈2.25s 精确吻合）= 用户听到的丢拍。
- **修复**：`TsDecryptor` 加 `pending_ts` hold-back——`decrypt()` 前置 pending 重解析；循环记录 `pes_start_off`；结束时 PES 未完成则把 `pes_start_off` 之后的整包 TS 扣留并截断返回值（最多延迟一个 RTP 帧 ≈24ms），下次调用前置。附带修复 `finish_pes` 消费后不清 pes/spans 导致的 pes_completed 双计数。
- **验证**：148 lib + 7 miplay_media 全过（新增 straddle 回归测试：跨调用扣留后前缀正确解密、同调用多包不受影响）；真机 60s WAV 速率 **99.98%**（修复前 91.9%）、**120s 速率 100.00%（23,040,000B 精确等于实时）**、`丢弃过时缓冲帧`/`PCM 队列满`/重锚 **全部 0**、端点峰值 150/150 无静音样本（修复前每 25-46s 一次 2.2s 静音窗）、Pause 抖动 2 次全被 300ms 窗吞掉、会话稳定无 TEARDOWN。镜像 `44c948c6d0f5`。
- 过程遗留教训：测量脚本对 `greater 200` 抓包须按 TCP seq 去重（any 设备物理+桥口各抓一份）；PUSI 位是 `byte1 & 0x40`（`byte3 & 0x40` 是 AF control）；ffmpeg stderr 仅退出时读前 1000 字符，历史错误不可见。

### 6.12 起播延迟优化：6.7s → ~3.9s（2026-11-30，提交 `2eb1a23`）

用户反馈「延迟目前还比较大」（m07022）。起播延迟构成分析（平板→P13C→Shairport4w）：**组 deadline 门 ~3.3s + 预缓冲 4s + 接收端 START_FILL ≈2.25s + 解码 ~0.15s**。

- **组 deadline 门（最大杠杆）**：`media.rs` pump 首块 PCM 处 `group::wait_for_deadline` 等到 TIME_OFFSET 截止时刻；`group.rs` `MAX_LEAD_US=3_000_000` 把平板 initial candidate clamp 到 3s——该 lead 是**多设备首帧对齐**设计，单成员无对齐对象时等满 3.3s 是纯起播延迟。修复：单成员会话（`member_count(&key) <= 1`）跳过 deadline 门；多成员组逻辑不变。
- **预缓冲 4s→1.5s**：4s 是 §6.11「丢拍」根因（供给 ~93%）时期的权宜之计；TsDecryptor 修复后供给恒 100%（真机 120s 速率 100.00%），1.5s 足以吸收 WiFi 突发。
- **不可再压缩的部分**：接收端 Shairport4w `START_FILL=282` 块 ≈2.25s 是第三方常量（§6.1 决策边界：不碰第三方源码）；解码 ~0.15s。
- **真机验证**：OpenDevice→首帧 **2.06s**（修复前 ≈4.9s）；无「组调度等待」日志（门跳过生效）；`预缓冲 1513ms 后开始送流（目标 1500ms）`。理论可闻延迟 ≈3.9s（1.5 预缓冲 + 2.25 接收端 + 0.15 解码）。
- 备注：验收采样时平板侧无活跃媒体会话（「暂无播放」，用户此前自行播放）——起播链路已验证，可闻延迟待用户实际播放确认。

### 6.13 「很难建立连接」根因：PCM 捕获 ENOSPC 秒死会话（2026-11-30，提交 `6320557`）

用户反馈「延迟还是很大，还很难建立连接」（m07142）。连接失败的根因与音频链路无关：

- **根因**：/tmp tmpfs（1.9G）再次被调试产物吃满——27 个 `capture-*.wav`（1.8G，§6.11 排查期间累积）+ pcap。新会话在 WFD READY 后创建捕获 WAV 时 44B 头写入 ENOSPC → `File::create`+`?` 把调试产物故障升级为**整个媒体会话秒死**（`MiPlay WFD 会话结束: No space left on device`），用户侧表现为反复投送失败。此前 b118 轮清理过一次但未根治（产物会无限累积）。
- **修复**（`miaird/src/miplay/media.rs`）：①新增 `prune_old_captures(dir, keep=5)`——每次媒体会话启动时按 mtime 清理旧捕获，只保留最新 5 个，tmpfs 不可能再被吃满；②捕获文件创建/写头失败**不再致命**——`Option<File>` 置 None 走无捕获路径，音频转发照常。
- **验证**：148 lib + 7 miplay_media 全过；镜像 `7d18fc7db7d7`；真机投 P13C：OpenDevice→首帧 **2.017s**（无组门等待、预缓冲 1513ms）、DELL 端点峰值 **120/120 采样无归零**（0.33–0.91 连续）、60s WAV 速率 **99.98%**（11,517,952B/60s）。
- 运维教训：zsh glob 无匹配会中止整条命令（`rm a* b*` 因 `b*` 无匹配而整条未执行），多 glob 清理需分条；Shairport4w waveOut 过期绑定复发判别法不变（WAV 增速 ~100% 但端点全 0 → 重启接收端进程即恢复）。

### 6.14 WebUI 失效三根因 + 自动发现傻瓜化部署（2026-11-30，提交 `0f1cee6`/`479232b`/`a9a8c23`/`9e6eb4d`）

- **WebUI 三根因（`0f1cee6`）**：①dist 陈旧（.gitignore+手工 scp+`emptyOutDir:false`）→ 重建同步；②发现层 0 结果（7 个 socket 绑 0.0.0.0:5353 + REUSEPORT 竞争）→ rx 绑虚拟 IP、浏览 socket 绑临时端口；③目标在线判定过严（A 记录==应答源；`ap2std://` 前缀未剥）→ 私网 A 候选 + 前缀剥除。
- **自动发现傻瓜化（`479232b`）**：`MIAIR_INSTANCES` 删除；`instance.rs::ensure_virtual_alias` 实例自挂虚拟 IP 别名（需 `--cap-add NET_ADMIN`）；Dockerfile 补 iproute2（USTC 镜像）；README 重写为一条命令部署。
- **nowPlaying 残留（`a9a8c23`）**：媒体腿结束即 `set_session(false)`（此前只靠控制腿退出，pad 停止投送不清状态，sessions=13 残留）。
- **设置页清理 + 主题持久化（`9e6eb4d`）**：删名称/端口/目标三项；主题 localStorage 持久化；`PUT /api/settings` 只留 webPort/captureEnabled。
- 验证：148 单测 + 全集成过；真机投 <workstation> 峰值 0.58–0.69；停止投送 ~12s 后 0/0/暂无投送。
