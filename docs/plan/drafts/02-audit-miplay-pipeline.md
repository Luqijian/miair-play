# 02 · MiPlay 桥接管线审计与设计评审（草稿）

> 范围：`miaird/src/miplay/{tcp,control,protocol,safety,rtsp,wfd,media}.rs`、`devices.rs`、`discovery/{lan5355,airplay_names,airplay_browse}.rs`、`instance.rs`（只读，未改主源码、未跑真机/服务器/网络、未执行 git）。
> 方法：源码逐行审读 + 与 `docs/04-miplay-protocol.md`（下称 04）、`docs/05-bridge-and-gaps.md`（下称 05）对拍；证据均为可复核的 `file:line`（A 级），无法由代码单独判定的标「待验证」。运行时行为以 `.handoff/HANDOFF.md` 记录的 P0–P7 真机结论为背景，不作为本审计的独立证据。

## 1. 现状摘要

### 1.1 调用链与分层（现状）

- 进程入口 `main.rs:132-238`：静态实例（`MIAIR_INSTANCES`）或自动模式（先 `airplay_browse::refresh_once()`，`devices::recalc()` 生成期望集）；`web::init` → 逐实例 `Manager::spawn_instance` → `spawn_retry_loop`；自动模式再起发现循环 `main.rs:184-218`（发现 60s 定时 + mDNS 事件 notify → `recalc` → `apply_desired`）。
- 单实例由三块监听组成（`instance.rs:150-165`）：`LyraMptServer`（KCP，设备被妙播发现）→ `Lan5355Responder`（UDP 5355，QDCOUNT=0 应答）→ `MiplayTcpReceiver`（TCP 8899 控制面）。三者均绑虚拟 IP。
- 控制面会话：`tcp.rs:81-245` accept 后每连接 `tokio::spawn(handle_control)`（未登记句柄，`tcp.rs:43-62`）；`handle_control` 发 15 位十进制 challenge（`tcp.rs:90-93`），由 `LegacyReceiverSession`（`control.rs:46-104`）驱动握手/认证/业务命令；`Open` 后 `run_wfd`（`tcp.rs:225`）反向连手机三条 TCP。
- WFD 面：`wfd.rs:46-227`，顺序建 RTSP/图像/媒体三条连接（每条 5s 超时），RTSP 由 `ReceiverRtspSession`（`rtsp.rs:202-534`）处理；媒体流 `$` 分帧（`media.rs:41-76`）→ RTP/MPEG-TS 校验（`media.rs:90-104`）→ 整 PES AES-CBC 前缀解密（`media.rs:182-310`）→ `ffmpeg` 子进程解 TS 出 PCM（`media.rs:370-539`）。
- 输出面：PCM 经有界 `mpsc(24)`（`media.rs:30,455-520`）进 AP2/classic 任务；AP2 侧 48k→44.1k 重采样 + 150ms 上限快进（`audio.rs:590-593,1002-1044`）。控制面 `SetVolume` 写进程全局音量（`control.rs:382-395` + `audio.rs:56-70`）。
- 状态/元数据：控制连接 `Open` 时 `web::set_session(true)`、`SetMediaInfo` 写 `web::set_media_info`、`SetPosition` 写 `web::set_media_position`（`tcp.rs:204-225`、`control.rs:284-329,461-530`）；全部落在单例 `AppState`（`web.rs:80-109`）。

### 1.2 协议关键点核对（与 docs/04 对拍）

