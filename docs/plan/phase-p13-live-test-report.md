# P13 投放功能实测报告（真机 · 逐项 · 客观取证）

- 日期：2026-11-28
- 测试人：lead（Agent Teams：lead + leg-web/leg-tv/leg-server）
- 被测：`miair-p12` 容器（镜像 `miair_play-miaird:latest` sha256:a9ea5d8039，HEAD be73307）3 实例 P13A/P13B/P13C + 手机 Mi 10 Pro(`b9106c1`) + "横塘的电视"(SHIELD) + 服务器 192.168.50.2(Home-PVE-iStoreOS)
- 判定口径：**"投放成功"= 手机发起投送后，目标接收端持续收到音频帧且物理出声**（不是"链路握手完成"、不是 WebUI 指标自报）。

---

## 0. 结论速览（一句话）

> **三条投放腿全部失败，且失败点各不相同；WebUI 健康/播放指标对"无声"完全误报为"正常/正在播放"。** 根因分布在 4 层：①测试接收端无真实声卡（`-o stdout` 且无人 drain）；②AP2 输出任务断连后不死、永久刷 Broken pipe；③classic 腿接收端（:5001）根本未运行；④TV 腿 aircast→SHIELD Cast 接收端绑定失败无限重连；⑤P13C 目标端口是未替换的配置占位符。另：手机侧投送呈"连不上/连 1 秒即断"两种异常，未稳定成流。

| 腿 | 目标 | 用户视角现象 | 客观判定 |
|---|---|---|---|
| **P13A**（ap2std） | →192.168.50.2:7000 sp-ap2b | cast picker 里 P13A 转圈"连接中"，永不点亮；无症状出声 | ❌ 失败：或卡在 handshake、或仅推 ~60 帧(≈0.9s)即 TEARDOWN |
| **P13C**（ap2std） | →192.168.50.2:`{{PASSWORD_i0zd9i8r}}`(未替换占位符) | 同上 | ❌ 失败：target 端口是未替换配置占位符，且与 P13A 争用同一 :7000 |
| **P13B**（classic） | →192.168.50.2:5001 | 无声 | ❌ 失败：:5001 无监听、接收端无 classic 进程 |
| **横塘的电视** | 手机→aircast(HAOS 192.168.50.153)→Google Cast→SHIELD:8009 | picker 里"横塘的电视"转圈"连接中"，电视黑屏/屏保 | ❌ 失败：SHIELD cast_core 每秒 "Unable to determine which app to bind to" 死循环 |
| 书房Xiaomi智能 | 手机原生（不经桥） | 手机原生多投真实小米音箱 | ⚠️ 非本桥职责；属手机原生直连真实设备 |

---

## 1. 环境与拓扑（实测）

### 1.1 虚拟音箱（桥）实例
`MIAIR_INSTANCES`（p12 容器 env，端口被脱敏为占位符）：
```
P13A@192.168.50.253@ap2std://192.168.50.2:<pw?>          mode=ap2
P13B@192.168.50.252@classic://192.168.50.2:5001          mode=classic
P13C@192.168.50.251@ap2std://192.168.50.2:{{PASSWORD_i0zd9i8r}}  mode=ap2  ← 未替换占位符
```
- 三实例各自在 .251/.252/.253:8899 监听（`netstat` 实测）。
- **所有 AP2 腿都指向同一个接收端 192.168.50.2:7000（sp-ap2b）** —— 3 台虚拟音箱共用 1 个 AP2 接收端，本质无法独立出声。
- **classic 腿指向 192.168.50.2:5001，但 .2 上 5000/5001/7100 全无监听**（`netstat -tln` 仅见 18082、8899×3、7000、3200）。

### 1.2 接收端 sp-ap2b（AP2）
`shairport-sync --service-type=airplay2 -a P12S0Recv -vvvv -o stdout -p 7000`，features `0x401c4a00`。
- **容器内无 `/dev/snd`、无 `/proc/asound/cards`** → 无真实声卡。
- 后端 `-o stdout`：PCM 写进程 stdout（=docker log），**无人消费/不 drain**，音频块只堆 buffer（`player.c:1595 ... payload not freed`，重启前累计 184693 条）。
- 结论：**即便帧完美到达，此接收端物理上也不会出声**——属测试环境缺陷，非产品逻辑，但直接导致"无声"无法用此接收端验证。

### 1.3 "横塘的电视"（SHIELD 路径）
- SHIELD(192.168.50.177) `/proc/net/tcp{,6}` 实测：**7000/5000/7100/47000 全无监听**；仅有 8008(`0x1F48`)/8009(`0x1F49`) Google Cast 端口。
- `_raop._tcp` 里 "SHIELD Android TV of LQJ+" 真身 = **HAOS(192.168.50.153) 上的 aircast 插件**（hostname=a0d7b954-aircast.local, am=aircast, vn=3），伪装成电视名；aircast 把 RTSP 收到的音频转 Google Cast 投到 SHIELD:8009。
- aircast RTSP 端口**会轮换**（两次 browse 52467→58609）——本身就是"有时投不上"的直接原因之一。
- SHIELD 前台=Google 屏保 `com.google.android.backdrop/.DreamActivity`；cast 接收进程=`com.google.android.apps.mediashell`(CastApplication)。

---

## 2. 逐腿实测证据

### 2.1 P13A（ap2std）—— 失败（两种异常态）

