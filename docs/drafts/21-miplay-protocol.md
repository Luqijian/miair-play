# MiPlay / 小米妙播协议机制调研（草稿）

> 状态：draft v1（2026-11-18）。范围：局域网内「手机妙播 → 接收端」方向的线级细节，并标注 AirPlay 桥接相关的差异点。
> 置信度：**A** = 一手源码行 / 真机抓包字节 / 官方文档；**B** = ≥2 个独立来源一致；**C** = 单源或逆向推断；**D** = 未知或仅有否定证据。
> 证据源约定见 §0 与附录 C；跨两套独立实现的结论优先标 B。

## 关键结论（Top 5）

1. **发现是 mDNS + 单播 DNS-SD 双栈，不用 SSDP**：mDNS 同时注册 `_mi-connect._udp`（SRV 56666）与 `_lyra-mdns._udp`；另有 5355/udp 上的单播 DNS-SD 服务名 `_miplay_lan._tcp`（SRV 8899）。TXT 的 `appsData` 是自定义二进制容器（内含 `mico.device_id` JSON），不是 plist（A，`src/miair_play/discovery/miplay_advertise.py:27-84`、`identity.py:26-94`；B，`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMdnsQuery.cs:8-9`）。
2. **控制面是两代并存**：老设备/老系统只走 TCP 8899 明文 9 字节帧头 + 挑战应答；HyperOS 手机先通过 MiConnect/Lyra（KCP over UDP 8899）建 0x21 加密通道，再在 TCP 8899 上走 Safety 状态化 AES-128-CBC 通道（A，`src/miair_play/lyra/protocol.py:625-710`、`miplay/control.py:200-269`；B，mpfw `MiPlaySafetyDataCodec.cs`、`MiPlayLegacyAudioSourceSession.cs`）。
3. **投送是「反向 WFD」**：手机在 `Open` 里给出自己的 RTSP 端口，接收端主动回连手机并**由接收端发 SETUP**、手机发 `TIME_OFFSET`；媒体在接收端发起的第 3 条 TCP 上以 `RTP/AVP/TCP;interleaved` 形式下发（A，`miplay/rtsp.py:197-328`、`.handoff/attachments/real-frame-facts.md`）。
4. **媒体封装是 AAC → ADTS → PES → MPEG-TS → RTP（PT=33）**，PES 载荷前部 256 字节用 `streamKey`/`streamIV`（16 字符 ASCII）做 AES-128-CBC 前缀加密，IV 可被 PES 私有数据覆盖，CBC 链状态跨 PES 持久（A，`miplay/media.py:178-339`；B，mpfw `MiPlayAudioAccessUnitCipher.cs`）。
5. **多设备「全屋播放」由发送端做时基主**：一个采集源、组级共享 `TIME_OFFSET` 与 RTP 媒体起点，每个接收端各自一条 RTSP 会话，按 AU 边界做写完成栅栏；最多 63 台，**不承诺严格同步**（A，mpfw `MiPlaySharedAudioSession.cs:15`、`MiPlaySharedOutputTimeline.cs`；B，`.research/mpfw/docs/miplay-research.md` MP-CAP-4）。

---

## 0. 证据源与置信度基线

| 编号 | 证据源 | 形态 | 授权/可用性 | 本报告用途 |
|---|---|---|---|---|
| MP-LOCAL-1 | 本仓库 `src/miair_play/`（Python 0.2.0，冻结线） | 可运行接收端 + 真机验证补丁 | 本仓库 | 主证据（行号精确） |
| MP-LOCAL-2 | 本仓库 `miaird/src/`（Rust 0.3.0，迁移目标） | Rust 实现 + 单测 | 本仓库 | 交叉校验 / 新发现 |
| MP-LOCAL-3 | `.handoff/attachments/*.md`（2026-11-14~16 真机） | 抓包日志、失败诊断表 | 本仓库 | A 级真机字节 |
| MP-REV-1 | SUlTlUS/MiPlayForWindows（`.research/mpfw`，commit `9182c5f`，2026-09-03） | C#/.NET 逆向实现 + 43 篇 docs | **无 LICENSE**：只读引用、不复制 | 结构、常量、命令/加密细节 |
| MP-REV-2 | Para-Ecoli/miplay-bridge（Go） | 独立接收端 | CC BY-NC-SA 4.0 | 交叉验证（B） |
| MP-REV-3 | rosienosiesie/FusionPlay-Android | C#/Android 客户端 | AGPL-3.0-only | 反向 WFD/PES 细节来源 |
| MP-OFF-1 | 小米妙播开发者文档 pId=1944 | 官方 | 公开 | 仅 SDK 层，无线格式 |
| MP-CAP-1..5 | mpfw 仓库内记录的抓包/固件证据 | pcap/反汇编/真机日志 | 第三方公开 | A 级旁证 |

> MP-REV-1 无许可证，本报告只做事实引用与交叉比对，不复制其代码；实现时须以本项目真机结论（MP-LOCAL-1/3）为准。

---

## 1. 设备发现

### 1.1 服务类型与端口总表

| 用途 | 服务名 | 传输 | 广播/应答 | SRV 端口 | 证据 | 置信度 |
|---|---|---|---|---|---|---|
| 妙播/MiConnect 主发现 | `_mi-connect._udp.local.` | mDNS 5353/udp | PTR/SRV/TXT/A | 56666 | mpfw `MiPlayMdnsQuery.cs:8`；`src/miair_play/discovery/miplay_advertise.py:238-263` | A |
| Lyra 现代传输发现 | `_lyra-mdns._udp.local.` | mDNS 5353/udp | 同上（TXT 为长 `AppData` blob） | 5353（本项目注册值）/ 56666（真机 SRV 观察） | `miplay_advertise.py:24-25`；`identity.py:178-198`；`lyra/mpt_server.py:64` | A/B |
| 5355 单播 DNS-SD | `_miplay_lan._tcp` | UDP 5355（含 224.0.0.251 组播查询） | PTR/SRV/TXT/A，SRV=8899 | 8899 | `miplay_advertise.py:27-84` | A |
| 老固件 mpas 内置字符串 | `_miplay_audio._tcp.local.` | mDNS | 由 mpas/IDM 注册 | — | `.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md`（文件偏移 0x12d058） | C |
| Lyra 逻辑服务名 | `com.milink.service:smartplay` | protobuf 载荷内 | 非 DNS-SD | — | `lyra/protocol.py:65-75` | A |
| Lyra/IDM 业务 URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | 应用层 | — | — | mpfw `MiPlayMdnsCapabilities.cs:30`、`MiPlayContinuityMiplayAudioChannelProfile.cs` | A |

其它端口（供桥接实现监听）：TCP **8899** 控制；KCP/UDP **8899** 加密控制通道（Lyra 建链后）；UDP **56666** mDNS SRV 端口 + CoAP 默认端口（mpfw `MiPlayCoapMessageCodec.cs:50`）；TCP **7236** 默认媒体端口（AddMirror，mpfw `MiPlayProtocolConstants.cs:85`）；手机侧 **动态** RTSP 端口（`Open` 载荷里给出，真机样本 37947/39453/41467）。

### 1.2 mDNS 行为（5353）

- IPv4 组播 `224.0.0.251:5353`；PTR 查询 QCLASS=`0x8001`（QU 位 + IN，请求单播应答），TTL=255（mpfw `MiPlayMdnsQuery.cs:12`、`MiPlayMdnsDiscovery.cs`）。本项目用 zeroconf 注册，`IPVersion.V4Only`，只绑 advertise 地址（`miplay/receiver.py`）。
- 实例名 = `device_id`（真机为 MAC[2:6] 大写 hex，8 字符）；`server` = `<device_id>.local.`；TTL 120（`miplay_advertise.py:238-263`）。
- 解析规则：实例名须以 `.<serviceName>` 结尾；friendlyName 取 TXT `name`，否则取实例名前缀；端口取 SRV，回退 TXT `port`；地址优先 SRV target 的 A 记录，否则用应答源地址（mpfw `MiPlayMdnsMessageParser.cs`）。**注意**：Lyra 传输要求「响应源 IP = A 记录 IP」，否则丢弃整条记录（`lyra/mpt_server.py:9-12`）。

### 1.3 `_mi-connect._udp` TXT 键表（真机对齐代）

