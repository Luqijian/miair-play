---
title: "MiAirPlay 架构评审与重构规划（供审核，未实施）"
status: draft-for-review
version: v0.1
updated: 2026-11-18
scope: "miair_play 当前代码（Python 0.2.0 + Rust 0.3.0）与 docs/ AirPlay/MiPlay 调研报告对照后的架构结论与分阶段改造计划"
audience: "项目负责人审核；后续接手的 Agent / 开发者"
related:
  - "../README.md（调研报告总索引与证据分级）"
  - "../02-airplay-protocol.md"
  - "../04-miplay-protocol.md"
  - "../05-bridge-and-gaps.md"
  - "drafts/01-audit-crypto-wire.md"
  - "drafts/02-audit-miplay-pipeline.md"
  - "drafts/03-audit-platform-ops-web.md"
  - "drafts/04-gap-vs-research.md"
---

# MiAirPlay 架构评审与重构规划

> **本文性质：规划文档，不含任何代码改动。**
> 按用户要求：先出规划、经审核同意后才实施。本文中所有“建议/方案/阶段”均待审核；
> 标 **【决策】** 的条目必须由项目负责人拍板后才能进入实施。
>
> 证据等级沿用 `docs/README.md` 约定：**A** = 源码/官方文档/真机直接证实；**B** = ≥2 独立来源；
> **C** = 单源或逆向推断；**D** = 未知/无证据。本文中“代码事实”= 当前 `miaird/` 源码可引用
> 且多数已在真机或单测中验证（见 `.handoff/attachments/`）。

---

## 0. 执行摘要（先看这一页）

**结论一句话：** 项目“能跑通”的部分（MiPlay 接收端 + AirPlay classic 输出 + WebUI + 容器交付）已经
达到可演示水平，真正的短板不在“功能数量”，而在 **协议诚实性、会话生命周期、控制语义落地、
全局状态耦合、以及交付可复现性**；建议先做一轮“低风险高收益”的稳定性/安全加固（P8），
再做行为不变的结构重构（P10），最后按 **【决策】** 结果决定是否投入 AP2 标准化、classic 原生发送端、
多设备同步与方向 B。

**四个最需要先解决的问题（S1 级）：**

| # | 问题 | 证据 | 一句话方案 |
| --- | --- | --- | --- |
| S1-A | “AP2”其实是私有兼容通道（假 FairPlay、明文 RTSP、L16/PT=0x56），只对 Airplay2OnWindows 有效 | `miaird/src/audio.rs:1`（模块自述）、`audio.rs:34-49`、`audio.rs:301-357`；审计 01/04 | 明确产品定位：**改名 + 文档标注 + WebUI 诚实提示**，主推 classic；是否做真 AP2 由 **【决策 D1】** 定 |
| S1-B | MiPlay 接收端遇到未知命令直接断连，固件/App 一升级就掉 | `miplay/control.rs:197` `unsupported legacy command → stop`；`control.rs:446` Open 前置过严 | 未知命令改为“记录 + 忽略/安全应答”，加空闲连接清理；**P8 第一批做** |
| S1-C | Pause/Resume/Close 只回 ack，没有真正作用到音频输出 | `control.rs:188-193`；审计 04 G-03 | 控制语义落到 `AudioPump`（停送帧/清队列/重锚/收尾） |
| S1-D | 多实例共享进程级全局状态（音量、WebUI 单例、PCM 峰值等） | `audio.rs:52-66` `REQUESTED_VOLUME`；`web.rs` OnceLock 单例；审计 02 S1-3 | 引入 `InstanceCtx`（每实例一 actor），全局仅保留只读注册表 |

**四项必须先确认的边界假设：**

1. 仓库**不是 git 仓库**（HANDOFF 明确禁止 git 命令）。重构前需要先建立“可回退基线”（见 P8-0）。
2. 交接方登记的设备指纹 `8211432f84a7` 与本机实算 `958efb4bdf2e` **不一致**；但 rustc/node/ssh/adb/python/ffmpeg
   均可用，判断为**同一项目环境的不同采样**。本文按“同环境”推进，但所有真机结论仍以服务器容器 + 局域网设备为准。
3. 真机验收当前被 HAOS 侧 AirCast 插件缓存 SHIELD 旧 IP（.151 → 现 .177）**阻塞**，需用户重启 AirCast 插件后才能
   验证 SHIELD 歌名/封面/进度（HANDOFF §4）。**这不影响本规划编写，但影响 P8/P9 的验收时间。**
4. Python 0.2.0 是**冻结参考实现**（线上回滚用），本轮不改造 Python，只把它作为行为对等测试的 oracle。

**建议的下一步（按顺序，全部待审核）：**
`P8-0 建立可回退基线 → P8 稳定性/安全加固 → P9 控制语义与 AP2 诚实验证 → P10 结构重构（行为不变）
→ P11/P12/P13/P14 由【决策 D1–D4】决定是否启动`。

---

## 1. 背景、目标与范围

### 1.1 项目在做什么

MiAirPlay 把局域网里的 **AirPlay 设备**（SHIELD/AirCast、电视、PC 接收器…）“虚拟成”
**小米妙播（MiPlay）接收端**：手机在妙播选择器里选中虚拟音箱后，PCM 音频经桥转发到真实 AirPlay 设备。
方向 A（已实现）＝ **手机 → MiPlay 接收 → AirPlay 发送**；方向 B（未启动）＝ **AirPlay 手机 → 小米音箱**。

### 1.2 用户已表达的目标与硬约束（来自 HANDOFF 与历史会话）

| 约束 | 内容 | 现状 |
| --- | --- | --- |
| 语言 | 桥接程序尽可能 Rust；Rust 无法满足再用 C/C++；保证性能 | Rust 10,421 行 + C（libraop/KCP/ffmpeg） |
| 交付 | 容器化部署到 iStoreOS（192.168.50.<n>），WebUI 管理 | 已达成（镜像 172MB，分层构建 34s） |
| 真机 | 每阶段必须真机门禁（手机妙播 → 虚拟设备 → 实际出声/元数据） | P0–P7 已按此推进 |
| 回滚 | 保留 Python 0.2.0 镜像可回滚 | 已保留 |
| 产品取舍 | 不做“歌名+歌手在线匹配封面”；手机妙播元数据本身无封面 | 已确认 |
| 流程 | 长任务后台跑、不阻塞用户；不黑盒试密钥/帧格式；回答区分已验证/推断 | 已遵守 |
| 本轮 | **先出规划文档，不实施；审核通过后再动代码** | 即本文 |

### 1.3 本轮范围与非目标

- **范围**：现状盘点、与 `docs/` 调研报告对照、问题清单与解决方案、目标架构、分阶段路线、风险与回退、待决策项。
- **非目标**（本轮不做）：改代码、改配置、跑部署、抓包、改 Python、动 true-device 设置。
- 文中给出的 `file:line` 是**定位锚点**，不等于已逐行复核；复核将在实施阶段按阶段门禁进行。

---

## 2. 现状盘点

### 2.1 双轨状态

| 轨道 | 版本/位置 | 状态 | 用途 |
| --- | --- | --- | --- |
| Python | `src/miair_play/`，13,105 行，0.2.0 | **冻结**（行为参考），pytest 71 passed | 回滚镜像、行为 oracle |
| Rust | `miaird/`，10,421 行，0.3.0 | **主线**，84 项测试全绿（6 个测试二进制 + 单测） | 现网 `miair-play:0.3.0` 容器 |
| C/vendor | `vendor/`（libraop、KCP、ffmpeg、171 个 vendored crate） | 保留 | classic RAOP 发送（raop_play）、KCP 传输、编解码 |

### 2.2 运行形态与部署

