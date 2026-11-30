# P13 投放功能实测报告（真机 · 逐项 · 客观取证）

- 日期：2026-11-28
- 测试人：lead（Agent Teams：lead + leg-web/leg-tv/leg-server）
- 被测：`miair-p12` 容器（镜像 `miair_play-miaird:latest` sha256:a9ea5d8039，HEAD be73307）3 实例 P13A/P13B/P13C + 手机 <test-phone>(`<phone-serial>`) + "<test-tv>"(SHIELD) + 服务器 192.168.50.<n>(<deploy-host>)
- 判定口径：**"投放成功"= 手机发起投送后，目标接收端持续收到音频帧且物理出声**（不是"链路握手完成"、不是 WebUI 指标自报）。

---

## 0. 结论速览（一句话）

> **三条投放腿全部失败，且失败点各不相同；WebUI 健康/播放指标对"无声"完全误报为"正常/正在播放"。** 根因分布在 4 层：①测试接收端无真实声卡（`-o stdout` 且无人 drain）；②AP2 输出任务断连后不死、永久刷 Broken pipe；③classic 腿接收端（:5001）根本未运行；④TV 腿 aircast→SHIELD Cast 接收端绑定失败无限重连；⑤P13C 目标端口是未替换的配置占位符。另：手机侧投送呈"连不上/连 1 秒即断"两种异常，未稳定成流。

| 腿 | 目标 | 用户视角现象 | 客观判定 |
|---|---|---|---|
| **P13A**（ap2std） | →192.168.50.<n>:7000 sp-ap2b | cast picker 里 P13A 转圈"连接中"，永不点亮；无症状出声 | ❌ 失败：或卡在 handshake、或仅推 ~60 帧(≈0.9s)即 TEARDOWN |
| **P13C**（ap2std） | →192.168.50.<n>:`{{PASSWORD_i0zd9i8r}}`(未替换占位符) | 同上 | ❌ 失败：target 端口是未替换配置占位符，且与 P13A 争用同一 :7000 |
| **P13B**（classic） | →192.168.50.<n>:5001 | 无声 | ❌ 失败：:5001 无监听、接收端无 classic 进程 |
| **<test-tv>** | 手机→aircast(HAOS 192.168.50.<n>)→Google Cast→SHIELD:8009 | picker 里"<test-tv>"转圈"连接中"，电视黑屏/屏保 | ❌ 失败：SHIELD cast_core 每秒 "Unable to determine which app to bind to" 死循环 |
| 书房Xiaomi智能 | 手机原生（不经桥） | 手机原生多投真实小米音箱 | ⚠️ 非本桥职责；属手机原生直连真实设备 |

---

## 1. 环境与拓扑（实测）

### 1.1 虚拟音箱（桥）实例
`MIAIR_INSTANCES`（p12 容器 env，端口被脱敏为占位符）：
```
P13A@192.168.50.<n>@ap2std://192.168.50.<n>:<pw?>          mode=ap2
P13B@192.168.50.<n>@classic://192.168.50.<n>:5001          mode=classic
P13C@192.168.50.<n>@ap2std://192.168.50.<n>:{{PASSWORD_i0zd9i8r}}  mode=ap2  ← 未替换占位符
```
- 三实例各自在 .251/.252/.253:8899 监听（`netstat` 实测）。
- **所有 AP2 腿都指向同一个接收端 192.168.50.<n>:7000（sp-ap2b）** —— 3 台虚拟音箱共用 1 个 AP2 接收端，本质无法独立出声。
- **classic 腿指向 192.168.50.<n>:5001，但 .2 上 5000/5001/7100 全无监听**（`netstat -tln` 仅见 18082、8899×3、7000、3200）。

### 1.2 接收端 sp-ap2b（AP2）
`shairport-sync --service-type=airplay2 -a P12S0Recv -vvvv -o stdout -p 7000`，features `0x401c4a00`。
- **容器内无 `/dev/snd`、无 `/proc/asound/cards`** → 无真实声卡。
- 后端 `-o stdout`：PCM 写进程 stdout（=docker log），**无人消费/不 drain**，音频块只堆 buffer（`player.c:1595 ... payload not freed`，重启前累计 184693 条）。
- 结论：**即便帧完美到达，此接收端物理上也不会出声**——属测试环境缺陷，非产品逻辑，但直接导致"无声"无法用此接收端验证。

### 1.3 "<test-tv>"（SHIELD 路径）
- SHIELD(192.168.50.<n>) `/proc/net/tcp{,6}` 实测：**7000/5000/7100/47000 全无监听**；仅有 8008(`0x1F48`)/8009(`0x1F49`) Google Cast 端口。
- `_raop._tcp` 里 "SHIELD Android TV of <user>+" 真身 = **HAOS(192.168.50.<n>) 上的 aircast 插件**（hostname=a0d7b954-aircast.local, am=aircast, vn=3），伪装成电视名；aircast 把 RTSP 收到的音频转 Google Cast 投到 SHIELD:8009。
- aircast RTSP 端口**会轮换**（两次 browse 52467→58609）——本身就是"有时投不上"的直接原因之一。
- SHIELD 前台=Google 屏保 `com.google.android.backdrop/.DreamActivity`；cast 接收进程=`com.google.android.apps.mediashell`(CastApplication)。

---

## 2. 逐腿实测证据

### 2.1 P13A（ap2std）—— 失败（两种异常态）

