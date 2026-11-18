# MiPlay 多设备协同与时钟/控制事实手册

> 整理对象：本地 sparse clone `E:\Project\miair_play\.research\mpfw`（SUlTlUS/MiPlayForWindows）中的 **docs 逆向记录** 与 **src/DLNACast.Core/MiPlay 现有实现**。
>
> 覆盖范围：Windows 端 MiPlay 发送器 0.2.4.29–0.2.4.48 的共享组会话、平板（Android 官方发送端）时钟链逆向、音箱（LX06/S12）接收端 mpas/mpap 静态证据、真机听音验证记录。
>
> 置信度定义：
>
> - **A** = 代码或固件/库反汇编直接证实（可由仓库文件复核）
> - **B** = 多次实测（真机抓包、多次回放实验）或代码+真机交叉验证
> - **C** = 单次观测、单次实验或推断（含"文档结论但未复跑"）
>
> 所有路径均相对于 `.research/mpfw`。行号来自本次阅读；范围写法（如 `:69–74`）表示证据位于该行段。
>
> 版本基线：
>
> | 项 | 值 | 来源 | 置信度 |
> |---|---|---|---|
> | Windows 应用版本跨度 | 0.2.4.29 → 0.2.4.48（多设备相关改动） | `docs/miplay-tablet-output-timestamps.md:1–17`、各阶段小节 | A |
> | LX06 主证据固件 | 1.88.51（mpas/mpap 静态地址）、1.94.13（真机听音） | `docs/miplay-lx06-mpas-receiver-evidence.md:1–1087`、`docs/miplay-windows-audio-source-transmitter.md:9–19` | B |
> | mico 固件镜像 | `mico_all_b9cbb_1.74.1.bin`，SHA-256 `73058C64…83624C`，HDR1/LX06/1.74.1，build 2021-04-25 | `docs/miplay-lx06-firmware-receiver-stack.md:23–29` | C（仅启动/桥接证据，非播放协议） |
> | 手机发送端 | Xiaomi 13 Pro（Mi13P），HyperOS/OS3.0.313 | `docs/miplay-post-auth-official-command-order.md:1–90` | B |
> | mpas 静态样本 | `artifacts/firmware/mico_lx06_1.88.51/rootfs-extracted/usr/bin/mpas`，SHA-256 `9336BA754E86…D805C43` | `src/DLNACast.Core/MiPlay/MiPlayLegacySourceStatusQueryEvidence.cs:37–43` | A |

---

## 1. 媒体管线与节拍

### 1.1 端到端链路（Windows 发送端）

```
系统/应用 PCM 采集
  → 共享 PCM 单拍（一次读取、一次分发，不按接收器重复计时）
  → FFmpeg(aac_mf) AAC-LC 编码（ADTS 输出，256 kbit/s）
  → ADTS AU 归一化（MPEG-2 AAC-LC / 48 kHz / 立体声）
  → MPEG-TS 复用（PAT/PMT/PCR/PES，每 AU 一个 PES）
  → RTP（PT=33，SSRC=0xDEADBEEF，90 kHz 时间戳，必要时同时间戳分片）
  → `$` 交织帧（1B magic + 3B 大端长度）写入音箱回连的 TCP 媒体连接
```

| 步骤 | 关键参数 | 来源 | 置信度 |
|---|---|---|---|
| PCM 采集 | 48 000 Hz / 16 bit / 2 ch；WASAPI 环回；启动时采集缓冲 40 ms | `docs/miplay-windows-audio-source-transmitter.md:291–305`、`src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioLiveValidationEvidence.cs:43` | B（40 ms 为真机运行记录值） |
| PCM 采集缓冲上限 | `PcmFrameBuffer.MaximumBufferMilliseconds`（**数值未读取**：sparse clone 只含 `src/DLNACast.Core/MiPlay`，`Audio` 目录不在本地） | `src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:183`、`MiPlaySharedRouteEncoder.cs:37` | C（引用存在，值未知） |
| AAC 编码 | `-c:a aac_mf`，`-profile:a 1`（AAC-LC），48 kHz、2 ch、16 bit 输入；`-b:a 256000`（协议常量），`-probesize 32`，`-flush_packets 1`，输出 `-f adts` | `src/DLNACast.Core/MiPlay/MiPlayFfmpegAacEncoder.cs:11–17,36–73`；码率常量见 `MiPlayProtocolConstants.cs:87`；实跑 256 kbit/s 见 `docs/miplay-windows-audio-source-transmitter.md:268–289` | A（参数）/ B（256 kbit/s 实跑） |
| 编码器输入窗口 | 默认 12 帧（≈12×1024/48000=256.0 ms）；历史默认 16 帧（≈341.3 ms），0.2.4.48 由 16→12 | `src/DLNACast.Core/MiPlay/MiPlayEncoderInputWindow.cs:14`；`docs/miplay-tablet-output-timestamps.md:1127–1140` | A / B |
| ADTS 归一化 | 统一改写为 MPEG-2 AAC-LC 48 kHz 立体声 ADTS 头后再复用 | `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs`、`MiPlayAdtsStreamParser.cs`、`docs/miplay-windows-audio-source-transmitter.md:194–206` | A |
| TS 复用 | PAT PID 0x0000、PMT PID 0x0100、PCR PID 0x1000、音频 PID 0x1100、program 1；ADTS over PID 0x1100 / stream id 0xC0；一个 AU = 一个 PES | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:17–28` | A |
| RTP | PT 33、SSRC `0xDEADBEEF`、12B 头、单 RTP 最大 1472B、TS 包 188B、每 RTP 最多 7 个 TS 包（(1472−12)/188=7），marker 仅在最后分片 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:92–97`、`MiPlayWfdAudioPacketizer.cs:20,174–189` | A |
| TCP 承载 | MiPlay WFD 交织帧：`$`（1B）+ 3B 大端长度 + 负载 | `src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs`；实抓首表包 1332 线字节 / 682B AAC 负载 | A / B |

### 1.2 帧节奏与 90 kHz 时间戳

| 事实 | 数值 | 来源 | 置信度 |
|---|---|---|---|
| AAC 帧长 | 1024 samples / 48 kHz = **21.333… ms** | `src/DLNACast.Core/MiPlay/MiPlayCapturePresentationTimeline.cs:11`（`NominalAccessUnitMicroseconds = 21_333`） | A |
| 90 kHz 每帧步进 | **1920 ticks**（=1024×90000/48000） | `src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:21` | A |
| 共享输出 PTS 计算 | `pts_us = floor(AU_index × 1024 × 1 000 000 / 48 000)`，避免逐帧累加 21 333 µs 的舍入漂移 | `src/DLNACast.Core/MiPlay/MiPlaySharedOutputTimeline.cs:131–136` | A |
| PES/RTP 时间戳 | 同一 `presentationPosition90k` 同时写入 PES PTS 与 RTP 头；RTP 取低 32 位，PES 33 位，会话内保留未回绕位置 | `src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:141–147,191–208` | A |
| 捕获期量化 | 前 19 个 AU 沿用官方抓包的”微秒量化”时间戳（`floor(index×21333µs×90000/1e6)`），之后改为精确 1920 ticks/AU | `src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:219–242`；官方抓包量化见 `docs/miplay-windows-audio-source-transmitter.md:476–484` | A |
| 表包插入位置 | AU index 0 必带 PAT/PMT/PCR；此后 `index ≥ 13 且 (index−13) % 5 == 0`（即 13,18,23,…） | `src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:23–24,244–250` | A |
| 表包插入位置（历史观测差异） | 早期 Windows 静音实跑表包位于 0,10,15,20,25,…；官方手机捕获为 0,13,18,23,… | `docs/miplay-windows-audio-source-transmitter.md:194–206,221–260,476–484` | B（差异原因未解释，见 §10） |

### 1.3 首包突发与启动节拍

| 事实 | 说明 | 来源 | 置信度 |
|---|---|---|---|
| 启动预缓冲 | 单音箱/共享组初始成员：先填 **14 个 AAC AU**（≈14×21.333=298.7 ms）再起播；共享组迟到成员：**47 个 AU**（≈1002.7 ms） | `src/DLNACast.Core/MiPlay/MiPlayStartupAccessUnitBuffer.cs:14`、`MiPlaySharedStartupAccessUnitBuffer.cs:12–15`、`MiPlayLegacySystemAudioSessionRunner.cs:635–640` | A |
| 捕获的启动发送时刻表（19 帧） | 相对首帧 due（ms）：0.000, 0.000, 0.812, 0.812, 3.463, 4.230, 20.360, 22.199, 23.864, 40.903, 42.905, 62.727, 84.784, 111.306, 128.829, 148.735, 170.391, 202.805, 211.654；之后按 21.3333 ms 标称节拍 | `src/DLNACast.Core/MiPlay/MiPlayWfdStartupPacingPlan.cs:11–19,30–35` | A（表）/ B（来自官方抓包） |
| 首包突发含义 | 前两帧间隔 0 ms（成对突发），随后出现 0.8–4 ms 的短间隔与最长 ~38 ms 的启动抖动；19 帧后进入稳定 21.333 ms | 同上 | A |
| 稳态发送间隔（实测） | 正常 ~20.8–21.9 ms；回放统计范围 14.2–32.7 ms；含注入卡顿时 0.158–43.842 ms | `docs/miplay-tablet-output-timestamps.md:164–172,340–345,371–377,885–890` | B |
| 静音帧 | 采集静音时仍按 48 kHz 生成完整零帧继续编码/发送，不改变帧节奏（不丢帧） | `src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:224–268`（`RunFanOutAsync`）；`docs/miplay-tablet-output-timestamps.md:332–360` | A |
| 采集断流恢复 | 断流 ≥2 帧（42 667 µs）触发重锚；恢复静音帧由唯一采集路径产生，各接收器不再各自补零 | `src/DLNACast.Core/MiPlay/MiPlayCapturePresentationTimeline.cs:12`、`docs/miplay-tablet-output-timestamps.md:332–360` | A / B |
| 编码器启动注水 | aac_mf 在 12 帧窗口下首包 ~84–97 ms；16 帧 ~87 ms；4/6/8 帧无法在期限内产出首个 AAC；10 帧可启动但稳态 18 次饥饿 | `docs/miplay-tablet-output-timestamps.md:1127–1140` | B |

---

### 1.4 传输通道与端口

