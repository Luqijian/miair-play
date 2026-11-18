# 04 · miaird 协议实现 vs docs/ 调研报告 — 覆盖矩阵与差距清单（草稿）

> 性质：只读审计；未改代码、未跑真机/网络、未执行 git（该目录非 git 仓库）。
> 基准：`docs/` 报告（A/B/C/D 证据分级）+ `miaird/src/` 当前实现。「代码事实」指当前源码可引用处（多数已经真机验证）；项目未实测、仅由报告或推断得出的地方标「待验证」。
> 状态图例：✅ 已实现 ｜ 🟡 部分实现 ｜ ❌ 未实现 ｜ ⚠️ 与报告冲突。

## 0. 结论摘要

- 方向 A（MiPlay 手机妙播 → 桥＝MiPlay 接收端 → AirPlay 设备发送）在 Rust 侧全链路已实现：发现/8899/legacy 挑战/现代 Safety/WFD 反向 RTSP/TS+PES 解密/ffmpeg/AP2 与 classic 两种输出。真机验收：SHIELD 走 classic 出声（11-17）、PC Airplay2OnWindows 接收器 AP2 `PairVerified: True` 且 4000+ 非静音帧。
- 三个最关键的差距：① AP2 发送端是「私有简化版」（假 FairPlay、明文 RTSP、L16/PT=0x56、无 /info/event/PTP/SETPEERS），只对 Airplay2OnWindows 桌面接收器成立，对 Apple 硬件/严格 AP2 接收端会失败；② MiPlay 接收端把未知/未实现命令（0x0010 GetPosition、0x002E AddMirror、0x0001 等）视作断连条件，固件/App 差异即掉会话；③ 控制语义未真正落到音频（Pause/Resume 仅回 ack、classic 路径音量不随手机变化、AP2 progress 单位与报告不一致）。
- 报告 05 的 G1（方向 B post-auth 首命令未知）仍是方向 B 的唯一硬阻塞；G2（Lyra 材料）/G3（PES AES 仅 Lyra）在「接收端」角色下已被实现规避。G6（元数据不稳定）、G7（音量双源）部分暴露。
- 多设备同步（TIME_OFFSET 调度 / 40B 校时 / 组广播 / 63 台上限）未实现：单设备可用，多音箱会不同步（可选增强，取决于产品定位）。
- 建议下一步：低难度健壮性（未知命令容错、暂停语义、classic 音量、音量实例化）→ 用真机实测校准 AP2 progress/音量曲线/媒体分帧 → 明确 AP2 定位 → 多设备与方向 B 由用户决策后再立项。

## 1. 覆盖矩阵

### 1.1 A. AirPlay 发送端（桥 → AirPlay 设备）