```
iStoreOS 192.168.50.<n> (/root/docker/miair_play)
└── docker compose: 容器 miaird（network_mode: host, image miair-play:0.3.0）
    ├── 自动模式：发现局域网 AirPlay 设备 → 每设备分配虚拟 IP（192.168.50.<n>–254）
    │   └── 每个实例：Lyra(56666) + 5355 应答 + MiPlay 8899 接收 + AirPlay 输出任务
    ├── WebUI http://192.168.50.<n>:18080（axum REST + SSE + React 静态资源）
    └── /data（devices.json、settings.json、封面缓存、抓包 WAV）
真机侧：手机妙播（MiPlay）→ 虚拟音箱；SHIELD/AirCast(.177) 走 classic；PC 接收器走“私有 AP2”
```

### 2.3 模块地图（Rust，行数为当前实测）

| 模块 | 行数 | 职责 | 主要文件 |
| --- | --- | --- | --- |
| `audio.rs` | 1233 | AirPlay 输出：私有 AP2（假 FairPlay）+ classic（raop_play 子进程）+ 协议探测 + 元数据 | `audio.rs:1,56,250,301,403,599,882,990` |
| `lyra/protocol.rs` | 928 | Lyra 控制面：P-256 ECDH + HKDF + AES-256-GCM、0x21 通道 | `lyra/protocol.rs:744-921` |
| `web.rs` | 878 | axum 路由/SSE/静态资源、全局 AppState | `web.rs:58,192,220,438,636,798,857` |
| `discovery/airplay_names.rs` | 793 | mDNS 浏览 + 按 IP 反查设备名/能力 | `airplay_names.rs:40` |
| `lyra/server.rs` | 764 | Lyra mDNS（`_mi-connect`/`_lyra-mdns`）+ KCP 服务 | `lyra/server.rs:34,96` |
| `miplay/control.rs` | 755 | 8899 控制会话（legacy + Safety）、命令分派、元数据 | `control.rs:197,331,413,446,461` |
| `miplay/media.rs` | 576 | `$` 分帧 → RTP → TS → PES → AES 解密 → ffmpeg → PCM | `media.rs:43,60,182` |
| `devices.rs` | 550 | 设备偏好、虚拟 IP 池、设备档案 | `devices.rs:38,135,305` |
| `miplay/rtsp.rs` | 535 | 反向 WFD RTSP 状态机 | `rtsp.rs:16,289,414` |
| `artwork.rs` | 497 | 封面抓取/转码/持久化 | `artwork.rs:131,167,299` |
| `miplay/safety.rs` | 473 | SafetyData v1：AES-128-CBC + CRC32/MPEG2 + IV 回退 | `safety.rs:78,105,233` |
| `miplay/protocol.rs` | 454 | 帧格式/OPack/命令枚举/挑战应答 | `protocol.rs` |
| `discovery/lan5355.rs` | 289 | 5355 单播 DNS-SD 应答（QDCOUNT=0） | `lan5355.rs:5,103` |
| `identity.rs` | 274 | 虚拟设备身份（appsData/lyra TXT/5355 TXT） | `identity.rs:61,217` |
| `instance.rs` | 262 | 实例管理器（差量收敛、重试） | `instance.rs:99,150,204,255` |
| `miplay/tcp.rs` | 246 | 8899 监听/挑战/交给 WFD | `tcp.rs:20` |
| `main.rs` | 245 | 参数/配置优先级、自动与静态模式、启动编排 | `main.rs:21,47,97` |
| `discovery/airplay_browse.rs` | 244 | mDNS 浏览 AirPlay 设备 | — |
| `miplay/wfd.rs` | 228 | 绑虚拟 IP 回连手机 3 条 TCP | `wfd.rs:44,142` |
| `lyra/kcp.rs` | 160 | C ikcp FFI 封装 | `kcp.rs:52,82,96` |
| `lib.rs` | 18 | 模块导出 | — |

配套：`webui/`（React 18 + Vite 6 + Tailwind 4，5 页）、`scripts/`（部署、测试接收端、PCM 播放器、抓包断言）、
`tests/`（Python 11 文件）、`miaird/tests/`（6 个测试二进制）。

### 2.4 端到端数据流（现状）

```
手机(妙播)                                   miaird 实例(虚拟IP)                        AirPlay 设备
  │ mDNS/5355 发现（_mi-connect/_lyra-mdns/_miplay_lan）  │
  │ ────────────────────────────────────────────────▶ │
  │ TCP 8899 挑战/认证（legacy HMAC-SHA1 或 SafetyData） │
  │ ────────────────────────────────────────────────▶ │ control.rs
  │ SetPlaySource / Open(wfd://…)                        │
  │ ────────────────────────────────────────────────▶ │
  │ 手机反向连 3 条 TCP（RTSP/图像/媒体，绑虚拟IP）◀────│ wfd.rs + rtsp.rs
  │ TIME_OFFSET / SETUP ACK（不主动 PLAY）              │
  │ 媒体：$帧 → RTP(PT33) → TS → PES → AES-128-CBC 前缀  │ media.rs
  │                                          └─▶ ffmpeg 子进程（TS→PCM）
  │ 元数据：SetMediaInfo/GetPosition/SetVolume 等        │ control.rs → web + audio
  │                                                     │
  │                                              PCM mpsc(24)≈480ms
  │                                                     ▼
  │                                        ┌───────── audio.rs ─────────┐
  │                                        │ classic: raop_play 子进程  │──▶ SHIELD(AirCast)
  │                                        │   + cliraop -C 元数据文件   │
  │                                        │ ap2: 私有 AP2（L16/0x56）  │──▶ PC 接收器
  │                                        └────────────────────────────┘
  │ WebUI（axum REST + SSE）◀── AppState（进程级单例，含 sessions/媒体信息/日志）
```

### 2.5 已验证能力（可作为“不回归”基线）

| 能力 | 证据 | 状态 |
| --- | --- | --- |
| 手机妙播发现虚拟设备（mDNS + 5355） | 真机（附件 auto-bridge；`lan5355.rs` QDCOUNT=0 已验证） | A |
| 蓝色勾/不转圈 + 实时出声 | 真机（P3/P4 附件） | A |
| SHIELD 经 classic 出声 | 真机 2026-11-17（`p7-*-evidence.md`） | A |
| PC 接收器经“私有 AP2”出声（PairVerified） | 真机（`p3-p4-e2e-evidence.md`） | A |
| 歌名/歌手/专辑/时长/封面（classic 与私有 AP2 各自链路） | 真机 + 单测（`p7-build-metadata-evidence.md`） | A |
| WebUI 会话/峰值/日志/封面/双实例 | 真机（`p4-p6-rust-webui-evidence.md`） | A |
| 容器化部署 + 分层构建 34s + 镜像 172MB | 附件 `rust-p1-build-state.md` | A |
| 84 项 Rust 测试（含跨语言加密向量、Python 对等） | `cargo test`（历史记录） | A |

### 2.6 半成品/未验证（与 §5 差距清单对应）

- “AP2”是私有兼容：仅 Airplay2OnWindows 验证，**未对 Apple TV/HomePod/严格 AP2 接收端验证**。
- TIME_OFFSET 只记录未调度；40B UDP 校时未落地；多设备同步未实现。
- Pause/Resume 仅回 ack；Close 无收尾；classic 音量固定 `-v 80`；手机音量是进程级全局。
- progress 单位（ms vs 90kHz 绝对 RTP ts）未实测；媒体 TCP 分帧 24-bit vs u16 待抓包复核。
- 歌词无通道（`needLrc=1` 仍声明）；按键回传无证据。
- 方向 B（AirPlay 手机 → 小米音箱）被 post-auth 首命令未知阻塞（报告 05 G1）。

### 2.7 工程与环境约束（会直接影响改造节奏）