| 通道 | 协议/方向 | 端口 | 内容 | 来源 | 置信度 |
|---|---|---|---|---|---|
| 控制命令 | TCP，发送端→接收器（发送端主动 connect） | 8899 | `$` 帧：命令/序号/ACK，引导、心跳、音量、媒体信息、Pause/Resume | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:84`；`docs/miplay-windows-audio-source-transmitter.md:9–19` | A / B |
| 反向 RTSP 控制 | TCP，接收器→发送端（接收器主动回连） | 发送端监听 7274（默认）；WFD URL `wfd://<source-ip>:7274?mirrorMode=1` | 第一条回连：RTSP 控制（PLAY 应答、SETUP、CSeq 5 初始 `TIME_OFFSET`、运行期 `TIME_OFFSET`） | `docs/miplay-windows-audio-source-transmitter.md:174–181`；`src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:85` | A / B |
| 反向辅助通道 | TCP，接收器→发送端 | 同 7274 目标端口（接收器侧不同源端口） | 第二条回连：本仓库实现中"未使用但保持打开" | `docs/miplay-windows-audio-source-transmitter.md:174–181` | B |
| 反向媒体通道 | TCP，接收器→发送端 | 同 7274 目标端口（接收器侧第三条源端口） | `$`+24bit 大端长度的 RTP/MPEG-TS 交织帧 | `docs/miplay-windows-audio-source-transmitter.md:194–206,486–501` | A / B |
| UDP 校时应答 | UDP，接收器→发送端 | 发送端监听 36524（每次会话由接收器发起） | 40 字节、以发送端单调时钟回填 | `docs/miplay-windows-audio-source-transmitter.md:174–181`；`docs/miplay-tablet-output-timestamps.md:395–433` | A / B |
| 应用防火墙 | Windows MSIX 入站规则 | TCP 49555–49565 | 安装包声明的入站范围（与 7274 回连不重叠，故回连需应用自身监听） | `README.md:102` | A（声明）/ C（实际放行未验证） |

说明：反向回连 3 条连接的目标端口在测试中分别为 `50256/50260/50262`、`50306/50310/50312`、`39122/39126/39128`（接收器侧源端口），发送端统一监听 7274；"第三条是音频"由真机抓包确认（`docs/miplay-windows-audio-source-transmitter.md:221–260,481–486`）。

## 2. 时间基准

### 2.1 三类时钟/时间量

| 时间量 | 载体 | 来源 | 置信度 |
|---|---|---|---|
| PCR（27 MHz） | MPEG-TS 表包内 6 字节：33 位 base + 9 位 extension；base 单位 90 kHz | `src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:153–163`；平板链 `docs/miplay-tablet-output-timestamps.md:59–67` | A |
| PES PTS / RTP 时间戳（90 kHz） | 共享输出时间线生成；PTS 取 33 位、RTP 取低 32 位 | `src/DLNACast.Core/MiPlay/MiPlaySharedOutputTimeline.cs:71–76`、`MiPlayWfdAudioPacketizer.cs:141–147` | A |
| TIME_OFFSET（µs） | RTSP `SET_PARAMETER`/响应时间字段（CSeq 5 首包；运行期再次下发） | `docs/miplay-tablet-output-timestamps.md:196–211,466–497`；`src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:38–56` | A / B |

**µs 单位证据**：官方 cseq5 TIME_OFFSET = `9,633,364,443`（µs，约 2.68 h 单调时钟），对应首 PCR `866,913,276`@90 kHz = 9,632,369,733.3 µs，差值 ≈994,709.7 µs（≈1 s 播放延迟类）→ 单位只能是 µs（`docs/miplay-windows-audio-source-transmitter.md:313–333`，B）。

### 2.2 PCR 来源（两套模式）

| 模式 | PCR 计算公式 | 语义 | 来源 | 置信度 |
|---|---|---|---|---|
| 平板原生（逆向） | `PCR27 = ALooper::GetNowUs() × 27`，按 300 拆 base/extension（保留位 0x7E）；`GetNowUs` = clock id 4 减首次调用原点，库内单调 | 包化瞬间读本机单调时钟；**不含 AAC 采集时间，也不减播放缓冲** | `docs/miplay-tablet-output-timestamps.md:59–67` | A |
| Windows 0.2.4.39+ 共享组 | 每个 AU 在共享锁内只计算一次 `PCR27 = packetizationNowUs × 27`，同一 base/extension 复用到所有接收器；仅表包写 PCR | 复刻平板"共同原点/同一包时刻" | `docs/miplay-tablet-output-timestamps.md:781–851`；`src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:110–111` | A（公式）/ B（回放） |
| Windows 单音箱（旧） | `PCR27 = (monotonicUs − playbackDelayUs) × 27 mod (2^33×300)`；0.2.4.32 起写 9 位 extension | 采集时间减缓冲；非平板共同原点 | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:87–104`；`docs/miplay-tablet-output-timestamps.md:249–315` | A |
| 首 PCR（单音箱/首表包） | `initialPCR90k = (TIME_OFFSET − playbackDelay) mod 2^33` | 使接收器"TIME_OFFSET − PCR"≈播放缓冲 | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:58–80`；`docs/miplay-windows-audio-source-transmitter.md:341–347` | A |

> 说明：0.2.4.30 只把共享 RTP/PES 改为输出时钟；PCR 直到 0.2.4.39 才与首 TIME_OFFSET 共用"平板共同原点"（`docs/miplay-tablet-output-timestamps.md:15–17,781–851`，B）。

### 2.3 TIME_OFFSET 来源与运行期提交