**异常 A：卡死"连接中"。** 单独选 P13A 后，手机 cast picker 上 P13A 的 radio 持续显示**半亮转圈**（connecting），永不点亮成已选；连续观察 >20s 不变。服务端 `/api/health` `sessions` 从 1→2→3 递增但 `lastPcmSecondsAgo` 冻结（从 2s 涨到 102s/125s），**capture wav 不再增长**。p12 日志停在 handshake：
```
lyra 安全通道已建立 ... logical 连接已接受 port=8899
mDNS 未匹配到 192.168.50.<n> 的 AirPlay 服务实例，暂用合成标签
MiPlay WFD 会话结束: WFD 回连 192.168.50.<n>:42097 超时
```
→ WFD 媒体腿回连超时，从未产生新 PCM。

**异常 B：连 1 秒即断。** 另一轮投送中 SETUP 成功，但输出仅存活 6ms 墙钟：
```
10:44:03.844 WFD RTSP 握手完成，会话 READY
10:44:03.848 MiPlay PCM 捕获文件: /data/capture-1795862643844.wav
10:44:03.890 MiPlay 媒体开始 NOTIFY
10:44:03.912 WFD RTSP 控制腿提前结束（组播副成员正常现象），媒体腿继续，5s 无媒体则收尾
10:44:03.930 MiPlay WFD 会话结束: DecryptorStats{ pes_completed: 99, ... }   ← 仅 99 个 PES
10:44:06.850 MiPlay PCM 捕获收尾: 172032B 音频数据                              ← 全生命周期仅 172KB≈0.98s
10:44:06.852 标准 AP2 输出已收尾（共 60 帧）                                    ← 仅 60 ALAC 帧
```
`172032B/(44100×2ch×2B) ≈ 0.98s`。即**手机每次只喂约 1 秒音频即结束 WFD 会话**，从未连续成流。多轮投送 capture 大小高度一致（172032/172076B），是固定预缓冲量。
同步面：曾记录 `首输出同步误差 938µs / 730µs`（组调度层是好的，但流不持续，同步指标无意义）。
> 备注（相对既有 P13 记录）：既有记录称"主成员 AP2 输出持续出声"，本次真机复测**未复现持续出声**，且与 legs 一致——此前"通过"结论建立在此 stdout 接收端 + 短 burst 上，属过乐观判定。

### 2.2 P13C（ap2std）—— 失败（配置缺陷）
`/api/settings` 与 `/api/dashboard` 明确显示 P13C `target: "ap2std://192.168.50.<n>:{{PASSWORD_i0zd9i8r}}"` —— **端口位置是一个未替换的密码占位符**（而 P13A 显示 `:7000`、P13B 显示 `:5001` 均为真实值）。该 target 是非法 URI，P13C 无法连到任何有效端口；且即便修正，也仍与 P13A 共用 :7000 单接收端。→ P13C 配置层即坏。

### 2.3 P13B（classic）—— 失败（接收端缺失）
- 发送侧曾 PASS：`raop_play ... connected to 192.168.50.<n> on port 5001`、`classic RAOP 首个 PCM 块已推送 (3528B @44.1k)`。
- 接收侧 FAIL：`.2` 上 **5001 无监听**，sp-ap2b 容器内**无 `-a P13BRecv -p 5001` 进程**（`docker exec ps` 仅见 :7000 AP2 + nqptp）；sp-ap2b 全日志无任何 classic 会话/解码/音频块。本轮再投 P13B，p12 日志只有 WFD 回连一行，之后无 classic 连接/首帧记录。
- → 接收端缺失，必然无声。

### 2.4 <test-tv>（aircast→SHIELD Cast）—— 失败（Cast 接收端绑不上）
- 手机选中"<test-tv>"后同样转圈"连接中"。
- SHIELD adb logcat 实测：`com.google.android.apps.mediashell` 进程每秒刷
  ```
  E cast_core: v2_ipc_handler.cc:134 Unable to determine which app to bind to
  I cast_core: v2_ipc_handler.cc:248 IPC websocket connection closed id=51445x
  ```
  **首次出现 18:46:04 = 恰在首次对该电视投送时**（此前无）。分进程 12277(mediashell) 从开机 23:50 起一直存活，但错误只在投送时出现 → 是投送触发、Cast 端无法把 LOAD 映射到已安装接收 app → 连接建立即断 → aircast 每 ~1s 重试，无限循环。
- SHIELD 8009 现有 CAST 连接数投送前后均为 2（未新增媒体连接）；前台仍屏保；`media_session` 无 cast 会话。
- → TV 腿失败在 aircast→SHIELD 的 Cast receiver 绑定；且 SHIELD 无原生 AirPlay 接收端，真正的 AirPlay 播放需另装 app（本轮未装）。

---

## 3. WebUI / 指标真实性（"假健康"）

`/api/dashboard`、`/api/health`、`/api/settings` 对外呈现与实际严重不符：

| 指标 | 显示 | 实际 |
|---|---|---|
| `speakers[].online` | 三台全 `true` | 仅代表控制腿 `sessions()>0`，与是否出声无关 |
| `speakers[].sessions` | 三台全 `3` | 计的是 MiPlay 控制通道数（tcp.rs set_session），AP2 输出死不 `session_down` |
| `airplayTargets[].online` | 全 `false` | 与 `speakers.online:true` 自相矛盾（两套口径：mod.rs:243 sessions() vs :291 mDNS） |
| `nowPlaying` | "All of Me / 进度 1.0 / elapsed=duration 04:29" | 播放进度来自手机元数据推进，与是否真出声完全无关；即便无声也显示"已播完" |
| `/api/health` ok:true | 恒 true | 假健康（三项全统计入站侧） |
| `settings P13C.target` | `ap2std://…:{{PASSWORD_i0zd9i8r}}` | 未替换占位符（真 bug） |

