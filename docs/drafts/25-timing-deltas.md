# 25 号草稿 → `docs/04-miplay-protocol.md` 增量补丁清单（时间/多设备/控制）

> 目的：把 `docs/drafts/23-mpfw-multidevice-timing.md`（572 行，下称 **d23**）相对**现行** `docs/04-miplay-protocol.md`（624 行，2026-11-18 20:37 版，下称 **04**）的**缺失与冲突**整理为可直接粘贴的增量补丁。
>
> 使用约定：只列 04 **没有**或**说法需要更正**的内容；04 已覆盖的（§0 多设备速览、§3.3 命令表、§5.1 legacy 引导序列、§6.2 基本管线、§6.4 40B 存在性、§7.2 文本元数据存在、§8 组模型骨架）不重复。
>
> 证据路径均相对 `.research/mpfw`；置信度 A=代码/固件直接证实，B=多次实测，C=单次观测/推断。**本文件不修改 04**（mp-proto 正在 task-9 编辑）。
>
> 冲突标记：`⚠️冲突` 表示 04 现文有旧说法需要替换/加注，避免两个 Agent 写出矛盾结论。

## 0. 补丁总览

| # | 目标位置 | 动作 | 一行摘要 | 冲突 |
|---|---|---|---|---|
| P1 | §6.2「参数与边界」后 | 替换 2 行 + 新增段 | 帧节奏/90 kHz/`pts_us` 公式/首包突发/表包位置 | ⚠️（表包位置两说） |
| P2 | §6.2 末 | 新增表 | 编码器输入窗口 12 AU（旧 16）、40 ms 采集缓冲、启动预缓冲 | 无 |
| P3 | §6.2 末 | 新增表 | TS/PES/PID/SSRC/PT 固定参数 | 无 |
| P4 | §6.1 末 | 新增表 | 3 条反向 TCP、各 10 s、第三条为音频 | 无 |
| P5 | §6.4 | 替换字段段 | 40B 布局（+16 服务端发送/+24 服务端接收）与算法归属 | ⚠️（04 角色写反） |
| P6 | §7.1/§7.2 | 更正 + 新增表 | `mediaInfoEx` 在 MPFW 侧存在；0x0022 复合体 | ⚠️（04 称“不存在”） |
| P7 | §7.3 | 替换段 | GetPosition 静态映射存在但真机未观测；Windows 未用 | 无（升级证据） |
| P8 | §8.1 | 替换段 | 单采集+每声道编码、63 代码证明、64/47 AU、每成员队列与写完成屏障 | 无（细化） |
| P9 | §8.2 | 替换段 + 表 | 组 TIME_OFFSET 单次选值/提交、不等 ACK、PCR 两套模式、共同原点 | ⚠️（“需匹配 ACK”） |
| P10 | §8.3 | 替换段 + 表 | 仅 Pause/Resume 组广播、Close 逐成员、音量后端仅接收器 | ⚠️（Stop 组广播/总音量并存） |
| P11 | §8 末尾 | 新增 §8.5 | 起播门控 16 步（含 3×10 s、14 AU、`first-audiopcm=1`） | 无 |
| P12 | §8 末尾 | 新增 §8.6 | 延迟数字总表（设定 vs 测量 vs 未测） | 无 |
| P13 | §4.7 末 | 加表 | 固件/OS 对时钟与控制行为的影响矩阵 | 无 |
| P14 | §9.1 / §9.2 | 改行 + 追加 | 关闭 3 条缺口、新增 6 行、追加 5 条更正 | ⚠️（#9 已可关闭） |

---

## P1 §6.2 帧节奏与时间戳生成（替换 04:484、486 两行，保留 485 缓冲策略）

**目标**：§6.2「参数与边界」列表中的「发送节奏…」「时间戳…」两行。
**动作**：把这两行替换为下列 Markdown（其余行保留）。