| 维度 | 现状 | 证据 | 结论 |
|---|---|---|---|
| 帧格式/上限 | `0x24`+cmd+seq+u32 len，9B 头，4MiB 上限；首字节错/超长→清空+Err，不做重同步 | `protocol.rs:12-21,173-217` | 长度校验有上界；重同步缺失（见 S2-3） |
| 挑战/认证 | 15 位数字 challenge；HMAC-SHA1(md5hex("0.0.0.0"))；Seq 必须等于 challenge seq | `tcp.rs:90-93`、`protocol.rs:220-225`、`control.rs:260-283` | 与 04 §3 一致 |
| 序号/ACK | 应答回显请求 seq；本端 Notify 用 `notification_sequence` 手工递增 | `control.rs:532-563` | 存在重复序号路径（S3-1） |
| 心跳/超时 | 仅认证前有 15s 握手 deadline；认证后无空闲超时、无心跳判死（04 §3.4 要求 15s 无活动判死） | `tcp.rs:119-146` | 缺口（S1-1） |
| `_get_state` | `Opened` 即回 2，否则 3 | `control.rs:396-400` | 符合 HANDOFF 约束 |
| GetMirrorMode | Ack 标量 1 | `control.rs:179` | 04 §3.3 官方抓包为 2，「待验证」 |
| 未知命令 | 两次 `ControlResult::stop`（表内未实现命令 + 表外未知命令） | `control.rs:171-205` | 与 04 §5.3「只记录不回复」冲突（S2-2） |
| WFD RTSP | 只校验方法/`RTSP/1.0 200`，回显实际 CSeq；主动 OPTIONS/SETUP 的 CSeq 仍硬编码 1/2；TIME_OFFSET 且 session_id 空补发 SETUP | `rtsp.rs:248-337,368-437` | 语义可跑；状态机形式化不足（S2-4） |
| 40B 校时 | 解析 `wfd_timer_server_port` 与 `TimeOffset` 后无任何消费者，`miplay/` 下无 `UdpSocket` | `rtsp.rs:209-210,293-310,414-416`（grep 结果） | 未实现（S2-5，待验证是否影响单设备） |
| PES 解密 | IV 按 `pes[7]` 跳可选头、取 private_data；CBC 只解前 `min(len,256)` 整块；streamIV 持久 | `media.rs:111-161,182-309` | 与 04 §6.7 一致 |
| 媒体分帧 | `$`+channel+u16；仅收 channel 0，RTCP/非 0 帧直接丢弃不校验 | `media.rs:41-76` | 与 04 §6.8 一致；统计缺失 |
| 背压 | ffmpeg→PCM 队列满丢**新**块；AP2 端超 150ms 丢**旧**块快进 | `media.rs:455-520`、`audio.rs:1002-1044` | 双向策略不一致（S2-8） |
| 发现 5355 | QD=0/AN=1/AR=3、PTR/SRV(8899)/TXT/A、tx 绑虚拟 IP、3 轮 180ms 宣告 | `lan5355.rs:72-141,144-215` | 与 HANDOFF 约束一致；查询匹配过宽（S3-6） |
| 设备收敛 | `devices.rs` 计算虚拟 IP/期望集 → `Manager::apply_desired` 差量 | `devices.rs:192-347`、`instance.rs:57-129` | 并发竞态（S2-1） |
| 多实例状态 | 会话数/媒体元数据/音量/封面/事件为进程全局 | `web.rs:80-109,172-217`、`audio.rs:56-70` | 串扰（S1-3） |
| 持久化 | `/data/devices.json` 非原子写，读失败静默回默认 | `devices.rs:70-92` | 偏好可能全丢（S2-6） |

### 1.3 测试现状（`miaird/tests/`，6 个二进制）

- 已覆盖：命令帧编解码/增量缓冲/非法帧、challenge 向量、device_info/Open URL、PES 解密 golden vector、媒体分帧/RTP 校验、RTSP codec、identity/MAC/TXT/5355 layout（`identity.rs` 9 项）、Lyra 协商/auth（约 11 项）、`python_parity.rs` 10 项（MAC/appdata/challenge/帧/open URL/5355 layout）。
- 未覆盖：`tcp.rs` 连接循环与超时、`control.rs` 会话状态机整体（仅 5 个元数据单测 `control.rs:681-756`）、`safety.rs` 互认证异常路径、WFD 三连接编排/超时/泄漏、`instance.rs` 并发与部分失败清理、`devices.rs` 损坏恢复、多实例隔离。
- 可测性判断：两个会话状态机已近似「纯函数」（输入帧/消息，输出写集），抽表驱动测试成本低（见 §4）。

## 2. 问题清单

分级：**S1** 可致资源泄漏/会话卡死/安全暴露/数据破坏；**S2** 功能与健壮性缺陷（可稳定复现或边界必现）；**S3** 一致性/可维护性/需真机确认。共 22 项，S1 5 项。

### S1（5）