根因（leg-web，file:line）：
- `lastPcmSecondsAgo` ← `media.rs:593 note_pcm_activity`（入站 PCM 循环），非输出成功。
- `sessions` ← `tcp.rs:275/335 set_session`（控制通道），AP2 输出死亡不调 `session_down`。
- `speakers.online` ← `mod.rs:243 sessions()>0`；`airplayTargets.online` ← `mod.rs:291` mDNS，两口径矛盾。
- `meta_tick`（`output.rs:71/118-157`）输出失败只 `log::warn` 不降级。
- 外层 `media.rs:523-529` detached `tokio::spawn` 吞掉输出任务死亡。

---

## 4. AP2 输出断连后"僵尸刷屏"根因（代码级）

现象（初始现场复现）：每 500ms 一条
```
WARN miaird::audio::ap2_std::output 标准 AP2 进度下发失败: SET_PARAMETER rtsp://8e6c5818-… 发送失败: Broken pipe (os error 32)
```
累计 9005+ 条，直到进程重启才停。

代码根因（`miaird/src/audio/ap2_std/output.rs`）：
- `:75` 主 `loop { tokio::select! { … } }` 只有 `ctl.stop`(Close) 或 `pcm_rx` EOF 或 `push_alac` Err 能退出。
- `:118-156` 的 `meta_tick` 分支对 `set_metadata/set_artwork/set_progress` 的**传输层错误仅 `log::warn!` 吞掉，不 break/不 return/不置死**。
- `transport.rs:72`(write_all→Broken pipe)、`:83`(read_exact→early eof) 把死连接包成普通 String 上抛，调用方无法识别"连接已死"。
- 接收端 TEARDOWN 后 `pcm_rx.recv()` 不返回 None（ffmpeg 仍跑），两条"能退出"路径都到不了 → 永久空转。
- 修复方向：`meta_tick` 捕获 `发送失败/Broken pipe/early eof/读取帧长度前缀失败` 时 `break` 走 teardown，或返回 Err；或对 socket 加对端关闭判活。

---

## 5. 逐项功能清单（用户要求"仔细测试每项功能"）

| 功能 | 结果 | 证据 |
|---|---|---|
| 单成员投放 P13A | ❌ | 见 §2.1（卡连接 / 1s即断） |
| 单成员投放 P13C | ❌ | §2.2 target 占位符坏 + 共用 :7000 |
| 单成员投放 P13B(classic) | ❌ | §2.3 接收端 :5001 缺失 |
| 投放"<test-tv>" | ❌ | §2.4 Cast 绑定死循环 |
| 多成员组播 P13A+P13B+P13C | ❌ | 无法成立：接收端仅 1 个 :7000、无 classic；手机侧亦拒绝第二成员长期驻留 |
| Pause | ⚠️ 协议层有广播（既有记录 pause_count++），但因流不持续，无实际可暂停的持续时间；真机未见"暂停→继续出声"闭环 | §2.1 流短 |
| Resume | ⚠️ 同上（resume_count 计数递增，非出声验证） | — |
| Close | ⚠️ 断连不触发输出任务退出（僵尸刷屏），Close 需进程重启/媒体会话结束才收尾 | §4 |
| 元数据/封面 | ✅ 协议层下发成功（`标准 AP2 元数据已下发 / 封面上传 13331B`），但因无出声接收端无意义 | §2.1 |
| 首帧同步误差 | ✅ 组调度层 730–938µs（数据可信，但流不持续） | §2.1 |
| 40B 校时 / 组时间线 / 63 上限 | ✅ 代码/日志层在（非出声路径） | 既有记录 |
| WebUI 健康/播放真实性 | ❌ 全面误报 | §3 |

---

## 6. 失败根因分层（按修复优先级）

1. **【测试环境·阻断真声验证】接收端 sp-ap2b 无真实声卡且 `-o stdout` 不 drain** → 必须先接真实 ALSA sink（或 pulse）才能谈"出声"。这是当前所有"无声"结论的最大混淆项。
2. **【产品·输出任务不死】`output.rs:118-156` meta 分支吞掉传输层错误** → 断连永久刷 Broken pipe，且假健康指标不降级。
3. **【产品·接收端缺失】classic :5001 接收端未运行**（run.sh 只起 :7000）→ P13B 永不响。
4. **【产品·TV 链路】aircast→SHIELD Cast 绑定失败**（SHIELD mediashell "Unable to determine which app to bind to"）→ TV 转圈无限重试。
5. **【产品·配置】P13C target 端口未替换占位符 + 三 AP2 腿共用单 :7000 接收端** → 多音箱架构不成立。
6. **【手机侧·逆向未闭合】投送呈"连不上 / 连 1 秒即断"**：WFD 回连超时或 ~99 PES/172KB 即结束，手机拒绝第二成员长期驻留。属手机侧行为，需抓包继续闭合。
7. **【可观测性】WebUI 健康/播放/settings 全面失真**（§3），误导"看起来正常"。

---

## 7. 复现步骤（任一条腿）

1. `docker ps` 确认 miair-p12、sp-ap2b 在跑；`netstat -tln` 确认 .2 上仅 7000/8899×3/18082 监听。
2. 手机下拉控制中心→媒体卡右上 cast 图标（实际坐标≈(453,666)）→ 选择 P13A/P13B/P13C/<test-tv> 之一。
3. 观察：picker 该项转圈不点亮；`curl http://192.168.50.<n>:18082/api/health` 的 `lastPcmSecondsAgo` 会冻结；`/data/capture-*.wav` 停在 172076B 左右。
4. `docker logs --since 30s miair-p12` 看 WFD 回连超时 / 99 PES / 60 帧收尾 / Broken pipe。
5. TV 腿：`adb -s 192.168.50.<n>:5555 logcat -d | grep cast_core` 看每秒 `Unable to determine which app to bind to`。

