---
doc_id: miplay-protocol
title: 小米 MiPlay（妙播）协议线级细节
audience: AI agent / 工程师
status: v2
updated: 2026-11-18
confidence: A/B/C/D（见 docs/README.md §0）
primary_evidence: .research/mpfw/docs/miplay-*.md（SUlTlUS/MiPlayForWindows，无 LICENSE 声明）
merged_from: docs/drafts/21-miplay-protocol.md（2026-11-18 合并机制事实）
cross_check: Para-Ecoli/miplay-bridge（CC BY-NC-SA 4.0）、vendor/castfabric（MIT）、FusionPlay-Android（AGPL-3.0-only）
---

# 04 · 小米 MiPlay（妙播）协议

> 结论先行：**MiPlay 不是标准投屏协议，也不是 DLNA**。它是小米“米连（MiConnect）”体系上的一个应用：发现用 `_mi-connect._udp` mDNS + CoAP，控制用 **TCP 8899 私有 `$` 帧**（命令号/序号/长度/OPack-JSON 或 SafetyData 密文），媒体用**反向 WFD RTSP + RTP/MPEG-TS(AAC-LC)**，多设备靠**发送端组时间线 + 40 字节 UDP 校时 + TIME_OFFSET**。小米从未公开线级规范；本章几乎所有结论来自第三方逆向（以 MiPlayForWindows 的公开研究记录为主），并按 A/B/C/D 标注可信度。
>
> **与 AirPlay 最重要的差别**：AirPlay 2 的身份/加密是整套协议强制的（HomeKit 配对 + ChaCha20-Poly1305），而 MiPlay 存在**两条真实并存的路线**：
> - **legacy-clear**：无认证、明文 `$` 帧，真实手机（`com.milink.service 12.4.8.13`）对真实音箱（LX06/S12）就是这么播的——**最短可用路径**；
> - **modern SafetyAuth/SafetyData**：`0x1400–0x1403` 认证 + AES-128-CBC 封装，用于较新的会话/机型，但**不是播放的必要条件**。
> 做接收端/桥接时，正确做法是**按线上观测到的行为选分支**（先看对方第一帧是不是 `0x0028`、有没有 `0x1400`），而不是假设某条路线一定存在。来源：[MP-REV-1 docs/miplay-windows-audio-source-transmitter.md:7-27]、[MP-CAP-5]。
>
> **HyperOS 时代的第三个入口**：较新的 HyperOS 手机（妙播 `com.milink.service` 12.x/18.x）在走 TCP 8899 之前，可能先经 **Lyra/Continuity 通道**（`_lyra-mdns._udp` + KCP(UDP) + `0x21` 通道协商）建立一条受信任隧道，由它把 8899 控制通道的 `authKey/streamKey/streamIV` 交给手机端——“先 Lyra、后 Safety”的两代控制面（§4.9）。它不改变 8899 命令表，只改变“谁先连谁”与密钥来源，接收端两代都要兼容。

## 0. 结论速览（按调研问题组织）