| 维度 | 状态 | 代码证据 | 备注（报告对照 / 差距） |
| --- | --- | --- | --- |
| 配对 pair-setup / pair-verify / transient | 🟡 | 仅 pair-verify：X25519+Ed25519，`miaird/src/audio.rs:250-298`；无 HAP pair-setup(SRP-6a)、无 transient | 报告 02 §5.2 要求 HAP 配对；目标 PC 接收器接受「只 pair-verify」 |
| 加密 RTSP 控制通道 | ❌ | 全明文 RTSP，`audio.rs:131-231` 无 `N:n:tag` 帧 | 报告 02 §5.3：配对后不加密约 1ms 被断（A）；PC 接收器实测不要求 → 目标相关 |
| type 96（ALAC/UDP） | ⚠️ | 会话用 type 96，但载荷是 L16 PCM、RTP PT=0x56、spf=1024/4096B：`audio.rs:301-357,403-451` | 报告 02 §7.2：未压缩 ALAC 帧、PT=96、audioFormat=0x40000、spf=352。当前为私有兼容格式 |
| type 103（buffered AAC/TCP） | ❌ | 无 | 报告 02 §7.3；报告 X10 建议 buffered 更稳（音乐场景） |
| RTP/RTCP timing/sync/retransmit | 🟡 | 仅每 2s 发 20B 同步包（PT=0x54，NTP+next ts）到 7002：`audio.rs:453-473` | 无 RTCP 211/212/213/214/215、无 timing 82/83、无 retransmit 85/86、无 PTP |
| SETUP / RECORD / SETPEERS | 🟡 | OPTIONS→pair-verify→fp-setup→ANNOUNCE→SETUP×2→RECORD；SETUP plist 硬编码 `audio.rs:34-49,301-357` | 无 GET /info、eventPort 反向通道、SETPEERS；报告 02 §6.1/§6.4 的顺序与保活不满足 |
| 音量 dB | 🟡 | `SET_PARAMETER volume`，20·log10(vol/100)，0→-144：`audio.rs:359-369,482-490` | 报告 05 §4.2 建议 `-30*(1-v/100)`（libraop/AirConnect 口径）→ 曲线待实测校准 |
| 元数据 / 封面 / 进度 | 🟡 | DMAP `mlit+minm/asar/asal/astm`、`image/jpeg` 封面、`progress: 0/pos/dur`：`audio.rs:371-401,499-522` | 封面/文本 OK；progress 发 ms，报告 02 §8.2 是 90kHz 绝对 RTP ts → 待验证接收端是否采纳 |
| PTP / 多房间 | ❌ | 无 PTP、组 UUID、SETPEERS、组音量 | 报告 02 §9；多房间需先从「单设备」定位出发 |
| classic RAOP（AP1） | 🟡 | `raop_play` 子进程：`-a`(ALAC)、探测 401/403/456 或 `MIAIR_RAOP_ENCRYPT=1` 时 `-e -u`（RSA/AES 由 libraop 完成）、cliraop `-C` 控制文件 DAAP/ART/PROGRESS：`audio.rs:599-790` | 无 DACP 反向遥控；音量固定 `-v 80`；元数据/封面/进度已真机验证 |
| 目标接收端覆盖 | 🟡 | 仅对 Airplay2OnWindows 桌面接收器验收（`.handoff/attachments/p3-p4-e2e-evidence.md:7,63`） | 未对 Apple TV/HomePod/严格 AP2 设备验证；报告 02 §12 的发送端最小路线未走完 |

### 1.2 B. MiPlay 接收端（手机妙播 → 桥）