```markdown
- 帧节奏：AAC AU = **1024 samples @ 48 kHz = 21.333 ms**；90 kHz 域步进 **1920 ticks/AU**（1024×90000/48000）。稳态发送间隔约 21 ms，实测会因编码/调度在 **14.2–33.6 ms** 间抖动（B）；
- 时间戳生成：**编码 PTS 用整数公式** `pts_us = floor(index × 1024 × 1 000 000 / 48 000)`，禁止逐帧累加 21 333 µs（64 帧累计漂移 0.35 ms）；RTP timestamp = `floor(pts_us × 90 000 / 1 000 000)`，PES PTS 与 RTP 时间戳**同源**（同一 AU 只算一次，多设备共享）。输出时间线允许**向前修正**（落后 >50 µs 才补，不回拨），保留最近 64 个时间戳防乱序。来源：`src/DLNACast.Core/MiPlay/MiPlaySharedOutputTimeline.cs:11–12,27–76,131–136`（A）；厂商实现逐帧 +1024 交 `aac_mf` 的对照见 `docs/miplay-tablet-output-timestamps.md:9–17`（B）；
- 首包突发：起播时按抓包节奏表发送，前 19 帧相对 due 时刻（ms）为 `0.000, 0.000, 0.812, 0.812, 3.463, 4.230, 20.360, 22.199, 23.864, 40.903, 42.905, 62.727, 84.784, 111.306, 128.829, 148.735, 170.391, 202.805, 211.654`，之后按 21.3333 ms 标称节拍；来源 `MiPlayWfdStartupPacingPlan.cs:12–19,30–35`（A，数值来自官方抓包 → B）；
- 节目表刷新：首个 AU 必带 PAT/PMT，此后按 **AU 索引 13、18、23…（13+5k）** 周期重发（`MiPlayWfdAudioPacketizer.cs:23–24,244–250`，A）。⚠️ 早期 Windows 实跑记录为 `0,10,15,20…`（`docs/miplay-windows-audio-source-transmitter.md:194–206`），官方手机抓包为 `0,13,18,23…`（同文 `:476–484`），以代码 13+5k 为准，两说差异列入 §9.1 缺口。
```

**旧说法**：04:484「发送节奏：稳态约 21.333 ms/帧…首包突发（预缓冲）」未给出突发表、`pts_us` 公式与表包位置；04:486「PCR/PTS 由发送端时间线给出（§8）」过于笼统——**PES/RTP 是编码时间戳，PCR 走另一套时钟**（见 P5/P9）。

## P2 §6.2 末新增「编码器输入窗口与采集缓冲」

```markdown
编码/缓冲窗口（发送端实现参数，不是协议下限）：

| 参数 | 当前值 | 旧值 | 含义 | 证据 |
| --- | --- | --- | --- | --- |
| PCM→AAC 输入窗口 | **12 AU**（1 AU≈21.333 ms → 约 256 ms） | 16 AU（≈341.3 ms） | 编码器前排队上限；16 AU 时长时间播放的内容年龄 396–435 ms，降到 12 后 292–328 ms（实测降 47–63 ms，无稳态饥饿） | `MiPlayEncoderInputWindow.cs:14`（A）；`docs/miplay-tablet-output-timestamps.md:1127–1140`（B） |
| 采集缓冲（会话开始） | **40 ms** | — | WASAPI 环回初始缓冲，不等于端到端延迟 | `MiPlayLegacySystemAudioLiveValidationEvidence.cs:43`（A） |
| 启动预缓冲 | 14 AU（≈298.7 ms） | — | 正式开流前的有序跑道；迟到成员 47 AU 见 P8 | `MiPlayLegacySystemAudioSessionRunner.cs:627–641`（A） |
```

## P3 §6.2 末新增「TS/PES 固定参数」

```markdown
| 项 | 值 | 证据 |
| --- | --- | --- |
| 每 AU 一个 PES | PID `0x1100`、stream id `0xC0` | `MiPlayMpegTsAudioMuxer.cs:18`（A） |
| PAT / PMT | PID `0x0000` / `0x0100`，program number 1 | 同上 `:25–28`（A） |
| PCR | 独立 PID `0x1000`，27 MHz（90 kHz base + 9 bit ext），只写在实际的节目表包上 | 同上 `:26`；`docs/miplay-tablet-output-timestamps.md:249–299`（B） |
| RTP | PT=33、12 B 头、SSRC=`0xDEADBEEF`、最大包 1472 B（7×188+12） | `MiPlayProtocolConstants.cs:92–97`；`MiPlayWfdAudioPacketizer.cs:20–21`（A） |
| 大 AU 分片 | 同一 RTP timestamp 跨多个 RTP 包，仅最后一包置 marker；官方抓包 753/946 B AU 各拆 2 包 | `docs/miplay-windows-audio-source-transmitter.md:476–484`（B） |
```

## P4 §6.1 末新增「3 条反向连接」