---

## 8. 与既有 phase-p13-record.md 的差异（更正）

既有记录 §2.1 声称"主成员 AP2 输出持续出声、暂停→FLUSH→恢复→继续出声"，并把多成员拒绝归为"已知限制不阻塞关闭"。本次真机复测**推翻**该乐观判定：
- 持续出声**未复现**（仅 60 帧/0.98s 或直接卡连接）；
- 该"出声"证据实为 `-o stdout` 接收端上 `audio block` 计数增长，非物理出声；
- 三腿接收端/配置缺陷使"多设备同步"在产品层面不可达。

结论：P13 应**从"已交付"降级为"未通过真机验收"**，待上述 1–7 修复后重测。

---

## 9. 修复回执（2026-11-28，动手修复后真机复验）

§6 的 7 条已修复 6 条并真机复验；第 4 条属第三方阻塞。逐项对照：

1. **【测试环境】接收端无真实声卡** → 三接收端（`sp-ap2b`:7000 / `sp-ap2c`:7001 / `sp-classic`:5001）统一改 `-o alsa -- -d null`，PCM 被实时 drain。真机 P13A `audio block` 计数从 2685→3356+ 持续增长（~262 块/秒），确认实时吞吐；物理出声仍受限于主机无 `/dev/snd`（仅 timer），需真硬件才能听感验收。
2. **【产品·输出任务不死】`output.rs` meta 分支吞错** → 新增 `is_fatal_transport_error()` 匹配 Broken pipe/early eof/发送失败/读取帧前缀失败等；三处 meta Err 分支命中即 `break 'main` 走 teardown；`orchestrator.teardown` 无论成败必 `ptp_master.stop()`。真机"下发失败"僵尸刷屏计数归零（原累计 9005 条）。
3. **【产品·接收端缺失】classic :5001** → 新增 `sp-classic` 容器（`--service-type=classic -a P13BRecv -o alsa -- -d null -p 5001`，共享 nqptp shm 但 avahi 独立）。真机 `raop_play connected to 192.168.50.<n> on port 5001`、`alsa: write` 1715 次/8s。
4. **【产品·TV 链路】aircast→SHIELD Cast** → **未修**。复测确认 SHIELD mediashell 每秒 `Unable to determine which app to bind to` 死循环，根因在 HAOS aircast 发的 Cast appId/contentId 与 SHIELD 已装 app 不匹配，非本项目代码可修。待用户决策：装 SHIELD 原生 AirPlay app 或调 aircast 配置。
5. **【产品·配置】P13C 占位符 + 单 :7000** → `MIAIR_INSTANCES` P13C 端口 `:{{...}}` → `:7001`，新增独立 `sp-ap2c`（`ENABLE_NQPTP=0` 复用共享 nqptp）。真机 P13C 隔离投放持续 12s+。遗留：多成员组切换时 deadline 复用旧组提交（`group.rs:444-465` note_first_output 算 skew=now-deadline，`MAX_LEAD_US=3s`）致 165s 同步误差，属组调度边界，另案。
6. **【手机侧·1s 即断】** → `wfd.rs connect_bound` 超时 5s→12s（消除偶发回连超时）；音量根因（手机全程不发 SetVolume）以建连即下发 `session.set_volume(100)` 满音量基线修复（`Output Level -54.89dB → 0.00dB`）。真机 P13A 持续投放 40s+，未再 1s 即断。
7. **【可观测性】WebUI 假健康** → `web/events.rs` 新增 `output_alive`/`last_output` 与 `reset_outputs()`；`web/state.rs` 新增 `OutputGuard`/`set_output_active`/`note_output_activity`；guard 覆盖 AP2 std、原生 classic、**raop_play 子进程 classic 三条路径**（后者曾漏加致 `ok=false` 假阴性，已补）；`set_session(false)` 会话归零时 `reset_outputs()` 兜底，修复 guard 迟到 Drop 导致的 outputAlive 泄漏。health/dashboard/nowPlaying 全面以真实输出为准。真机：投送中 `ok=true/sessions=1/outputAlive=1/lastOutput=0`，切回本机 3s 内 `outputAlive=0/lastOutput=null`。

**新增修复（复测中发现）**：outputAlive 泄漏——切回本机走 TCP 断连路径 `abort()` WFD handle，输出任务独立 spawn 若卡在 paused/teardown 时 guard 不 Drop，`outputAlive` 永久残留。以 `reset_outputs()` 兜底解决（已验证 3s 内归零）；classic 子进程路径漏加 guard 一并修复。

编译/单测：`cargo check --features ap2_std` 通过；`cargo test --features ap2_std --lib` 134 passed / 0 failed（新增 2 单测 `detects_transport_death`/`keeps_protocol_errors_non_fatal`）。镜像经 `Dockerfile.p1.nobuildkit`（无 buildx 环境）重建为 `84796c9223ad`，`docker rm -f && run --env-file` 生效。

**结论更新**：6/7 缺陷修复并真机验证通过，P13 具备"部分通过"基础；TV 腿（#4）待第三方决策，多成员组同步误差另案。

---

## 10. 后续两轮真机验收（2026-11-29）：物理音响腿打通 + SHIELD 版本判定

§9 之后又完成两轮真机攻坚。**结论：物理音响腿（classic RAOP）已完全打通并通过真声验证；TV 腿经严格协议取证判定为第三方 app 版本能力所限，非本项目可修。**