| 约束 | 内容 | 影响 |
| --- | --- | --- |
| 非 git 仓库 | 目录无 `.git`，HANDOFF 明确“不要执行 git 命令” | 重构前必须先建基线快照（P8-0） |
| 编译镜像 rust 1.83 | iStoreOS 代理唯一可达；edition2024 依赖不可用（clap 已移除） | 新依赖必须兼容 1.83，且需 vendored |
| 依赖锁定 | `uuid 1.17.0/tokio 1.43.0/indexmap 2.7.0/zeroize 1.8.1/socket2 0.5.9/base64ct 1.6.0/backtrace 0.3.74` | 升级需单独评估，不能顺手 `cargo update` |
| vendored crates | 171 个；**无** `chacha20poly1305`、`tokio-util`、`srp`、`plist`、`mdns`、`rubato`、`rsa` | 目标架构若依赖这些需先 vendoring 评估 |
| 构建网络 | `docker build --network host`；外网走 SOCKS5 `socks5://192.168.50.<n>:7893` | CI/依赖获取受限 |
| 服务器磁盘 | `/tmp` 1.9G tmpfs；镜像分层；`tar xzf` 只增不删 | 大重构产物要控制体积 |
| 契约验证 | classic 用 shairport-sync **3.3.8**（勿用 4.x）；`scripts/pcm_tcp_player.py` 听流 | 验收工装固定 |
| 真机阻塞 | HAOS AirCast 插件缓存 SHIELD 旧 IP；需用户重启插件 | P8/P9 真机门禁要等用户操作 |

### 2.8 需记录的环境差异（不阻塞，但写入验收记录）

- 指纹：交接方 `8211432f84a7` vs 本机 `958efb4bdf2e`（算法一致、采样不同）。
- 本机：rustc/cargo 1.100.0、node v26.13.1、Python 3.10.6、ffmpeg 7.1、adb 有 `<phone-serial>` 与 `192.168.50.<n>:5555`。
- 服务器：SSH `<deploy-host>` 可用；容器 `miaird`、WebUI `http://192.168.50.<n>:18080`。

---

## 3. 与 `docs/` 调研报告的对照：取其精华、去其糟粕

### 3.1 三栏总表

| 报告结论（docs/02、04、05） | 当前实现 | 处置 | 理由 |
| --- | --- | --- | --- |
| classic RAOP（AP1）是覆盖 Apple 生态最广的音频路径；AES-CBC + ALAC + 明文 RTSP 可用 | 已用 `raop_play`（libraop C）实现，真机出声 | **保持 + 加固** | 成本最低、兼容最好 |
| 真 AP2 需 HAP 配对 + 加密 RTSP + ChaCha20/AEAD + ALAC；Apple 设备还要 FairPlay（报告 X7：无开源） | “私有 AP2”只对 PC 接收器有效 | **降级为实验通道 + 诚实标注**；是否标准化由 D1 定 | 继续叫“AP2”会误导用户与后续维护 |
| MiPlay 控制帧 `$`+cmd+seq+len、8899、legacy 挑战与 SafetyData 两代 | 已实现且真机通过 | **保持** | 与报告 A 级一致 |
| MiPlay 未知标签/字段必须跳过，不能断会话（04 §7.5） | 未知命令直接 `stop`（`control.rs:197`） | **立即修正**（P8） | 固件升级即掉线，风险最高 |
| 元数据：SetMediaInfo 有 title/artist/album/duration/coverUrl/duration/deviceState；mediaInfoEx 存在 | 已解析并落 WebUI/AirPlay | **保持**，补 progress/position 语义 | 已在真机验证 |
| 歌词无传输通道（D）；按键回传无证据（D） | 无实现，但声明 `needLrc=1` | **去糟粕**：默认 `needLrc=0`；不做按键 | 不虚报能力 |
| 5355 `_miplay_lan._tcp` 报告标 C；实现真机验证 A | 已实现（QDCOUNT=0/SRV8899） | **保持**，回写报告置信度（后续） | 项目自身是最强证据 |
| WFD：Open 后 3 条 TCP、MultiPort、SETUP ACK 即 READY、不主动 PLAY | 已实现 | **保持** | 真机验证 |
| PES 前缀 AES-128-CBC（接收端 min(len,256)） | 已按此实现 | **保持** | 与接收端角色一致 |
| 多设备：发送端时钟主 + TIME_OFFSET + 40B 校时 + 组广播 + 63 台 | 全未实现 | **暂缓**（D3） | 产品定位未定，先修单设备正确性 |
| AP2 buffered(type 103)/PTP/SETPEERS/event 通道 | 未实现 | **暂缓**（D1/D3） | 依赖标准化决策 |
| 方向 B（AirPlay→小米音箱）被 post-auth 首命令阻塞（G1） | 未启动 | **暂缓**（D4） | 需 fresh-session 抓包授权 |
| 封面：手机端 `mCoverUrl/mArt` 常空；WebP→JPEG 必须桥侧转码 | 已实现转码 + 占位图 | **保持**，把“不支持在线匹配”写进文档 | 用户已明确 |

### 3.2 与报告冲突处的取舍原则

审计稿 04 已列出 13 条冲突。本文的取舍原则是：**“真机可复现”优先于“报告推断”，“标准接收端可用”优先于“单设备能响”**；
冲突条目的最终处理在 P8/P9 的验收记录里逐条固化，并回写 `docs/`（报告是活文档，不是一次性的）。

| 冲突 | 取舍 | 后续动作 |
| --- | --- | --- |
| AP2 音频格式（ALAC/0x40000/PT96 vs L16/0x56） | 当前以代码（私有）为准 | WebUI/文档标注；D1 决定是否标准化 |
| 加密 RTSP（报告：不加密 ~1ms 断开） | 当前明文可用（PC 接收器） | 明确“仅私有接收器”；Apple 硬件不在当前验收范围 |
| progress 单位 | 倾向报告（90kHz 绝对 ts） | P9 做一次 PC 接收器 A/B 实测定案 |
| 音量曲线 | 当前 `20·log10`；报告 05 为 `-30*(1-v/100)` | P9 实测校准，写回配置常量 |
| 媒体 TCP 分帧 24-bit vs u16 | 代码 u16 真机可用 | P9 抓包复核（可做双格式探测） |
| 5355 | 以代码/真机为准（A） | 后续回写报告 04 §2.4 置信度 |
| 0x0028 挑战长度 15 vs 16–17 | 由接收端自选，不构成问题 | 文档注明 |
| 设备信息 14 字段 vs 20 字段 | 以代码可用为准，标注“私有子集” | P9 补字段（低优先） |

### 3.3 必须保留的私有兼容事实（重构红线，禁止“顺手清理”）

> 这些事实来自真机逆向与验证，任意一条丢失都可能导致“能连上但不出声/断连”。审计稿 04 §3.2 有完整清单，
> 实施时必须逐条写成测试或常量注释（带来源）。

- **AP2 私有常量**：FP_SETUP 16B、KeyMsg mode3 164B、FairPlay 派生音频 key `63082ff46b87d13d8211e048a696d914`、
  `eiv` 固定 `00..0f`、SETUP#1/#2 binary plist（`audio.rs:34-49`）。
- **AP2 私有流参数**：spf=1024（4096B/帧，44.1k/L16/双声道）、RTP PT=0x56、SSRC `MAP1`、同步 PT=0x54、UDP 7002/7003。
- **AP2 RTSP 细节**：pair-verify step2 AES-CTR 从 IV+4 块起；头+二进制 body 一次 `write_all`；同一 `Active-Remote`。
- **MiPlay 发现**：5355 QDCOUNT=0、SRV 8899、双 socket；appsData 104B 断言；lyra AppData 按 240 b64 字符切分。
- **Lyra/KCP**：SRV 56666 + 历史 60949；KCP 10ms tick；conv=0x12345678；0x21 响应 f1 回显/f2=274/f3=8899/f5=1/f6=0。
- **8899 安全序列**：legacy 认证后先发 3 条明文 NOTIFY（seq5 mode=2、seq6 空 mediaInfoEx、seq7 state=0）再进 Safety；
  SafetyAuthAck 后补加密空 mediaInfoEx。
- **Safety**：authKey=MD5_hex_ascii(四元组、数字→a-j)；出站 IV=key；入站 type-2→type-1 回退；CRC32/MPEG-2 大端。
- **WFD**：3 条 TCP 必须 bind 虚拟 IP；第 2/3 条源端口写 MultiPort；SETUP ACK 即 READY；CSeq 回显；TIME_OFFSET 空 Session 补 SETUP。
- **媒体**：PES IV 按 `pes[7]` 跳可选头；CBC 整前缀一次解；streamIV 持久；媒体 TCP 当前按 `$`+u16（待抓包复核）。
- **控制**：Open 载荷尾部 NUL；`wfd://ip:port?mirrorMode=1`；`0x006c` 三密钥各取 16 ASCII 不做 hex 解码。