| 键 | 样本/取值 | 语义 | 出处 | 置信度 |
|---|---|---|---|---|
| `name` | `书房音箱` | 显示名 | `identity.py` | A |
| `version` | `196608`（=3<<16）/ 老代 `65545` | packed 版本（major=>>16, minor=&0xFFFF） | `identity.py`；mpfw `MiPlayMdnsCapabilities.cs` | A/B |
| `apps` | `[5]` | 应用位图/列表，5=妙播音频 | `identity.py`；mpfw `MiPlayMdnsCapabilities.cs:29` | A |
| `dev` | `4` | 设备大类（4=音箱/TV 类，见 §5） | `control.py:271-293` | A |
| `sec` | `0`（真机）/`2`（CastFabric 旧） | 安全等级：0=None/1=Communication/2=Transport/3=Both | mpfw `MiPlayMdnsCapabilities.cs` | A |
| `flags` | `AA==`（base64） | 能力位图 | `identity.py`；mpfw | A |
| `idHash` | 4 字符 | 身份哈希；真机不可由 MAC/UUID 推导，**mDNS 与 5355 必须逐字节一致** | `identity.py`；`miplay_advertise.py:27-84` | A |
| `mac` | `base64(mac[0:3]) + base64(mac[3:6])` | 蓝牙/网卡地址分段 | `identity.py` | A |
| `appsData` | 104 B blob（base64） | 见 §1.4 | `identity.py:63-72` | A |
| `MediumType` | `256`（=WifiLan1） | MiConnect 介质位图 | `identity.py`；mpfw `MiPlayContinuityMediumTypes.cs` | A/B |
| `DebugInfo` | `{msg:reply, ifname:wlan0, v4:<混淆IP>}` | 调试信息，IP 中间两段每字符 `c→chr('#'+c)`（0→`#`…9→`,`） | `identity.py:102-120` | A |

### 1.4 `appsData` 的两种代际布局

老代（CastFabric 通用实现，`miplay/mdns.py:30-62`）：

```text
容器: 0x81 0x00 <len:1>
payload:
  u16 BE 0x0483 (1155, 业务标识)
  u16 BE control_port
  [4] = (sha256(device_id)[0] & 0xFC) | 0x02  + digest[1:6]
  24 × 0x00
  JSON: {"mico":{"device_id":"<uuid>"}}
整体 base64 后写入 TXT appsData
```

真机对齐代（`identity.py:26-29,63-72`）：`appsData` = `0x01 0x66` + 102 字节 payload：

```text
00 00 22 c3   ; control_port = 8899
<mac:6>
00 00 01 9f 47 04 9b a4   ; 常量尾巴（旧实现观察值）
00×8
01
{\n\t"mico": {\n\t\t"device_id": "<uuid>" \n\t} \n} \n   ; 含换行/制表的原始 JSON 模板
```

mpfw 的解析器按「**应用槽位位图**」解析：首字节 bit0..6 对应 app slot、bit7 表示续行；每个置位 slot 后跟 1 字节长度 + payload；调用方须消费未知名 slot 的长度（mpfw `MiPlayMdnsAppData.cs`）。这与上两代布局**不同**，属不同系统版本/不同服务的容器差异——桥接实现应优先「原样回显自己身份的 blob」，解析只作容错（C，mpfw 单源）。

### 1.5 `_lyra-mdns._udp` 的 `AppData`（长 blob）

真机 196 B 左右，整段 base64 后**按第一段固定 240 个 base64 字符**拆成多条 `AppData=`（`identity.py:31-34,75-94,178-198`）：

```text
00 40 05            ; 容器头
<device_id:4B>
00 02 01 04 0a 03 01 ee 15 01 01 40 02   ; LYRA_MID 常量
<len:1> <显示名>
0x24 <len:1> {"wlanMac":"AA:BB:CC:DD:EE:FF"}
0x24 <len:1> <内嵌 appsData 载荷：22 c3 + mac + 尾部常量 + mico JSON>
```

另附 `MediumType=256`、`DebugInfo`。该 blob 是手机识别「此设备支持 Lyra（现代通道）」的依据；S12 等老音箱 `lyra=False`（mpfw `docs/miplay-research.md`，A）。

### 1.6 UDP 5355 单播 DNS-SD 响应器

- 手机每 **4 秒**向 `224.0.0.251:5355` 发查询：QNAME = `\x0b_miplay_lan\x04_tcp\x05local\x00`（`miplay_advertise.py:27-84`）。
- 设备上线主动组播宣告 **3 轮、间隔 180 ms**；收到查询后经 tx socket（绑定虚拟音箱 IP）单播回复，保证**源 IP = 虚拟 IP**。
- 应答头：txid 回显、flags `0x8400`（QR+AA）、**QD=0**、AN=1、NS=0、AR=3；严格**不回显查询段**，否则手机解析错位丢包。
- 记录：1×PTR（`_miplay_lan._tcp`→实例名）、SRV（class `0x8001` cache-flush，**端口必须 8899**，target `miplay-<MAC 后 3 字节 hex>.local.`）、TXT（`appdata` = §1.7 JSON，`idhash` 与 mDNS 一致）、A（标准大端 IPv4）。
- TTL：单播响应 **10**、组播宣告 **60**。
- Socket 绑定优先级：`0.0.0.0:5355` → `224.0.0.251:5355` → `<虚拟IP>:5355`（末者只能收单播，靠宣告）；需 `IP_ADD_MEMBERSHIP(224.0.0.251, 虚拟IP)`、关闭组播回环、`IP_MULTICAST_IF=虚拟IP`（`miplay_advertise.py:166-193`）。

### 1.7 5355 的 TXT `appdata` JSON

```json
{"supportLyra":true,"mac":"AA:BB:CC:DD:EE:FF","ID":<int(mac[2:6]) & 0x7FFFFFFF>,"type":3,"idhash":"<4字符>","extraAbility":0}
```

`type=3` 真机观察为「TV」。`identity.py:217-234` 注释：把 `type` 改成 4 不影响手机分类——手机仍归入 nearby/TV 面板，只提供遥控器/投屏，**音频投送列表里不显示**；音频投送需要同时满足 §5.1 的能力字段。

### 1.8 设备列表缓存 / 上线通告 / SSDP

- 上线通告：5355 主动组播 3 轮；mDNS 侧由 zeroconf 周期通告（本项目 TTL 120）。**未观察到**自定义「上线 NOTIFY」报文（D/否定证据：`_mi-connect` 的 NOTIFY 类型均为应用内 PTR 应答）。
- 手机侧缓存：真机日志显示手机把设备记为 `MiDevice{...}` 并在 TCP 保持 `ESTABLISHED` 时持续认定在线；认证后**不能**套 15 s 握手超时，否则手机心跳/`GET_MEDIA_INFO` 被掐断即掉线（`miplay/receiver.py`，A，2026-11-14 实测）。
- **SSDP：MiPlay 不用**。仓库中 SSDP 仅存在于 DLNA 实现（`vendor/castfabric/miair/app.py` → `miair.dlna.ssdp`）；`src/`、`miaird/`、`docs/`、`.handoff/` 无 MiPlay SSDP 引用（B，否定证据）。
- 发现-连接分工：mDNS/5355 只负责「找到 + 拿端口/身份」；真正的控制会话建立走 Lyra KCP 或直连 TCP 8899（§2、§8）。

---

## 2. 鉴权与加密

### 2.1 TCP 8899 命令帧格式

固定 9 字节头 + 载荷（A，`miplay/protocol.py:15-16,90`；B，mpfw `MiPlayProtocolConstants.cs:9`、`MiPlayCommandFrameCodec.cs`）：

```text
offset  size  field
0       1     magic = 0x24 ('$')
1       2     command  (u16 BE)
3       2     sequence (u16 BE)
5       4     payload_length (u32 BE, 上限 4 MiB)
9       N     payload
```

注意事项：
- `sequence` 在**同一方向**内递增；应答与请求同 seq（NOTIFY/Auth 是少数固定 seq 的例外，见 §6.1）。
- 载荷为空 ≠ 省略：`GetDeviceInfo` 空体是合法的；`Open` 载荷必须 NUL 结尾（有 Safety 通道时允许缺 NUL，`control.py`）。
- 媒体 TCP 帧**不是**此帧头，见 §4.1。

### 2.2 完整命令表