| 维度 | 状态 | 代码证据 | 备注（报告对照 / 差距） |
| --- | --- | --- | --- |
| 发现：mDNS / 5355 / appsData | ✅ | `_mi-connect._udp`+`_lyra-mdns._udp` 应答、5355 `_miplay_lan._tcp`（QDCOUNT=0、SRV 8899）、appsData 104B、lyra AppData 按 240 字符切分：`identity.rs:61,217-229`；`discovery/lan5355.rs:5,103`；`lyra/server.rs:34,96` | 报告 04 §2.4 把 5355 标 C 级未验证；本项目真机验证（A） |
| 控制 8899：帧 / 命令表 / OPack | 🟡 | `miplay/protocol.rs`（头 `$`+u16 cmd+u16 seq+u32 len、OPack、全命令枚举）；分派 `miplay/control.rs:125-199` | 未实现/未知命令直接断连（`control.rs:197`），覆盖 0x0010、0x002E、0x0001 等 |
| 认证 legacy 挑战 | ✅ | 0x0028 发 15 位随机挑战，0x0029 校验 HMAC-SHA1(MD5("0.0.0.0") hex)：`tcp.rs:90-95`；`protocol.rs:220-228` | 报告 04 §5.1 的 16–17 位挑战为对端选择；本端自选不影响 |
| 认证 modern SafetyAuth / SafetyData | ✅ | 0x1400–0x1403、AES-128-CBC+MPEG-2 CRC32、出站 type-1 IV、入站 type-2→type-1 回退：`miplay/safety.rs:78,105,233-245,301` | 与报告 04 §4.3/§4.6/§9.2#15 基本一致；HANDOFF 记为真机硬事实 |
| Lyra / KCP 控制面 | ✅ | P-256 ECDH+HKDF-SHA256+AES-256-GCM、物理/逻辑/0x21 通道、监听 SRV 56666+历史 60949、绑虚拟 IP、10ms tick：`lyra/protocol.rs:744-921`；`lyra/server.rs:34,96`；`lyra/kcp.rs:82,96` | 仅控制面；不承载媒体（与报告一致） |
| 协商：legacy-clear 与现代 Safety | 🟡 | 两条路线均实现；legacy 认证后先发 seq5/6/7 三条明文 NOTIFY 再进 Safety；Open 需先 SetPlaySource 或 safety：`control.rs:128-199,444-460` | 报告 04 §5.1/§5.2 顺序一致；Open 前置条件偏严（可选放宽） |
| 媒体：反向 WFD 3 TCP + RTSP | ✅ | 3 条 TCP 绑虚拟 IP、MultiPort、v2 能力集、SETUP ACK 即 READY（不主动 PLAY）、CSeq 回显、TIME_OFFSET 空 Session 补 SETUP：`miplay/wfd.rs:33-74`；`miplay/rtsp.rs:16-31,289-339,414-434` | 报告 04 §6.5 的 13 步真机流程已覆盖；image socket 只 drain |
| TS / PES / 解密 | 🟡 | PES 前缀 `min(len,256)//16*16` AES-CBC、IV 按 `pes[7]` 跳可选头、streamIV 持久：`miplay/media.rs:182+` | 无 PAT/PMT 解析（硬编码音频 PID 0x1100，PSI 交给 ffmpeg）；报告 04 §6.6/§6.7 口径一致 |
| 40B UDP 校时（TimerService::Sync） | ❌ | 无 | 报告 04 §6.4；多设备共享时钟的基础 |
| 元数据 SetMediaInfo | ✅ | JSON/OPack、`mArt` base64→artwork、`mCoverUrl` URL、别名容错：`control.rs:461-531` | 报告 04 §7.2；真机封面多为占位图/手动 URL（G6） |
| 歌词 mLrc | ❌ | 无实现；GetDeviceInfo 仍声明 `needLrc=1`（env 可关）：`control.rs:331-366` | 报告 04 §7.7：无通道（D）；建议 needLrc 默认 0 或加开关 |
| 进度 0x0056 / 0x0010 | 🟡 | 0x0056 宽松解析→WebUI 与 AP progress；0x0010 未实现→断连：`control.rs:284-330` | 报告 04 §7.3：0x0010 真机未见往返；但作为未知命令断连风险高 |
| 按键回传 | ❌ | 无 | 报告 04 §7.4：无证据（D），不作为缺口 |
| 多设备：TIME_OFFSET / 63 台 / 组广播 | ❌ | 仅记录 TIME_OFFSET（`rtsp.rs:414-441`）不参与调度；无 40B、无组状态机、无扇出协调 | 报告 04 §8；当前每实例独立出声，多音箱不同步 |
| HyperOS / 固件版本差异 | 🟡 | SourceVersion 固定回 `2.1.5091615`、deviceType 由 env 默认 2、model `Android TV`：`control.rs:243-258,331-366` | 无版本矩阵；版本门控可能诱发未支持命令（与 0x0010 风险叠加） |
| 媒体 TCP 分帧 | ⚠️ | 代码 `$`+channel+u16 BE（真机可用）：`media.rs:43,60-72` | 报告 04 §6.8 称音频连接是 `$`+24bit BE；§9.2#19 建议复核抓包归属 |
| 未知字段/标签容错 | ❌ | 未知命令→断连；未知 OPack 字段仅忽略 | 报告 04 §7.5 明确「遇到未知标签/字段必须跳过而不是终止会话」 |

### 1.3 C. 桥接层