```markdown
Open 之后音箱会反向建立**三条** TCP 连接（对发送端 7274），全部由音箱发起：

| 序 | 用途 | 建立条件 | 发送端超时 | 证据 |
| --- | --- | --- | --- | --- |
| 1 | RTSP 控制（PLAY/TEARDOWN/时间偏移） | Open 写入成功后 | **10 s** | `MiPlayLegacySystemAudioSessionRunner.cs:569–574`（A） |
| 2 | 备用/辅助通道（本实现保持打开、不使用） | RTSP 后 | **10 s** | 同上 `:604–609`（A） |
| 3 | 媒体音频（`$`+24bit 长度的 RTP/TS 帧） | 辅助通道后 | **10 s** | 同上 `:618–626`（A） |

真机源端口示例：`50256/50260/50262`、`50306/50310/50312`、`39122/39126/39128`，均指向发送端 7274（`docs/miplay-windows-audio-source-transmitter.md:174–181,486–501`，B）。
```

## P5 §6.4 替换「字段」段（替换 04:506–509，保留 505/510）

**动作**：替换 04 §6.4 第 2–5 条（字段/接收端过滤/来源句），保留 §6.4 首条与末条。

```markdown
- 角色：**发送端是 UDP 服务器**（监听 36524），音箱是客户端（`TimerService::Sync`/`TimerClient::SyncEx`）；每位接收器独立校时，不跨成员复用；
- 40 字节布局（小端、单调微秒时钟；每个时间戳由收/发时刻分别写入）：

| 字节 | 写入方 | 内容 |
| --- | --- | --- |
| 0–7 | 客户端 | 客户端**发送**时刻 |
| 8–15 | 客户端 | 客户端**接收**时刻（客户端收到响应后写本地 +8） |
| 16–23 | **服务端（发送端）** | 服务端**发送**时刻（sendto 前第二次读时钟写 +16） |
| 24–31 | **服务端（发送端）** | 服务端**接收**时刻（recvfrom 后第一次读时钟写 +24） |
| 32–39 | 客户端 | 序号/保留，服务端原样保留 |

- 客户端算法（原生 `TimerAlgorithm`）：往返/处理分离后 `offset = (1−p)×(packet[24]−packet[0]) + p×(packet[16]−packet[8])`；p=0 时退化为纯单向估计（`docs/miplay-tablet-output-timestamps.md:414–423`，A）；
- 容错（原生行为）：任意**正长度** UDP 包都会被应答（不足 40 B 零填充、超长截断到 40 B），0 长度忽略；不校验源 IP、不因发送失败终止服务。Windows 共享组按此实现，单音箱旧路径仍严格 40 B + 已协商 IP（同上 `:1028–1088`，A）；
- **校准归属**：服务端只提供“同一单调时钟的时间戳服务”；offset/rate/anchor 拟合由接收端 `TimerClient::updateOutOffset` 完成。发送端**不得**在播放中用 UDP RTT 反调 `TIME_OFFSET`/PCR（同上 `:1030–1038`，A）。
```

**旧说法（⚠️冲突）**：04:507–508 写「请求：+16 写发送时间；响应：+24 写接收时间」——把服务端自己的发送/接收时刻写反了位置语义；04:509「接收端只接受已协商音箱 IP 的完整 40 B」是 Windows 侧策略，不是原生行为。

## P6 §7.1/§7.2 更正 `mediaInfoEx` 与 0x0022 复合体

**动作**：①替换 04:534 末句「全仓检索**不存在** `mediaInfoEx` 字段（负证据）」；②§7.1 表格 `0x0022` 行后补「复合体」说明。

```markdown
`mediaInfoEx` 的负证据只对 `vendor/castfabric` 副本成立；**MPFW 真机证据里存在**：0x0022 复合通知体与启动心跳 0x001B 的 ACK 都会回显 `mediaInfoEx`（含 Windows/System Audio/duration/device state 等字段），实现解析器要按“复合 JSON + first-audiopcm 状态”处理，不能因出现未知字段停止解析（旧实现曾在第 17 字节后停止并拒绝尾部 `uint32 type 0x06`）。来源：`docs/miplay-windows-audio-source-transmitter.md:397–414,657–681,703–724`（B）。

0x0022 复合体（R→S，接收器自有序号，**不是 ACK**）：

| 组成 | 观测值/含义 | 证据 |
| --- | --- | --- |
| `first-audiopcm` | `=1`：接收器已收到首个音频帧；`first-audiopcm-buffer-time` 常为 0 | 同上 `:703–724`（B） |
| `mediaInfo` / `mediaInfoEx` | 文本元数据回显（含 mDeviceState 等） | 同上（B） |
| `state` | `2`=播放、`3`=暂停；会随媒体状态异步变化 | `docs/miplay-tablet-output-timestamps.md:881–883`（B） |
| 体指纹 | 158 B 体 SHA-256 `871BA314…15014`（抓包指纹，非 ACK 身份） | `MiPlayLegacySourceStatusQueryEvidence.cs:34–35`（A） |
```