| 命令 | 值 | 方向（手机→接收端 / 接收端→手机） | 载荷 | 说明 | 来源 | 置信度 |
|---|---|---|---|---|---|---|
| Open / OpenAck | `0x0000` | → / 无 ACK | `wfd://IP:port?mirrorMode=N\0` | 启动投送 | `protocol.py:204-242` | A |
| Close | `0x0002`（C# 另列 ACK `0x0003`） | → | — | 结束投送 | `protocol.py`；mpfw | A |
| Pause / Ack | `0x0004`/`0x0005` | →/← | — | | 同上 | A |
| Resume / Ack | `0x0006`/`0x0007` | →/← | — | | 同上 | A |
| SetVolume / Ack | `0x000C`/`0x000D` | →/← | **raw 4B BE** 0..100 | 手机音量键 | `control.py`；mpfw `MiPlaySetVolumePayloadCodec.cs` | A |
| GetVolume / Ack | `0x000E`/`0x000F` | →/← | Get 空；Ack 5B tagged | 默认 38 | `control.py` | A |
| GetPosition / Ack | `0x0010`/`0x0011` | →/← | | | | A |
| SetMediaInfo / Ack | `0x0012`/`0x0013` | →/← | JSON 或 OPack | 元数据（§6） | `control.py:424-442` | A |
| GetMediaInfo / Ack | `0x0014`/`0x0015` | →/← | | 本项目回空 | | A |
| Heartbeat / Ack | `0x001A`/`0x001B` | →/← | 空 | 认证后仍走 Safety 包裹 | `protocol.py`；mpfw | A |
| GetState / Ack | `0x001C`/`0x001D` | →/← | Ack 5B tagged | OPENED/有媒体→2，否则 3 | `control.py:332-336` | A |
| GetDeviceInfo / Ack | `0x001E`/`0x001F` | →/← | 见 §5.2 / §5.3 | 设备能力核心 | `control.py:271-293` | A |
| Notify | `0x0022` | ←（少数 →） | OPack 见 §6.1 | 无 ACK | `protocol.py:245-249` | A |
| LegacyChallenge / Ack | `0x0028`/`0x0029` | 双向 | 数字串 / 40 字符 hex | 明文挑战应答 | §2.3 | A |
| AddMirror / Ack | `0x002E`/`0x002F` | →/← | 文本 `IP:port&from:IP&islocal:1` | 本地镜像准备，走 Safety | mpfw `MiPlayAddMirrorRequest.cs` | C |
| GetMirrorMode / Ack | `0x0034`/`0x0035` | →/← | Ack 5B | 本项目回 1 | `control.py:316-318` | A |
| SourceVersion / Ack | `0x0036`/`0x0037` | →/← | NUL 结尾版本串 | 回 `2.1.5091615\0`（本项目）；真机源 `1.0.1123012\0`/`3.1.6030516\0` | `control.py:235-247`；mpfw | A |
| SetPlaySource / Ack | `0x0040`/`0x0041` | →/← | JSON `{ref_channel,ref_function,ref_content}` | Open 前必备（有 Safety 时） | `control.py`；mpfw `MiPlaySetPlaySourcePayloadCodec.cs` | A |
| SetPosition / Ack | `0x0056`/`0x0057` | →/← | | 每秒进度 | `.handoff/.../real-frame-facts.md` | A |
| SetLocalDeviceInfo / Ack | `0x0058`/`0x0059` | →/← | JSON（§6.4） | 发送端身份 | `control.py`；mpfw `MiPlayLocalDeviceInfoPayloadCodec.cs` | A |
| SetMediaState / Ack | `0x005E`/`0x005F` | →/← | | 本项目仅 ACK | `control.py:385-386` | A |
| SetMirrorKey / Ack | `0x006C`/`0x006D` | →/← | JSON `streamKey/streamIV/authKey` | 媒体密钥 | `control.py:355-380` | A |
| SourceCapabilityUpdate / Ack | `0x0416`/`0x0417` | →/（本项目不回） | | 能力更新 | 真机日志 | A |
| SafetyInfo / Ack | `0x1400`/`0x1401` | 双向 | Safety 信封 | 安全通道协商 | §2.4 | A |
| SafetyAuth / Ack | `0x1402`/`0x1403` | 双向 | Safety 信封 | 互信 | §2.6 | A |
| （媒体播放器命令族） | `0x0044`/`0x0046` | — | — | 与 Pause/Resume 不同族，妙播音频未用 | mpfw 常量注释 | C |

### 2.3 Legacy 挑战应答

A（`miplay/protocol.py:120-124`；B，mpfw `MiPlayLegacySafetyChallengeCodec.cs:14-20`）：

```text
key       = lowerhex( MD5( utf8("0.0.0.0") ) )      # 32 字符 ASCII
challenge = 12~17 位 ASCII 数字串（本项目 15 位随机）
response  = lowerhex( HMAC-SHA1( key_bytes, challenge_bytes ) )   # 40 字符 ASCII
```

- 谁先发：**服务端/接收端先发** `0x0028`（真机 S12 与手机抓包均如此，MP-CAP-1/5）；手机回 `0x0029` 即认证通过。
- `0x0029` 载荷 = ASCII hex 字符串（不是二进制），`control.py` 严格校验。
- 老设备 `sec=0` 时可能完全不跑 Safety，仅此挑战（§8.2 legacy-clear）。

### 2.4 Safety 通道协商（0x1400/0x1402）

消息体 = 外层命令帧载荷内嵌「Safety 信封」：

```text
tagLen(1) | tag("cmd"/"ack") | valueType(1)=30 | payloadLen(u32 BE) | payload
```

A（`miplay/safety.py:34-36`；B，mpfw `MiPlaySafetyEnvelopeCodec.cs`、`MiPlaySafetyInfoCodec.cs`）。

**SafetyInfo offer（0x1400）** 字段（JSON，数值以十进制**字符串**序列化）：

| 字段 | 本项目 | mpfw 记录的 native 18.0.0.3 | 含义 |
|---|---|---|---|
| `authKeyTypes` | `1` | `1` | 认证密钥类型位图 |
| `authAlgorithmTypes` | `4`（SHA-256） | `7`（MD5|SHA1|SHA256） | HMAC 算法位图 |
| `integrityTypes` | `1` | `1` | CRC32/MPEG-2 |
| `aesKeyTypes` | `1` | `1` | AES key 材料类型 1 |
| `aesIvTypes` | `2` | `3` | IV 材料类型位图（2=后半，3=前后半） |

本项目收包要求：`authKeyTypes & 1`、`authAlgorithmTypes & 4`、`integrityTypes & 1`、`aesKeyTypes & 1`、`aesIvTypes & 2`（`safety.py:190-200`，A）。

**SafetyInfoAck（0x1401）** selection JSON（紧凑分隔符）：

```json
{"result":"0","authKeyType":"1","authAlgorithmType":"4","integrityType":"1","aesKeyType":"1","aesIvType":"2"}
```

（`safety.py`，A；mpfw 要求成对提供且非零。）

### 2.5 认证密钥派生与 AES 材料

```text
material = f"{localIP}{localPort}{peerIP}{peerPort}"     # 端口无分隔符
material' = 把 '0'..'9' 逐字符映射为 'a'..'j'
auth_key  = lowerhex( MD5( utf8(material') ) )           # 32 字符 ASCII
AES-128 key = auth_key[0:16] 的 ASCII 字节
类型1 IV    = auth_key[0:16]（前半）
类型2 IV    = auth_key[16:32]（后半）
```

A（`miplay/safety.py:60-65,148-150`；B，mpfw `MiPlaySafetyKeyDerivation.cs:13,55,72-84`）。两个**易错点**：

1. 本项目出站即使选了 `aesIvType=2`，实际用 `SafetyCipher(key, key)`（type-1 兼容）；入站同时尝试 `{type-2: key+nominal_iv, type-1: key+key}` 首次自动探测（`safety.py:151-159,295-310`，A）。
2. mpfw 在 S12 上观察到入站 IV 材料取 **type1（前半）**，与"type2 应是后半"的文档语义相反（`MiPlaySafetyKeyDerivation.cs:72-84`，C，仅 S12 单例）。

### 2.6 SafetyAuth 互信

```text
authMsg   = lowerhex( MD5( utf8(str(timestamp_us)) ) )     # 32 字符 hex
SafetyAuth(0x1402) payload = {"authMsg": authMsg}
对端 Ack   = {"result":"0","authMsgAck": lowerhex(HMAC-SHA256(authKey_ascii, authMsg_ascii))}
```

A（`miplay/safety.py:202-270`；B，mpfw `MiPlaySafetyAuthCodec.cs`：`MiPlaySafetyHashAlgorithm{Md5=1,Sha1=2,Sha256=4}`，算法 4 = SHA256）。注：mpfw 抓到 ack 默认 `result="1"`、本项目真机回 `"0"` 被接受——`result` 取值按对端接受为准，勿写死（C）。
本项目对 key 材料的三种可能（32 B ASCII 全长 / 前 16 B / hex 解 16 B 原始）用收到 ack 反推匹配（`safety.py:315-332`，A）——因为不同系统版本 `authKeyType` 语义有漂移。互信完成后进入 `ready`，之后所有业务帧载荷用 SafetyData 包裹。

### 2.7 SafetyData 状态化加密通道

9 字节头 + 密文（A，`miplay/safety.py:18,68-115`；B，mpfw `MiPlaySafetyDataHeaderCodec.cs:12-76`、`MiPlaySafetyDataCodec.cs`）：

```text
offset  size  field
0       2     header_length - 2   (u16 BE；v1 头为 7 → 字段值 0x0007)
2       1     version = 1
3       1     flags = 0xE0
4       1     padding_length (1..16)
5       4     integrity (u32 BE) = CRC-32/MPEG-2(密文) 的字节反转
9       N     ciphertext（N 为 16 倍数）
```

加密规则：

| 项 | 规则 | 出处 | 置信度 |
|---|---|---|---|
| 算法 | AES-128-CBC | 两实现一致 | A |
| key | §2.5 AES key（16 ASCII 字节） | `safety.py`；mpfw | A |
| 初始 IV | type1/material 规则，见 §2.5 | 同上 | A |
| 填充 | **零填充**，`padding = 16 - len%16`（1..16 字节 0）；对齐时补整块 | `safety.py:81-115`；mpfw | A |
| IV 链 | 每帧加密后 `IV = 本帧最后一个密文块`；解密同理 | 同上 | A |
| 方向 | 加密/解密各一个 CBC 上下文，同 key/IV 起步、各自推进 | mpfw `MiPlaySafetyDataSessionCipher.cs` | B |
| 完整性 | CRC-32/MPEG-2（poly `0x04C11DB7`，init `0xFFFFFFFF`）对**密文**计算，u32 BE 再做字节反转 | `safety.py:68-78`；mpfw | A |
| 解码校验 | 长度 16 倍数、flags 必须含 0xE0、尾部 padding 全 0 | 同上 | A |