---

## 4. 架构评价

### 4.1 做得好的地方（应保持）

1. **协议实现有真机锚点**：私有事实、真机证据、附件齐全，不是“猜出来的协议”。
2. **Rust 主线的分层已经具备雏形**：`miplay/{protocol,control,safety,wfd,rtsp,media}` + `lyra/*` + `audio.rs` 边界清晰，
   私有 AP2 与 classic 输出并列，后续抽 trait 成本可控。
3. **有界队列意识已建立**：PCM `mpsc(24)`、150ms 丢弃阈值、`interval` 替代 sleep（P7 修过一轮）。
4. **交付链路完整**：分层 Dockerfile、172MB 镜像、compose 单服务、WebUI 静态资源内嵌。
5. **测试有跨语言向量**：x25519/ed25519/AES-CBC/AES-CTR 与 Python 对等，是重构的安全网。

### 4.2 结构性问题（按架构维度）

| 维度 | 问题 | 证据（审计稿） | 后果 |
| --- | --- | --- | --- |
| 分层 | 协议层（control/rtsp/media）直接调用 `web::set_media_info` 与 `audio` 的全局音量；领域层无端口 | 审计 02 S1-3；`web.rs:80-109` | 无法单测、实例间串扰 |
| 并发 | 每实例多任务（发现/8899/WFD/RTSP/media/AP）无统一 JoinSet；部分失败路径不取消其余 | `wfd.rs:142-165`、`instance.rs:204-219` | 任务泄漏、端口占用、重连失败 |
| 生命周期 | 认证后无空闲超时/心跳/连接上限；实例下线不终止已建会话 | `tcp.rs:119-146`、`instance.rs:204-219` | 死链占资源，需重启容器 |
| 错误处理 | 协议异常零容忍（未知命令 stop）；缺少重同步/降级与错误分类 | `control.rs:197`、`rtsp.rs:171-183` | 一次异常即掉会话 |
| 状态 | 配置无单一事实源（auto 模式忽略 saved name/target；capture 重启丢）；devices.json 非原子写 | `main.rs:107-128`、`web.rs:786` | 行为不可预期、文件损坏风险 |
| 安全 | WebUI 无鉴权；`POST /api/artwork` SSRF；Lyra 密钥/明文进日志；KCP FFI unsafe | `web.rs:856-871`、`artwork.rs:299-332`、`lyra/protocol.rs:881-892`、`kcp.rs:52-80` | LAN 内任意人可改配置/读流；密钥泄露 |
| 诚实性 | WebUI 仍标 “ap2”；online/latency/bitrate/health 为假常量；`needLrc=1` 虚声明 | `web.rs:453-456,494,560,621-633` | 误导排障与后续决策 |
| 可观测 | 无真实指标/健康检查/SIGTERM 优雅退出；日志时间硬编码 UTC+8 | 审计 03 S1-3/S2 | 无法判断“到底通不通” |
| 构建 | 镜像不可复现（ffmpeg 浮动 URL 无 sha256、`.dockerignore` 未排 target）；无版本化/CI/回滚 | 审计 03 S2 | 换机重建可能不同结果 |
| 测试 | 缺协议回放/属性测试/前端测试；Python oracle 未纳入 CI | 审计 03 S2 | 重构缺回归保护 |

### 4.3 关键风险判断

- **最高风险不是功能缺失，而是“看起来能用”的假信号**：私有 AP2 能出声、WebUI 显示“健康”，
  会让人误以为对 Apple 设备也兼容。P8 必须先消除这一类“假信号”，否则后续投入方向会被误导。
- **次高风险是会话生命周期**：手机端一条异常命令即可让虚拟音箱“消失”，对家庭场景是致命体验。
- **重构风险中等**：代码量 1 万行左右、边界已成形、有真机工装，适合“行为不变重构”，但必须建立基线（P8-0）。

---

## 5. 问题清单与解决方案（合并四份审计）

> 合并规则：同一问题在 4 份审计中重复出现时取“证据最全 + 影响最大”的一条；编号 `S1/S2/S3` 对应严重度。
> 每条给出：现象 → 证据 → 影响 → 方案 → 难度。**P8/P9 只做 S1 + 高性价比 S2。**

### 5.1 S1（高：影响真机兼容/安全/可维护，必须处理）

| 编号 | 问题 | 证据 | 影响 | 方案（推荐） | 难度 |
| --- | --- | --- | --- | --- | --- |
| S1-01 | 私有 AP2 被当作标准 AP2 | `audio.rs:1`、`audio.rs:34-49`；审计 01 S1-1/04 G-01 | 对 Apple 设备不可用；误导决策 | 改名 `ap2-compat`；WebUI/文档/日志显式标注；D1 决策后再定标准化 | 低 |
| S1-02 | MiPlay 未知命令直接断连 | `control.rs:197`、`control.rs:446`；审计 04 G-02 | 固件升级即掉线 | 未知命令：记录 + 忽略（或按命令回空 ACK/0 标量）；0x0010 回 0/当前位置；0x002E 回拒绝；Open 前置放宽为“记录告警” | 低 |
| S1-03 | 控制语义未落到音频（Pause/Resume/Close） | `control.rs:188-193`；审计 04 G-03 | 暂停后仍播 ≤480ms；结束不释放 | `AudioPump` 增加 `Pause/Resume/Stop`；暂停停送帧+清队列；恢复重锚 ts；Close 收敛 | 中 |
| S1-04 | 手机音量进程级全局 | `audio.rs:52-66` `REQUESTED_VOLUME`；审计 04 G-05 | 多实例互相覆盖 | 音量入 `InstanceCtx`（watch），按实例广播 | 低 |
| S1-05 | classic 音量不随手机变化 | `audio.rs:595-650,1094`（固定 `-v 80`） | SHIELD 音量键无效 | 二选一：**D2a** 原生 Rust RAOP 发送端（P11）；**D2b** 文档标注不支持 + WebUI 提示 | 中高 |
| S1-06 | 认证后无空闲超时/心跳/连接上限 | `tcp.rs:119-146`；审计 02 S1-1 | 死链占实例/端口 | 每会话 `IdleTimeout`（15s/5s 分级）+ 心跳判活 + 每实例连接上限 | 低 |
| S1-07 | WFD 握手失败泄漏 RTSP/image 任务 | `wfd.rs:142-165`；审计 02 S1-2 | 任务泄漏、端口占用 | 用 `JoinSet`/`CancellationToken` 收敛；失败路径统一 abort + 资源回收 | 中 |
| S1-08 | 多实例共享进程级状态 | `web.rs:80-109,172-217`；`audio.rs:56-70`；审计 02 S1-3 | 串扰、无法单测 | 引入 `InstanceCtx` + 注册表（只读）；WebState 只做聚合视图 | 中 |
| S1-09 | 实例下线不终止已建会话/WFD；部分启动失败泄漏 Lyra/5355 | `instance.rs:150-164,204-219` | 停不干净、重启失败 | 每实例 `JoinSet` + `CancellationToken`；启动失败回滚已绑定 socket | 中 |
| S1-10 | WebUI 无鉴权 + artwork SSRF | `web.rs:856-871,661-677`；`artwork.rs:299-332` | 任意 LAN 用户改配置；SSRF 打内网 | 默认仅 LAN；可选 Bearer token；拒绝私网/回环目标 + 只允许 http/https + 尺寸上限 + 禁重定向 | 低 |
| S1-11 | 配置无单一事实源 | `main.rs:47,107-128`；`web.rs:786,808,843-845` | 行为不可预期、丢失 | 单一 `ConfigStore`（watch 广播）+ 原子写（tmp+rename）+ schema 版本 + 迁移；auto 模式读取 saved name/target | 中 |
| S1-12 | 假状态信号 | `web.rs:453,455-456,494,560,621-633` | 排障误导 | 删假常量；health = 端口绑定/最近一帧/会话活跃；metrics 真值；前端按 nullable 处理 | 低 |
| S1-13 | Lyra 密钥/明文进日志；跨 peer 盲试密钥 | `lyra/protocol.rs:881-892`、`server.rs:453-478`；审计 01 S1-3/4 | 密钥泄露；误匹配 | 引入 `Secret<T>`（Debug 打码、zeroize）；按 peer 会话缓存密钥；日志门控 | 中 |
| S1-14 | KCP FFI unsafe（`*mut`、unsafe Send、create 未判空） | `kcp.rs:52-96`；审计 01 S1-5 | OOM/误用→abort | 立即加判空/Drop/单任务持有；中期抽 `Transport` trait，评估纯 Rust KCP（**D7**） | 中 |
| S1-15 | 身份不持久化（id_hash 每进程随机） | `identity.rs`（审计 01 S2-1） | 手机端可能视为新设备/重复设备 | 落盘 `/data/identity.json`（device_id/uuid/id_hash），原子写，迁移兼容 | 低 |
| S1-16 | 媒体/协议异常零容忍且无重同步 | `control.rs:197`、`rtsp.rs:171-183`；审计 02 S2 | 一次异常即断 | 错误分类（可恢复/不可恢复）+ 可恢复走重同步；协议解析永不 panic；保留 4MiB/256KiB 上限 | 中 |