### 10.1 物理音响腿：classic RAOP `et=1` 加密打通（提交 `ce11bc3`）

- **背景**：本机 `C:\Users\luqijian\Desktop\AirPlay-win-x64`（后改用 Shairport4w 1.0.9.7）作为 RAOP 接收端，`192.168.50.<n>:5000`。
- **根因**：Shairport4w `src/HairTunes.cpp:183-193` `if (!m_AES.Open(...)) return false;` —— 明文 SDP 时 SETUP 必返 503。它要求 `et=1`（RSA-OAEP-SHA1 包装 AES key）。
- **实现**（`miaird/src/audio/raop_crypto.rs` 新建 286 行 + `raop.rs` 接线）：手写 RSA-OAEP-SHA1（`num_bigint`+`sha1`，无 `rsa`/`cbc` crate，`.cargo/config.toml` 强制 vendored 离线）+ AES-128-CBC 逐包（固定 IV、只加密 `len/16*16` 整块、尾块明文，与 libraop `raop_client.c:315-343` 一致）；SDP 加 `a=rsaaeskey:`/`a=aesiv:`（base64 去 `=`）；开关 `MIAIR_RAOP_ENCRYPT=1`，默认明文回退。RSA 公钥定案=AirPort Express 公开标准密钥（与 libraop `raop_client.c` `char n[]` 逐字节同，非 hack）。
- **真机**：ANNOUNCE/SETUP/RECORD 全 `200`，`session=DEADBEEF`，`audio_remote=192.168.50.<n>:6004`，组同步误差 1266µs（非 165s），连续推送 23284800 帧≈8.8 分钟。
- **真声验证**（决定性）：`IAudioMeterInformation` 采 DELL U2723QX（本机唯一 ACTIVE 真实输出）端点峰值 `0.999869→0.727333→…→0.15~0.99` 随音乐起伏持续非零；对照 `.tmp/ToneTest.cs` 440Hz 正弦验证电平表可信。此前恒 0 只因媒体卡停在暂停态（用户 m03160 点播放后即出声）。

### 10.2 元数据 / 进度条 / DACP 控制（提交 `1d91af7`、`3fd62f4`）

- **Track Info 不随切歌更新（m03207）**：根因 `classic.rs` 两处 `tokio::select! { biased; }` 把 `meta_tick.tick()` 放在 `pcm_rx.recv()` 之后，PCM 每 8ms 就绪致 meta_tick 无限饿死。修复=移到 chunk 之前。真机切歌 `input keyevent 87` 后元数据立即更新（`温柔/五月天`→`Lydia/F.I.R.`→`后会无期/G.E.M.`）。
- **进度条单位错误（m03519）**：`set_progress` 渡毫秒，但协议行是 44100Hz 采样帧时间戳（`Shairport4w.cpp:625` `(end-start)/m_lfFreq`）。修复=毫秒×44100/1000 换算；面板 `--:--`→`-01:20/02:43` 且随时间推进。
- **播放控制键不可点（m03519）**：实现 DACP 服务端（`miaird/src/dacp.rs` 新建约 300 行，`/ctrl-int/1/*` axum + `_dacp._tcp` mDNS 由 `lyra/server.rs` 广播 + DACP-ID 头逐层注入 RAOP）。真机 curl `GET /ctrl-int/1/pause`→200、面板 7 控制键 `enabled=True`。
  - **遗留（环境限制，非代码 bug）**：Shairport4w 点按钮需解析 DACP hostname `<dacp-host>.local`，但 Windows `getaddrinfo` 不走 Bonjour → `No such host`。`dns-sd -G v4` 能解析，libraop 用 mDNS 解析后的 **IP** 直连（`raop_server.c:672-687` `search_remote_cb` 用 `s->addr`），写 `.tmp/dacp_sim2.py` 模拟合规客户端 → `P13C pause: HTTP/1.1 200 OK`，证明 **DACP 协议层正确、正规客户端可用**；仅 Shairport4w 自身 `MyDNSServiceResolveReply`→Winsock getaddrinfo 的实现缺陷。绕过需 hosts 加 `192.168.50.<n> <dacp-host>.local`（管理员权限）。

### 10.3 TV 腿：SHIELD `io.github.jqssun.airplay` v0.0.36 版本判定（回应 m04162）

**要求**：确认 SHIELD AirPlay 版本，目标=AirPlay1+2 兼容，勿偏离。

**判定：SHIELD jqssun app 是 AirPlay 1 (RAOP) 实现，伪装成 AppleTV3,2，不是 AirPlay 2。**

| 证据 | SHIELD (jqssun) | 真 AP2 (shairport-sync 5.6.3) |
|---|---|---|
| `_airplay` features | `0x5A7FFEF7,0x400` | `0x401C4A00,0x5C340` |
| `fex` 扩展字段 | **无** | `fex=AEocQEDDBQA` |
| `protovers` / `gcgl` | **无** | `1.1` / `gcgl=1` |
| model | `AppleTV3,2` | `ShairportSync` |
| `_raop.et` | `et=0,3,5` | `et=0,1` / `ek=1` |