| 维度 | 状态 | 代码证据 | 备注 |
| --- | --- | --- | --- |
| 字段映射 | ✅ | SetMediaInfo→DMAP/DAAP/ART/PROGRESS、音量→AP2 dB、位置→progress：`audio.rs:990-1119`；`control.rs:461-531` | 文本/封面/进度真机验证；`mSourceName` 等无 AP 承载字段仅 WebUI |
| 控制映射 | 🟡 | Pause/Resume 仅回 ack；Close 设 Stopped 无写、无 0x0003：`control.rs:188-193` | 无 AP FLUSH/暂停送帧；依赖手机停流，恢复/结束语义待验证 |
| 能力缺口与降级 | ✅ | classic 优先、失败测 AP2、再兜底 classic；WebP→JPEG：`audio.rs:882-972`；`artwork.rs:167` | 降级策略有效；无 type103、PTP、多设备同步 |
| 方向 B（AirPlay 手机→小米音箱） | ❌ | 未实现 | 报告 05 §4.2 G1 阻塞（post-auth 首命令未知）；P2 才立项 |
| 多实例隔离 | 🟡 | 音量是进程级 `AtomicI32`（`audio.rs:52-66`）；虚拟 IP/实例/发现已按实例隔离（`instance.rs`、`devices.rs`） | 多实例音量会互相覆盖；当前 1 个 AP2 实例时不可见 |

### 1.4 报告缺口覆盖判定（04 §9.1/§9.2、05 G1–G7/X1–X10）

- **已被实现规避**：04 §9.1#1 Lyra 身份（接收端不需要，`SetMirrorKey` 直下密钥）、#3 post-auth 首命令（本端是接收端，不主动发业务命令）、#4 0x0058 首帧源身份（仅记录不校验）、#14 PES 加密范围（按报告接收端 `min(256)` 口径实现）、#15 SafetyData 首帧 IV（type-2→type-1 回退）、#16 历史 KCP 端口 60949、#17 直连 vs Lyra（两服务并存由手机选择）、#22 TIME_OFFSET 边界（空 Session 补 SETUP）。
- **仍暴露**：04 §9.1#5 `0x0022` 完整字段表（本端只发空 mediaInfoEx，不解析复杂通知）、#6 歌词/按键、#7 固件行为矩阵、#9 心跳判死（无主动心跳/清理）、#18 节目表刷新、#19/#20/#21/#23 多设备规模与缓冲、#22 仅部分。
- **04 §9.2 已落实**：0x1401 `result="0"` 非拒绝（接受 `"0"`/`"1"`）、`mDuration` 毫秒、mediaInfoEx 存在、PES 范围、密钥派生 local-first（代码按接收端 local-first，真机可用；报告标「待复算」）、TXT `sec=2` 非普适（本端不依赖）、无组级总音量、仅 Pause/Resume 组广播。
- **02 §11.1/§11.2**：HAP 配对、加密 RTSP、buffered playout、PTP、features>61 均未实现（见 A 矩阵）；AP1 AES-CBC 由 libraop 承担，桥侧未自实现；`POST /setup` 误区未犯（用 RTSP SETUP）。
- **05 的 G/X**：G1 阻塞方向 B（未启动）；G2/G3/G4/G5 在接收端角色下规避或未涉及；G6（元数据不稳定）部分暴露（mArt/mCoverUrl 常空）；G7（音量双源）已收敛到 0x000C/SetVolume 单源，但 classic 路径未落地。X1–X10 中与当前方向相关的是 X2（歌词两端无通道）、X4（MiPlay 封面/进度不可靠）、X10（realtime vs buffered，当前只用 96）。

## 2. 差距清单（按严重度）

### S1 — 高：影响真机兼容，必须补齐