| 事实 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 平板公式 | `TIME_OFFSET = serverNow(ClockSync) − firstAudioPts(µs) + playbackDelay`，首音频写入时一次算好并写给组内全部 sender | `docs/miplay-tablet-output-timestamps.md:69–74,791–802` | A |
| 播放延迟选项 | 读 option `0x10003d`，**回退默认 1 000 000 µs** | 同上 :69–74、:187–195 | A |
| Windows 协议常量 | 5 GHz 类 800 000 µs；其他网络类 1 000 000 µs；系统音频 0 µs；可配置范围 0–2 000 000 µs | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:99–103` | A |
| Windows 默认取值 | `PlaybackDelayMicroseconds` 默认 = `OtherNetworkPlaybackDelayMicroseconds` = 1 000 000 µs | `src/DLNACast.Core/MiPlay/MiPlayCastContracts.cs:61` | A |
| Windows 0.2.4.39 首偏移 | 归一化首 AAC PTS=0 后：`serverNow − 0 + playbackDelay`；所有初始成员取同一较晚的服务器时钟候选；CSeq 5 写入 TIME_OFFSET 后才 Ready | `docs/miplay-tablet-output-timestamps.md:808–820`；`src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:691–702` | A / B |
| 运行期更新 | 组级唯一选值：`(操作类型, 共享媒体位置)` 为更新标识；最先到达成员算候选，其余成员复用同值；每个更新有组序号，旧成员的迟到写不能回滚新值；候选在至少一条 RTSP TIME_OFFSET 真正写出后才对动态加入者可见 | `src/DLNACast.Core/MiPlay/MiPlaySharedTimeOffsetState.cs:54–108,113–122`；`docs/miplay-tablet-output-timestamps.md:970–997` | A / B |
| 提交时机 | 写成功即提交并继续媒体；不等待 ACK（0.2.4.35+ 共享组）；单音箱仍等 ACK 与 3 s 超时 | `docs/miplay-tablet-output-timestamps.md:466–497,702–738` | B |
| 迟到成员 | 只读组内已存 TIME_OFFSET（平板 `MultiMirrorDisplay::addMirror` 从组对象 +0x48 复制），不从 47 帧历史首 PTS 重算 | `docs/miplay-tablet-output-timestamps.md:938–968` | A |
| 回算误差 | 用已保存 RTSP/PCR 抓包反推与 0.2.4.39 公式差 **5.290 ms**（<1 AAC 帧；抓包只有 90 kHz PCR base，消息非同刻） | `docs/miplay-tablet-output-timestamps.md:824–826` | B |
| 远端观测 | 官方 TIME_OFFSET − 首 PCR = **994 709.7 µs**，落在 1 s 延迟类内（差 <1 AU） | `docs/miplay-windows-audio-source-transmitter.md:325–333` | B |

### 2.4 UDP 40 字节校时（发送端作为"服务器"应答）

接收器（音箱）向发送端 UDP 端口（真机观测 36524）发 40 字节请求；Windows 回 40 字节响应。帧内字段顺序经 0.2.4.34 修正：

| 字节偏移 | 字段 | 写入方/时刻 | 来源 | 置信度 |
|---|---|---|---|---|
| 0–7 | client send time（客户端发送时刻） | 客户端原始值，原样保留 | `docs/miplay-tablet-output-timestamps.md:395–423` | A |
| 8–15 | client receive time（客户端接收时刻槽位） | 客户端原始值，原样保留 | 同上 | A |
| 16–23 | server **send** time（第二取时刻，sendto 前） | Windows 应答 | 同上 | A |
| 24–31 | server **receive** time（第一取时刻，recvfrom 后） | Windows 应答 | 同上 | A |
| 32–39 | sequence/reserved | 保留原始请求字节 | 同上 | A |

算法（接收端）：RTT 类 `packet[8]−packet[0]−packet[16]+packet[24]`；offset = `trunc((1−p)(packet[24]−packet[0]) + p(packet[16]−packet[8]))`（`docs/miplay-tablet-output-timestamps.md:414–423`，A）。

| 行为 | 规则 | 来源 | 置信度 |
|---|---|---|---|
| 频率 | **未测得**；原生 `TimerService` 由 timer work 线程连续 `Sync()` 循环（无显式间隔证据） | `docs/miplay-tablet-output-timestamps.md:1028–1045` | C（未验证） |
| 请求来源 | 仅接受当前协商接收器 IP；源端口可变化 | 同上 :1040–1045；0.2.4.37 测试 :662–675 | A / B |
| 长度异常 | 任意正长度（1/8/15/39/40/41/512/65507B）都截断或补零到 40B 后完整回 40B；长度 0 不回 | `docs/miplay-tablet-output-timestamps.md:1040–1045`、`src/DLNACast.Core/MiPlay/MiPlayWfdTimerPacketCodec.cs:81–82` | A / B |
| 源 IP 异常 | 0.2.4.37+ 共享组丢弃非目标 IP/长度≠40 的包并继续；不再整场失败 | `docs/miplay-tablet-output-timestamps.md:637–675` | B |
| 发送失败 | 单次非取消类 `SocketException` 被忽略，下一请求重新取时刻；取消/关闭/接收错误/非 Socket 异常仍失败 | `docs/miplay-tablet-output-timestamps.md:1062–1088` | B |
| 超时 | 原生无显式超时；接收端以 `TimerClient`/`ClockSync` 自管 | `docs/miplay-tablet-output-timestamps.md:1028–1038` | C（未验证） |

**校准归属**：发送端只提供"同一单调时钟"的 40B 时间戳服务；offset/rate/anchor 拟合由**接收端** `TimerClient::updateOutOffset → ClockSync` 完成，Windows 不得在播放中按 UDP RTT 反复改 TIME_OFFSET/PCR（`docs/miplay-tablet-output-timestamps.md:1028–1038`，A）。

### 2.5 共享输出时钟与"平板共同原点"

| 事实 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 输出时间线归属 | `MiPlaySharedOutputTimeline` 由整场会话持有，不是每接收器一份 | `docs/miplay-tablet-output-timestamps.md:128–141`；`src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:25` | A |
| 原点 | 首个**实际送达**的帧（越过有序预热屏障）作为 0 点 | 同上 :133–141 | A |
| 单 AU 只算一次 | 同一 AU 的 PTS/PCR 在共享锁内算一次、缓存，并广播给所有接收器 | 同上 :5–7、:808–820 | A |
| 前向纠正 | 相对输出时间落后 >50 µs 时只向前补；阈值常量 50 µs | `src/DLNACast.Core/MiPlay/MiPlaySharedOutputTimeline.cs:11,71–76` | A |
| 回退禁止 | 不允许向后回退时间戳；非单调/过期请求被拒绝 | 同上 :71–76（`Rejects non-ordered/older-than-retained`） | A |
| 发送后恢复 | `RecoverAfterSend` 只补"写后残余滞后"，不改已提交原点；`advance90k = remainingLag×9/100` | 同上 :89–129 | A |
| 回放实测（正常） | 225 帧全部一致，最大 PTS 单步 24.9–26.8 ms，内容年龄 292–396 ms | `docs/miplay-tablet-output-timestamps.md:150–158,225–231,830–834,1135–1140` | B |
| 回放实测（注入 350 ms×2 卡顿） | 425 帧一致，最大 PTS 单步 382–388.8 ms，2 次时间线恢复 | 同上 | B |

---

## 3. 多设备组

### 3.1 组会话模型

| 事实 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 组定义 | 多台 MiPlay 音箱共享**一次**采集与**一条** AAC/PTS 时间线；左右声道分组，各自编码自己的声道，同组音箱共享同一 AAC 帧 | `README.md:56–58`、`android/README.md:17` | B（README 描述，代码一致） |
| 会话对象 | `MiPlaySharedAudioSession`：单采集 + 每声道路由一个编码器 + 每成员独立发送器 | `src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:12–23,27–46` | A |
| 协议上限 | **63** 台（会话常量、广播/发送协调器容量均 2–63） | `MiPlaySharedAudioSession.cs:15`、`MiPlaySharedAccessUnitBroadcast.cs:29–34`、`MiPlaySharedSendCompletionCoordinator.cs:19–26` | A |
| 真实可用数 | 未验证；软件上限 ≠ 实机/网络可接受数 | `android/README.md:17,64` | C |
| 启动成员数必须确定 | 初始组以 participantCount/route 列表启动，注册数必须等于期望数才放开 | `MiPlaySharedAccessUnitCoordinator.cs:35–53,94–97` | A |
| 共享约束 | 所有接收器共享 TIME_OFFSET 与 RTP 媒体起点 | `MiPlaySharedAudioSession.cs:12–23`（类注释） | A |
| 每成员发送队列 | 每接收器独立 TCP 媒体 socket、独立 RTP 序号/TS 连续性，不共享 AAC FIFO | `MiPlaySharedAccessUnitBroadcast.cs:5–10`；`docs/miplay-tablet-output-timestamps.md:876–880` | A / B |
| 封包状态快照 | `MiPlayWfdAudioPacketizerSnapshot`：RTP seq、TS CC、AU index、next media position；迟到成员从历史起点恢复 | `docs/android-miplay-full-port-plan.md:61`；`src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:32–60` | A（代码结构）/ B（文档） |
| 历史保留 | 共享广播最多保留 64 个 AU；迟到加入取最近 **47** AU（≈1 s）作连续突发预填充 | `MiPlaySharedAccessUnitBroadcast.cs:13`、`MiPlaySharedStartupAccessUnitBuffer.cs:12–15` | A |
| 发送完成屏障 | 同帧所有活动成员写完后才推进下一帧；某成员慢不会让单台时间线单独 rebase | `MiPlaySharedSendCompletionCoordinator.cs:3–17,45–80` | A |
| 组内左右声道 | `AudioChannelRoute`（Stereo/Left/Right）路由；左右组分别编码自身声道；纯 PC 端立体声分声道 | `MiPlaySharedAudioSession.cs:103–110`（participantRoutes 校验）、`README.md:58` | A / B |

### 3.2 动态加入 / 离开 / 阻塞成员

| 场景 | 行为 | 来源 | 置信度 |
|---|---|---|---|
| 播放中加入 | 新成员先突发 47 个历史 AAC，再从明确的"未来 AU 边界"进入实时流；已有成员不等待 | `docs/miplay-tablet-output-timestamps.md:863–890` | B |
| 加入者时钟 | 复用组内已提交 TIME_OFFSET，不从历史首 PTS 重算；历史→实时边界不二次写时钟 | `docs/miplay-tablet-output-timestamps.md:938–968` | B |
| 播放中移除 | 只移除该成员；Close 保持逐成员语义（对应平板 `stopSingleMirror/deleteMirror`），不影响整组 | `docs/miplay-tablet-output-timestamps.md:999–1026` | B |
| 阻塞成员 | 媒体写阻塞 >**3 s** 判定，单独移除；随后按 0.5/1/2/3/5 s 退避重连最多 5 次 | `src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:31`；`docs/miplay-tablet-output-timestamps.md:885–890` | A（3 s 常量）/ B（退避表） |
| 重连仍失败 | 保留原声道分配；每 **10 s** SSDP 重新发现；以同一 UDN 的最新地址重新加入原共享会话 | `docs/miplay-tablet-output-timestamps.md:885–890` | B |
| 单成员故障隔离 | 其他音箱/采集/编码器/时间线不重启 | 同上 :885–890 | B |
| 原生对应 | 平板 `MiplayMultiDisplayManage.onPlay` 在组已播放时调用 `addMirror`；`onMultiDisplayError` 对 -6 最多 5 次 `reConnectMirror`；`handleDevice` 将重新发现的设备加回原组 | `docs/miplay-tablet-output-timestamps.md:871–875` | A |
| 迟到者取消 | 取消迟到成员的准备不会使原组失败 | `docs/miplay-tablet-output-timestamps.md:914–936` | B |

### 3.3 单音箱 vs 组

| 维度 | 单音箱（legacy） | 组（tablet/共享） | 来源 | 置信度 |
|---|---|---|---|---|
| RTP/PES 时间戳 | 逐帧递增（0.2.4.29 行为） | 统一共享输出时间线，同帧同值 | `docs/miplay-tablet-output-timestamps.md:5–7,90–92` | B |
| PCR | 采集时间 − 1 s，首表包外推 | 包化瞬间共享单调时钟，全部成员同值 | 同上 :59–92、:781–851 | A / B |
| 首个 TIME_OFFSET | 等 ACK，空体 200 才算 Ready | 0.2.4.31+ 不等 ACK，写入即 Ready | 同上 :183–211 | B |
| UDP 校时 | 严格 40B；异常包直接失败 | 正长度全回 40B；错源/异常丢弃；单次发送失败忽略 | 同上 :637–675,1028–1088 | B |
| 心跳 | 每 5 s 作为"事务"等同序 0x001B（≤3 s） | 独立读循环；不等 ACK；15 s 无活动才失败 | 同上 :541–594 | B |
| 控制命令 | 单接收器自身队列 | 组代广播（Pause/Resume） | 同上 :999–1026 | B |
| 预缓冲 | 14 AU | 初始 14 AU；迟到 47 AU | `MiPlayStartupAccessUnitBuffer.cs:14`、`MiPlaySharedStartupAccessUnitBuffer.cs:12–15` | A |
| 编码器 | 每接收器一个 | 每声道路由一个（组拥有） | `src/DLNACast.Core/MiPlay/MiPlaySharedRouteEncoder.cs:6–46`；`MiPlayLegacySystemAudioSessionRunner.cs:399–414` | A |

---

## 4. 控制广播

### 4.1 命令族（8899 控制通道）

| 命令 | ID（请求/应答） | 负载 | 来源 | 置信度 |
|---|---|---|---|---|
| Open | 0x0000 / — | WFD URL 字符串：`wfd://<ip>:7236?mirrorMode=1\0` | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:11`；`docs/miplay-windows-audio-source-transmitter.md:174–181` | A / B |
| Close/Stop | 0x0002 / 0x0003 | 空 | `MiPlayProtocolConstants.cs:12–13` | A |
| Pause | 0x0004 / 0x0005 | 空 | `MiPlayProtocolConstants.cs:18–19` | A |
| Resume | 0x0006 / 0x0007 | 空 | `MiPlayProtocolConstants.cs:20–21` | A |
| SetVolume | 0x000C / 0x000D | **4B 大端 uint32**（0–100），不得复用 0x000F 的 5B 标量格式 | `MiPlayProtocolConstants.cs:25–26`；`MiPlaySetVolumePayloadCodec.cs:10–37`；`docs/miplay-windows-audio-source-transmitter.md:726–773` | A / B |
| Heartbeat | 0x001A / 0x001B | 空（0x001B 可与请求同序、空负载） | `MiPlayProtocolConstants.cs:29–30` | A |
| GetVolume | 0x000E / 0x000F | 请求空；应答 5B 标量（tag 0 + uint32 BE） | `MiPlayProtocolConstants.cs:34–35`；五字节标量见 `docs/miplay-windows-audio-source-transmitter.md:56–57` | A / B |
| GetState | 0x001C / 0x001D | 请求空；应答 5B 标量（0/2/3 等） | `MiPlayProtocolConstants.cs:42–43`；`MiPlayLegacySourceStatusQueryEvidence.cs:74–83` | A / B |
| SetMediaInfo | 0x0012 / 0x0013 | JSON（见 §7）；0x0013 立即 ACK | `MiPlayProtocolConstants.cs:38–39`；`docs/miplay-windows-audio-source-transmitter.md:356–386` | A |
| Notify | 0x0022 | 接收器主动上报（含 state、first-audiopcm 等），序号由接收器拥有 | `MiPlayProtocolConstants.cs:56`；`docs/miplay-windows-audio-source-transmitter.md:657–681` | A / B |
| SetPlaySource | 0x0040 / 0x0041 | JSON（ref_channel / ref_function / ref_content）；**ACK 在解析前立即发** | `MiPlayProtocolConstants.cs:59–60`；`docs/miplay-set-play-source-payload-semantics.md:1–60` | A |
| AddMirror | 0x002E / 0x002F | 接收器本地路径才发；外部 0x002E 不被受理 | `MiPlayProtocolConstants.cs:63–64`；`docs/miplay-lx06-mpas-receiver-evidence.md:558–564` | A |
| 帧格式 | `$` + cmd(2B BE) + seq(2B BE) + len(4B BE) + payload；9B 头 | `src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:7–27`、`MiPlayProtocolConstants.cs:9–10` | A |

