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

## 2. 真机验收（Mi 10 Pro `b9106c1` → 虚拟音箱 ×3 → 服务器 192.168.50.2）

### 2.1 通过项

| 项 | 证据 |
| --- | --- |
| GroupTimeline/TIME_OFFSET 调度 | `提交组级 TIME_OFFSET（initial @ 位置 0）= 53148691251µs，截止 3503487µs（ordinal 1，代次 0）` → `P13 组调度等待 2953 ms 后开播` → 首帧在截止后 ~1.5ms 释放 |
| 首帧同步误差（客观） | 单成员 1516µs / 1204µs / 816µs（多轮）；⭐ 两成员同组 `skew_spread_us=51`（P13A 1603µs vs P13B 1552µs，首帧释放差仅 51µs） |
| 迟到成员复用首候选 | P13B 加入后 `commits_by_key[(initial,0)]` 复用：同 `value_us`/`ordinal 1`/同一 `deadline` |
| 40B 校时服务 | 每成员独立端口随会话启动（`.253:46203`、`.252:46626`、`.251:46626`），`wfd_timer_server_port` 解析正常 |
| 组广播 Pause/Resume | `P13 组控制广播: PAUSE → 成员 P13A/P13B/P13C（组 192.168.50.131，代次 1）`；MEDIA_PLAY → `RESUME ×N（代次 2→35）`；`/api/group` generation 同步递增 |
| 多实例扇出（部署面） | 单容器 3 实例（P13A@.253/P13B@.252/P13C@.251）互不干扰：各自 Lyra/TCP/校时端口/组注册独立；`MIAIR_INSTANCES` 分号分隔 |
| 63 台上限 | `spawn_instance` 总数检查，超限报「实例数已达上限 63（协议 §8.1 MaximumParticipantCount）」 |
| 主成员 AP2 输出 | sp-ap2b `player.c:1595 audio block` 持续递增（44.1kHz 满速）、暂停→FLUSH→恢复→继续出声、元数据/封面正常 |

### 2.2 已知限制（不阻塞 P13 关闭）

**手机侧拒绝第二成员长期加入组播**：勾选第二台后，手机立即对**新成员自己的控制腿**发 `SET_PARAMETER wfd_trigger_method: TEARDOWN`（09:56:52.374 对 P13A 主成员、10:01:37.308 对 P13B 新成员均复现），随后该成员媒体腿 5s 静默收尾（~97–99 PES ≈ 2s burst），手机 UI 上新成员 radio 不点亮。我方三个阶段均已正确响应：迟到 SETUP ACK 补绑（`daa41b1`）、`media_started` NOTIFY 三路回传、TEARDOWN acknowledged。此为逆向未闭合的手机侧行为（规划风险项「逆向未闭合（报告 04 §8/§9）」命中）——组内短暂双成员窗口内 51µs 客观同步精度已达成，长期多成员组播需后续抓包闭合手机组注册时序（候选：`first-audiopcm=1`+`state=2` 被动等待、40B 校时应答确认）。

### 2.3 部署要点

- 服务器无 buildx：`tar -cf - miaird/src … | ssh Home-PVE-iStoreOS "tar -xf - -C /root/docker/miair_play"` + `docker compose -f docker-compose.ap2std.yml build` + **rm+run（不能 restart）**。
- 虚拟 IP 别名：`ip addr add 192.168.50.25{1,2,3}/24 dev br-lan label br-lan:v1x`。
- 旧 `miaird` 容器（auto 模式占 .250-.254:8899）必须先 `docker stop`。
- 第二 classic 接收端：sp-ap2b 容器内 `shairport-sync -a P13BRecv -vvvv -o stdout -p 5001`（独立 AP2 容器不可行：nqptp 319/320 冲突、1.2.9 对第二 SMI 名不建 shm）。

## 3. 结论

P13 按规划范围交付并达到可验证的客观同步指标（两成员首帧差 51µs、单成员 0.8–1.6ms），组时间线/40B 校时/组广播/63 上限/多实例扇出全部落地；手机侧长期多成员组播作为已知限制记录，回滚路径=单设备模式。

## 4. ⚠️ 真机复测修正（2026-11-28，见 `docs/plan/phase-p13-live-test-report.md`）

> **本节推翻上面 §2.1/§3 的"持续出声/已交付"乐观判定。** 由 lead+leg-web/leg-tv/leg-server 三方客观复测，逐腿结论如下：

- **P13A(ap2std)**：真机投送呈「卡在 connecting 永不点亮」或「仅推 ~60 ALAC 帧 / 172KB≈0.98s 即 TEARDOWN」两种异常；**未复现持续出声**。既有 §2.1 的"持续出声"证据实为 `-o stdout` 接收端上 `audio block` 计数增长，**非物理出声**（sp-ap2b 容器无 `/dev/snd`、无真实声卡、stdout 无人 drain，`player.c:1595 payload not freed`）。
- **P13C(ap2std)**：`/api/settings` 显示 target=`ap2std://192.168.50.2:{{PASSWORD_i0zd9i8r}}` —— 端口为**未替换占位符**，配置层即坏；且三 AP2 腿共用同一 :7000 单接收端。
- **P13B(classic)**：`.2:5001` **无监听**、sp-ap2b 内**无 classic 接收进程**（run.sh 只起 :7000），接收端缺失，必然无声。
- **横塘的电视**：SHIELD(192.168.50.177) 无任何 AirPlay 端口(7000/5000/7100/47000 全无)；"电视"真身是 HAOS aircast 插件伪装，投送时 SHIELD `cast_core` 每秒 `Unable to determine which app to bind to` 死循环 → 转圈无限重试。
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