- **S1-1 控制连接认证后无空闲超时/心跳判死，且无连接数上限** — `tcp.rs:119-146`（deadline 仅在 `!authenticated` 分支生效），`tcp.rs:43-62`（每连接 detached spawn，无配额）。影响：手机 Wi-Fi 掉线/异常退出后控制任务与关联 WFD/ffmpeg 可长期驻留，单实例可被半开连接占满（04 §3.4 要求 15s 无活动判死、1s 检查）。建议：读循环加 `last_activity` + idle timer（认证后 15s，收到任意帧刷新），accept 侧加信号量/地址配额，socket 开 keepalive。
- **S1-2 WFD 握手失败/超时路径泄漏 RTSP 任务；image 连接延后 drain；RTSP 任务失败原因被丢弃** — `wfd.rs:142-154`（三处 `return Err` 早于 `rtsp_task.abort()`），`wfd.rs:157-165`（drain 在握手后才启动，04 §6.1 要求持续 drain），`wfd.rs:176-216`（`select!` 只取任务结束，不区分原因）。影响：每次投送失败/切换目标泄漏一条 RTSP 连接与任务，image 不 drain 会给手机背压；排障无因果链。建议：握手结果结构与 JoinHandle 绑定，统一 `abort`+`await`；image drain 与握手并发启动；任务退出携带 `Result` 并记入实例计数。
- **S1-3 多实例共享进程级状态：会话数/元数据/封面/音量/采集开关** — `web.rs:80-109`（单例 `AppState`）、`web.rs:172-189`（任一连接关闭即 `media_info=None` 并 `artwork::clear()`）、`web.rs:192-217`、`audio.rs:56-70`（`REQUESTED_VOLUME` 静态）、`media.rs:35`（`FULL_DROPS`）。影响：2 实例并发投送时 A 的 SetVolume/SetMediaInfo/断连会改写 B 的面板音量、元数据与封面；音量语义错误直接影响听感。建议：状态按虚拟 IP 收进 `InstanceCtx`，Web 层只做聚合视图；音量下发按实例路由（见 §3.5）。
- **S1-4 实例下线不终止已建立的会话/WFD** — `instance.rs:204-219` 只 `abort` accept 循环与目标名刷新句柄；`tcp.rs:49` 的 per-connection 任务、`tcp.rs:225` 的 WFD 任务均不在 `handles` 中。影响：WebUI 禁用设备/删除设备后，手机仍可继续推流（用户预期是停止），且该实例的 ffmpeg/AP2 任务继续占用；重新启用后可能叠加。建议：每实例持有取消信号 + `JoinSet`，stop 时先关 listener、再广播取消、最后有界等待收敛。
- **S1-5 实例部分启动失败泄漏已启动的 Lyra/Lan5355 资源** — `instance.rs:150-164` 顺序：`lyra.spawn()` → `lan.start()/spawn()` → `tcp start`，后两步 `Err` 时仅 `return`/丢弃，无显式 stop；全仓仅 `lyra/kcp.rs:153` 有 `Drop`。影响：虚拟 IP 别名未就绪等失败场景下，30s 重试循环每次泄漏监听 socket/任务，最终端口/IP 占用不可恢复。建议：启动改「栈式回滚」（Err 时逆序 stop 已创建组件）；或为三组件实现幂等 `Drop`（受 std `Drop` 不能 async 约束，优先显式回滚）。

### S2（9）