### 4.2 组级广播与对齐

| 事实 | 内容 | 来源 | 置信度 |
|---|---|---|---|
| 广播模型 | 快照当前已注册且在播放的成员 → 分配新代次（generation）→ `Task.WhenAll` 逐成员经各自原 RTSP 控制连接写入 | `src/DLNACast.Core/MiPlay/MiPlaySharedPlaybackControlCoordinator.cs:38–72`；`MiPlaySharedAudioSession.cs:548` | A |
| 命令范围 | 仅 Pause/Resume 走组代广播；Close/Stop 保持逐成员 | `docs/miplay-tablet-output-timestamps.md:999–1026` | B |
| 移除成员不参与下次广播 | 播放中被移除者立即注销，不进入下一轮广播 | 同上 | B |
| Resume 与时钟同代 | 组 Resume 的代次同时作为运行时 TIME_OFFSET 更新标识：只采用首个候选并写同一偏移给全员 | 同上 :999–1026 | B |
| 显式 Pause 的采集/编码对齐 | Pause：先 `PauseCaptureAudio`（停止 AudioRecord/采集）→ 再 `MultiMirrorDisplay::pause`；Resume：先重启采集并唤醒编码回调 → 再更新组 TIME_OFFSET → 再 resume sender | 同上 :1090–1096 | A（平板链） |
| Windows 对齐实现 | Pause 关闭编码输入+媒体输出、停止并释放采集、清空未消费 PCM，再发接收器 Pause；Resume 重建采集→恢复编码输入→组 TIME_OFFSET+接收器 Resume→重开媒体输出 | 同上 :1098–1108 | B |
| 音频状态门 | 原生 `multiAudioSender::pause` 置 state=3、`resume` 置 2；`WritePacket` 只在 state=2 送 AAC | 同上 :1090–1096 | A |
| Resume 重复发送 | 官方抓包中 Resume 相隔 **29 ms** 发送两次 | 同上 :881–883 | C（单次抓包） |
| 静音不触发 Pause | 普通静音/采集短缺口/≥2 帧断流恢复继续发 AAC 静音，不自动 Pause | 同上 :1103–1108 | B |
| 接收器状态通知 | 0x0022 Notify `state=3` 表示暂停、`state=2` 表示播放（接收器自有序号） | 同上 :881–883；`docs/miplay-windows-audio-source-transmitter.md:657–681` | B |
| 音量 | Windows 仅有按接收器的 `SetReceiverVolumeAsync(0..100)`，且只在 Streaming 状态接受；**未发现组级"总音量"聚合实现**（README/android 所称总音量在实现上等价于逐成员 0x000C 下发，未验证） | `src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:125–129`；`docs/miplay-windows-audio-source-transmitter.md:726–773`；`android/README.md:18` | A（逐成员）/ C（总音量语义） |
| 音量 ACK | 必须匹配 command+sequence+4B 值，3 s 超时；同值通知也上报 | `MiPlaySharedRuntimeControlChannel.cs:57–60`；`docs/miplay-windows-audio-source-transmitter.md:764–773` | A / B |

### 4.3 ACK、重试与恢复策略

| 命令/路径 | 完成条件 | 超时 | 失败处理 | 来源 | 置信度 |
|---|---|---|---|---|---|
| Heartbeat 0x001A | 写完成即完成（不等 ACK） | — | 15 s 无任何心跳活动 → 组失败 | `docs/miplay-tablet-output-timestamps.md:541–594`；`MiPlaySharedRuntimeControlChannel.cs:10–12` | A / B |
| SetVolume 0x000C | 精确 ACK（命令+序号+4B 值） | 3 s | 报错；成员隔离（重连）；不移除整组 | 同上 | A |
| Pause/Resume | 原完成策略（逐成员写入完成） | 3 s 级（含收尾） | 组广播失败上报 | `docs/miplay-tablet-output-timestamps.md:999–1026` | B |
| TIME_OFFSET（组） | 写成功即提交，不等 ACK；已写序号的迟到/重复/乱序响应仅记录 | 入队→写 3 s 守护 | 不因响应状态/体结束播放 | `docs/miplay-tablet-output-timestamps.md:466–497,702–738` | B |
| TIME_OFFSET（单） | 空体 `RTSP/1.0 200 OK` ACK | 3 s | 失败上报 | 同上 :183–211 | B |
| 媒体写 | 共享写 3 s 超时 | 3 s | 移除该成员（>3 s），其余继续 | `MiPlayLegacySystemAudioSessionRunner.cs:31,2214–2233`；`docs/miplay-tablet-output-timestamps.md:885–890` | A / B |
| 重连退避 | 0.5/1/2/3/5 s，最多 5 次；之后 10 s SSDP 周期 | — | 保留声道分配 | `docs/miplay-tablet-output-timestamps.md:885–890` | B |
| 共享控制通道 | 单一连续读循环，串行写锁；不再有"最多 8 个交错帧"的旧限制 | — | 帧 magic/长度/完整性仍校验 | `docs/miplay-tablet-output-timestamps.md:541–594` | B |

### 4.4 音量后端：接收器音量 vs 本地音量

| 后端 | 实现状态 | 协议/接口 | 语义 | 来源 | 置信度 |
|---|---|---|---|---|---|
| 接收器（音箱）音量 | **唯一已实现** | `0x000C` 4 字节无符号大端；应答 `0x000D`（同命令+序号+同值），3 s 超时 | 改变音箱硬件音量；仅 Streaming 状态接受 `SetReceiverVolumeAsync(0..100)`；逐成员下发 | `MiPlaySetVolumePayloadCodec.cs:12–37`；`MiPlayLegacySystemAudioSessionRunner.cs:125–129,1715` | A |
| 音量状态上报 | 已实现 | 上报"最后验证值" `ReceiverVolume`；值变化触发 `ReceiverVolumeChanged`；引导期 `0x000E/0x000F`（5 字节 `tag=0`+`uint32_ate`）取得初始音量 | UI 音量滑块的初始值来自接收器，而非本地保存 | `MiPlayCastContracts.cs:129–145`；`MiPlayLegacySystemAudioSessionRunner.cs:49–60,1861–1875`；`docs/miplay-windows-audio-source-transmitter.md:726–773` | A / B |
| 组级"总音量" | **未实现聚合** | 无专用命令；实现层只能逐成员各发一次 `0x000C`（组广播只覆盖 Pause/Resume） | README/android 宣称"总音量"，代码中未见聚合/一致性语义，真机未验证 | `MiPlaySharedPlaybackControlCoordinator.cs:38–72`；`android/README.md:18`；`README.md:13` | C |
| 本地/PC 音量或静音 | **未实现**（sparse MiPlay 目录内无 `LocalVolume`/`MasterVolume`/`SetMute`/endpoint 音量代码） | 无 | Windows 采集的是系统混音后音频：调 PC 音量会改变"采集内容"本身，但不经 MiPlay 协议；该副作用未在真机上验证 | 全目录检索无命中；`docs/miplay-windows-audio-source-transmitter.md:291–305`（WASAPI 环回） | A（未实现）/ C（副作用） |
| 接收器主动音量事件 | 未观察 | 官方手机 logcat 有 `onVolumeNotify`（同值通知）；Windows 侧只从命令应答更新，不把第三方音量变化推给 UI | 若用户在音箱上手动调音量，Windows UI 可能不同步 | `docs/miplay-windows-audio-source-transmitter.md:764–773` | C |

---

## 5. 起播门控

### 5.1 正常顺序（Windows 共享组实现）

| # | 阶段 | 动作/条件 | 超时 | 失败案例 | 来源 | 置信度 |
|---|---|---|---|---|---|---|
| 0 | 8899 控制引导 | 收 0x0028 挑战 → 9 帧引导（0x0036/0x0029/0x001e/0x0058/0x0034/状态查询/预开播心跳等） | 10 s 级等待 | 0x0058 后无 0x0059 → S12 直接关闭（10053） | `docs/miplay-windows-audio-source-transmitter.md:29–52,165–181,553–681` | B |
| 1 | 采集/编码器就绪 | 采集启动、AAC 编码器 aac_mf 启动（与 RTSP 并行，不等待） | — | aac_mf 首包慢 ~4.2 s（真机） | `MiPlayLegacySystemAudioSessionRunner.cs:387–530`；`docs/miplay-windows-audio-source-transmitter.md:683–724` | A / B |
| 2 | Open 前置断言 | TCP listener 已绑、UDP 应答器已绑、反向连接容量 3、AAC/TS 管线就绪 | — | 任一不满足即拒绝 Open | `MiPlayLegacySystemAudioSessionRunner.cs:541–559` | A |
| 3 | 发送播放控制帧 | 7 帧已验证台账（含预开播心跳 0x001A）；随后发 Open 0x0000（WFD URL） | — | 帧数/期望不匹配即失败 | 同上 :550–559；`docs/miplay-windows-audio-source-transmitter.md:174–181` | A / B |
| 4 | 反向 RTSP 连接 | 音箱回连 7274，接受第一条 TCP | **10 s** | 超时错误"did not open the reverse RTSP control connection within ten seconds of Open" | `MiPlayLegacySystemAudioSessionRunner.cs:569–574` | A |
| 5 | 反向辅助连接 | 接受第二条（未使用）TCP | **10 s** | 超时 | 同上 :604–609 | A |
| 6 | 反向音频连接 | 接受第三条 TCP（音频） | **10 s** | 超时 | 同上 :618–626 | A |
| 7 | 启动跑道填充 | 共享组：`PrepareMediaStartupAsync` 后填 14（初始）/47（迟到）AU | — | 编码/注册失败 | 同上 :627–641 | A |
| 8 | 等待 PLAY/TIME_OFFSET | RTSP 收到 PLAY（及首 TIME_OFFSET 前） | **10 s** | 超时"did not reach PLAY/TIME_OFFSET within ten seconds" | 同上 :651–656 | A |
| 9 | 发 SetMediaInfo | 构造 `CreateWindowsSystemAudio` → 0x0012 JSON 写入；`postOpenContextSent` | — | 写入失败 | 同上 :657–681；`MiPlaySetMediaInfoPayloadCodec.cs:25–40` | A |
| 10 | 组 TIME_OFFSET | 初始成员由归一化首 PTS 算候选；迟到成员候选=0（读组值）；`SynchronizeTimeOffsetAsync` | 写超时 3 s | 组内取值不一致拒绝 | `MiPlayLegacySystemAudioSessionRunner.cs:682–703`；`MiPlaySharedTimeOffsetState.cs:21–52` | A |
| 11 | 等 RTSP 后置就绪 | 等 `rtspReady`（PLAY ACK 后置；0.2.4.31+ 不等首 TIME_OFFSET ACK） | **10 s** | 超时 | 同上 :704–709 | A |
| 12 | 媒体屏障 | `SynchronizeMediaAsync(timeOffset)` + `SynchronizeAccessUnitRunwayAsync` | — | 组不齐失败 | 同上 :710–720 | A |
| 13 | 后置控制/播控 | `RunPostOpenControlAsync`：心跳计划锚定**开播前最后一拍**（preOpenHeartbeatSentAt + 5 s 的整数倍）；等 `first-audiopcm=1 + state=2` | 5 s 节奏/15 s 存活 | 旧版把"canceled Task"当就绪 | 同上 :727–759；`docs/miplay-windows-audio-source-transmitter.md:416–460,553–681` | A / B |
| 14 | 开流 | 媒体循环按 21.333 ms 节拍写 RTP 分片；首媒体写触发就绪超时锚点 | — | 网络阻塞 | `docs/miplay-windows-audio-source-transmitter.md:703–724` | B |