> 说明：S1-01 与 S1-02 是 P8 的第一优先级（低难度、真机收益最大）；S1-03/04/05 是 P9 的主体；
> S1-06..S1-16 为 P8 的第二批（可与 P9 并行但需控制写入范围）。

### 5.2 S2（中：标准符合性 / 需实测校准 / 资源与可维护性）

| 编号 | 问题 | 证据 | 方案 |
| --- | --- | --- | --- |
| S2-01 | AP2 progress 单位与报告不符（ms vs 90kHz RTP ts） | `audio.rs:386-394`；审计 04 G-06 | P9 用 PC 接收器 A/B 实测；按 RTP-Info/rtptime 基准换算 |
| S2-02 | 音量曲线待校准 | `audio.rs:482-490` | P9 实测 dB-感知曲线，写入配置常量并记录来源 |
| S2-03 | 媒体 TCP 分帧 24-bit vs u16 待复核 | `media.rs:43,60-72`；报告 04 §6.8 | P9 抓包复核；实现“首帧双格式探测”作为兼容 |
| S2-04 | Open 前置过严 | `control.rs:446` | 记录告警不拒绝（S1-02 一并） |
| S2-05 | 设备信息 14 字段 vs 报告 20 字段；SourceVersion 固定 | `control.rs:243-258,331-366` | 补字段、版本可配置、按机型矩阵回归 |
| S2-06 | `needLrc=1` 虚声明 | `control.rs:331-366` | 默认 0（`MIAIR_NEED_LRC` 开关） |
| S2-07 | TIME_OFFSET 未参与调度；40B 校时缺失 | `rtsp.rs:414-441`；审计 04 G-12 | 暂缓（D3）；先记录到 `GroupTimeline` 端口 |
| S2-08 | RTSP body 无上限、SETUP 端口硬编码、SETUP plist 与报告冲突 | 审计 01 S2 | 加长度上限、端口从响应取、plist 保持私有并注释 |
| S2-09 | devices.json 非原子写、GET 触发写盘、/data 硬编码 | 审计 02 S2 | 原子写 + 只读 GET + `data_dir` 配置 |
| S2-10 | ffmpeg 子进程生命周期/双丢帧策略 | 审计 02 S2 | 监督者（Supervisor）重启 + stderr 并发读（已有）+ 退出原因上报 |
| S2-11 | `auto://` 未被 `host_of()` 剥离 | `instance.rs:255-262` | 修正前缀剥离；单测覆盖 auto/ap2/classic 三态 |
| S2-12 | SSRF/封面抓取无 TLS、无白名单、无重定向策略 | `artwork.rs:299-332` | S1-10 一并；默认仅 data:/手动 URL |
| S2-13 | 无 SIGTERM 优雅退出；`/data` 无界增长 | 审计 03 S2 | 信号处理 + JoinSet 收敛；/data 配额/轮转 |
| S2-14 | 日志时间硬编码 UTC+8、可注入 | 审计 03 S2 | 用本地时区/结构化日志，参数化换行 |
| S2-15 | SSE 与轮询双通道无背压 | 审计 03 S2 | 单一事件总线 + 有界队列 + 慢消费者丢弃策略 |
| S2-16 | 前端生产依赖 mock、三数据源 | 审计 03 S2 | 统一 API 客户端；mock 仅 dev |

### 5.3 S3（低：可选增强，视产品定位）

- 多设备同步（TIME_OFFSET/40B/组广播/63 台）：**D3** 决策后立项；当前每实例独立出声，需在文档明确“单设备”。
- 歌词（无通道，D）：保持不做；`needLrc=0`。
- 按键回传（无证据，D）：不做，文档注明。
- 封面增强（在线匹配）：用户已明确不做；保持占位图 + 手动 URL。
- AP2 buffered(103)/PTP/SETPEERS：随 D1。
- 方向 B：随 D4。

---

## 6. 目标架构

### 6.1 设计原则

1. **Rust-first**：协议、状态机、定时、队列全部 Rust；C/C++ 仅保留在“编解码（ffmpeg）”与“必要时 KCP”两处，
   并通过窄接口封装。
2. **端口与适配器**：领域层不依赖 tokio/axum/web；协议层通过 trait 与外部交互（可单测、可回放）。
3. **实例隔离**：一个虚拟设备 = 一个 `InstanceActor`，持有自己的 socket、会话、播放器、日志标签；
   进程级只有只读注册表 + 配置 + 事件总线。
4. **诚实降级**：能力探测（classic/私有 AP2）如实上报；UI 显示真实健康；失败可解释（错误码 + 原因）。
5. **背压与取消**：所有跨任务边界用有界 channel + `CancellationToken`；禁止无界堆积。
6. **私有事实显式化**：每条真机逆向常量/顺序都有注释来源与测试断言，重构不得“顺手清理”。
7. **可回退**：每个阶段可回滚到上一镜像；配置 schema 向后兼容。

### 6.2 目标分层与 crate 布局（建议工作区，兼容 rust 1.83）

```
miaird/
├── crates/
│   ├── domain/          # 纯逻辑：身份/设备/时间线/事件/端口 trait，无 IO
│   ├── protocols/       # miplay(8899/safety/wfd/rtsp/media) + lyra(kcp) + airplay(classic/ap2-compat)
│   ├── daemon/          # InstanceActor、Supervisor、ConfigStore、发现编排、main
│   └── web/             # axum 路由/SSE（只读聚合 + 控制下发）
├── tests/               # 集成/回放/真机门禁脚本
└── vendor/              # 现有 + 经决策新增的 vendored crates
```

> **是否拆 workspace** 本身也是决策点：拆分收益是编译隔离与依赖边界，成本是服务器 1.83 + vendored 配置的适配。
> 若不拆，至少用模块边界 + `pub(crate)` 约束实现同样的隔离。**建议先模块化，P10 再评估拆 crate。**

### 6.3 运行时模型（目标）

```
Supervisor (tokio::main)
├── ConfigStore (watch, 原子持久化)
├── DiscoveryService (mDNS/5355/名称反查) ──events──▶ Registry
├── WebServer (axum, 只读聚合 + 控制命令)
└── InstanceActor × N (每虚拟 IP 一个)
    ├── sockets: 8899 listener / lyra(kcp) / 5355 responder
    ├── SessionTask × M (ControlSession, WfdSession, MediaSession)
    ├── AudioPump (有界 ring, 时钟/时间线, Pause/Resume/Close)
    └── OutputSink (trait): ClassicRaopSink | Ap2CompatSink | PcmFileSink
         └── 每个 sink 独立 JoinSet，失败上报 Supervisor 并按策略重启
```

