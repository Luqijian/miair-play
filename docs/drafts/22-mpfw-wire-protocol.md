# MiPlay 协议事实手册（MiPlayForWindows 逆向资料汇编）

> **文档定位**：本手册只整理 `.research/mpfw`（SUlTlUS/MiPlayForWindows 的 sparse clone，单提交 `9182c5f`）
> 中 39 篇中文研究文档与 `src/DLNACast.Core/MiPlay/` 184 个 C# 证据类已经给出的事实，**不新增推测**、
> **不联网**、**不重放抓包**。所有数值、字节布局、端口、密钥派生公式均按原文照录。
>
> **证据分级**
>
> | 标记 | 含义 |
> | --- | --- |
> | A | 代码或固件反汇编直接证实（native 反汇编地址、DEX 偏移、C# 常量/编解码器逐行可查） |
> | B | 多次独立观测证实（两台以上设备、多个独立抓包/两套 APK 版本一致） |
> | C | 单次观测或推断（一次实验、单条注释、离线合成向量、尚未复现的结论） |
>
> **引用格式**：`相对路径:行号`，路径相对仓库根目录；行号取所引文档/代码中承载该事实的最小范围。
> 无法给出精确行号时给出所在文档的段落范围，并在文中注明“未验证”的部分。
>
> **资料时间线**：`docs/miplay-research.md` 更新至 2026-07-21；`docs/miplay-windows-audio-source-transmitter.md`
> 与 `docs/miplay-real-legacy-source-fresh-session.md` 覆盖 2026-08-07 的真机抓包；本手册忠实记录这些
> 文档之间的**结论演进**（例如“S12 固件 2.1.x”假设已被推翻），不合并矛盾。

---

## 0. 阅读指南与证据基线

| 项 | 数值/内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 研究仓库 | `.research/mpfw`（SUlTlUS/MiPlayForWindows sparse clone） | `.research/mpfw` 提交 `9182c5f` | A |
| 研究文档 | 39 篇 Markdown；核心为 `docs/miplay-research.md`（86,883 字节，678 行） | `.research/mpfw/docs` | A |
| C# 证据类 | 184 个 `.cs`，位于 `src/DLNACast.Core/MiPlay/` | `.research/mpfw/src` | A |
| 目标机（接收端） | LX06 小爱音箱，用户确认固件 **1.94.13**；另有两台 S12 证据机（`192.168.10.4` / `192.168.10.7` 旧标签，见 §10） | `docs/miplay-research.md:16-20` | B |
| 目标机（发送端） | Xiaomi 13 Pro / HyperOS OS3.0.313.0（root，`com.milink.service` 多个版本） | `docs/miplay-root-phone-capture-evidence.md:3-17` | A |
| 控制端口 | TCP **8899**（旧式 `$` 帧 + SafetyData V1 容器） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:84` | A |
| 媒体端口 | 发送端动态媒体端口；代码默认 **7236**，实测使用过 **7274** | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:85`；`docs/miplay-windows-audio-source-transmitter.md:174` | A/B |
| 关键更正 1 | `appsData` 中 app5 首两字节 `0x0483`=1155 **不是**可连端口（1155/TCP、33540/TCP 均不可用，8899/TCP 可连） | `docs/miplay-research.md:18` | B |
| 关键更正 2 | 8899 首帧 `0x0028` 是旧式挑战，**不等同**现代 `0x1402` SafetyAuth | `docs/miplay-research.md:19` | B |
| 关键更正 3 | `0x0037` 返回的 `2.1.5091615\0` / `2.1.4052010\0` 只是控制会话版本帧，**不是** LX06 固件版本 | `docs/miplay-research.md:20` | B |

**缩写**：BE = 大端；LE = 小端；AU = Audio Unit；TS = MPEG-TS；PCR = Program Clock Reference；
CRC = 循环冗余校验；Safety 前缀统一指 `0x1400–0x1403` 安全握手族。

---

## 1. 发现、广播与设备身份

### 1.1 mDNS 服务名与 PTR 查询

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| MiPlay 发现服务名 | `_mi-connect._udp.local` | `src/DLNACast.Core/MiPlay/MiPlayMdnsQuery.cs:8` | A |
| Lyra 发现服务名 | `_lyra-mdns._udp.local` | `src/DLNACast.Core/MiPlay/MiPlayMdnsQuery.cs:9` | A |
| 查询类型 | PTR，QDCOUNT=1，type=12，class=`0x8001`（QU+IN） | `src/DLNACast.Core/MiPlay/MiPlayMdnsQuery.cs:11-25` | A |
| 组播地址 | `224.0.0.251:5353` | `src/DLNACast.Core/MiPlay/MiPlayMdnsDiscovery.cs:12` | A |
| 设备侧额外服务名 | `_miplay_audio._tcp.local.`（mpas 字符串，file offset `0x12d058` / VA `0x13d058`） | `docs/miplay-lx06-mpas-receiver-evidence.md:53-172` | A |
| 8899 端口注册 | mpas 两条路径把端口立即数 `0x22c3`（=8899）写入 mDNS 注册：`0x58d1c movw r2,#0x22c3` 与 `0x74a44 movw r2,#0x22c3` | `docs/miplay-lx06-mpas-receiver-evidence.md:53-172` | A |

### 1.2 mDNS TXT 记录键值