- **S2-1 `apply_desired` 并发竞态，失败路径可误删他人实例** — 调度循环 `main.rs:184-218` 与 Web 保存 `web.rs:306` 可同时进入；`instance.rs:131-200` 中 `contains_key` 检查在 `spawn_instance` 开头、`insert` 在多个 `await` 之后（`instance.rs:132` vs `197`）；`instance.rs:99-104` 在 `spawn_instance` 返回 `Err` 时直接 `remove(&key)`，若并发者已成功插入，会把**运行中**实例从登记表删除（任务继续跑但无法 stop）。影响：幽灵实例、重复绑定失败、面板状态与实际不符。建议：Manager 收敛入口改为单写者 actor（`mpsc` 命令串行处理），或按 address 加异步互斥；失败只清理由本次调用创建的对象。
- **S2-2 未识别命令直接终止整个控制会话** — `control.rs:173`（表外命令）与 `control.rs:201`（表内未实现分支）均 `stop`；04 §5.3 要求未知命令只记录、不回复。影响：新固件/不同 ROM 多发一条命令即断流，用户表现为投送失败且难定位。建议：未知命令记 warning + 计数，不写回、不断连；仅认证失败/帧损坏/长度非法才终止。
- **S2-3 协议/媒体异常零容忍，无重同步与坏帧恢复** — `protocol.rs:189-216`（首字节错、超长、粘包错位一律清空+Err），`tcp.rs:157`（`decoder.feed()?` 直接结束会话），`media.rs:41-76,90-104`（任一媒体帧/RTP/TS 校验失败即 Err 至 `run_wfd` 退出）。影响：Wi-Fi 抖动造成一次坏帧即整场音频中断（需手机重连），与「UDP 校时/媒体容忍」的协议预期不符。建议：命令缓冲按 0x24 重扫重同步（有界回溯）；媒体层区分 fatal（帧头/长度）与 recoverable（RTP 校验、PES 不完整），坏帧计数并跳过，超过阈值再重启管线。
- **S2-4 RTSP 状态机形式化不足：死状态 + 宽松兜底 + 未知方法终止** — `rtsp.rs:171-183`（`AwaitingPlayAck`/`AwaitingTimeOffset` 永不进入），`rtsp.rs:248-287`（非 OPTIONS 且 phase 任意→`ready_request`；早到 GET_PARAMETER 被当 keepalive 回空 200），`rtsp.rs:441-478`（其他 method 直接 Err）。影响：与 04 §6.5 的 12/13 步流程对照只能「恰好能跑」，换机型/乱序消息即失败；排障无法定位。建议：显式 phase→期望消息集表 + 每 phase 超时/重试；非期望请求回 200 并计数，不终止；删除死状态（见 §3.3）。
- **S2-5 TIME_OFFSET 与 40B UDP 校时链路未落地** — `rtsp.rs:209-210`（`time_offset_us`/`timer_endpoint`），`rtsp.rs:293-310`（仅解析 `wfd_timer_server_port`），`rtsp.rs:414-416`（仅存 `TimeOffset`）；`miplay/` 内无 `UdpSocket` 消费者（grep）。影响：单设备投送不受影响（HANDOFF 实测可用），但 04 §8 多设备组同步/延迟补偿无实现基础；解析结果成为死字段。建议：若要支持组播/同步，补 40B 回显服务（任意正长度应答、绑虚拟 IP）并把 offset 注入媒体时钟；否则明确标注「不支持」并删死字段（决策点 D2）。
- **S2-6 设备偏好持久化不安全：非原子写 + 读取静默回默认 + GET 触发写盘** — `devices.rs:70-92`（`std::fs::write`、`load().unwrap_or_default()`），`devices.rs:350-358`（`views()` 内 `compute` 更新 `last_seen` 后 `save`）。影响：容器重启/断电时 JSON 写坏 → 全部虚拟 IP 与改名偏好丢失（重新洗牌）；每次 GET 设备列表都写盘（eMMC 磨损、与 POST 竞争）。建议：临时文件+`rename` 原子替换、损坏时备份并告警、`views()` 纯读不落盘。
- **S2-7 路径硬编码 `/data` 且 async 路径存在同步文件 I/O** — `media.rs:312-356`（WAV/`ts_probe` 均 `/data/...`、每帧 `std::fs` metadata+append），`devices.rs:70-76`（`/data/devices.json`）。影响：非容器环境（Windows 开发/CI）必然失败或静默丢诊断；`ts_probe` 开启时在媒体热路径做阻塞 fs，可能丢帧。建议：路径从配置/env 注入（默认 `/data`），诊断落盘用 `tokio::fs` 或专用线程 + 采样，禁止在热路径每帧调用。
- **S2-8 ffmpeg/输出生命周期与双丢帧策略的不确定性** — `media.rs:455-520`（队列满丢新块）、`audio.rs:1002-1044`（超 150ms 丢旧块快进）、`media.rs:558-575`（`child.wait().await` 无超时，仅 `kill_on_drop` 兜底）、`media.rs:522-528`（stderr `read_to_end` 无上限）、WAV `data_bytes: u32` 长录溢出。影响：断流/卡顿原因不可区分；ffmpeg 僵死时 stop 可能挂住；长录 WAV 头损坏。建议：Supervisor 统一「spawn→并发 drain stderr(环形 64KiB)→写超时→2s 后 SIGKILL→reap」；丢帧策略只保留一种（丢旧、计数、暴露）；WAV 分卷或 64 位。
- **S2-9 SetMirrorKey 明文密钥写 INFO 日志（进入 WebUI 诊断页）** — `control.rs:413-440`（`streamKey/streamIV/authKey` 裸值），`web.rs:134-156`（`emit` 写 events+logs；`WebLogger` 在 `web.rs:345-360` 把每条日志同步进环形缓冲，`/api/dashboard` 原样输出 `web.rs:575-608`）。影响：PES 解密密钥泄露给所有能访问 WebUI/日志的人；多实例日志混排加剧。建议：密钥字段只记长度/摘要（如 `sha256[:8]`），或仅在 `MIAIR_CMD_TRACE` 且额外显式开关时记录；上线前清理既有日志。