关键机制：
- **取消**：`InstanceCtx { cancel: CancellationToken, joins: JoinSet }`；实例停止 = cancel → 等待 → 汇总。
- **错误**：`enum MiaiError { ProtocolRecoverable, ProtocolFatal, Io, Unsupported }`；可恢复错误只记录并重同步。
- **背压**：媒体 → 解码 → 播放器全部有界；播放器落后阈值（当前 150ms）按 sink 能力可配置。
- **时钟**：`MediaClock`（90kHz RTP ts / AU 索引 / TIME_OFFSET）作为单个真值源，供进度、同步、日志使用。
- **隐私**：所有密钥类型 `Secret<T>`（Debug 打码、zeroize）；日志默认不含密钥/明文载荷。

### 6.4 关键端口（trait 草案）

```rust
pub trait OutputSink: Send {                 // classic / ap2-compat / 调试
    fn start(&mut self, cfg: SinkCfg) -> Result<()>;
    fn write(&mut self, pcm: &[i16], ts: MediaTime) -> Result<()>;
    fn set_volume(&mut self, db: f32) -> Result<()>;   // S1-05 的能力位如实上报
    fn pause(&mut self) -> Result<()>;
    fn resume(&mut self) -> Result<()>;
    fn flush(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn capabilities(&self) -> SinkCaps;       // volume/progress/pause/metadata…
}

pub trait MediaSource { /* 8899 + WFD 生命周期事件流 */ }
pub trait Discovery { /* 设备上下线事件 */ }
pub trait ConfigStore { /* get/watch/update，单一事实源 */ }
pub trait EventBus { /* WebUI/日志/指标订阅，有界 */ }
```

### 6.5 数据流（目标）

```
8899 Session ──commands──▶ ControlState ──events──▶ InstanceActor
                                   │                     │
WFD/RTSP/Media ──PES/PCM──▶ AudioPump(MediaClock) ──▶ OutputSink ──▶ AirPlay 设备
                                   │
                                   └──metadata/progress/volume──▶ EventBus ──▶ WebUI/指标
```

### 6.6 与现状的映射（迁移路径）

| 现状 | 目标 | 迁移方式 |
| --- | --- | --- |
| `audio.rs` 单文件 1233 行 | `protocols/airplay/{classic,ap2_compat}` + `AudioPump` | 先抽 sink trait（P8 末/P9 初），行为不变 |
| 全局 `REQUESTED_VOLUME` | `InstanceActor.volume` watch | P8 第 2 批 |
| `web.rs` 全局 AppState | `web` 只读聚合 + `EventBus` | P10 |
| `instance.rs` Manager | `Supervisor` + `InstanceCtx` | P10 |
| `miplay/*` 命令分派 | `ControlState` 状态机（可回放测试） | P10 |
| `lyra/kcp.rs` FFI | `Transport` trait（先 C 加固，后可选纯 Rust） | P8 加固；D7 决定替换 |

---

## 7. 关键技术方案

### 7.1 AP2 路线（【决策 D1】）

| 路线 | 内容 | 成本 | 风险 | 适用 |
| --- | --- | --- | --- | --- |
| A. 冻结私有兼容 | 改名 `ap2-compat`、文档/UI 标注、仅对已验证接收端承诺 | 低（1–2 天） | 对 Apple 设备不可用 | 当前阶段推荐 |
| B. 标准 audio-only AP2 | HAP pair-setup(SRP-6a)+pair-verify、加密 RTSP、ALAC/ChaCha20、/info、event 通道、SETPEERS | 高（3–6 周） | FairPlay 无开源（报告 X7）→ Apple 硬件仍可能不可用 | 若有“非 Apple 的严格 AP2 接收端”需求 |
| C. 放弃 AP2 通道 | 只保留 classic | 低 | 少一条输出路径 | 若 classic 覆盖所有目标设备 |

**推荐 A**：先把“诚实性”修好（UI/文档/日志），把资源投入到 classic 与 MiPlay 健壮性；
是否升 B 由目标接收端清单决定（D1 附问题：目标设备里有没有“只支持 AP2、不支持 classic”的？）。

### 7.2 classic RAOP：`raop_play` → 原生 Rust 发送端（【决策 D2】）

现状：`raop_play` 子进程负责 ALAC/AES/RTSP/sync，桥通过 cliraop 控制文件传元数据；**音量固定、无暂停/FLUSH、OpenSSL 版本敏感**。

| 方案 | 内容 | 优点 | 缺点 |
| --- | --- | --- | --- |
| D2a 原生 Rust 发送端 | Rust 实现 RTSP/SDP/AES-CBC/RSA-OAEP/sync/进度/音量；ALAC 编码用 ffmpeg | 音量/暂停/FLUSH/进度可控；去掉 libraop/OpenSSL 耦合 | 工作量中高（3–4 周），需真机回归 |
| D2b 保留子进程 + 明确限制 | 文档/UI 标注 classic 音量不支持；尝试 libraop 运行时音量接口（若无则维持） | 成本低 | 体验缺口长期存在 |

**推荐**：P9 先做 D2b 的“诚实标注 + 探测 libraop 是否有可用接口”；若用户要求 classic 完整控制，P11 做 D2a
（并顺带获得 DACP 反向遥控、进度、FLUSH 的能力位）。

### 7.3 Lyra/KCP 加固（P8，D7 决定是否替换）

- 立即：`ikcp_create` 判空；`KcpSession` 单任务持有（去掉跨线程 `*mut` 共享）；`Drop` 释放；`conv` 不直接用 magic；
  tick 用 `Instant` 单调钟而非墙钟；限制窗口/MTU 合法性；对输入长度做上限。
- 中期：`Transport` trait + 纯 Rust KCP（如可 vendoring 的 MIT 实现）作为 **D7** 选项；替换前用回放测试对齐行为。
- 隐私：Lyra 密钥/明文只进 `Secret<T>` 与调试门控，不进默认日志（S1-13）。

### 7.4 媒体管线与播放器（P8/P9）

- 保留 `$`+u16 分帧（真机可用），但**新增首帧自动探测**：若 24-bit 长度前缀出现则切换（S2-03）。
- PES/PCR/TS 解析：当前硬编码音频 PID 0x1100，PSI 交给 ffmpeg；迁移中保留该策略，但补“PSI 变化时重建 ffmpeg”的钩子。
- `AudioPump`：预分配 ring（避免每帧 `Vec` 分配）、`MediaClock` 单一真值、暂停/恢复/停止语义、落后阈值可配置。
- 解码：ffmpeg 子进程保留（C 生态最稳）；用 `Supervisor` 管理生命周期；输出 PCM 有界；WAV dump 仅调试开关。
- 进度：待 S2-01 实测后统一到 `MediaClock`。

### 7.5 身份、发现与配置（P8）

- `identity.json`：`device_id`、`uuid`、`id_hash`、`appsData` 版本；原子写；首次迁移从旧逻辑生成并固化。
- 发现：`DiscoveryService` 统一 mDNS/5355/名称反查；每实例绑定明确网卡；5355 双 socket 保持；
  名称解析增加缓存 + 超时（当前 1500ms 窗口）。
- 配置：`config.toml`（用户可读）+ `/data/state.json`（运行态）+ env 覆盖；schema 版本；WebUI 只改一个入口；
  `auto` 模式读取并遵循 saved name/target（修 S1-11）。
- 回退：配置写坏有 `config.toml.bak`；启动校验失败进安全模式（仅 WebUI + 日志）。

### 7.6 安全（P8）

- WebUI：默认仅 LAN；可选 Bearer token；写操作二次确认；`/api/artwork` 只接受 data:/手动 URL（或白名单域），
  禁止私网/回环、禁重定向、限尺寸（S1-10/S2-12）。
- 日志：密钥/明文载荷打码；`MIAIR_DEBUG_PAYLOAD=1` 才输出；日志文件权限 600。
- 文件：/data 权限收紧；抓包 WAV 默认关闭。
- FFI：KCP 判空/Drop（S1-14）。

### 7.7 可观测性与运维（P8/P10）