> 抓包逆向时常见错误：把 v1 头当 7 字节（漏掉 2 字节长度前缀）或把 padding 当 PKCS#7。首帧无初始 IV 时，可用「前一帧最后一个密文块作下一帧首块 IV」的 ECB 模拟法解链（mpfw `MiPlayCapturedSafetyDataChainDecryptor.cs`，C）。

### 2.8 SetMirrorKey（0x006C）与媒体密钥

真机抓包（A，`.handoff/attachments/real-frame-facts.md`、`p2-open-mirrorkey-evidence.md`）：

```json
{"streamKey":"36cb5186f3224b3c","streamIV":"37b354b358f2467c","authKey":"e4b06abdd81a4ef0"}
```

| 字段 | 长度/格式 | 用途 | 置信度 |
|---|---|---|---|
| `streamKey` | 16 字符小写 hex，**按 ASCII 字节使用**（不是 hex 解码） | PES/ADTS 媒体 AES-128 key | A |
| `streamIV` | 同上 | 媒体 CBC 初始 IV（持久，可被 PES 私有 IV 覆盖） | A |
| `authKey` | 同上 | RTSP OPTIONS `authMsg` 的 HMAC key | A |

- 应答 `0x006D` 载荷 = 单字节 `0x00`；新密钥 = 新流，必须重置 PES 解密游标（`control.py:355-380`，A）。
- 该命令载荷在 Safety 通道建立后**被加密**，原始 hex 形如 `000701e00a...`（9 字节头 `00 07 01 e0 0a ...`）。
- 设备每次投送会重新生成三键；手机重试时 URL 端口和密钥都会变（观察到两轮）。

### 2.9 设备身份持久化

- `device_id` = MAC[2:6] 大写 hex（8 字符），手机日志里与 `lyraDeviceId` 相同（`.handoff/.../p2-control-handshake.md`，A）。
- `mico.device_id`（UUID）与 `device_id` 是两个标识：前者进 appsData JSON，后者进实例名/5355 `ID`。二者须**稳定持久化**（否则手机视为新设备）。
- `idHash` 真机不可推导、本地随机，但必须 mDNS 与 5355 逐字节一致（`identity.py`，A）。
- 挑战随机 15 位；密钥每流随机；接收端 `MIAIR_SESSION_REPORT` 记录会话（`receiver.py`）。

---

## 3. 投送协商：反向 WFD（RTSP）

### 3.1 为什么要「反向」

手机是媒体源与时钟源，但它**不监听入站媒体流**：`Open` 载荷把手机自己的 RTSP 端点交给接收端——

```text
wfd://192.168.50.<n>:39453?mirrorMode=1
```

（`control.py` 解析 regex；真机样本 37947/39453/41467，A。）

于是：
1. 接收端**主动回连手机**，建 3 条 TCP：RTSP 控制、image、media；
2. 三条连接的**本地源端口**写进 `SETUP` 的 `MultiPort: image_port=..;multi_port=..`，手机按源端口匹配数据通道（A，`receiver.py`；真机错误提示 `index:1 and ip:XXXX not match`）；
3. 出站必须 `local_addr=(虚拟音箱 IP, 0)`，否则手机 `stopMirror` → TEARDOWN；
4. `SETUP` 由**接收端**发起（与标准 WFD 相反），媒体从接收端发起的 media TCP 上流回来。

### 3.2 实测消息序列（手机为源，接收端为 sink；真机 HyperOS）

| # | 方向 | 报文 | CSeq | 关键头/体 | 备注 | 置信度 |
|---|---|---|---|---|---|---|
| 0 | 手机→接收端 | `OPTIONS` | 1 | 可带 `wfd_timer_server_port: <ipv4-int>:<port>` | 触发回连 | A |
| 1 | 接收端→手机 | `200 OPTIONS` | 1 | 若设了 authKey：`authKeyType: 2`、`authAlgorithmVal: 4`、`authMsgAck: <hex>` | 见 §3.4 | A |
| 2 | 接收端→手机 | `OPTIONS *` | 1 | `Require: org.wfa.wfd1.0`、`lib_version: "audio-speaker-mico-cloud 2.1.5091615"`、`authMsg: <32hex>` | 反向挑战 | A |
| 3 | 手机→接收端 | `200` | 1 | | 确认 | A |
| 4 | 手机→接收端 | `GET_PARAMETER` | 2 | 能力查询 | | A |
| 5 | 接收端→手机 | `200` | 2 | `Content-Type: text/parameters` + 能力集（§3.3） | | A |
| 6 | 手机→接收端 | `SET_PARAMETER` | 3 | `wfd_audio_codecs_v2: 1 1` 等选中项 | | A |
| 7 | 接收端→手机 | `200` | 3 | 空体 | | A |
| 8 | 手机→接收端 | `SET_PARAMETER` | 4 | `wfd_trigger_method: SETUP` | | A |
| 9 | 接收端→手机 | `200` | 4 | 空体 | | A |
| 10 | 接收端→手机 | `SETUP rtsp://<source_ip>/wfd1.0/streamid=0` | 2 | `Transport: RTP/AVP/TCP;interleaved=0-1`、`MultiPort: image_port=..;multi_port=..` | **接收端发起** | A |
| 11 | 手机→接收端 | `200` | 2 | `Session: <id>`（mpfw 记录 `;timeout=60`） | 收到即 READY | A |
| 12 | 手机→接收端 | `TIME_OFFSET` | 5 | `TimeOffset: <µs>`（无空格） | 时基（§3.5） | A |
| 13 | 手机→接收端 | `TIME_OFFSET`/`SET_PARAMETER`/`OPTIONS` | 递增 | 运行时偏移、keepalive | | A |
| 14 | 手机→接收端 | `SET_PARAMETER` | — | `wfd_trigger_method: TEARDOWN` | READY 态必须回 200 | A |

补充：
- **接收端不主动发 PLAY**。本项目 Python/Rust 在 SETUP ACK 后即就绪；旧实现按 LX06 抓包主动 PLAY 会在 HyperOS 新版手机走到 SETUP 后被 TEARDOWN（`miplay/rtsp.py:132-135,283-291`，A）。
- 但 `rtsp.py:321-324` 仍处理手机发来的 `PLAY`/`PAUSE`（有的版本/设备会发）；mpfw 的 source 侧状态机在「接收端作为 WFD 客户端」方向观察到 `SETUP` 后紧跟 `PLAY`（CSeq 3）（mpfw `MiPlayWfdSourceRtspSession.cs:312-356`，C）——方向语义随角色对调，桥接端以"收到就 ACK"为稳。
- Session 生命周期：mpfw 抓包为 `timeout=60`；本项目 Python 层无主动超时，TEARDOWN 由手机发起。
- `wfd_timer_server_port` 的 IPv4 是**大端整数**（如 `192.168.10.58` → int），端口单独字段，格式 `<int>:<port>`。

### 3.3 能力集（真机+HyperOS 对齐）

| 参数 | 接收端上报值 | 手机选中值 | 备注 | 置信度 |
|---|---|---|---|---|
| `wfd_audio_codecs_v2` | `15 3 3` | `1 1` | 旧 `wfd_audio_codecs: AAC ...` 会被 TEARDOWN | A |
| `wfd_video_formats` / `enctype` / `gamuttype` / `bitrate` / `current_video_info` | `none` | — | 音频-only 设备 | A |
| `wfd_client_rtp_ports` | `RTP/AVP/TCP;interleaved mode=play` | — | 必须含此串 | A |
| `miplay_support_image` | `none` | — | 图像通道不启用 | A |
| `wfd_standby_resume_capability` | `supported` | — | | A |
| `wfd_content_SP_protection` | `4 1 256 3 1 1 0 0` | — | 内容保护能力串 | A |
| `wfd_support_secure_win` | `enable` | — | | A |
| `device_info` | `-1` ×7 | — | | A |
| `Public` | — | — | `org.wfa.wfd1.0, SETUP, TEARDOWN, PLAY, PAUSE, GET_PARAMETER, SET_PARAMETER` | A |

出处：`src/miair_play/miplay/rtsp.py:138-151`；mpfw `MiPlayWfdSourceRtspMessages.cs`（能力查询/选中报文工厂）。

### 3.4 OPTIONS 的 authMsg 挑战

- 手机 OPTIONS 可带 `authMsg`；接收端 200 必须带：`authKeyType: 2`、`authAlgorithmVal: 4`、`authMsgAck = lowerhex(HMAC-SHA256(authKey_ascii, challenge_ascii))`（`rtsp.py:208-220`，A）。
- 接收端自己的反向 OPTIONS 也带 `authMsg`（32 hex），并校验手机的 Ack——不校验/不回 Ack 时，手机仍会继续走 SETUP/PLAY 但立刻 TEARDOWN 整个 WFD 会话。
- `authKey` 来自 `SetMirrorKey`；`SetMirrorKey` 之前到达的 OPTIONS 无法校验（先到先处理，本项目在 `_claim_lock` 内串行化）。