### 5.2 关键门控结论

| 结论 | 证据 | 置信度 |
|---|---|---|
| 0.2.4.31 起**共享组不等待首个 TIME_OFFSET ACK**；原生 `onReceiveTimeOffset` 为 `mov w0,wzr; ret`（不读任何内容），首 ACK 不是媒体门 | `docs/miplay-tablet-output-timestamps.md:183–211` | A |
| Ready 仅要求 TIME_OFFSET **写成功**；0.2.4.38 起任何合法 RTSP 响应（非 200/带体/204 等）都只记录，不结束播放 | 同上 :702–738 | B |
| 0.2.4.37 前：非空体/非 200 的 TIME_OFFSET 响应会导致 RTSP Stopped，从而整场结束 | 同上 :702–738 | B |
| 真实起播序列**不需要** Pause/心跳/Resume 三件套：官方 clean 抓包为 0x0040 → Open → PLAY ACK → SetMediaInfo → TIME_OFFSET → 首媒体写 → first-audiopcm=1 → mediaInfoEx+state=2 → 普通心跳 | `docs/miplay-windows-audio-source-transmitter.md:416–460` | B |
| 早期"Post-Open 必须 Pause→SetMediaInfo→心跳→Resume"结论已被撤回（受污染抓包） | 同上 :356–386 | B |
| 真机就绪等待锚点应为"首媒体写完成"，而非 SetMediaInfo | 同上 :683–724 | B |
| 主应用首次真机失败根因：就绪读任务被当作已取消、媒体循环只看 faulted；UI 用 AsyncRelayCommand 等待导致 Stop 不可用 | 同上 :553–681 | C（单次缺陷复盘） |

### 5.3 liveness 阈值汇总

| 项 | 阈值 | 来源 | 置信度 |
|---|---|---|---|
| 心跳发送间隔 | 5 s（原生 `05000000 0f000000` 前 4B=5、后 4B=15） | `docs/miplay-tablet-output-timestamps.md:564–566` | A |
| 无活动判定 | 15 s（=3×5 s），原生 reaper `now > lastHeartbeat + 15 s` | 同上 :564–574 | A |
| 存活检查周期 | 1 s | `src/DLNACast.Core/MiPlay/MiPlaySharedRuntimeControlChannel.cs:11` | A |
| 命令 ACK 超时 | 3 s（音量等需 ACK 命令） | 同上 :12 | A |
| 媒体写阻塞移除 | 3 s | `MiPlayLegacySystemAudioSessionRunner.cs:31` | A |
| 启动各阶段等待 | 10 s（RTSP/辅助/音频/PLAY/后置就绪） | 同上 :571,606,620,653,706 | A |
| 会话上限（主应用） | 10 min | `docs/miplay-windows-audio-source-transmitter.md:516–551` | B |

---

## 6. 延迟数字总表

> 类型：**设定** = 代码/协议常量或配置；**测量** = 真机/回放实测；**推断** = 由公式反推。

| 数值 | 类型 | 含义 | 来源 | 置信度 |
|---|---|---|---|---|
| 40 ms | 测量（真机运行） | WASAPI 环回启动时采集缓冲 | `docs/miplay-windows-audio-source-transmitter.md:291–305`；`MiPlayLegacySystemAudioLiveValidationEvidence.cs:43` | B |
| 1 000 000 µs（1 000 ms） | 设定（默认） | TIME_OFFSET 播放延迟默认（其他网络类） | `MiPlayProtocolConstants.cs:100`；`MiPlayCastContracts.cs:61`；平板 option 0x10003d 回退值 | A |
| 800 000 µs（800 ms） | 设定 | 5 GHz 类播放延迟常量 | `MiPlayProtocolConstants.cs:99` | A |
| 0 µs | 设定 | 系统音频类播放延迟常量 | `MiPlayProtocolConstants.cs:101` | A |
| 0–2 000 000 µs | 设定（范围） | 可配置时间偏移范围 | `MiPlayProtocolConstants.cs:102–103`；`android/README.md:18,37` | A |
| 14 AU = 298.7 ms | 设定 | 启动预缓冲 | `MiPlayStartupAccessUnitBuffer.cs:14` | A |
| 47 AU = 1 002.7 ms | 设定 | 迟到成员历史预填充 | `MiPlaySharedStartupAccessUnitBuffer.cs:12–15` | A |
| 12 AU = 256.0 ms | 设定 | 编码器输入窗口（0.2.4.48 起） | `MiPlayEncoderInputWindow.cs:14` | A |
| 16 AU = 341.3 ms | 设定（旧） | 编码器输入窗口（0.2.4.47 及之前） | `docs/miplay-tablet-output-timestamps.md:1127–1140` | B |
| 0–1 AU | 测量 | 长播时 AAC FIFO 深度 | 同上 :1127–1140 | B |
| 292–328 ms | 测量 | 正常回放"已编码内容年龄"（12 帧窗口，L+L+R） | 同上 :1135–1140 | B |
| 355–376 ms | 测量 | 同上前一版本（16 帧窗口） | 同上 :1135–1140 | B |
| 396–435 ms | 测量 | 长播（0.2.4.47）编码后内容年龄 | 同上 :1127–1140 | B |
| 260.8–1 012.1 ms | 测量 | 含注入卡顿的 31 000 帧长回放内容年龄范围 | 同上 :371–377 | B |
| ~4.2 s | 测量（单次） | aac_mf 首包到主应用首媒体批次延迟 | `docs/miplay-windows-audio-source-transmitter.md:683–724` | C |
| 84–97 ms（12 帧）/87 ms（16 帧） | 测量 | aac_mf 冷启动首包时间 | `docs/miplay-tablet-output-timestamps.md:1127–1140` | B |
| 20.8–21.9 ms | 测量 | 稳态发送间隔 | 同上 :164–172 | B |
| 14.2–32.7 ms | 测量 | 正常回放发送间隔范围 | 同上 :340–345,885–890 | B |
| 0.158–43.842 ms | 测量 | 长播（含卡顿注入前的主动停顿）间隔范围 | 同上 :371–377 | B |
| 24.9 / 26.8 / 25.98 ms | 测量 | 正常回放最大 PTS 单步（多版本） | 同上 :150–158,225–231,292–299 | B |
| 382.0 / 386.4 / 388.8 ms | 测量 | 注入 350 ms 卡顿后最大 PTS 单步 | 同上 | B |
| 3.592 ms | 测量 | 0.2.4.30 正常回放输出纠正总量 | 同上 :150–158 | B |
| 211.304 ms | 测量 | 0.2.4.30 卡顿场景输出纠正总量 | 同上 | B |
| 50 µs | 设定 | 前向纠正阈值 / 平板 Java 首帧单向前纠阈值 | `MiPlaySharedOutputTimeline.cs:11`；`docs/miplay-tablet-output-timestamps.md:33–45` | A |
| 5.290 ms | 推断 | 抓包回算 vs 0.2.4.39 公式差 | `docs/miplay-tablet-output-timestamps.md:824–826` | B |
| 994 709.7 µs | 推断 | 官方 TIME_OFFSET − 首 PCR | `docs/miplay-windows-audio-source-transmitter.md:325–333` | B |
| 11.12 µs | 推断 | 0.2.4.32 PCR extension 引入的最大偏差上界 | `docs/miplay-tablet-output-timestamps.md:249–315` | B |
| 2 → 102 ms RTT | 推断（合成算术） | 0.2.4.34 修正前后 UDP 校时 RTT 差 | 同上 :425–427 | C |
| 530 ms | 测量（单次） | 声学延迟测量回退值，相关系数 0.888 | 同上 :164–172 | C |
| 1 024 ms | 测量 | 48 个静音 AU（9 表包+39 稳态包）总时长 | `docs/miplay-windows-audio-source-transmitter.md:221–260` | B |
| 21.333 ms | 设定 | AAC 帧标称时长（1024/48000） | `MiPlayCapturePresentationTimeline.cs:11` | A |
| 42 667 µs | 设定 | 采集断流重锚阈值（2 帧） | `MiPlayCapturePresentationTimeline.cs:12` | A |

**未测量的关键量**：

- PC→人耳端到端延迟：README 明确 UI 缓冲数字不等于全链路延迟，音箱固件内部还会缓冲（`README.md:106`，B）。
- 多音箱之间真实声学同步误差：仅有回放时间线一致性指标与一次 530 ms 相关系数测试，**未做配对声学测量**（`docs/miplay-tablet-output-timestamps.md:164–172`，C）。
- 接收器内部播放缓冲真实深度：只有 `TIME_OFFSET − PCR ≈ 0.995 s` 这一间接反推（C）。

---

## 7. 播放进度 / 封面 / 歌词 / 元数据