- 指标（Prometheus text 或 JSON）：`sessions_active`、`miplay_auth_total{result}`、`media_frames_total`、
  `pcm_underruns`、`ap2_compat_frames`、`classic_child_restarts`、`instance_restarts`。
- 健康：`/api/health` = 进程 + 端口 + 最近一帧时间（真实值，删假常量）。
- 日志：结构化（JSON 可选）、本地时区、请求/会话 id。
- 运维：SIGTERM 优雅退出；/data 配额与轮转；compose 加 healthcheck/limits；非 root 运行。

### 7.8 构建与交付（P8）

- 可复现：ffmpeg URL + SHA-256 固定；`Cargo.lock` 提交；`.dockerignore` 排 `target/`；构建参数化；
  镜像 label（version/commit/date）；`--network host` 保持。
- 回滚：镜像 tag 保留上一版；compose 固定 tag；配置 schema 兼容；回滚脚本 `scripts/rollback.sh`（新增）。
- CI（离线可行）：本地 `make ci` = `cargo fmt --check` + `clippy -D warnings` + `cargo test` + `web build` + `docker build`；
  可选 GitHub Actions（若允许外网）。
- 版本：`0.3.x` 补丁/`0.4.0` 重构；每阶段变更日志。

### 7.9 测试策略（贯穿）

| 层级 | 内容 | 工具 |
| --- | --- | --- |
| 单元 | OPack/SafetyData/帧格式/crypto 向量/时间线 | `cargo test` |
| 回放 | 用 `.handoff/attachments/real-frame-facts.md` 与抓包构造 fake MiPlay peer | 新增 `tests/replay` |
| 属性 | 分帧/OPack/长度边界 | `proptest`（需 **D7** vendoring）或手写随机化 |
| 集成 | 实例生命周期/多实例隔离/配置热更新 | tokio 测试 |
| 前端 | 关键页 smoke | Vitest（可选） |
| 真机门禁 | 手机妙播 → 虚拟设备 → classic/私有AP2 出声 + 元数据 + WebUI | 现有脚本 + SHIELD/PC |
| 对等 | Python 0.2.0 作为 oracle（PCM 帧、元数据字段） | `miaird/tests/python_parity` 扩展 |

### 7.10 依赖与许可证（D7）

- 允许新增（需 vendoring + 1.83 兼容）：`tokio-util`（CancellationToken）、`chacha20poly1305`（若做标准 AP2）、
  `proptest`（测试）、可选 `srp`/`plist`（若 D1 选 B）。
- 不引入 GPL 代码（PlayFair 等）；libraop/ffmpeg 的 LGPL/MIT 边界保持现状（动态链接/子进程）。
- 依赖升级与 rust 1.83 的兼容性是硬约束（D6 决定是否升级服务器工具链）。

---

## 8. 阶段计划（P8–P14，全部待审核）

> 每阶段：目标 → 主要改动 → 验收（自动化 + 真机门禁）→ 回滚 → 风险。**任何阶段不得跳过真机门禁。**
> 预估为“单人或小团队、含调试”的粗估，不含等待用户操作的时间（如重启 AirCast）。

### P8-0 建立可回退基线（0.5 天，前置）

- 内容：确认非 git 现实；生成 `snapshot/`（tar + sha256 manifest + 当前镜像 ID + compose 备份）；记录真机现状。
- **【决策】** 是否允许初始化本地 git 仓库（HANDOFF 明确禁用 git 命令，需用户授权）；若不授权，则用快照 + 差异归档。
- 验收：能从快照恢复源码与镜像 tag；回滚演练通过。

### P8 稳定性与安全加固（约 1–1.5 周）

- 范围：S1-02、S1-06、S1-07、S1-09、S1-10、S1-12、S1-13、S1-14、S1-15、S2-11、S2-13；
  以及 S1-01 的“诚实标注”（改名/文案，不含标准化）。
- 真机门禁：手机妙播选中 → 蓝勾 → 出声；注入未知命令/0x0010 不掉线；静默连接 15s 回收；
  WebUI 显示真实健康；重启容器会话自愈。
- 回滚：镜像 tag 回退；无配置 schema 变更（或带迁移）。
- 风险：改协议容错可能引入“假成功”→ 用回放测试 + 日志字段区分。

### P9 控制语义与实测校准（约 1 周）

- 范围：S1-03、S1-04、S1-05（D2b 部分）、S2-01、S2-02、S2-03、S2-04、S2-05、S2-06。
- 真机门禁：暂停立即静音/恢复不破音；Close 释放；SHIELD/PC 音量、进度、封面行为记录；
  抓包复核媒体分帧。
- 产出：`docs/plan/calibration.md`（实测表：progress 单位、音量曲线、分帧格式）。
- 风险：PC 接收器与 SHIELD 行为差异 → 记录“目标设备矩阵”，不做全局假设。

### P10 结构重构（行为不变，约 2–3 周）

- 范围：§6 目标架构（InstanceCtx/Supervisor/端口/ConfigStore/EventBus/AudioPump/OutputSink），
  拆 `audio.rs`、`web.rs`、`instance.rs`；补回放/集成测试。
- 验收：全部旧测试 + 新回放测试通过；真机行为与 P9 完全一致（逐项对照）；
  代码指标（函数复杂度/文件行数/unsafe 数量）记录在变更说明。
- 回滚：功能开关 `MIAIR_LEGACY_RUNTIME=1` 回旧路径一个版本；镜像回退。
- 风险：重构引入行为差异 → 用“角色对等测试 + 真机门禁 + 金丝雀实例（单虚拟 IP）”。

### P11 classic 原生发送端（D2a 才启动，约 3–4 周）

- 内容：Rust RTSP/SDP/AES-CBC/RSA-OAEP/sync/进度/音量/FLUSH；ALAC 用 ffmpeg 编码；
  可选 DACP 反向遥控。替换 `raop_play`，保留子进程实现作为 fallback 开关一个版本。
- 验收：SHIELD（AirCast）出声/音量/暂停/进度/封面；shairport-sync 3.3.8 对照；无 OpenSSL 依赖。
- 风险：ALAC 编码质量/延迟；AirCast 兼容性；→ 金丝雀 + 保留旧路径。

### P12 AP2 决策执行（D1 结果，0.5–6 周）

- 若 A：改名/文案/能力位/文档回写（含删除 “AP2” 误导项），1–2 天。
- 若 B：按报告 02 §5–§7 实现标准 audio-only（含 HAP、加密 RTSP、ALAC/AEAD、/info、event、SETPEERS），
  验收对象=“非 Apple 的严格 AP2 接收端”（需先确认存在）。
- 若 C：下线私有 AP2 通道，classic only。

### P13 多设备同步（D3 才启动，约 2–3 周）

- 内容：`GroupTimeline`（TIME_OFFSET 调度）、40B 校时（发送端 UDP 服务器 36524）、组广播 Pause/Resume、
  63 台上限与动态加入；多实例扇出协调。
- 验收：2–3 台设备同时播放，主观同步 + 客观时间戳误差记录。
- 风险：逆向未闭合（报告 04 §8/§9）；需真机多台。

### P14 方向 B 预研（D4 才启动，约 1 周，研究性质）

- 内容：fresh-session 抓包确定 post-auth 首命令（报告 05 G1）；不承诺实现。
- 验收：产出抓包分析；若阻塞依然，明确关闭该方向并回写报告。

### 阶段总览

| 阶段 | 主题 | 依赖 | 真机门禁 | 回滚 |
| --- | --- | --- | --- | --- |
| P8-0 | 基线/快照 | 用户授权（git 或快照） | 恢复演练 | 快照 |
| P8 | 稳定/安全/诚实 | P8-0 | 掉线/回收/健康 | 镜像 tag |
| P9 | 控制语义/校准 | P8 | 暂停/音量/进度/分帧 | 镜像 tag |
| P10 | 结构重构 | P9 | 行为对等 | 旧路径开关 |
| P11 | classic 原生发送端 | D2a | SHIELD 全项 | 子进程 fallback |
| P12 | AP2 决策 | D1 | 目标接收端矩阵 | 文档/开关 |
| P13 | 多设备同步 | D3 | 2–3 台同步 | 单设备模式 |
| P14 | 方向 B 预研 | D4 | 抓包评审 | 不涉及 |