### S3（8）

- **S3-1 `Open` 的 NOTIFY 未递增 `notification_sequence`，与 `first-audiopcm` 重号** — `control.rs:454-460`（取 seq 不 `wrapping_add`）对比 `control.rs:532-537,559-563`。影响：04 §7.1 的 seq 语义被破坏，重复 seq 可能被手机当重放（「待验证」手机容忍度）。建议：统一 `next_notify_seq()` 唯一入口，`Open` 走 `notify()` 或先递增。
- **S3-2 收包路径存在 `expect`/`panic!`** — `safety.rs:460-473`（`expect("ascii key")`/`expect("hex")`/`panic!`）、`safety.rs:32-60`（selection json expect）、`lan5355.rs:132,145`（IP 期望 IPv4）、`airplay_names.rs`（2 unwrap/3 expect，未逐行审）。影响：当前输入均为派生值，可达性低，但作为守护进程应无 panic 面。建议：改 `Result` 传播并在会话层降级为停止该连接。
- **S3-3 GetMirrorMode/SetMirrorKey/SetPosition 口径待核** — `control.rs:179` 回 1（04 §3.3 官方抓包 Ack 标量 2）；`control.rs:413-440` 对 key 静默 `chars().take(16)` 截断（04 §3.3 为 16 ASCII，本身一致，但超长不报错）；`SetPosition` 只把毫秒写进 WebUI 进度（`control.rs:284-329`），未参与媒体时钟/重锚逻辑（04 未要求，实时流无 seek，故不是缺陷；「待验证」后续拖动/续播语义）。影响：兼容性风险低但不可解释。建议：真机 A/B 后决定；截断时记 warning；文档注明 SetPosition 仅为展示元数据。
- **S3-4 RTSP CSeq/Session 特例依赖宽松校验** — `rtsp.rs:480-503`（session_id 存在且 cseq∈{1,2} 不回 `Session` 头，对齐 Python 旧实现），`rtsp.rs:289-337,368-390`（出站 OPTIONS/SETUP CSeq 硬编码 1/2）。影响：切换投送目标时手机延续 CSeq，现仅靠「不校验 CSeq」躲避，逻辑不可推理。建议：记录每连接实际 CSeq 基准（对端首包 CSeq），出站用 `base+N`；Session 头按 phase 决定而非按 cseq 数字。
- **S3-5 `host_of` 未剥 `auto://`，目标名刷新循环对 auto 模式永久无效** — `instance.rs:256-262` 只 `trim_start_matches` classic/ap2；`instance.rs:168-181` 对 `auto://ip:port` 取 host 得 `auto://1.2.3.4` 后调 `airplay_names::resolve`，必然失败并按 120s 重试。影响：auto 模式（默认！`devices.rs:305-310`）目标设备名不透传、每台每 120s 空转一次 DNS-SD 查询。建议：先按 `MIAIR_AP2_SCHEME` 或 `://` 通用剥离再取 host，并对失败指数退避。
- **S3-6 发现/地址分配小缺陷** — `devices.rs:113-125` `last.saturating_add(i)`：base 尾数接近 255 时产生重复地址（如 .253 起 4 个）；`lan5355.rs:270-284` 仅「报文任意位置含服务名子串」即应答，未校验 Question 段/类型/来源。影响：池配置错误时 IP 冲突（`spawn_instance` 报「已被占用」→重试死循环）；5355 应答可能过宽。建议：池地址用 `checked_add` 并校验不越界/不重复；5355 解析 Question（QDCOUNT=1、type=PTR、name 精确匹配）后再答。
- **S3-7 媒体统计缺失与丢帧不可观测** — `media.rs:35` `FULL_DROPS` 只增不读（grep 无消费者）；`DecryptorStats`（`media.rs:163-171`）字段只自增、从未被读取或上报；`finish_pes` 对不完整 PES 静默丢弃（`media.rs:263-309`）；`MediaFrameBuffer` 对非 0 channel 直接丢。影响：卡顿/drop 无数据，只能靠日志猜。建议：每实例计数器（frames_ok/bad、pes_dropped、queue_full、underrun、wfd_restarts）经 `AppState` 暴露到诊断页与 `/api/status`。
- **S3-8 Web 时间与事件归属硬编码** — `web.rs:115-122`（时钟固定 UTC+8），`web.rs:134-156`（事件无实例字段）。影响：非中国时区部署显示错误；多实例事件无法区分来源。建议：用本地时区（vendor 已含 `jiff`，提升为直接依赖需验证离线解析）或前端按浏览器时区渲染；事件增加 `instance` 字段。