## P7 §7.3 替换为「进度：静态有映射、运行未观测」

```markdown
- **0x0010 GetPosition / 0x0011 _Ack**：LX06 1.88.51 `mpas` 确认命令分发表映射（请求 `0x679e4`、Ack `0x67a0c`、handler `0x67ac0`），但该静态样本是**无播放抓包**（`RequestObservedOnRealSource=false`、`NormalAcknowledgementObservedOnRealReceiver=false`）；Windows 实现**未使用**该命令。结论：命令存在（A），线上语义与可用性未验证（C）。
- 正向进度由媒体时间线表达（PES/RTP 时间戳 + 组 `TIME_OFFSET`），不是独立字段；反向无“播放到第几秒”回传证据（C）。
- 来源：`MiPlayLegacySourceStatusQueryEvidence.cs:54–63`（A/B）；`MiPlayProtocolConstants.cs:36–37`；`docs/miplay-tablet-output-timestamps.md:371–377`。
```

## P8 §8.1 替换组会话模型（替换 04:556–560 五条 bullet，补充实现级细节）

```markdown
组会话是**一个发送端对象 + N 个成员发送端**；组上限 63 由 `MaximumParticipantCount=63` 与 `participantRoutes.Count is <2 or >63` 双重断言（`MiPlaySharedAudioSession.cs:15,103`，A）。

| 维度 | 实现事实 | 证据 |
| --- | --- | --- |
| 采集/编码 | 一次 PCM 共享采集；**每声道路由各一个编码器**（左/右组分别编码自身声道）；同组（同路由）成员**共享同一份 AAC AU**，不重复编码 | `MiPlaySharedAudioSession.cs:25,33–58,224–268`；`MiPlaySharedRouteEncoder.cs:34–85`（A） |
| 发送队列 | 每成员独立发送队列 + 独立 packetizer 状态（RTP seq、TS CC、AU index、next media position），迟到成员从历史起点恢复快照 | `MiPlaySharedAudioSession.cs:32–60,437–457`；`android/README.md:17`（A） |
| 写入屏障 | 每个 live AU 需“全员写完成”才推进共享时间线（`SharedCompletionCoordinator`；被移除成员的取消不阻塞其余成员） | `MiPlaySharedAccessUnitCoordinator.cs:35–97`；`MiPlaySharedSendCompletionCoordinator.cs:19–80`（A） |
| 历史缓存 | 广播缓存保留 **64 AU**；迟到成员入场先补 **47 AU**（≈1002.7 ms，1 s 窗口）历史再进入实时流，边界不重写组时钟 | `MiPlaySharedAccessUnitBroadcast.cs:13,29–34`；`MiPlaySharedStartupAccessUnitBuffer.cs:12–15`（A） |
| 左右声道路由 | `AudioChannelRoute`（Stereo/Left/Right）；立体声模式左右组各 ≥1 台、合计 2–63；单台时按原始立体声 | `README.md:56–58`；`android/README.md:38`（A/B） |
```

## P9 §8.2 替换时间基准段（04:564–567）

**动作**：整段替换。