- `GET /info`：`features=4399564848887=0x4005A7FFEF7`、`model=AppleTV3,2`、`sourceVersion=220.68`、`pk`=32B、`vv=2`；AirPlay2 特征位（bit32/38/40/41/46/48/49/50/51/52/62）全 0。
- **FairPlay `/fp-setup` 真实工作**（修正旧误判）：16 字节标准 M1 `46504c59030101000000000400000003` → `RTSP/1.0 200 OK` + `Content-Length: 142` + 真实 FPLY M2（`46504c59030102 00000082 02000f9f...`）。旧"假 200 空壳"结论系探测用 20 字节（应 16）所致。
- **判定意义**：该 app 支持 `et=0,3,5`，其中唯一实际可用路径是 **et=3 FairPlay v3（Apple 私有 M1–M6，`docs/02-airplay-protocol.md:378` 成熟度 B）**；它是 AP1 而非 AP2，故 `ap2std://`(HAP) 必 404，`Public` 无 ANNOUNCE、ANNOUNCE 返 501 → 也不接受 `et=1` 标准 RAOP。
- **对目标**：为它实现 Apple 私有 FairPlay v3 属"为当前环境糊弄"且偏离"标准 AirPlay 1(et=0/1) + AirPlay 2"目标，**不做**。TV 腿应改用支持标准 RAOP(et=0/1) 或真 AP2 的接收端。

### 10.4 本轮结论

- 物理音响腿：**完全通过**（et=1 加密 + 真声 + 元数据 + 进度条 + DACP）。
- TV 腿：**第三方 app 版本能力所限，非本项目代码问题**；建议换接收端。
- 测试：`cargo test --features ap2_std --lib` 147 passed；`--test raop_proto` 2 passed。
- 提交：`48d7410`→`ce11bc3`→`1d91af7`→`3fd62f4`。

### 10.5 补充：标准 ANNOUNCE 亦被 501 拒绝（2026-11-29 Round 7）

为排除"ANNOUNCE 501 是否也是发送格式问题"（类比 fp-setup 曾因 20 字节 vs 16 字节误判），用**标准明文 SDP**（`a=rtpmap:96 AppleLossless` + `a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100`，无加密行）打 `rtsp://192.168.50.<n>:7000/<sid>`：

```
ANNOUNCE → RTSP/1.0 501 Not Implemented   (Server: AirTunes/220.68)
logcat: Sender connected (1) → Sender disconnected (0) → video_flush
```

对比 fp-setup（16 字节即返 142B FPLY M2 正确响应），ANNOUNCE 的 501 是**真实协议级拒绝**，非格式问题。**最终判定：jqssun app 确实不实现标准 RAOP 的 ANNOUNCE 端点，不能作为标准 AirPlay 1 发送端的验证载体。** 结合其无 `fex`/`protovers`/AP2 特征位（非 AP2）、唯一可用私有 et=3 FairPlay v3，以及 SHIELD 无其它接收端可装、GitHub API 限流拉不到替代 APK——TV 腿在本环境无可打通的合格接收端，结论维持 §10.3：以 Shairport4w（标准 RAOP et=1）端到端验证作为 AirPlay 1 兼容性证据。

### 10.6 补充：`<test-tv>`(aircast MiTV) 亦不支持标准 RAOP 会话建立（2026-11-29 Round 7）

继续排查 TV 腿时发现网络里还有第二个 TV 侧 AirPlay 接收端——`<test-tv>`（mDNS: `MITV.local` / `192.168.50.<n>` / **_raop SRV port=47000_**，TXT `am=AppleTV3,2` `et=0,3,5` `vs=220.68` `ft=0x527FFFF7,0x1E`；`_airplay._tcp` `features=0x527FFFF7,0x1E` **无 fex/protovers/gcgl**，即 AP1 非 AP2）。这是 HAOS 上的 aircast（philippe44 AirConnect/airstream 派生，收 AirPlay 再转 Cast→SHIELD）。

用**已验证可用的 miaird classic RAOP 发送端**（`MIAIR_RAOP_ENCRYPT` 逻辑，同一套经 Shairport4w 真机验证的代码）指向 `classic://192.168.50.<n>:47000` 实测：
```
classic RAOP 原生协商开始: 接收端 192.168.50.<n>:47000
classic RAOP → ANNOUNCE .../3420145515（body=615B）  ← ANNOUNCE 200 OK（4 个头，body=0B）
classic RAOP → SETUP .../stream（Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port=52477;timing_port=43111）
classic RAOP 输出结束: ... SETUP .../stream 返回 HTTP 400 Bad Request（body=）
```
- `GET /info`：`features=130367356919`、`model=AppleTV3,2`、`name=<test-tv>`、`audioFormats` type 100/101（ALAC）、1920×1080。
- 手探（带完整 `Client-Instance`/`DACP-ID`/`Active-Remote` 头）对该服务器 ANNOUNCE 恒返回非标状态行 `RTSP/1.0 2419075440`（`Connection: close`），SETUP 四种 Transport 变体（UDP no-interleaved / UDP server_port / TCP interleaved / UDP plain）**全部 400**。

**最终判定（TV 腿）**：本环境两台可用 TV 侧接收端均无法完成标准 RAOP 会话建立——SHIELD jqssun 是私有 `et=3` FairPlay v3（ANNOUNCE 501）；`<test-tv>` aircast 是 shairport 派生怪实现（ANNOUNCE 200 但 SETUP 恒 400）。无替代接收端 APK，GitHub/codeload 网络受限拉不到源码分析。**TV 腿在本环境无合格标准 RAOP 接收端可用；AirPlay 1 兼容性以 Shairport4w（标准 RAOP et=1）端到端验证结果为准。** 为让 aircast 出声需逆向其非标 RTSP/SETUP 细节，属偏离"标准 AirPlay1+2 兼容"目标的糊弄动作，不做。