## 3. 改进设计

### 3.1 目标分层（只调整内部分层，不改外部协议）

- **L0 连接/传输**：`TcpListener` accept 配额（每实例信号量 + 全局上限）、每连接 actor 持有读缓冲、idle/heartbeat 策略、`JoinSet` 句柄；关闭语义 = 关 listener → 广播取消 → 有界 join。
- **L1 编解码（纯）**：现有 `protocol.rs` 保持无 IO/无全局；补 `ProtocolError{kind: Fatal|Recoverable}` 与 `Resync` 能力。
- **L2 会话状态机（纯）**：`control::LegacyReceiverSession`、`rtsp::ReceiverRtspSession` 只接收「帧/消息 + 时间」，输出「写集 + 转移 + 事件」；不持有 socket/任务/全局。现状已接近，主要补 phase 表、超时与序号策略。
- **L3 媒体管道 stage**：`MediaFramer`（`$`/RTP）→ `TsDecryptor`（纯，保留 golden vector）→ `FfmpegSupervisor`（进程生命周期/背压）→ `PcmSink`（唯一丢帧策略 + 计数）。
- **L4 输出适配**：`trait OutputSink { async fn push(&mut self, pcm: &[u8]); async fn stop(&mut self); }`，`Ap2Sink`（44.1k 重采样 + 音量）与 `ClassicSink`（raop_play 子进程）同构，便于替换/测试；1.83 下用泛型/枚举静态分派，不要 `dyn OutputSink`（async fn in trait 不 dyn-safe）。
- **L5 生命周期**：`Manager` 收敛为 actor（`mpsc<ManagerCmd>`：`ApplyDesired/Stop/RetryTick` 串行）；`InstanceCtx{address, name, cancel: watch::Sender<bool>, volume: watch::Sender<Option<i32>>, state: watch::Sender<InstanceState>, counters}` 作为实例唯一可变状态载体。
- **L6 观测**：实例级 counters + 结构化事件（带 `instance`），供 WebUI 诊断页与后续 metrics 导出。

### 3.2 控制面重构

- 显式 `Phase { Created, Challenged, Authenticated, SafetyPending, Ready, Opened, Stopped }` + `allowed(Command)` 表；`process()` 只查表分派，未知命令 `warn+count` 不终止。
- 序号策略收敛为 `next_notify_seq()`；所有服务端 NOTIFY 走它（修 S3-1）。
- `IdlePolicy`：认证前 15s、认证后 15s 无入站活动断连（04 §3.4）；每连接写超时（如 10s）防对端不读导致写阻塞。
- 未认证命令、越界长度、认证失败仍属 fatal；其余异常降级为「记录+继续」。
- 长连接 await 点全部显式 `select!` 带取消分支（`watch::Receiver`），保证实例下线可即时退出。

### 3.3 WFD/RTSP 状态机重构