```markdown
- **组 `TIME_OFFSET` 单次选值 + 提交**：以“操作类型 + 共享媒体位置”为组更新标识，第一个到达的成员算出候选值，其余成员复用同一值；每次更新带组序号，旧成员迟到的 socket 写入不能回滚已提交的新值（`MiPlaySharedTimeOffsetState.cs:11,54–108`，A）；
- **候选可见性**：值仅在对应 RTSP `TIME_OFFSET` 实际写成功后提交；动态加入成员只读当前组值，不重算（`docs/miplay-tablet-output-timestamps.md:938–997`，A）；
- **ACK 策略（⚠️更正）**：原生发送端**从不等待** TIME_OFFSET 应答（`onReceiveTimeOffset` 直接 `return 0`，不检查状态/body）；Windows 共享组自 0.2.4.31 不等初始 ACK、0.2.4.35 不等运行期 ACK，0.2.4.38 起非 200/带 body 的响应也只记录不结束播放。**仅单音箱旧路径**仍要求同 CSeq 的空体 `RTSP/1.0 200 OK`（`docs/miplay-tablet-output-timestamps.md:183–211,466–497,702–738`，A/B）；
- **PCR 两套模式**（2^33×300 取模；PCR 只写在表包上）：

| 模式 | PCR 取值 | 用途 | 证据 |
| --- | --- | --- | --- |
| Windows 旧模式 | `(captureUs − playbackDelay) × 27`，capture 为采集时刻 | 0.2.4.32 前仅写 90 kHz base、ext=0 | `MiPlayWfdMediaClock.cs:87–104`；`docs/miplay-tablet-output-timestamps.md:249–315`（A） |
| 平板/共享模式 | `packetizationNowUs × 27`（打包瞬间，不减 delay），base+ext 同值广播全员 | 0.2.4.39 起共享组 | `MiPlayWfdMediaClock.cs:110`；`docs/miplay-tablet-output-timestamps.md:781–851`（A） |

- **共同原点**：首帧 `TIME_OFFSET` 与首 PCR 应同源。平板语义 = `TimerWork.serverNow − normalizedFirstPts + playbackDelay`（默认 1 000 000 µs，选项 `0x10003d` 可改）；抓包回算与新公式差 **5.290 ms**（< 1 AU），属抓包快照不同刻，不是逐 tick 相等（同上 `:781–826`，B）；
- 原“默认 1 秒回退值”只为代码回退，**默认值 ≠ 实测延迟**（`docs/miplay-tablet-output-timestamps.md:87–88`，A/C）。
```

## P10 §8.3 替换组级控制段（替换 04:571–573 三条 bullet，保留标题）

```markdown
- **Pause/Resume**：唯一走**组代次广播**的命令族。一次广播快照“当前已注册且在播放”的成员、分配 `++generation`、`Task.WhenAll` 逐成员经各自原 RTSP 控制连接写入；播放中被移除者立即注销、不进入下一轮（`MiPlaySharedPlaybackControlCoordinator.cs:38–72`；`MiPlaySharedAudioSession.cs:548`，A）。Resume 与运行期 TIME_OFFSET 共用同一代次 → 只采用首个候选、同值写全员（`docs/miplay-tablet-output-timestamps.md:999–1026`，B）；
- **Close/Stop（⚠️更正）**：**不**走组广播，逐成员关闭（对应平板 `stopSingleMirror/deleteMirror`）；移除一台不影响整组；`Close 0x0002` 先行，失败再取消传输（同上 `:863–890`，A/B）；
- **显式 Pause 必须对齐采集/编码**：先停采集（`AudioRecord.stop`）→ 再发接收器 Pause；Resume 反序：先重启采集并唤醒编码回调 → 更新组 TIME_OFFSET → 再发 Resume。Windows 0.2.4.47 起两级门控：Pause 关编码输入+媒体输出、释放采集、清未消费 PCM，再发命令；普通静音/采集缺口仍继续发 AAC 静音、不触发 Pause（同上 `:1090–1125`，A/B）；
- **音量后端（⚠️更正：不存在“组级总音量 + 单音箱”两条已实现路径）**：

| 后端 | 状态 | 说明 | 证据 |
| --- | --- | --- | --- |
| 接收器音量 0x000C | **唯一已实现** | 4 B 无符号大端 0–100；ACK 0x000D 必须匹配命令+序号+同值，3 s 超时；仅 Streaming 态接受；逐成员下发 | `MiPlaySetVolumePayloadCodec.cs:12–37`；`MiPlayLegacySystemAudioSessionRunner.cs:125–129`（A） |
| 组级总音量 | **未实现聚合** | 无专用命令/一致性语义；README/android 的“总音量”在实现层等价于逐成员各发一次 0x000C（未真机验证） | `android/README.md:18`；`README.md:13`（C） |
| 本地/PC 音量、静音 | 未实现 | sparse MiPlay 目录无 `LocalVolume/MasterVolume/SetMute`；调 PC 音量只改变采集内容（副作用未验证） | 全目录检索无命中（A/C） |
| 接收器主动音量事件 | 未观察 | 官方手机 logcat 有同值 `onVolumeNotify`；Windows 只从 ACK 更新，UI 可能不同步 | `docs/miplay-windows-audio-source-transmitter.md:764–773`（C） |

- **恢复策略**：输入停顿（手机暂停）与网络阻塞分开；阻塞成员 >3 s 从组内移除（单独），按 0.5/1/2/3/5 s 退避最多重连 5 次，仍失败则保留声道、每 10 s SSDP 重发现并加入原组（同 UDN、最新地址）；采集/编码/时间线不重启（`docs/miplay-tablet-output-timestamps.md:885–890`，B）。
```