### 3.5 TIME_OFFSET 与 WFD 时钟同步

- `TIME_OFFSET` 头 `TimeOffset: <µs>`（无空格，Content-Length 0，默认 CSeq 5，之后递增）；语义 = 发送端单调时钟与媒体 PTS 的偏移（mpfw `MiPlayWfdSourceRtspMessages.cs`、`MiPlayWfdMediaClock.cs`，A/B）。
- 可选 `wfd_timer_server_port` 指向发送端 UDP 时钟服务：40 B **小端**包 `{u64 t0, u64 t1, u64 sourceReceive, u64 send, u32 seq, u32 reserved}`；平板 native `TimerService::Sync` 回包 send@+16、receive@+24（Windows 旧布局相反），`unitRound` 用 `-recv +send` 求偏移（mpfw `MiPlayWfdTimerPacketCodec.cs`，C，平台相关）。
- 本项目桥接只用到 `TIME_OFFSET` 的 µs 值做延迟补偿；平板/多设备时基细节见 §7。

---

## 4. 媒体数据格式

### 4.1 媒体 TCP 帧（interleaved 帧头）

真机验证实现（A，`miplay/media.py:18-27,64-106`）：

```text
'$' (0x24) | channel (1B：0=RTP，1=RTCP) | length (u16 BE) | payload
```

- 长度字段宽度是历史坑：CastFabric 原实现按 **24 位**读（把 channel 折进长度）导致 RTCP 错位；真机与 FusionPlay 都是 **u16 BE**，本项目已修正。
- mpfw 的抓包实现按 `'$' + 24bit BE 长度` 解析独立媒体 TCP（mpfw `MiPlayWfdInterleavedFrameCodec.cs:12`，注释明确"不是 4 字节 RTSP 头"）。两种说法属**不同代际/不同设备**的帧头差异；桥接端以 u16 为准并保留 24bit 兼容开关（B/C）。
- channel 1（RTCP）直接丢弃；媒体只认 channel 0。

### 4.2 RTP

```text
offset size  field
0      1     V=2, P=0, X=0, CC=0 → 0x80
1      1     (marker<<7) | payload_type(33 = MPEG-TS)
2      2     sequence (u16 BE)
4      4     timestamp (u32 BE, 90 kHz)
8      4     SSRC (u32 BE；抓包样本 0xdeadbeef)
12     N     1..7 个完整 188B TS 包（≤1316B）
```

A（`media.py:118-169`；B，mpfw `MiPlayRtpPacketCodec.cs:12-33`、`MiPlayProtocolConstants.cs:92-97`）。约束：
- payload 必须是 188 的整数倍，每包首字节 `0x47`；
- 一个 RTP 最多 7 个 TS 包；同一 AAC AU 跨 RTP 分片时，**只有最后一个分片 marker=1**；
- 时间戳每 AU +1920（90 kHz，1024/48000 s）。

### 4.3 MPEG-TS 结构（PAT/PMT/PES）

| PID | 用途 | 置信度 |
|---|---|---|
| `0x0000` | PAT | A |
| `0x0100` | PMT | A |
| `0x1000` | PCR | A |
| `0x1100` | 音频（AAC） | A |

PAT（16 B section，PID 0，PUSI=1，pointer_field=0）：

```text
00 b0 0d 00 00 c3 00 00 00 01 e1 00 <CRC32/MPEG-2:4>
                    │  │  │  └ program_number=1
                    │  │  └ version=1,current
                    │  └ section_number/last=0
                    └ transport_stream_id=0
```

PMT（21 B section，PID 0x0100）：

```text
02 b0 12 00 01 c3 00 00 e1 00 f0 00 0f e1 10 f0 00 <CRC32>
                │     │     │     │  │  │     └ ES info len=0
                │     │     │     │  │  └ elem_PID=0x1100
                │     │     │     │  └ stream_type=0x0f (AAC ADTS)
                │     │     │     └ program_info_len=0
                │     │     └ PCR_PID=0x1000
                │     └ version=1,current
                └ program_number=1
```

PCR 包：`afc=2`（adaptation only），adaptation length 183，flags `0x10`，6 B PCR（33-bit base + 9-bit ext + 6 填充位）。PES：

```text
00 00 01 c0 | PES_packet_length(u16) | 84 | 80 | 07 | PTS(5B) | ff ff | <ADTS...>
                    │                   │    │    │            └ pes[14],[15] 无 DTS 填充
                    │                   │    │    └ PES_header_data_length=7
                    │                   │    └ 仅 PTS 标志
                    │                   └ MPEG-2 PES + data_alignment_indicator
                    └ stream_id = 0xC0（音频）
```

- PES 长度 = `3 + 7 + AU 长度`；ADTS 从 PES 偏移 **16** 开始（mpfw `MiPlayMpegTsAudioMuxer.cs:31`，A）。
- 一个 ADTS 帧 = 一个完整 PES，declared 长度跨多个 TS 包（真机样本 2 包），必须重组后解密（A）。
- TS 打包：满 184 B 用 afc=1；尾包 afc=3 + adaptation len = 183-payload 并补 0；continuity counter 每包 +1&0x0F；空包填 `0xFF`（C# muxer 规范实现，B）。
- 程序表刷新：首 AU 与之后每 5 个 AU（index≥13 且 `(i-13)%5==0`）携带 PAT/PMT/PCR 三包（mpfw `MiPlayWfdAudioPacketizer.cs`，C）。

### 4.4 AAC / ADTS 参数

| 项 | 值 | 出处 | 置信度 |
|---|---|---|---|
| 编码 | AAC-LC，ADTS 封装（MPEG-2 风格，7 字节头） | mpfw `MiPlayAdtsHeader.cs` | A |
| 采样率 / 声道 / 位深 | 48000 Hz / 2 / 16 bit | `media.py` ffmpeg 参数；mpfw `MiPlayProtocolConstants.cs:88-89` | A |
| 配置码率 | 256000（常量，非必有约束） | mpfw `MiPlayProtocolConstants.cs` | C |
| 每 AU 样本数 | 1024 → 21.333 ms | mpfw packetizer；本项目时钟 | A |
| ADTS 头 | `ff f9`；byte2=`0x40+(freqIdx<<2)`（48000→3）；byte3=`0x80+(len>>11)`；byte4=`(len&0x7FF)>>3`；byte5=`((len&7)<<5)+0x1F`；byte6=`0xFC` | mpfw `MiPlayAdtsHeader.cs` | A |
| 最大 ADTS AU | 带程序表时 720 B（=(7-3)×184-16） | mpfw muxer | C |

### 4.5 PES 载荷 AES-128-CBC 加密

真机双验证（A，`media.py:178-339`；对照 FusionPlay `src_media.rs finish_pes`）：

| 项 | 规则 |
|---|---|
| key | `SetMirrorKey.streamKey` 的 16 个 **ASCII** 字节 |
| 初始 IV | `streamIV` 的 16 ASCII 字节，**跨 PES 持久**（链式） |
| 每 PES 覆盖 IV | PES 头扩展私有数据（`private_data_flag`）后 16 B |
| 解密范围 | elementary 前 `min(len,256)//16*16` 字节，从 elementary[0] 开始 |
| 跳过条件 | elementary 已是明文 ADTS（`data[0]==0xFF` 且 `(data[1]&0xF6)==0xF0`）时整段跳过 |
| 密文起点 | `9 + pes[8]`（**不是** IV 位置——本项目最大错误源） |

IV 定位算法（按 `pes[7]` flags 逐段跳过）：

```text
cursor = 9
if flags & 0x80: cursor += 5                 # PTS
if flags & 0xC0 == 0xC0: cursor += 5         # 再加 DTS
if flags & 0x20: cursor += 6                 # ESCR
if flags & 0x10: cursor += 3                 # ES_rate
ext = pes[cursor]
if ext & 0x80: iv = pes[cursor+1 : cursor+17]
```

（`media.py`，A。）

解密后特征：PES 载荷前 256 B 原本全随机，之后是明文 ADTS；静音帧大量 `00` + `37 ed 80` 片段（`.handoff/attachments/real-frame-facts.md`，A）。

### 4.6 「u16 交织 PCM 帧」的澄清

- 仓库内没有「u16 PCM 交织帧」这种线上格式：`MAX_MEDIA_PAYLOAD=0xFFFF  # 交错帧长度为 u16 BE`（`miplay/media.py:20`）指的是 **RTSP 交错帧长度字段是 u16**（§4.1）。
- PCM 出口为 `ffmpeg` 解码后的 **s16LE**（`-acodec pcm_s16le -ar 48000 -ac 2`），经 AirPlay/本地输出；`miaird/src/audio.rs` 以 i16 LE 左右对解析，不是 u16。
- 若看到"u16 交织"字样，应理解为「interleaved 帧头 u16 + 立体声交织 PCM」，两者别混（B，仓库 grep 否定 + `audio.rs`）。