- `Phase { WaitSourceOptions, WaitOptionsAck, WaitCapabilities, WaitParams, WaitSetupTrigger, WaitSetupAck, Ready, Closed }`，每 phase 定义：期望消息集合、超时（首包 OPTIONS 10s、后续每步 5–8s）、重发上限（OPTIONS/SETUP 各 2 次）、超时后行为（重发或失败）。
- 出站 CSeq 用 `base + n`（base=对端首个 OPTIONS 的 CSeq），删除字面量 1/2；`Session` 头按 phase 而非 cseq 数字决定。
- 非期望请求：回 200 + `unexpected_counter`，不终止；仅解析失败/协议错误终止。
- 三连接生命周期由一个 `WfdSession` 结构持有：`JoinSet` 管 image drain/RTSP/媒体读，任何一支结束统一走 `close()`（abort+await，修 S1-2）；image drain 与握手并行启动。
- `TIME_OFFSET`/`timer_endpoint`：若做同步，接入 40B UDP 回显（绑虚拟 IP、任意正长度应答、0 长度忽略）并输出 `ClockOffset` 事件；若不做，删除字段并在文档标注不支持。

### 3.4 背压与时钟方案

- **单写者输出**：ffmpeg→PCM 有界队列（保持 24，≈480ms）→ `Ap2Sink` actor；队列满只做一种策略（丢最旧，`queue_drop` 计数），删除 audio 侧 150ms 二次快进或改为「仅启动/恢复时预填充」；所有丢弃计数暴露。
- **Supervisor**：`FfmpegSupervisor` 负责 spawn/杀进程/重启（指数退避 1s→2s→4s，上限 5 次/5min），stdin 写带 500ms 超时、stderr 环形缓冲并发读、`stop()` = 关 stdin → 2s 超时 → SIGKILL → reap（修 S2-8 与 HANDOFF 已知的 stderr 死锁风险）。
- **时钟**：媒体节拍用 `Instant` 单调基准 + `sleep_until(next += 21.333ms)`（1024@48k），恢复时重置基准避免补帧风暴；`TIME_OFFSET`（µs）与 UDP offset 仅作为「手机时钟→本机时钟」映射输入，输出到计数器；单设备不需要（HANDOFF 实测 ~250ms 端到端）。
- **依赖**：不需要新增 crate（`tokio::sync::{watch,mpsc,Semaphore}`、`tokio::task::JoinSet` 属现有 tokio 特性；`bytes` 虽在 vendor 中但非直接依赖，本方案用 `Vec<u8>` 即可）。若追求 `CancellationToken`/`tokio-util` 或指标库（`metrics`）→ **需新增 vendor** 并确认 rust 1.83 可解析；`thiserror/anyhow` 不在 vendor，建议保留现有 `String`/自定义错误枚举。

### 3.5 实例状态与生命周期

- `InstanceCtx` 放在 `RunningInstance` 内（`instance.rs:27-32`）；`web.rs` 的 `sessions/media_info/events/media_position` 改为按 `address` 键控的 map，`GET /api/state` 聚合；`SetVolume` 经 `InstanceCtx.volume` 发给该实例的音频任务（不再静态全局）。
- `Manager` 单写者：所有 `apply_desired`/Web 保存投递到同一 `mpsc`，串行执行；`spawn_instance` 失败只回滚自己创建的对象（修 S2-1/S1-5）。
- 取消：每实例 `watch::Sender<bool>`，`handle_control`/WFD/PCM/AP2 任务都 `select!` 监听；`stop_instance` 先 `lyra.stop/lan.stop`、关 listener，再取消并 `JoinSet::join_next` 有界等待（如 5s）后 abort 兜底（修 S1-4）。

## 4. 测试与验收建议

### 4.1 单元测试（不引入新依赖）

- **控制面状态机**（现成纯接口）：表驱动覆盖 challenge 错误 seq/HMAC、未认证命令、`Open` 前置条件、未知命令（断言不 stop）、`GetState` OPENED→2、`SetPosition` 三种载荷、`SetVolume` 边界（0/100/101/长度错）、NOTIFY 序号单调（含 Open→first-audiopcm）。
- **RTSP 状态机**：乱序/缺失/重复消息、CSeq 延续（首包 CSeq=6）、Session 解析失败、TIME_OFFSET 前后 session_id 空/非空、TEARDOWN（SET_PARAMETER 触发与独立方法）、未知方法不终止。
- **协议/媒体**：在现有 6 个二进制基础上加「随机字节 fuzz 循环」（手写 1 万次随机 0–2KB 输入断言不 panic）与「半包/粘包/错位重同步」用例；PES 解密补「无私有 IV 链式」「不完整 PES」「ADTS 明文跳过」。
- **devices**：损坏 JSON、并发 `recalc/views/apply_prefs`、池耗尽/尾数溢出（`.253` 起 4 个）、偏好表膨胀清理。