## P11 新增 §8.5「组启动门控（Windows 共享组实现，16 步）」

```markdown
### 8.5 组启动门控（Windows 共享组实现，16 步）

| # | 阶段 | 条件/动作 | 超时/阈值 | 失败现象 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 1 | 8899 控制引导 | 收 0x0028 → 9 帧引导 → 预开播心跳 | — | 0x0058 后无 0x0059 → S12 10053 | `docs/miplay-windows-audio-source-transmitter.md:29–52`（B） |
| 2 | 采集/编码器启动 | 与 RTSP 并行，不阻塞 Open | — | aac_mf 首包约 4.2 s | 同上 `:683–724`（B） |
| 3 | Open 前置断言 | TCP listener、UDP 应答器、反向连接容量 3、AAC/TS 管线就绪 | — | 任一不满足拒发 Open | `MiPlayLegacySystemAudioSessionRunner.cs:541–545`（A） |
| 4 | 发 7 帧控制台账 + Open 0x0000 | WFD URL | — | 台账不匹配即失败 | 同上 `:550–559`（A/B） |
| 5–7 | 三条反向 TCP | RTSP / 辅助 / 音频 | 各 **10 s** | 三条各自超时错误 | 同上 `:569–574,604–609,618–626`（A） |
| 8 | 启动跑道 | 14 AU 有序预缓冲（迟到成员 47 AU） | — | 编码/注册失败 | 同上 `:627–641`（A） |
| 9 | PLAY / 首 TIME_OFFSET | 等 RTSP PLAY 与首偏移 | **10 s** | 未达 PLAY 超时 | 同上 `:651–656`（A） |
| 10 | SetMediaInfo 0x0012 | 11 字段 JSON（Windows/System Audio） | — | 写失败/JSON 非法 | 同上 `:657–681`（A） |
| 11 | 组 TIME_OFFSET | 首成员算候选 → 组内单值 | 写 3 s | 组内不一致拒绝 | 同上 `:682–703`（A） |
| 12 | RTSP 后置就绪 | 0.2.4.31+ 不等首偏移 ACK | 10 s | 超时 | 同上 `:704–709`（A） |
| 13 | 媒体屏+跑道屏 | `SynchronizeMediaAsync` + `SynchronizeAccessUnitRunwayAsync` | — | 组不齐 | 同上 `:713–719`（A） |
| 14 | 后置控制/心跳锚定 | 心跳锚到开播前最后一拍（preOpen + 5 s 整数倍） | 5 s/15 s | 心跳错拍导致误判死 | 同上 `:739–759`（A/B） |
| 15 | 播放状态就绪 | 等 `first-audiopcm=1` + `state=2`（被动，不发 Pause/Resume） | 超时锚定首媒体写 | 旧实现把取消 Task 当就绪 | `docs/miplay-windows-audio-source-transmitter.md:416–460,683–724`（B） |
| 16 | 开流 | 21.333 ms 节拍写 RTP；首媒体写触发就绪超时锚点 | 媒体写 3 s | socket 阻塞 → 移除成员 | `MiPlayLegacySystemAudioSessionRunner.cs:31,2232`（A） |

liveness 汇总：心跳 5 s 发送、15 s 无活动判死、1 s 检查周期、命令 ACK 3 s、媒体写 3 s、启动各段 10 s（`MiPlaySharedRuntimeControlChannel.cs:10–12`；`MiPlayLegacyStreamingHeartbeatPlan.cs:14`，A）。
```

## P12 新增 §8.6「延迟数字总表」