| 项 | 现状 | 来源 | 置信度 |
|---|---|---|---|
| SetMediaInfo JSON 0x0012 | 11 字段、固定顺序：`mArtist, mAlbum, mTitle, mDuration, id, mCoverUrl, status, volume, mArt, mSourceName, mDeviceState`；接收器按 JSON 解析，转义/未转义斜杠等价 | `src/DLNACast.Core/MiPlay/MiPlaySetMediaInfoPayloadCodec.cs:5–64` | A |
| Windows 实际取值 | Artist=`Windows`、Title=`System Audio`、Album/Id/CoverUrl/Art 空串、status=0、volume 默认 24、mDeviceState=2、mDuration=抓包会话时长量级（观测 20011 ms） | 同上 :25–40；`docs/miplay-windows-audio-source-transmitter.md:397–414` | A / B |
| mediaInfoEx | 出现在两条路径：①首媒体写后接收器 0x0022 Notify 的复合负载（`first-audiopcm=1` + `first-audiopcm-buffer-time=0` + mediaInfoEx + `state=2`）；②启动心跳 0x001B 的 ACK 会回显 mediaInfoEx（Windows/System Audio/duration/device state 3） | `docs/miplay-windows-audio-source-transmitter.md:397–414,683–724` | B |
| 0x0022 通知体 | 接收器自有序号；镜像模式 2 下异步上报；158 字节体指纹 SHA-256 `871BA314…15014`；49 字节体含 first-audiopcm 复合 | `MiPlayLegacySourceStatusQueryEvidence.cs:34–35,64–73`；`docs/miplay-windows-audio-source-transmitter.md:657–681,703–724` | A / B |
| 播放状态 state | 由 0x001C/0x001D 查询或 0x0022 通知获得；0=未知/0?、2=播放、3=暂停；0x0022 中 state 可随媒体状态变化 | `docs/miplay-tablet-output-timestamps.md:881–883`；`MiPlayLegacySourceStatusQueryEvidence.cs:74–83` | B |
| 播放进度 | **未实现/未观察**：接收端静态映射了 `Cmd_GetPosition`（0x0010/0x0011，mpas 0x679e4/0x67a0c/0x67ac0），但真机无播放抓包中**未发出也未收到**；Windows 代码未使用 | `MiPlayLegacySourceStatusQueryEvidence.cs:54–63`；`MiPlayProtocolConstants.cs:36–37` | A（映射存在）/ C（无运行证据） |
| 封面 | 字段 `mCoverUrl`、`mArt` 存在，但 Windows 一直发空串；无封面下发实现 | `MiPlaySetMediaInfoPayloadCodec.cs:29–40` | A |
| 歌词 | **未涉及**：文档与代码中无 lyric/歌词字段或命令 | 全文检索无命中（docs 39 篇 + MiPlay 目录） | A（未发现） |
| 进度上报/UI 同步 | 无；仅有基于 Stopwatch 的内容年龄诊断（encodedContentAge） | `docs/miplay-tablet-output-timestamps.md:371–377` | B |
| 接收器 VIDEO_LATENCY 遥测 | RTSP 响应式消息：`VIDEO_LATENCY ... RTSP/1.0`，头 `latency`(ms)、`rtppacketnum`、`bitrate`（≥−1）；Windows 解析但**不用于同步**，旧版错误地回 200（已移除） | `src/DLNACast.Core/MiPlay/MiPlayReceiverLatencyTelemetry.cs:1–74`；`docs/miplay-windows-audio-source-transmitter.md:341–347` | A / B |

---

## 8. 按键 / 遥控事件

| 项 | 结论 | 来源 | 置信度 |
|---|---|---|---|
| 音箱物理按键事件 | **未涉及**：docs 与代码中无按键上报命令、无 key/remote 事件处理 | 全文检索（`按键|遥控|keyPress|remote`）无协议命中 | A（未发现） |
| 手机/平板反向控制 | **未涉及**：反向只有 RTSP 媒体回连、辅助连接、音频连接与 UDP 校时；无遥控通道 | `android/README.md:11`；`docs/miplay-windows-audio-source-transmitter.md:174–181` | A / B |
| 接收器 → 发送器主动消息 | 有 0x0022 Notify（播放状态/媒体信息）、VIDEO_LATENCY 遥测、心跳 0x001A；均为状态上报，不是用户按键 | `MiPlayProtocolConstants.cs:56`；`MiPlayReceiverLatencyTelemetry.cs`；`docs/miplay-tablet-output-timestamps.md:564–574` | A / B |
| 音量键等 | **未观察** | — | C |

---

## 9. 版本差异

### 9.1 Windows 发送端（多设备/时钟相关）

| 版本 | 变化 | 影响 | 来源 | 置信度 |
|---|---|---|---|---|
| 0.2.4.29 | 每 AAC 帧独立递增网络时间戳 | 共享组内不同步风险 | `docs/miplay-tablet-output-timestamps.md:5–7` | B |
| 0.2.4.30 | 共享输出时间线（同一帧算一次给所有接收器） | 组时间戳统一 | 同上 :128–181 | B |
| 0.2.4.31 | 启动不等首个 TIME_OFFSET ACK | 起播不被慢 ACK 卡死 | 同上 :183–247 | B |
| 0.2.4.32 | PCR 9 位 extension（<11.12 µs 精度） | 更接近平板 27 MHz PCR | 同上 :249–315 | B |
| 0.2.4.33 | 单 PCM 采集拍（消除每路独立读时钟/补零） | 组内帧数严格一致 | 同上 :317–393 | B |
| 0.2.4.34 | UDP 40B 字段顺序修正（server send@16 / recv@24） | RTT 不再混入处理时间 | 同上 :395–464 | B |
| 0.2.4.35 | 运行期 TIME_OFFSET 不等 ACK | 恢复不被时钟 ACK 阻塞 | 同上 :466–539 | B |
| 0.2.4.36 | 共享控制通道心跳存活（修 0x001A/0x001B 事务化误杀） | 长播不再因单次晚 ACK 断流 | 同上 :541–635 | B |
| 0.2.4.37 | 丢弃异常 UDP 校时包并继续 | 单个异常 UDP 包不再结束播放 | 同上 :637–700 | B |
| 0.2.4.38 | TIME_OFFSET 响应状态/体不再结束播放 | 兼容 500/带体/204 响应 | 同上 :702–779 | B |
| 0.2.4.39 | 首 TIME_OFFSET + 共享 PCR 共用平板共同原点 | 组内时钟同源 | 同上 :781–861 | B |
| 0.2.4.40 | 动态加入/阻塞成员单独重连/运行期控制 | 组可增删成员 | 同上 :863–912 | B |
| 0.2.4.41 | 修复共享启动 PTS 就绪顺序 | 立体声组可正常起播 | 同上 :914–936 | B |
| 0.2.4.42 | 动态加入复用组 TIME_OFFSET | 消除新音箱 ~1 s 时钟跳变 | 同上 :938–968 | B |
| 0.2.4.43 | 运行期组 TIME_OFFSET 单次选值+提交 | 防旧值回滚 | 同上 :970–997 | B |
| 0.2.4.44 | 显式 Pause/Resume 组广播 | 组播控一致 | 同上 :999–1026 | B |
| 0.2.4.45 | 校时归属确认 + TimerService 任意正长度包边界 | 发送端不拟合 rate/offset | 同上 :1028–1060 | B |
| 0.2.4.46 | 单次 UDP 发送失败不结束共享组 | 长播稳定性 | 同上 :1062–1088 | B |
| 0.2.4.47 | Pause/Resume 同时对齐采集、编码、媒体状态 | Resume 后不累积旧音频 | 同上 :1090–1125 | B |
| 0.2.4.48 | PCM→AAC 输入窗口 16→12 帧 | 内容年龄降 47–63 ms | 同上 :1127–1159 | B |

### 9.2 接收端固件/OS 差异

| 目标 | 时钟/控制相关观察 | 来源 | 置信度 |
|---|---|---|---|
| LX06 1.88.51（mpas/mpap 静态） | mpas 命令分发表：0x0000 Open、0x002E 本地 AddMirror、0x002F AddMirror_Ack、0x0040 SetPlaySource（解析前先 0x0041 ACK）、0x0058 **不在** mpas 外部分发表（返回 false）；mpap 负责 `wfd://`/`rtsp://%s/wfd1.0/streamid=0` 与低延迟音频接收 | `docs/miplay-lx06-mpas-receiver-evidence.md:503–672`；`docs/miplay-set-play-source-payload-semantics.md:1–60` | A（静态） |
| LX06 1.94.13（真机） | 可完成 legacy clear 8899 引导与反向三连接；静音/非静音流均被接受；实际出声验证成功（96/938 AU 多次运行）；TIME_OFFSET/PCR 关系符合 1 s 延迟类 | `docs/miplay-windows-audio-source-transmitter.md:9–19,221–260,462–514` | B |
| LX06 1.94.13 异常 | 接收器会发只读 0x0022 通知；旧版对 TIME_OFFSET 应答/心跳处理不当会断流（0.2.4.35 用户报错 0x001A/0x0015） | `docs/miplay-tablet-output-timestamps.md:541–554` | B |
| S12（真机） | ①主应用首次运行**未出声**（选中小爱音箱-7503·S12，仅 576/1276 AU）；②安全认证后首个 post-auth 0x0058 被回 10053 关闭；③官方 80/105 字节 0x0058 仍被关闭（无 0x0059）→ 会话生命周期/顺序与 LX06 不同 | `docs/miplay-windows-audio-source-transmitter.md:553–681`；`docs/miplay-post-auth-official-command-order.md:1–90` | C / B |
| LX06 1.74.1（mico 镜像） | 仅启动/桥接证据：init 选择 LX06/L06A、mtdblock4/5 切换、UBI /data、mediaplayer/ubus、DLNA、mdplay multiroom FIFO；**不构成 MiPlay 接收器证据** | `docs/miplay-lx06-firmware-receiver-stack.md:23–29` | C |
| 其他 LX06 生态固件 | 状态查询证据提及 1.78.61 真机顺序与 1.88.51 静态地址对应 | `MiPlayLegacySourceStatusQueryEvidence.cs:26–31` | C |
| Mi13P / OS3.0.313（发送端） | 命令封装 CmdSessionControl（connect/create/getDeviceInfo/openDevice/setPlaySource）；SafetyData（0x1400–0x1403）加密；0x0035 返回 `00 00 00 00 02`（mode 2）；音量 0x000C 4B；镜像模式 2 下 0x0014 不发 0x0015 而发异步 0x0022 | `docs/miplay-post-auth-official-command-order.md:1–90`；`docs/miplay-windows-audio-source-transmitter.md:657–681,726–773` | A（静态）/ B（抓包） |
| 分支选择 | 是否走 SafetyAuth 取决于接收器实际行为：com.milink.service 12.4.8.13 对非 Lyra 接收器直接走 clear legacy，不发 SafetyInfo | `docs/miplay-post-auth-official-command-order.md:120–214`（路由修正段） | B |
| 平板原生发送端（时间戳链样本） | 平板同为 48 kHz、首帧 PTS=0、50 µs 单向前纠、TIME_OFFSET=serverNow−pts+1 s、PCR=本机单调×27 | `docs/miplay-tablet-output-timestamps.md:33–92` | A |
| 5 GHz / 非 5 GHz 延迟类 | 协议常量区分 800 ms / 1000 ms；Windows 默认用 1000 ms，未实现按频段自动切换 | `MiPlayProtocolConstants.cs:99–101`；`MiPlayCastContracts.cs:61` | A（默认）/ C（未按频段） |