### 4.2 集成测试（in-process，无真机/网络）

- 控制面：`tokio::io::duplex` 注入 fake 手机，走 challenge→auth→ready→open→setMediaInfo→first PCM，断言帧序列与 `web` 事件；对端半关闭后断言 15s 内清理。
- WFD：本地 mock source 接受三条连接，校验 MultiPort、SETUP 的 Transport/CSeq/Session，注入 RTSP 失败断言任务不泄漏（`JoinSet::len()` 复原/句柄计数）。
- 实例：mock 组件的 `spawn_instance` 失败注入，断言已启动组件被 stop；两个并发 `apply_desired` 断言不产生重复实例/幽灵登记。
- 资源：测试结束断言 fd/任务计数回到基线（Linux `lsof`/`/proc`，CI 可选）。

### 4.3 验收清单（真机，P7 后）

1) 2 实例并发投送 30min：A 播放中在 B 上 SetVolume/切歌/断连，A 不被影响（修 S1-3）；2) 手机 Wi-Fi 断开/恢复 20 次：无残留 ffmpeg/task（修 S1-1/S1-2）；3) 运行中在 WebUI 禁用/启用设备：音频按预期停止并可重新投送（修 S1-4）；4) 连续 20 次切换投送目标：fd/任务数稳定（修 S1-2）；5) 弱网/丢包 1%：短期卡顿可恢复而非整场断流（修 S2-3，需先定容错策略 D3）；6) 日志扫描：无 `streamKey/streamIV/authKey` 明文（修 S2-9）；7) 重启 10 次：设备虚拟 IP/改名/模式保持（修 S2-6）；8) 未知命令注入（协议模拟器）：会话不中断（修 S2-2）。

### 4.4 建议顺序

先做「零行为变化」的测试基建（4.1/4.2 中控制面与 RTSP 表驱动）→ 再修 S1-1/S1-2/S1-4/S1-5（生命周期，风险可控）→ S2-1/S2-2（Manager actor 与未知命令）→ S2-9/S2-6（安全与持久化）→ 架构级改造（S1-3 实例状态、S2-8 媒体 Supervisor）→ 校时/多设备（S2-5，取决于 D2）。

## 5. 需用户决策点

- **D1 多实例状态隔离改造范围**：是接受 WebUI 数据结构/事件字段变化（按实例键控，推荐），还是先只做音量/会话隔离保面板兼容？
- **D2 是否支持 40B UDP 校时/多设备组同步**（S2-5）：支持→增加校时服务与时钟注入（工作量中等）；不支持→文档标注并在代码删除死字段。
- **D3 媒体异常策略**：保持「严格断流」（简单、丢一次声音）还是「坏帧跳过容错」（体验好、可能掩盖真问题）？需真机确认手机对中断/重连的行为。
- **D4 未知命令响应**：按 04 §5.3 只记录不回复，还是回空 Ack 提高兼容？需真机 A/B（不同 ROM）。
- **D5 资源配额目标值**：每实例最大控制连接数、最大并发 WFD 会话（1？）、ffmpeg 重启上限；直接决定 S1-1 的阈值。
- **D6 依赖策略**：坚持当前 vendored 集合（不新增，`tokio-util/metrics` 不引入），还是允许少量新增 vendor（需验证 rust 1.83 离线解析）？
- **D7 数据损坏策略**：`devices.json` 损坏时「备份+告警+不覆盖」还是「静默重置」；`/data` 是否允许 env 覆盖（CI/开发必需）。
- **D8 未审计项**：`airplay_names.rs`/`airplay_browse.rs` 的 mDNS 解析健壮性、`safety.rs` 互认证异常路径、Lyra 服务端并发、Python `python_parity` 全量对拍尚未逐行完成；是否纳入下一轮审计（03 文档）？