- **G-01 AP2 仅对私有接收器兼容**（⚠️/🔴）。缺：真 HAP 配对、加密 RTSP、ChaCha20-Poly1305/ALAC 音频（或 FairPlay v3）；现状：假 FairPlay 固定常量 + 明文 RTSP + L16/PT=0x56（`audio.rs:34-49,250-298,403-451`）。影响：对 Apple 硬件/严格 AP2 接收端不可用；仅 Airplay2OnWindows 桌面端可出声。建议：先明确「AP2 是否进产品」——若是，按报告 02 §5.3/§6.1 重做配对与加密 RTSP（HAP 可自实现，FairPlay 报告 X7 无开源，风险极高）、音频改 ALAC/AEAD；若否，文档/WebUI 标注实验通道，classic 为主。难度：高（HAP+加密 RTSP）/极高（FairPlay）。
- **G-02 MiPlay 未知命令直接断连**（🔴）。缺：未知/未实现命令的容错；现状：`_ => stop(...)`，覆盖 0x0010 GetPosition、0x002E AddMirror、0x0001 等（`control.rs:197`）。影响：手机固件/App 更新或不同 HyperOS 版本下发一条未知命令即踢会话；报告 04 §7.5 明确要求「未知标签/字段跳过」。建议：未知命令改为记录+忽略（可按命令号回空 ack/0 标量），0x0010 回 0 或当前位置，0x002E 回拒绝；难度：低。
- **G-03 Pause/Resume/Close 未落到音频输出**（🟠）。缺：暂停时停送帧/清队列、恢复重锚、Close 时结束 WFD 与 AP 会话；现状：Pause/Resume 仅 ack、Close 仅置 Stopped 且无写（`control.rs:188-193`）。影响：暂停后音箱可能继续播 ≤480ms 残留 PCM；结束/恢复依赖手机停流（待验证），用户可感知。建议：Pause 暂停 AP2 送帧+清 PCM 队列（或 FLUSH 近似）、Resume 重锚时间戳、Close 触发 media/AP 收尾；难度：中。
- **G-04 classic 路径音量不随手机变化**（🟠）。缺：classic 输出音量同步；现状：`set_requested_volume` 只被 AP2 任务消费，`raop_play` 固定 `-v 80`（`audio.rs:595-650,1094`）。影响：SHIELD 等 classic 设备音量键无效（真机可见）。建议：评估 libraop 运行时音量/SET_PARAMETER 接口或重启子进程的代价；若不可行，文档明确「classic 音量不支持」并在 WebUI 提示；难度：中高。
- **G-05 手机音量是进程级全局**（🟠）。缺：按实例隔离；现状：`REQUESTED_VOLUME: AtomicI32`（`audio.rs:52-66`）。影响：多实例时 A 手机音量会覆盖 B 实例的 AP2 输出。建议：改为每 target/实例一个 `watch` 或 `HashMap`；难度：低。

### S2 — 中：标准符合性 / 需实测校准

- **G-06 AP2 progress 单位不符报告**：发 `progress: 0/pos_ms/dur_ms`（`audio.rs:386-394`），报告 02 §8.2 为 90kHz 绝对 RTP 时间戳。影响：接收端进度条可能不更新/异常（待验证 PC 接收器行为）。建议：按 RTP-Info/rtptime 基准换算或先实测；难度：低。
- **G-07 AP2 音量曲线与报告 05 不一致**：20·log10（`audio.rs:482-490`）vs `-30*(1-v/100)`。影响：音量档位/手感偏差（待验证）。建议：按目标设备实测记录 dB-感知曲线后校准；难度：低。
- **G-08 媒体 TCP 分帧归属待复核**：代码 `$`+channel+u16（`media.rs:43,60-72`，真机可用），报告 04 §6.8/§9.2#19 称音频连接为 24-bit 长度。影响：换机型/固件可能错位断流。建议：真机抓包复核，并考虑首帧双格式探测；难度：低-中（需抓包）。
- **G-09 设备信息字段/版本固定**：14 字段 vs 报告 20 字段；SourceVersion 固定 `2.1.5091615`、deviceType 由 env（`control.rs:243-258,331-366`）。影响：手机按版本/能力下发未支持命令（与 G-02 叠加）。建议：补字段、版本可 env 覆盖、按机型矩阵回归；难度：中。
- **G-10 Open 前置条件过严**：必须已见 SetPlaySource 或 safety，否则 stop（`control.rs:446`）。影响：第三方/旧源直接 Open 会被断。建议：放宽为接受并记录；难度：低。
- **G-11 无主动心跳/死链判死**：不回 0x001a 主动保活、不清理静默连接（报告 04 §3.4：5s/15s/1s）。影响：死链占用实例与端口。建议：加空闲超时清理；难度：低。