---

## 9. 测试与验收矩阵（全阶段通用）

| 场景 | 工具/方法 | 通过标准 |
| --- | --- | --- |
| 手机妙播发现/连接 | 真机 + `scripts` 日志 | 蓝勾不转圈；8899/Safety 成功；30s 内出声 |
| classic 输出 | SHIELD AirCast（需先重启插件） | 出声、无爆音、歌名/封面/进度（按能力） |
| 私有 AP2 输出 | PC Airplay2OnWindows | PairVerified、非静音帧、元数据 |
| 暂停/恢复/关闭 | 手机操作 + 日志 + 抓包 | 立即停/恢复不破音/资源释放 |
| 未知命令/异常注入 | 回放测试 + 注入工具 | 会话不断、日志有记录 |
| 多实例 | 2 个虚拟 IP + 2 台手机 | 互不干扰（音量/会话/元数据） |
| WebUI | 浏览器 + curl | 真实健康/指标/无 SSRF |
| 构建/回滚 | 服务器重建 + rollback 脚本 | 可复现、可回滚 |
| 单测/回放 | `cargo test` | 全绿；新增用例覆盖本次改动 |

> 真机门禁的执行前提：用户重启 HAOS AirCast 插件（SHIELD 旧 IP 缓存）后才能验收 SHIELD 显示项；
> 在此之前 P8 的“出声/稳定性”可在 PC 接收器与手机侧先行验证，但要标注“SHIELD 待验”。

---

## 10. 风险与回退

| 风险 | 概率 | 影响 | 缓解 |
| --- | --- | --- | --- |
| 重构引入协议回归（能连不出声） | 中 | 高 | 回放测试 + 私有事实清单逐条断言 + 金丝雀实例 |
| 未知命令容错被误当“成功” | 中 | 中 | 区分 ack 语义；日志/metrics 记录 ignored；真机回归 |
| 私有 AP2 改标后用户预期落差 | 中 | 中 | 提前在 WebUI/文档说明；D1 决策后再动 |
| classic 音量方案不可行 | 中 | 中 | D2b 保底：明确不支持；P11 可另立项 |
| 服务器 rust 1.83 限制新依赖 | 高 | 中 | D6/D7 预设：vendoring + 兼容性验证；必要时升级工具链 |
| 真机环境变化（IP/固件） | 高 | 低 | 每次验收记录 IP/固件；配置化 |
| 非 git 导致误改无法回退 | 中 | 高 | P8-0 快照 + 每阶段归档；用户授权后可 init git |
| WebUI 暴露被滥用 | 低 | 中 | S1-10 加固；默认仅 LAN |

回退策略：镜像 tag 回退 + 配置向后兼容 + 功能开关（`MIAIR_LEGACY_RUNTIME`、`MIAIR_AP2_COMPAT`、`MIAIR_NEED_LRC`）。

---

## 11. 待用户决策（审核清单）

> 请逐条给出 A/B/C 或“同意/不同意/延后”。未确认项不会进入实施。

- **D1 AP2 定位**：A 冻结为 `ap2-compat` 并标注（推荐）｜B 标准化 audio-only｜C 下线。
  若选 B，请给出“只支持 AP2、不支持 classic”的目标设备清单（否则性价比极低，且 FairPlay 路径不可行）。
- **D2 classic 音量**：A 立项原生 Rust RAOP 发送端（P11）｜B 明确不支持并在 UI 提示（推荐先 B，再视需要 A）。
- **D3 多设备/多房间同步**是否在近期产品范围？（是→P13 立项；否→文档明确“单设备”，不视为缺口）
- **D4 方向 B**（AirPlay 手机→小米音箱）是否启动预研？（需 fresh-session 抓包授权与真机时间窗）
- **D5 WebUI 暴露范围**：仅 LAN（推荐）｜加 Bearer token｜允许公网（不建议）。
- **D6 工具链**：保持服务器 rust 1.83｜升级到 ≥1.90（可启用 edition2024/clap 等，但需重建镜像与回归）。
- **D7 依赖策略**：允许为 `tokio-util`/`chacha20poly1305`/`proptest` 等做 vendoring（推荐，按需最小集）｜零新增依赖。
- **D8 编解码路径**：保留 ffmpeg 子进程（推荐）｜链接 libav*（性能更好但依赖复杂）。
- **D9 Python 去留**：P10 完成后删除 `src/miair_play/`｜长期保留为 oracle。
- **D10 版本与验收节奏**：是否接受“每阶段一个镜像 tag + 真机门禁记录”的节奏（推荐），以及 SHIELD 验收的时间窗。

---

## 12. 附录

### A. 审计稿索引（本轮只读产出，未改代码）

| 文件 | 行数 | 主题 | S1/S2/S3 |
| --- | --- | --- | --- |
| `docs/plan/drafts/01-audit-crypto-wire.md` | 143 | AP2/加密/密钥/KCP FFI | 5/13/7 |
| `docs/plan/drafts/02-audit-miplay-pipeline.md` | 153 | MiPlay 控制/媒体/实例生命周期 | 5/9/8 |
| `docs/plan/drafts/03-audit-platform-ops-web.md` | 152 | 平台/运维/Web/构建/测试 | 3/10/7 |
| `docs/plan/drafts/04-gap-vs-research.md` | 164 | 实现 vs 调研覆盖矩阵/差距/冲突 | 15 条差距 |

### B. 调研报告章节映射（重构时参考）

| 主题 | 报告章节 |
| --- | --- |
| AP1/classic 协议与发送端最小路线 | `docs/02-airplay-protocol.md` §5–§8、§11–§12 |
| AP2 配对/加密/RTSP/RTP | `docs/02-airplay-protocol.md` §5–§7、§9 |
| MiPlay 发现/8899/命令表/认证/媒体/元数据/多设备 | `docs/04-miplay-protocol.md` §2–§8 |
| MiPlay 实现对比与 HyperOS 差异 | `docs/03-miplay-implementations.md` |
| 桥接映射与缺口/延迟/路线 | `docs/05-bridge-and-gaps.md` |
| 来源/许可证/失败记录 | `docs/06-sources.md` |

### C. 真机证据索引（`.handoff/attachments/`）

auto-bridge-mapping、classic-raop-metadata-forwarding/retest、latency-webui-fix、p2-control-handshake、
p2-open-mirrorkey、p3-p4-e2e、p4-p6-rust-webui、p7-build-metadata、p7-dual-instance-volume、phone-log-sample、
real-frame-facts、rust-p1-build-state、zcode-handoff-round6。

### D. 术语

MiPlay/妙播、Lyra（小米新控制面）、KCP、WFD（Wi-Fi Display 反向）、RAOP/classic（AirPlay 1）、
HAP（HomeKit Accessory Protocol 配对）、FairPlay（苹果音频解密）、PES/TS/RTP、`ap2-compat`（本项目私有兼容通道）。

### E. 只读复核命令（仅供实施/审核者复现，本文未执行）

```bash
# 本机（不启动服务）
cd E:/Project/miair_play
cargo test --manifest-path miaird/Cargo.toml
cargo clippy --manifest-path miaird/Cargo.toml -- -D warnings
# 服务器（需 SSH 到 iStoreOS；只读）
ssh <deploy-host> 'docker ps --filter name=miaird; docker logs --tail 100 miaird'
```

---

## 13. 审核后的启动流程（建议）

1. 用户对 §11 的 D1–D10 给出结论（可只回“同意推荐/不同意/延后”）。
2. 我按 P8-0 生成基线快照（或经授权 init git），并把本文件升级为 `v1.0-approved`。
3. 按 P8 → P9 → P10 顺序执行，每阶段结束提交：变更说明、真机门禁记录、回滚验证。
4. 未被批准的 P11–P14 保持“待决策”，不进入实施。