| TXT 键 | 含义/取值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| `version` | 版本字符串 | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:47` | A |
| `apps` | 支持的应用编号列表，实测 `[5]` 与 `5` 两种写法 | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:48,82-106`；`docs/miplay-research.md:24-36` | A/B |
| `flags` | base64 字符串 | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:51` | A |
| `idHash` | base64 字符串 | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:52` | A |
| `dev` | 设备名 | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:53` | A |
| `sec` | 安全模式：`0=None`、`1=Communication`、`2=Transport`、`3=CommunicationAndTransport`；实测 S12 `sec=2` | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:5-11,54-57`；`docs/miplay-research.md:24-36` | A/B |
| `appsData` | 多应用二进制容器（见 §1.3） | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:59` | A |
| MiPlay app 编号 | `MiPlayAudioApplicationId = 5` | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:29` | A |
| MiPlay audio 服务 URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:30-31`；`docs/miplay-research.md:600-618` | A |

> 注意：`apps=[5]` 中的 **5 是应用编号，不是端口**；早期曾把 appsData 里的 1155 当端口，已被两台设备否定
> （`docs/miplay-research.md:18`，B）。

### 1.3 appsData 容器结构与 app5/appData

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 容器头部 | 第 0–6 位分别表示 app slot 是否有数据，bit7 表示“头是否继续”，后续每个出现 slot 跟 1 字节长度 + payload | `src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs:4-6` | A |
| 头长度累计 | 按 `0x80` 继续位累加，直到最高位为 0 | `src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs:37-45` | A |
| slot 消费 | 未知识别的 slot 数据也必须消费，避免错位 | `src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs:81-105` | A |
| appData 首 2 字节 | 大端命令端口（`controlPort = BE16`） | `src/DLNACast.Core/MiPlay/MiPlayLegacyAppData.cs:19` | A |
| appData 第 25 字节 | `data[24]` 为 Lyra 能力标志（`==1` 表示支持） | `src/DLNACast.Core/MiPlay/MiPlayLegacyAppData.cs:10-21` | A |
| appData JSON 后缀 | 从容器 payload 中找 `{` 起点，解析 JSON；`binaryPrefix` 保留 | `src/DLNACast.Core/MiPlay/MiPlayMicoAppData.cs:36-57` | A |
| 设备标识 | JSON 中 `root.mico.device_id` | `src/DLNACast.Core/MiPlay/MiPlayMicoAppData.cs:45-49` | A |

### 1.4 设备标识 `mico.device_id` 与 SSDP/UPnP UDN

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 关系 | `mico.device_id` 与同机 SSDP/UPnP UDN 一致（仅设备归属标识） | `docs/miplay-research.md:24-36` | B |
| 实例 1 | `小爱音箱-6333` → `db1ea062-7563-4604-8349-dac605303a5e` | `docs/miplay-research.md:24-36` | B |
| 实例 2 | `小爱音箱-7503` → `759c0613-5052-4a81-a189-ca76d3432438` | `docs/miplay-research.md:24-36` | B |
| 用途边界 | 只能作设备归属/发现匹配，**不能派生任何密钥** | `docs/miplay-research.md:24-36` | B |

### 1.5 CoAP over UDP 56666 与 `/32` protobuf 邮箱

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 端口 | `DefaultPort = 56_666`（UDP） | `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs:50` | A |
| 邮箱路径 | `/32` | `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs:51` | A |
| 消息形态 | `MiPlayCoapMessage(Type,TargetId,Value,Ip,Port,IdHash)` | `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs:10-16` | A |
| TargetId 拆位 | `ApplicationId = TargetId >> 16`，`AttributeId = TargetId & 0xffff`，`TargetId=(appId<<16)|attrId` | `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs:18-34` | A |
| protobuf 顶层 | `messages` / `responses` 字段编号 1，length-delimited | `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs:56-120` | A |
| 实测 | S12 经 `_mi-connect._udp.local` 被动发现，CoAP 端点 `/32` 负载为 protobuf | `docs/miplay-research.md:24-36` | B |

### 1.6 SSDP/DLNA 协同（非 MiPlay 控制通道）

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| DLNA 守护进程 | LX06 rootfs `etc/init.d/dlnainit` 启动 `/usr/bin/dlna`，由 `/data/etc/dlnaswitch.cfg` 门控 | `docs/miplay-s12-firmware-static-evidence.md:1-90` | A（固件静态） |
| DLNA 协议面 | `dlna` 含 `QPlayAuth`、`SetAVTransportURI` 等标准 DLNA 动作 | `docs/miplay-lx06-firmware-receiver-stack.md:1-170` | A（固件静态） |
| 与 MiPlay 的关系 | DLNA/SSDP 只承担发现与 UPnP 互操作；MiPlay 控制与媒体走 8899/媒体端口，两者不共用会话 | `docs/miplay-research.md:24-36`；`docs/miplay-s12-firmware-static-evidence.md:1-90` | C（结构性推断，未见直接交叉证据） |
| `mdplay` 进程 | `etc/init.d/mdplay` 启动 `/usr/bin/mdplay`，导入 `libmdplay.so`、`libiotdcm_mdplay.so` | `docs/miplay-s12-firmware-static-evidence.md:1-90` | A（固件静态） |

### 1.7 发现层的边界（不能解释什么）

| 结论 | 证据 | 置信度 |
| --- | --- | --- |
| `onEndpointFound` 分发（Java `m.a.b(EndPoint, MiConnectAdvData)` → `g0.a`）只对 BLE/NFC 后台通知，不含 serviceId/connectionId/channelId/transKey/SafetyData | `docs/miplay-endpoint-found-dispatch.md:1-88` | A |
| 旧式广播 action `com.xiaomi.mi_connect_service.mi_play_endpoint_found`（权限 `RECEIVE_ENDPOINT`，extras：mac/disctype/rssi/name/idhash/cmd/wired_mac/bt_mac）仅通知 | `docs/miplay-endpoint-found-dispatch.md:1-88` | A |
| `AppIdEnum.MI_PLAY=2` 与 mDNS/IDM 的 MiPlay app id 5 是两套编号，不能互换 | `docs/miplay-endpoint-found-dispatch.md:1-88` | A |
| 因此发现层无法解释“post-auth `0x001e` 无 `0x001f`”这类会话内问题 | `docs/miplay-endpoint-found-dispatch.md:1-88` | A |

---

## 2. 旧式控制帧（`$` 帧）

### 2.1 帧头逐字段表

C# 编解码器与 native `CmdSource::getCmdData @0x17b23c` 的结论一致：

| Offset | Size | 字段 | 字节序 | 说明 | 来源 |
| --- | --- | --- | --- | --- | --- |
| 0 | 1 | Magic | — | 固定 `0x24`（ASCII `$`） | `src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:9,22-27`；`docs/miplay-research.md:48-57` |
| 1 | 2 | Command | u16 BE | 命令号，见 §3 | 同上 |
| 3 | 2 | Sequence | u16 BE | 16 位序号，见 §2.3 | 同上 |
| 5 | 4 | PayloadLength | u32 BE | 负载字节数（不含 9 字节头） | 同上 |
| 9 | N | Payload | — | 上层负载（OPack/JSON/明文/密文） | 同上 |

- 固定头长 **9** 字节：`CommandHeaderLength = 9`（`src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:10`，A）。
- C# 侧最大负载保护 **4 MiB**：`MaximumPayloadLength = 4*1024*1024`（`src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:13`，A）。
- 解码器遇到非 `0x24` 或长度不足 9 立即失败，不做启发式猜测（`src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:31-63`，A）。
- 现实抓包解码器同样以 `$` 重同步、以 5..8 大端长度切帧、遇不完整帧停止（`docs/miplay-real-sender-capture-analysis.md:1-63`，A）。

**帧示例**（`0x0034 GetMirrorMode`，空负载，seq=4；由离线控制器预测）：

```text
24 00 34 00 04 00 00 00 00      (9 字节；SHA-256 DDDAFA73414A3B71D7DF04B90FDC20BDDDAE735F852C1125E9BB576223032FD4)
```

- 来源：`docs/miplay-fresh-legacy-receiver-bootstrap.md:173-239`；置信度 C（离线预测，真机未在该 seq 观测到同帧）。

### 2.2 负载编码（四种并存，按命令区分）

| 编码 | 使用命令 | 结构与样例 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| 原始文本（NUL 结尾） | `0x0036`、`0x0037` 版本串 | 如 `3.1.6030516\0`（12 字节）、`1.0.1123012\0`（12 字节）、`2.1.5091615\0` | `docs/miplay-research.md:457-475`；`docs/miplay-real-legacy-source-fresh-session.md:1-120` | A/B |
| JSON（UTF-8，键序固定） | `0x0058`、`0x0040`、`0x1400`、`0x1401`、`0x1402`、`0x1403` | `{"sourceName":"...","mSourceBtMac":"..."}`、`{"ref_channel":...}`、offer/selection JSON | `docs/miplay-research.md:295-310,384-420`；`src/DLNACast.Core/MiPlay/MiPlaySetPlaySourcePayloadCodec.cs:34-48` | A |
| OPack 子集 | `0x1401`/`0x1403`（ack）、`0x1402`（cmd） | `tagLength(u8) | tag(ASCII) | valueType(u8) | payloadLength(u32 BE) | payload`；安全命令 valueType 固定 30；cmd 前缀 `03 63 6d 64 1e`、ack 前缀 `03 61 63 6b 1e` | `src/DLNACast.Core/MiPlay/MiPlaySafetyEnvelopeCodec.cs:7-41`；`docs/miplay-research.md:372-382` | A |
| 二进制设备信息 map（0x001f） | `0x001f` 回包 | `24-bit BE body 长度` + 重复 `[keyLen(1) | ASCII key | 0x0c | valueLen(2 BE) | UTF-8 value]` | `src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs:6-15`；`docs/miplay-research.md:113-120` 旁证 | A |
| 标量（`0x000f`/`0x001d`/状态查询回包） | 音量、状态、位置等 | 固定 5 字节：`tag 0x00` + `u32 BE` | `src/DLNACast.Core/MiPlay/MiPlayLegacyStatusScalarCodec.cs:6-12`；`docs/miplay-real-legacy-source-fresh-session.md:66-69` | A/B |
| 裸 4 字节 BE | `0x000c` SetVolume | `00 00 00 18` = 24 | `src/DLNACast.Core/MiPlay/MiPlaySetVolumePayloadCodec.cs:12-25`；`docs/miplay-windows-audio-source-transmitter.md:746` | A/B |
| notify 键值对 | `0x0022` | `label` + `valueType` + 值；类型 `0x03=Byte`、`0x06=UInt32`、`0x14=String`、`0x16=Object`（Object 后跟 BE32 长度） | `src/DLNACast.Core/MiPlay/MiPlayNotifyPayloadCodec.cs:13-16,32-103` | A |

### 2.3 序号推进规则

| 规则 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 发送端自增 | 每发一帧先给 `CmdSource+0x2c0`（16 位）加 1，再写入帧头 | `docs/miplay-research.md:48-62,213-252` | A（native 反汇编） |
| 序号范围 | 16 位循环（u16 BE） | `src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:9` | A |
| 应答复用请求序号 | 接收端回 ACK/查询结果时复用入站帧 seq：`0x001f` 保 `0x001e` seq、`0x0035` 保 `0x0034` seq、`0x0013` 保 `0x0012` seq（mpas 从 header+3 读原 seq） | `docs/miplay-lx06-mpas-receiver-evidence.md:256-355`；`docs/miplay-fresh-legacy-receiver-bootstrap.md:40-55` | A |
| 查询成对同 seq | 状态查询请求与应答使用同一 seq（`0x000e→0x000f`、`0x0014→`查询结果、`0x001c→0x001d`） | `docs/miplay-real-legacy-source-fresh-session.md:66-79` | B |
| 新会话起点 | 新 TCP 会话从 0 附近开始；抓到的“中途窗口”首 seq 为 `0x013a` 且无 TCP 握手/认证帧 | `docs/miplay-post-auth-official-command-order.md:63-66` | B |
| 逐帧匹配才作数 | 不同接收端状态查询的**顺序**可不同，只能把“命令集合/空载荷/逐命令 seq 匹配”当协议事实 | `docs/miplay-real-legacy-source-fresh-session.md:78-79` | B |

### 2.4 帧的外层与内层是不可混用的两层

| 层 | 内容 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| 外层 | `$` 帧头（命令、序号、长度） | 永远明文；post-auth 也不变 | `docs/miplay-post-auth-safetydata-state-boundary.md:7-28`；`src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs:9` | A |
| 内层（旧式 clear） | 明文负载 | 0x0028/0x0029、0x001e、0x0058、状态查询、心跳、0x0040、0x0000 等 | `docs/miplay-real-legacy-source-fresh-session.md:1-245` | B |
| 内层（post-auth） | SafetyData V1 容器（§5） | 只有 `payload` 被包裹；命令号/序号仍明文，用于 AES-CBC 状态推进 | `docs/miplay-post-auth-safetydata-state-boundary.md:7-28` | A/B |
| 媒体 TCP | 以 `$` + **24-bit** BE 长度 + RTP（不是 8899 命令帧的 9 字节头，也不是 RTSP 的 4 字节 interleaved 头） | `src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs:4-26`；`docs/miplay-real-legacy-source-fresh-session.md:1-245` | A/B |

---

## 3. 命令表

### 3.1 已恢复命令码总表

状态列：**实测** = 真机 wire 上观测到；**静态** = 反汇编/DEX/常量恢复但未在 wire 确认；
**失败** = 本项目尝试发送后设备关闭/无预期应答。方向：S→R = 发送端→接收端；R→S = 反向。

| 命令 | 名称（源码/常量名） | 方向 | 载荷结构 | 状态 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- | --- |
| `0x0000` | OpenDevice / `Cmd_Open` / Open | S→R | `wfd://<sender-ip>:<media-port>?mirrorMode=<0|1>` UTF-8 + 结尾 NUL | 实测（播放链路）；post-auth 单帧失败 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:11`；`src/DLNACast.Core/MiPlay/MiPlayOpenDeviceRequest.cs:26-45`；`docs/miplay-windows-audio-source-transmitter.md:174`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B/C |
| `0x0002` | CloseDevice | S→R | 未恢复 | 静态 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:12` | A（常量） |
| `0x0003` | CloseDeviceAck | R→S | 未恢复 | 静态 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:13` | A（常量） |
| `0x0004` | Pause / `PauseMediaPlayer`（旧族） | S→R | 空 | 实测（手动暂停）；mpas 特判容忍 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:18`；`docs/miplay-real-legacy-source-fresh-session.md:180-240`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B |
| `0x0005` | PauseAck | R→S | 空（未观测到回包） | 静态（命令名），未观测 ACK | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:19`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | C |
| `0x0006` | Resume / `ResumeMediaPlayer`（旧族） | S→R | 空 | 实测（Open 后门控，state→2） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:20`；`docs/miplay-windows-audio-source-transmitter.md:440-470` | B |
| `0x0007` | ResumeAck | R→S | 空（未观测到回包） | 静态（命令名） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:21` | C |
| `0x000C` | SetVolume | S→R | 裸 4 字节无符号 BE，0..100 | 实测（logcat 合并值 38/44/45/56/58） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:25`；`src/DLNACast.Core/MiPlay/MiPlaySetVolumePayloadCodec.cs:12-25`；`docs/miplay-windows-audio-source-transmitter.md:714-773` | B |
| `0x000D` | SetVolumeAck | R→S | 需命令/seq/4 字节值全匹配 | 静态（native 命令名表） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:26`；`docs/miplay-windows-audio-source-transmitter.md:748` | A/C |
| `0x000E` | GetVolume | S→R | 空 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:34`；`docs/miplay-real-legacy-source-fresh-session.md:66` | B |
| `0x000F` | GetVolumeAck | R→S | 5 字节：`tag 0x00` + `u32 BE`；两台实测 25 / 24 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayLegacyStatusScalarCodec.cs:6-12`；`docs/miplay-real-legacy-source-fresh-session.md:66` | B |
| `0x0010` | GetPosition | S→R | 空 | 未播放态未应答 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:36`；`docs/miplay-real-legacy-source-fresh-session.md:66-78` | C |
| `0x0011` | GetPositionAck | R→S | 未恢复 | 静态 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:37` | A（常量） |
| `0x0012` | SetMediaInfo | S→R | JSON；实测 178 / 180 字节（status=0、volume=25、mDeviceState=2） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:38`；`docs/miplay-windows-audio-source-transmitter.md:440-470` | B |
| `0x0013` | SetMediaInfoAck | R→S | 空；mpas 在解析 JSON **之前**立即同 seq 回 0x0013 | 静态（MPAS）+1.94.13 未强制要求 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:39`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A/C |
| `0x0014` | GetMediaInfo | S→R | 空 | 实测：mode 2 下不回 0x0015，改由 0x0022 跟随 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:40`；`docs/miplay-real-legacy-source-fresh-session.md:66-78` | B |
| `0x0015` | GetMediaInfoAck | R→S | 未在 mode 2 观测到 | 静态 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:41` | A（常量） |
| `0x001A` | Heartbeat | S→R | 空；post-auth 时 V1 密文 25 字节 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:29`；`docs/miplay-root-phone-capture-evidence.md:47-93` | B |
| `0x001B` | HeartbeatAck | R→S | 空；post-auth 时 V1 密文 25 字节 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:30`；`docs/miplay-root-phone-capture-evidence.md:47-93` | B |
| `0x001C` | GetState | S→R | 空 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:42`；`docs/miplay-real-legacy-source-fresh-session.md:69` | B |
| `0x001D` | GetStateAck | R→S | 5 字节：`tag 0x00` + `u32 BE`；实测 0 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayLegacyStatusScalarCodec.cs:6-12`；`docs/miplay-real-legacy-source-fresh-session.md:69` | B |
| `0x001E` | GetDeviceInfo | S→R | 空 | 实测（clear 路径成功；post-auth 单帧失败） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:46`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027`；`docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49` | B/C |
| `0x001F` | GetDeviceInfoAck | R→S | 设备信息 map（§2.2）；实测 415 字节 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs:6-15`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B |
| `0x0022` | Notify | R→S（亦用于会话通知） | `label + valueType + value`；实测 `mode=2`、`mediaInfoEx`、`state=3`、音量 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:56`；`docs/miplay-research.md:368-370` | B |
| `0x0028` | LegacySafetyChallenge | R→S | 16 或 17 位 ASCII 十进制数字挑战（原始字节，非 JSON/OPack） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:67`；`docs/miplay-research.md:19,102-120` | B |
| `0x0029` | LegacySafetyAck | S→R | 40 字符小写 hex（HMAC-SHA1 文本） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:68`；`src/DLNACast.Core/MiPlay/MiPlayLegacySafetyChallengeCodec.cs:14-33` | B |
| `0x002E` | AddMirror | S→R | `<local-ip>:7236&from:<local-ip>&islocal:1` | 静态（本地生成路径）；外部 dispatcher 不处理 0x002e | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:63`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632`；`docs/miplay-set-play-source-payload-semantics.md:1-100` | A/C |
| `0x002F` | AddMirrorAck | R→S | 未恢复；可重臂 master `Cmd_Open 0x0000` | 静态 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:64`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A |
| `0x0034` | GetMirrorMode | S→R | 空 | 实测（原生 `getMirrorMode` 发 null payload） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:52`；`docs/miplay-post-auth-official-command-order.md:130-136` | B |
| `0x0035` | GetMirrorModeAck | R→S | 5 字节：`值类型 0x00` + `u32 BE mirrorMode`；实测 `00 00 00 00 02` | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:53`；`docs/miplay-root-phone-capture-evidence.md:146-178` | B |
| `0x0036` | NativeSourceVersion | S→R | 版本文本 + NUL：`3.1.6030516\0`（gnet 18.0.0.3）、`1.0.1123012\0`（12.4.8.13） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:71-76`；`docs/miplay-research.md:457-475` | A/B |
| `0x0037` | NativeSourceVersionAck | R→S | 版本文本 + NUL：实测 `2.1.5091615\0`、`2.1.4052010\0`（控制会话版本，非固件） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:72`；`docs/miplay-research.md:20,155-164` | B |
| `0x0040` | SetPlaySource | S→R | JSON 三键（键序固定）；post-auth 容器 105 字节 | 实测（官方 runtime）；本项目单帧全部失败 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:59`；`docs/miplay-post-auth-official-command-order.md:63,136-141`；`docs/miplay-set-play-source-payload-semantics.md:14-91` | B/C |
| `0x0041` | SetPlaySourceAck | R→S | 空；mpas 在解析载荷**之前**立即同 seq 回 0x0041 | 静态（MPAS） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:60`；`docs/miplay-set-play-source-payload-semantics.md:14,64-79` | A |
| `0x0042` | StartMediaPlayer（另一族） | — | 未恢复 | 静态（命令名） | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | A/C |
| `0x0044` | PauseMediaPlayer（另一族） | — | 未恢复 | 静态（命令名） | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | A/C |
| `0x0046` | ResumeMediaPlayer（另一族） | — | 未恢复 | 静态（命令名） | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | A/C |
| `0x0058` | SetLocalDeviceInfo | S→R | JSON：`sourceName`/`mSourceBtMac`（+可选 `canAlonePlayCtrl`/`canHeadsetCtrl`），另有 `setLocalDeviceInfo2` 的 `model`/`romVersion`/`appVersion` | 实测（clear 路径全部帧） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:48`；`src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:78-160`；`docs/miplay-real-legacy-source-fresh-session.md:1-245` | A/B |
| `0x0059` | SetLocalDeviceInfoAck | R→S | 空载荷（候选 9 字节帧 SHA-256 `7E597F917619DF09D1F86173EAF953BB0DE9F06575DB919A67217C645FD242B8`） | 实测（clear 路径空 ACK）；post-auth 未观测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:49`；`docs/miplay-fresh-legacy-receiver-bootstrap.md:330-367` | B/C |
| `0x005A` | 内部 setPlaySource 日志命令 | 内部 | 内部 helper `0x74510` 打印 `Cmd_SetPlaySource` 但发 `0x005a`；不是 `0x0040` | 静态 | `docs/miplay-set-play-source-payload-semantics.md:33` | A |
| `0x1400` | SafetyInfo | 双向 | JSON 五字段 offer | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:78`；`docs/miplay-research.md:124-153,384-420` | B |
| `0x1401` | SafetyInfoAck | 双向 | JSON selection（先 `result`，再五个 type 字段） | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:79`；`docs/miplay-research.md:132-145` | B |
| `0x1402` | SafetyAuth | 双向 | OPack `cmd` + JSON `{"authMsg":"<...>"}`，外层 SafetyData V1 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:80`；`docs/miplay-research.md:98,192-211` | B |
| `0x1403` | SafetyAuthAck | 双向 | OPack `ack` + JSON `{"result":"1","authMsgAck":"<...>"}`，外层 SafetyData V1 | 实测 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:81`；`docs/miplay-research.md:513-527`；`docs/miplay-research.md:192-211` | B |

命令总数：本表列出安全族 **4** 个命令号（`0x1400–0x1403`）与业务/控制/媒体 **40** 个命令号
（含成对 ACK 与内部命令 `0x005a`）；`0x0001`（疑似 Open ACK）在抓包记录中被提及但尚未在源码中恢复，
未列入本表。

### 3.2 关键命令详解

#### 3.2.1 `0x001E` / `0x001F`：GetDeviceInfo 链路

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 官方顺序 | `startCommandChannel → connectCmdSession → cmdSessionSuccess → getDeviceInfo`；`getDeviceInfo()` 是会话成功后的第一个业务命令 | `docs/miplay-post-auth-getdeviceinfo-ready-context.md:1-56` | A（DEX 反编译链） |
| native 发送 | `getDeviceInfo @0x1779a4` 递增序号发 `0x001e` 空 payload | `docs/miplay-research.md:269-293` | A |
| 接收端映射 | mpas `0x001e` handler：`cmp #0x1e@0x6825c`，经 helper `0x368bc` 保 seq 回 `0x001f`（`mov r1,#31@0x68350`）；cached 分支 `0x68350`，uncached 分支 `0x69ad8`→完成回调 `0x65320` | `docs/miplay-lx06-mpas-receiver-evidence.md:256-355` | A |
| clear 路径正例 | LX06 1.94.13：`0x0028`→`0x0029`、`0x0037=2.1.5091615`、state=3 通知后，唯一一条 clear `0x001e` seq `0x0002` 空载荷 → 收到 `0x001f` seq `0x0002` **415 字节**，SHA-256 `BF693DD245AFA365D04BB246032A2A86BF9E28FC3765D3D9C36DB1F3F1E8155F` | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B |
| 0x001f 解析结果 | `model=LX06`、`romVersion=1.94.13`、`support=audio`、`deviceType=4`、`miName=小爱音箱Pro`；敏感字段（accountId/bluetoothMac/deviceId/house_Id/roomName/room_Id/sn/miotDid）已脱敏 | 同上 | B |
| 失败案例 1 | 旧原生连发三帧（`0x001e` seq 4、`0x0058` seq 5/6）→ 设备无 `0x001f`，SocketException 10053 关闭 | `docs/miplay-research.md:312-328` | C |
| 失败案例 2 | post-auth（互验后）单条 SafetyData `0x001e` seq `0x0004`（明文 0、密文 25）→ 设备关 TCP、无同 seq `0x001f` | `docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49` | C |
| 失败解释不了的点 | `0x001f` 是**接收端**设备上下文，不能当作源端身份证明；mpas 的 `0x001e→0x001f` 映射不看 payload 语义 | `docs/miplay-post-auth-getdeviceinfo-ready-context.md:1-56` | C |

#### 3.2.2 `0x0058` / `0x0059`：SetLocalDeviceInfo

| 变体 | 精确载荷 | 观测 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| 纯 sourceName | `{"sourceName":"MI PAD 4\/Plus"}` —— **31 字节**（`/` 被转义为 `\/`） | 12.4.8.13 两台 fresh legacy 会话 | `docs/miplay-real-legacy-source-fresh-session.md:1-245`；`docs/miplay-fresh-legacy-receiver-bootstrap.md:120-171` | B |
| 同账号 | `{"isSameAccount":0}` —— **19 字节**（值只能是 0 才复现抓包哈希） | 同上 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:120-171` | B |
| 独立播控能力 | `{"canAlonePlayCtrl":"1"}` —— 41 字节 SafetyData 容器 | 17.2.4.1 官方 post-auth | `docs/miplay-post-auth-official-command-order.md:130-136` | B |
| 独立播放能力 | `{"alonePlayCapacity":"1"}` —— 41 字节 SafetyData 容器 | 同上 | 同上 | B |
| 完整官方身份 | `{"sourceName":"Xiaomi 13 Pro","mSourceBtMac":"<32 位大写 MD5>"}`，明文 80 字节 → V1 容器 105 字节 | 17.2.4.1 官方 runtime | `docs/miplay-post-auth-official-command-order.md:101-110` | B |
| Windows 自报身份 | `{"sourceName":"DLNACast Windows","mSourceBtMac":""}`，明文 51、容器 73 | 本项目实测，设备随后关闭 | `docs/miplay-official-post-auth-sequence-live-validation.md:1-129` | C |
| 字段全集 | `sourceName`、`mSourceBtMac`、可选 `canAlonePlayCtrl`、`canHeadsetCtrl`（固定 `"1"`） | 静态 | `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:78-88` | A |
| 蓝牙 MAC 编码 | 空串写 `""`；非空则去掉冒号后取 MD5、**32 位大写 hex** | `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:147-160` | A |
| `setLocalDeviceInfo2` | `model`、`romVersion`、`appVersion`（JSON number） | `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:91-101` | A |
| ACK 语义 | `0x0059` 只报 set-device-info 事件（DEX case 210028 直达 `return-void@0x297072`，无 Java 回调） | `docs/miplay-fresh-legacy-receiver-bootstrap.md:173-239,330-367` | A |
| 失败记录 | post-auth 首帧 `0x0058`（Windows 身份 73 字节 / 复原官方身份 105 字节）均无 `0x0059` 直接关闭 | `docs/miplay-official-post-auth-sequence-live-validation.md:130-157`；`docs/miplay-root-phone-capture-evidence.md:218-235` | C |

#### 3.2.3 `0x0040` / `0x0041`：SetPlaySource

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 构建链 | `StatsUtils.setPlaySource(DeviceManager, Map)` 遍历 `getMiDeviceList`，按 mac 查 `cmdSessionControlMap`，读 `ref_channel`，`ref_function`/`ref_content` 缺省 `""` | `docs/miplay-set-play-source-payload-semantics.md:1-100` | A |
| JSON 键序 | `ref_channel`、`ref_function`、`ref_content`（`JSONObject.putOpt` 固定顺序），UTF-8 后交 `CmdSessionControl.setPlaySource(byte[])` | `src/DLNACast.Core/MiPlay/MiPlaySetPlaySourcePayloadCodec.cs:34-48`；`docs/miplay-set-play-source-payload-semantics.md:64-66` | A |
| 取值枚举 | `ref_channel`：0 controlcenter、1 nearfield、2 xiaoai_phone、3 farfield、4 lockscreen、5 notification、6 playpage、7 world、8 relay_card、9 nfc；未知→controlcenter | `docs/miplay-mi13p-source-fields.md:20-46` | A |
| `ref_function` 取值 | `single_room` / `multi_room` / `stereo` | `docs/miplay-mi13p-source-fields.md:80` | A |
| `ref_content` 包映射 | `music_miui`/`music_wangyiyun`/`music_qq`/`music_kugou`/`music_kuwo`/`fm_himalaya`/`fm_qingting`/`fm_lizhi`/`fm_dedao`（对应包名见源文档） | `docs/miplay-mi13p-source-fields.md:46-80` | A |
| 实测官方载荷 | 明文 JSON `{"ref_channel":"controlcenter","ref_function":"single_room","ref_content":"music_qq"}`，V1 容器 105 字节 | `docs/miplay-post-auth-official-command-order.md:130-136` | B |
| ACK 时序 | mpas `0x0040` handler 在解析 JSON **之前**先发同 seq `0x0041`（`0x66b50/0x66b58` 早于 `0x66b70` 载荷门与 `0x66c70` JSON 解析） | `docs/miplay-set-play-source-payload-semantics.md:14`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A |
| 官方位置 | `0x0040` **不是** post-auth 首条业务命令：真机在它之前已发 `0x0058`/`0x001e`/`0x0034` 并收到 `0x001f`/`0x0035` | `docs/miplay-post-auth-official-command-order.md:141,181-199` | B |
| 本项目失败 | native-no-reset 官方 JSON 单帧（明文 61、V1 容器 73、整帧 82）、空 `0x0040`、延迟 500ms、以及 clear 路径空 `0x0040` 全部无 `0x0041` 关闭 | `docs/miplay-post-auth-safetydata-state-boundary.md:229-256`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | C（多次负例） |

#### 3.2.4 `0x0000`：OpenDevice

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| URL 格式 | `wfd://%s:%d?mirrorMode=%d`（native 格式串）；C# `wfd://{SenderAddress}:{MediaPort}?mirrorMode={MirrorMode}` | `docs/miplay-research.md:48-62`；`src/DLNACast.Core/MiPlay/MiPlayOpenDeviceRequest.cs:26-28` | A |
| 结尾 NUL | payload = URL UTF-8 + `\0`；抓包确认末尾 NUL 必需 | `src/DLNACast.Core/MiPlay/MiPlayOpenDeviceRequest.cs:35`；`docs/miplay-real-legacy-source-fresh-session.md:135` | A/B |
| 媒体端口来源 | 发送端动态端口；`mirrorMode` 取值 0/1 | `docs/miplay-research.md:48-62`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A/B |
| 实测播放链路 | 12.4.8.13 干净播放抓包：`0x0040` seq `0x0097` → `0x0000` seq `0x0098`（`wfd://…:7274?mirrorMode=1\0`）→ 接收端反向 RTSP | `docs/miplay-windows-audio-source-transmitter.md:174,232`；`docs/miplay-real-legacy-source-fresh-session.md:135` | B |
| post-auth 失败 | 安全会话内唯一一条 `0x0000` seq `0x0004`（明文 `wfd://192.168.10.9:7236?mirrorMode=1`、密文 57）→ S12 关控制连接、无回调 | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | C |
| 接收端兜底 | mpap 静态：无 WFD URL 时可在 `0x21cac` 合成 `wfd://` + payload + `:7236` | `docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A |

#### 3.2.5 `0x002E` / `0x002F`：AddMirror

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 本端生成载荷 | `<local-ip>:7236&from:<local-ip>&islocal:1`（端口立即数 `0x1c44`=7236） | `docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A |
| 状态存储 | pending 标志 `ServerApp+0x332`、pending seq `+0x32e`，端点存 `+0x334/+0x338`、媒体端口存 `+0x34c` | 同上 | A |
| 外部方向错误 | `doMpasCommand` 不处理外部 `0x002e`（比较 44/50/52 后落到默认 false `0x667e8`），说明该命令是“接收端→发送端”方向的镜像请求，不能由发送端主动发 | `docs/miplay-lx06-mpas-receiver-evidence.md:503-632`；`docs/miplay-set-play-source-payload-semantics.md:1-100` | A |
| `0x002f` 作用 | ACK 可重臂 master `Cmd_Open 0x0000`（`0x72230/0x72234/0x72238` 清/重臂） | `docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A |

#### 3.2.6 小命令族与状态查询实测值

| 查询/命令 | 实测回包 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| `0x000e→0x000f` | 5 字节标量，两台分别为 25、24 | mpas `cmp #14@0x65c2c`、log `0x65c54`、resp `#15@0x65cd4` | `docs/miplay-real-legacy-source-fresh-session.md:66` | B |
| `0x001c→0x001d` | 5 字节标量 0 | `cmp #28@0x66534`、resp `#29@0x665d0` | `docs/miplay-real-legacy-source-fresh-session.md:69` | B |
| `0x0014` | mode 2 无 `0x0015`；跟随同哈希 158 字节 `0x0022` mediaInfo | `0x6aa34` 准备 speaker media info、`0x6aa10` 载响应命令十进制 34 | `docs/miplay-real-legacy-source-fresh-session.md:66-78` | B |
| 查询顺序 | A：`0x000e,0x001c,0x0014`；B：`0x000e,0x0014,0x001c` | 仅集合/空载荷/逐命令 seq 匹配是协议事实 | `docs/miplay-real-legacy-source-fresh-session.md:78-79` | B |
| `0x0035` 回包 | 明文 `00 00 00 00 02` → mirrorMode=2 | 值类型 0 大端 uint32 | `docs/miplay-root-phone-capture-evidence.md:146-178` | B |
| `0x0036/0x0037` | `3.1.6030516\0` / `1.0.1123012\0` → 设备回 `2.1.5091615\0` / `2.1.4052010\0` | 版本协商，不参与固件判定 | `docs/miplay-research.md:20,457-475` | B |
| 心跳间隔 | post-auth 5,000ms 级；安静抓包两条心跳间隔 **4,999.827ms** | native 默认 keepalive 5 秒 | `docs/miplay-windows-audio-source-transmitter.md:449`；`docs/miplay-research.md:213-252` | A/B |

### 3.3 实测 / 静态 / 失败矩阵

| 维度 | 已实测（wire） | 仅静态恢复 | 已实测失败 |
| --- | --- | --- | --- |
| 认证 | `0x0028/0x0029`、`0x0036/0x0037`、`0x1400/0x1401/0x1402/0x1403` | — | 单次 `0x1403` 未被明确确认；`0x1401 result=0` 语义未定 |
| 设备信息 | `0x001e→0x001f`（clear）、`0x0058→0x0059`（clear）、`0x0034→0x0035` | `0x001f` cached 分支细节 | post-auth `0x001e` 无 `0x001f`；post-auth `0x0058` 无 `0x0059` |
| 播放控制 | `0x0040→?`（官方 runtime 无 `0x0041` 但连接未关）、`0x0000`、`0x0004/0x0006`、`0x0012`、`0x001a/0x001b`、`0x000e/0x000f`、`0x0014`、`0x001c/0x001d` | `0x0002/0x0003`、`0x0005/0x0007`、`0x0010/0x0011`、`0x0015`、`0x002e/0x002f`、`0x0042/0x0044/0x0046` | post-auth `0x0040` 无 `0x0041`；post-auth `0x0000` 关闭；clear `0x0040` 空载荷无 `0x0041` |
| 媒体 | 反向 3 条 TCP、RTSP 16 条初始消息、UDP 计时、RTP/TS/AAC | KCP/MPT 模式、`0x0022` 部分字段 | 20 秒 938 AU 播放无声（用户报告） |

---

## 4. SafetyAuth 状态机（`0x1400–0x1403`）

### 4.1 帧序列总览

| 步骤 | 帧 | 方向 | 载荷 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- | --- |
| 前置 0 | `0x0028` | R→S | 16/17 位 ASCII 十进制挑战 | 设备先发；非 JSON | `docs/miplay-research.md:19,102-120` | B |
| 前置 1 | `0x0029` | S→R | 40 字符小写 hex | 旧式 HMAC-SHA1 文本应答，复用挑战 seq | `src/DLNACast.Core/MiPlay/MiPlayLegacySafetyChallengeCodec.cs:14-33` | B |
| 前置 2 | `0x0036` | S→R | `3.1.6030516\0`（18.0.0.3）或 `1.0.1123012\0`（12.4.8.13） | 版本帧；非必需但常与 offer 同发 | `docs/miplay-research.md:457-475` | B |
| 前置 3 | `0x0037` | R→S | `2.1.5091615\0` / `2.1.4052010\0` | 设备回版本；**不**是固件版本 | `docs/miplay-research.md:20,155-164` | B |
| 1 | `0x1400` | S→R（也可 R→S） | offer JSON（五字段） | 能力协商开始 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:78`；`docs/miplay-research.md:124-153` | B |
| 2 | `0x1401` | R→S（或反向） | selection JSON | `result="0"` 后设备继续发 `0x1402` | `docs/miplay-research.md:132-145` | B |
| 3 | `0x1402` | 双向 | OPack `cmd` + JSON `{"authMsg":"<MD5(微秒时间戳)>"}` | 双方都发；外层 SafetyData V1 | `docs/miplay-research.md:98,192-211` | B |
| 4 | `0x1403` | 双向 | OPack `ack` + JSON `{"result":"1","authMsgAck":"<HMAC>"}` | 对 `0x1402` 的认证应答 | `docs/miplay-research.md:513-527` | B |
| 5 | DealSafetyDone | 本地状态 | 标志置位 + 调度 keepalive/reaper | 仅在本端先发 `0x1402` 且收到并验证对端 `0x1403` 后到达 | `docs/miplay-research.md:182-190,213-252` | A |

### 4.2 `0x1400` offer JSON 字段

| # | 字段 | 类型 | 默认值（native `CmdSource` 构造） | 含义 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | `authKeyTypes` | 十进制字符串 | `"1"` | 认证密钥材料类型位集合（type1=端点派生；Lyra 入口另有 bit2） | `src/DLNACast.Core/MiPlay/MiPlaySafetyInfoCodec.cs:17-22,88-100`；`docs/miplay-research.md:384-420` | A |
| 2 | `authAlgorithmTypes` | 十进制字符串 | `"7"` | HMAC 算法位掩码（bit0=MD5、bit1=SHA-1、bit2=SHA-256；7=全支持） | 同上 | A |
| 3 | `integrityTypes` | 十进制字符串 | `"1"` | 完整性算法类型（1=MPEG-2 CRC-32） | 同上 | A |
| 4 | `aesKeyTypes` | 十进制字符串 | `"1"` | AES key 材料类型位集合（type1=前半段；type2=后半段；type4=Lyra） | 同上 | A |
| 5 | `aesIvTypes` | 十进制字符串 | `"3"` | AES IV 材料类型位集合（type1/type2 两位） | 同上 | A |

- 字段顺序固定为 `authKeyTypes → authAlgorithmTypes → integrityTypes → aesKeyTypes → aesIvTypes`
  （`src/DLNACast.Core/MiPlay/MiPlaySafetyInfoCodec.cs:94-98`，A）。
- Lyra 入口会把 `authKeyTypes` 置 bit2、`aesKeyTypes`/`aesIvTypes` 置 bit4，故能力集变为
  `authKeyTypes=3、authAlgorithmTypes=7、integrityTypes=1、aesKeyTypes=5、aesIvTypes=7`
  （`docs/miplay-research.md:422-436`，A/B）。
- 真机 offer 实测（本项目探针发送、S12 解析成功）：`{"authKeyTypes":"1","authAlgorithmTypes":"7","integrityTypes":"1","aesKeyTypes":"1","aesIvTypes":"3"}`
  （`docs/miplay-research.md:124-132`，B）。

### 4.3 `0x1401` selection JSON 字段

| # | 字段 | 类型 | 校验/说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| 1 | `result` | 字符串 | 必须先出现；本项目探针只接受 `"0"` | `src/DLNACast.Core/MiPlay/MiPlaySafetyInfoCodec.cs:102-130` | A |
| 2 | `authKeyType` | 字符串→atoi | 与 `authAlgorithmType` 必须同时存在且非零 | `src/DLNACast.Core/MiPlay/MiPlaySafetyInfoCodec.cs:52-72` | A |
| 3 | `authAlgorithmType` | 字符串→atoi | 同上；决定后续 HMAC 算法 | 同上 | A |
| 4 | `integrityType` | 字符串→atoi | 可省略；出现则必须非零 | 同上 | A |
| 5 | `aesKeyType` | 字符串→atoi | 与 `aesIvType` 要么都省略、要么都非零 | 同上 | A |
| 6 | `aesIvType` | 字符串→atoi | 同上；决定 IV 取 authKey 前半/后半 | 同上 | A |

- S12 实测 selection：
  `{"aesIvType":"2","aesKeyType":"1","authAlgorithmType":"4","authKeyType":"1","integrityType":"1","result":"0"}`
  —— 即 `(authKey=1, authAlgorithm=4, integrity=1, aesKey=1, aesIv=2)`
  （`docs/miplay-research.md:132-145`，B）。
- 早期曾把 `result="0"` 误读为“拒绝”；2026-07-19 复验显示设备在此结果后继续发**加密** `0x1402`，
  故现在把它当作 observed S12 SafetyInfo selection（`docs/miplay-research.md:145`，B）。
- `result` 的取值语义、不同固件是否使用其它值：**未验证**（`docs/miplay-research.md:571-578`，C）。

### 4.4 authKey 派生（非 Lyra，type 1）

| 步骤 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 输入顺序 | `peerIPv4 + decimal(peerPort) + localIPv4 + decimal(localPort)`（对端在前，本地在后；端口为十进制、无分隔符） | `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:37-41`；`src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs:16-29` | A |
| 字符变换 | 逐 ASCII 数字字符 `d` 替换为 `'a'+(d-'0')`（`0→a`、`1→b`…`9→j`） | `src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs:31-38` | A |
| 哈希 | `authKey = lowercaseHex(MD5(UTF8(transformed)))`（32 字符小写 hex） | `src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs:40` | A |
| native 原型 | `genAuthKey @0x269564` 类型 1，`onSessionConnect @0x1828d0` 以 `+0x20,+0x38,+0x00,+0x18`（peer ip/port, local ip/port）建 `SafetyKeyDeal` | `docs/miplay-research.md:438-455,477-492` | A |
| 方向对调 | 若本端作为“被连接方”（peer source role），C# 提供 `DeriveType1SafetyKeyForPeerSourceRole`，顺序为 local 在前 | `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:49-53` | A |
| 输入边界 | 仅 IPv4、端口非零；IPv6/零端口拒绝 | `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:55-71` | A |

### 4.5 `0x1402` challenge 与 HMAC 算法

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| authMsg 生成 | `authMsg` 为空时：`GetNowUs → to_string → MD5`，即 `MD5(十进制微秒时间戳字符串)` | `docs/miplay-research.md:98` | A |
| `0x1402` 载荷 | OPack `cmd`（前缀 `03 63 6d 64 1e`）+ JSON `{"authMsg":"<值>"}`；值类型 30 | `src/DLNACast.Core/MiPlay/MiPlaySafetyEnvelopeCodec.cs:7-41`；`docs/miplay-research.md:98,372-382` | A |
| HMAC 算法号 | `1 = MD5`、`2 = SHA-1`、`4 = SHA-256`（编号是位掩码位号，不是连续枚举） | `docs/miplay-research.md:98` | B |
| HMAC 输入 | 标准 `HMAC(key=mAuthKey, message=authMsg)`；key 超长先散列；输出小写 hex（32/40/64 字符） | `docs/miplay-research.md:513-527` | A |
| `0x1403` 载荷 | OPack `ack`（前缀 `03 61 63 6b 1e`）+ JSON `{"result":"1","authMsgAck":"<hmac>"}` | `docs/miplay-research.md:513-527`；`src/DLNACast.Core/MiPlay/MiPlaySafetyCommandCodec.cs:60-68` | A |
| 验证逻辑 | `dealSafetyAuthAck` 要求 `result=="1"`、`authMsgAck` 非空，且等于 `HMAC(selected algorithm, local authMsg, mAuthKey)` | `docs/miplay-research.md:513-527` | A |
| 安全命令值类型 | 安全命令只用 valueType 30；`0x1401`/`0x1403` 用 `ack`、其余用 `cmd`（C# 强制） | `src/DLNACast.Core/MiPlay/MiPlaySafetyEnvelopeCodec.cs:18-24`；`src/DLNACast.Core/MiPlay/MiPlaySafetyCommandCodec.cs:60-68` | A |

### 4.6 DealSafetyDone 触发条件与后置状态

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 触发条件 | 本端先发 `0x1402`，再收到并验证对端 `0x1403` 的 `authMsgAck`；`dealSafetyAuthAck` 返回 0 后跳 `0x1811fc` 调 `DealSafetyDone @0x17be70` | `docs/miplay-research.md:182-190` | A |
| 置位 | `CmdSource+0x3a8 = 1` | `docs/miplay-research.md:213-252` | A |
| 事件 | 经 listener vtable offset `0x50` 发事件 `0x00030D41` | 同上 | A |
| keepalive/reaper | 构造函数默认 `+0xf0=5 秒` keepalive、`+0xf4=15 秒` liveness、`+0xf8=1 秒` reaper、`+0xfc=2`；`DealSafetyDone` 后按需要调度 | 同上 | A |
| 心跳 | `sendHeartBeat` 发空 payload `0x001a` 并递增序号；`sendHeartBeatAck` 发空 `0x001b` | 同上 | A |
| 加密器安装时机 | `dealSafetyInfoAck @0x17c5f0` 在本地 `sendSafetyAuth` 之前就构造 `SafetyDataDeal @0x17cfcc` 存入 `CmdSource+0x3c0`；之后 `sendCmdPayload @0x17b858` 对每个 payload 先加密再套 `$` 头 | `docs/miplay-post-auth-safetydata-state-boundary.md:84-110` | A |
| 未完成时 | 加密器已安装但 `DealSafetyDone` 未置位；本项目在此窗口发送业务帧全部被关 | `docs/miplay-post-auth-safetydata-state-boundary.md:229-277` | C |

### 4.7 真机验证结果（S12 / LX06）

| 实验 | 设备/端点 | 结果 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| 旧式挑战应答 | `192.168.10.4`：0x0028 seq 0x00F7 挑战 `6399403323514405` → 应答 `1bf4ec8cd0686ec6f9f57729e453ef75907fc68e`；`192.168.10.7`：seq 0x009B 挑战 `15056381675087147` → `c32613f30b7ac82d45f59af376acf6c879dc2d30` | 两台均被接受并推进；随后收到 `0x0022 seq+1` 负载 `04 6d 6f 64 65 03 02`（mode=2） | `docs/miplay-research.md:113-120` | B |
| offer 首次实测 | `.4` 新连接：0x0028 seq 0x0100 挑战 `643009625691733` → `0x0029 35044ee1314a5290ddd6fbc7043e87daa4ba1398`；再发 `0x1400` seq 1 | 5 秒内设备发 `0x0022 mode=2/mediaInfo/state=3`，回 `0x1401`（OPack ack、类型 30） | `docs/miplay-research.md:124-153` | B |
| 只读解密复验 | `.4` local `:3864`、`.7` local `:3869`；发送边界固定 `0x0036(1)`、`0x0029`、`0x1400(2)` | 两台均命中候选 `peer-first:observed-s12-inbound-iv-type1`，`0x1402` 解成 OPack `cmd`、JSON `authMsg` 长度 32 | `docs/miplay-research.md:155-164` | B |
| 失败候选 | 同实验再试 native `aesIvType=2` 后半段 IV、diagnostic local-first 方向 | 均不能解出完整 `cmd/authMsg` | 同上 | B（负例） |
| 单次 `0x1403` 回复 | `.4` local `192.168.10.9:14388`，版本 `2.1.5091615\0`；发送 `0x1403` seq 0、SafetyData 加密负载 121 字节、HMAC SHA-256 | 设备在累计 6 个 follow-up frame 后关 TCP；**未明确确认认证成功** | `docs/miplay-research.md:166-180` | C |
| 最小互验 | `.4` local `:13460`；前置 `0x0036 seq 1`、`0x0029 seq 0x013F`、`0x1400 seq 2`；selection `(1,4,1,1,2)` | 本端 `0x1402 seq 3`（73 字节）、设备 `0x1402 seq 0`、本端 `0x1403 seq 0`（121 字节）、设备 `0x1403 seq 3` 解出 `ack/authMsgAck` 且 HMAC 通过 | `docs/miplay-research.md:192-211` | B |
| post-auth 静默关闭 | 两台 S12 互验后，源端静默 | 设备主动关 TCP（`.4` local `:14931`、`.7` local `:12391`，各累计 7 个 follow-up frame） | `docs/miplay-research.md:213-252` | B |
| 单条 heartbeat | `.4` local `:1915`，`0x001a seq 4`，SafetyData 25 字节 | 无 `0x001b`，不能维持连接；需完整持续心跳 | `docs/miplay-research.md:254-267` | C |
| LX06 1.94.13 互验 | `.4` 8899，`0x1401 result=0`；本端 `0x1402 seq 3`、对端 `0x1402 seq 0`、对端 `0x1403 seq 3` | 互验成功；随后的业务帧全部失败 | `docs/miplay-post-auth-safetydata-state-boundary.md:173-214` | B |

### 4.8 安全状态机边界

| 结论 | 证据 | 置信度 |
| --- | --- | --- |
| 认证通过 ≠ 业务通道可用：S12/LX06 都可完成互验，但此后 `0x001e`/`0x0058`/`0x0040`/`0x0000` 全被关闭 | `docs/miplay-post-auth-safetydata-state-boundary.md:229-277`；`docs/miplay-official-post-auth-sequence-live-validation.md:130-157` | B |
| 设备对未知/超出当前状态机的命令直接关闭连接，无错误帧 | `docs/miplay-research.md:44,312-328` | C |
| 若已有 `SafetyKeyDeal`，`0x0028` 分支会紧接 `sendSafetyInfo` 发 `0x1400`（旧式挑战可触发安全协商） | `docs/miplay-research.md:102-111` | A |
| 本端 `0x1402`/`0x1403` 都要经 `sendCmdPayload` 推进同一出站 CBC（这是 IV 状态机的一部分，见 §5） | `docs/miplay-post-auth-safetydata-state-boundary.md:84-110` | A |

---

## 5. SafetyData V1 加密层

### 5.1 头部字节布局（完整头 9 字节）

C# 编解码器、native `SafetyDataDeal` 反汇编与真机样本三者一致：

| Offset | Size | 字段 | 取值/含义 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| 0 | 2 | `HeaderLengthMinusTwo` | **u16 BE**，值 7；完整头长 = 该值 + 2 = **9** | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:22-23,58`；`docs/miplay-research.md:153,473-511` | A |
| 2 | 1 | `Version` | 固定 **1**（V1） | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:32`；`src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:24,59` | A |
| 3 | 1 | `Flags` | `0x80`=加密、`0x40`=存在填充长度字段、`0x20`=存在完整性字段；全置时 `0xE0` | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:25-27`；`src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:12-14` | A |
| 4 | 1 | `PaddingLength` | 仅当 `Flags & 0x40`；单字节填充长度 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:38-50` | A |
| 5..8 | 4 | `IntegrityValue` | 仅当 `Flags & 0x20`；**u32 BE**（native CRC 直接大端写入；占满 5..8，故 `0xE0` 头恰好在第 8 字节结束） | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:52-61`；`docs/miplay-research.md:473-511` | A |
| 9 | N | `Ciphertext` | 密文起点；`PayloadLength = data.Length - HeaderLength` | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:64-70` | A |

**字节示例**（S12 返回帧开头）：

```text
00 07 01 E0 02 00 EC AE 89 ...
```

- `00 07` → 头长 9；`01` → V1；`E0` → 加密+填充+完整性三 flag；`02` → 填充 2 字节；
  `00 EC AE 89` → 完整性值（大端）；密文从第 9 字节开始。
- 来源：`docs/miplay-research.md:473-511`；置信度 A（native `decryptData @0x26a3bc` 与 C# 编解码器双证）。

### 5.2 构造、填充与完整性

| 规则 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 算法 | AES-128-CBC，手工零填充 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:14-18` | A |
| 填充长度 | `paddingLength = 16 - (len % 16)`；**即使已对齐也补整块 16** | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:52`；`docs/miplay-research.md:473-511` | A |
| 填充值 | 零字节 | `docs/miplay-research.md:473-511` | A |
| 完整性算法 | CRC-32/MPEG-2：poly `0x04C11DB7`、init `0xFFFFFFFF`、无 final xor，**对密文**计算 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:28,139-154` | A |
| 线上字节序 | native 写大端 `crc>>24..>>0`；C# 本地累加器结果为字节反转形式，`ComputeNativeWireIntegrityValue = ReverseEndianness(CRC)` | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:161-162`；`docs/miplay-post-auth-official-command-order.md:118-143` | A |
| 解密校验 | `HeaderLength==9`、`Flags==0xE0`、`padding ∈ [1,16]`、密文非空且 16 字节对齐，否则失败 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:92-108` | A |
| 解密流程 | 先验完整性，再 AES-CBC 解密、去零填充、推进 IV 状态 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:110-131` | A |
| C# 头解析开关 | `TryDecodeVersion1` 支持任意 flag 组合（0x40/0x20 可缺省），但 `TryDecryptVersion1` 严格要求三 flag 全置 | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs:20-83`；`src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:92-101` | A |

### 5.3 AES key/IV 材料来源与方向状态机

| 材料 | 类型 | 取法 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| AES key，type 1 | `aesKeyType=1` | `authKey[0 .. len/2)`（前半段，16 字符） | `src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs:48-56`；`docs/miplay-research.md:473-511` | A |
| AES IV，type 1 | `aesIvType=1` | `authKey[0 .. len/2)`（前半段） | 同上 | A |
| AES IV，type 2 | `aesIvType=2` | `authKey[len/2 .. len)`（后半段；奇数长度末字符不用） | 同上 | A |
| 材料不足 | — | key/IV 不足 16 字节时补零后再建 AES-CBC | `docs/miplay-research.md:473-511` | A |
| 独立上下文 | — | native 用同 key/IV 建 **两份** AES-CBC：encrypt 在 `this+0x40`、decrypt 在 `this+0x100`；各自推进自己的 IV，互不影响 | `docs/miplay-research.md:182-190`；`src/DLNACast.Core/MiPlay/MiPlaySafetyDataSessionCipher.cs:3-7` | A |
| 默认双 IV | — | C# 支持 `(key, encryptIv, decryptIv)` 三参构造（同 key、不同 IV） | `src/DLNACast.Core/MiPlay/MiPlaySafetyDataSessionCipher.cs:21-44` | A |
| native 选择 | — | selection `(authKey=1, aesKey=1, aesIv=2)` → key 前半、出站 IV 后半、入站 IV 后半 | `docs/miplay-research.md:124-145`；`src/DLNACast.Core/MiPlay/MiPlayPostAuthSafetyDataCipherProfile.cs:22-36` | A |
| observed S12 入站 | — | 同一 selection 下，S12 **入站** `0x1402` 只有 key 前半 + **IV 前半** 才能解出完整 `cmd/authMsg`；后半 IV 失败 | `docs/miplay-research.md:147-164` | B |
| 出站预推进 | `native-no-reset-outbound-type2` | 先经 `sendCmdPayload` 加密 `0x1402`、`0x1403` 两帧推进出站 CBC，再发业务帧；`SafeForNetworkUse=false` | `src/DLNACast.Core/MiPlay/MiPlayPostAuthSafetyDataCipherProfile.cs:22-36,50-78`；`docs/miplay-post-auth-safetydata-state-boundary.md:112-140` | A/C |
| 两候选不互斥 | — | “native 出站用 type2 IV”与“S12 入站用 type1 IV”可同时成立，若方向/会话阶段/`DealSafetyDone` 状态不同 | `docs/miplay-post-auth-safetydata-state-boundary.md:30-48` | C |

### 5.4 已知明文/密文样本

| 样本 | 端点/上下文 | 长度 | 值 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| S12 首次下发的加密 `0x1402` | local `192.168.10.9:9970`、peer `192.168.10.4:8899`，post-offer | 73 字节负载 | `000701E0021F4C4CB50810D7D40C897EE73090514B08615C41BDAD39751CEEB7CCCD0A6BAC5B6DD2AE5EAC7A82635D5FD69B654537560166E1385F1BD610314059C6A3AF30C1DAE517` | `docs/miplay-research.md:147-153` | B |
| 同上样本的解 | 同上 | — | key=authKey 前半；IV=authKey 前半；解出 OPack `cmd` + JSON `authMsg`（长度 32） | 同上 | B |
| 另一台 S12 的加密 `0x1402` | `0x0036` 含 NUL 分支 | 73 字节负载 | `000701E00200ECAE89F6CB0DD35E2CB4FD408221777435A6E936DFDC3852CD3AA9757CFBE03675611671BF743FA3D6E0D9DBB0091E0A740C140D84A436B97DE4AA88A3252D54B6F1CF` | `docs/miplay-research.md:473-511` | B |
| 心跳容器 | 真 S12 post-auth `0x001a/0x001b` | 25 字节 | V1 头 9、flags `0xE0`、padding `0x10`、CRC 在、加密 payload 16 | `docs/miplay-root-phone-capture-evidence.md:47-93` | B |
| 首帧 `0x0058` 容器 | 官方 17.2.4.1 | 105 字节 | 明文 80 → 9 头 + 96 密文（整块填充） | `docs/miplay-post-auth-official-command-order.md:101-110`；`docs/miplay-root-phone-capture-evidence.md:146-178` | B |
| 本项目 `0x0040` 容器 | LX06 1.94.13 | 73 字节 | 明文 61 / SafetyData 73 / 整帧 82；SHA-256 `29508b1064aaaa901e5de0d9e0b4467b4fcd42a9f334f4bca9f681fc3f0665bd` | `docs/miplay-post-auth-safetydata-state-boundary.md:173-256` | C |
| 本项目 `0x001e` 容器 | post-auth | 25 字节 | 明文 0、密文 25 | `docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49` | C |

### 5.5 出站 IV 候选矩阵（离线合成向量）

合成向量固定为：`authKey=0123456789abcdeffedcba9876543210`、`cmd=0x0040`、`seq=0x0004`；
四者外层均为 `$` 帧 `0x0040 seq 4 payload len 73`，V1 头 `version=1`、`flags=0xe0`、`padding=3`、密文体 64。

| 候选 | key | 出站 IV | 入站 IV | 预推进帧数 | 合成帧 SHA-256 | 是否 network-safe | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `native-selection-symmetric-type2` | 前半 | 后半 | 后半 | 2 | `5c1d648c8cbd65c99b92bd96ef3e666aa648256b2d4ef82350513f6ae2eef21e` | 否 | `docs/miplay-post-auth-safetydata-state-boundary.md:50-82` | C |
| `observed-s12-inbound-symmetric-type1` | 前半 | 前半 | 前半 | 2 | `bd9f769e4a1f866ec3c467e34f5a88edb28ff890053ac896584863ad5ca57d6e` | 否 | 同上 | C |
| `asymmetric-native-outbound-observed-inbound` | 前半 | 后半 | 前半 | 2 | `5c1d...`（与第一行同字节） | 否 | 同上 | C |
| `post-auth-fork-native-selection` | 前半 | 后半 | 后半 | 0 | `ee39934bafff4d66a729b38f7d034c00938f92d6a5f4cd31cb3db970b33a5b26` | 否 | 同上 | C |

真机（2026-07-24，LX06 1.94.13）：
- dry-run `0x0040 seq 4`：明文 61、SafetyData 73、整帧 82；
- 真实会话 `native-no-reset-outbound-type2` 整帧 SHA-256
  `29508b1064aaaa901e5de0d9e0b4467b4fcd42a9f334f4bca9f681fc3f0665bd`；
- 旧 `observed-inbound-promoted-outbound-type1` 整帧 SHA-256
  `41d298788a1a63930b706eb82c55554e756161024032a4148fd75f058948bee7`；
- 两者发送后接收端均无 `0x0041` 并关闭（`docs/miplay-post-auth-safetydata-state-boundary.md:173-256`，C）。

### 5.6 失败候选与边界

| 候选/假设 | 结果 | 来源 | 置信度 |
| --- | --- | --- | --- |
| `aesIvType=2` 后半段 IV 解 S12 入站 `0x1402` | 失败（解不出完整 cmd/authMsg） | `docs/miplay-research.md:155-164` | B（负例） |
| local-first 端点方向派生 authKey | 失败 | 同上 | B（负例） |
| 把“仅入站 workaround”直接当出站加密状态（promoted type1） | 会改变明文/IV 状态，仍失败 | `docs/miplay-post-auth-safetydata-state-boundary.md:30-48,173-214` | C |
| 仅补 IV 差异、不改状态机（no-reset 单发） | 仍失败（无 `0x0041`） | 同上 | C |
| 把 `0x0007` 当作“头总长” | 错误：它是“头长减二”，完整头 9 | `docs/miplay-research.md:153,473-511` | A（已纠正） |
| 用本地 CRC 累加器的自然字节序发 wire | 错误：需字节反转后才等于 native 写出的 `00 EC AE 89` | `docs/miplay-research.md:473-511`；`src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs:161-162` | A（已纠正） |
| 非 type 1 完整性算法 | 未实测（只验证了 integrity=1） | `docs/miplay-research.md:571-578` | C（未验证） |

---

## 6. Lyra 受信任会话材料 与 非 Lyra SessionInfo

### 6.1 Lyra 受信任会话材料（`ProtocolSession`）

| 字段 | 类型 | 生成/含义 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| `wlan0ip` | JSON string | 发送端 Wi-Fi IP | `src/DLNACast.Core/MiPlay/MiPlayLyraSecretKeyCodec.cs:33-36`；`docs/miplay-research.md:422-436` | A |
| `authKey` | JSON string | 受信通道同步的认证密钥材料（type 4） | 同上 | A |
| `streamKey` | JSON string | 媒体流加密 key（type 4，`+0x70`） | 同上 | A |
| `streamIV` | JSON string | 媒体流加密 IV（type 4，`+0x88`） | 同上 | A |
| key 生成 | — | `ProtocolSession.getKey` 用 `UUID.randomUUID().toString().replaceAll("-","")` 复制前 16 字节 UTF-8（16 个小写 hex，第 13 字符为 `4`） | `docs/miplay-research.md:422-436` | A |
| native 存储 | — | `setLyraInfo` 要求四项均为 JSON string，保存到 `CmdSource+0x360/+0x378/+0x390`；`onSessionConnect` 复制到 `SafetyKeyDeal+0x58/+0x70/+0x88` | 同上 | A |
| 能力集变化 | — | Lyra 入口把 `authKeyTypes` 置 bit2、`aesKeyTypes`/`aesIvTypes` 置 bit4 → `3/7/1/5/7` | 同上 | A |
| 进入条件 | — | 仅当设备已有 `lyraDeviceId` 且存在 Lyra 客户端时，`MiPlayAudioService` 才调 `connectCmdSession2` 并传 `ProtocolSession` JSON | `docs/miplay-research.md:422-436` | A |
| 实测可用性 | — | 2026-07-19 只读查询：两台 S12 在 `_mi-connect._udp.local` 均 `lyra=False`；`_lyra-mdns._udp.local` 返回 **0 台** | 同上 | B |
| 第三方可用性 | — | 需要小米受信会话通道（Continuity/IDM）同步的四项材料，本仓库证据链中**未取得**；不能由 mDNS/端口/设备 ID 推导 | `docs/miplay-research.md:422-436`；`docs/miplay-continuity-miplay-audio-channel-profile.md:1-56` | C（阻塞） |

### 6.2 非 Lyra SessionInfo（普通 TCP 控制会话）

native `TCPSession::initTCPSessionInfo @0x1a5320` 在 `SO_ERROR` 检查通过后 `getsockname`/`getpeername`
写入内嵌 `SessionInfo`：

| Offset | Size | 字段 | 写入方式 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| `+0x00` | 16 | 本机 IPv4 | 点分十进制字符串 | `docs/miplay-research.md:438-455` | A |
| `+0x18` | 2 | 本机 TCP 端口 | 网络序转主机序 | 同上 | A |
| `+0x20` | 16 | 对端 IPv4 | 点分十进制字符串 | 同上 | A |
| `+0x38` | 2 | 对端 TCP 端口 | 网络序转主机序 | 同上 | A |

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 构造顺序 | `onSessionConnect @0x1828d0` 按 `+0x20,+0x38,+0x00,+0x18,空串` 构造 `SafetyKeyDeal` | `docs/miplay-research.md:438-455` | A |
| type-1 输入 | `peerIPv4 + decimal(peerPort) + localIPv4 + decimal(localPort)` | `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:37-41`；`src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs:16-29` | A |
| 构造函数存四端点 | SafetyKeyDeal 构造保存 `+0x00/+0x18/+0x20/+0x38` 四项 | `docs/miplay-research.md:477-492` | A |
| C# 双向支持 | `DeriveType1SafetyKey`（peer-first）与 `DeriveType1SafetyKeyForPeerSourceRole`（local-first） | `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:37-53` | A |

### 6.3 两条信任路径的可用性对比

| 维度 | 非 Lyra（端点派生） | Lyra（受信材料） |
| --- | --- | --- |
| 材料来源 | 仅 TCP 四元组（本端/对端 IP+端口） | Continuity/IDM 受信通道同步的 JSON（wlan0ip/authKey/streamKey/streamIV） |
| 第三方能否独立算出 | **能**（无需云凭据） | **不能**（需要小米信任身份/通道） |
| 本项目实测 | 已能用非 Lyra 路径完成 `0x1400–0x1403` 互验 | 未启动（S12 无 Lyra 广播） |
| 来源 | `docs/miplay-research.md:438-455,192-211` | `docs/miplay-research.md:422-436` |
| 置信度 | A/B | C |

---

## 7. 媒体通道：反向 TCP、WFD/RTSP 与校时

### 7.1 谁连谁、端口与三次反向连接

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 控制连接 | 发送端 → 接收端 TCP **8899**（`$` 帧） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:84` | A |
| 媒体连接方向 | **接收端反向连接发送端**的动态媒体端口（`0x0000` 触发） | `docs/miplay-research.md:48-62`；`docs/miplay-real-legacy-source-fresh-session.md:135` | A/B |
| 发送端监听端口 | 本项目实测先监听 **7274**；代码默认 `DefaultMediaPort = 7236` | `docs/miplay-windows-audio-source-transmitter.md:174`；`src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:85` | A/B |
| 反向连接数量 | 播放链路观测到 **3 条**：RTSP 通道、一条未承载数据的连接、一条音频通道 | `docs/miplay-windows-audio-source-transmitter.md:149-478` | C（单次详细抓包） |
| 反向端口实例 | 静音实测：`50256/50260/50262` → 7274；系统环回：`50306/50310/50312` | `docs/miplay-windows-audio-source-transmitter.md:232,300` | C |
| 控制 socket 生命周期 | post-auth 静默时设备主动关 8899；clear 播放流程可维持到 20 秒级 | `docs/miplay-research.md:213-252`；`docs/miplay-windows-audio-source-transmitter.md:316,409` | B |

### 7.2 WFD RTSP 方法序列

| 步骤 | CSeq | 方法/内容 | 关键头/体 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| 1 | 1 | `OPTIONS` ×2（两个 CSeq 1 交换，可任意先到） | `Require: org.wfa.wfd1.0`、`wfd_timer_server_port=<ipv4 数值>:<port>` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:31-61`；`docs/miplay-windows-audio-source-transmitter.md:190` | A/B |
| 2 | 2 | `GET_PARAMETER` | 能力查询体：`wfd_video_formats`/`wfd_audio_codecs`/`wfd_client_rtp_ports`/`wfd_tcp_enable`/`wfd_tcp_multi_session_enable`/`wfd_image_enable`/`wfd_dynamic_video_enable`/`wfd_standby_resume_capability`/`wfd_video_bitrate`/`wfd_current_video_info` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:19-29,94-98` | A |
| 3 | 3 | `SET_PARAMETER`（选择参数） | 选 AAC、`RTP/AVP/TCP;interleaved`、`wfd_presentation_URL`、`mode=play` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:100-115` | A |
| 4 | 4 | `SET_PARAMETER`（触发） | `wfd_trigger_method: SETUP` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:117-121` | A |
| 5 | — | `SETUP` 响应 | `Session`、`Transport` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:123-141` | A |
| 6 | — | `PLAY` 响应 | `Range: npt=now-` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:143-159` | A |
| 7 | 5 | `TIME_OFFSET` 反馈 | 数值为源端单调时钟（微秒） | `docs/miplay-windows-audio-source-transmitter.md:190,325` | B |
| 7' | 6 起 | runtime `TIME_OFFSET` | 后续校时从 CSeq 6 起，串行化到唯一反向 RTSP 连接，3 秒超时 | `src/DLNACast.Core/MiPlay/MiPlayRuntimeTimeOffsetControl.cs:5-47`；`src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspSession.cs:44` | A |
| Ready 门控 | — | 只有 CSeq 5 `TIME_OFFSET` 被 ACK 后才进入 `Ready` | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspSession.cs:7-19,83-140`；`docs/miplay-windows-audio-source-transmitter.md:190` | A/B |
| 响应头 | — | `RTSP/1.0`、`CSeq: %d`、`Content-Length: 0/%d`、`Public: org.wfa.wfd1.0, GET_PARAMETER, SET_PARAMETER`、`Transport: RTP/AVP/MPT;unicast;client_port=%d;server_port=%d;userid=%d` | `docs/miplay-research.md:529-547` | A（native 格式串） |

### 7.3 UDP 校时通道

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 通道存在 | RTSP `wfd_timer_server_port=<ipv4 数值>:<port>` 声明接收端计时源；接收端向发送端 UDP 端口发包 | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:31-61`；`docs/miplay-windows-audio-source-transmitter.md:184,241` | A/B |
| 实测端口 | Windows 侧 UDP 计时响应端口 `36524`；接收端源端口示例 `34994` / `50639` / `33822` | `docs/miplay-windows-audio-source-transmitter.md:241-242,300,494` | C |
| 首包时序 | 静音实测中，反向 TCP 建立、RTSP Ready 后由接收端发出第一包校时（源端口 `34994`） | `docs/miplay-windows-audio-source-transmitter.md:240-242` | C |
| 包结构/长度 | 本项目已读文档**未给出** UDP 校时包逐字节布局（任务提到的“40 字节”在已精读段落中**未见明确记载**） | — | 未验证（缺口） |
| 与 PCR 的关系 | 媒体时钟用 `TIME_OFFSET` 锚定 PCR，见 §8.5；校时包本身不直接携带 PCR | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:38-80` | A/C |

### 7.4 传输模式映射（native `WifiDisplaySource` → `RTPSender`）

| SETUP Transport 串 | 模式值 | 传输 | 默认端口/备注 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| `RTP/AVP/TCP`（+interleaved） | `4` | `TcpInterleaved` | 媒体走同一条 TCP，interleaved 分帧 | `src/DLNACast.Core/MiPlay/MiPlayTransportMode.cs:11`；`src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs:36-39` | A |
| `RTP/AVP/UDP;unicast` | `2` | `Udp` | — | `src/DLNACast.Core/MiPlay/MiPlayTransportMode.cs:10`；`src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs:40-43` | A |
| 旧式 `RTP/AVP;unicast` | `2` | `Udp` | 无端口参数时默认 `19000` | `src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs:16,44-52` | A |
| `RTP/AVP/MPT;unicast` | `5` | `MptKcp` | KCP 参数见 §8.7 | `src/DLNACast.Core/MiPlay/MiPlayTransportMode.cs:12`；`src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs:44-47` | A |
| 未知 | `0` | `Unknown` | — | `src/DLNACast.Core/MiPlay/MiPlayTransportMode.cs:9` | A |

RTSP Transport 解析还支持 `client_port=a-b`（RTP/RTCP 两端口）与 `userid`（`src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs:64-80`，A）。

### 7.5 已实测的播放路径（legacy-clear 8899 + WFD）

| 阶段 | 帧/动作 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 0 | 接收端发 `0x0028` 挑战（seq 由接收端自选） | `docs/miplay-real-legacy-source-fresh-session.md:1-120` | B |
| 1 | 发送端 `0x0036` + `0x0029`（版本 + 挑战应答） | 同上 | B |
| 2 | `0x001e` 空 → 接收端 `0x0037` + `0x001f` 415 字节 | 同上 | B |
| 3 | `0x0058` sourceName（31 字节）→ 接收端 `0x0059` | 同上 | B |
| 4 | `0x0058` `{"isSameAccount":0}`（19 字节）→ `0x0059` | 同上 | B |
| 5 | `0x0034` 空 → `0x0035` 明文 `00 00 00 00 02`（mirrorMode=2） | 同上；`docs/miplay-real-legacy-source-fresh-session.md:52` | B |
| 6 | 状态查询（`0x000e/0x0014/0x001c` 任选顺序） | `docs/miplay-real-legacy-source-fresh-session.md:66-79` | B |
| 7 | `0x0040`（`ref_channel/ref_function/ref_content` JSON）→ 官方 runtime 未见 `0x0041` 但连接不关 | `docs/miplay-post-auth-official-command-order.md:63-78` | B |
| 8 | `0x0000` `wfd://<sender-ip>:<port>?mirrorMode=1\0` | `docs/miplay-real-legacy-source-fresh-session.md:135` | B |
| 9 | 接收端反向 3 条 TCP（RTSP/未用/音频）+ UDP 校时 | `docs/miplay-windows-audio-source-transmitter.md:149-478` | C |
| 10 | RTSP 16 条初始消息 → Ready；媒体 TCP 上 `$`+24-bit 长度+RTP(TS/AAC) | `docs/miplay-windows-audio-source-transmitter.md:174-242` | B |
| 11 | Open 后门控：`0x0004` Pause → `0x0012` SetMediaInfo(180B JSON) → 接收端 `first-audiopcm=1` 通知 → 心跳 → `0x0006` Resume → state=2 | `docs/miplay-windows-audio-source-transmitter.md:440-470` | B |

**已可听验证**：本项目在 LX06 1.94.13 上经 legacy-clear + WFD 路径完成可听播放（README 与
`docs/miplay-windows-audio-source-transmitter.md:532` 的验证段落）；2026-08-07 干净抓包证明用户在音乐已播放
状态下触发播放时，官方顺序是 `0x0040 → 0x0000 → SetMediaInfo → 自动 state=2`，**不含手动 Pause/Resume**
（`docs/miplay-windows-audio-source-transmitter.md:440-470`，B）。

### 7.6 媒体路径的已知失败

| 现象 | 数据 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 20 秒 938 AU 仍无声 | 用户报告；RTSP/计时/媒体/心跳均正常 | `docs/miplay-windows-audio-source-transmitter.md:316-351` | C |
| 时钟偏移 | TIME_OFFSET 9,633,364,443us；首 PCR 866,913,276（90kHz）→ PCR 早 994,709.7us；修正为 TIME_OFFSET-1,000,000us 后仍无声 | 同上 | C |
| Windows 初 PCR 为 0 | 曾导致播放延迟计算错误，已改 | `docs/miplay-windows-audio-source-transmitter.md:333` | C |
| 大 AU 溢出单 RTP 包 | 256kbit VBR 出现超大 AU；音乐表刷新 AU 801 > 720 上限；160kbit 仍有 751 溢出；128kbit 236 AU 无溢出 | 同上 | B |
| 官方发送端对比 | 官方会把大 AU 拆到多个 RTP 包（same-timestamp 分片）；本项目已改为 MF 256kbit + 分片 | 同上 | B |
| 声音失败根因 | 至今未定位（时钟、封装、门控均已逐项排除/修正） | `docs/miplay-windows-audio-source-transmitter.md:532` | 未验证（缺口） |

---

## 8. 媒体封装

### 8.1 AAC-LC 参数与 ADTS 头

| 参数 | 值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 编码 | AAC-LC（MPEG-2 ADTS on PID 0x1100） | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:15-20,29` | A |
| 采样率 | 48,000 Hz（`SampleRate = 48_000`） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:88` | A |
| 位深 | 16 bit（`BitsPerSample = 16`） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:90` | A |
| 声道 | 2（`Channels = 2`） | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:89` | A |
| 码率 | 目标 `256_000` bit/s（`AacBitRate`）；官方流实测约 258 kbit/s | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:87`；`docs/miplay-windows-audio-source-transmitter.md:337-338` | A/B |
| ADTS 头长 | 7 字节（`Length = 7`） | `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:9` | A |
| 固定字节 | `ff f9`（MPEG-2、无 CRC、AAC-LC） | `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:36-37` | A |
| 采样率索引 | 96000→0、48000→3、44100→4、32000→5、24000→6、22050→7、16000→8、11025→10、8000→11 | `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:22-34` | A |
| 逐字节公式 | `byte2=0x40+(freqIdx<<2)`；`byte3=0x80+(len>>11)`；`byte4=(len&0x7ff)>>3`；`byte5=((len&7)<<5)+0x1f`；`byte6=0xfc` | `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:38-42` | A |
| AU 时长 | 1024 样本 = 21.333ms @48kHz；RTP 时间戳步进 **1920**（90kHz） | `docs/miplay-windows-audio-source-transmitter.md:199`；`src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:15-39` | A/B |

### 8.2 MPEG-TS 复用

| 元素 | 值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| TS 包长 | 188 字节 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:94` | A |
| PAT PID | `0x0000` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:24`；`docs/miplay-real-legacy-source-fresh-session.md:135` | A/B |
| PMT PID | `0x0100` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:25`；同上 | A/B |
| PCR PID | `0x1000` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:26`；同上 | A/B |
| AAC PID | `0x1100` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:27`；同上 | A/B |
| program number | 1 | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:28` | A |
| AAC stream type | `0x0f`（ISO/IEC 13818-7 audio） | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:29` | A |
| audio stream id | `0xc0` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:30` | A |
| PES 头 + ADTS 前导 | 每 AU 一个 PES，ADTS 由 16 字节（`PesBytesBeforeAdtsAccessUnit=16`）之后开始 | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:31` | A |
| 节目表刷新位置 | AU 序号 0、10、15、20…（首个带表包 1332 字节，稳定 4-TS 包帧 768 字节） | `docs/miplay-windows-audio-source-transmitter.md:199-232` | B |
| 含 PCR 的首帧 | 含 PCR 时每 AU 先发 PAT/PMT/PCR 三包 | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:83-88` | A |
| PAT/PMT CRC | 标准 CRC-32（MPEG-2） | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:108-146` | A |
| 单 AU 上限 | `maxAULength = (每 RTP 包 TS 数 - (含表?3:0)) * 184 - 16` | `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:33-38` | A |

### 8.3 RTP 封装（媒体 TCP 内）

| 字段 | 值/位置 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 版本 | RTP v2，固定头 12 字节 | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:11,32` | A |
| 首字节 | `0x80` | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:32` | A |
| 第二字节 | `(marker?0x80:0) | 33` —— 载荷类型 **33**（MPEG-TS） | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:33`；`docs/miplay-windows-audio-source-transmitter.md:199` | A/B |
| 序号 | u16 BE，每包 +1 | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:34` | A |
| 时间戳 | u32 BE，90kHz | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:35` | A |
| SSRC | u32 BE，实测 `DEADBEEF` | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:36`；`docs/miplay-windows-audio-source-transmitter.md:199` | A/B |
| 载荷 | 1–7 个完整 188 字节 TS 包（`(1472-12)/188 = 7` 上限） | `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:12-13`；`src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:92-97` | A |
| 最大 RTP 包 | 1472 字节 = 12 头 + 最多 7×188 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:95-97` | A |

### 8.4 TCP 媒体分帧

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 分帧格式 | 每 RTP 包前加 `$` + **24-bit BE** 长度（4 字节头），不是 RTSP 的 4 字节 channel+16-bit 长度，也不是 8899 的 9 字节命令头 | `src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs:4-26` | A |
| 实测 | 完整切歌播放抓包中，音频第三条反向 TCP 使用该格式 | `docs/miplay-real-legacy-source-fresh-session.md:135` | B |
| 媒体与 RTSP 的关系 | 媒体可走独立 TCP（本项目）；RTSP 也可协商 `RTP/AVP/TCP;interleaved`（模式 4）走 RTSP 连接 | `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:100-115`；`docs/miplay-windows-audio-source-transmitter.md:174-242` | A/B |

### 8.5 时间戳与 PCR 时钟

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 媒体时钟 | 90,000 Hz（`ProgramClockRate`） | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:11` | A |
| PCR 模 | `1<<33`（90kHz 计数，约 26.5 小时回绕）；27MHz 路径模 `2^33*300` | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:13-14` | A |
| 平板时间偏移公式 | `TimeOffset = serverNow - firstAudioPTS + playbackDelay` | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:38-56` | A |
| 初始 PCR | `(timeOffset-delay)*90000 % 2^33` | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:58-80` | A |
| 播放延迟估计 | `timeOffset - PCR*1e6/90000` | `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:113-117` | A |
| 播放延迟常量 | 5GHz `800_000us`，其他网络 `1_000_000us` | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:99-100` | A（实现策略） |
| 官方样本 | TIME_OFFSET `9,633,364,443us`；首 PCR `866,913,276`；PCR 早 994,709.7us；修正后锚定 `TIME_OFFSET-1,000,000us` | `docs/miplay-windows-audio-source-transmitter.md:325-342` | C |
| 早期错误 | RTP seq/timestamp/PES PTS 全 0、Windows 初 PCR 为 0 | `docs/miplay-windows-audio-source-transmitter.md:325-333` | C |

### 8.6 KCP/MPT 参数（模式 5，未实测）

| 参数 | 值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| conversation id | `0x1234` | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:9` | A |
| MTU | 1400 | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:10` | A |
| 发送/接收窗口 | 256 / 256 | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:11-12` | A |
| 更新间隔 | 10ms | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:13` | A |
| fast resend | 1 | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:14` | A |
| 最小 RTO | 100ms | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:15` | A |
| nodelay / 关拥塞窗口 | `false` / `true` | `src/DLNACast.Core/MiPlay/MiPlayKcpProfile.cs:16-17` | A |
| 实测 | 未在真机走通 MPT/KCP（本项目走 TCP interleaved） | `docs/miplay-research.md:529-547,571-578` | C |

### 8.7 媒体加密状态（关键结论）

| 场景 | 结论 | 证据 | 置信度 |
| --- | --- | --- | --- |
| 非 Lyra（legacy-clear，本项目可听路径） | 媒体**不加密**：AAC/ADTS 明文 → MPEG-TS → RTP；FFmpeg 可直接从官方 PES 解出 AAC-LC 48kHz stereo | `docs/miplay-windows-audio-source-transmitter.md:337-338`；`docs/miplay-research.md:549-567` | B |
| 官方前 30 个 PES 重组 | ADTS 帧尺寸 689/690/690/689/690；解出约 258kbit/s AAC-LC | `docs/miplay-windows-audio-source-transmitter.md:337-338` | B |
| Lyra 会话 | 在 MPEG-TS **之前**对 AAC/ADTS 完整 16 字节块做 AES-CBC；尾部不足 16 字节不加密；每个 AU 携带加密前 IV | `docs/miplay-research.md:529-547` | B（文档结论；本项目未实测 Lyra） |
| PES/TS 层 | 未见对 PES 或 TS 再做一层 AES 的证据；Lyra 加密发生在 ADTS 帧数据层 | `docs/miplay-research.md:529-547` | C |

### 8.8 码率与体积实测

| 观测 | 数值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 静音 48 AU | 14,868 字节 / 1,024ms（9×768 + 39×204） | `docs/miplay-windows-audio-source-transmitter.md:232` | C |
| 440Hz 测试音 | 96 AU / 84,632 字节 / 2,048ms | 同上 | C |
| MF AAC 256kbit | 5 秒 235 AU，平均 690.4 字节/AU；3 个表刷新单元超单 RTP 上限 | 同上 | C |
| 系统环回（官方可听验证） | 240 AU / 178,868 字节 / 5,120ms；20 秒 938 AU / 550,432 字节 | 同上 | C |
| 单目标实测 | 938 AU / 549,492 字节 / 20,010.7ms；6 次 overrun | 同上 | C |
| 修正时钟运行 | 938 AU / 546,108 字节 / 20,010.7ms | 同上 | C |
| 静音 AU 体积 | 仅 13 字节 | 同上 | C |

---

## 9. 播放状态、控制与设备信息

### 9.1 Open 门控（何时允许发 `0x0000`）

| 门槛 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 前置 | TCP 监听就绪 + UDP 计时器就绪 + RTSP 协商到 `Ready`（CSeq 5 TIME_OFFSET 被 ACK） | `docs/miplay-windows-audio-source-transmitter.md:184-190` | A/B |
| 官方顺序 | `0x0040` → `0x0000`（干净抓包 seq `0x0097`/`0x0098`）；`0x0040` 不是首条业务命令 | `docs/miplay-real-legacy-source-fresh-session.md:135` | B |
| Open 后门控 | 接收端可能要求 `0x0012` SetMediaInfo + `first-audiopcm=1` 通知 + 心跳后再 `0x0006` Resume；1.94.13 抓包不强制要求 `0x0013` ACK | `docs/miplay-windows-audio-source-transmitter.md:440-470` | B |
| 未证伪 | 是否存在“必须等 `0x0041` 才发 `0x0000`”的硬门控：官方 runtime 未见 `0x0041` 但连接不关 | `docs/miplay-post-auth-official-command-order.md:63-78` | C |

### 9.2 播放状态（接收端 `0x0022` 通知）

| 状态/字段 | 观测值 | 含义 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| `state` | `0`→`3`→`2` | 0=空闲、3=媒体信息就绪/待播、2=播放中 | `docs/miplay-windows-audio-source-transmitter.md:440-470`；`docs/miplay-official-post-auth-sequence-live-validation.md:1-129` | B |
| `mode` | `2` | 镜像模式（与 `0x0035 mirrorMode=2` 一致） | `docs/miplay-research.md:113-120,368-370` | B |
| `mediaInfoEx` | 11 字段：id/mAlbum/mArtist/mAudioId/mCoverUrl/mDeviceState/mDuration/mPosition/mTitle/mType/status；`mType=audio`、`mDeviceState=3`、`status=3` | 媒体信息回显 | `docs/miplay-research.md:368-370` | B |
| 回显内容示例 | `Windows` / `System Audio` / duration 20011 / device state 3 | 本项目实测 | `docs/miplay-windows-audio-source-transmitter.md:440-470` | C |
| `first-audiopcm` | `1` | 接收端准备播第一帧 PCM 的信号 | 同上 | B |
| 通知类型编码 | `0x03=Byte`、`0x06=UInt32`、`0x14=String`、`0x16=Object` | 0x0022 负载编码 | `src/DLNACast.Core/MiPlay/MiPlayNotifyPayloadCodec.cs:13-16` | A |

### 9.3 心跳

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 方向 | 双向：`0x001a`（S→R）与 `0x001b`（R→S）均为空 payload | `docs/miplay-research.md:213-252` | A |
| 间隔 | native 默认 5 秒；实测 4,999.827ms | `docs/miplay-windows-audio-source-transmitter.md:449` | A/B |
| post-auth 容器 | 明文空 → V1 密文 **25 字节**（9 头 + 16 密文，padding 2 或 0x10 视样本） | `docs/miplay-root-phone-capture-evidence.md:47-93` | B |
| 维持连接 | 单条心跳不足以维持；需按 5 秒周期持续 | `docs/miplay-research.md:254-267` | C |
| 序号位置 | 心跳与业务命令共用同一 16 位序号分配器 | `docs/miplay-windows-audio-source-transmitter.md:714-773` | A |

### 9.4 暂停/继续/停止/音量

| 命令 | 载荷 | 状态语义 | 实测/静态 | 来源 | 置信度 |
| --- | --- | --- | --- | --- | --- |
| `0x0004` Pause | 空 | 暂停；与 `0x0044 PauseMediaPlayer` 是两个不同族 | 实测（手动暂停，无 ACK，不打断 RTP） | `docs/miplay-real-legacy-source-fresh-session.md:180-240`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B |
| `0x0005` PauseAck | 空 | ACK | 未观测到 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:19` | C |
| `0x0006` Resume | 空 | 继续；Open 门控满足后发，state→2 | 实测 | `docs/miplay-windows-audio-source-transmitter.md:440-470` | B |
| `0x0007` ResumeAck | 空 | ACK | 未观测到 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:21` | C |
| `0x0002` CloseDevice | 未恢复 | 停止/关闭 | 仅常量 | `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:12` | C |
| `0x000C` SetVolume | 裸 4 字节 BE，0..100 | 绝对值音量；与心跳共用 8899 | 实测（logcat 合并值）；`0x000D` ACK 需命令/seq/值全匹配 | `src/DLNACast.Core/MiPlay/MiPlaySetVolumePayloadCodec.cs:12-25`；`docs/miplay-windows-audio-source-transmitter.md:714-773` | B |
| `0x000D` SetVolumeAck | 4 字节 BE | ACK | 静态 | 同上 | A/C |
| `0x000E/0x000F` GetVolume | 空 / 5 字节标量 | 查询 | 实测 25/24 | `docs/miplay-real-legacy-source-fresh-session.md:66` | B |
| `0x0012` SetMediaInfo | JSON（178/180 字节） | 设置媒体信息；ACK（`0x0013`）在解析前立即发 | 实测 + MPAS 静态 | `docs/miplay-windows-audio-source-transmitter.md:440-470`；`docs/miplay-lx06-mpas-receiver-evidence.md:503-632` | A/B |
| `0x0034/0x0035` GetMirrorMode | 空 / 5 字节标量 | 镜像模式（实测 2） | 实测 | `docs/miplay-root-phone-capture-evidence.md:146-178` | B |

### 9.5 设备信息字段

| 来源 | 字段 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| `0x001f` 回包 map | `model`、`romVersion`、`support`、`deviceType`、`miName` 等 20 字段 | 实测 LX06：`model=LX06`、`romVersion=1.94.13`、`support=audio`、`deviceType=4`、`miName=小爱音箱Pro` | `docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` | B |
| `0x001f` 敏感字段 | `accountId`、`bluetoothMac`、`deviceId`、`house_Id`、`roomName`、`room_Id`、`sn`、`miotDid` | 分析时脱敏 | `src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs:129-131` | A |
| `0x0058` 源端信息 | `sourceName`、`mSourceBtMac`、`canAlonePlayCtrl`、`canHeadsetCtrl` | 本项目发送用 | `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:78-88` | A |
| `setLocalDeviceInfo2` | `model`、`romVersion`、`appVersion`（number） | 源端本机信息 | `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:91-101` | A |
| 设备信息可用于什么 | 只能描述接收端/源端属性；`0x001f` **不能**当作源端身份或认证凭据 | `docs/miplay-post-auth-getdeviceinfo-ready-context.md:1-56` | C |

---

## 10. 版本、机型与路线差异

### 10.1 LX06 固件三代证据

| 固件 | 证据形态 | 关键发现 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| **1.74.1** | `mico_all_b9cbb_1.74.1.bin`（HDR1，hardware LX06，build 2021-04-25 23:11:23 +0800，git tag `b9e9b66…`）；SquashFS v4/XZ @0x2b8，bytes 36,993,414，inodes 1,996，files 1,245；Android boot image @36,994,184 | rootfs/ramdisk/kernel 中**无** `SafetyAuth`/`SafetyData`/`MiPlay`/`8899`/`0x1400-0x1403` 字符串；只有 `dlnainit`/`mdplay`/MIOT 凭据；结论：该镜像**不能**证明 8899 SafetyAuth 接收端 | `docs/miplay-s12-firmware-static-evidence.md:1-97`；`docs/miplay-lx06-firmware-receiver-stack.md:1-170` | A（静态） |
| **1.88.51** | mpas/mpap 反汇编 | mpas 含 `_miplay_audio._tcp.local.`（file offset `0x12d058`/VA `0x13d058`）与两条 8899 注册路径（`0x22c3`）；有 `CtrlClient`/`CtrlPipe`/`MiplayServiceCheck`/`Cmd_Auth`/`Cmd_GetDeviceInfo`；有 `0x001e` handler、`0x0040` handler、`0x002e/0x002f` AddMirror 本地发送路径；**无** `SafetyData`/`SafetyAuth`/`SafetyInfo`/`DealSafety`/`CmdSource` 字符串 | `docs/miplay-lx06-mpas-receiver-evidence.md:53-172,256-355,503-632` | A（静态） |
| **1.94.13** | 用户确认的当前固件；真机 wire | 接受 `0x0028/0x0029`、`0x0036/0x0037`、`0x1400/0x1401/0x1402/0x1403` 互验；clear 路径 `0x001e`→`0x001f` 415 字节；post-auth 业务帧（`0x001e`/`0x0058`/`0x0040`/`0x0000`）全部无预期 ACK 关闭 | `docs/miplay-windows-audio-source-transmitter.md:532`；`docs/miplay-lx06-mpas-receiver-evidence.md:843-1027`；`docs/miplay-post-auth-safetydata-state-boundary.md:173-256` | B |

> **常见误判**：`0x0037 = 2.1.5091615\0` / `2.1.4052010\0` 曾被当作 S12 固件版本；文档已更正为
> **控制会话版本帧**，LX06 固件仍以用户确认的 1.94.13 为准（`docs/miplay-research.md:20`，B）。
> 另一误判是把 1.88.51 的 mpas 静态结论外推到 1.94.13——1.88.51 的镜像不能静态证明 1.94.13 的 handler 属主
> （`docs/miplay-fresh-legacy-receiver-bootstrap.md:330-367`，C）。

### 10.2 S12 两台接收端的会话版本

| 设备（旧标签） | 8899 控制会话返回 | 说明 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| `192.168.10.4`（旧标签 7503） | `0x0037 = 2.1.5091615\0` | 不是固件版本；安全 selection 常见 `(1,4,1,1,2)` | `docs/miplay-research.md:20,155-164` | B |
| `192.168.10.7`（旧标签 6333） | `0x0037 = 2.1.4052010\0` | 同上 | 同上 | B |
| 身份更正 | IP 是**观测时端点**：2026-08-07 起 `192.168.10.3=小爱音箱-7503=次卧的小爱音箱 Pro`、`192.168.10.4=小爱音箱-6333=客厅的小爱音箱 Art`；旧 `.4=7503/.7=6333` 标签过期 | 成功可听会话目标是 `.3` | `docs/miplay-research.md:663-677` | B |

### 10.3 Xiaomi 13 Pro / HyperOS OS3.0.313.0 真机抓包

| 观测 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| Root 条件 | SukiSU Ultra v4.1.3，`su` 均 uid=0，`/system/bin/tcpdump` 可用 | `docs/miplay-root-phone-capture-evidence.md:3-17` | A |
| 监听身份 | `/proc/net/tcp` 8899 socket UID 10168=`com.milink.service`；PID 975=`com.milink.service:audio` | 同上 | A |
| passive 假 receiver | 手机对外发 `0x0036 seq 0` `3.1.6030516\0`、有效 `0x0029`、`0x1400 seq 1` offer `aesIvTypes=3/aesKeyTypes=3/authAlgorithmTypes=7/authKeyTypes=1/integrityTypes=1` | `docs/miplay-root-phone-capture-evidence.md:19-45` | B |
| post-auth 中途窗口 | 64 包 / 43 完整帧，流 `192.168.10.20:43720→192.168.10.7:8899`，无 SYN/FIN/RST，首 seq `0x013a` | `docs/miplay-root-phone-capture-evidence.md:95-144` | B |
| 帧表摘要 | 1 `0x0058` 0x013a/105 → 2 `0x001e` 0x013b/25 → 3 `0x0059` 0x013a/25 → 4-5 `0x0058` 0x013c/0x013d 各 41 → 6 `0x001f` 0x013b/425 → 7 `0x0034` 0x013e/25 → 8 `0x0059` 0x013c/25 → 9-12 `0x0058` 0x013f–0x0142 各 41 → 14 `0x0035` 0x013e/25 → 19-20 心跳 → 21 `0x0040` 0x0144/105 → 22-43 心跳 | `docs/miplay-root-phone-capture-evidence.md:95-144` | B |
| 明文续解密 | type-1 authKey peer-first `a565e5251cce7d9995e34b18bb656c33`；AES key 前半 `a565e5251cce7d99`；明文见 §3.2.2/§3.2.3 | `docs/miplay-root-phone-capture-evidence.md:146-178` | B |
| 新版 APK 样本 | `com.milink.service 18.0.0.3.2606041114`，APK SHA-256 `0dfc04fd…ac7a0`，签名 SHA-256 `c9009d01…49025`，`lib/arm64-v8a/libaudiomirror-jni.so` | `docs/miplay-research.md:71-78` | A |
| 12.4.8.13 样本 | `com.milink.service 12.4.8.13`（无 tcpdump，被动 strace 抓包）；`libaudiomirror-jni.so` SHA-256 `DADB0245…200DDF`、`libmirror-jni.so` `35778B2D…10DE` | `docs/miplay-fresh-legacy-receiver-bootstrap.md:173-239` | A |
| 17.2.4.1 样本 | `com.milink.service 17.2.4.1.2606161948`（versionCode 170020401），APK SHA-256 `ABE48100…2FB1C4E`；native 与 18.0.0.3 同一 `sendCmdPayload`/`SafetyDataDeal` 形态 | `docs/miplay-root-phone-capture-evidence.md:237-286` | A |

### 10.4 两条官方源端路线

| 路线 | 触发条件 | wire 表现 | 证据 | 置信度 |
| --- | --- | --- | --- | --- |
| **SafetyAuth/加密路线** | 会话走 `0x1400–0x1403` 互验后 | 所有业务 payload 用 SafetyData V1 包裹（`00 07 01 e0 …`）；`0x0058` 105/41、`0x001e` 25、`0x001f` 425、`0x0040` 105、心跳 25 | `docs/miplay-post-auth-official-command-order.md:63-78`；`docs/miplay-root-phone-capture-evidence.md:95-178` | B |
| **legacy-clear 明文路线** | 对非 Lyra receiver，手机 12.4.8.13 直接发明文 | 不需 SafetyInfo：`0x0036`/`0x0029`/`0x001e`/`0x0058`（31B `{"sourceName":"MI PAD 4\/Plus"}`）/`0x0034`/`0x0035`/`0x0040`/`0x0000` 全明文；接收端只发 `0x0028`（+`0x001f`/`0x0059`） | `docs/miplay-post-auth-official-command-order.md:201-214`；`docs/miplay-real-legacy-source-fresh-session.md:1-245` | B |
| 选择依据 | 接收端按**观测到的 wire 行为**选分支；`0x0037` 是可选版本报告，不是前置 | 同一手机对两台真机都走 clear 路线 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:12-38`；`docs/miplay-post-auth-official-command-order.md:201-214` | B |

### 10.5 IDM / MPAS / libidmsdk 云控差异（小米业务侧身份）

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| mpas 依赖 | 导入 `libidmsdk.so`、`libiotdcm_miplay.so`、`libiotdcm.so`；有 `CtrlClient`/`CtrlPipe`/`MiplayServiceCheck` | `docs/miplay-lx06-mpas-receiver-evidence.md:53-172` | A |
| idmruntime 边界 | 独立 procd；含 `_mi-connect._udp.`、MiPlay audio URN、`appsData=`、`serviceName+serviceType`、`AddAppClient/AddAppServer`、`APP_ATTRIBUTE_ID_APP_AUTH`、`MC_MI_SEC*`；**无** `mpas`/`Cmd_`/`CtrlClient`/`SafetyAuth`/`SafetyData`；未证明交接 8899 | `docs/miplay-lx06-idmruntime-bridge-boundary.md:1-75` | A（静态） |
| libidmservicemgr URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0`；`SMGR_ServiceTypeIds` 顺序 multi-screen-collaboration、micast-tv、miplay-audio、input、handoff、idm-test、notification-local、mihome-hub、milink | `docs/miplay-continuity-miplay-audio-channel-profile.md:1-56`；`docs/miplay-research.md:600-618` | A |
| IDM proto | `IDMService` 字段 serviceId=1/type=2/name=3/endpoint=4/originalServiceId=5/superType=6/appData=7；`IDMAdvertisingResult` status=1/serviceId=2；要求 serverId/serviceUuid/runtime serviceId 与 accepted advertising result | `docs/miplay-idm-runtime-service-id-map.md:1-83` | A |
| CloudCtrl | 表 `app_intent(serviceType TEXT, appid INTEGER, action, extra, PK serviceType)`；`ServiceConfig{serviceTypeId_=1, serviceType_=2}`；可为 (5, URN)，但缺 `AppInfo`/`ServiceName`/runtime serviceId/listener/channel/onSuccess，不足以建立信任通道 | `docs/miplay-cloudctrl-service-config.md:1-75` | A |
| 信任等级 | `sameAccount→16/type1`、`missing/unknown/trustGroup→32/type0`、`sharedAccount→40/type8`、`everyOne→48/type0`；`onConnectionInitiated` 要求 incoming trustLevel ≤ 配置值 | `docs/miplay-continuity-static-networking-service-config.md:1-65` | A |
| 业务身份 | `AppInfo(appId, signature, platformType=1, flags)`；`PackageUtil.getSignature` 取签名证书 SHA-256（大写冒号 hex）；`ServiceName.toMergeString()` 生成 `package:name` 或 `:name` | `docs/miplay-source-identity-context-boundary.md:1-127` | A |
| 交集为 0 | 全 DEX caller 交集：CmdSessionControl/legacy refs 206、Continuity AppInfo refs 29、ServiceName/channel refs 334，三者**交集均为 0** → 当前无法把 Continuity 身份注入旧式 8899 会话 | `docs/miplay-source-identity-context-boundary.md:1-127` | A |
| 结论 | IDM/Continuity 路径存在，但**未证明**可给第三方 sender 用来建立 MiPlay 受信会话；这也是 Lyra 材料不可得的根因 | `docs/miplay-research.md:350-366,549-567` | C（阻塞） |

### 10.6 新澎湃 OS 的 deviceInfo / fresh-legacy 差异（`MiPlayFreshLegacy*`）

| 事实 | 内容 | 来源 | 置信度 |
| --- | --- | --- | --- |
| 新源端链 | `MiPlayAudioService` → `CmdClientCallback.onSuccess` → `CmdSessionControl.onCmdSessionInfo(200001)` → getDeviceInfo → `setLocalDeviceInfo`；与旧版一致 | `docs/miplay-real-legacy-source-fresh-session.md:1-245` | B |
| 12.4.8.13 全新会话 | `0x0028`（16/17 数字挑战）→ `0x0036` `1.0.1123012\0` → `0x0029` 40 hex → `0x001e` 空 → `0x0037` → `0x0058` 31B → `0x001f` 415B → `0x0059` → `0x0058` 19B `{"isSameAccount":0}` → `0x0034` → `0x0059` → `0x0035` `00 00 00 00 02`；无 SafetyInfo/Auth/Data | `docs/miplay-real-legacy-source-fresh-session.md:1-245`；`docs/miplay-fresh-legacy-receiver-bootstrap.md:12-38` | B |
| 假 receiver 实测 | receiver 只发 `0x0028`（seq 0，payload `123456789`）；phone 在未收 `0x001f` 时仍按序推进到 `0x001a` 心跳；证明 `0x0037` 非前置 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:120-171` | B |
| 0x001f 语法 | 24-bit BE body 长 + `[keyLen(1),ASCII key,0x0c,2-byte BE valueLen,UTF-8 value]` 重复 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:40-55` | A（MPAS）+B |
| planner 20 字段 | `deviceId`=profile GUID、`bluetoothMac` 由 GUID 导出、`deviceType=4`、`support=audio`、`channel=center`、`miName` 唯一、`model/ROM=DLNACast.LegacyReceiver/0.1.0`、account/house/room/MIoT/group/serial 空；dry-run 377B payload / 386B 帧 / SHA-256 `C344E8224C2ED699EE4F0EFDBE407821223C34C23D4027F8FAEA131517DD9FB3` | `docs/miplay-fresh-legacy-receiver-bootstrap.md:57-74` | C |
| 0x0059 候选帧 | 空载荷 9 字节，SHA-256 `7E597F917619DF09D1F86173EAF953BB0DE9F06575DB919A67217C645FD242B8` | `docs/miplay-fresh-legacy-receiver-bootstrap.md:330-367` | C |
| 0x0034 预测帧 | `24 00 34 00 04 00 00 00 00`，9 字节，SHA-256 `DDDAFA73414A3B71D7DF04B90FDC20BDDDAE735F852C1125E9BB576223032FD4` | `docs/miplay-fresh-legacy-receiver-bootstrap.md:173-239` | C |
| 新系统差异点 | 新版会先刷 `0x0058` 再等 `0x001f`；`0x0059` 不驱动 Java 回调；`0x0058` 的 `isSameAccount` 值 0 才与抓包哈希一致 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:120-239` | B |

---

## 11. 未解决问题清单（文档明确标为未验证/阻塞）

| # | 问题 | 现状/证据 | 来源 | 置信度 |
| --- | --- | --- | --- | --- |
| 1 | `0x1401 result` 的取值语义、不同固件差异 | 只观测到 `"0"`；早期误读为拒绝，后确认为“继续” | `docs/miplay-research.md:145,571-578` | 未验证 |
| 2 | 五个 type 字段的位含义与可接受组合 | 只验证 `(1,4,1,1,2)` 一种 selection | 同上 | 未验证 |
| 3 | post-auth 后源端静默时设备主动关 8899 | 两台 S12 均复现；原因（超时/状态机/缺 listener）不明 | `docs/miplay-research.md:213-252,571-578` | 未验证 |
| 4 | 单条 `0x001a` 无 `0x001b`、不能维持连接 | 已观测 | `docs/miplay-research.md:254-267` | 未验证 |
| 5 | 两条单发 `0x001e` 均无 `0x001f` | 旧原生与 post-auth 均失败 | `docs/miplay-research.md:269-328`；`docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49` | 未验证 |
| 6 | clear 路径 `0x0058` staged 未发 | 收到 `0x001f` 后才发 `0x0058` 的 staging 未实测 | `docs/miplay-research.md:318-328` | 未验证 |
| 7 | 0x001f handler 属主（1.94.13） | 1.88.51 mpas 不能静态证明 1.94.13 | `docs/miplay-fresh-legacy-receiver-bootstrap.md:330-367` | 未验证 |
| 8 | 非 type 1 完整性算法（CRC32 之外的 integrityTypes） | 未实测 | `docs/miplay-research.md:571-578` | 未验证 |
| 9 | 非小米系统如何建立 Continuity/Lyra 信任身份 | 交集为 0；Lyra 材料不可得 | `docs/miplay-source-identity-context-boundary.md:1-127`；`docs/miplay-research.md:422-436` | 未验证（阻塞） |
| 10 | MPT/KCP（模式 5）未实测 | 仅代码参数 | `docs/miplay-research.md:529-547,571-578` | 未验证 |
| 11 | 状态查询/回连/媒体协商顺序在不同机型上是否固定 | 两台查询顺序不同（A/B 两序） | `docs/miplay-real-legacy-source-fresh-session.md:78-79` | 未验证 |
| 12 | 播放控制（暂停/继续/停止/音量）全链路未走通 | 仅有单命令观测 | `docs/miplay-research.md:571-578` | 未验证 |
| 13 | 低延迟音频/缓冲策略未实测 | 0.8/1.0 秒仅为实现策略常量 | `docs/miplay-research.md:529-547` | 未验证 |
| 14 | 媒体 20 秒 938 AU 仍无声的根因 | 时钟/封装/门控已修正，仍无声 | `docs/miplay-windows-audio-source-transmitter.md:316-351,532` | 未验证 |
| 15 | UDP 校时包结构/长度 | 仅知通道与端口；逐字节布局未见记载 | `docs/miplay-windows-audio-source-transmitter.md:184-242` | 未验证 |
| 16 | 破坏性验证（写配置/改设备状态）未做 | 项目边界 | `docs/miplay-research.md:571-578` | 未验证 |
| 17 | `0x0041`/`0x0001`（疑似 Open ACK，未恢复）/`0x002f` 等 ACK 的真实产物与语义 | 官方 runtime 未抓到 `0x0041` 但连接不关；本项目抓到关闭 | `docs/miplay-post-auth-official-command-order.md:63-78,183` | 未验证 |
| 18 | `0x0059` 之后是否需要更多 ACK 才能推进 | 新系统在 `0x0059` 后直接发 `0x0034` | `docs/miplay-fresh-legacy-receiver-bootstrap.md:120-239` | 未验证 |

---

## 附录 A：文档来源索引

| 文档 | 主要内容 | 本手册引用位置 |
| --- | --- | --- |
| `docs/miplay-research.md` | 总纲：旧式帧、分发、SafetyAuth/SafetyData、Lyra、媒体、未决项（86,883 字节 / 678 行） | §1–§8、§10–§11 |
| `docs/miplay-post-auth-official-command-order.md` | 官方 post-auth 命令顺序与真机 runtime 抓包（214 行） | §3.2、§5、§10.4 |
| `docs/miplay-post-auth-safetydata-state-boundary.md` | SafetyData 状态边界、IV 候选矩阵、dry-run 与真发（277 行） | §3.2.3、§5.3–5.5 |
| `docs/miplay-fresh-legacy-receiver-bootstrap.md` | 新系统 fresh legacy 会话、0x001f 语法、planner（367 行） | §3.2.2、§10.6 |
| `docs/miplay-root-phone-capture-evidence.md` | 手机 root 抓包、43 帧顺序表、续解密（367 行） | §3.2.2、§10.3 |
| `docs/miplay-s12-firmware-static-evidence.md` | S12 1.74.1 固件静态结论（97 行） | §10.1 |
| `docs/miplay-lx06-firmware-receiver-stack.md` | LX06 固件启动/注入/播放桥（170 行） | §1.6、§10.1 |
| `docs/miplay-lx06-mpas-receiver-evidence.md` | mpas 反汇编：分发器、命令 handler、AddMirror、实测（1087 行） | §3、§10.1 |
| `docs/miplay-lx06-idmruntime-bridge-boundary.md` | idmruntime 与 mpas 边界（75 行） | §10.5 |
| `docs/miplay-real-legacy-source-fresh-session.md` | 12.4.8.13 两条 fresh 会话与状态查询（245 行） | §3.2.6、§7.5、§10.4 |
| `docs/miplay-windows-audio-source-transmitter.md` | Windows 源端实现、RTSP/媒体/时钟/音量/声音验证（773 行） | §7–§8、§9 |
| `docs/miplay-mi13p-source-fields.md` | ref_channel/ref_content 枚举与构建链（166 行） | §3.2.3 |
| `docs/miplay-set-play-source-payload-semantics.md` | 0x0040 语义与 ACK 时序（100 行） | §3.2.3 |
| `docs/miplay-post-auth-first-command-candidate-matrix.md` | 首命令候选与禁止项（46 行） | §3.3、§11 |
| `docs/miplay-official-post-auth-sequence-live-validation.md` | 官方顺序的 live 负验证（157 行） | §3.2.2、§4.7 |
| `docs/miplay-post-auth-getdeviceinfo-*.md`（三篇） | getDeviceInfo 只读验证计划/上下文/结果（32/56/49 行） | §3.2.1 |
| `docs/miplay-continuity-miplay-audio-channel-profile.md` | Continuity 音频通道 profile（56 行） | §6.3、§10.5 |
| `docs/miplay-continuity-static-networking-service-config.md` | 静态服务配置与信任等级（65 行） | §10.5 |
| `docs/miplay-source-identity-context-boundary.md` | 身份/上下文边界与交集（127 行） | §10.5 |
| `docs/miplay-idm-*.md`（三篇） | IDM serviceId/advertising/云控（83/99 行等） | §10.5 |
| `docs/miplay-cloudctrl-service-config.md` | CloudCtrl 表结构（75 行） | §10.5 |
| `docs/miplay-business-client-static-evidence.md` | 业务客户端静态证据（91 行） | §1.7 |
| `docs/miplay-java-onsuccess-getdeviceinfo-boundary.md` | Java onSuccess 边界（95 行） | §3.2.1 |
| `docs/miplay-endpoint-found-dispatch.md` | 发现回调边界（88 行） | §1.7 |
| `docs/miplay-real-sender-capture-analysis.md` | 真实 sender 抓包分析（63 行） | §2.1 |

## 附录 B：C# 证据文件索引（节选）

| 文件 | 作用 |
| --- | --- |
| `src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs` | 命令码/端口/AAC/RTSP/缓冲常量总表 |
| `src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs` | `$` 帧编解码 |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyDataCodec.cs` | SafetyData V1 加解密 + CRC |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyDataHeaderCodec.cs` | V1 头解析 |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyDataSessionCipher.cs` | 双向 CBC 状态 |
| `src/DLNACast.Core/MiPlay/MiPlayPostAuthSafetyDataCipherProfile.cs` | post-auth 出站 profile 与候选 |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyKeyDerivation.cs` | authKey/AES 材料派生 |
| `src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs` | 端点四元组与方向 |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyInfoCodec.cs` | offer/selection JSON |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyEnvelopeCodec.cs` | OPack 子集 |
| `src/DLNACast.Core/MiPlay/MiPlaySafetyCommandCodec.cs` | 安全命令封装（ack/cmd） |
| `src/DLNACast.Core/MiPlay/MiPlayLegacySafetyChallengeCodec.cs` | `0x0028/0x0029` 旧式挑战 |
| `src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs` | mDNS TXT/apps/sec |
| `src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs` | appsData 容器 |
| `src/DLNACast.Core/MiPlay/MiPlayLegacyAppData.cs` | appData 端口/Lyra 标志 |
| `src/DLNACast.Core/MiPlay/MiPlayMicoAppData.cs` | `mico.device_id` |
| `src/DLNACast.Core/MiPlay/MiPlayCoapMessageCodec.cs` | CoAP `/32` protobuf |
| `src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs` | `0x001f` map |
| `src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs` | `0x0058` JSON |
| `src/DLNACast.Core/MiPlay/MiPlaySetPlaySourcePayloadCodec.cs` | `0x0040` JSON |
| `src/DLNACast.Core/MiPlay/MiPlayRtspTransport.cs` | RTSP Transport 解析 |
| `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs` | WFD RTSP 消息模板 |
| `src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspSession.cs` | WFD 状态机 |
| `src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs` | ADTS 头 |
| `src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs` | PAT/PMT/PES/TS |
| `src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs` | RTP 封装 |
| `src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs` | 媒体 TCP `$`+24-bit 分帧 |
| `src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs` | 90kHz/PCR/延迟 |
| `src/DLNACast.Core/MiPlay/MiPlaySessionKeys.cs` | Lyra 四键 |
| `src/DLNACast.Core/MiPlay/MiPlayLyraSecretKeyCodec.cs` | Lyra JSON |

---

## 缺口与下一步验证

以下是严格按“**只做只读、可逆、单变量**”原则排序的下一步工作，均来自上述未决项，不引入新假设：

1. **post-auth 连续多帧复现（最高优先）**
   依据官方 runtime 顺序 `0x0058(105) → 0x001e(25) → 0x0058(41) → 0x0058(41) → 0x0034(25) → 0x0040(105)`，
   用**同一出站 CBC 状态**（含 `0x1402`/`0x1403` 预推进两帧）逐帧发送，要求收到同 seq `0x001f`（≥40 字节明文）
   与 `0x0035`（mirrorMode=2）后才发 `0x0040`；若首帧仍被关，记录关闭前的最后入站帧
   （`docs/miplay-post-auth-official-command-order.md:187-199`；C）。
2. **判定 IV/profile 真值**
   在拿到设备对官方顺序的真实响应前，不下“type1 或 type2 唯一正确”的结论；候选矩阵四行均
   `network-safe=no`，只能通过被动抓官方真机（手机 root）出站首帧 + 同会话 S12 入站 `0x1402` 的
   CBC 关系来判定（`docs/miplay-post-auth-safetydata-state-boundary.md:50-82`；C）。
3. **补 UDP 校时包布局**
   抓一次 RTSP `wfd_timer_server_port` 声明后的 UDP 双向包，逐字节标注；任务中提到的“40 字节”在现有
   文档中没有可引用的字段表，必须先补证再写入手册（`docs/miplay-windows-audio-source-transmitter.md:184-242`；未验证）。
4. **legacy-clear 全链路可听回归**
   用 12.4.8.13 同款明文顺序（§10.4）在 LX06 1.94.13 上做一次干净播放，验证
   `0x001e→0x001f→0x0035→0x0040→0x0000→RTSP→AAC` 全链路与 20 秒稳定性；同时把 §8.8 的
   “938 AU 无声”做 A/B（是否与首个 PCR/播放延迟/表刷新位置相关）（`docs/miplay-windows-audio-source-transmitter.md:316-351,532`；C）。
5. **0x0059 / 0x001f ACK 语义补证**
   在假 receiver 上分别回 `0x0059` 空帧（候选 SHA-256 `7E597F91…`）与 `0x001f` 415 字节，观察
   手机是否推进到 `0x0034`/`0x0040`；这是验证“ACk 是否是硬门控”的最小实验
   （`docs/miplay-fresh-legacy-receiver-bootstrap.md:120-239,330-367`；C）。
6. **Lyra 通道可行性**
   先确认是否有任一目标设备广播 `lyra=True`；若没有，Lyra 路线（受信四材料）在本环境不可达，
   应把全部资源集中在非 Lyra 端到端派生（`docs/miplay-research.md:422-436`；C）。
7. **多机型/多固件矩阵**
   当前结论混合了 LX06 1.74.1/1.88.51/1.94.13 与 S12 两台控制版本；下一步应把“固件—命令—ACK—
   状态机”做成显式矩阵，避免把 1.88.51 静态结论外推（§10.1 的误判提示）。