### S3 — 低：可选增强（取决于产品定位）

- **G-12 多设备同步未实现**：TIME_OFFSET 只记录、无 40B 校时/组广播/扇出协调（报告 04 §6.4/§8）。影响：多音箱不同步；单设备可用。建议：只有「多房间」成为产品需求时才做；难度：高。
- **G-13 歌词**：无通道（报告 04 §7.7 D），但 GetDeviceInfo 仍声明 `needLrc=1`。建议：默认 0 或加开关，避免虚假能力声明；难度：低。
- **G-14 按键回传**：报告无证据（D），建议保持不做并在文档注明；难度：低。
- **G-15 封面增强**：手机 mArt/mCoverUrl 不稳定（G6），当前占位图/手动 URL/WebUI（用户已明确不做在线匹配）；作为设计约束记录，非缺口。

## 3. 与报告冲突 / 报告未覆盖的私有事实

### 3.1 冲突与取舍（以哪边为准）

| # | 项 | 报告（docs/） | 代码（miaird/） | 取舍 |
| --- | --- | --- | --- | --- |
| 1 | AP2 音频格式 | 未压缩 ALAC、PT=96、audioFormat=0x40000、spf=352（02 §7.2，A） | L16 PCM、PT=0x56、spf=1024/4096B（`audio.rs:301-357,403-451`） | 以代码为准（PC 接收器真机验证），但**仅私有兼容**；对标准接收端需按报告改 |
| 2 | 加密 RTSP | 配对后必须加密，否则 ~1ms 断开（02 §5.3，A） | 明文 RTSP，PC 接收器可用（`audio.rs:131-231`） | 以「目标接收端实测」为准（本项目验收），Apple 硬件按报告（待验证） |
| 3 | 配对 | HAP pair-setup + pair-verify 或 transient（02 §5.2，A） | 仅 pair-verify + 假 FairPlay 固定常量（`audio.rs:250-298`） | 同上：私有接收器接受；真 Apple 需 HAP |
| 4 | 音频加密 | ChaCha20-Poly1305、shk 明文下发（02 §5.4，A） | AES-128-CBC/帧，key=SHA512(FairPlayDerived‖shared)（`audio.rs:301-330,403-451`） | 以代码/真机为准（私有），标注与报告不符 |
| 5 | progress | 90kHz 绝对 RTP 时间戳（02 §8.2，A/B） | `progress: 0/pos_ms/dur_ms`（`audio.rs:386-394`） | 倾向报告；待 PC 接收器实测后定 |
| 6 | 音量曲线 | `-30*(1-v/100)`（05 §4.2，B，libraop 口径） | 20·log10（`audio.rs:482-490`） | 待实测校准（不同接收端映射不同） |
| 7 | 媒体 TCP 分帧 | `$`+24bit BE（04 §6.8，A/待复核） | `$`+channel+u16 BE（真机可用，`media.rs:43,60-72`） | 待抓包；当前以代码为准 |
| 8 | 5355 发现 | 04 §2.4 标 C 级未验证 | 真机验证 QDCOUNT=0、SRV 8899（`lan5355.rs:5,103`） | 以代码/真机为准（A） |
| 9 | 0x0028 挑战长度 | 真机 16–17 位（04 §3.3，A） | 本端生成 15 位（`tcp.rs:90-95`） | 以代码为准（接收端自选，手机只回 HMAC） |
| 10 | 0x0037 版本 | 各固件不同（如 LX06 1.94.13） | 固定 `2.1.5091615\0`（`control.rs:243-258`） | 以代码为准（真机工作），但版本门控可能诱发未支持命令（G-09） |
| 11 | 0x001e 设备信息 | 20 字段/415B（04 §7.2，A） | 14 字段（`control.rs:331-366`） | 代码真机可用，降级为私有子集 |
| 12 | PES 加密范围 | 04 §9.1#14 未闭合（接收端 min(256) vs 发送端整 AU） | `min(len,256)//16*16`（`media.rs:182+`） | 与报告接收端口径一致（A） |
| 13 | Safety 出站 IV | 04 §9.1#15 首帧 IV 未闭合 | 出站恒 type-1（`safety.rs:233-245`） | 以代码/真机为准（HANDOFF 硬事实） |