**补充：SETUP 路径假设亦被证伪**。曾假设 aircast 要求 SETUP 复用 ANNOUNCE 会话 URL（`/{session_id}`）而非 `/stream`，遂临时加诊断开关 `MIAIR_RAOP_SETUP_SESSION_URL=1` 实测：`SETUP rtsp://192.168.50.<n>:47000/2845736947`（会话路径）**仍返回 HTTP 400 Bad Request**。即 aircast 对 `/stream` 与 `/{session_id}` 两种路径、四种 Transport 变体（UDP no-interleaved / UDP server_port / TCP interleaved / UDP plain）、有/无 et=1 加密全部拒绝 SETUP，仅 ANNOUNCE 恒 200。TV 腿到此穷举完毕、正式结案（诊断开关已撤销）。

### 10.7 HyperOS3 平板端到端投送验收（2026-11-29，提交 `854a372` + `8f8d740`）

**第一幕：平板发现修复（`854a372`）**。<test-pad>（HyperOS3 OS3.0.7.0，192.168.50.<n>）picker 只列本机+真音箱。取证链：平板 mDNS 查询与 miaird 应答均正常；MPT/KCP sync→ECDH→加密逻辑连接（client_channel=1464/1465）→0x21 加密帧全部成功；停滞点为 54B 控制握手 `0101ffff 0000002e …`（MIUI 手机是 30B），被 `control_frame_handler` 的 `len==30` 硬校验静默丢弃。放宽为 `len>=8 && 前缀 0101ffff` 后平板 picker 列出 P13A/B/C 全部三台；tcpdump 证实平板→.251/.252/.253:8899 各 8 包（199/78/24B）、三实例各回 8 包（224/78/24B），完全对称。

**第二幕：投送后无声 → 节流 Zeno 死锁定位与修复（`8f8d740`）**。平板投 P13C 后 RAOP 会话全通（同步误差 386µs、元数据「云水禅心/李迩泰」下发正常）但接收端零 RTP、Windows 端点峰值恒 0。证据链：
1. 跨主机 UDP 对照（服务器→Windows:6001）通，排除网络/防火墙；
2. 服务器 tcpdump 15s 窗口 **0 个 UDP 发往 192.168.50.<n>**——发送端根本没发包；
3. 日志持续刷 `classic RAOP 节流: 丢弃过时缓冲帧 N（落后 1.19~1.23s）`，丢弃速率 ≈ 125 包/s == 实时到达速率，滞后值**稳定不收敛**；
4. PCM 捕获文件按实时增长（188416B/s）——生产端正常，是**节流器把整个流丢光**。

根因：`pace_action` 的 Drop 路径每丢一包媒体时钟快进 7.98ms，但按实时到达的下一包 8ms 后才到——追赶速度==墙钟速度（Zeno 死锁）。流出现 0.5~1s 停顿（小于 `PACE_RESUME_GAP=1s` 不触发中断重锚）即永久锁死。修复：连续丢弃 64 包仍不收敛 → 重锚墙钟接受延迟恢复送流（`PACE_REANCHOR_DROPS=64`）。

**第三幕：修复后平板实际投送验收（决定性通过）**。平板控制中心选 P13C，小米音乐 `state=PLAYING(3)`：
```
MiPlay 检测到非静音 PCM: 输入后 24580ms, peak=175
classic RAOP 首帧已发送: seq=1 ts=0 → 192.168.50.<n>:6004
classic RAOP sync 已发送: ts=983488 → 1028544 → 1072896 → 1116192 → 1157376（每秒 +44100 递增）
classic RAOP 节流: 连续丢弃 64 包仍落后 0.62s，重锚墙钟接受延迟   ← 停顿自愈，不再锁死
/api/health {"ok":true,...,"sessions":1,"outputAlive":1,"lastOutputSecondsAgo":0}
```
Windows `IAudioMeterInformation` 渲染端点峰值连续采样：`0.418928 → 0.559910 → 0.488613 → 0.500998 → 0.570766 → 0.510570`（此前恒 0.000000）——**平板 → miaird(P13C) → Shairport4w → Windows 渲染端点全链路真实音频信号确认**。手机回归 sanity 正常。环境注：验收时 DELL 显示器 HDMI 音频端点不在 ACTIVE 列表（显示器休眠），PCM 送达 Windows 默认设备 Steam Streaming Speakers；物理听感需显示器音频端点恢复 ACTIVE。

### 10.8 平板投送「电流声/大量丢包/时间错乱」修复与终验收（2026-11-29，提交 `ad9c500`、`9ea2f87`）

用户反馈平板投送音频有电流声、大量丢包、时间错乱。排查与修复三层：

1. **双重重采样回归（证伪并回滚）**：`-ar 44100` 试验（`6dcef75`）导致音高/时长偏 8.4% —— `audio/mod.rs Resampler`（48k→44.1k）已在 classic 原生路径工作，重复转换所致，`ad9c500` 回滚。教训：**classic 腿输入约定为 48k**，重采样由 `Resampler` 负责。
2. **滞后丢帧机制（主修，`9ea2f87`）**：平板 PCM 成簇到达、簇间停顿 0.5~1s；旧节流把停顿后的帧按「过时」丢弃，丢弃推进媒体时钟的速度==到达速度 → 永不收敛 → 成片丢内容。修复：批量开头 `lag>500ms` 即重锚墙钟接受延迟（不丢帧）。
3. **环境两根因**：①`/tmp` tmpfs 被 26 个 PCM 捕获 WAV（1.8G）吃满 → 新投送 `No space left on device (os error 28)` 会话即死；清理后恢复（**教训：`/tmp/miair-data` 是调试产物，长会话后必清**）。②Shairport4w 的 `waveOutOpen(WAVE_MAPPER)` 句柄绑定显示器休眠前消失的旧默认设备 → 解码正常但渲染零输出；重启进程重绑即恢复（判别：端点峰值全 0 但接收端 CPU 在涨）。