---

## 10. 未解决问题清单

| # | 问题 | 现状/证据 | 建议验证 | 置信度 |
|---|---|---|---|---|
| 1 | UDP 40B 校时的**发送频率**未测得 | 只有字段顺序/算法/边界行为；无间隔记录 | 真机抓 UDP 36524 端口，统计相邻请求间隔 | C |
| 2 | 接收端 `ClockSync` 是否真的启用 rate/anchor 拟合（而非纯 offset） | 只确认默认 offset=0、rate=1.0、anchor=0；真实设备选择未验证 | 平板/真机长跑抓包，观察 40B 交互后 RTSP 时间戳斜率 | C |
| 3 | 表包插入位置差异：早期 Windows 实跑 0,10,15,20…，官方抓包 0,13,18,23…，代码取 13+5k | 两处文档记录不一致 | 用当前版本 0.2.4.48 重抓，确认表包 index | B |
| 4 | 多音箱真实声学同步误差未测量 | 只有时间线一致性指标；一次 530 ms 相关系数 0.888 | 双音箱同房间麦克风配对测量 | C |
| 5 | S12 完整播放链路未打通 | 安全认证后可连接但 0x0058 后即被关闭；主应用 S12 运行未出声 | 抓 S12 官方手机完整会话，定位 0x0059 缺失原因 | C |
| 6 | 63 台上限未做真机规模验证 | 代码/协议上限 63；实机仅 2–3 台 | 逐级增加设备做组播/带宽/时间线压力测试 | C |
| 7 | `PcmFrameBuffer.MaximumBufferMilliseconds` 数值未知 | sparse clone 不含 `src/DLNACast.Core/Audio` | 取得完整仓库或 DLL 反编译确认 | C |
| 8 | 组级"总音量"语义未实现/未验证 | 代码仅有逐接收器 `SetReceiverVolumeAsync`；文档宣称支持总音量 | 检查 UI 层/未来实现；真机验证多音箱同值下发 | C |
| 9 | 播放进度（0x0010/0x0011）未实现 | 接收端静态映射存在；无运行观察；Windows 未使用 | 在播放中发 GetPosition 并解析 5B 标量/结构 | C |
| 10 | 封面/歌词未实现 | `mCoverUrl`/`mArt` 字段存在但恒空；无歌词通道 | 官方 App 抓包观察是否下发 URL/歌词 | A（未实现） |
| 11 | 音箱按键/遥控事件未涉及 | 无任何命令/事件证据 | 若需求存在，需另行逆向 | C |
| 12 | 长播（>40 min）稳定性只到 ~23 min + 31 000 帧回放 | 23 min 13 s 实测；回放 11 min 级 | 真机 >40 min 连续播放并监控 AAC waits | B |
| 13 | 注入卡顿 ≠ 真实长网络停顿/硬件播放缓冲 | 文档自述 | 真机弱网/丢包/暂停 30 s 场景 | B |
| 14 | Pause 后接收器已缓冲音频的丢弃行为未真机验证 | 0.2.4.47 只做虚拟回归（943/943） | 真机暂停 10 s 再恢复，测量恢复延迟 | B |
| 15 | 主应用 UI 的"缓冲延迟 0–2000 ms"映射关系未逐值验证 | 默认 1000 ms = 发送端 TIME_OFFSET 提前量，不是实测延迟 | 逐值真机测声学延迟并回归 | B |
| 16 | `TIME_OFFSET` 首包写入与 PCR 首表包是否要求"同刻"未验证 | 文档明确抓包只能证明 5.290 ms 级接近 | 高精度抓包比对同 AU 的 RTSP 与 PCR | C |
| 17 | 平板 option `0x10003d` 在真实平板上是否为 1 000 000 µs | 只有代码回退值 | 真平板 dump 选项或抓 TIME_OFFSET−PCR 差 | C |
| 18 | 后台/多实例/多源并发下的组时钟冲突未测 | 未见证据 | 双发送端同组竞态实验 | C |

---

## 11. 附录 A：引导与控制帧台账（legacy 8899）

### 11.1 首连引导 9 帧（真机 LX06/S12 双接收器，明文 legacy）

| 序 | 方向 | 命令 | 序号 | 载荷要点 | 说明 |
|---|---|---|---|---|---|
| 1 | 接收器→源 | `0x0028` | 接收器自选（16/17 位 ASCII 数字） | 挑战串 | 发送端以该串派发首帧 |
| 2 | 源→接收器 | `0x0036` | `0` | 版本串 `"1.0.1123012\0"` | 原生控制会话版本 |
| 3 | 源→接收器 | `0x0029` | 同 #1 | 对整载荷 HMAC | 挑战应答 |
| 4 | 源→接收器 | `0x001E` | `1` | 空 | GetDeviceInfo 请求 |
| 5 | 接收器→源 | `0x0037` | `0` | 原生控制会话版本 | — |
| 6 | 源→接收器 | `0x0058` | `2` | 仅 sourceName 的 JSON（真机为 `{"sourceName":"MI PAD 4\/Plus"}` 等） | SetLocalDeviceInfo |
| 7 | 接收器→源 | `0x001F`、`0x0059` | `1`、`2` | DeviceInfo 解析结果；`0x0059` 空 | 两帧顺序可互换 |
| 8 | 源→接收器 | `0x0058` | `3` | `{"isSameAccount":0}` | 同账号标志 |
| 9 | 源→接收器 | `0x0034` | `4` | 空 | GetMirrorMode |
| 10 | 接收器→源 | `0x0059` | `3` | 空 | — |
| 11 | 源→接收器 | 状态查询 | `5` 起 | 空 | 接收器 B 顺序 `0x000E,0x0014,0x001C`；接收器 A 顺序 `0x000E,0x001C,0x0014` |
| 12 | 接收器→源 | `0x0035` | `4` | 5 字节标量：`tag=0`+`uint32_ate(2)` → mode=2 | GetMirrorMode_Ack |
| 13 | 接收器→源 | `0x000F` | 同请求 | 5 字节标量音量 | GetVolume_Ack |
| 14 | 接收器→源 | `0x001D` | 同请求 | 5 字节标量播放状态 | GetState_Ack |
| 15 | 接收器→源 | `0x0022` | 接收器自持 | mediaInfo JSON（可缺省） | 异步 Notify，不是 ACK |

来源：`docs/miplay-windows-audio-source-transmitter.md:29–52`（序列与 5 字节标量编解码 `:56–57`），真机双接收器交叉验证 `:9–19`。表中"9 帧"指 `0x0028` 之后源端主动写出的 9 个 `$` 帧（#2、#3、#4、#6、#8、#9、#11 中各帧 + `0x0000` 未含），严格计数见原文。置信度 A（反汇编/静态）+ B（真机）。

### 11.2 播放期控制台账（干净官方抓包，已装 App 选择设备后）

| 时刻（抓包时钟 17:21:3x） | 方向 | 帧 | 载荷长度 | 观测 | 来源 |
|---|---|---|---|---|---|
| 17:21:40.340167 | 源→接收器 | `0x0040` seq `0x0097` | 105 B | SetPlaySource（controlcenter/single_room/music_*） | transmitter:416–460 |
| +68.4 ms | 源→接收器 | `0x0000` seq `0x0098` | WFD URL | Cmd_Open | 同上 |
| +585.5 ms | 接收器→源 | RTSP `PLAY` 应答 | — | 媒体即将开始 | 同上 |
| +720.8 ms | 源→接收器 | `0x0012` seq `0x0099` | 180 B | SetMediaInfo：status=0、volume=25、mDeviceState=2 | 同上 |
| +1.030 s | 源→接收器 | RTSP CSeq 5 `TIME_OFFSET` | — | 初始时间偏移 | 同上 |
| +1.034 s | 源→接收器 | 首个媒体 `$` 帧 | — | 首包突发 | 同上 |
| +1.911 s | 接收器→源 | `0x0022` 复合体 | 49 B 起 | `first-audiopcm=1` + `first-audiopcm-buffer-time=0` + mediaInfoEx + `state=2` | transmitter:703–724 |
| +3.945 s | 源→接收器 | `0x001A` seq `0x009A` | 0 | 普通心跳；距上一次心跳（17:21:39.285685）恰好 4 999.827 ms | transmitter:446–460 |

要点：该抓包中**没有** Pause/Resume/特殊启动心跳；`0x0058` 的 `isSameAccount` 等在"已连接"阶段不再重发。发送端只等待 `first-audiopcm=1` + `state=2` 两个被动状态，不额外发控制命令（`docs/miplay-windows-audio-source-transmitter.md:445–460`）。置信度 C（单次抓包）。

---

## 12. 附录 B：起播/运行失败案例与归因