```markdown
### 8.6 延迟数字总表（设定 vs 测量 vs 未测）

| 量 | 数值 | 类型 | 来源 |
| --- | --- | --- | --- |
| 播放延迟常量（5 GHz） | 800 000 µs | 设定（协议常量） | `MiPlayProtocolConstants.cs:99`（A） |
| 播放延迟常量（其他网络） | 1 000 000 µs | 设定（默认 `TIME_OFFSET` 提前量） | 同上 `:100`（A） |
| 播放延迟常量（系统音频） | 0 µs | 设定 | 同上 `:101`（A） |
| 播放延迟允许范围 | 0–2 000 000 µs | 设定 | 同上 `:102–103`（A） |
| 启动预缓冲 14 AU | 298.7 ms | 设定（1 AU=21.333 ms） | `MiPlayLegacySystemAudioSessionRunner.cs:627–641`（A） |
| 迟到成员历史 47 AU | 1 002.7 ms | 设定 | `MiPlaySharedStartupAccessUnitBuffer.cs:12–15`（A） |
| 编码输入窗口 12 AU | 256 ms（旧 16 AU=341.3 ms） | 设定（0.2.4.48 改） | `MiPlayEncoderInputWindow.cs:14`（A） |
| 采集初始缓冲 | 40 ms | 设定 | `MiPlayLegacySystemAudioLiveValidationEvidence.cs:43`（A） |
| 编码内容年龄（16 AU → 12 AU） | 355–376 ms → 292–328 ms | 实测（回放） | `docs/miplay-tablet-output-timestamps.md:1127–1140`（B） |
| 长播内容年龄 | 396–435 ms（16 AU 期） | 实测（23 min 级） | 同上 `:702–709`（B） |
| `TIME_OFFSET − 首 PCR` | ≈994.7 ms（约 1 s 类） | 实测反推（抓包） | `docs/miplay-windows-audio-source-transmitter.md:325–333`（B） |
| 平板公式与抓包回算差 | 5.290 ms（< 1 AU） | 实测（抓包快照） | `docs/miplay-tablet-output-timestamps.md:824–826`（B） |
| aac_mf 首包启动延迟 | ≈4.2 s | 实测（单次，含冷启动） | `docs/miplay-windows-audio-source-transmitter.md:683–724`（C） |
| 声学延迟探针（一次） | 530 ms，相关系数 0.888 | 实测（单次、非配对） | `docs/miplay-tablet-output-timestamps.md:164–172`（C） |

**未测**：PC→人耳端到端延迟；多音箱真实声学同步误差（未做配对麦克风测量）；接收器内部播放缓冲深度（只有 PCR 反推）。UI 上 0–2000 ms“缓冲延迟”= 发送端 `TIME_OFFSET` 提前量，不是实测延迟（`android/README.md:37`；`README.md:106`，B）。
```

## P13 §4.7 末新增「固件/OS 对时钟与控制行为影响」