| 调研问题 | MiPlay 的答案 | 置信度 | 详见 |
| --- | --- | --- | --- |
| 设备自动发现 | mDNS `_mi-connect._udp.local`（主）、`_lyra-mdns._udp.local`（Lyra 受信设备）；TXT 含 `apps=[5]`、`sec=2`、`appsData`（多应用二进制容器，内含 `mico.device_id`）；另有 **UDP 5355 单播 DNS-SD**（`_miplay_lan._tcp`，SRV 8899，§2.4；**C 级未验证**——无本仓库/MPFW 独立抓包，见 §9.2 更正 20）；同设备通常同时是 DLNA 设备（SSDP 共存，但 **MiPlay 发现不走 SSDP**，§2.3），可用 UDN/`mico.device_id` 去重。MiConnect 另在 **UDP 56666** 上跑 CoAP 端点 `/32`（protobuf 载荷）。 | B | §2 |
| 控制通道 | **TCP 8899**，私有帧：`'$'(0x24)` + u16 BE 命令 + u16 BE 序号 + u32 BE 长度 + 载荷。载荷可为明文 JSON/OPack 内层，或 SafetyData 加密容器。 | A | §3 |
| 加密解密 | ① legacy 挑战 `0x0028→0x0029`：`key=MD5("0.0.0.0")` 的 hex，`resp=HMAC-SHA1(key, 原始挑战字节)` 的 hex；② 现代 `SafetyAuth`：HMAC(MD5/SHA1/SHA256) 互验；③ `SafetyData v1`：AES-128-CBC（按方向维护 CBC 状态）+ 自定义 CRC32/MPEG-2（大端）+ 头部标志位。密钥材料由 TCP 四元组端点字符串派生（**非** Lyra 时），或来自 Lyra 受信会话的 `authKey/streamKey/streamIV`。 | A/B | §4 |
| 投放协商流程 | legacy-clear：`0x0028`(收) → `0x0036`+`0x0029` → `0x001e` → `0x0037` → `0x0058` → `0x001f`/`0x0059` → `0x0058`(isSameAccount) → `0x0034` → 状态查询(`0x000e/0x0014/0x001c`) → `0x0035`/`0x000f`/`0x001d`/`0x0022` → … → `0x0040` SetPlaySource → `0x006c` SetMirrorKey → `0x0000` Open(wfd://…) → 音箱**反向连**发送端媒体端口做 RTSP → 音频 RTP。现代路线在中间插入 SafetyAuth 互验，之后的官方顺序是 `0x0058 → 0x001e → 0x0059/0x0058 → 0x001f → 0x0034/0x0035 → heartbeat → 0x0040`；HyperOS 手机还可能先走 Lyra/KCP→`0x21` 隧道（§4.9）。 | A/B | §5 |
| 数据格式 | 控制：JSON（多数命令）+ OPack 内层（tag/值类型30）；媒体：**AAC-LC 48kHz/16bit/立体声/256kbps → 7 字节 ADTS → PES → MPEG-TS(188B, PT=33) → RTP → TCP 交织/KCP**；PES 载荷前段按 **AES-128-CBC** 加密（key/IV = `SetMirrorKey` 的 16 ASCII 字节，§6.7，仅 Lyra/SetMirrorKey 路径）；媒体 TCP 帧为 **`'$'`+24-bit BE 长度+payload**（§6.8，更正原 u16 说法）。 | A | §6 |
| 设备类型/能力 | 发现层：TXT `apps`（应用号 5=妙播音频）、`sec`（0/1/2/3）、`flags`、`idHash`、`appsData`（两代布局）；控制层：`0x001e/0x001f` 设备信息 20 字段（model/romVersion/support/deviceType/needLrc/needAblum/needPos/canRevCtrl/canAlonePlayCtrl…）+ `0x0416` 能力更新；`deviceType=4`+`model="Android TV"`+`support=audio` 是已验证的音频接收端组合；协议无公开的统一设备类型枚举（§4.8）。 | A/B | §2、§4.8 |
| 封面/歌词/进度/按键 | **元数据存在且比早期认知丰富**：`0x0012 SetMediaInfo`（JSON，真机键含 `mArtist/mAlbum/mTitle/mDuration/id/mCoverUrl/status/volume/mArt/mSourceName/mDeviceState`）、`0x0014 GetMediaInfo`、`0x0022` 通知（`mode`/`state`/`mediaInfoEx`）；封面可为 URL（`mCoverUrl`）或内联 base64（`mArt`，带屏设备实测 WebP）；歌词只有 `needLrc` 能力位、无传输通道（D）；进度由媒体时间线/`TIME_OFFSET` 驱动，另有 `0x0056 SetPosition`/`0x0010 GetPosition`；按键回传仍无证据（D）（§7）。 | A/B/C/D | §7 |
| 多设备协同 | **发送端是时钟主**：组内共享一条 AAC/PTS 时间线与**组级 `TIME_OFFSET`**、同一 RTP 媒体起点；接收端不独立校时；每 AU 有“全体成员写完才放行”的栅栏；上限 **63 台**；“严格同步”不承诺（LX06 实测“接近但不严格”）（§8）。 | B | §8 |

## 1. 体系与名词

MiPlay（产品名“小米妙播”）在协议上是 **MiConnect（米连）之上的音频投射应用**。第三方逆向（MiPlayForWindows/`miplay-research.md`）能确认的层次：

```text
应用层   小米妙播 App / MediaSession / MiPlayAudioService（com.milink.service:audio）
控制层   TCP 8899 `$` 命令会话（CmdSource/CmdSessionControl）——认证、设备信息、播放源、Open
         └ 两代入口：老设备/PC 直连 8899；HyperOS 手机可先走 Lyra/KCP(UDP 8899)→0x21 通道（§4.9）
发现层   mDNS(_mi-connect._udp / _lyra-mdns._udp) + UDP 5355 单播 DNS-SD(_miplay_lan._tcp)（5355=C/未验证）+ CoAP(56666/32, protobuf)
身份层   IDM / AppAuth / Lyra(Continuity)（受信任设备会话、云控 IDM service-type）
媒体层   反向 WFD RTSP 协商 + RTP/MPEG-TS(AAC-ADTS)，PES 载荷可 AES-CBC（TCP 交织 / UDP / KCP-MPT）
接收端栈 音箱侧 mpas(命令) + mpap(音频)（LX06 固件 1.88.51 静态证据）
```

关键术语：
- **MiConnect / 米连**：小米设备互连底层，负责 mDNS/CoAP 发现、8899 命令会话、IDM 身份、Safety 加密。
- **OPack**：小米自有紧凑 TLV 编码；在 8899 里作为“标签 + 值类型 + 长度 + JSON”的内层封装（§3.2）。
- **SafetyAuth**：`0x1400–0x1403` 四帧互验认证（§4.3）。
- **SafetyData**：认证后所有业务命令的加密容器（v1 头 + AES-128-CBC + CRC32/MPEG-2，§4.6）。
- **Lyra / Continuity**：受信任设备会话，为会话提供 `authKey/streamKey/streamIV`；非小米/未受信设备拿不到，这是第三方发送端的真正门槛（§4.5）。
- **WFD**：Wi-Fi Display；MiPlay 复用其 RTSP 协商与 RTP 媒体封装，但把方向反过来（音箱连发送端，§6）。
- **IDM / MPAS**：IDM 是小米设备管理/身份云控层（`idmruntime`/`libidmsdk`），MPAS 是音箱侧的命令服务（`ServerApp::doMpasCommand`）。
- **TIME_OFFSET**：多设备共享时钟的偏移量（发送端选值，§8）。
- **5355 发现**：小米在 `UDP 5355` 上用传统 DNS-SD 报文做单播应答（`_miplay_lan._tcp`，SRV 端口 8899），与 5353 mDNS 并存（§2.4）。**证据等级 C（未验证）**：本仓库与 MPFW 证据中没有该响应器的实现或抓包，现有细节来自本项目 Python 实现与第三方文档（§2.4、§9.2 更正 20）。
- **Lyra 通道 / `0x21`**：HyperOS 手机的受信任隧道；含 P-256 ECDH、AES-256-GCM、KCP 传输与通道协商，成功后交出 8899 控制通道密钥（§4.9）。
- **SetMirrorKey**：`0x006c` 命令，携带 `streamKey/streamIV/authKey`（各 16 ASCII 字符）；前两者是 PES 载荷 AES 解密密钥/IV，后者用于 WFD RTSP 的 authMsg 校验（§3.5、§6.7）。

引用：`.research/mpfw/docs/miplay-research.md:22-36`、`:69-99`、`:372-382`、`:422-436`、`:529-547`；`.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md:33-126`。

## 2. 设备自动发现

### 2.1 mDNS/DNS-SD

| 服务名 | 用途 | 观测 |
| --- | --- | --- |
| `_mi-connect._udp.local` | MiConnect 主发现服务（音频应用也在此） | 两台小爱音箱 S12 均可被动发现；发送端（MiPlayForWindows）同时**发/查**该服务，因此纯 MiPlay 音箱不经 DLNA 也能被发现。手机（Mi13P）广播/查询该名并在 `appsData` 中声明 app 5。 |
| `_lyra-mdns._udp.local` | Lyra/Continuity 受信任设备发现 | 2026-07-19 在测试网段查询：**0 台设备**；S12 的 `_mi-connect` TXT 里 `lyra=False`。说明 Lyra 是可选/高端路径，不是 MiPlay 播放必需。 |

TXT 记录（S12 实测）：
- `apps=[5]`：应用 5 = 本次 MiPlay 音频研究关联的应用条目；
- `sec=2`：设备声明受保护传输/会话能力（**不代表**匿名控制协议存在）；真机对齐代也可为 `sec=0`，必须按枚举解析（0=None/1=Communication/2=Transport/3=Both，§4.8.1）；
- `appsData`：**多应用二进制容器**，须按应用号提取子块；早期把它整体/固定偏移当端口（`0x0483`→1155/TCP）已被实测否定（1155 与 33540 端口在 S12 上不可用，8899 才可连）；
- `mico.device_id`：与同音箱 SSDP/UPnP UDN 一致（如 `db1ea062-…` ↔ `小爱音箱-6333`），可用于 mDNS 与 DLNA 去重；它**只是归属标识**，不是 Lyra/Continuity 凭据，也不能派生会话密钥。
- MPFW 侧同名 TXT 键的 C# 常量（A）：`version`、`apps`、`flags`（base64）、`idHash`（base64）、`dev`、`sec`、`appsData`（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:47-59`）；`apps` 解析兼容 `[5]` 与 `5` 两种写法（`:82-106`）。

来源：[MP-REV-1 docs/miplay-research.md:22-36]、`src/DLNACast.Core/MiPlay/MiPlayLx06IdmRuntimeBridgeBoundary.cs:91`（常量 `"_mi-connect._udp."`）。

### 2.2 CoAP 发现/查询

MiConnect 在同一网段用 **UDP 56666** 上的 **CoAP** 端点 **`/32`** 收发，载荷为 **protobuf**。MiPlayForWindows 的离线实现含 `MiPlayCoapMessageCodec.cs`；`docs/miplay-continuity-*.md` 记录了 Continuity 查询/监听状态机（DiscoveryListener/DeviceServiceQuery/ChannelListener/NetBus）。

要点：
- CoAP 查询用于“已发现端点 → 设备服务能力”的补全（Continuity DeviceService query），而不是取代 mDNS；
- `deviceInfo`/`appsData` 的同一份元数据在多条通道上以不同编码出现，**不要假设字段在所有固件一致**（见 §4.7 版本差异）。

来源：[MP-REV-1 docs/miplay-research.md:22-36][MP-REV-1 docs/miplay-continuity-device-service-query.md]。

### 2.3 与 DLNA/SSDP 的关系

同一台小米音箱通常同时是 DLNA MediaRenderer（SSDP，`urn:schemas-upnp-org:device:MediaRenderer:1`）。两者**并存但语义不同**：
- DLNA 路径：标准 UPnP AVTransport + PCM/WAV（回退 MP3），延迟由音箱固件缓冲决定，兼容面广；
- MiPlay 路径：私有 8899 + WFD，低延迟、支持多音箱组，但依赖机型/固件。
- 去重键：mDNS `appsData.mico.device_id` == SSDP UDN（§2.1 实测两例）。
- **MiPlay 协议本身不使用 SSDP**：`src/`、`miaird/`、`docs/`、`.handoff/` 中只有 DLNA 的 `ssdp.py`，没有任何 MiPlay 的 SSDP 引用；MPFW 证据只覆盖 5353 mDNS，5355 路线无独立证据（C，见 §2.4）。SSDP 是同一硬件的 DLNA 共存面，不是 MiPlay 的发现通道。

来源：[MP-REV-1 README.md “DLNA 和 MiPlay 的区别”]、`docs/miplay-research.md:31-34`。

### 2.4 UDP 5355 单播 DNS-SD（`_miplay_lan._tcp`，**C 级未验证**）

> **证据等级（C，未验证）**：`.research/mpfw` 全库**没有** 5355/`_miplay_lan._tcp` 响应器实现或抓包；`docs/05-bridge-and-gaps.md:44,65,193` 的说法与下面本项目 `miplay_advertise.py` 的实现细节均属**实现侧/第三方证据**，未经本仓库独立抓包复核。实现时**不要把 5355 当必需项**；只做 5353 mDNS 的接收端在多数机型上仍可被发现。本节保留仅供兼容性参考，全部标 C。

除 5353 mDNS 外，小米手机可能用**传统 DNS-SD 报文**向 `224.0.0.251:5355` 查询 `_miplay_lan._tcp.local`，并期望**单播应答**（实现侧，C）。本项目真机实现（`discovery/miplay_advertise.py`）复刻的应答细节：

| 要素 | 值/行为 | 来源 |
| --- | --- | --- |
| QNAME | `\x0b_miplay_lan\x04_tcp\x05local\x00` | `miplay_advertise.py:27-40` |
| 响应头 | `txid` + flags `0x8400` + **QD=0** + AN=1 + NS=0 + AR=3 | `miplay_advertise.py:41-60` |
| Answer | 1×PTR（服务名→实例名）、SRV（class `0x8001` cache-flush，**端口必须 8899**，target `miplay-<MAC 后 3 字节 hex>.local`）、TXT（`appdata=JSON`，`idhash` 与 mDNS 逐字节一致）、A（标准大端 IPv4） | `miplay_advertise.py:60-84` |
| TTL | 单播响应 10s；组播宣告 60s | `miplay_advertise.py:41` |
| 主动宣告 | 上线时组播 3 轮、间隔 180ms；手机约每 4s 查询一次 | `miplay_advertise.py:87-160` |
| 源地址 | 应答必须从**绑定虚拟音箱 IP 的 socket** 发出（源 IP=虚拟 IP），并用 `IP_MULTICAST_IF`/`IP_ADD_MEMBERSHIP` 绑定该地址 | `miplay_advertise.py:166-193` |

必须遵守的两点工程细节（实现侧，C；未由 MPFW 复核）：
1. **QDCOUNT 必须为 0 且不回显问题段**：回显查询段会让手机端解析错位而丢包（`miplay_advertise.py` 注释）；
2. 5355 与 5353 的 `idhash` 必须**逐字节一致**，否则同一设备会被判成两台（§4.8.1）。

TXT `appdata` 是 JSON（不是 base64/blob）：

```json
{"supportLyra":true,"mac":"AA:BB:CC:DD:EE:FF","ID":<int(MAC[2:6])&0x7FFFFFFF>,"type":3,
 "idhash":"<与 mDNS 一致的 4 字符>","extraAbility":0}
```

其中 `ID = int(MAC[2:6],16) & 0x7FFFFFFF`；`type=3` 在参考实现中申报为 TV（设备分类问题见 §4.8.4）。来源：`src/miair_play/miplay/identity.py:217-234`（真机抓包对齐）、`discovery/miplay_advertise.py:27-84`。

**与 5353 mDNS 的分工（C，未验证）**：5353 负责标准 DNS-SD 服务注册（`_mi-connect._udp`/`_lyra-mdns._udp` 的 SRV/TXT/A，见 §2.1）；5355（若手机确实使用）可能是小米定制发现通道，承担“在不在、控制端口是多少、身份 idhash 是什么”的补充。真实手机是否两条都用**未经独立抓包验证**；接收端先只答 5353 即可工作。

### 2.5 `appsData` 两代布局与 `_lyra-mdns` 长 blob

`appsData`/`AppData` 是 mDNS TXT 里的**二进制容器**（base64 传输），至少存在两代布局，不要按固定偏移解析：

| 代际 | 布局 | 观测来源 |
| --- | --- | --- |
| 第一代（CastFabric 通用实现） | `b"\x81\x00"` + len(1) + payload；payload = `u16(1155)` + `u16(control_port)` + `digest[0]&0xFC\|0x02` + `digest[1:6]` + 24×0 + JSON `{"mico":{"device_id":"<uuid>"}}`；整块 base64 | `vendor/castfabric/miair/miplay/mdns.py:30-62`（MIT） |
| 第二代（真机对齐） | 104B = `b"\x01\x66"` + payload(102B)：`u16(8899 控制端口)` + mac(6) + `b"\x00\x00\x01\x9f\x47\x04\x9b\xa4"` + 8×0 + `b"\x01"` + mico JSON（模板含换行/制表） | `src/miair_play/miplay/identity.py:26-29, 63-72` |
| `_lyra-mdns._udp` | ≈196B：`b"\x00\x40\x05"` + device_id(4B) + `LYRA_MID`（`00 02 01 04 0a 03 01 ee 15 01 01 40 02`）+ len+显示名 + `0x24`+len+`{"wlanMac":"…"}` + `0x24`+len+内嵌 appsData payload；整块 base64 后按**第一段固定 240 个 b64 字符**拆成多条 `AppData=` | `src/miair_play/miplay/identity.py:31-34, 75-94, 178-198` |

配套 TXT（真机对齐，第二代）：`version=196608`、`apps=[5]`、`flags=AA==`、`dev=4`、`sec=0`、`name`、`idHash`（4 字符，**不能由 MAC/UUID 推导**，本地随机但 mDNS/5355 必须一致）、`mac=base64(mac[0:3])+base64(mac[3:6])`、`MediumType=256`、`DebugInfo={msg:reply, ifname:wlan0, v4:<混淆 IP>}`。注册的 SRV 端口：`_mi-connect._udp`=56666、`_lyra-mdns._udp`=5353（本项目）/**56666（真机观察到的 SRV 值）**（`miplay_advertise.py:24-25, 238-263`）。

> **解析建议**：容器头是位图/长度前缀，按“先读长度再消费”的通用 TLV 解析（C# `MiPlayMdnsAppData` 即按 app slot 位图消费，未知 slot 也必须吃掉长度）；`mico.device_id` 才是跨协议去重键（等于 DLNA UDN），`u16(1155)` 是应用/业务标识而**不是**端口（见 §9.2 更正 1）。

**MPFW 侧位级格式（A，与上面两代实现互为参照）**：
- `appsData` base64 解码后：头字节 bit0–bit6 依次表示 app slot 0–6 是否有数据，bit7=1 表示头继续到下一字节（更高 slot）；随后按 slot 顺序，每个**存在的** slot 跟 `len(1) + payload`；未识别 slot 的数据也必须消费长度，否则后续错位，且必须恰好耗尽（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs:4-6,37-105`）。
- app5 payload：前 2 字节大端是**命令端口字段**（codec 命名 `controlPort=BE16`，样本 1155），第 25 字节 `data[24]==1` 表示支持 Lyra；其后可含 JSON 后缀（从首个 `{` 起），JSON 内 `root.mico.device_id` 即设备身份（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacyAppData.cs:10-21`、`MiPlayMicoAppData.cs:36-57`）。
- **端口字段存在 ≠ 可用**：1155/33540 在两台 S12 上均不可连，控制一律走 8899（`.research/mpfw/docs/miplay-research.md:16-20`，B）。

来源：[MP-REV-1] `src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs`、`MiPlayMdnsCapabilities.cs`、`MiPlayMdnsMessageParser.cs`；本项目真机实现 `src/miair_play/miplay/identity.py`、`discovery/miplay_advertise.py`。

## 3. 控制通道：TCP 8899

### 3.1 帧格式（旧式 `$` 帧，已静态确认 + 真机验证）

原生 `CmdSource::getCmdData`（虚拟地址 `0x17b23c`）与 C# `MiPlayCommandFrameCodec` 一致：

```text
offset  size  内容
0       1     0x24 ('$')            魔数
1       2     命令号，u16 big-endian
3       2     序号，u16 big-endian   （同一次请求/应答共享序号，双向各自递增）
5       4     负载长度，u32 big-endian
9       n     负载（JSON / OPack 内层 / SafetyData 容器 / 原始字节）
```

- **序号的分配**：每端维护自己的序号计数器；应答沿用请求序号（如 `0x0028` 用对端 seq，`0x0029` 回同一 seq）。发送端内部 `CmdSource +0x2c0` 保存并递增。
- **长度是负载长度**，不含 9 字节头；实现里对长度必须做严格上界校验（对端可能发异常帧）。
- 设备可能**先发帧**（server-first）：连接 8899 后，音箱先发 `0x0028` 挑战，而不是等发送端先说话。

来源：[MP-REV-1 docs/miplay-research.md:46-67]；`src/DLNACast.Core/MiPlay/MiPlayCommandFrameCodec.cs`。

### 3.2 OPack 内层（现代安全命令的封装）

安全命令**不是**把 JSON 直接塞进 `$` 帧，而是先构造 OPack 内层：

```text
tagLength    (u8)                 // 标签文本长度
tag          (UTF-8)              // "cmd" 或 "ack"，本次固定 3 字节
valueType    (u8)                 // 30(0x1e) = JSON 字符串
payloadLen   (u32 big-endian)     // JSON 字节长度
payload      (JSON UTF-8)
```

- `cmd` 开头 = `03 63 6d 64 1e`，`ack` 开头 = `03 61 63 6b 1e`；
- `OPackBuf::packString` 只复制原始字符串字节，**不写长度字段**，所以首字节就是标签自身长度；
- `0x1401`/`0x1403` 用 `ack`，其余安全命令用 `cmd`；
- 其它值类型的长度形式存在（`ParseDataMsg` 支持），但安全命令实测只用类型 30。

来源：[MP-REV-1 docs/miplay-research.md:372-382]；`MiPlaySafetyEnvelopeCodec.cs`、`MiPlaySafetyCommandCodec.cs`。

### 3.3 命令表（已恢复命令号）

方向约定：`S→R` 发送端→接收端（音箱），`R→S` 反之。`seq` 均指该方向链路上的序号。证据状态：**实测**=真机双向收发验证；**静态**=固件/APK 反汇编；**推断**=结构推断未验证。

| 命令 | 名称 | 方向 | 载荷/语义 | 证据 |
| --- | --- | --- | --- | --- |
| `0x0000` | `Open` / `OpenDevice` | S→R | `wfd://<sender-ip>:<dyn-port>?mirrorMode=<n>`（ASCII，**尾部必须带 NUL**；命令号 0）。触发音箱反向连媒体端口。 | 静态 + 真机播放验证（A/B） |
| `0x0002` | `Close` | S→R | 空载荷；结束会话/关闭播放源。 | 静态（A，castfabric 命令表） |
| `0x0003` | `Close_Ack` | R→S | 未恢复 | 静态（A，`MiPlayProtocolConstants.cs:13`） |
| `0x0004`/`0x0005` | `Pause` / `_Ack` | S→R / R→S | 暂停；Ack 可空。 | 静态（A） |
| `0x0006`/`0x0007` | `Resume` / `_Ack` | S→R / R→S | 继续播放；Ack 可空。 | 静态（A） |
| `0x000c`/`0x000d` | `SetVolume` / `_Ack` | S→R / R→S | 4 字节大端 0–100。 | 静态（A） |
| `0x000e`/`0x000f` | `GetVolume` / `_Ack`（真机亦作状态标量查询） | S→R / R→S | 空载荷查询；应答为“标签 `0` + u32 BE 标量”（五字节标量码）。同一会话中 `0x000f` 回卷。 | 实测（B）+ 静态（A） |
| `0x0010`/`0x0011` | `GetPosition` / `_Ack` | S→R / R→S | 播放进度查询/应答；应答载荷语义未公开、真机未观测到应答。 | 静态（A）/语义 C |
| `0x0012`/`0x0013` | `SetMediaInfo` / `_Ack` | S→R / R→S | JSON 媒体信息（见 §7.2）；Ack 可空。 | 静态（A） |
| `0x0014`/`0x0015` | `GetMediaInfo` / `_Ack` | S→R / R→S | 与 `0x000e` 同族查询；真机应答语义未逐一确认。 | 实测（B/C）+ 静态（A） |
| `0x001a`/`0x001b` | heartbeat 保活/应答 | S→R / R→S | 空载荷；长连接保活（手机会话可持续到 seq `0x014f`）。未收到 `0x001b` 时行为未完全确认。 | 实测（B） |
| `0x001c`/`0x001d` | `GetState` / `_Ack` | S→R / R→S | 播放状态查询；Ack 为五字节标量（`2`=已起播）。 | 实测（B）+ 静态（A） |
| `0x001e` | `GetDeviceInfo` | S→R | 空载荷（legacy-clear 空明文；SafetyData 会话里是空明文封装）。 | 实测（A） |
| `0x001f` | `GetDeviceInfo_Ack` | R→S | 设备信息 map：legacy-clear 实测 **415 字节**，含 `model=LX06`、`romVersion=1.94.13`、`support=audio`；SafetyData 会话中为 425 字节封装（明文为 OPack 风格 map）。 | 实测（A） |
| `0x0022` | media-info 通知 | R→S | 标签式通知：`mode`=3 类型、值 `2`（`04 6d 6f 64 65 03 02`）；后续含 `mediaInfo`、`state=3` 等通知。 | 实测（B） |
| `0x0028` | legacy 认证挑战 | R→S（server-first） | 16–17 位十进制 ASCII 字符串原始挑战字节（非 JSON/OPack）。 | 实测（A） |
| `0x0029` | legacy 认证应答 | S→R | 同序号的 `HMAC-SHA1(legacyKey, rawChallenge)` 小写 hex（40 字符 ASCII）。 | 实测（A） |
| `0x002e`/`0x002f` | `AddMirror` / `_Ack` | S→R / R→S | 镜像/附加输出请求；`0x002e` 方向与是否接受取决于 master/slave 角色门。 | 静态 + 负面实测（B/C） |
| `0x0034`/`0x0035` | `GetMirrorMode` / `_Ack` | S→R / R→S | 空载荷 → 值类型 0 大端 u32（官方抓包 Ack = `00 00 00 00 02`，mode=2）。 | 实测（A） |
| `0x0036`/`0x0037` | 原生控制会话版本 / `_Ack` | S→R / R→S | `0x0036` 负载 12 字节 = ASCII 版本 + NUL（如 `1.0.1123012\0`、`3.1.6030516\0`）；`0x0037` 回设备侧版本（如 `2.1.5091615\0`、`2.1.4052010\0`）。 | 实测（A） |
| `0x0040`/`0x0041` | `SetPlaySource` / `_Ack` | S→R / R→S | JSON 播放源上下文：官方真机为 `{"ref_channel":"controlcenter","ref_function":"single_room","ref_content":"music_qq"}`；早期猜测 `playpage` 等不是官方 payload。`0x0041` 在多组实测中**未**出现。 | 实测（A/B） |
| `0x0042` | `StartMediaPlayer`（大命令族，**≠**`0x0004`） | S→R | 未恢复 | 静态（mpas 命令名，A/C） |
| `0x0044` | `PauseMediaPlayer`（大命令族，**≠**`0x0004`） | S→R | 未恢复 | 静态（A/C） |
| `0x0046` | `ResumeMediaPlayer`（大命令族，**≠**`0x0006`） | S→R | 未恢复 | 静态（A/C） |
| `0x0056`/`0x0057` | `SetPosition` / `_Ack` | S→R / R→S | 位置同步；真机播放中**每秒**出现一次（A），载荷为整型位置但单位/语义未公开（C）；接收端仅回 Ack（`control.py:424-442`）。 | 实测（A）+ 语义 C |
| `0x005e`/`0x005f` | `SetMediaState` / `_Ack` | S→R / R→S | 媒体状态同步；本项目实现仅回 Ack（`control.py:385-386`）；官方真机抓包中未独立观察到。 | 静态（A）/真机 C/D |
| `0x0058`/`0x0059` | `SetLocalDeviceInfo` / `_Ack` | S→R / R→S | 源身份/能力 JSON：`{"sourceName":"Xiaomi 13 Pro","mSourceBtMac":"<32位大写MD5>"}`（80B 明文，SafetyData 后 105B 容器）、`{"canAlonePlayCtrl":"1"}`、`{"alonePlayCapacity":"1"}`、`{"isSameAccount":0}`；`0x0059` 常为空 Ack。 | 实测（A） |
| `0x005a` | 内部 `Cmd_SetPlaySource` 实际发送码（**≠**`0x0040`） | 内部 | helper `0x74510` 打印 `Cmd_SetPlaySource` 却发 `0x005a`（mpas 1.88.51） | 静态（A） |
| `0x006c`/`0x006d` | `SetMirrorKey` / `_Ack` | S→R / R→S | JSON `{"streamKey","streamIV","authKey"}`（各 16 字符小写 hex ASCII）；Ack 载荷 `b"\x00"`。是**媒体 PES 解密密钥**与 WFD `authMsg` 密钥的来源（§3.5）。 | 实测（A） |
| `0x0416`/`0x0417` | `SourceCapabilityUpdate` / `_Ack` | S→R / R→S | 源能力更新；真机只观察到 41B 上行帧（seq 连号）且接收端**只记录不回应**（`0x0417` 未见）；载荷语义未公开。 | 实测（A）+ 语义 C |
| `0x1400` | `SafetyInfo` offer | S→R | JSON：`{"authKeyTypes","authAlgorithmTypes","integrityTypes","aesKeyTypes","aesIvTypes"}`（十进制字符串）。原生默认 `1/7/1/1/3`；Lyra 入口提升为 `3/7/1/5/7`。 | 实测（A） |
| `0x1401` | `SafetyInfo_Ack` | R→S | JSON：`{"result","authKeyType","authAlgorithmType","integrityType","aesKeyType","aesIvType"}`；S12 实测 `result="0"` + `(1,4,1,1,2)`，且 `result=0` 后仍继续发 `0x1402`。 | 实测（A） |
| `0x1402` | `SafetyAuth` challenge | 双向（互验） | JSON `{"authMsg":"<MD5(微秒时间戳十进制)>"}`；外层可用 SafetyData 加密；值类型 30。 | 实测（A） |
| `0x1403` | `SafetyAuth_Ack` | 双向（互验） | JSON `{"result":"1","authMsgAck":"<HMAC(alg, localAuthMsg, mAuthKey)>"}`；算法号 `1=MD5, 2=SHA-1, 4=SHA-256`，hex 小写。 | 实测（A） |
| `0x1400..0x1403` | 现代 Safety 家族（在 IDM/AppAuth 视角另有 `0x1400-0x1403` 用途） | — | 见 §4.3；注意与上文 SafetyInfo/Auth 同号段，语义由会话状态区分。 | 静态（B/C） |

补充规则：
- **很多“命令”是成对的 Request/Ack**（`0x001e/0x001f`、`0x0034/0x0035`、`0x0040/0x0041`、`0x002e/0x002f`、`0x0058/0x0059`）；但 Ack **不一定立即返回**，且官方发送端并**不等待** `0x0041` 就继续 heartbeat（`miplay-post-auth-official-command-order.md:78-81`）。实现不能把“缺 Ack”当失败。
- 状态查询族 `0x000e/0x0014/0x001c` 的**相对顺序在同一时刻的两台真实会话中不同**（一台 `0x000e,0x0014,0x001c`，另一台 `0x000e,0x001c,0x0014`），因此顺序**不是协议门控**。
- 负载编码三态：明文 JSON、OPack 内层（§3.2）、SafetyData 容器（§4.6）。判断方式：看帧内首字节/头部（`0x24` 之后是否 `00 07 01` 之类）。
- **命令号来源双证**：除真机抓包（MPFW 侧）外，本仓库第三方库 `vendor/castfabric/miair/miplay/protocol.py:25-66` 独立给出一份完整命令表（OPEN/CLOSE/PAUSE/RESUME/SET_VOLUME/GET_VOLUME/GET_POSITION/SET_MEDIA_INFO/GET_MEDIA_INFO/HEARTBEAT/GET_STATE/GET_DEVICE_INFO/NOTIFY/LEGACY_CHALLENGE/ADD_MIRROR/GET_MIRROR_MODE/SOURCE_VERSION/SET_PLAY_SOURCE/SET_LOCAL_DEVICE_INFO/SOURCE_CAPABILITY_UPDATE/SAFETY_INFO/SAFETY_AUTH），与本表逐项一致（A）。因此“命令号未知”只适用于少数未列出者；**但官方 HyperOS 真机是否真的用这些命令驱动暂停/续播/进度仍属 C/D**（MPFW 真机抓包里未观察到 `0x0004/0x0006/0x0010/0x0012` 的实际收发）。
- **`0x0000` Open 的载荷必须带尾部 NUL**：官方真机抓包中 Open 载荷为 `wfd://…?mirrorMode=1\0`；`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md:137-138` 明确“required trailing NUL”（B）。
- **`0x001f` 载荷语法**：3 字节大端 body 长度 + 重复条目 `keyLen(1) | ASCII key | 0x0c | valueLen(2 BE) | UTF-8 value`；敏感字段 `accountId/bluetoothMac/deviceId/house_Id/miotDid/roomName/room_Id/sn`（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs:6-15,129-131`，A）。
- **`0x0058` 载荷四变体**（A）：① 源身份 `{"sourceName":…,"mSourceBtMac":…}`（蓝牙 MAC 去冒号→大写→MD5 得 32 hex，空则空串；可选 `canAlonePlayCtrl` 默认 `"0"`、`canHeadsetCtrl` 固定 `"1"`；JSON 内 `/` 转义为 `\/`）；② `setLocalDeviceInfo2`：`model/romVersion/appVersion`（appVersion 为 number）；③ `{"canAlonePlayCtrl":"1"}` / `{"alonePlayCapacity":"1"}`；④ `{"isSameAccount":0}`（数字，非字符串）（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:19-31,78-160`、`.../miplay-research.md:295-310`）。
- **`0x0022` 的值类型**：`0x03`=Byte（后接 1 字节）、`0x06`=UInt32、`0x14`=String、`0x16`=Object（后接 u32 BE 长度，再按字段重复）（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayNotifyPayloadCodec.cs:13-16,32-103`，A）。

来源：[MP-REV-1 docs/miplay-post-auth-official-command-order.md:39-143]、`docs/miplay-research.md:81-99`、`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:32-72`、`docs/miplay-lx06-mpas-receiver-evidence.md:256-317`；命令表交叉来源：`vendor/castfabric/miair/miplay/protocol.py:25-66`、`docs/drafts/30-local-evidence.md` §4.2。

### 3.4 序号、心跳与连接生命周期

- **心跳**：`0x001a`（S→R）→ `0x001b`（R→S）；实测官方手机会话中长期存在，seq 连续增长。
- **静默断开**：源端认证完成后**保持静默**会被设备主动断开（互验实验观察）；LX06 `1.88.51` 原生的阈值已恢复：`0x001A` 心跳每 **5 s** 发送、**15 s** 无活动判死、**1 s** 检查周期（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:541-597`，A）；单音箱与共享组路径一致。
- **连接超时**：实现侧常见 5s 建连超时（MiPlayForWindows）；设备侧行为随固件不同。
- **序号不连续**：不要假设递增无跳变；以“同序号匹配”为准。

来源：[MP-REV-1 docs/miplay-research.md:575-578]、`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:269`。

### 3.5 媒体密钥：`SetMirrorKey`（`0x006c`）

`0x006c` 是控制面与媒体面之间的“密钥交接点”，真机在 `0x0040 SetPlaySource` 之后、`0x0000 Open` 之前发送（A）：

```json
{"streamKey":"90f98a7b39b04cac","streamIV":"3dca386dd7684dcc","authKey":"3fbc57002be549a7"}
```

| 字段 | 用途 | 证据 |
| --- | --- | --- |
| `streamKey` | PES 载荷 AES-128-CBC 的 **key**（取 16 字符的 ASCII 字节，**不做 hex 解码**） | 真机样本 + `miplay/media.py:178-339`（A） |
| `streamIV` | PES 解密的**初始 IV**（同样 16 ASCII 字节，作 CBC 初始向量）；每次投送随机化 | 同上（A） |
| `authKey` | WFD RTSP `OPTIONS` 挑战应答的 HMAC-SHA256 密钥（`authMsgAck`），见 §6.5 | 真机互通（A） |

实现要点：
- Ack `0x006d` 载荷是单字节 `0x00`；
- 载荷在 modern Safety 会话中由 SafetyData 包裹（wire 头部 `00 07 01 e0 …`），在 legacy-clear 会话中是明文 JSON（C）；
- **换密钥 = 换流**：收到新的 `SetMirrorKey`/`Open` 必须重置 PES 解密的 CBC 游标（`receiver.py` 在 `SET_MIRROR_KEY` 时调用 `decryptor.reset()`）；
- 同一组密钥也会经 Lyra 的 UDP 8899 `cmd5` 认证 JSON 交给手机（§4.9），两处值一致。

来源：`.handoff/attachments/p2-open-mirrorkey-evidence.md`（真机，A）、`src/miair_play/miplay/control.py:355-380`、`miplay/media.py:178-339`、`lyra/protocol.py:625-710`。

## 4. 认证与加密

### 4.1 两条路线总览

| 路线 | 触发特征 | 认证 | 业务载荷 | 真机可用性 |
| --- | --- | --- | --- | --- |
| **legacy-clear** | 设备先发 `0x0028`；发送端**不发** `0x1400`；后续全是明文 `$`+JSON | 仅 `0x0028→0x0029` 旧的 HMAC-SHA1 挑战应答 | 明文（可含 OPack？实测为 JSON/原始字节） | **已用于真实播放**（`com.milink.service 12.4.8.13` → LX06/S12，2026-08-07 抓包 + LX06 出声） |
| **modern SafetyAuth** | 发送端发 `0x1400` offer；或会话已 Lyra 受信 | `0x1400–0x1403` 互验 + HMAC | `SafetyData v1` 加密容器 | 认证层已互验通过；官方顺序可复现；但**不是**播放必需 |

**关键工程结论**（`miplay-windows-audio-source-transmitter.md:7-27`）：被动 syscall 抓包证明真实手机对真实音箱完成基本发送端 bootstrap **完全使用 legacy-clear `$` 帧**，不发 `0x1400..0x1403`、不用 SafetyData。两台真实音箱都正常返回设备信息、本地设备信息确认、mirror mode、音量、状态、media-info 通知和长心跳。因此 **legacy-clear 是第三方发送端的最短路径**；现代分支只是兼容目标。

### 4.2 legacy 挑战：`0x0028 → 0x0029`（A 级）

服务端（音箱）先发 `0x0028`，载荷是 **16–17 位十进制 ASCII** 的原始挑战字节（如 `6399403323514405`）。发送端计算：

```text
legacyKey = lowercaseHex( MD5( UTF-8("0.0.0.0") ) )       // 32 个 hex 字符
response  = lowercaseHex( HMAC-SHA1( key=UTF-8(legacyKey),
                                     msg=rawChallengeBytes ) )   // 40 个 hex 字符
```

再以**相同 16 位序号**发 `0x0029`，载荷为 `response` 的 ASCII 文本。若当前会话已有 `SafetyKeyDeal`，同一分支会紧接着 `sendSafetyInfo`（`0x1400`）——即“旧挑战之后进入现代安全协商”。

真机实测（S12，2026-07-19）：

| 设备 | 挑战（`0x0028`） | 应答（`0x0029`） | 随后收到 |
| --- | --- | --- | --- |
| `192.168.10.4` | `6399403323514405`，seq `0x00F7` | `1bf4ec8cd0686ec6f9f57729e453ef75907fc68e` | `0x0022`，seq `0x00F8`，`04 6d 6f 64 65 03 02`（mode=2） |
| `192.168.10.7` | `15056381675087147`，seq `0x009B` | `c32613f30b7ac82d45f59af376acf6c879dc2d30` | 同上 |

离线示例：挑战 `legacy-challenge` → 应答 `1bfbbecf1244c16add4362959aa0ccc7b6e8a0c4`（用于单测）。

注意：`0x0029` 的响应被接受只证明旧式握手可用，**不等于**现代信任通道建立；后续是否推进取决于对端是否继续现代流程。

来源：[MP-REV-1 docs/miplay-research.md:100-122]、`MiPlayLegacySafetyChallengeCodec`。

### 4.3 现代 SafetyAuth：`0x1400–0x1403`（A 级）

**原生认证状态机**（`CmdSource::onRecvCmd` 反汇编）：

```text
收到 0x1401 → dealSafetyInfoAck：解析/校验选择 → genAuthKey / genAesKey / genAesIv
            → 创建 SafetyDataDeal(encrypt=true, integrityType, aesKey, aesIv) → 存 +0x3c0
            成功(返回 0) → sendSafetyAuth()：发本端 0x1402（加密）
收到 0x1402 → dealSafetyAuth：对 peer authMsg 算 HMAC → 发 0x1403
收到 0x1403 → dealSafetyAuthAck：校验 authMsgAck 与 result=="1" → 成功后 DealSafetyDone()
```

**帧内容**：

```jsonc
// 0x1400 offer（字段顺序固定，值类型均为十进制字符串；原生默认）
{"authKeyTypes":"1","authAlgorithmTypes":"7","integrityTypes":"1","aesKeyTypes":"1","aesIvTypes":"3"}

// 0x1401 selection（S12 实测 observed selection）
{"result":"0","authKeyType":"1","authAlgorithmType":"4","integrityType":"1","aesKeyType":"1","aesIvType":"2"}

// 0x1402 challenge
{"authMsg":"<MD5(hex of microseconds-timestamp)>"}

// 0x1403 ack
{"result":"1","authMsgAck":"<hmac hex>"}
```

**校验规则**（`dealSafetyInfoAck`）：
- 若带认证协商：`authKeyType` 与 `authAlgorithmType` 必须同时存在且非零；
- `integrityType` 可省略，但出现必须非零；
- AES 类型可整体省略；出现任一项则 `aesKeyType` 与 `aesIvType` 都必须非零；
- HMAC 算法号：`1=MD5`、`2=SHA-1`、`4=SHA-256`；输出均为**小写 hex**（32/40/64 字符），不是原始字节或 Base64；
- `dealSafetyAuthAck` 要求 `result=="1"`、`authMsgAck` 非空，且 `authMsgAck == HMAC(alg, localAuthMsg, mAuthKey)`。

**真机状态（重要，避免误判）**：
- 两台 S12 在 `0x1401 result="0"` 后**继续**发加密 `0x1402`（因此 result=0 不是“拒绝”，早期解读已更正）；
- 单机互验已在 `192.168.10.4` 通过：本端 `0x1402` 得到设备 `0x1403 authMsgAck` HMAC 验证，且本端也回复了设备的 `0x1402`；
- 但**认证后**发 `0x001a` heartbeat 未得到 `0x001b`、`0x001e` 未得到 `0x001f`、`0x0058` 发后设备直接关连接（socket error 10053）→ 说明官方“认证后第一条业务命令”尚缺证据，且发送端必须补上官方 ready/context 阶段（§5.2）。
- 官方 OS3 手机会话（已认证）观察到的第一段真实顺序是：`0x0058 → 0x001e → 0x0059 → 0x0058 → 0x001f → 0x0034/0x0035 → heartbeat → 0x0040`。但该 pcap **从会话中段开始**（seq `0x013a`），因此无法确定 `DealSafetyDone` 之后的第一条命令；后续真机复现 “80B 的 `0x0058` 源身份” 仍被 S12 关连接，故该顺序是**被动证据，不可当作 fresh-session 可发送顺序**（C/负面结果）。

来源：[MP-REV-1 docs/miplay-research.md:81-99, 384-420, 513-527]；`docs/miplay-post-auth-official-command-order.md:55-199`；`docs/miplay-post-auth-safetydata-state-boundary.md`。

### 4.4 密钥派生（A 级，非 Lyra 路径）

**输入：TCP 四元组**（`TCPSession::initTCPSessionInfo`，`0x1a5320`）——本机 `getsockname`、对端 `getpeername`，均转点分十进制字符串 + 主机序端口：

```text
SessionInfo +0x00  localIPv4 string     +0x18  localPort
SessionInfo +0x20  peerIPv4  string     +0x38  peerPort
```

`CmdSource::onSessionConnect` 按 **`peerIPv4 + decimal(peerPort) + localIPv4 + decimal(localPort)`** 顺序构造 `SafetyKeyDeal`。

**派生顺序随本端角色（C，待复算）**：发送端角色用上式 peer-first；peer/接收端角色应反过来用 **`localIPv4 + decimal(localPort) + peerIPv4 + decimal(peerPort)`**（C# 两个入口 `DeriveType1SafetyKey` / `DeriveType1SafetyKeyForPeerSourceRole`，`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:37-53`）。因此 §9.2 更正 15 记录的“native peer-first vs Python local-first”**很可能是角色差异**而非直接错误；仍需用一次互验成功的 TCP 四元组 MD5 复算确认（C/D，未验证）。

**`genAuthKey(type=1)`**（`0x269564`）：

```text
source = peerIPv4 + decimal(peerPort) + localIPv4 + decimal(localPort)
digit → letter：'0'→'a', '1'→'b', …, '9'→'j'   （只替换 ASCII 数字字符）
authKey = MD5( source )                         // 32 hex 字符
```

**`genAesKey` / `genAesIv`**（type 1/2 规则相同）：

```text
type 1: authKey.substr(0, floor(len/2))              // 前半段
type 2: authKey.substr(floor(len/2), floor(len/2))   // 后半段（奇数长度最后一个字符丢弃）
type 4: 取 SafetyKeyDeal +0x58（受信任 Lyra authKey）或 +0x88（受信任 Lyra streamIV）
```

`SafetyKeyDeal`/`SafetyDataDeal` 都只取 key/IV 的**前 16 字节**建立 AES-CBC 状态（不足补零）。所以 32 hex 字符的 authKey 前半段正好 16 字符 = 16 字节 key。

实测校正：S12 inbound `0x1402` 只有用 **authKey 前半段作 IV**（`peer-first:observed-s12-inbound-iv-type1`）才解成完整 OPack `cmd`/JSON `authMsg`；虽原生 `genAesIv(type=2)` 静态分支取后半段，但该样本行为与静态分支不一致——**以实现观测为准**（C 级校正，见 `miplay-research.md:153-164`）。

示例（root 抓包，`192.168.10.20:43720 → 192.168.10.7:8899`）：peer-first type-1 authKey = `a565e5251cce7d9995e34b18bb656c33`，AES key type1 = `a565e5251cce7d99`。

来源：[MP-REV-1 docs/miplay-research.md:438-492, 125-131]。

### 4.5 Lyra/Continuity 受信任会话材料（C 级，第三方不可得）

`MiPlayAudioService` 仅当设备既有 `lyraDeviceId`、又具备 Lyra 客户端时，才把 `ProtocolSession` JSON 传给原生 `connectCmdSession2`。JSON 四字段：

```json
{"wlan0ip":"<sender-ip>","authKey":"<16 hex>","streamKey":"<16 hex>","streamIV":"<16 hex>"}
```

- 三项 secret 由 `UUID.randomUUID().toString().replaceAll("-","")` 取 UTF-8 前 16 字节生成（保留 UUIDv4 第 13 字符 `4`）；
- 原生 `setLyraInfo` 保存到 `CmdSource +0x360/+0x378/+0x390`，会话建立后复制到 `SafetyKeyDeal +0x58/+0x70/+0x88`；
- 设置后能力集合变为 `authKeyTypes=3, authAlgorithmTypes=7, integrityTypes=1, aesKeyTypes=5, aesIvTypes=7`；
- type 4 材料即来自这些字段：`genAuthKey(2)`/`genAesKey(...,4)` 读 `+0x58`，`genAesIv(...,4)` 读 `+0x88`；`streamKey(+0x70)` 是后续流媒体材料（用于 §6.3 的 AES pre-TS 加密）。
- **实测边界**：2026-07-19 查询，两台 S12 均 `lyra=False`、`_lyra-mdns` 0 台设备 → 现有测试音箱**不走 Lyra**；Lyra 材料不可从 mDNS/普通 8899 生成，第三方系统（非小米）如何取得是**未解核心缺口**（D）。

来源：[MP-REV-1 docs/miplay-research.md:422-436]。

### 4.6 SafetyData v1 容器（A 级，头部字节已与真机原始帧逐字节匹配）

`encryptData`/`decryptData`（`0x26a084` / `0x26a3bc`）恢复出的 v1 头：

```text
offset  size  内容
0       2     u16 BE  headerExtra；完整头长 = headerExtra + 2
2       1     版本 = 1
3       1     flags：0x80=加密, 0x40=含填充长度字段, 0x20=含完整性字段
[4]     1     若 flags&0x40：填充长度 padLen
[4/5]   4     若 flags&0x20：完整性值（大端；native CRC32/MPEG-2 结果需按字节反转后大端写入）
hdrLen  n     密文（AES-128-CBC）
```

规则：
- **完整头长 9 字节**（当 `headerExtra=0x0007`），密文从 offset 9 开始；
- 填充：`padLen = 16 - (inputLen % 16)`，**即使原文已是 16 的倍数也追加一个完整 16 字节填充块**（零填充）；
- 完整性：`av_crc_miplay(init=-1)`（CRC32/MPEG-2 变体），对**未解密负载**计算；native 以“先字节反转、再大端读写”表示，所以本地 `ComputeCrc32Mpeg2` 得到的 `89 AE EC 00` 对 wire 值 `00 EC AE 89`；
- 解密：仅 `flags & 0x80` 时 AES-CBC 解密，随后按 padLen 去填充；
- **CBC 状态是方向化的**：同一 `SafetyDataDeal` 为 encrypt/decrypt 各建一个 context（`+0x40` / `+0x100`），IV 随每帧推进；因此“先发本端 `0x1402`、再回对端 `0x1403`”时第二帧不能复用初始 IV——实现必须维护**会话级 CBC 链**（`MiPlaySafetyDataSessionCipher` 已建模）。

真机样本（S12 `0x1402` 原始帧开头）：

```text
00 07 01 E0 02 00 EC AE 89 …
└─┬─┘ │  │  │  └───┬───┘ └ 密文起点 offset 9
  │   │  │  └ 完整性值 0x00ECAE89
  │   │  └ flags=0xE0（加密+填充+完整性）
  │   └ 版本 1
  └ headerExtra=0x0007 → 完整头长 9
```

这组解释是静态恢复与真机原字节的直接匹配（非猜测），见 `miplay-research.md:500-511`；同文件给出两段完整 `0x1402` 十六进制样本可供回归测试。

来源：[MP-REV-1 docs/miplay-research.md:494-511]；`MiPlaySafetyDataHeaderCodec`、`MiPlaySafetyDataSessionCipher`。

#### 4.6.1 出站 IV 选择（未解，候选矩阵）

native 静态选择：key=`authKey` 前半段、AES IV 取 **type2 后半段**；但 S12 入站 `0x1402` 只有“前半作 IV”能解开 → 出站 IV 存在方向/会话阶段问题。合成向量：`authKey=0123456789abcdeffedcba9876543210`、`cmd=0x0040`、`seq=4`、明文 61 / 容器 73 / 整帧 82。

| 候选 | key | enc IV | dec IV | 合成向量帧 SHA-256 |
| --- | --- | --- | --- | --- |
| native-selection-symmetric-type2 | 前半 | 后半 | 后半 | `5c1d648c8cbd65c99b92bd96ef3e666aa648256b2d4ef82350513f6ae2eef21e`（预推进 2 帧） |
| observed-s12-inbound-symmetric-type1 | 前半 | 前半 | 前半 | `bd9f769e4a1f866ec3c467e34f5a88edb28ff890053ac896584863ad5ca57d6e` |
| asymmetric-native-outbound-observed-inbound | 前半 | 后半 | 前半 | 与 type2 同字节 `5c1d648c…ef21e` |
| post-auth-fork-native-selection | 前半 | 后半 | 后半 | `ee39934bafff4d66a729b38f7d034c00938f92d6a5f4cd31cb3db970b33a5b26`（预推进 0） |

四者均 `SafeForNetworkUse=false`。真实会话（2026-07-24，`192.168.10.4:8899`）SHA-256：native-no-reset=`29508b1064aaaa901e5de0d9e0b4467b4fcd42a9f334f4bca9f681fc3f0665bd`、promoted-type1=`41d298788a1a63930b706eb82c55554e756161024032a4148fd75f058948bee7`（`.research/mpfw/docs/miplay-post-auth-safetydata-state-boundary.md:50-82,112-140,173-214`；`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayPostAuthSafetyDataCipherProfile.cs:22-36`、`MiPlaySafetyDataSessionCipher.cs:3-7`）。

### 4.7 版本/机型差异（认证与加密维度）

| 对象 | 观测 | 影响 |
| --- | --- | --- |
| 小爱音箱 S12，固件 `2.1.5091615` / `2.1.4052010` | 服务端先发 `0x0028`；接受 `0x0029`；`0x1400` offer 被解析并回 `0x1401 result=0/(1,4,1,2/3)`；继续发加密 `0x1402`；`0x0037` 版本帧存在；**不发** Lyra | 现代认证可用，legacy 挑战必需（server-first） |
| 小爱音箱 LX06，固件 `1.88.51` | 接收端栈 mpas/mpap 静态可见：`Cmd_Auth_Ack`=`0x0029`、`0x001e→0x001f`、`Cmd_Open`/`0x0058` 存在；IDM 层存在但**未见** `mpas` 8899 bridge 的显式证据 | 接收端实现最完整的静态参考 |
| 小爱音箱 LX06，固件 `1.94.13` | 真机：单音箱可播放（MiPlayForWindows）；多音箱 2–63 台组播；**不承诺严格同步** | 实际播放行为基线 |
| 手机 `com.milink.service 12.4.8.13`（MI PAD 4/Plus 路径） | **legacy-clear**：不发 `0x1400`，发 clear `0x001e`、clear 31B `0x0058`、clear heartbeat；只接收端先发 `0x0028` | 证明“现代顺序不普遍”；接收端必须分支选择 |
| 手机 `com.milink.service 18.0.0.3.2606041114`（APK 样本） | 现代 `0x1400–0x1403`、OPack、SafetyData、`0x0036/0x0037`、`0x0034/0x0035`、`0x0058/0x0059` | 现代路径的主要静态依据 |
| 小米 13 Pro，HyperOS `3.0.313.0`（root 抓包） | 已认证会话 mid-session 顺序与明文（§4.3）；`0x0058` 首帧身份为 `{"sourceName":"Xiaomi 13 Pro","mSourceBtMac":"<32位大写MD5>"}` | 官方真实 payload 证据 |
| 新澎湃 OS `MiPlayFreshLegacy*` 证据类 | deviceInfo 字段/响应大小与旧版不同（`415` 字节 vs 新格式） | 设备信息解析需容错：按长度/标签解析，不要硬编偏移 |
| 小爱音箱 LX06，固件 `1.74.1`（`mico_all_b9cbb_1.74.1.bin`，HDR1 SHA-256 `73058C64CBED0CFC915A0E7F162FEF21F01DCA28B477377DA6285B115083624C`，2021-04-25 构建） | rootfs/ramdisk/kernel 中**无** SafetyAuth/SafetyData/MiPlay/8899/`0x1400-03` 字符串 | 该镜像**不能**证明 8899 SafetyAuth 接收端；LX06 证据链=1.74.1→1.88.51→1.94.13 三代，2.1.x 版本假设作废 |
| 手机 `com.milink.service 17.2.4.1.2606161948`（当前 APK SHA-256 `ABE48100CD90EF872ABD40C8B5CAFA34F3561E8A7871865BF60CA93D2DFB1C4E`，native `libaudiomirror-jni.so` SHA-256 `DADB024547BAE1B210BD99E4C4AC00AD9595A8924E438EBD1730AAD7DF200DDF`） | 8899 编解码器/常量与旧 APK 一致；root 抓包见 Mi13P | 现代路径的**当前**静态依据（本表原只列 12.4.8.13 与 18.0.0.3） |

#### 4.7.1 固件/OS 对时钟与控制行为的影响（时间/多设备维度）

| 环境 | 对时钟/控制行为的影响 | 证据 | 置信度 |
| --- | --- | --- | --- |
| LX06 `1.88.51`（mpas/mpap 静态） | 命令分发表完整（`0x0000`/`0x002E`/`0x002F`/`0x0040`；`0x0040` 解析前先发 `0x0041`、`0x0012` 立即 `0x0013` ACK）；`0x0058` 不在外部分发表；mpap 负责 `wfd://`→`rtsp://…/wfd1.0/streamid=0` 与低延迟音频接收 | `.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md:503-672` | A |
| LX06 `1.94.13`（真机出声） | 接受 `0x0040`/Open/RTSP/媒体；镜像模式 2 下 `0x0014` 不回 `0x0015` 而发异步 `0x0022`；首个音频帧后自动 `state=2` | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:462-514,657-681` | B |
| S12（真机） | 安全认证后首个 post-auth `0x0058` 即 `10053` 关闭；官方身份帧仍被拒 → 会话生命周期/顺序与 LX06 不同 | `.research/mpfw/docs/miplay-post-auth-official-command-order.md:1-90` | C |
| Mi13P / HyperOS `3.0.313.0`（发送端） | 官方播放期只用 `0x0040`/`0x0000` 起播 + `0x0022` 状态通知；`TIME_OFFSET` 在 CSeq 5；音量 `0x000C` 4 B；未见按键事件 | 同表上方；`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:416-460,726-773` | B |
| 小爱音箱 LX06 `1.74.1` 镜像 | 无 SafetyAuth/SafetyData/MiPlay/8899 字符串 → 只能证明更早底座，LX06 证据链为 1.74.1→1.88.51→1.94.13 | 本表上一行 | A |

来源：[MP-CAP-1..5]；`.research/mpfw/docs/miplay-research.md:20, 113-180`；`MiPlayFreshLegacy*` 证据类（见 `.research/mpfw/docs/miplay-fresh-legacy-receiver-bootstrap.md`）。

### 4.8 设备类型、能力与身份

设备“是什么、能干什么、叫什么”分散在**发现层 TXT/appsData、控制层设备信息帧、以及 Lyra/IDM 服务标识**三处，三处字段并不一致，桥接器需要分别解析并自行维护一张设备能力表。

#### 4.8.1 mDNS TXT 能力字段语义

| TXT 键 | 含义 / 编码 | 观测与注意 |
| --- | --- | --- |
| `name` | 用户可见设备名（UTF-8） | 发送端选择器/遥控面板显示用 |
| `version` | packed 版本：`major=值>>16`、`minor=值&0xffff` | 真机对齐代 `196608` = `3.0`；castfabric 通用代 `65545`；**不是固件号** |
| `apps` | 支持的应用号列表，如 `[5]` | `5` = 妙播音频应用（MiPlayAudioApplicationId） |
| `appsData` | 多应用二进制容器（base64），见 §2.5 | 内含 `mico.device_id`（跨协议去重键） |
| `dev` | 设备形态/类别整数（castfabric 与真机均观测 `4`） | 语义未公开（C） |
| `sec` | 安全能力枚举：`0=None`、`1=Communication`、`2=Transport`、`3=CommunicationAndTransport` | `sec∈{2,3}` ⇒ 声明需要传输安全；但真机对齐代也见过 `sec=0`，**不能据此判定走不走 SafetyAuth**（C） |
| `flags` | base64 位图（如 `AA==`/`Ag==`） | 位语义未公开（D） |
| `idHash` | base64 身份哈希；真机对齐代为 **4 字符**且不可由 MAC/UUID 推导 | **5353 与 5355 必须逐字节一致**，否则被判两台（A） |
| `mac` | `base64(mac[0:3]) + base64(mac[3:6])`（真机对齐代） | 用于身份派生；注意是分段 base64 而非整段 |
| `MediumType` | 传输介质位图（`256`=WifiLan1） | 与 Continuity MediumTypes 枚举一致（§4.9） |
| `DebugInfo` | `{msg:reply, ifname:wlan0, v4:<混淆IP>}` | IP 中间两段每数字 `c→chr('#'+int(c))`（`0→'#'`…`9→','`），仅是调试信息 |

来源：`src/miair_play/miplay/identity.py:26-34, 63-120, 178-198, 217-234`、`discovery/miplay_advertise.py:24-84`；[MP-REV-1] `MiPlayMdnsCapabilities.cs`、`MiPlayContinuityMediumTypes.cs`。

#### 4.8.2 控制层设备信息：`0x001e/0x001f`

- `0x001e GetDeviceInfo`：请求空载荷（25B 帧）。
- `0x001f` 应答体 = **24bit BE bodyLen + 重复 TLV**：`keyLen(1) + ASCII key + valueType(0x0c) + valueLen(u16 BE) + UTF-8 value`（`MiPlayLegacyDeviceInfoPayloadCodec`；本项目 `miplay/protocol.py:139-201` 的魔术 `00 01 55` 兼容分支）。
- legacy-clear 实测 `0x001f` 415B（旧格式），新澎湃 OS 的字段集/顺序不同（`MiPlayFreshLegacyReceiverBootstrapPlan.cs` 的 receiver profile 给出 **20 个有序字段**）：

```text
accountId, alonePlayCapacity, bluetoothMac, canAlonePlayCtrl, channel, deviceId,
deviceType, groupId, groupName, house_Id, isMaster, miName, miotDid, model,
p2pSupport, romVersion, roomName, room_Id, sn, support
```

默认值（接收端自报）：`alonePlayCapacity="0"`、`canAlonePlayCtrl="0"`、`channel="center"`、`deviceType="4"`、`isMaster="0"`、`model`（自定义名）、`p2pSupport="0"`、`romVersion`、`support="audio"`；`bluetoothMac` 由 `deviceId` 派生的本地管理地址。计划说明该 profile **不构建** `0x0037/0x0059/0x001b`（这几帧由发送端按需驱动）。

**解析要求**：按 TLV 长度消费、允许未知键、允许新旧两种字段集；不要硬编 415B 偏移。

来源：[MP-REV-1] `MiPlayLegacyDeviceInfoPayloadCodec.cs`、`MiPlayFreshLegacyReceiverBootstrapPlan.cs`、`docs/miplay-fresh-legacy-receiver-bootstrap.md`；本项目真机对齐实现 `src/miair_play/miplay/control.py:271-293`。

#### 4.8.3 接收端回给手机的 `GetDeviceInfo` 字段（真机对齐）

本项目在手机发起 `0x001e` 后回的字段集（这套值实机可被手机接受并出现在设备面板）：

| 键 | 值/示例 | 作用 |
| --- | --- | --- |
| `deviceId` | 8 字符大写 hex（MAC[2:6]） | 身份主键；与 mDNS 实例名一致 |
| `deviceType` | `"4"` | 已验证的“音频接收端”组合之一 |
| `model` | `"Android TV"` | 任意字符串；影响手机分类，见 4.8.4 |
| `romVersion` / `channel` | `""` / `""` | 可为空 |
| `support` | `"audio"` | 声明只支持音频 |
| `canAlonePlayCtrl` | `1` | =1 才允许手机遥控面板下发按键/控制（A） |
| `canRevCtrl` | `1` | 设备→手机方向控制能力 |
| `canHeadsetCtrl` / `alonePlayCapacity` | `0` / `0` | 不支持耳机/单独播放 |
| `needLrc` / `needAblum` / `needPos` | `1` / `1` / `1` | 声明需要歌词/封面/进度；手机据此决定是否下发元数据 |
| `miName` / `groupId` / `roomName` 等 | 空 | 组/房间上下文 |

来源：`src/miair_play/miplay/control.py:271-293`（A，真机验证）；真机 logcat 侧同时观察到 `MiDevice{... deviceType=4, needPos='1', canRevCtrl='1', isSupportMpAbility='audio', mCanAlonePlayCtrl=1, lyraDeviceId='A95000FC' ...}`（`.handoff/attachments/p2-control-handshake.md`，A）。

#### 4.8.4 设备类型与分类陷阱

| 位置 | 值 | 观测 |
| --- | --- | --- |
| 控制层 `deviceType` | `4`（音频接收端）；`2`（带屏设备，手机给内联 `mArt` 封面） | A（真机 + Rust control.rs） |
| 控制层 `model`/`support` | `"Android TV"`+`"audio"` 组合可用 | A |
| 5355 `appdata.type` | `3`（参考实现申报为 TV） | 改成 4 不改变分类；手机仍把音频设备归入 nearby/TV 只给遥控器/投屏（C） |
| Lyra 物理帧 device protobuf `f5` | `0`=speaker（`LYRA_DEVICE_TYPE_SPEAKER`） | 填错会被手机归类成手机/PC，投送列表不出现（A） |
| mDNS TXT `dev` | `4` | 语义未公开（D） |

**结论**：协议层没有公开的“设备类型枚举表”，实际分类是手机端按 `deviceType+model+support+Lyra device type` 组合判定的；接收端要做的是**照抄已验证组合**，不要自创。

#### 4.8.5 应用 / 服务标识

| 标识 | 值 | 来源 |
| --- | --- | --- |
| mDNS 应用号 | `apps=[5]`（`MiPlayAudioApplicationId=5`） | 双证（A/B） |
| IDM service-type URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | [MP-REV-1] `MiPlayContinuityMiplayAudioChannelProfile.cs`（A） |
| 逻辑服务名 | `com.milink.service:smartplay` | Lyra 逻辑帧（A） |
| 8899 应用/业务标识 | `appsData` payload 里的 `u16(1155)` | 应用号编码，**不是端口**（§9.2 更正 1） |
| CoAP 应用号 | `TargetId>>16`（`AttributeId=TargetId&0xffff`），端口 `56666`，路径 `/32` | [MP-REV-1] `MiPlayCoapMessageCodec.cs`（A） |

#### 4.8.6 能力更新与身份持久化

- `0x0416 SourceCapabilityUpdate`：真机只上行 41B、接收端**只记录不回复**；`0x0417` 未见（A/C）。语义未公开，建议忽略未知字段而不中断会话。
- `0x0058 SetLocalDeviceInfo`：发送端声明源身份，JSON 字段包括 `sourceName`、`mSourceBtMac`（去冒号蓝牙 MAC 的 32 位大写 MD5）、`canAlonePlayCtrl`、`canHeadsetCtrl`、`isSameAccount`、`model`、`romVersion`、`appVersion`（数字）、`alonePlayCapacity`；legacy-clear 实测最小形态 `{"sourceName":"MI PAD 4\/Plus"}`（斜杠转义保留）。来源：[MP-REV-1] `MiPlayLocalDeviceInfoPayloadCodec.cs`、`MiPlayFreshLegacySenderCaptureEvidence.cs`（A）。
- **身份持久化**：`device_id` 必须跨重启稳定（本项目用 MAC[2:6] 派生 8 字符 hex），且 mDNS 实例名、5355 `ID`、TXT `idHash`、Lyra `device_id`、`lyraDeviceId` 要彼此自洽；否则手机会把同一设备当新设备/两台（A）。

### 4.9 两代控制面：直连 8899 vs Lyra/KCP→`0x21`→8899

老设备/PC 路径是“发现后直接 TCP 8899 + 可选 SafetyAuth”。较新的 HyperOS 手机（妙播 `com.milink.service` 12.x/18.x）在 8899 之前可能先建一条 **Lyra/Continuity 受信任隧道**，把控制通道密钥交给手机端。两条路径最终都回到 §3 的命令表。

#### 4.9.1 Lyra 传输与帧结构

| 层 | 结构 | 说明 |
| --- | --- | --- |
| 传输帧头（4B） | `kind(1) + 0x04(1) + u16 BE 整帧长(含头)` | `kind`：`0x09`=物理 PhysConn、`0x11`=逻辑 LogiConn、`0x21`=加密通道帧 |
| protobuf | `MiConnectFrame.f2=V0Frame`；`V0Frame.f1=LogiConnFrame`、`f2=PhysConnFrame`；`LogiConnFrame.f3=logical_id`、`f4=encrypted`、`f5=inner`；`inner.f1=inner_type` | 手工 protobuf 编解码 |
| 物理帧类型 | 1 SYNC_DEVICE_INFO_REQUEST、2 RESPONSE、4 KEEP_ALIVE_REQUEST、5 RESPONSE、6 DISCONNECT_REQUEST | `PhysConnFrame.field2` **不在 4B 头里** |
| 逻辑 inner_type | 1 REQUEST、2 RESPONSE、3 RESPONSE_ACK、4 DISCONNECT、5 SYNC_INFO、6 AUTH_HANDSHAKE、7 UPGRADE | `LOGICAL_TRUST_LOCAL_NETWORK=0x40` |

来源：`src/miair_play/lyra/protocol.py:45-75, 174-176`（依据 FusionPlay-Android AGPL-3.0 移植 + 本项目抓包校验）。

#### 4.9.2 握手与加密

```text
物理 sync_device_info(req)  →  response(device_id/uid/名称, 4500ms 超时)
逻辑 sync_info              →  sync response(timeout, trust=0x40, service=com.milink.service:smartplay)
逻辑 auth(AUTH_HANDSHAKE)   →  server notify：32B client_nonce + 65B SEC1 P-256 公钥
                               ECDH(master=shared.x) → HKDF-SHA256(salt=SESSION_KEY_SALT,
                               context=client_nonce+server_nonce) → 32B session_key
                               AES-256-GCM：12B nonce + 密文 + 16B tag
逻辑 connect(request 加密)  →  connect success(AES-GCM)，随后 confirm(无需回复)
0x21 通道帧 negotiate       →  ResponseOfPeerPort（见 4.9.3）
```

- `SESSION_KEY_SALT` 是 32 字节常量 `5ed5a3f8…6297317`（`lyra/protocol.py:65-75`）；
- 手机在物理首帧（83B，79B protobuf）和逻辑 LogiConnRequest（103B）里有超时窗口：物理 4500ms 不回 → `16022`/`16006`；逻辑 10s 不回 → `15006`；
- 设备 sync response 里必须**回显** `PhysConnFrame.field1` 握手标识，否则手机报 `16022 physical conn invalid protocol`（A）。

#### 4.9.3 `0x21` 通道协商（60B 响应）

真机互通样本（A）：

```text
21 04 00 3c  01  <12B nonce>  <27B 密文>  <16B tag>
 └4B 传输头(kind=0x21, 总长 60)  └ channel_id=1
```

27B 明文 = **16B ChannelProtocol 头 + 11B protobuf**：

| 偏移 | 值 | 含义 |
| --- | --- | --- |
| `[0]` | `0x10` | 头长 16 |
| `[2]` | `3` | `ChannelProtocolType=response_of_peer_port`（枚举 0..7，只有 3 带端口被手机接受） |
| `[3]` | `16` | 固定 |
| `[4:6]` | u16 BE | 整段明文总长（native 校验 `input_len==total_len`） |

protobuf `ResponseOfPeerPort`：`f1`=回显请求里的 client_channel_id（**填错报 `52013 channel invalid id`**）、`f2`=本端 peer_channel_id（真机 274/276/284/293）、`f3`=8899、`f5`=1、`f6`=0。迟于约 20–25s 无正确响应 → `52008 channel negotiate timeout`。

#### 4.9.4 UDP 8899 控制通道（KCP conv=0x12345678）

通道建立后手机另开 KCP → **UDP 8899**，明文帧结构（A）：

```text
01 01 ff ff | u32 BE (total-8) | u16 0001 | u16 0100 | u32 seq |
u16 (total-18) | u16 cmd | u32 0 | u16 json_len | JSON...
```

| cmd | 用途 | 细节 |
| --- | --- | --- |
| 3 | 握手 | 30B 帧，必须**逐字节 echo** |
| 5 | 认证 | JSON `{"wlan0ip","authKey","streamKey","streamIV"}`；密钥来自 `0x21` negotiate 请求 protobuf 的 `f4`（32B，用于解密该帧的 AES-256-GCM） |

不回 cmd5 响应 → 手机 `LOGI_DISCONNECT code=15024`，投送中止（A）。响应帧同样 `mode=2` 回显 JSON，但 `wlan0ip` 换成本机地址。

#### 4.9.5 端口、源地址与工程陷阱

| 陷阱 | 现象 | 处置 |
| --- | --- | --- |
| 手机缓存的 Lyra 端口不是 SRV 端口 | 实测真机 SRV=56666，但手机把历史 mDNS 响应的 UDP 源端口（曾 60949）持久缓存 | KCP 同时监听 SRV 端口与 `LEGACY_KCP_PORT=60949` |
| 源 IP 不一致 | 手机 lyra 层直接丢弃整条记录 | 应答必须从绑定虚拟音箱 IP 的 socket 发出；`PTR/SRV/TXT` owner 必须是完整实例名 |
| KCP 不跑 ticker | 回 ACK 但响应 PUSH 滞留 → 4500ms/16006 | 每 10ms `update()` |
| 5353 与 5355 的 `idhash` 不一致 | 同一设备显示两台 | 两处逐字节一致（§2.4/4.8.1） |

#### 4.9.6 接收端如何选择代际

按**线上第一帧**判断，不要预设：先开 8899 监听并注册两套 mDNS；若手机迟迟不连 8899、却出现 `_lyra-mdns` KCP 流量 → 走 Lyra 分支；若 8899 出现 `0x0036`+`0x0029` → legacy/Safety 分支。实现上两代可共用同一个 8899 命令会话层，Lyra 只负责“把密钥送来并允许会话建立”。

来源：[MP-REV-1] `MiPlayLyraSecretKeyCodec.cs`、`MiPlayKcpProfile.cs`、`MiPlayCoapMessageCodec.cs`；`src/miair_play/lyra/protocol.py:1-27, 299-378, 450-622, 625-710, 799-806`、`lyra/mpt_server.py:9-70`、`discovery/miplay_advertise.py`；`.handoff/attachments/real-frame-facts.md`（真机 A）。

### 4.10 IDM / Continuity 业务身份与云控（C，第三方不可得）

IDM（`idmruntime`/`libidmsdk`）与 Continuity 通道是**业务身份/云控授权**层，决定“设备在不在投送列表、允不允许连接”，但**不等于** 8899 通道认证；未证明它可替代 Lyra 取得 `authKey/streamKey/streamIV`。

| 事实 | 内容 | 来源 |
| --- | --- | --- |
| `IDMServiceProto.IDMService` 字段号 | serviceId=1、type=2、name=3、endpoint=4、originalServiceId=5、superType=6、appData=7 | `.research/mpfw/docs/miplay-idm-runtime-service-id-map.md:1-83` |
| runtime serviceId 成立条件 | 注册 server proc、非空 serverId/serviceUuid/runtime serviceId、accepted advertising result；同步返回串须等于异步 `result.serviceId` | `.research/mpfw/docs/miplay-idm-start-advertising-identity.md:1-99` |
| Continuity 监听器 | `RegisterChannelListener` 第一字 `0x40083`=BLUETOOTH\|BLE\|WIFI_LAN\|REMOTE（不含 `WIFI_P2P 0x20`），`confirm=true`、trust level、optional values | `.research/mpfw/docs/miplay-research.md:586-649` |
| trustLevel 映射 | sameAccount→16、missing/unknown/trustGroup→32、sharedAccount→40、everyOne→48；incoming 必须 ≤ 配置值，否则 `ERR_CODE_TRUST_LEVEL_TOO_LOW` | `.research/mpfw/docs/miplay-continuity-static-networking-service-config.md:1-65` |
| 服务类型顺序 | multi-screen-collaboration、micast-tv、**miplay-audio**、input、handoff、idm-test、notification-local、mihome-hub、milink | `.research/mpfw/docs/miplay-research.md:653-661` |
| miplay-audio URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | `.research/mpfw/docs/miplay-research.md:600-618` |
| 云控配置 | `CloudCtrlProto.ServiceConfig`：serviceTypeId=1、serviceType=2；本地表 `app_intent(serviceType, appid)` 允许 `(5, URN)` | `.research/mpfw/docs/miplay-cloudctrl-service-config.md:1-75` |

来源：[MP-REV-1] `docs/miplay-idm-*.md`、`docs/miplay-continuity-*.md`。

## 5. 投放协商流程

### 5.1 legacy-clear 完整 bootstrap（真实手机 ↔ 真实音箱，A/B 级）

以下序列来自 2026-08-07 对真实手机 `com.milink.service 12.4.8.13` 与真实 LX06/S12 的被动 syscall 抓包复原（`docs/miplay-windows-audio-source-transmitter.md:32-72`），是**当前已知最短可用播放路径**：

```text
# 阶段 1：设备先发挑战，源端回版本 + HMAC
R→S  0x0028  seq=R 选  载荷 = 16/17 位十进制 ASCII 挑战
S→R  0x0036  seq=0     "1.0.1123012\0"（12 字节 ASCII+NUL；不同固件版本号不同）
S→R  0x0029  seq=R     同序号，HMAC-SHA1(legacyKey, rawChallenge) 的 40 字符 hex
      # 以上两帧可在同一个 TCP 写中发出

# 阶段 2：设备信息 & 源身份
S→R  0x001e  seq=1     空载荷（GetDeviceInfo）
R→S  0x0037  seq=0     设备侧控制会话版本（如 "2.1.5091615\0"）
S→R  0x0058  seq=2     仅 sourceName 的 JSON（如 {"sourceName":"MI PAD 4\\/Plus"}，31B；Windows 实现用 "DLNACast Windows"）
R→S  0x001f  seq=1     GetDeviceInfo_Ack（415B，含 model/romVersion/support）
R→S  0x0059  seq=2     空 Ack（两个应答先后顺序不固定）

# 阶段 3：账号/能力上下文
S→R  0x0058  seq=3     {"isSameAccount":0}（或 {"canAlonePlayCtrl":"1"} / {"alonePlayCapacity":"1"}）
S→R  0x0034  seq=4     空（GetMirrorMode）
R→S  0x0059  seq=3     空 Ack
S→R  状态查询 seq=5 起：0x000e, 0x0014, 0x001c（顺序在两台真实设备间不同，非门控）
R→S  0x0035  seq=4     标量 mode=2（mirror mode ack）
R→S  0x000f  seq    标量 volume
R→S  0x001d  seq    标量 state
R→S  0x0022  mode=2 的 media-info 通知

# 阶段 4：播放源 + Open（进入媒体阶段）
S→R  0x0040  SetPlaySource（JSON 上下文；官方真机 payload 见 §3.3）
S→R  0x006c  SetMirrorKey（streamKey/streamIV/authKey 各 16 ASCII，§3.5；A 级真机）
S→R  0x0000  Open：wfd://<sender-ip>:<dyn-port>?mirrorMode=1\0
R→S  反向 TCP 连接 <sender-ip>:<dyn-port>，开始 WFD RTSP 协商（§6）
```

里程碑校验（实现可直接做 golden frame）：seq 0 的 `0x0036`、seq 1 的 `0x001e`、seq 2/3 的 `0x0058`、seq 4 的 `0x0034` 的帧 SHA-256 已在 `miplay-windows-audio-source-transmitter.md:60-72` 给出（例如 `0x0034` = `DDDAFA73…FD4`）。抓到**同样的序号 + 帧哈希**即可确认自己的编码器与真实手机一致。

关键经验：
1. **不要先发 `0x1400`**：legacy-clear 路径的真实手机从不发 SafetyInfo；先发 offer 可能让会话被当作现代设备而行为不同（S12 会继续 Safety 流程）。
2. **`0x0036` 必须带结尾 NUL**：静态长度证据是 12 字节（11 字符 + `\0`）；漏 NUL 在部分固件会被忽略或异常（静态/实测对照见 `miplay-research.md:457-475`）。
3. **`0x0058` 的 payload 不是随便的 sourceName**：真实设备对首帧源身份很敏感（Windows 侧 `{"sourceName":"DLNACast Windows","mSourceBtMac":""}` 直接导致 S12 以 10053 关闭连接，见 §4.3 负面结果）。官方真机身份是 `{"sourceName":"Xiaomi 13 Pro","mSourceBtMac":"<32 位大写 MD5>"}`，80B 明文 / 105B SafetyData 容器。
4. **`0x0040` 不是第一条业务命令**：官方手机在 `0x0040` 之前已完成 0x0058/0x001e/0x001f/0x0034/0x0035（modern）或对应 legacy 阶段。
5. **状态查询的“顺序”不可依赖**：两台真实设备同时段顺序不同，说明客户端按并发/事件驱动发，而不是固定剧本。
6. **`0x0037` 不是必需前置**：legacy-clear 真机路径里设备可能不回 `0x0037`，或在本端已发 `0x001e` 后才回；两端都不得阻塞等它（B，`.research/mpfw/docs/miplay-fresh-legacy-receiver-bootstrap.md:12-38`、`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md`）。
7. **legacy-clear 的 `0x001e→0x001f` 是独立正例**：解出设备 `state=3` 后发一条明文空 `0x001e`（seq 0x0002），LX06 1.94.13 返回同 seq `0x001f`（415 字节，SHA-256 `BF693DD245AFA365D04BB246032A2A86BF9E28FC3765D3D9C36DB1F3F1E8155F`，可解出 model=LX06/romVersion=1.94.13/support=audio）；说明该链路不依赖 SafetyData 会话（A，`.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md`）。

### 5.2 modern SafetyAuth 路线（插在阶段 1 与阶段 2 之间）

若发送端（或接收端能力）选择现代路线，则：

```text
R→S 0x0028 挑战（仍可能先发；server-first 与路线无关）
S→R 0x0036 版本
S→R 0x0029 legacy 应答（若已装 SafetyKeyDeal，同分支继续下面）
S→R 0x1400 SafetyInfo offer
R→S 0x1401 选择（result=0，1/4/1/1/2）
S→R 0x1402 本端 challenge（SafetyData 加密）
R→S 0x1402 对端 challenge（SafetyData 加密）
S→R 0x1403 ack（HMAC of peer authMsg）
R→S 0x1403 ack（HMAC of local authMsg）→ 双方 DealSafetyDone
# 之后业务命令全部 SafetyData 封装
```

注意：**认证完成条件**是“本端先发 `0x1402`，再收到并验证对端 `0x1403 authMsgAck`”（不是收到 `0x1402` 就算完成）。认证完成后设备对“静默”很敏感：源端不发业务命令会被主动断开；但发错业务命令（如未经官方顺序的 `0x001e`/`0x0058`）也会被立即断连（C/负面结果，见 §4.3）。

#### 5.2.1 modern 单帧失败矩阵（负结果，避免重复试）

所有行都建立在本端与目标**已完成双向 SafetyAuth（DealSafetyDone）**的前提上；失败形态一律是“对端无响应/直接 10053 关闭”，不是本端编码报错。

| 目标 | 实发单帧 | 结果 | 来源 |
| --- | --- | --- | --- |
| `192.168.10.4:8899`（记录混称 LX06 1.94.13 / S12，见 §9.2 更正 #18（DHCP 身份过期）） | 首帧 `0x0058` `{"sourceName":"DLNACast Windows","mSourceBtMac":""}`（明文 51 / 容器 73） | 关闭，无 `0x0059`；换成复原的官方身份（80B 明文）仍关闭 | `.research/mpfw/docs/miplay-official-post-auth-sequence-live-validation.md:120-157` |
| 同上 | 单帧 `0x001e` 空载荷（seq 4） | 关闭，无同 seq `0x001f` | `.research/mpfw/docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49` |
| 同上 | 单帧 `0x0040`（空 / 官方 JSON / 延迟 500ms 三组） | 关闭，无 `0x0041` | `.research/mpfw/docs/miplay-post-auth-safetydata-state-boundary.md:173-214`、`.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md` |
| 同上 | `0x0000`（SafetyData 包裹 `wfd://192.168.10.9:7236?mirrorMode=1`） | 关闭，无任何回调 | 同上 `miplay-lx06-mpas-receiver-evidence.md` |
| 同上 | 单次 `0x001a` heartbeat | 无 `0x001b`、不维持连接 | `.research/mpfw/docs/miplay-research.md:254-267` |

结论：modern 路线“互验成功”后单独发**任意**一条业务帧都会被关闭 → 阻塞点是 **post-auth 命令顺序/会话上下文**（C，待 fresh-session 抓包），不是“选哪条命令”的问题。重复发同一条命令不会带来新信息。

### 5.3 协商状态机（实现建议）

```text
DISCOVERED(mDNS) → CONNECTING(8899 tcp) → SERVER_HELLO(got 0x0028?)
   ├─ legacy-clear：VERSION→CHALLENGE_ACK→DEVICE_INFO→SOURCE_INFO→STATUS→PLAY_SOURCE→OPEN
   └─ modern：+ SAFETY_INFO(0x1400/0x1401) → SAFETY_AUTH(0x1402/0x1403 双向) → 同上（加密）
→ MEDIA_NEGOTIATING(反向 RTSP) → STREAMING(RTP) → CLOSED/ERROR
```

实现要求：
- 每步都有**超时 + 重试上限**（设备会静默丢帧或直接关连接）；
- 所有未知命令**只记录不回复**（避免触发 reaper/断连）；
- 状态机必须允许“已认证但业务未通过”这一稳定失败态（现实中经常停在这里）。

## 6. 媒体通道与数据格式

### 6.1 反向连接与 RTSP（WFD 借用）

`Open`（`0x0000`）的载荷 `wfd://<sender-ip>:<dynamic-port>?mirrorMode=<n>` 告诉音箱“连谁、连哪个端口”。随后**音箱作为 TCP 客户端反向连接发送端媒体端口**，并作为 RTSP 客户端发起协商（方向与 AirPlay 相反：AirPlay 是接收端监听 7000，发送端连过去）。

原生库（`libaudiomirror-jni.so`）恢复的 `SETUP` transport 映射：

| Transport 头 | 模式 | 传输 |
| --- | --- | --- |
| `RTP/AVP/UDP;unicast` 或旧式 `RTP/AVP;unicast` | 2 | UDP 单播；旧格式不带端口时默认 **19000** |
| `RTP/AVP/TCP` | 4 | TCP interleaved；MiPlay 音频连接用 `'$'`+**24-bit BE 长度**（§6.8）；标准 RTSP interleaved 的 `channel+u16` 头只适用于 RTSP 控制连接 |
| `RTP/AVP/MPT;unicast` | 5 | **KCP** 会话（小米可靠 UDP） |

RTSP 响应格式串也已恢复：`RTSP/1.0 <code> <reason>`、`CSeq: %d`、`Content-Length: 0|%d`、`Public: org.wfa.wfd1.0, GET_PARAMETER, SET_PARAMETER`、`Transport: RTP/AVP/MPT;unicast;client_port=%d;server_port=%d;userid=%d`。因此发送端桥接器需要**自己实现一个最小 WFD RTSP 服务器**来应答音箱的 SETUP/PLAY/TEARDOWN 等请求。

KCP 参数（MPT 模式，静态确认）：

```text
conv=0x1234, mtu=1400, snd/rcv wnd=256, interval=10ms,
fastresend=1, nocwnd=1（关闭拥塞窗口）, minrto=100ms, nodelay=0
```

来源：[MP-REV-1 docs/miplay-research.md:529-543]；`MiPlayKcpProfile.cs`、`MiPlayRtspResponseCodec.cs`。

`0x0000 Open` 之后，音箱会向发送端媒体端口（真机为 `7274`，`wfd://` 里给出）反向建立**三条** TCP 连接，全部由音箱发起：

| 序 | 用途 | 建立条件 | 发送端等待超时 | 证据 |
| --- | --- | --- | --- | --- |
| 1 | RTSP 控制（PLAY / TEARDOWN / `TIME_OFFSET`） | Open 写入成功后 | **10 s** | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:569-574`（A） |
| 2 | 备用/辅助通道（本实现保持打开、不使用） | RTSP 之后 | **10 s** | 同上 `:604-609`（A） |
| 3 | 媒体音频（`$`+24-bit 长度 的 RTP/TS 帧） | 辅助通道之后 | **10 s** | 同上 `:618-626`（A） |

真机源端口示例：`50256/50260/50262`、`50306/50310/50312`、`39122/39126/39128`，均指向发送端媒体端口（`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:174-181,486-501`，B）。三条缺任何一条都无法进入播放态。

### 6.2 音频封装管线

```text
PCM(48kHz/16bit/双声道)
  → AAC-LC 编码（256 kbps，样本用 FFmpeg aac_mf / MediaCodec）
  → ADTS 头（每访问单元 7 字节，MPEG-2 ADTS）
  → MPEG-TS 复用（188B 包；PAT/PMT/PCR/PES；RTP payload type 33）
  → RTP v2（12B 固定头，u16 BE seq，u32 BE timestamp，u32 BE SSRC）
  → UDP / TCP interleaved / KCP-MPT
```

参数与边界（A 级）：
- 采样/声道/码率：48 kHz、16-bit、双声道、**256 kbps AAC-LC**（官方手机路径）；
- ADTS：**7 字节** MPEG-2 ADTS 头/访问单元；
- MPEG-TS：RTP PT **33**，每 RTP 包载荷 **1–7 个完整 188 字节 TS 包**；默认最大 RTP **1472 字节**（12 + 7×188 ≤ 1472）；
- 帧节奏：AAC AU = **1024 samples @ 48 kHz = 21.333 ms**；90 kHz 域步进 **1920 ticks/AU**（1024×90000/48000）。稳态发送间隔约 21 ms，实测因编码/调度在 **14.2–33.6 ms** 间抖动（B，`.research/mpfw/docs/miplay-tablet-output-timestamps.md:317-393`）；
- 首包突发：起播时按官方抓包节奏表发送，前 19 帧相对 due 时刻（ms）= `0.000, 0.000, 0.812, 0.812, 3.463, 4.230, 20.360, 22.199, 23.864, 40.903, 42.905, 62.727, 84.784, 111.306, 128.829, 148.735, 170.391, 202.805, 211.654`，之后按 21.3333 ms 标称节拍（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdStartupPacingPlan.cs:12-19,30-35`，A；数值来自官方抓包 B）；
- 节目表刷新：首个 AU 必带 PAT/PMT，此后按 **AU 索引 13、18、23…（13+5k）** 周期重发（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdAudioPacketizer.cs:23-24,244-250`，A）。⚠️ 早期 Windows 实跑记录为 `0,10,15,20…`（`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:194-206`，B），以代码 13+5k 为准，两说差异列入 §9.1 缺口 18；
- 缓冲策略（发送端实现选择，非协议下限）：5 GHz 下 **0.8 s**，其他网络 **1.0 s**；`MIPLAY_PREBUFFER_US` 默认 1 s（另一实现）；
- 时间戳生成：编码 PTS 用整数公式 `pts_us = floor(index × 1024 × 1 000 000 / 48 000)`，**禁止逐帧累加 21 333 µs**（64 帧累计漂移 0.35 ms）；RTP timestamp = `floor(pts_us × 90 000 / 1 000 000)`，PES PTS 与 RTP 时间戳**同源**（同一 AU 只算一次，多设备复用）。输出时间线允许**向前修正**（落后 >50 µs 才补，不回拨），保留最近 64 个时间戳防乱序（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlaySharedOutputTimeline.cs:11-12,27-76,131-136`，A）；
- ⚠️ PTS/RTP 是**编码时间戳**，PCR 走另一套时钟（§6.9、§8.2 两模式表）：不要把二者当成同一计数器。
- ADTS 逐字节（7 字节，MPEG-2，A）：`FF F9`；`byte2=0x40+(freqIdx<<2)`（48 kHz→索引 3）；`byte3=0x80+(len>>11)`；`byte4=(len&0x7FF)>>3`；`byte5=((len&7)<<5)+0x1F`；`byte6=0xFC`（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:9,22-42`）。
- RTP 固定头（12B，A）：`packet[0]=0x80`、`packet[1]=(marker?0x80:0)|33`、u16 BE seq、u32 BE timestamp、u32 BE SSRC；每 1024 样本 AU 步进 `1920` tick（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:11-39`、`MiPlayProtocolConstants.cs:92-97`）。
- 单 AU 上限：`(每 RTP 的 TS 包数 −(有 PCR?3:0))×184 − 16`——7 包且有 PCR 时=720B；超限 AU 必须拆成多条 RTP（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:33-38`）。

编码/缓冲窗口（**发送端实现参数，不是协议下限**）：

| 参数 | 当前值 | 旧值 | 含义 | 证据 |
| --- | --- | --- | --- | --- |
| PCM→AAC 输入窗口 | **12 AU**（≈256 ms） | 16 AU（≈341.3 ms） | 编码器前排队上限；16 AU 时长时间播放的内容年龄 396–435 ms，降到 12 后 292–328 ms（实测降 47–63 ms，无稳态饥饿） | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayEncoderInputWindow.cs:14`（A）；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:1127-1140`（B） |
| 采集缓冲（会话开始） | **40 ms** | — | WASAPI 环回初始缓冲，不等于端到端延迟 | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioLiveValidationEvidence.cs:43`（A） |
| 启动预缓冲 | 14 AU（≈298.7 ms） | — | 正式开流前的有序跑道；迟到成员 47 AU（§8.1 / §8.6） | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacySystemAudioSessionRunner.cs:627-641`（A） |

TS/PES 固定参数（A）：

| 项 | 值 | 证据 |
| --- | --- | --- |
| 每 AU 一个 PES | PID `0x1100`、stream id `0xC0` | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:18`（A） |
| PAT / PMT | PID `0x0000` / `0x0100`，program number 1 | 同上 `:25-28`（A） |
| PCR | 独立 PID `0x1000`，27 MHz（90 kHz base + 9 bit ext），只写在实际的节目表包上 | 同上 `:26`；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:249-299`（B） |
| RTP | PT=33、12 B 头、SSRC=`0xDEADBEEF`、最大包 1472 B（7×188+12） | `MiPlayProtocolConstants.cs:92-97`；`MiPlayWfdAudioPacketizer.cs:20-21`（A） |
| 大 AU 分片 | 同一 RTP timestamp 跨多个 RTP 包，仅最后一包置 marker；官方抓包 753/946 B AU 各拆 2 包 | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:476-484`（B） |

### 6.3 Lyra 会话的 AES 流加密（可选）

仅当使用 Lyra 受信任会话（有 `streamKey/streamIV`）时：**在 MPEG-TS 封装之前**，对 AAC/ADTS 访问单元做 AES-CBC：

```text
- 对完整 16 字节块做 CBC 加密；尾部不足 16 字节的余数不加密（明文保留）
- 每个访问单元携带“加密前的起始 IV”（供接收端解密）
- 下一访问单元的 IV = 上一访问单元最后一个完整密文块
- key/IV 来自 Lyra JSON 的 streamKey/streamIV（各 16 字节 ASCII）
```

**没有 Lyra 通道时 legacy-clear 媒体是明文**：官方 HyperOS 手机 → 音箱的 legacy 路径里，前 30 个 PES 重组出的 ADTS 帧长为 689/690/690/689/690 字节，FFmpeg 可直接解出 AAC-LC 48 kHz stereo ≈258 kbit/s，**没有 `streamKey`/`streamIV` 加密**（`docs/miplay-windows-audio-source-transmitter.md:337-338`，A）。所以“无 Lyra 不能投送”只适用于 **Lyra/`SetMirrorKey` 分支**；legacy 明文的投送在协议上不需要密钥，本仓库第三方库此前的限制属**实现未完成**。`MiPlayAudioAccessUnitCipher` 只用于离线复刻 Lyra 分支的加/解密形态。

来源：[MP-REV-1 docs/miplay-research.md:541-547]。

> 与 §6.7 的接收端观测（PES 前段解密）关系见 §9.2 更正 14：两者可能分别描述发送端“整 AU 加密”与接收端“只解前 256B”的口径，尚未闭合。

### 6.4 40 字节 UDP 校时（TimerService::Sync）

- 音箱侧 `TimerService::Sync`（LX06 `0x224244–0x2242f4`）以 **40 字节** UDP 缓冲收发；
- 字段（40B 小端、Stopwatch 单调微秒时钟；`+0..+15` 另有两枚 u64 时刻）：
  - `+16` = **发送时刻（send）**，`+24` = **接收时刻（receive）**；
  - 请求：发送端在 `+16` 写本方发送时刻；
  - 响应：接收端回包时把**本方发送时刻写 `+16`、本方接收时刻写 `+24`**（平板 native `TimerService::Sync` 布局；旧 Windows 实现把两者对调，必须按对端探测），保留请求其余字节，回同样 40 字节；
  - 另一实现把 40B 解释为 `u64 t0,u64 t1,u64 sourceReceive,u64 sourceSend,u32 seq,u32 reserved`（小端），与“send@+16 / recv@+24”布局互为补充（C，`MiPlayWfdTimerPacketCodec.cs`）；
- 客户端算法（原生 `TimerAlgorithm`）：`unitRound` 用 `packet[8]−packet[0]−packet[16]+packet[24]` 估往返/处理，`unitOffset` 用 `offset = (1−p)×(packet[24]−packet[0]) + p×(packet[16]−packet[8])`；p=0 时退化为纯单向估计（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:414-423`，A）；
- 容错：**原生实现**对任意**正长度** UDP 包都会应答（不足 40 B 零填充、超长截断到 40 B），0 长度忽略；不校验源 IP，`sendto` 失败也不终止服务（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:1028-1088`，A）；Windows **单音箱旧路径**的“只接受已协商音箱 IP 的完整 40B”是实现策略，共享组已对齐原生行为（§9.2 更正 24）；
- 校时是**多设备共享时钟**的基础：发送端用它与各组接收端建立同一时间基准，再下发 `TIME_OFFSET`；
- **校准归属**：发送端只提供“同一单调时钟的时间戳服务”；offset/rate/anchor 拟合由接收端 `TimerClient::updateOutOffset → ClockSync` 完成。发送端**不得**在播放中用 UDP RTT 反调 `TIME_OFFSET`/PCR（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:1030-1038`，A）。

来源：[MP-REV-1 docs/miplay-tablet-output-timestamps.md:395-437, 637-673, 1041-1044]。

### 6.5 RTSP 消息序列与能力集（真机确认）

**角色**：媒体源（发送端）跑一个 RTSP 服务端，监听 `Open` 里的动态端口；**接收端（音箱/桥接器）是 WFD 客户端**，由它反向连接并发出 `SETUP`；部分固件/旧实现还会发 `PLAY`。

真机（HyperOS 手机 → 本项目接收端）确认的连接与报文：

```text
接收端 → 手机 RTSP 端口：3 条 TCP（RTSP 控制 / image / media）
  - 三条连接的本地源端口写进 SETUP 的 MultiPort: image_port=X;multi_port=Y
  - 三条连接的源 IP 必须 = 虚拟音箱 IP（否则手机 index:1 and ip not match → stopMirror → TEARDOWN）
  - image 连接必须持续 drain，否则 TCP 缓冲塞满会阻塞手机
```

| # | 方向 | 报文 | 关键内容 |
| --- | --- | --- | --- |
| 1 | R←S(手机) | `OPTIONS` CSeq 1 | 可带 `wfd_timer_server_port: <IPv4 大端整数>:<port>` |
| 2 | R→S | `200 CSeq 1` | 若已有 `authKey`，带 `authMsgAck`（HMAC-SHA256(authKey, 手机 authMsg) 的 hex）+ `authKeyType: 2` + `authAlgorithmVal: 4` |
| 3 | R→S | `OPTIONS * RTSP/1.0` CSeq 1 | `Require: org.wfa.wfd1.0`、`lib_version: "audio-speaker-mico-cloud 2.1.5091615"`、`authMsg: <32 hex 随机>`（本方挑战） |
| 4 | R←S(手机) | `200 CSeq 1` | 手机对 authMsg 的应答；缺 `authMsgAck` 则后续 TEARDOWN |
| 5 | R←S(手机) | `GET_PARAMETER` CSeq 2 | 空体 |
| 6 | R→S | `200 CSeq 2` | 体 = 能力集（下表的 `CAPABILITIES`） |
| 7 | R←S(手机) | `SET_PARAMETER` CSeq 3 | 选中音频能力：`wfd_audio_codecs: AAC …` 或 `wfd_audio_codecs_v2: 1 1` + `wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play` |
| 8 | R→S | `200 CSeq 3` | 空体 |
| 9 | R←S(手机) | `SET_PARAMETER` CSeq 4 | 触发：`wfd_trigger_method: SETUP` |
| 10 | R→S | `200 CSeq 4` 后**主动发** `SETUP` CSeq 2 | `Transport: RTP/AVP/TCP;interleaved=0-1` + `MultiPort: image_port=…;multi_port=…` |
| 11 | R←S(手机) | `200 CSeq 2` | 带 `Session: <id>`（数字；部分实现带 `;timeout=60`）→ **READY** |
| 12 | R←S(手机) | `TIME_OFFSET` CSeq 5 | 头 `TimeOffset: <微秒整数>` |
| 13 | R→S | `200 CSeq 5` | 之后进入媒体/保活（`OPTIONS`/`GET_PARAMETER`/`SET_PARAMETER` keepalive、`VIDEO_LATENCY`、`PAUSE`、`TEARDOWN`） |

能力集（`CAPABILITIES`，真机 + HyperOS 对齐）：

```text
wfd_audio_codecs_v2: 15 3 3        # AAC 能力三元组；具体位语义未公开（A/C）
wfd_video_formats: none
wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play
wfd_content_SP_protection: 4 1 256 3 1 1 0 0
wfd_standby_resume_capability: supported
wfd_support_secure_win: enable
miplay_support_image: none
device_info: -1 -1 -1 -1 -1 -1 -1
```

**关键行为（真机 A）**：
1. 发旧能力串 `wfd_audio_codecs: AAC …`（v1）会被手机 TEARDOWN；必须用 `wfd_audio_codecs_v2`。
2. **SETUP ACK 之后即就绪，接收端不要主动发 `PLAY`**：HyperOS 收到会立刻 TEARDOWN（旧 LX06 捕包实现曾因此失败，`rtsp.py:132-135`）；`PLAY` 只在手机自己发来时应 `200`。
3. `authMsg` 挑战必须回 `authMsgAck`；不回时手机会继续走到 SETUP/PLAY 再**整会话 TEARDOWN**（`rtsp.py:208-220`）。
4. TEARDOWN 以 `SET_PARAMETER` 体内 `wfd_trigger_method: TEARDOWN` 形式到达时，READY 态必须回 `200`，否则 `TEARDOWN trigger timed out, forcing disconnection`。
5. 接收端若把 RTSP 就绪等待设超时，建议 8s 量级（`receiver.py`），失败即干净关闭三条连接。

来源：`src/miair_play/miplay/rtsp.py:115-151, 197-328`、`miplay/receiver.py:300-565`、`miplay/simulator.py:349-358`；`.handoff/attachments/real-frame-facts.md`、`p2-open-mirrorkey-evidence.md`（A）；[MP-REV-1] `MiPlayWfdSourceRtspMessages.cs`、`MiPlayWfdSourceRtspSession.cs`。

#### 6.5.1 发送端 RTSP 服务端最小状态机（对端=音箱作为客户端，A/B）

MPFW 发送端实现（`MiPlayWfdSourceRtspSession`）的阶段枚举与判定：

| 步 | 方向 | 报文/动作 | 关键点 |
| --- | --- | --- | --- |
| 1 | 接收方→发送方 | `OPTIONS` CSeq 1（需**两次**） | 两个 CSeq 1 OPTIONS 任意顺序到齐才继续 |
| 2 | 发送方→接收方 | `200 CSeq 1` | 头带 `Date`/`Server`/`Public`；能力查询在 body |
| 3 | 接收方→发送方 | `GET_PARAMETER` CSeq 2（空体） | |
| 4 | 发送方→接收方 | `200 CSeq 2` + 能力集 body | `wfd_audio_codecs_v2`、`wfd_client_rtp_ports`、`wfd_standby_resume_capability` 等 |
| 5 | 接收方→发送方 | `SET_PARAMETER` CSeq 3：选 AAC + `RTP/AVP/TCP;interleaved mode=play` + `wfd_presentation_URL` | |
| 6 | 发送方→接收方 | `200 CSeq 3` | |
| 7 | 接收方→发送方 | `SET_PARAMETER` CSeq 4：`wfd_trigger_method: SETUP` | |
| 8 | 发送方→接收方 | `200 CSeq 4` | |
| 9 | 接收方→发送方 | `SETUP`（`Transport: RTP/AVP/TCP;interleaved=0-1`） | 发送方回 `200` + `Session: <十进制 id>;timeout=60` + Transport |
| 10 | 接收方→发送方 | `PLAY`（`Range: npt=now-`，可选） | 回 200 |
| 11 | 接收方→发送方 | `TIME_OFFSET` CSeq 5 | **只有该 ack 被回 200 后发送端才进 Ready**（`AwaitingTimeOffsetAcknowledgement`） |
| 12 | 双向 | 运行期 CSeq 从 **6** 起；`TIME_OFFSET` 可运行时更新 | |

目标 URI：`rtsp://localhost/wfd1.0`（WfdTarget）与 `rtsp://<sender-ip>/wfd1.0/streamid=0`（StreamTarget）。来源：`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:14-17`、`MiPlayWfdSourceRtspSession.cs:7-19,44,66-94`、`docs/miplay-windows-audio-source-transmitter.md:190`（A/B）。注意：本节是**发送端视角**，与 §6.5 的“真机接收端视角 13 步”是同一协议的两端；实现桥接器（手机当客户端连过来）按本表。

### 6.6 MPEG-TS 与 PES 字节结构

真机 + 发送端静态双证的常量（A）：

| 常量 | 值 |
| --- | --- |
| PAT PID / PMT PID / PCR PID | `0x0000` / `0x0100` / `0x1000` |
| 音频 PID / stream_id | `0x1100` / `0xC0`（PES start code `00 00 01 C0`） |
| PMT stream_type | `0x0f`（AAC ADTS） |
| 每 RTP 承载 TS 包 | 1–7 个完整 188B 包（最大 1316B payload） |
| PAT/PMT/PCR 插入点 | 首个 AU 与每 5 个 AU（`index≥13 && (i-13)%5==0`） |
| 单 AU 上限 | 带程序表时 `(7-3)*184-16 = 720B` |

PES 头（音频，16B，PTS 紧跟在头后、ADTS 从 `pes[16]` 开始）：

```text
00 00 01 C0 | u16 PES_packet_length=3+7+AU | 84 | 80 | 07 |
PTS[5]      | ff ff                         | ADTS[AULen]
 └ pes[6]=0x84：'10'+data_alignment；pes[7]=0x80：仅 PTS
```

TS 包：4B 头 `47 | TEI/PUSI/priority | PID[1:0]|scrambling | afc|CC`；PSI 包 PUSI=1、`pointer_field=0`；尾包用 adaptation field 填充到 184B；continuity counter 逐包 `+1 & 0x0f`。PCR 包：adaptation len=183、flags `0x10`、6B PCR（33bit base + 9bit ext）。

来源：`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs`、`MiPlayWfdAudioPacketizer.cs`（A）；`src/miair_play/miplay/media.py:118-169`（RTP/TS 解析，A）。

### 6.7 PES 载荷 AES-128-CBC 解密（接收端关键路径）

手机在 `SetMirrorKey` 里给出 `streamKey`/`streamIV`（各 16 ASCII 字节，**不是 hex 解码**），接收端据此解 `0xC0` 音频 PES 的载荷：

```text
1) 重组成完整 PES（一个 ADTS 帧 = 一个 PES，declared 长度跨 2 个 TS 包）
2) 若 elementary 已是明文 ADTS（data[0]==0xFF 且 (data[1]&0xF6)==0xF0）→ 跳过解密
3) 否则定位 IV：
   cursor = 9
   flags = pes[7]
   if flags & 0x80: cursor += 5          # PTS
   if (flags & 0xC0) == 0xC0: cursor += 5  # PTS+DTS
   if flags & 0x20: cursor += 6        # ESCR
   if flags & 0x10: cursor += 3        # ES rate
   if pes[cursor] & 0x80: IV = pes[cursor+1 : cursor+17]   # PES 扩展 private_data
   else: IV = 上一帧链式状态（初始 = streamIV）
4) 解密范围 = elementary 前 min(len, 256) // 16 * 16 字节，从 elementary[0] 起；
   AES-128-CBC，解完 nextIV = 最后一个密文块；只解完整 16B 块，尾部原样保留
5) 写回各 TS 包的 payload 偏移，交给解复用/FFmpeg
```

| 错误做法（会导致“解出垃圾/全静音”） | 正确做法 |
| --- | --- |
| 把 `9+pes[8]` 当 IV | `9+pes[8]` 是**载荷密文起点**；IV 在 PES 头扩展里（缺省时用链式状态） |
| 对 `streamKey`/`streamIV` 做 hex 解码 | 直接取 16 个 ASCII 字节作 key/IV |
| 认为 CBC 状态每帧重置 | `streamIV` 是**持久初始 IV**，之后按密文块链式推进；新 `SetMirrorKey`/`Open` 才重置游标 |
| 解整条 elementary（含尾部不足 16B） | 只解完整块，余数保留明文 |

真机观测特征：PES 载荷**前 256B 全随机**、之后明文（静音帧大量 `0x00` + `37ed80`）；`stream_iv` 持久、私有 IV 可覆盖（`.handoff/attachments/real-frame-facts.md`，A）。与 §6.3（发送端在 TS 之前整 AU 加密）的差异见 §9.2 更正 14。

**适用范围与暂定口径（C）**：以上仅适用于 **Lyra/`SetMirrorKey` 分支**；legacy-clear 明文流里 elementary 直接是 ADTS，步骤 2 跳过即可（§6.3）。§9.1 #14 的“整 AU vs 前 256B”**暂定**按本节“前 `min(len,256)//16*16` 完整块、余数明文”实现（真机接收端实测）；发送端静态的“整 AU”记为 Lyra 分支口径；同一会话两端对照尚未完成（C）。

来源：`src/miair_play/miplay/media.py:178-339`、`.handoff/attachments/real-frame-facts.md`、`p2-open-mirrorkey-evidence.md`；交叉：FusionPlay `src_media.rs finish_pes`（AGPL-3.0）。

### 6.8 媒体 TCP 分帧：`$`+24-bit BE 长度

- **MiPlay 音频连接**（接收端反向连的第三条 TCP）上：每帧 = `'$'(0x24) + 24-bit BE 长度 + payload`，payload 是 RTP/TS 包（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs:4-26`、`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md:142-143`，A）。
- 与标准 RTSP interleaved 的 `'$' + channel(1) + u16 BE 长度` **不同**；后者只用于 **RTSP 控制连接**上的 interleaved RTP/RTCP（若实现走该模式）。**不要**把 `channel+u16` 头套到 MiPlay 音频连接上（§9.2 更正 19）。
- 旧文“媒体 TCP 帧长度是 u16 BE（真机 A）”是把 RTSP interleaved 头误用到音频连接；若本仓库接收端在音频连接上按 u16 解析，需复核抓包归属（C，待复核）。
- 仍不存在“u16 交织 PCM”这种 MiPlay 媒体格式：PCM 是接收端解码后的 `s16le 48kHz/2ch`，与线缆帧长度字段无关。

来源：`MiPlayWfdInterleavedFrameCodec.cs:4-26`、`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md:142-143`；对照 `src/miair_play/miplay/media.py:18-27, 64-106`（RTSP interleaved 解析）、`miaird/src/audio.rs`。

### 6.9 时间戳、时钟与延迟

| 时钟/字段 | 单位/规则 | 来源 |
| --- | --- | --- |
| RTP timestamp | 90 kHz；每 AU 步进 `1024/48000*90000 = 1920`（精确值，不要用 21333µs 量化累加） | `MiPlayWfdAudioPacketizer.cs`（A） |
| AU 节奏 | 1024 样本 @48kHz = **21.333 ms** | A |
| RTP SSRC | 发送端抓包样本 `0xdeadbeef`（静态实现常量） | C |
| PES PTS | 90 kHz，33bit 回绕；写 PTS 5B | A |
| PCR（Windows 旧模式） | 27 MHz，`(mono-delay)*27 % (2^33*300)` | A |
| PCR（平板/共享组模式） | 27 MHz，`packetizationNow*27 % (2^33*300)`，base+9bit ext **全员同值**，只写表包 | A（`MiPlayWfdMediaClock.cs:110`；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:781-826`） |
| `TIME_OFFSET` | **微秒**整数，定义在**发送端单调时钟域**；`offset = serverNow - firstAudioPTS + playbackDelay` | A |
| 初始播放延迟 | 发送端选择：5GHz `800000µs`、其他网络 `1000000µs`、系统音频 `0`；可配 0..2s | A/C |
| 起播实测 | 首个 PCM：MPEG-TS 输入后 **121–138ms** | A（本项目真机） |
| 端到端 | 早期实现 5.8s → 时间戳节流后 **~250ms** | A（本项目真机） |
| MPFW `TIME_OFFSET` 实测 | CSeq 5 头 `TimeOffset: 9633364443`（µs）；首带表 PCR `866913276`@90kHz → PCR 比 `TIME_OFFSET` **早 994709.7µs**（≈协议 1s 延迟类） | `docs/miplay-windows-audio-source-transmitter.md:325-333`（B） |
| MPFW 初 PCR 公式 | `PCR = (TIME_OFFSET − playbackDelay)×90000 % 2^33`；实测修正运行 `TIME_OFFSET=1,408,359,153,701µs → PCR 6,493,149,545`（另次 `1,415,153,637,704 µs → 7,104,653,105`） | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:38-80`、`docs/miplay-windows-audio-source-transmitter.md:341-350,495`（A/B） |

时钟族之间用 **playbackDelay** 关联：`TIME_OFFSET` 是微秒域、PCR 是 27MHz 域；运行期改 `TIME_OFFSET` 等价于把整条时间线前/后平移（`AdvanceTimeline90Khz`）。

来源：`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs`、`MiPlayWfdAudioPacketizer.cs`、`MiPlayProtocolConstants.cs`；`src/miair_play/miplay/media.py`；`.handoff/attachments/real-frame-facts.md`（A）。

## 7. 播放状态、媒体信息与用户可见控制

### 7.1 发送端会收到/发出的状态

| 类别 | 载体 | 观测 |
| --- | --- | --- |
| 设备信息 | `0x001e/0x001f`（TLV，旧格式 415B）；`0x0058/0x0059`（源身份 JSON） | `model`、`romVersion`、`support`、`deviceType`、`needLrc/needAblum/needPos`、`canRevCtrl/canAlonePlayCtrl`；新澎湃 OS 字段集/顺序不同，按 TLV 解析（§4.8.2） |
| 音量 | `0x000e/0x000f`（Get，5B 标量）、`0x000c/0x000d`（Set，raw 4B BE 0–100） | 五字节标量码：标签 `0` + u32 BE；音量还可随 `SetMediaInfo` 的 `volume` 字段下发（§7.2） |
| 播放状态 | `0x001c/0x001d`（GetState）、`0x0022`（Notify） | GetState 回 `2`=已 OPEN/播放中、`3`=空闲；`0x0022` 复合通知含 `mode`/`state`/`mediaInfoEx`（§7.5） |
| 媒体信息 | `0x0012/0x0013`（SetMediaInfo，JSON）、`0x0014/0x0015`（Get） | 真机 12 键（§7.2）；Ack 允许空载荷 |
| 起播通知 | `0x0022`（`first-audiopcm`、`state`） | 接收端在 OPEN/首个媒体帧后发（§7.5） |
| 镜像模式 | `0x0034/0x0035` | `mode=1`（移动音频流）/`mode=2`（视频协商）（A/C） |
| 位置 | `0x0056/0x0057`（SetPosition，真机每秒一次）、`0x0010/0x0011`（GetPosition，命令号存在、真机未见往返） | 位置单位/语义未公开（C） |
| 保活 | `0x001a/0x001b` | 长连接心跳；post-auth 仍走 SafetyData；部分记录回显 `mediaInfoEx`（§7.5） |
| 能力更新 | `0x0416`（上行）/`0x0417` | 真机只观察到上行 41B，接收端只记录不回应（§4.8.6） |

### 7.2 曲目元数据：`SetMediaInfo` 字段与封面

`0x0012 SetMediaInfo` 是 MiPlay 唯一的曲目元数据通道：载荷为 **JSON 对象**（首字节 `{`/`[`），否则按 OPack 键值对解析；`0x0013` Ack 允许空载荷。本项目 2026-11-16 真机抓到的键序与含义（A）：

```json
["mArtist","mAlbum","mTitle","mDuration","id","mCoverUrl",
 "status","volume","mExtension","mArt","mSourceName","mDeviceState"]
```

| 键 | 类型/单位 | 含义与处理 |
| --- | --- | --- |
| `mTitle` / `mArtist` / `mAlbum` | string | 曲名/艺人/专辑；早期认为只有 `mTitle` 的结论已过时（§9.2 更正 10） |
| `mDuration` | **毫秒**整数 | 例 `266000`；参与进度 UI |
| `id` | string | 曲目/媒体 ID，来源 App 自定义，不保证稳定 |
| `mCoverUrl` | string | 封面 URL（`http(s)://…`、`data:image/...;base64,…` 或裸 base64）；见 §7.6 |
| `mArt` | base64 string | **内联封面**：带屏设备（`deviceType=2`）实测附 WebP ~8KB；也可作 `mCoverUrl` 的替代字段 |
| `status` | 数值 | 播放状态位（与 `0x0022` 的 `state` 语义相近，未完全对齐，C） |
| `volume` | 0–100 | 与 `0x000c SetVolume` 并存的第二条音量通道 |
| `mSourceName` | string | **发送设备名**（如“横塘的 <test-phone>”/“小米音乐”），不是 App 名（A） |
| `mDeviceState` | 数值 | 设备/播放状态（MPFW 真机值为 `2`/`3`） |
| `mExtension` | object/string? | 真机新出现的扩展键；内容随 App 变化，建议只记录不依赖（C） |

**别名容错**（不同 App/固件字段名不完全一致，A/C）：
- 位置：`position` / `positionMs` / `currentTime` / `playPosition` / `pos` / `startTime`；
- 封面：`mCoverUrl` / `coverUrl` / `cover` / `albumArtUrl` / `artwork` / `icon` / `picUrl`；
- 内联封面：`mArt` / `art` / `artworkData`。

**桥接含义**：MiPlay 侧能拿到“曲名/艺人/专辑/时长/ID/封面/来源设备/状态”这一整套（比早期认知丰富），但**歌词与视频仍是独立问题**（§7.7/§7.8）。日志中不要把 base64 封面/完整 URL 打出来（体积+隐私）。

来源：`src/miair_play/miplay/control.py:424-442`（JSON/OPack 分支）、`miaird/src/miplay/control.rs:461-505, 640-690`（真机键序/别名，A）；`vendor/castfabric/miair/miplay/simulator.py:207-220`（早期样本 `{"mTitle":"Offline tone","mSourceName":"CastFabric Offline Source","mDeviceState":2}`）；[MP-REV-1] `MiPlaySetMediaInfoPayloadCodec.cs`（顺序不完全相同：Windows 侧以 `mArtist,mAlbum,mTitle,mDuration,id,mCoverUrl,status,volume,mArt,mSourceName,mDeviceState` 编码）。

### 7.3 播放进度

- 正向（发送端→接收端）：进度**不是独立协议字段**，而是**媒体时间线**——发送端为每个访问单元生成 90 kHz RTP 时间戳，多设备时由组时间线 + `TIME_OFFSET` 决定“同一时刻各音箱应播到哪”（§8）；
- `0x0010 GetPosition` / `0x0011 GetPosition_Ack`：LX06 `1.88.51` 的 `mpas` 确认命令分发表映射（请求 `0x679e4`、Ack `0x67a0c`、handler `0x67ac0`），但该静态样本是**无播放抓包**（`RequestObservedOnRealSource=false`、`NormalAcknowledgementObservedOnRealReceiver=false`）；Windows 实现**未使用**该命令。结论：命令存在（A），线上语义与可用性未验证（C）；
- 反向（音箱→发送端）目前只有 `state`/`mediaInfo` 类通知，没有“播放到第几秒”的可靠回传证据（C/D）。

来源：`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacySourceStatusQueryEvidence.cs:54-63`（A/B）；`MiPlayProtocolConstants.cs:36-37`；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:371-377`。

### 7.4 按键 / 控制事件

- **发送端→接收端**的播放控制命令是已知的（A 级，castfabric 命令表）：`Pause 0x0004/0x0005`、`Resume 0x0006/0x0007`、`Close 0x0002`、`SetVolume 0x000c/0x000d`；音量载荷为 4 字节大端 0–100。**但**官方 HyperOS 真机抓包中未观察到这些命令的实际使用（官方发送端只用 `0x0040`/`0x0000` 起播 + `0x0022` 状态通知），真实可用性 C/D。
- **接收端→发送端**的按键事件（类似 AirPlay 的 DACP/`/command`）在 MiPlay 公开逆向中**没有任何证据**；`0x0022` 通知是状态同步而非按键。
- 桥接建议：按键/遥控由对端协议承担（AirPlay 用 DACP 或加密 event channel），MiPlay 侧不要假设有等价物。**D（未知）**。

### 7.5 `0x0022` 通知、空 `mediaInfoEx` 与起播时序

`0x0022 Notify` 是**单向通知**（不需要 Ack），载荷是 OPack-like 的“标签 + 值类型 + 值”：

```text
labelLen(1) + label(ASCII) + valueType(1) + value
valueType: 0x03=u8、0x06=u32、0x14=string(u32 len+UTF-8)、0x16=object(u32 len + 字段序列)
```

真机被动观察到的三类通知（A）：

| 载荷 | 含义 |
| --- | --- |
| `04 6d 6f 64 65 03 02` | `label="mode"`（4 字节）、`type=0x03`、值 `2` |
| `state`（u8） | 播放/会话状态（`0`/`2`/`3` 都出现过） |
| `mediaInfoEx`（object） | 复合媒体信息，11 字段：`id,mAlbum,mArtist,mAudioId,mCoverUrl,mDeviceState,mDuration,mPosition,mTitle,mType,status`（`mType="audio"`、`status="3"`、`mDeviceState="3"`） |

空 `mediaInfoEx`（29 字节，本项目在关键节点主动发，A）：

```text
0b "mediaInfoEx" 16 0000000c 06 "mTitle" 14 00000000
│  └ 11B label     └ type 0x16 + u32 BE 长度=12
│                                     └ "mTitle"(6B+len) 空串(type 0x14, len=0)
└ labelLen=0x0b
```

**发送时机（真机验证，A）**：
1. legacy 挑战认证成功后、`SafetyInfo` 之前，依次发 3 条明文 NOTIFY：`seq5 mode=2`、`seq6` 空 `mediaInfoEx`、`seq7 state=0`；**必须先于 SafetyInfo**，否则手机不进入安全通道；
2. SafetyAuth 互验完成后，再补一条**加密**空 `mediaInfoEx`；
3. `Open` 后发 `seq8` NOTIFY + 空 `mediaInfoEx`；
4. 首个媒体帧后 `media_started()` 发 `first-audiopcm=1`、`state=2`（seq 9、10），此后 NOTIFY 序号从 8 起递增。

> **`mediaInfoEx` 的存在性口径**（避免再次误判）：本仓库 `vendor/castfabric` 副本确实没有它；但 MiPlayForWindows 真机证据中它**存在**——`0x0022` 复合通知里带 `mediaInfoEx`，部分记录里 `0x001b` ACK 也会回显它。**解析器遇到未知标签/未知字段必须跳过而不是终止会话**。

来源：`src/miair_play/miplay/protocol.py:245-273`、`control.py:224-269, 424-442`；`.research/mpfw` `docs/miplay-research.md:368-372`（notify 离线解析）、`MiPlayNotifyPayloadCodec.cs`（A）；`.handoff/attachments/real-frame-facts.md`（A）。

### 7.6 封面：URL 拉取 vs 内联 base64

MiPlay 的封面有两条真实路径，接收/桥接端都要处理（A）：

| 路径 | 表现 | 处理 |
| --- | --- | --- |
| URL | `mCoverUrl` 为 `http(s)://…`（手机侧媒体服务/云 CDN），或 `data:image/…;base64,…` | 同一 URL 只取一次；`MAX_ARTWORK_BYTES=4MiB`；失败来源 10s 内不重试；取回后既供 WebUI（`/api/artwork`）也经 AP2 `SET_PARAMETER image/jpeg` 转发 |
| 内联 | `mArt` 为裸 base64（带屏设备 `deviceType=2` 实测 WebP ~8KB）；`mCoverUrl` 可能为空 | 直接 base64 解码进 artwork 通道（不占 URL 缓存） |
| 裸 base64 | 部分 App 把 base64 塞进 `mArt`（无 `data:` 前缀） | 按“像 base64 就尝试解码”的启发式 |

真机观察：本项目的手机路径**从不在妙播通道给 URL**，只给 `mArt` 内联图（带屏设备）；URL 路径仅在部分手机/PC 发送端出现（C/A）。封面可能是内网地址，跨网段/跨 VLAN 时可能取不到——失败要回退为无封面，不影响音频。

来源：`miaird/src/artwork.rs:1-9`、`miaird/src/miplay/control.rs:461-505`（A，本项目真机）。

### 7.7 歌词

- 接收端在 `GetDeviceInfo` 里可声明 `needLrc=1`（A，`control.py:287`）；
- 但**没有找到歌词传输通道**：8899 命令表、`SetMediaInfo` 字段、`0x0022` 通知、RTSP/媒体流里都没有时间轴/歌词文本的证据（D）；
- 桥接器若需要歌词，应从上游（AirPlay 的 `text/parameters`、手机 MediaSession）获取，MiPlay 侧只把它当“能力声明”，不要等待歌词帧。
- 另外 FusionPlay 仓库带 `tools/miplay-lyrics-sender-probe`，用于验证 HyperOS 是否会经 `SetMediaInfo.mLrc` 下发歌词（C 级线索，尚未见实测记录；若后续证实，这里应从“无通道”升级）。

### 7.8 视频 / 镜像投送

- `Open` URL 的 `mirrorMode` 决定模式：`1`=移动音频流（本报告主线）、`2`=走视频/镜像协商（`protocol.py:204-242` 的解析器接受任意数字，实际行为按手机）；
- `0x0034/0x0035 GetMirrorMode`：真机 Ack 为 `mode=1`/`2`（A/C）；
- `0x002e/0x002f AddMirror`（“本地镜像准备”）：载荷文本 `"{SourceAddress}:{SourcePort}&from:{SourceAddress}&islocal:1"`（仅 IPv4），`SourcePort` 缺省 `7236`（`DefaultMediaPort`）；post-auth 时用 SafetyData v1 包裹（A/C）；
- 真机 logcat 里音频接收端 `videoFlowCapacity='null'`，未观察到视频 RTP/HEVC 流（C/D）；
- **结论**：MiPlay 的“镜像/投屏”是另一条独立能力面（视频 WFD），本报告只覆盖到“协议入口存在”；视频编解码、DRM、触控回传均未解（D）。

来源：`src/miair_play/miplay/protocol.py:204-242`、`control.py:316-318`；[MP-REV-1] `MiPlayAddMirrorRequest.cs`；`.handoff/attachments/p2-control-handshake.md`（A）。

## 8. 多设备协同播放（v1.1，已补时基细节）

### 8.1 组会话模型

组会话是**一个发送端对象 + N 个成员发送端**；组上限 63 由 `MaximumParticipantCount=63` 与 `participantRoutes.Count is <2 or >63` 双重断言（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlaySharedAudioSession.cs:15,103`，A）。

| 维度 | 实现事实 | 证据 |
| --- | --- | --- |
| 采集/编码 | 一次 PCM 共享采集；**每声道路由各一个编码器**（左/右组分别编码自身声道）；同组（同路由）成员**共享同一份 AAC AU**，不重复编码 | `MiPlaySharedAudioSession.cs:25,33-58,224-268`；`MiPlaySharedRouteEncoder.cs:34-85`（A） |
| 发送队列 | 每成员独立发送队列 + 独立 packetizer 状态（RTP seq、TS CC、AU index、next media position），迟到成员从历史起点恢复快照 | `MiPlaySharedAudioSession.cs:32-60,437-457`；`.research/mpfw/android/README.md:17`（A） |
| 写入屏障 | 每个 live AU 需“全员写完成”才推进共享时间线（`SharedCompletionCoordinator`；被移除成员的取消不阻塞其余成员） | `MiPlaySharedAccessUnitCoordinator.cs:35-97`；`MiPlaySharedSendCompletionCoordinator.cs:19-80`（A） |
| 历史缓存 | 广播缓存保留 **64 AU**；迟到成员入场先补 **47 AU**（≈1002.7 ms，1 s 窗口）历史再进入实时流，边界不重写组时钟 | `MiPlaySharedAccessUnitBroadcast.cs:13,29-34`；`MiPlaySharedStartupAccessUnitBuffer.cs:12-15`（A） |
| 左右声道路由 | `AudioChannelRoute`（Stereo/Left/Right）；立体声模式左右组各 ≥1 台、合计 2–63；单台时按原始立体声 | `.research/mpfw/README.md:56-58`；`.research/mpfw/android/README.md:38`（A/B） |

官方/第三方实现都**不承诺严格同步**（LX06 多音箱实测为“接近但不严格”，`.research/mpfw/README.md:108`）；组内严格同步的上限见 §9.1 缺口 19。

### 8.2 时间基准

- **发送端是唯一时钟主**：组内共享一条 AAC/PTS 时间线与**组级 `TIME_OFFSET`**、同一 RTP 媒体起点；接收端不独立校时、也不独立改偏移；
- 组 `TIME_OFFSET` 由发送端**单次选值后提交**（运行期不反复抖动）；初始值按 40B 校时（§6.4）/抓包 PLAY 时钟估计；
- 运行期 `TIME_OFFSET` 更新在原生实现中**不等待 ACK**（发送后立即继续媒体；mpfw 的 source 侧状态机会等 ACK，属实现选择而非协议门控，§9.2 更正 17）；
- 首帧 `TIME_OFFSET` 与 PCR 使用**共同原点**；每个 AU 的 PTS 由总样本数精确计算（§8.5），同一 AU 的全部接收端拿到完全相同时间戳；
- **组 `TIME_OFFSET` 更新标识**：以“操作类型 + 共享媒体位置”为组更新 key，第一个到达的成员算出候选值，其余成员复用同一值；每次更新带组序号，旧成员迟到的 socket 写入不能回滚已提交的新值；候选在对应 RTSP `TIME_OFFSET` 写成功后才对动态加入成员可见（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlaySharedTimeOffsetState.cs:11,54-108`；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:938-997`，A）；
- **PCR 两套模式**（均 `% (2^33×300)`，PCR 只写在节目表包上）：

| 模式 | PCR 取值 | 适用 | 证据 |
| --- | --- | --- | --- |
| Windows 旧模式 | `(captureUs − playbackDelay) × 27`，capture=采集时刻；旧版只写 90 kHz base、ext=0 | 单音箱与 0.2.4.32 前 | `MiPlayWfdMediaClock.cs:87-104`；`.research/mpfw/docs/miplay-tablet-output-timestamps.md:249-315`（A） |
| 平板/共享模式 | `packetizationNowUs × 27`（打包瞬间，不减 delay），base+ext 同值广播全员 | 共享组 0.2.4.32/0.2.4.39+ | `MiPlayWfdMediaClock.cs:110`；同文 `:781-826`（A） |

- **共同原点**：首帧 `TIME_OFFSET` 与首 PCR 应同源。平板语义 = `serverNow − normalizedFirstPts + playbackDelay`（默认 1 000 000 µs，选项 `0x10003d` 可改）；抓包回算与新公式差 **5.290 ms**（<1 AU，抓包快照不同刻，不是逐 tick 相等）（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:781-826`，B）；
- 原“默认 1 秒回退值”只是代码回退分支，**默认值 ≠ 实测延迟**；实测 5GHz `0.8 s`、其他网络 `1.0 s` 是发送端缓冲选择（§6.9，A/C）。

### 8.3 组级控制

- **Pause/Resume**：唯一走**组代次广播**的命令族。一次广播快照“已注册且在播放”的成员、分配 `++generation`、`Task.WhenAll` 逐成员经各自原 RTSP 控制连接写入；播放中被移除者立即注销、不进入下一轮（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlaySharedPlaybackControlCoordinator.cs:38-72`；`MiPlaySharedAudioSession.cs:548`，A）。Resume 与运行期 `TIME_OFFSET` 共用同一代次 → 只采用首个候选、同值写全员（`.research/mpfw/docs/miplay-tablet-output-timestamps.md:999-1026`，B）；
- **Close/Stop（⚠️更正）**：**不**走组广播，逐成员关闭（对应平板 `stopSingleMirror/deleteMirror`）；移除一台不影响整组；`Close 0x0002` 先行，失败再取消传输（同文 `:863-890`，A/B）；
- **显式 Pause 必须对齐采集/编码**：先停采集（`AudioRecord.stop`）、再发接收器 Pause；Resume 反序：重启采集并唤醒编码回调 → 更新组 `TIME_OFFSET` → 再发 Resume。Windows 0.2.4.47 起两级门控：Pause 关编码输入+媒体输出、释放采集、清未消费 PCM，再发命令；普通静音/采集缺口仍继续发 AAC 静音、不触发 Pause（同文 `:1090-1125`，A/B）；
- **恢复策略**：阻塞成员 >3 s 从组内单独移除，按 0.5/1/2/3/5 s 退避最多重连 5 次；仍失败保留声道、每 10 s SSDP 重发现并加入原组（同 UDN、最新地址）；采集/编码/时间线不重启（同文 `:885-890`，B）。

**音量后端（⚠️更正：不存在“组级总音量 + 单音箱”两条已实现协议路径）**：

| 后端 | 状态 | 说明 | 证据 |
| --- | --- | --- | --- |
| 接收器音量 `0x000C` | **唯一已实现** | 4 B 无符号大端 0–100；ACK `0x000D` 须匹配命令+序号+同值，3 s 超时；仅 Streaming 态接受；逐成员下发 | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlaySetVolumePayloadCodec.cs:12-37`；`MiPlayLegacySystemAudioSessionRunner.cs:125-129`（A） |
| 组级总音量 | **未实现聚合** | 无专用命令/一致性语义；README/android 的“总音量”在实现层等价于逐成员各发一次 `0x000C`（未真机验证） | `.research/mpfw/android/README.md:18`；`.research/mpfw/README.md:13`（C） |
| 本地/PC 音量、静音 | 未实现 | sparse MiPlay 目录无 `LocalVolume/MasterVolume/SetMute`；调 PC 音量只改变采集内容（副作用未验证） | 目录检索无命中（A/C） |
| 接收器主动音量事件 | 未观察 | 官方手机 logcat 有同值 `onVolumeNotify`；Windows 只从 ACK 更新，UI 可能不同步 | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:764-773`（C） |

### 8.4 与 AirPlay 2 多房间的差异（桥接视角）

| 维度 | AirPlay 2 | MiPlay |
| --- | --- | --- |
| 同步机制 | PTP（NQPTP）+ RTCP 时间通告；接收端各自按锚点 playout | 发送端组时间线 + UDP 校时 + `TIME_OFFSET`；接收端不独立校时 |
| 成员控制 | `SETPEERS`（bplist 成员表）、每设备音量、`POST /command` 事件 | 8899 组控制命令（Pause/Resume/Stop/Volume），`0x0022` 状态通知 |
| 音频格式 | 每接收端可协商（ALAC/AAC/OPUS…），缓冲/实时两种流 | 组内统一 AAC-LC/ADTS/TS；无逐设备编码协商 |
| 严格同步 | 设计目标（毫秒级） | 不承诺（多音箱实测） |
| 成员上限 | 无公开硬上限（实践 10+） | 实现上限 63 |

> 本节依据 `.research/mpfw/docs/miplay-tablet-output-timestamps.md` 的阶段结论与 `.research/mpfw/README.md` 的多音箱说明；更细的 UDP 校时时序、加入/回组状态机、启动门控与实测延迟数字见 §8.6/§8.7（由 `docs/drafts/23-mpfw-multidevice-timing.md` 合并）。

### 8.5 同步实现细节（MPFW 静态/真机证据）

| 机制 | 实现事实 | 对桥接的含义 |
| --- | --- | --- |
| 共享 PTS | `encoderPts = AU_index * 1024 * 1e6 / 48000`（用总样本数，不累加截断的 21333µs）；`pts = encoderPts + correction + transportAdvance`；PTS90k=`pts*9/100`，PCR27M=`(mono-delay)*27 % (2^33*300)` | 组时间线由发送端算一次，所有成员复用；接收端不要自己推 PTS |
| 前向修正 | 偏差 > **50µs** 才一次性前向修正（forward-only，MicRecorder 风格），修正量记入 `correction` | 不追回“已经晚了”的时间，避免回跳爆音 |
| AU 写完成栅栏 | 参与者 2..63；每个参与端按 AU 序号报告 `mediaWriteCompletedAt/sendGap/mediaStartedAt`，**该 AU 全部活跃成员写完才放行下一帧**；成员移除时重算活跃集合 | 慢成员会拖慢整组（因此有回组/剔除流程） |
| 组 timeOffset 状态 | 保留 64 条运行期更新，key=`(kind,MediaPosition)`，kind ∈ {TransportRecovery, Resume, GroupResume}；单调 ordinal 防止回滚 | 新加入成员直接拿存储值，不再从首个保留 AU 推导 |
| 发送节拍 | Windows 高精度 waitable timer（`CreateWaitableTimerEx` 高精度 flag、100ns 相对 due time），避免 `Task.Delay` 被系统定时器周期取整 | 发送端抖动直接影响组同步精度 |
| 观测指标 | `MaximumInterReceiverSendSkewMilliseconds`、`ReceiverReportedLatency/RtpPacketCount/Bitrate`、`MediaTimelineRebases` | 用于判断“松同步”是否退化 |

**与 AirPlay 2 的差异**（表格见 §8.4）：AirPlay 2 用 PTP 让每个接收端独立按锚点 playout；MiPlay 把时间线全部压在发送端，接收端只是“按给定 PTS 播”，因此**发送端一卡，全组一起卡**。

> 注：本表「共享 PTS」行的 PCR 公式 `(mono-delay)×27` 只描述 **Windows 旧模式**；共享组（0.2.4.39+）改用打包瞬间 PCR（§8.2 两模式表），以 23 号证据为准（§9.2 更正 25）。

来源：[MP-REV-1] `MiPlaySharedOutputTimeline.cs`、`MiPlaySharedSendCompletionCoordinator.cs`、`MiPlaySharedTimeOffsetState.cs`、`MiPlayMediaPacingClock.cs`、`MiPlaySharedAudioSession.cs`（A/B）；`.research/mpfw/docs/miplay-tablet-output-timestamps.md`。

### 8.6 组启动门控（Windows 共享组实现，16 步）

整条起播链是“控制面引导 → 三条反向 TCP → RTSP READY/PLAY → 首 `TIME_OFFSET` → 媒体与有序跑道同步 → 被动等播放状态”。任一步超时都会在对应阶段失败，不会“部分出声”。

| # | 阶段 | 条件/动作 | 超时/阈值 | 失败现象 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 1 | 8899 控制引导 | 收 `0x0028` → 9 帧引导 → 预开播心跳 | — | `0x0058` 后无 `0x0059` → S12 `10053` | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:29-52`（B） |
| 2 | 采集/编码器启动 | 与 RTSP 并行，不阻塞 Open | — | aac_mf 首包约 4.2 s | 同上 `:683-724`（B） |
| 3 | Open 前置断言 | TCP listener、UDP 应答器、反向连接容量 3、AAC/TS 管线就绪 | — | 任一不满足拒发 Open | `MiPlayLegacySystemAudioSessionRunner.cs:541-545`（A） |
| 4 | 发 7 帧控制台账 + `Open 0x0000` | 载荷 WFD URL | — | 台账不匹配即失败 | 同上 `:550-559`（A/B） |
| 5–7 | 三条反向 TCP | RTSP / 辅助 / 音频 | 各 **10 s** | 三条各自超时错误 | 同上 `:569-574,604-609,618-626`（A） |
| 8 | 启动跑道 | 14 AU 有序预缓冲（迟到成员 47 AU） | — | 编码/注册失败 | 同上 `:627-641`（A） |
| 9 | PLAY / 首 `TIME_OFFSET` | 等 RTSP PLAY 与首偏移 | **10 s** | 未达 PLAY 超时 | 同上 `:651-656`（A） |
| 10 | `SetMediaInfo 0x0012` | 11 字段 JSON（Windows/System Audio） | — | 写失败/JSON 非法 | 同上 `:657-681`（A） |
| 11 | 组 `TIME_OFFSET` | 首成员算候选 → 组内单值 | 写 **3 s** | 组内不一致拒绝 | 同上 `:682-703`（A） |
| 12 | RTSP 后置就绪 | 0.2.4.31+ **不等**首偏移 ACK | 10 s | 超时 | 同上 `:704-709`（A） |
| 13 | 媒体屏 + 跑道屏 | `SynchronizeMediaAsync` + `SynchronizeAccessUnitRunwayAsync` | — | 组不齐 | 同上 `:713-719`（A） |
| 14 | 后置控制/心跳锚定 | 心跳锚到开播前最后一拍（`preOpen + 5 s` 整数倍） | 5 s/15 s | 心跳错拍导致误判死 | 同上 `:739-759`（A/B） |
| 15 | 播放状态就绪 | 等 `first-audiopcm=1` + `state=2`（**被动**，不发 Pause/Resume） | 超时锚定首媒体写 | 旧实现把取消 Task 当就绪 | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:416-460,683-724`（B） |
| 16 | 开流 | 21.333 ms 节拍写 RTP；首媒体写触发就绪超时锚点 | 媒体写 **3 s** | socket 阻塞 → 移除成员 | `MiPlayLegacySystemAudioSessionRunner.cs:31,2232`（A） |

liveness 汇总：心跳 **5 s** 发送、**15 s** 无活动判死、**1 s** 检查周期、命令 ACK **3 s**、媒体写 **3 s**、启动各段 **10 s**（`MiPlaySharedRuntimeControlChannel.cs:10-12`；`MiPlayLegacyStreamingHeartbeatPlan.cs:14`，A）。官方发送端真机播放期只发 `0x0040`/`0x0000` + 普通心跳 + 等 `0x0022`，不主动 Pause/Resume（`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:416-460`，B）。

### 8.7 延迟数字总表（设定 vs 测量 vs 未测）

| 量 | 数值 | 类型 | 来源 |
| --- | --- | --- | --- |
| 播放延迟常量（5 GHz） | 800 000 µs | 设定（协议常量） | `MiPlayProtocolConstants.cs:99`（A） |
| 播放延迟常量（其他网络） | 1 000 000 µs | 设定（默认 `TIME_OFFSET` 提前量） | 同上 `:100`（A） |
| 播放延迟常量（系统音频） | 0 µs | 设定 | 同上 `:101`（A） |
| 播放延迟允许范围 | 0–2 000 000 µs | 设定 | 同上 `:102-103`（A） |
| 启动预缓冲 14 AU | 298.7 ms | 设定（1 AU=21.333 ms） | `MiPlayLegacySystemAudioSessionRunner.cs:627-641`（A） |
| 迟到成员历史 47 AU | 1 002.7 ms | 设定 | `MiPlaySharedStartupAccessUnitBuffer.cs:12-15`（A） |
| 编码输入窗口 12 AU | 256 ms（旧 16 AU=341.3 ms） | 设定（0.2.4.48 改） | `MiPlayEncoderInputWindow.cs:14`（A） |
| 采集初始缓冲 | 40 ms | 设定 | `MiPlayLegacySystemAudioLiveValidationEvidence.cs:43`（A） |
| 编码内容年龄（16 AU → 12 AU） | 355–376 ms → 292–328 ms | 实测（回放） | `.research/mpfw/docs/miplay-tablet-output-timestamps.md:1127-1140`（B） |
| 长播内容年龄 | 396–435 ms（16 AU 期） | 实测（23 min 级） | 同上 `:702-709`（B） |
| `TIME_OFFSET − 首 PCR` | ≈994.7 ms（约 1 s 类） | 实测反推（抓包） | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:325-333`（B） |
| 平板公式与抓包回算差 | 5.290 ms（<1 AU） | 实测（抓包快照） | `.research/mpfw/docs/miplay-tablet-output-timestamps.md:824-826`（B） |
| aac_mf 首包启动延迟 | ≈4.2 s | 实测（单次，含冷启动） | `.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:683-724`（C） |
| 声学延迟探针（一次） | 530 ms，相关系数 0.888 | 实测（单次、非配对） | `.research/mpfw/docs/miplay-tablet-output-timestamps.md:164-172`（C） |

**未测**：PC→人耳端到端延迟；多音箱真实声学同步误差（未做配对麦克风测量）；接收器内部播放缓冲深度（只能由 PCR 反推）。UI 上 0–2000 ms“缓冲延迟”= 发送端 `TIME_OFFSET` 提前量，不是实测延迟（`.research/mpfw/android/README.md:37`；`.research/mpfw/README.md:106`，B）。

## 9. 未解缺口与更正记录

### 9.1 缺口清单（按对实现的影响排序）

| # | 缺口 | 影响 | 现状/建议 |
| --- | --- | --- | --- |
| 1 | **Lyra/Continuity 受信任身份**如何取得（非小米系统、不 root） | 发送端/部分 HyperOS 机型可能需要它才能进投送列表；**接收端不受影响**：真机上密钥由 8899 的 `SetMirrorKey` 直接下发（§3.5/§6.7），无需 Lyra | D（身份来源）；接收端已可用（A） |
| 2 | `0x1401` 各 type 字段的位/枚举语义 | 决定认证组合，影响兼容更多固件 | C；只确认 S12 的 `(1,4,1,1,2)` 可用 |
| 3 | `DealSafetyDone` 之后**官方第一条业务命令** | 决定 modern 路线能否真正开播 | 被动抓包从会话中段开始，无法确定；需 fresh-session 抓包或固件动态调试 |
| 4 | `0x0058` 首帧源身份的接受条件 | Windows/第三方源身份被 S12 拒绝（10053） | 官方身份已复原（80B 明文），但仍被拒 → 缺“上下文/证书/账号”条件 |
| 5 | `0x0022` 通知的完整字段表 | 影响状态机与 UI 同步 | 已恢复复合体骨架：`first-audiopcm(+buffer-time)`、`mediaInfo/mediaInfoEx`、`state(2/3)`、158 B 体指纹（§7.5）；字段名已知，`status`/`mDeviceState` 取值含义未闭合（B/C） |
| 6 | 歌词/按键是否有协议通道 | 影响桥接能力边界 | 封面/艺人/专辑/时长已证存在（§7.2）；歌词仅 `needLrc` 无通道、按键回传无证据（D，不能当“确定没有”） |
| 7 | 各固件版本（LX06 1.88.51/1.94.13、S12 2.1.x、新澎湃 OS）的 8899 行为差异矩阵 | 兼容性 | 认证维度见 §4.7；时钟/控制维度见 §4.7.1（B/C） |
| 8 | KCP/MPT 的真实握手与重传行为 | 影响 TCP interleaved vs KCP 选择 | KCP 参数已静态恢复，未真机验证 |
| 9 | 音箱侧 reaper/keepalive 精确阈值 | 影响长连接稳定性 | **已恢复**：心跳 5 s、15 s 无活动判死、1 s 检查（A，§3.4/§8.6）；单音箱与共享组一致 |
| 10 | 接收端→发送端的**按键/遥控事件**通道 | 桥接时无法把音箱按键映射回手机/AirPlay | 8899/mDNS/RTSP 均未见；`0x0022` 是状态通知（D） |
| 11 | **歌词**传输通道 | 只能从上游取歌词 | 仅 `needLrc` 能力位，无字段/通道证据（D） |
| 12 | **视频/镜像**投送的编解码与协商细节 | 屏幕镜像能力未知 | `mirrorMode=2`/`0x002e AddMirror` 入口存在；无 RTP/DRM 证据（D） |
| 13 | 组内**严格同步**的上限与补偿算法 | 影响全屋播放体验 | 发送端时钟主 + AU 栅栏已复原（§8.5），设备侧实测“接近但不严格” |
| 14 | PES 加密的**真实范围**（整 AU vs 前 256B） | 决定解密实现是否正确 | 暂定：接收端按“前 `min(len,256)//16*16`、余数明文”实现（§6.7，真机 A）；发送端静态“整 AU”记为 Lyra 分支口径（§6.3）；同一会话两端对照未完成（C） |
| 15 | SafetyData **首帧 IV** | 只能从第二帧起解（已知明文偏移 16） | MPFW 入站首帧需用“`authKey` 前半段作 IV”的 workaround（§4.6.1）；`MiPlayCapturedSafetyDataChainDecryptor` KnownPlaintextOffset=16，首帧首块仍未知（C） |
| 16 | 手机对 Lyra **历史缓存端口**（曾 60949）的失效条件 | 影响兼容性 | 需同时监听 SRV 端口与 `LEGACY_KCP_PORT`（§4.9.5） |
| 17 | 手机在“直连 8899”与“Lyra 隧道”之间的**选择条件** | 决定接收端要不要实现 Lyra 分支 | 仅按线上第一帧分支处理（§4.9.6）；触发条件未知（D） |
| 18 | 节目表刷新位置两说（代码 13+5k vs 早期实跑 0/10/15/20…） | 接收端兼容性 | 以代码 13+5k 为准；用 0.2.4.48 重抓确认（B，§6.2） |
| 19 | 多音箱真实声学同步误差未测 | 不能承诺“同步”精度 | 仅时间线一致性与一次 530 ms 相关系数；需配对麦克风测量（C，§8.7） |
| 20 | 63 台上限未做规模验证 | 大组稳定性未知 | 代码/协议上限已证（A），实机仅 2–3 台（C） |
| 21 | `PcmFrameBuffer.MaximumBufferMilliseconds` 数值未知 | 采集环形缓冲上限不明 | sparse clone 缺 `src/DLNACast.Core/Audio`；仅见引用 `MiPlaySharedAudioSession.cs:183`（C） |
| 22 | 运行期 `TIME_OFFSET` 响应“观察即忽略”的边界未逐版本验证 | 旧版本可能因非 200 断流 | 0.2.4.31/.35/.38 已按版本记录；跨固件未验证（B） |
| 23 | 单音箱路径与共享组路径的时钟行为差异未系统对照 | 单台与多台表现可能不同 | 已知：单台仍等 ACK、PCR 用旧模式；共享组不等 ACK、PCR 共享模式（A/B，§8.2） |

### 9.2 更正记录（保留旧结论，避免后续 Agent 重复踩坑）

1. **`1155/TCP`（`appsData` 中 app 5 前两字节 `0x0483`）不是控制端口**：两台 S12 上 1155/33540 均不可用，8899 可用。旧结论撤回（`miplay-research.md:16-20`）。
2. **`0x0028` 不是现代 SafetyAuth**：它是旧式挑战；现代认证是 `0x1402`。旧称已撤回。
3. **`0x1401 result="0"` 不是拒绝**：两台 S12 在 `result=0` 后继续发加密 `0x1402`；早期代码曾把 `"0"` 当失败。
4. **`LX06` 固件版本 ≠ `0x0037` 返回的 `2.1.5091615`**：后者是 8899 会话里设备返回的版本帧原始值，不能解释为 LX06 固件版本；LX06 只以 `1.94.13` 为准。
5. **`FusionPlay-Android` 是 AGPL-3.0-only**，不是二手资料说的 MIT（见 06 章 §7.3）。
6. **`openMiPlay/MiPlayForWindows` 不存在**；真实项目是 `SUlTlUS/MiPlayForWindows`（06 章 §7.2）。
7. **`0x0040 SetPlaySource` 的 payload 不是 `playpage`/空 JSON**：官方真机是 `{"ref_channel":"controlcenter","ref_function":"single_room","ref_content":"music_qq"}`（某抓包路径）；不同入口/路径可能不同，需按抓包核对。
8. **本仓库 `vendor/castfabric` 副本中不存在** `lyra`、`mediaInfoEx`、`SetMirrorKey`、PES 封装、媒体层 AES、5355 响应器、u16 交织帧、NOTIFY 5/6/7 编号（`docs/drafts/30-local-evidence.md` §4.8，全仓 0 命中；**注意这只是该副本的状态，不代表协议层不存在**——MPFW 真机证据中 `mediaInfoEx` 存在，见 §7.5 与更正 11）。早期据 README 整理的“行为补丁”清单是**本项目自身实现**的描述，不是 castfabric 第三方库的事实；写实现时不要把两套来源混用。Lyra/OPack/SafetyData 的正面证据在 MiPlayForWindows 侧（`.research/mpfw`），而 castfabric 的 appsData 实际只有 `{"mico":{"device_id":"<uuid>"}}`。
9. **“MiPlay 无任何元数据”不成立**：`0x0012 SetMediaInfo` 的 JSON 含 `mTitle`/`mSourceName`/`mDeviceState`（A 级实抓）；但**封面/歌词/艺人/专辑仍无证据**。命令表亦已补全 `0x0002/0x0004/0x0006/0x000c/0x0010/0x0012/0x001c/0x0416` 等（§3.3，castfabric `protocol.py:25-66` 与 MPFW 真机记录双证）。
10. **“元数据只有 `mTitle`/`mSourceName`”过时**：真机 2026-11-16 载荷键序为 `mArtist,mAlbum,mTitle,mDuration,id,mCoverUrl,status,volume,mExtension,mArt,mSourceName,mDeviceState`；`mDuration` 单位 **ms**，`mSourceName` 是**发送设备名**（§7.2，A）。
11. **`mediaInfoEx` 的存在性口径更正**：`vendor/castfabric` 副本没有它，但 MPFW 真机证据中 `0x0022` 复合通知（以及部分记录的 `0x001b` ACK 回显）里**存在** `mediaInfoEx`；解析器必须跳过未知字段而不是断会话（§7.5）。
12. **媒体 TCP 分帧不是 u16**（旧结论撤回，见更正 19）：MiPlay 音频连接是 `'$'`+**24-bit BE 长度**；`'$'+channel(1)+u16 BE len` 只适用于 RTSP interleaved 控制连接。旧文“本项目真机确认 u16”未区分连接类型，按 §6.8 更正（C/待复核）。
13. **`SafetyAuth` 的 `result` 不是恒 `"1"`**：MPFW 原生抓到 ack `result="1"`，本项目真机回 `"0"` 时手机同样接受；实现应按“对端是否继续”判定，而不是写死值（§4.3）。
14. **PES 加密范围未闭合**：C# `MiPlayAudioAccessUnitCipher` 静态=“整 AU 全 16B 块 CBC、尾部明文”；真机接收端观测=“只解 `min(len,256)//16*16` 前缀、其余明文”。两者可能分别描述**发送端编码前**与**接收端 PES 载荷**口径，尚未用同一会话两端对照闭合（§6.3 vs §6.7）。
15. **密钥派生的拼接顺序存在冲突（C/D，待复算）**：MPFW native 记录为 `peerIPv4+peerPort+localIPv4+localPort`（发送端角色，§4.4），本项目 Python 为 `localIPv4+localPort+peerIPv4+peerPort`（`safety.py:60-65`）。**很可能是角色差异**（发送端 peer-first、peer/接收端 local-first，§4.4 已列两个 native 入口 `DeriveType1SafetyKey`/`DeriveType1SafetyKeyForPeerSourceRole`），需用一次互验成功会话的 TCP 四元组 MD5 复算确认；未确认前不要同时引用两种顺序。
16. **TXT `sec=2` 不是普适值**：S12 观测 `sec=2`，真机对齐代也实测 `sec=0`；按枚举解析，勿硬编（§4.8.1）。
17. **运行期 `TIME_OFFSET` 不是门控**：原生发送端更新后**不等待 ACK**；mpfw source 侧状态机会等 ACK，是实现选择。旧文“运行期更新需匹配 ACK”的强表述撤回（§8.2）。
18. **DHCP 导致 IP 标签过期**：旧文“`.4`=7503 / `.7`=6333”已过期；2026-08-07 观测 `192.168.10.3`=小爱音箱-7503（次卧的小爱音箱 Pro）、`192.168.10.4`=小爱音箱-6333（客厅的小爱音箱 Art），成功可听会话目标是 `.3`。IP 只是观测时端点，引用时须带日期/设备名（`.research/mpfw/docs/miplay-research.md:663-677`，B）。
19. **媒体 TCP 分帧统一为 `$`+24-bit BE 长度**（MiPlay 音频连接）：不要用 RTSP `channel+u16` 头解析该连接；只有 RTSP interleaved 控制连接才用 u16（§6.8）。
20. **5355 `_miplay_lan._tcp` 路线降为 C 级未验证**：MPFW 全库无 5355 实现/抓包；05 章与 `miplay_advertise.py` 属实现侧证据。不要把 5355 当必需项（§2.4，C）。
21. **`0x0001` 存在但未恢复**：抓包中被提到（疑似 `0x0000` Open 的 ACK），源码未恢复命令名/载荷；不要臆造其结构（C）。
22. **“组级总音量 + 单音箱音量两条命令路径并存”不成立**：实现层只有接收器音量 `0x000C`（逐成员），无组级聚合命令；README/android 的“总音量”是 UI/目标描述，不是已实现协议路径（A/C，§8.3）。
23. **“Pause/Resume/Stop 均为组级广播”需收窄**：仅 Pause/Resume 走组代次广播；Close/Stop 逐成员，移除单台不关闭整组（A/B，§8.3）。
24. **§6.4 的“只接受已协商音箱 IP 的完整 40 B”是 Windows 单音箱策略**，不是原生行为：原生对任意正长度包应答（零填充/截断）、不校验源 IP；offset/rate/anchor 拟合由接收端完成（A，§6.4）。
25. **§8.5「共享 PTS」行的 PCR 公式只适用于 Windows 旧模式**：共享组 0.2.4.39+ 的 PCR 取打包瞬间 `packetizationNowUs×27`（base+9bit ext、全员同值）；`(captureUs−delay)×27` 仅单音箱/旧版（A，§8.2 两模式表）。

## 10. 对实现者的最小可行路线（建议）

1. **接收端（把 MiPlay 音箱虚拟给手机）**：实现 mDNS `_mi-connect._udp`（含 TXT/appsData）+ TCP 8899 legacy-clear（server-first `0x0028`、正确处理 `0x0036/0x0029/0x001e/0x0058/0x0034/0x0040/0x0000`）+ 反向 WFD RTSP + RTP/TS 接收；先不要碰 SafetyAuth。
2. **发送端（把 AirPlay/PC 音频投给小米音箱）**：先做 8899 client（legacy-clear 顺序，§5.1）+ `Open` 自带媒体端口 + WFD RTSP server + AAC/ADTS/TS/RTP 打包；用 golden frame 哈希校验编码器。
3. **多设备**：先单台跑通，再加组时间线与 40 字节校时；同步精度要求高时优先考虑“每台独立发送 + 统一时间线”，不要依赖设备侧严格同步。
4. **桥接（AirPlay 设备 ↔ MiPlay）**：MiPlay 侧映射“播放源/状态/音量/暂停/曲目元数据/封面”；歌词与按键没有 MiPlay 通道，权威来源保留在 AirPlay 侧（`text/parameters`/DACP），见 05 章。
5. **发现层**：以 5353 mDNS（`_mi-connect._udp` + TXT/appsData）为主即可被大多数机型发现；5355 单播 DNS-SD 与 `_lyra-mdns` 的 `AppData` 长 blob 只在兼容个别机型/走 Lyra 时补（§2.4 为 **C 级未验证**，§2.5）；若实现 5355，保证 `idHash` 与 5353 逐字节一致。
6. **HyperOS 新手机连不上 8899 时**，先查是否走了 Lyra 通道（§4.9）：需要 `_lyra-mdns._udp` + KCP(UDP) + `0x21` 协商；不要只监听 8899 等待。

---

**本章证据限制**：核心来源 MiPlayForWindows **无 LICENSE 声明**，本章只引用其**研究记录与事实**，不复用其代码；与 Para-Ecoli/miplay-bridge、vendor/castfabric 交叉一致的条目按 B 级处理，单来源条目按 C 级。所有“实测”均为第三方项目公开记录，本报告未自行抓包验证。