| # | 现象 | 根因（已证实部分） | 修复/现状 | 来源 | 置信度 |
|---|---|---|---|---|---|
| 1 | 主应用首跑未出声，预检 PCM 正常 | 5 s readiness 读取任务以"已取消 Task"结束；媒体循环只检查 Faulted 任务，取消不算故障 → 错过 `first-audiopcm=1`/`state=2`；同时 UI 在 AsyncRelayCommand 内 await，Stop 按钮被禁用 | 就绪超时改为锚定"首个媒体写完成"；取消被视为可诊断状态 | `docs/miplay-windows-audio-source-transmitter.md:553–681` | B |
| 2 | S12 在安全认证后第一个 post-auth `0x0058` 即被关闭（10053） | 官方 80/105 字节带 `mSourceBtMac` 的 `0x0058` 也被关闭且无 `0x0059`；缺"DealSafetyDone 后第一条命令"证据；中途会话序列不是新会话可发送序列 | S12 未打通，作为已知边界 | `docs/miplay-post-auth-official-command-order.md:1–90` | C |
| 3 | LX06 1.94.13 在安全认证后被关闭 | 只发了一条官方 JSON `0x0040`、未收到 `0x0041` 即关闭；推断跳过了 ready/context 阶段（`0x0058→0x001E→0x001F→0x0034→0x0035`） | 需要补全前置状态机 | 同上 | C |
| 4 | 播放中偶发 `MiPlay command 0x001A sequence 0x0022 was not acknowledged.` 并断流 | 旧实现把 5 s 心跳当作"逐事务 ACK"（3 s 内同序号 `0x001B`），且无持续读循环、不应答接收器发来的 `0x001A`；一次迟到/插队通知即可杀死会话 | 0.2.4.36 单读循环 + 15 s 不活跃判活，心跳写完即完成 | `docs/miplay-tablet-output-timestamps.md:541–597` | B |
| 5 | 单个无关/畸形 UDP 包导致播放中断 | 旧 `RunTimerResponderAsync` 对源 IP 或长度≠40 直接抛异常，媒体循环检查 timerTask 后传播 | 0.2.4.37 丢弃异常包继续服务；0.2.4.45 对任意正长度包按原生语义零填充/截断到 40 B | `docs/miplay-tablet-output-timestamps.md:637–700,1028–1060` | A / B |
| 6 | `TIME_OFFSET` 返回非 200 或带 body 时 RTSP 停止 | 旧 Ready 态只接受空 body `RTSP/1.0 200 OK`；原生 `onReceiveTimeOffset` 直接 return 0 不检查状态/body | 0.2.4.38：已写过的初始/运行期 TIME_OFFSET 响应仅作观测，不因状态/body 结束播放 | `docs/miplay-tablet-output-timestamps.md:702–779` | A |
| 7 | 长播约 32 min 出现采集中断，AAC 等待数暴增（最终 19632） | 采集时钟抖动/中断 + 逐路由独立静音生成导致额外空帧 | 0.2.4.33 共享单拍读取；恢复静音由共享采集路径产生一次 | `docs/miplay-tablet-output-timestamps.md:317–393` | B |
| 8 | 新加入音箱时钟跳变约一个历史窗口（≈1 s） | 迟到成员用 47 帧历史首包 PTS 重算 `TIME_OFFSET`，在 history→live 边界又写一次 | 0.2.4.42 只读组 `TIME_OFFSET`；0.2.4.43 运行期单次选值+提交 | `docs/miplay-tablet-output-timestamps.md:938–997` | A |
| 9 | 显式 Pause 后恢复延迟增长 | Pause 时仍采集/编码/消费 AAC，接收器缓存旧音频 | 0.2.4.47 两级门控：先关编码输入与媒体输出、释放采集、清未消费 PCM，再发 Pause；Resume 反序 | `docs/miplay-tablet-output-timestamps.md:1090–1125` | B |

---

## 13. 附录 C：虚拟回放测试矩阵（`tests/DLNACast.Tests` 参考模型 + 真编码器）

| 场景 | 帧/AU 数 | 同左 AAC 一致 | L/R 差异 | 共享 RTP/PES 一致 | PCR 一致组 | PTS 最大步进 | 编码内容年龄 | 时间线恢复 |
|---|---|---|---|---|---|---|---|---|
| 正常启动 | 225 | 225/225 | 225/225 | 225/225 | 44 | 24.922–26.789 ms | 371.6–409.2 ms | 0 |
| 两次注入 350 ms 卡顿 | 425 | 425/425 | 425/425 | 425/425 | 84 | 382.000–388.778 ms | 361.0–912.0 ms | 2 |
| 830 ms 暂停（L+L+R） | 900 | 900/900 | 900/900 | 900/900 | 179（178 带 27 MHz 小数） | — | — | — |
| 31 000 帧长播（约 11 min） | 31 000 | 31 000/31 000 | 31 000/31 000 | 31 000/31 000 | 6 199 | — | 260.8–1012.1 ms | 少量 |

来源：`docs/miplay-tablet-output-timestamps.md:105–112,150–158,225–231,292–299,340–377,754–757,830–834,885–890,1090–1125`。注意：以上是**虚拟回放**（真实 FFmpeg/aac_mf 编码 + 模拟网络/发送），不是真机声学测量；"PTS 最大步进"含注入卡顿时的补偿跳变，不能当作声学偏差。置信度 B（多次回放可复现），声学结论一律 C。

---

## 14. 附录 D：协议常量速查

| 常量 | 值 | 来源 | 置信度 |
|---|---|---|---|
| 帧 magic / 头长 | `0x24`（`$`）/ 9 B | `MiPlayProtocolConstants.cs:9–10` | A |
| 命令 | Open `0x0000`；Close `0x0002`；Pause `0x0004`；Resume `0x0006`；SetVolume `0x000C`；GetVolume `0x000E`；GetPosition `0x0010`；SetMediaInfo `0x0012`；GetMediaInfo `0x0014`；Heartbeat `0x001A`；GetState `0x001C`；GetDeviceInfo `0x001E`；Notify `0x0022`；AddMirror `0x002E`；GetMirrorMode `0x0034`；SetLocalDeviceInfo `0x0058`；SetPlaySource `0x0040` | `MiPlayProtocolConstants.cs:11–64` | A |
| 安全认证命令 | `0x0028/0x0029` 挑战、`0x0036/0x0037` 版本、`0x1400–0x1403` SafetyInfo/SafetyAuth | `MiPlayProtocolConstants.cs:67–81` | A |
| 版本串 | `"1.0.1123012"` / `"3.1.6030516"` | `MiPlayProtocolConstants.cs:73–76` | A |
| 端口 | 控制 8899；媒体 7236 | `MiPlayProtocolConstants.cs:84–85` | A |
| AAC | 48 000 Hz / 2 ch / 16 bit / 256 kbit/s | `MiPlayProtocolConstants.cs:87–90` | A |
| RTP | PT=33、头 12 B、最大包 1472 B、SSRC `0xDEADBEEF`、步进 1920 tick/AU | `MiPlayProtocolConstants.cs:92–97`；`MiPlayWfdAudioPacketizer.cs:20–21` | A |
| TS | 188 B/包；每 RTP 7 个 TS 包；PAT PID 0；PMT PID `0x0100`；PCR PID `0x1000`；音频 PID `0x1100`；program 1 | `MiPlayProtocolConstants.cs:94–97`；`MiPlayMpegTsAudioMuxer.cs:18,25–28` | A |
| 表包刷新 | AU 索引 0、13、18、23…（13+5k） | `MiPlayWfdAudioPacketizer.cs:23–24` | A |
| 播放延迟常量 | 5 GHz 800 000 µs；其他网络 1 000 000 µs；系统音频 0；允许 0–2 000 000 µs | `MiPlayProtocolConstants.cs:99–103` | A |
| 启动发送时刻表 | 19 帧相对 due（ms）：0.000, 0.000, 0.812, 0.812, 3.463, 4.230, 20.360, 22.199, 23.864, 40.903, 42.905, 62.727, 84.784, 111.306, 128.829, 148.735, 170.391, 202.805, 211.654；之后按 21.3333 ms | `MiPlayWfdStartupPacingPlan.cs:12–19,30–35` | A（表）/ B（来源抓包） |
| 编码输入窗口 | 12 帧（1 帧 = 1024/48 000 s ≈ 21.333 ms；12 帧 ≈ 256 ms 缓冲） | `MiPlayEncoderInputWindow.cs:14` | A |
| 启动/迟到成员预缓冲 | 14 帧（≈298.7 ms）/ 47 AU（≈1.003 s） | `MiPlayLegacySystemAudioSessionRunner.cs:627–641`；`MiPlaySharedStartupAccessUnitBuffer.cs:12–15` | A |
| 心跳/超时 | 5 000 ms 发送；15 s 不活跃判死；1 s 检查；命令 ACK 3 s | `MiPlayLegacyStreamingHeartbeatPlan.cs:14`；`MiPlaySharedRuntimeControlChannel.cs:10–12` | A |
| 发送阻塞/媒体写超时 | 3 s（共享媒体 socket 阻塞） | `MiPlayLegacySystemAudioSessionRunner.cs:31` | A |

---

## 15. 附录 E：易混淆点与判读规则

| 容易混淆 | 正确区分 | 依据 |
|---|---|---|
| `0x001A` 心跳 vs RTSP `TIME_OFFSET` | `0x001A` 是 **TCP 8899 应用层心跳**（5 s 发、15 s 判死、空载荷、同序号 `0x001B`）；`TIME_OFFSET` 是 **RTSP 会话内时间基准**（CSeq 5 初始 + 运行期更新，单位 µs 单调时钟） | `docs/miplay-tablet-output-timestamps.md:541–566`；`docs/miplay-windows-audio-source-transmitter.md:341–347` |
| `0x0058` vs `0x0000` vs `0x0040` | `0x0058`=SetLocalDeviceInfo（sourceName/isSameAccount 等账号上下文）；`0x0000`=Cmd_Open（WFD URL `wfd://ip:port?mirrorMode=`）；`0x0040`=SetPlaySource（ref_channel/ref_function/ref_content 来源标识） | `docs/miplay-lx06-mpas-receiver-evidence.md:505–547`；`docs/miplay-set-play-source-payload-semantics.md:1–60` |
| `0x0022` Notify vs 同序号 ACK | `0x0022` 是接收器**异步通知**（接收器自己的序号、播放状态/媒体信息可变、无 ACK 语义）；只有"同命令+同序号+载荷匹配"的 `0x00xx+1` 才是 ACK（如 `0x001B`、`0x000D`、`0x0041`） | `docs/miplay-windows-audio-source-transmitter.md:657–681,726–773` |
| `0x002E` AddMirror 的方向 | 接收器**本地**可发 `0x002E`（`<local-ip>:7236&from:...&islocal:1`）；外部 `ServerApp::doMpasCommand` **不接受**入站 `0x002E`（46 落到 unhandled → false），必须由 `0x002F` 侧或本地路径触发 | `docs/miplay-lx06-mpas-receiver-evidence.md:558–604` |
| `0x000F`（5 B 带 tag）vs `0x000C`（4 B 原始大端） | GetVolume 应答是 `tag=0 + uint32_ate`；SetVolume 命令是**纯 4 字节无符号大端**，不能复用 5 字节格式；LX06 校验长度=4 | `docs/miplay-windows-audio-source-transmitter.md:764–773`；`MiPlaySetVolumePayloadCodec.cs:5–37` |
| `TIME_OFFSET`（µs 单调）vs PCR（27 MHz/90 kHz） | 前者是接收器用于对齐的"服务器时钟"值；后者由发送端**打包时刻** `ALooper::GetNowUs()×27` 生成（平板语义），两者相差一个 playback delay（默认 1 s），不是同一时刻同一数值 | `docs/miplay-tablet-output-timestamps.md:59–74,781–826`；`MiPlayWfdMediaClock.cs:38–117` |
| `MiPlaySharedOutputTimeline` 的修正方向 | 修正**只能向前**（输出落后 >50 µs 时补齐），不允许回拨；PTS 单调由 `RetainedTimestampCount=64` 顺序队列守护 | `MiPlaySharedOutputTimeline.cs:11–12,27–76` | A |
| "UI 缓冲延迟 0–2000 ms" | 是**发送端 TIME_OFFSET 提前量**（默认 1000 ms），不是 PC 到耳朵的实测延迟；音箱固件还有额外缓冲 | `android/README.md:37`；`README.md:106` |