### 3.2 必须保留的私有兼容事实（重构时不可丢）

- **AP2 私有常量**：FP_SETUP 16B `46504c590301030000000098038f039c`、KeyMsg mode3 164B、FairPlay 派生音频 key `63082ff46b87d13d8211e048a696d914`、eiv 固定 `00..0f`、SETUP#1/#2 binary plist 硬编码（`audio.rs:34-49`）。仅对当前接收器有效，不能当通用 FairPlay。
- **AP2 私有流参数**：spf=1024（每帧 4096B，44.1k/L16/双声道）、RTP PT=0x56、SSRC `MAP1`(0x4D415031)、同步 PT=0x54、UDP 7002/7003（`audio.rs:70-77,301-357,403-473`）。
- **AP2 RTSP 细节**：pair-verify step2 AES-CTR 从 IV+4 块起（接收端先消费 64B 零流）；头+二进制 body 必须一次 `write_all`（分两次→`Unrecognized data`→`PairVerified: False`→fp-setup 401）；所有请求同一 Active-Remote（`audio.rs:191,250-298`）。
- **MiPlay 发现**：5355 `QDCOUNT=0` + SRV 8899 + 双 socket（通配收组播/虚拟 IP 收单播）（`lan5355.rs:1-6,143-182`）；appsData 104B 断言、lyra AppData 按 240 b64 字符切分多条（`identity.rs:61,217-229`）。
- **Lyra/KCP**：SRV 56666 与历史 60949 同时监听、应答绑虚拟音箱 IP、KCP 10ms tick、conv=0x12345678（`lyra/server.rs:34,96`；`lyra/kcp.rs:82,96`）。
- **Lyra 0x21**：响应 f1 必须回显请求 client_channel_id、f2=274、f3=8899、f5=1、f6=0；connect request 必须无条件回 field11 ResponseOfPeerPort（否则 52008/52013）（`lyra/protocol.rs:744-921`）。
- **8899 安全序列**：legacy 认证后必须先发 3 条明文 NOTIFY（seq5 mode=2、seq6 空 mediaInfoEx、seq7 state=0）再进 Safety；SafetyAuthAck 后补加密空 mediaInfoEx（`control.rs` authenticate/safety_notify；报告 04 §7.5 A）。
- **Safety 密钥/IV**：authKey=MD5_hex_ascii(四元组 local-first、数字→a-j)；出站 IV=key（尽管 selection 宣称 aesIvType=2）；入站 type-2→type-1 回退；CRC32/MPEG-2 大端（`safety.rs:78,105,233-245`）。
- **WFD**：3 条 TCP 必须 bind 虚拟 IP，第 2/3 条源端口写 MultiPort；SETUP 必须带 MultiPort；SETUP ACK 即 READY、不主动 PLAY；CSeq 回显实际值（手机切换源会跳号）；TIME_OFFSET 空 Session 补发 SETUP（`wfd.rs:33-74`；`rtsp.rs:289-339,414-434`）。
- **WFD 能力集原文**：`wfd_audio_codecs_v2: 15 3 3`、`content_SP_protection: 4 1 256 3 1 1 0 0`、`secure_win:enable`、`device_info: -1×7`、`lib_version: audio-speaker-mico-cloud 2.1.5091615`（`rtsp.rs:16-31,289-339`）。
- **媒体**：PES IV 按 `pes[7]` 跳可选头后取、CBC 整前缀一次解、streamIV 持久、私有 IV 覆盖；媒体 TCP 本项目按 `$`+channel+u16（真机）；image socket 只 drain（`media.rs:43,182+`；`wfd.rs`）。
- **控制**：0x0000 Open 载荷必须尾部 NUL（Safety 会话允许缺省）、`wfd://ip:port?mirrorMode=1`；0x006c 三密钥各取 16 ASCII 不做 hex 解码；`0x0040` 内容不解析（`protocol.rs:319-366`；`control.rs:413-460`）。
- **封面/元数据**：WebP→JPEG（AirCast 只认 image/jpeg）、FNV 去重、`mArt` 内联 base64（`artwork.rs:131-167`）。