### 4.7 时间戳、时钟与延迟

| 时钟 | 域/精度 | 用途 | 出处 | 置信度 |
|---|---|---|---|---|
| RTP timestamp | 90 kHz，32 位回绕 | 媒体节奏 | §4.2 | A |
| PES PTS | 90 kHz，33 位 | 每 AU | §4.3 | A |
| PCR | 27 MHz（base 33 bit + ext 9 bit） | TS 系统时钟 | §4.3 | A |
| `TimeOffset` | µs，发送端单调时钟 | 音画/多机对齐 | §3.5 | A |
| 播放延迟常量 | 5 GHz=800000 µs；其它=1000000 µs；系统音频=0；可配 0..2000000 | source 侧补偿 | mpfw `MiPlayCastContracts.cs` | C |

实测：TS 输入到首个 PCM 约 **121~138 ms**（`real-frame-facts.md` 成功日志；错误实现曾 93 s/122 s）；本项目整体延迟 5.8 s → ~250 ms（`.handoff/HANDOFF.md`，A）。
音频输出：`ffmpeg -f mpegts -flags low_delay -probesize 4096 -analyzeduration 0 -i pipe:0 -vn -acodec pcm_s16le -ar 48000 -ac 2 -f s16le`，每次读 20 ms 数据（48000×2×2/50），首非静音判据 `peak>=128`（`media.py`，A）。

---

## 5. 设备类型与能力

### 5.1 TXT 能力字段语义

| 字段 | 语义 | 影响 | 置信度 |
|---|---|---|---|
| `dev` | 设备大类（真机 4） | 手机面板分类 | A |
| `sec` | 安全等级 0..3 | ≥2 时手机期望传输层安全 | A/B |
| `apps` | 应用位图，`[5]`/含 5 = 妙播音频 | 音频投送列表可见性 | A |
| `flags` | base64 能力位图 | 未完全解码（D） | A/C |
| `MediumType` | MiConnect 介质位图（256=WifiLan1） | 通道选择 | A/B |

mpfw `MiPlayContinuityMediumTypes.cs` 定义了完整介质位图：`None=0, Bluetooth=1, Ble=2, Mdns=4, Nfc=8, Uwb=16, WifiP2P=32, WifiHotspot=64, WifiLan=128, WifiLan1=256, WifiLan2=512, UltraSound=1024, OutOfBand=2048, WifiAware=4096, Ethernet=8192, WifiWlanOnP2P=16384, WifiHotspot2=32768, WifiRestrict=65536, BleApple=131072, Remote=262144, Cellular=524288, WifiWlanOnWifiAware=1048576`；`AllMediumTypesMask=0x1FFFFF`；NetBus 默认 server mask=`Bluetooth|Ble|WifiLan|Remote`；对外归一为 `WifiLan`（A，单实现，C）。

### 5.2 `GetDeviceInfo` 应答字段（本项目真机对齐值）

`0x001F` 载荷 = 固定魔数 `00 01 55` + 重复 `keyLen(1) + key(ASCII) + 0x0C + valueLen(u16 BE) + value(UTF-8)`（A，`protocol.py:139-201`）。

| 字段 | 本项目值 | 语义 | 置信度 |
|---|---|---|---|
| `alonePlayCapacity` | `0` | 独立播放能力 | A |
| `canAlonePlayCtrl` | `1` | 可被遥控面板下发按键（=1 才会下） | A |
| `canHeadsetCtrl` | `0` | 耳机控制 | A |
| `canRevCtrl` | `1` | 设备→手机方向控制 | A |
| `channel` | `""` | 通道 | A |
| `deviceId` | 8 字符 | 设备 ID | A |
| `deviceType` | `"4"` | 设备类型 | A |
| `model` | `"Android TV"`（本项目） / 真机音箱自有 model | 型号 | A |
| `needAblum` | `1` | 需要专辑信息 | A |
| `needLrc` | `1` | 需要歌词（§6.5） | A |
| `needPos` | `1` | 需要进度 | A |
| `romVersion` | `""` | 固件版本 | A |
| `support` | `"audio"` | 支持能力（本机 `isSupportMpAbility='audio'`） | A |

对比：真机手机日志 `MiDevice{... deviceType=4, needPos='1', canRevCtrl='1', isSupportMpAbility='audio', mCanAlonePlayCtrl=1, canHeadsetCtrl=0, deviceId='A95000FC', mHasDeviceInfo=1, lyraDeviceId='A95000FC', videoFlowCapacity='null'}`（A，`.handoff/.../p2-control-handshake.md`）。

### 5.3 native 接收端 `0x001F` 的完整 20 字段

mpfw（基于 rooted 抓包）的 receiver profile（A/C，`MiPlayFreshLegacyReceiverBootstrapPlan.cs`）：

| # | 字段 | 默认值 / 说明 |
|---|---|---|
| 1 | `accountId` | 账号 |
| 2 | `alonePlayCapacity` | `"0"` |
| 3 | `bluetoothMac` | 由 deviceId 派生的本地管理地址 |
| 4 | `canAlonePlayCtrl` | `"0"` |
| 5 | `channel` | `"center"` |
| 6 | `deviceId` | 8 字符 |
| 7 | `deviceType` | `"4"` |
| 8 | `groupId` | 组 |
| 9 | `groupName` | 组名 |
| 10 | `house_Id` | 家庭 ID（敏感） |
| 11 | `isMaster` | `"0"` |
| 12 | `miName` | 显示名 |
| 13 | `miotDid` | IoT DID（敏感） |
| 14 | `model` | 型号 |
| 15 | `p2pSupport` | `"0"` |
| 16 | `romVersion` | `"0.1.0"` |
| 17 | `roomName` | 房间名 |
| 18 | `room_Id` | 房间 ID |
| 19 | `sn` | 序列号（敏感） |
| 20 | `support` | `"audio"` |

本项目只回 §5.2 的 13 个字段也能完成投送（真机验证）；完整 20 字段是「更像真机」的增强项。敏感字段在抓包/日志中必须脱敏。

### 5.4 设备类型与分类陷阱

- `deviceType=4` + `support=audio` + `needAblum/needLrc/needPos=1` + `canAlonePlayCtrl/canRevCtrl=1` 是「可音频投送的音箱/TV」组合（A）。
- 5355 `type=3`（TV）把设备放进「nearby/TV」面板：只给遥控器/投屏，**音频投送列表不显示**；改成 `type=4` 也不改变分类（`identity.py:217-234`，C，单项目真机观察）。
- Lyra 设备类型：`LYRA_DEVICE_TYPE_SPEAKER=0`，填错会被归类成手机/PC（`lyra/protocol.py:65-75`，A）。
- 老音箱 `_mi-connect` 显示 `lyra=False`，`_lyra-mdns` 返回 0 台 → 只能走 TCP 8899 直连（mpfw `docs/miplay-research.md`，A）。
- `videoFlowCapacity='null'`：手机不认为该设备支持视频流（真机日志，A）。

### 5.5 应用/服务标识

| 标识 | 值 | 出处 | 置信度 |
|---|---|---|---|
| 妙播音频应用 ID | `5`（`MiPlayAudioApplicationId`） | `miplay/mdns.py`、mpfw `MiPlayMdnsCapabilities.cs:29` | A |
| 音频业务 URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | mpfw `MiPlayMdnsCapabilities.cs:30` | A |
| Lyra 逻辑服务 | `com.milink.service:smartplay` | `lyra/protocol.py` | A |
| CoAP 目标 | `ApplicationId=TargetId>>16`、`AttributeId=TargetId&0xFFFF`、端口 56666、邮箱 `/32` | mpfw `MiPlayCoapMessageCodec.cs:50-51` | C |

### 5.6 能力更新的观察

`0x0416 SourceCapabilityUpdate`（真机 seq9 41B）本项目只观察不回；`AddMirror 0x002E` 也未在音频妙播路径出现（C）。桥接实现应记录未知命令但**不要**主动回包，以免手机状态机错乱（A，真机行为）。

---

## 6. 元数据 / 封面 / 歌词 / 视频 / 进度 / 按键

### 6.1 `Notify 0x0022` 载荷（OPack-like）

```text
标量: labelLen(1) | label(ASCII) | 0x03 | value(1B)
对象: labelLen(1) | label | 0x16 | payloadLen(u32 BE) | 字段序列
字段值类型: 0x03 u8 / 0x06 u32 / 0x14 string(u32 len + UTF-8) / 0x16 object
```

A（`protocol.py:245-249`；B，mpfw `MiPlayNotifyPayloadCodec.cs`）。整帧无 ACK。
真机抓到的三类：
1. `mode=2`（认证后第 1 条，seq 固定 5）；
2. 空 `mediaInfoEx` 对象（seq 6）；
3. `state=0`（seq 7）；
后续 NOTIFY 从 seq 8 起；`mediaInfoEx` 的 11 个字段（mpfw `docs/miplay-research.md`）：`id, mAlbum, mArtist, mAudioId, mCoverUrl, mDeviceState, mDuration, mPosition, mTitle, mType, status`，观察值 `mType="audio"`、`mDeviceState="3"`、`status="3"`（C/A）。