**终验收**：平板投 P13C，小米音乐 PLAYING → DELL U2723QX 端点峰值连续 `0.35/0.58/0.24/0.43/0.32`；60s 统计丢弃 8 包（0.1% 单包级）、重锚 17 次（不丢帧）、sync 每秒 1 条、health ok。电流声/成片丢包/时间错乱消除。

### 10.9 听感卡顿第二轮修复（2026-11-29）：PCM 队列扩容 + 单成员预缓冲

用户复听「实际听起来仍然很卡顿」（m05958）后定位两个不可见丢数据点并修复（`1494a8d`/`152fd7e`）：

1. **PCM 队列 480ms 太浅 + 静默丢块**：平板 WiFi 突发 >480ms 即打满 `media.rs` PCM 队列丢溢出，形成周期性内容空洞；丢弃计数器无人读取零日志，且 PCM 捕获 WAV 写在丢弃点之前、速率看似实时（170472B/s），极具迷惑性。修复：容量 24→300（6s），Full 告警每 50 次 1 条；真机 queue-full=0。
2. **classic 单成员预缓冲 1.5s**（仅组内成员 ≤1 启用，避免破坏首帧对齐组同步）。三轮迭代教训：启动即填会因 media.rs 组 deadline 门在首块前不供水而填到 0ms → 填充必须等第一块到达才开始。真机：`预缓冲 1512ms 后开始送流`。
3. 验收（90s，平板投 P13C）：Pause flap=0、queue-full=0、重锚 8 次（不丢帧）、单包丢弃 3 次（8ms 级）、DELL 端点峰值 0.287 持续；对比修复前重锚 9/min + 队列静默丢块风暴。
4. 残留（如仍可闻的下一杠杆）：动态 pace origin——供给快进时回退 origin 回补缓冲，替代继续加大静态缓冲。

### 10.10 听感卡顿第三轮复测（2026-11-29）：pace 死区 + 暂停 debounce

- 关联采样方法：`.tmp/PeakSample.cs`（200ms 粒度 IAudioMeterInformation）与 `docker logs` 事件时间戳对齐。
- 修复前证据：11:57:56 Pause/Resume 风暴（净静音 355ms）；11:58:21–27.6 **丢弃 50 包 ≈ 400ms 内容**（pace 死区：批量重锚阈值与逐包 Drop 阈值差 `PACE_LEAD` 50ms，(450,500]ms 滞后区间成片丢帧）。
- 修复后（镜像 `b5d1a29da76e`，平板 <pad-serial> 投 P13C）：75s 窗口 `丢弃过时缓冲帧`=0；5×Pause 被 300ms 确认窗吞掉（「暂停抖动已吞掉…无静音缺口」）；播放窗口峰值采样 0 归零（峰值 0.99987）；重锚 4 次全部不丢帧；同步误差 787µs。
- 结论：卡顿两根因（成片丢帧 + Pause 抖动静音）均已消除；残余重锚（供给结构性停顿，不丢帧）对听感无影响。

### 10.11 丢拍根因定位与修复（2026-11-29）：TsDecryptor 跨 RTP 帧不解密加密前缀（提交 `be1b554`）

- 用户反馈「卡顿没了但是出现了丢拍」（m06344）。逐层剥离测量：ffmpeg 对干净 AAC-TS 输出 100.05%（参数无罪）→ 平板 TCP/TS/PES/PTS 全部 100% 实时（供给无罪）→ ffmpeg 解码输出仅 90.4-95.3% → **缺口在解密层**。
- 根因：音频 PES（加密前缀 256B）约 20% 跨 `decrypt()` 调用边界（straddle 实测 555/2776），旧实现只回写 `span.live` 的明文 → PES 头部 256B 加密前缀以密文喂给 ffmpeg → AAC 帧解不出 → 输出长期 ~93% 实时 → 接收端 2.25s 缓冲周期性饥饿（每次 2.2s 静音 = 丢拍）。
- 修复：未完成 PES 的整包 TS 扣留（`pending_ts`），下次调用前置重解析（延迟 ≈24ms）；附带修复 pes_completed 双计数。
- 真机验收（平板 <pad-serial> 投 P13C → Shairport4w，镜像 `44c948c6d0f5`）：60s WAV 速率 **99.98%**（修复前 91.9%）；**120s 速率 100.00%**（23,040,000B 恰等于 120×192000）；丢弃/队列满/重锚全部 **0**；峰值采样 150/150 无静音（修复前每 25-46s 一次 2.2s 静音窗）；Pause 抖动 2 次全被吞；会话稳定。解密统计 pes_completed=decrypted_prefixes（100% 解密）。

### 10.12 起播延迟优化（2026-11-30）：6.7s → ~3.9s（提交 `2eb1a23`）

- 用户「延迟目前还比较大」（m07022）。构成：组 deadline 门 ~3.3s（`MAX_LEAD_US` clamp，多设备对齐设计对单成员是纯延迟）+ 预缓冲 4s（§6.11 时期权宜）+ 接收端 START_FILL 2.25s（第三方常量）+ 解码 0.15s。
- 修复：单成员跳过 `wait_for_deadline`（`media.rs`）；`prebuffer_target` 4s→1.5s（`classic.rs`）。
- 真机：OpenDevice→首帧 **2.06s**（前 ≈4.9s）、无组门等待日志、预缓冲 1513ms 生效。镜像 `15439fb2ef94`。