```markdown
| 环境 | 对时钟/控制行为的影响 | 证据 | 置信度 |
| --- | --- | --- | --- |
| LX06 1.88.51（mpas/mpap 静态） | 命令分发表完整（0x0000/0x002E/0x002F/0x0040 解析前先 0x0041/0x0012 立即 ACK）；0x0058 不在外部分发表；mpap 负责 `wfd://`→`rtsp://…/wfd1.0/streamid=0` 与低延迟音频接收 | `docs/miplay-lx06-mpas-receiver-evidence.md:503–672`（A） | A |
| LX06 1.94.13（真机出声） | 接受 0x0040/Open/RTSP/媒体；镜像模式 2 下 `0x0014` 不回 `0x0015` 而发异步 0x0022；首个音频后自动 state=2 | `docs/miplay-windows-audio-source-transmitter.md:462–514,657–681`（B） | B |
| S12（真机） | 安全认证后首个 post-auth 0x0058 即 10053 关闭；官方身份帧仍被拒 → 会话生命周期/顺序与 LX06 不同 | `docs/miplay-post-auth-official-command-order.md:1–90`（B/C） | C |
| Mi13P / OS3.0.313（发送端） | 官方播放期无 Pause/Resume/SetMediaInfo 之外的按键事件；`TIME_OFFSET` CSeq 5；0x0022 状态通知驱动就绪；音量 0x000C 4 B | 同上；`docs/miplay-windows-audio-source-transmitter.md:416–460,726–773`（B） | B |
```

## P14 §9.1 / §9.2 缺口与更正

**动作 1**：§9.1 表格行修改（下列行整体替换）。

```markdown
| 5 | `0x0022` media-info 通知的完整字段表 | 影响状态机与 UI 同步 | 已恢复复合体骨架：`first-audiopcm(+buffer-time)`、`mediaInfo/mediaInfoEx`、`state(2/3)`、158 B 体指纹；完整字段仍未穷举（B/C） |
| 7 | 各固件版本（LX06 1.88.51/1.94.13、S12、新澎湃 OS）的 8899 行为差异矩阵 | 兼容性 | 已有认证维度矩阵（§4.7）；时钟/控制维度见本文件 P13 补丁（B/C） |
| 9 | 音箱侧 reaper/keepalive 精确阈值 | 影响长连接稳定性 | **已恢复**：心跳 5 s、15 s 无活动判死、1 s 检查（A）；单音箱与组路径一致 |
```

**动作 2**：§9.1 表格末尾追加 6 行（沿用 04 列格式）。

```markdown
| 10 | 节目表刷新位置两说（代码 13+5k vs 早期实跑 0,10,15,20…） | 接收端兼容性 | 以代码 13+5k 为准；用 0.2.4.48 重抓确认（B） |
| 11 | 多音箱真实声学同步误差未测 | 不能承诺“同步”精度 | 仅时间线一致性与一次 530 ms 相关系数；需配对麦克风测量（C） |
| 12 | 63 台上限未做规模验证 | 大组稳定性未知 | 代码/协议上限已证（A），实机仅 2–3 台（C） |
| 13 | `PcmFrameBuffer.MaximumBufferMilliseconds` 数值未知 | 采集环形缓冲上限不明 | sparse clone 缺 `src/DLNACast.Core/Audio`；仅见引用 `MiPlaySharedAudioSession.cs:183`（C） |
| 14 | 运行期 `TIME_OFFSET` 响应“观察即忽略”的边界未逐版本验证 | 旧版本可能因非 200 断流 | 0.2.4.31/.35/.38 已按版本记录；跨固件未验证（B） |
| 15 | 单音箱路径与共享组路径的时钟行为差异未系统对照 | 单台与多台表现可能不同 | 已知：单台仍等 ACK、PCR 用旧模式；共享组不等 ACK、PCR 共享模式（A/B） |
```

**动作 3**：§9.2 末尾追加更正记录。

```markdown
10. **“组级总音量 + 单音箱音量两条命令路径并存”不成立**：实现层只有接收器音量 0x000C（逐成员），无组级聚合命令；README/android 的“总音量”是 UI/目标描述，不是已实现协议路径（A/C）。
11. **“Pause/Resume/Stop 均为组级广播”需收窄**：仅 Pause/Resume 走组代次广播；Close/Stop 逐成员（移除单台不关闭整组）（A/B）。
12. **“全仓不存在 `mediaInfoEx`”只对 castfabric 副本成立**：MPFW 真机 0x0022/0x001B 中回显 mediaInfoEx，解析器不得因未知字段停止（B）。
13. **“运行期 TIME_OFFSET 需匹配 ACK”不成立**：原生从不等待；Windows 共享组 0.2.4.35+ 不等，单音箱旧路径才等（A/B）。
14. **§6.4 40 B 字段位置语义更正**：+16 为服务端发送时刻、+24 为服务端接收时刻；容错与校准归属见 P5（A）。
```

---

## 附：04 已覆盖、本清单不重复的内容

| 04 位置 | 已覆盖 | 结论 |
| --- | --- | --- |
| §0 多设备速览、§3.3 命令表、§5.1 引导序列 | 63 台、共享 PTS、动态加入、命令号族 | 无需补丁 |
| §6.2 基本管线（AAC/ADTS/TS/RTP）、§6.4 40B 存在性 | 48k/16bit/立体声/256kbps、7B ADTS、188B TS、PT33 | 仅补 P1–P5 细节 |
| §7.2 文本元数据存在、封面/歌词无证据 | mTitle/mSourceName/mDeviceState | 仅补 P6 更正 |
| §7.4 按键/遥控无证据 | 接收端按键回传无任何证据 | 结论一致，无需改 |

**建议合并顺序**：P5（时钟基础）→ P9/P10（多设备/控制更正）→ P1–P3（媒体参数）→ P8/P11/P12（组实现与门控）→ P4/P13 → P6/P7 → P14（缺口/更正）。理由：先修事实冲突，再补细节，避免 §9.2 更正与正文互相矛盾。