### 6.2 空 `mediaInfoEx` 的 29 字节布局

```text
0b 6d 65 64 69 61 49 6e 66 6f 45 78      ; labelLen=11, "mediaInfoEx"
16 00 00 00 0c                           ; object, payloadLen=12
06 6d 54 69 74 6c 65                     ; "mTitle"
14 00 00 00 00                           ; string, len=0
```

A（`protocol.py:264-273`）。**重要时序**：HyperOS 手机只有消费到这条（明文或加密）空 `mediaInfoEx` 后，才安装 reverse-control/元数据回调；缺帧时 `SetMediaInfo(0x0012)` 永不到达。必须发的时机：legacy 认证成功后（明文，seq6）、SafetyAuthAck 成功后（加密包裹）、`Open` 后各一次。

### 6.3 `SetMediaInfo 0x0012` 字段

真机 2026-11-16 键序（A，`miaird/src/miplay/control.rs:640-650`）：
`["mArtist","mAlbum","mTitle","mDuration","id","mCoverUrl","status","volume","mExtension","mArt","mSourceName","mDeviceState"]`

| 字段 | 类型/单位 | 语义 | 置信度 |
|---|---|---|---|
| `mTitle`/`mArtist`/`mAlbum` | string | 标题/歌手/专辑 | A |
| `mDuration` | string/int，**ms**（样本 `266000`） | 总时长 | A |
| `mPosition` | ms（部分版本用 `position` 等别名） | 进度 | A/B |
| `id`/`mAudioId` | string | 媒体 ID | A |
| `mCoverUrl` | string（URL/data URI/base64） | 封面 | A |
| `mArt` | base64 string | 内联封面（带屏设备） | A |
| `status` | int | 播放状态 | A |
| `volume` | 0..100 | 音量 | A |
| `mSourceName` | string | **发送设备名**（非 App 名） | A |
| `mDeviceState` | int | 设备状态 | A |
| `mExtension` | string | 扩展（真机为空） | A |

载荷可能是 JSON（首字节 `{`/`[`）或 OPack 键值对，接收端两者都要解析（`control.py:424-442`；mpfw `MiPlaySetMediaInfoPayloadCodec.cs`，A）。
频率：投送中手机**每秒**推 `SET_POSITION(0x0056)` + `SET_MEDIA_INFO(0x0012)`（真机命令序，A）。

### 6.4 封面：URL 拉取 vs 内联

| 场景 | 手机给的形态 | 处理 | 置信度 |
|---|---|---|---|
| 妙播音频（手机→音箱） | `mCoverUrl` 多为空；`mArt` 在 `deviceType=2`（带屏设备）时是**内联 base64**（实测 WebP ~8 KB） | base64 解码进 artwork 通道 | A（本项目真机） |
| 其它 App/版本 | `mCoverUrl` 可能是 `http://…`、`data:image/…;base64,…` 或裸 base64 | 拉取/解码；同一 URL 只下一次；上限 4 MiB；失败 10 s 内不重试 | A（`miaird/src/artwork.rs:1-34`） |
| 桥接到 AirPlay | 取回后经 AP2 `SET_PARAMETER image/jpeg` 转发 + WebUI `/api/artwork` | | A |

注意：`miaird/src/miplay/control.rs:478` 注释「手机从不在妙播通道给 URL」是**单项目观察**（C）；同一文件的别名表同时保留 URL 形态，说明不同 App/版本存在 URL 变体。桥接按「两种都支持、URL 拉取失败回退内联」实现。

### 6.5 歌词

- `GetDeviceInfo.needLrc=1` 声明「需要歌词」（`control.py:287`，A）。
- 但**没有**观察到歌词载荷：`SetMediaInfo` 字段无歌词键，`mediaInfoEx` 11 字段也无歌词，mpfw profile 无歌词字段（C/否定证据）。
- 结论：歌词协商位存在，实际投送通道/格式**未知**（D）。桥接如需歌词，只能从手机 App 的其它通道（如 IDM/云控）另找，或由 AirPlay 侧元数据替代。

### 6.6 视频 / 镜像模式

- 音频妙播：`GetMirrorMode` 回 `1`；`Open` 载荷 `mirrorMode=1`（真机，A）。
- 代码注释里 `mirrorMode=2` 才走视频协商（C，`control.py:316-318` 附近注释；`protocol.py` 正则允许任意 N）。
- 能力集里 `wfd_video_formats: none`，手机日志 `videoFlowCapacity='null'` → **当前设备不被视为视频接收端**（A/B）。
- `AddMirror 0x002E` 的文本载荷 `{IP}:{port}&from:{IP}&islocal:1` 属「本地镜像准备」命令，媒体端口默认 7236（mpfw `MiPlayAddMirrorRequest.cs`，C）；本项目未实现视频镜像（D）。

### 6.7 进度与状态

| 命令 | 方向 | 载荷 | 处理 | 置信度 |
|---|---|---|---|---|
| `SET_POSITION 0x0056` | 手机→接收端 | 位置（ms 级） | 本项目仅 ACK，可转 AirPlay 进度 | A |
| `GET_POSITION 0x0010` | 手机→接收端 | 空 | 本项目可回 | A |
| `SET_MEDIA_STATE 0x005E` | 手机→接收端 | 状态 | 仅 ACK | A |
| `GET_STATE 0x001C` | 手机→接收端 | 空 | OPENED/有媒体→2，否则 3 | A |

### 6.8 按键 / 遥控事件

- `canAlonePlayCtrl=1` 才允许手机遥控面板下发按键（`control.py:275`，A）；真机日志 `mCanAlonePlayCtrl=1`。
- 但**按键具体走哪条命令未确认**：真机抓到的是 `SET_MEDIA_STATE(0x005E)`/`SET_POSITION` 等，未捕获到独立的「播放/暂停/上一首」按键命令。mpfw 常量注释区分了 `0x0044/0x0046` 媒体播放器命令族与 `0x0004/0x0006` Pause/Resume 族（C），可能是按键通道。
- 结论：按键事件**未知（D）**；桥接端应先 ACK 未知命令并观察，不要假设 0x0004/0x0006 就是遥控按键。

---

## 7. 多设备协同（全屋播放）

### 7.1 观察到的事实

- 小米固件真机（LX06 1.94.13）：多音箱 **2–63 台**共享同一采集音频与媒体起点，**不承诺严格同步**（mpfw `docs/miplay-research.md` MP-CAP-4，B）。
- mpfw 的 Windows 发送端：`MaximumParticipantCount=63`；一个回环采集供整组；**所有接收端共享 TIME_OFFSET 与 RTP 媒体起点**；同一 channel route 的接收端共享一条编码后 AAC 流（`MiPlaySharedAudioSession.cs:15`、`MiPlaySharedMediaCoordinator.cs:38`，A/C）。

### 7.2 时基与同步机制（发送端侧）

| 组件 | 作用 | 关键常量/规则 | 置信度 |
|---|---|---|---|
| `SharedOutputTimeline` | 统一输出 PTS/PCR | `FixThreshold=50 µs`；按 AU 总数算 `index*1024*1e6/48000`；前向修正仅一次 | C |
| `SharedTimeOffsetState` | **组级** `timeOffset` | 初始成员发布同一值；恢复/新成员复用它；保留 64 条更新、单调 ordinal 防回滚 | C |
| `SharedSendCompletionCoordinator` | AU 边界栅栏 | 等该 AU 全部活跃成员写完才放行下一帧；成员移除重算活跃集 | C |
| `WfdMediaClock` | TIME_OFFSET/PCR 换算 | `offset = serverNow - firstAudioPTS + playbackDelay`；PCR 27 MHz | C |
| `MediaPacingClock` | 发送节奏 | Windows 高精度 waitable timer，100 ns 相对时间 | C |

要点：
1. **时钟主 = 发送端**（手机或 PC 的单调时钟），不是某个接收端。每个接收端各自一条 RTSP 会话，收到同一 `TimeOffset` 与同一 RTP 起点。
2. 接收端之间没有 NTP/PTP 式互相校时，也没有「组 leader 选举」；同步精度靠「共享时间戳 + 同一发送节奏 + 写完成栅栏」，属于**松同步**（C，单一实现 + 固件观察 B）。
3. 因此 2–63 台时，跨设备相位差在毫秒级但不保证；对桥接到 AirPlay/多房间场景，需在桥上自己做缓冲与重采样，不能假设网络级同步（C）。

### 7.3 与 AirPlay 2 编组的差异

| 维度 | MiPlay 全屋 | AirPlay 2 |
|---|---|---|
| 时钟主 | 发送端单调时钟（手机/PC） | 组 leader（接收端之一）主导 PTP 式同步 |
| 每设备会话 | 各自独立 RTSP 会话 + 共享时基值 | 一条组会话 + 每设备独立音频流/时间戳 |
| 同步承诺 | 松同步，官方不承诺严格同步 | 设计目标为紧密同步（缓冲+时钟） |
| 编组控制 | 手机侧「全屋播放」选择，组信息不走设备间协议 | 组建立/管理有专门协议与 leader 角色 |
| 缓冲/延迟 | 发送端常量延迟（800 ms/1000 ms） | 接收端本地缓冲，leader 统一 |
| 桥接含义 | 需按设备分别收流，自己做对齐 | 可作为一条组流接入 |