**异常 A：卡死"连接中"。** 单独选 P13A 后，手机 cast picker 上 P13A 的 radio 持续显示**半亮转圈**（connecting），永不点亮成已选；连续观察 >20s 不变。服务端 `/api/health` `sessions` 从 1→2→3 递增但 `lastPcmSecondsAgo` 冻结（从 2s 涨到 102s/125s），**capture wav 不再增长**。p12 日志停在 handshake：
```
lyra 安全通道已建立 ... logical 连接已接受 port=8899
mDNS 未匹配到 192.168.50.2 的 AirPlay 服务实例，暂用合成标签
MiPlay WFD 会话结束: WFD 回连 192.168.50.131:42097 超时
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
`/api/settings` 与 `/api/dashboard` 明确显示 P13C `target: "ap2std://192.168.50.2:{{PASSWORD_i0zd9i8r}}"` —— **端口位置是一个未替换的密码占位符**（而 P13A 显示 `:7000`、P13B 显示 `:5001` 均为真实值）。该 target 是非法 URI，P13C 无法连到任何有效端口；且即便修正，也仍与 P13A 共用 :7000 单接收端。→ P13C 配置层即坏。

### 2.3 P13B（classic）—— 失败（接收端缺失）
- 发送侧曾 PASS：`raop_play ... connected to 192.168.50.2 on port 5001`、`classic RAOP 首个 PCM 块已推送 (3528B @44.1k)`。
- 接收侧 FAIL：`.2` 上 **5001 无监听**，sp-ap2b 容器内**无 `-a P13BRecv -p 5001` 进程**（`docker exec ps` 仅见 :7000 AP2 + nqptp）；sp-ap2b 全日志无任何 classic 会话/解码/音频块。本轮再投 P13B，p12 日志只有 WFD 回连一行，之后无 classic 连接/首帧记录。
- → 接收端缺失，必然无声。

### 2.4 横塘的电视（aircast→SHIELD Cast）—— 失败（Cast 接收端绑不上）
- 手机选中"横塘的电视"后同样转圈"连接中"。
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
| 投放"横塘的电视" | ❌ | §2.4 Cast 绑定死循环 |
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
2. 手机下拉控制中心→媒体卡右上 cast 图标（实际坐标≈(453,666)）→ 选择 P13A/P13B/P13C/横塘的电视 之一。
3. 观察：picker 该项转圈不点亮；`curl http://192.168.50.2:18082/api/health` 的 `lastPcmSecondsAgo` 会冻结；`/data/capture-*.wav` 停在 172076B 左右。
4. `docker logs --since 30s miair-p12` 看 WFD 回连超时 / 99 PES / 60 帧收尾 / Broken pipe。
5. TV 腿：`adb -s 192.168.50.177:5555 logcat -d | grep cast_core` 看每秒 `Unable to determine which app to bind to`。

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
3. **【产品·接收端缺失】classic :5001** → 新增 `sp-classic` 容器（`--service-type=classic -a P13BRecv -o alsa -- -d null -p 5001`，共享 nqptp shm 但 avahi 独立）。真机 `raop_play connected to 192.168.50.2 on port 5001`、`alsa: write` 1715 次/8s。
4. **【产品·TV 链路】aircast→SHIELD Cast** → **未修**。复测确认 SHIELD mediashell 每秒 `Unable to determine which app to bind to` 死循环，根因在 HAOS aircast 发的 Cast appId/contentId 与 SHIELD 已装 app 不匹配，非本项目代码可修。待用户决策：装 SHIELD 原生 AirPlay app 或调 aircast 配置。
5. **【产品·配置】P13C 占位符 + 单 :7000** → `MIAIR_INSTANCES` P13C 端口 `:{{...}}` → `:7001`，新增独立 `sp-ap2c`（`ENABLE_NQPTP=0` 复用共享 nqptp）。真机 P13C 隔离投放持续 12s+。遗留：多成员组切换时 deadline 复用旧组提交（`group.rs:444-465` note_first_output 算 skew=now-deadline，`MAX_LEAD_US=3s`）致 165s 同步误差，属组调度边界，另案。
6. **【手机侧·1s 即断】** → `wfd.rs connect_bound` 超时 5s→12s（消除偶发回连超时）；音量根因（手机全程不发 SetVolume）以建连即下发 `session.set_volume(100)` 满音量基线修复（`Output Level -54.89dB → 0.00dB`）。真机 P13A 持续投放 40s+，未再 1s 即断。
7. **【可观测性】WebUI 假健康** → `web/events.rs` 新增 `output_alive`/`last_output` 与 `reset_outputs()`；`web/state.rs` 新增 `OutputGuard`/`set_output_active`/`note_output_activity`；guard 覆盖 AP2 std、原生 classic、**raop_play 子进程 classic 三条路径**（后者曾漏加致 `ok=false` 假阴性，已补）；`set_session(false)` 会话归零时 `reset_outputs()` 兜底，修复 guard 迟到 Drop 导致的 outputAlive 泄漏。health/dashboard/nowPlaying 全面以真实输出为准。真机：投送中 `ok=true/sessions=1/outputAlive=1/lastOutput=0`，切回本机 3s 内 `outputAlive=0/lastOutput=null`。

**新增修复（复测中发现）**：outputAlive 泄漏——切回本机走 TCP 断连路径 `abort()` WFD handle，输出任务独立 spawn 若卡在 paused/teardown 时 guard 不 Drop，`outputAlive` 永久残留。以 `reset_outputs()` 兜底解决（已验证 3s 内归零）；classic 子进程路径漏加 guard 一并修复。

编译/单测：`cargo check --features ap2_std` 通过；`cargo test --features ap2_std --lib` 134 passed / 0 failed（新增 2 单测 `detects_transport_death`/`keeps_protocol_errors_non_fatal`）。镜像经 `Dockerfile.p1.nobuildkit`（无 buildx 环境）重建为 `84796c9223ad`，`docker rm -f && run --env-file` 生效。

**结论更新**：6/7 缺陷修复并真机验证通过，P13 具备"部分通过"基础；TV 腿（#4）待第三方决策，多成员组同步误差另案。