## 4. 补齐优先级建议

### 4.1 与 05 的 P0–P4 路线对照

| 路线 | 现状 | 说明 |
| --- | --- | --- |
| P0 方向 A 单设备出声 | ✅ 达成 | SHIELD classic 真机出声（11-17）；PC 接收器 AP2 出声；电视 .50 双协议不通属设备侧（`.handoff/attachments/auto-bridge-mapping-evidence.md:208`） |
| P1 元数据/控制 + 多设备扇出 | 🟡 | 元数据/封面✅；控制语义🟡（G-03/G-04）；多设备扇出🟡/未同步 |
| P2 方向 B 可行性 | ❌ 未启动 | 需 G1 fresh-session 抓包 + MiPlay source 原型（报告 05 §7） |
| P3 方向 B 产品化 | ❌ 未启动 | 接收端侧 Safety/PES 已实现；发送端/多音箱组未做 |
| P4 可选方向 D 扇出 | ❌ 未启动 | 与多设备同步共享前置 |

### 4.2 建议的下一步（3–5 项，按性价比排序）

1. **MiPlay 接收端健壮性包（G-02/G-10/G-11）**：未知命令容错、0x0010 应答、放宽 Open 前置、空闲连接清理。验收：注入未知命令/0x0010 不掉线；静默连接 15s 回收。难度低、收益最高（真机稳定性）。
2. **控制语义落地（G-03/G-04/G-05）**：Pause 停送帧+清队列、Resume 重锚、Close 收尾；classic 音量方案（运行时音量或明确不支持）；音量按实例隔离。验收：手机暂停立停、恢复不破音；SHIELD 音量键生效或文档标注。难度中。
3. **AP2 定位与实测校准（G-01/G-06/G-07/G-08）**：先用 PC 接收器实测 progress 单位与音量曲线（改小实验即可验证），再决定是否投入 HAP/加密 RTSP；同时抓包复核媒体分帧 24-bit vs u16。产出：AP2 支持矩阵（哪些接收端可用）。难度中（实测）/高（标准化）。
4. **方向 B 可行性（P2，需用户决策后）**：做一次 fresh-session 抓包确定 post-auth 首命令（G1），不承诺实现。难度高（需真机/代理环境）。
5. **多设备同步（G-12，若产品需要）**：40B 校时 + TIME_OFFSET 调度 + 多实例时间线；否则在计划中显式声明「仅单设备」。难度高。

## 5. 需用户决策点

1. **AP2 的产品定位**：接受「实验通道」（仅 Airplay2OnWindows 软接收器，文档标注）并主推 classic，还是投入 HAP 配对+加密 RTSP+ALAC/AEAD 的标准化改造（FairPlay 路径报告 X7 无开源，风险极高）？
2. **目标接收端优先级**：SHIELD AirCast（classic 已通）/ 电视 .50（当前双协议不通）/ PC 接收器（AP2 已通）/ Apple 设备（未通）——决定后续验证与功能投入顺序。
3. **classic 音量**：接受「不支持/固定」并文档说明，还是投入自研 RAOP 发送端（大工程）或寻找 libraop 运行时音量接口？
4. **多音箱/多房间同步**是否在产品范围内（决定 G-12、40B 校时、TIME_OFFSET 调度是否立项）？
5. **方向 B（AirPlay 手机→小米音箱）**是否启动：报告 G1 需 fresh-session 抓包授权与真机环境；若不启动，建议在路线图中显式排除以免误判「缺口」。
6. **媒体分帧复核**：24-bit vs u16 需真机抓包（谁提供时间窗/设备），否则保持现状并在文档标注「待验证」。
7. **WebUI 是否升级为唯一控制面**（实例启停/音量/封面/状态；报告 X9 说两协议无本机控制 API，桥自身的 WebUI 不受此限）？