（MiPlay 列为 A/C；AirPlay 2 列为通用实现认知，B。）

---

## 8. HyperOS / 系统版本差异

### 8.1 版本证据对照

| 维度 | legacy-clear（HyperOS 1/2 代） | Safety 现代（HyperOS 3 代） | 出处 | 置信度 |
|---|---|---|---|---|
| 系统/服务版本 | `com.milink.service 12.4.8.13` | `18.0.0.3`；手机 HyperOS 3.0.313.0 | mpfw 抓包；`.handoff` | A |
| SourceVersion 串 | `1.0.1123012\0` | `3.1.6030516\0` | mpfw `MiPlayProtocolConstants.cs`、`MiPlayFreshLegacySenderCaptureEvidence.cs` | A |
| 首帧 | 0x0024/0x0036 seq0 12B | 同样 0x0036 起，但紧接 SafetyInfo | 抓包 | A |
| 挑战 | 仅 1 条 `0x0028` | `0x0028` + `0x1400/0x1402` | mpfw；`.handoff` | A |
| 业务帧 | **明文**（0x001e/0x0058/0x001a 都不加密） | 全部 SafetyData 包裹 | mpfw `MiPlayFreshLegacyReceiverBootstrapPlan.cs` | A |
| 0x0058 载荷 | `{"sourceName":"MI PAD 4\/Plus"}`（31B，斜杠转义） | 含 `mSourceBtMac`（MD5(去冒号蓝牙 MAC)）等 | mpfw `MiPlayLocalDeviceInfoPayloadCodec.cs` | A |
| SafetyInfo 算法 | 不适用 | `authAlgorithmTypes=7`（MD5|SHA1|SHA256），`aesIvTypes=3` | mpfw `MiPlaySafetyInfoCodec.cs` | C |
| Lyra | 无（`lyra=False`）/ 直连 8899 | KCP+0x21 后接 8899 | mpfw + 本项目 | A/B |
| appsData | 104B 真机 blob / 老代容器 | 槽位位图（mpfw 解析） | 各源 | B/C |

### 8.2 两条分支的判定与兼容

1. **legacy-clear**：手机只发 1 条挑战、之后明文命令；接收端**不要**主动发 `0x1400`（发了也可能被忽略，但会拖慢握手）。本项目接收端为兼容性**始终先发挑战**，由手机决定是否进入 Safety。
2. **Safety 现代**：`SafetyInfo→SafetyAuth→互信` 后所有帧加密；`SetMirrorKey/Open` 也在加密层内。接收端必须先把明文 NOTIFY 5/6/7 发完再发 SafetyInfo（`control.py:259-269` 注释：顺序反了手机不进安全通道，A）。
3. **Lyra 优先**：HyperOS 手机先走 MiConnect/Lyra（KCP 0x21 通道 + UDP 8899 cmd5 认证），拿到 `{wlan0ip,authKey,streamKey,streamIV}` 后再开 TCP 8899；**UDP 8899 cmd5 不回会在 ~10 ms 内被 `LOGI_DISCONNECT 15024` 中止**（`.handoff/.../real-frame-facts.md`，A）。
4. **端口缓存坑**：手机可能把历史 mDNS 响应的 UDP 源端口持久缓存为 `link_addr.port`（样本 60949），因此 KCP 服务需同时监听 SRV 端口与 `LEGACY_KCP_PORT=60949`（`lyra/mpt_server.py:64-70`，A）。

### 8.3 版本相关的实现建议

- 按 `SourceVersion` 串 + `sec` 字段 + 是否收到 `0x1400` 三条件判定分支，不要按手机型号。
- `aesIvTypes`/`authAlgorithmTypes` 以手机 offer 为准，回 Ack 时按交集选；S12 入站 IV 特例（type1 材料）只在实测需要时启用（C）。
- 现代分支优先实现 Lyra；老音箱可只实现 TCP 8899 + legacy 挑战 + 反向 WFD（S12 已验证此路可行，A）。

---

## 9. 未解决问题（D / 待验证）

| 问题 | 现状 | 依据 | 优先级 |
|---|---|---|---|
| 遥控按键事件走哪条命令 | 未捕获；候选 `0x0044/0x0046` / `0x005E` | mpfw 常量注释；本项目抓包 | 高（遥控功能需要） |
| 歌词通道与格式 | 仅 `needLrc=1` 协商位 | 各实现均无载荷 | 中 |
| 组播/单播「上线 NOTIFY」是否存在 | 未观察到；仅 mDNS/5355 宣告 | 否定证据 | 低 |
| 多设备严格同步精度 | 固件不承诺；实测未量化 | MP-CAP-4 | 中 |
| 视频/镜像完整流程 | 仅能力位与 AddMirror 文本 | 本项目未实现 | 低（音频桥为主） |
| `wfd_content_SP_protection 4 1 256 3 1 1 0 0` 语义 | 未解码 | 抓包串 | 低 |
| `flags` base64 位图 | 未解码 | TXT | 低 |
| Lyra `link_addr.port` 缓存触发条件 | 仅现象 | `mpt_server.py` | 中（影响发现稳定性） |
| Safety 首帧无 IV 的初始链 | 逆向用「前帧末块」模拟 | mpfw decryptor | 低 |

---

## 附录 A：关键字节布局速查

```text
TCP 8899 帧        : 24 | cmd:2 | seq:2 | len:4 | payload
Legacy 挑战应答     : 24 | 28 00 | seq | len | "<12~17位数字>"
Legacy 挑战 Ack     : 24 | 29 00 | seq | 40 | "<40字符hex>"
SafetyInfo offer   : 24 | 00 14 | seq | len | 05 "cmd" 1E <len:4> <json>
SafetyData v1      : 00 07 01 e0 <pad> <crc:4> | <ciphertext:N×16>
RTSP 媒体帧(真机)   : 24 | channel | len:2 | RTP
RTSP 媒体帧(mpfw)   : 24 | len:3 | RTP
RTP                : 80 | 80|21 | seq:2 | ts:4 | ssrc:4 | [7×188 TS]
TS 包              : 47 | ... | 188B
PES                : 00 00 01 C0 | len:2 | 84 | 80 | 07 | PTS:5 | FF FF | ADTS
ADTS               : FF F9 | 40+fi<<2 | 80+len>>11 | ... | FC
5355 DNS-SD 查询    : \x0b_miplay_lan\x04_tcp\x05local\x00
5355 应答           : txid | 84 00 | QD=0 AN=1 NS=0 AR=3 | PTR | SRV | TXT | A
mDNS PTR 查询       : 0x0000 | 0x0000 | QD=1 | _mi-connect._udp.local | 0x8001
Lyra 传输帧头       : 09|11|21 | 04 | u16 BE 整帧长 | protobuf/密文
0x21 通道协商响应    : 21 04 00 3c | 01 | nonce:12 | ct:27 | tag:16
UDP 8899 KCP 明文    : 01 01 ff ff | u32 total-8 | 0001 0100 seq:4 | u16 | cmd:2 | 0000 | u16 jsonlen | JSON
```

## 附录 B：证据文件索引

| 主题 | 主证据（可 grep） |
|---|---|
| 发现/mDNS | `src/miair_play/discovery/miplay_advertise.py`、`src/miair_play/miplay/identity.py`、`src/miair_play/miplay/mdns.py` |
| 控制/鉴权 | `src/miair_play/miplay/protocol.py`、`control.py`、`safety.py` |
| Lyra | `src/miair_play/lyra/protocol.py`、`src/miair_play/lyra/mpt_server.py` |
| WFD/RTSP | `src/miair_play/miplay/rtsp.py`、`miaird/src/miplay/rtsp.rs` |
| 媒体 | `src/miair_play/miplay/media.py`、`miaird/src/miplay/media.rs` |
| 真机字节 | `.handoff/attachments/real-frame-facts.md`、`p2-control-handshake.md`、`p2-open-mirrorkey-evidence.md` |
| 逆向 C# | `.research/mpfw/src/DLNACast.Core/MiPlay/*.cs`（无 license，只读） |
| 账本 | `docs/06-sources.md`（MP-* 编号） |

## 附录 C：外部引用

1. SUlTlUS/MiPlayForWindows — https://github.com/SUlTlUS/MiPlayForWindows （本地 sparse clone `.research/mpfw`，commit `9182c5f`；无 LICENSE）
2. Para-Ecoli/miplay-bridge — https://github.com/Para-Ecoli/miplay-bridge （CC BY-NC-SA 4.0）
3. rosienosiesie/FusionPlay-Android — https://github.com/rosienosiesie/FusionPlay-Android （AGPL-3.0-only）
4. 小米妙播开发者文档 — https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1944 （仅 SDK 层）
5. CastFabric 上游（vendor 副本）— `vendor/castfabric/miair/miplay/*.py`（MIT）
