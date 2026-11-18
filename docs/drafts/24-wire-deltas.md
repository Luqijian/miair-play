# 24 · 22 号草稿 → `docs/04-miplay-protocol.md` 增量补丁清单

> 基线：`docs/04-miplay-protocol.md`（**624 行**，revision `ecbe7775…`，2026-11-18 读到的版本）。mp-proto 正在 task-9 中并发增补：**按节号/标题定位插入锚点**，不要按行号硬套。
> 本文件只列 22 号草稿（`docs/drafts/22-mpfw-wire-protocol.md`）相对 04 **确实缺失或冲突**的条目；04 已有且不冲突的不重复。
> 置信度沿用 04 §0：**A**=代码/固件反汇编直接证实；**B**=多次独立观测；**C**=单次观测或推断；**D**=无证据（负证据）。
> 插入文本内的 `.research/mpfw/...:行号` 一律相对 `.research/mpfw` 仓库根。

## 0. 总览（18 条）

| # | 目标位置 | 动作 | 优先级 |
| --- | --- | --- | --- |
| P01 | §2.1 TXT 记录 | 新增 TXT 完整键表 | ③ |
| P02 | §2.1 `appsData` 条 | 替换为位级格式 + app5 结构 | ③ |
| P03 | §2.1 末尾 | 新增 5355/`_miplay_lan._tcp` 澄清 | ③ |
| P04 | §3.3 命令表 | 加 5 行 + `0x0000` NUL 更正 | ① |
| P05 | §3.3 补充规则后 / §7.2 | 补 `0x0022` 值类型与 mediaInfoEx，修负证据表述 | ① |
| P06 | §3.3 补充规则后 | 补 `0x001f`/`0x0058` 载荷规则 | ① |
| P07 | §4.3 真机状态后 | 新增 post-auth 单帧失败矩阵 | ② |
| P08 | §4.4 密钥派生后 | 新增 SessionInfo 偏移 + 双角色派生 | ④ |
| P09 | §4.6 规则后 | 新增出站 IV 候选矩阵 + 真实会话哈希 | ② |
| P10 | §4.7 表 | 加 LX06 1.74.1、com.milink.service 17.2.4.1 两行 | ⑥ |
| P11 | §4.7 之后（新 §4.8） | 新增 IDM/Continuity 云控与服务身份 | ⑥ |
| P12 | §5.1 阶段 2 注释 | `0x0037` 可选性 + 自主 legacy-clear 正例 | ①⑤ |
| P13 | §6.1 反向连接 | 新增 RTSP 完整消息序列表 | ⑤ |
| P14 | §6.1 transport 表后 | 更正媒体 TCP 分帧 | ⑤ |
| P15 | §6.2 参数列表后 | 补 ADTS 逐字节 + TS PID/PES | ⑤ |
| P16 | §6.2 参数列表后 | 补 RTP SSRC/marker/tick/AU 上限 | ⑤ |
| P17 | §6.3/§6.4 | 媒体加密结论更正 + 时钟实测数值 | ⑤⑥ |
| P18 | §9.2 更正记录 | 加 #10–#12 | ⑦ |

---

## P01 §2.1 TXT 记录（04:68-74 之后）

**动作**：在 TXT 列表后新增下表（04 现只列 `apps/sec/appsData/mico.device_id`）。

```markdown
TXT 键完整表（C# 常量 + S12 实测）：

| TXT 键 | 含义/取值 | 来源 | 置信度 |
| --- | --- | --- | --- |
| `version` | 版本字符串 | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMdnsCapabilities.cs:47` | A |
| `apps` | 应用编号列表；实测 `[5]` 与 `5` 两写法；5=MiPlay 音频应用 | 同上 `:48,82-106`；`.research/mpfw/docs/miplay-research.md:24-36` | A/B |
| `flags` | base64 字符串 | 同上 `:51` | A |
| `idHash` | base64 字符串（身份摘要，语义未解） | 同上 `:52` | A |
| `dev` | 设备名 | 同上 `:53` | A |
| `sec` | `0=None`、`1=Communication`、`2=Transport`、`3=CommunicationAndTransport`；S12 实测 `2` | 同上 `:5-11,54-57` | A/B |
| `appsData` | 多应用二进制容器（格式见下条） | 同上 `:59` | A |
```

## P02 §2.1 `appsData` 条（替换 04:71 该条）

**动作**：替换“多应用二进制容器，须按应用号提取子块”这一句为两条精确规则。

```markdown
- `appsData` 位级格式（A）：base64 解码后，头字节 bit0–bit6 依次表示 app slot 0–6 是否有数据，bit7=1 表示头继续到下一字节（更高 slot）；随后按 slot 顺序，每个**存在的** slot 跟 1 字节长度 + 该 slot 的 payload；未识别 slot 的数据也必须消费，否则后续错位，且必须恰好耗尽（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMdnsAppData.cs:4-6,37-105`）。
- app5 payload（A）：前 2 字节大端是**命令端口字段**（codec 命名 `controlPort=BE16`，样本 1155），第 25 字节 `data[24]==1` 表示支持 Lyra；其后可含 JSON 后缀（从首个 `{` 起），JSON 内 `root.mico.device_id` 即设备身份（`.../MiPlayLegacyAppData.cs:10-21`、`.../MiPlayMicoAppData.cs:36-57`）。
  **注意**：端口字段存在 ≠ 可用——1155/33540 在两台 S12 上均不可连，控制一律走 8899（`.research/mpfw/docs/miplay-research.md:16-20`，B）。
```

## P03 §2.1 末尾（04:74 之前）

**动作**：新增发现端口三辨；同时给 `docs/05-bridge-and-gaps.md:44,65` 的 5355 说法降级。

```markdown
- 发现端口三辨（C/D）：MPFW 的发现证据只有 mDNS `_mi-connect._udp`（可选 `_lyra-mdns._udp`）；`.research/mpfw` 全库**没有** UDP 5355 / `_miplay_lan._tcp` 响应器实现。`docs/05-bridge-and-gaps.md:44,65,193` 提到的“UDP 5355 单播 DNS-SD `_miplay_lan._tcp`（SRV 8899）”属未验证第三方说法（C），实现时**不要**把 5355 当必需项；`docs/drafts/30-local-evidence.md:323` 亦确认本仓库无 5355 监听。
```

## P04 §3.3 命令表（04:167 之后、补充规则之前）

**动作**：加 5 行；并补 `0x0000` 尾部 NUL 的强度更正。

```markdown
| `0x0003` | `CloseDevice_Ack` | R→S | 未恢复 | 静态（常量，A） | `.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayProtocolConstants.cs:13` |
| `0x0042` | `StartMediaPlayer`（大命令族，**≠**`0x0004`） | — | 未恢复 | 静态（mpas 命令名，A/C） | `.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md:843-1027` |
| `0x0044` | `PauseMediaPlayer`（大命令族，**≠**`0x0004`） | — | 未恢复 | 静态（A/C） | 同上 |
| `0x0046` | `ResumeMediaPlayer`（大命令族，**≠**`0x0006`） | — | 未恢复 | 静态（A/C） | 同上 |
| `0x005a` | 内部 `Cmd_SetPlaySource` 实际发送码（**≠**`0x0040`） | 内部 | helper `0x74510` 打印 `Cmd_SetPlaySource` 却发 `0x005a` | 静态（A） | `.research/mpfw/docs/miplay-set-play-source-payload-semantics.md:33` |
```

补充规则追加一条：

```markdown
- **`0x0000` Open 的载荷必须带尾部 NUL**：官方真机抓包中 Open 载荷为 `wfd://…?mirrorMode=1\0`（04 现写“可带”，实测更接近“必须带”；`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md:137-138`，B）。
```

## P05 §3.3 补充规则后 + §7.2（04:173 / 04:534）

**动作**：新增 `0x0022` 值类型说明；并替换 §7.2 第 1 条末尾“全仓检索不存在 `mediaInfoEx` 字段（负证据）”这一句。

```markdown
`0x0022` 载荷 = 标签 + 值类型 + 值。值类型：`0x03`=Byte（后接 1 字节）、`0x06`=UInt32、`0x14`=String、`0x16`=Object（后接 u32 BE 长度，再按字段重复）（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayNotifyPayloadCodec.cs:13-16,32-103`，A）。
MPFW 在 `0x0022` 上观测到 `mediaInfoEx` 对象（11 字段：`id/mAlbum/mArtist/mAudioId/mCoverUrl/mDeviceState/mDuration/mPosition/mTitle/mType/status`；样本 `mType=audio`、`mDeviceState=3`、`status=3`；`.research/mpfw/docs/miplay-research.md:368-370`，C）。
```

§7.2 替换句（原文：“全仓检索**不存在** `mediaInfoEx` 字段（负证据）。”）：

```markdown
本仓库/`vendor` 检索**不存在** `mediaInfoEx` 字段（本仓库负证据）；但 MPFW 真机抓包在 `0x0022` 上观测到 `mediaInfoEx` 对象（11 字段，见 §3.3 补注），故不能据此推断 wire 上不存在。
```

## P06 §3.3 补充规则后（04:173）

**动作**：新增 `0x001f` 与 `0x0058` 的载荷规则（04 现只有字段名/示例，无解码语法）。

```markdown
- `0x001f` 载荷语法（A）：3 字节大端 body 长度 + 重复条目 `keyLen(1) | ASCII key | 0x0c | valueLen(2 BE) | UTF-8 value`；敏感字段：`accountId/bluetoothMac/deviceId/house_Id/miotDid/roomName/room_Id/sn`（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacyDeviceInfoPayloadCodec.cs:6-15,129-131`）。
- `0x0058` 载荷四变体（A）：① 源身份 `{"sourceName":…,"mSourceBtMac":…}`，有蓝牙 MAC 时去冒号→大写→MD5 得 32 hex，空则空串；可选 `canAlonePlayCtrl`（默认 `"0"`）与 `canHeadsetCtrl`（固定 `"1"`）；JSON 内 `/` 转义为 `\/`；② `setLocalDeviceInfo2`：`model`/`romVersion`/`appVersion`（number）；③ `{"canAlonePlayCtrl":"1"}` / `{"alonePlayCapacity":"1"}`；④ `{"isSameAccount":0}`（数字，非字符串）（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLocalDeviceInfoPayloadCodec.cs:19-31,78-160`、`.../miplay-research.md:295-310`）。
```

## P07 §4.3 真机状态后（04:261 之后）

**动作**：新增“认证通过后单帧失败矩阵”（04 只提到 `0x001e`/`0x0058` 两项）。

```markdown
**post-auth 单帧失败矩阵**（C；均为“互验通过后只发一帧即观察”）：

| 尝试 | 结果 |
| --- | --- |
| `0x0058` 身份（Windows 73B / 官方复原 105B） | 无 `0x0059`，socket 10053 关闭 |
| `0x001e` 空（密文 25B，seq 4） | 无同 seq `0x001f`，关闭 |
| `0x0040` 空 / 官方 JSON / 延迟 500ms | 均无 `0x0041`，关闭 |
| `0x0000` SafetyData `wfd://…:7236?mirrorMode=1`（密文 57B） | 关闭，无回调 |
| `0x001a` 单帧 | 无 `0x001b` |

结论：**不是**首帧内容/长度/身份单一因素；缺的是 `DealSafetyDone` 后的会话阶段/上下文（04 §9.1 #3/#4 的补充证据）。
来源：`.research/mpfw/docs/miplay-official-post-auth-sequence-live-validation.md:130-183`、`.research/mpfw/docs/miplay-post-auth-safetydata-state-boundary.md:173-256`、`.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md:843-1027`、`.research/mpfw/docs/miplay-post-auth-getdeviceinfo-live-readonly-result.md:1-49`。
```

## P08 §4.4 密钥派生后（04:298 之后）

**动作**：新增 SessionInfo 偏移表与双角色派生顺序。

```markdown
SessionInfo 偏移（A，`TCPSession::initTCPSessionInfo @0x1a5320`）：`+0x00` localIPv4 字符串、`+0x18` localPort、`+0x20` peerIPv4 字符串、`+0x38` peerPort；由 `getsockname/getpeername` 写入（`.research/mpfw/docs/miplay-research.md:438-455`）。
派生顺序**取决于本端角色**（A）：发送端角色 = `peerIPv4+peerPort+localIPv4+localPort`（`DeriveType1SafetyKey`）；接收/peer 角色 = `localIPv4+localPort+peerIPv4+peerPort`（`DeriveType1SafetyKeyForPeerSourceRole`）（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayTcpSessionInfo.cs:7-53`）。04 现只写了前者。
```

## P09 §4.6 规则后（04:335 之后）

**动作**：新增“出站 IV 选择（未解）”小节。这是 22 相对 04 最大的 SafetyData 缺失。

```markdown
#### 出站 IV 选择（未解，候选矩阵）

native 静态选择：key=`authKey` 前半段、AES IV 取 **type2 后半段**；但 S12 入站 `0x1402` 只有“前半作 IV”能解开 → 出站 IV 存在方向/会话阶段问题。合成向量：`authKey=0123456789abcdeffedcba9876543210`、`cmd=0x0040`、`seq=4`、明文 61 / 容器 73 / 整帧 82。

| 候选 | key | enc IV | dec IV | 合成向量帧 SHA-256 |
| --- | --- | --- | --- | --- |
| native-selection-symmetric-type2 | 前半 | 后半 | 后半 | `5c1d648c8cbd65c99b92bd96ef3e666aa648256b2d4ef82350513f6ae2eef21e`（预推进 2 帧） |
| observed-s12-inbound-symmetric-type1 | 前半 | 前半 | 前半 | `bd9f769e4a1f866ec3c467e34f5a88edb28ff890053ac896584863ad5ca57d6e` |
| asymmetric-native-outbound-observed-inbound | 前半 | 后半 | 前半 | 与 type2 同字节 `5c1d648c…ef21e` |
| post-auth-fork-native-selection | 前半 | 后半 | 后半 | `ee39934bafff4d66a729b38f7d034c00938f92d6a5f4cd31cb3db970b33a5b26`（预推进 0） |

四者均 `SafeForNetworkUse=false`。真实会话（2026-07-24，`192.168.10.4:8899`）SHA-256：native-no-reset=`29508b1064aaaa901e5de0d9e0b4467b4fcd42a9f334f4bca9f681fc3f0665bd`、promoted-type1=`41d298788a1a63930b706eb82c55554e756161024032a4148fd75f058948bee7`（`.research/mpfw/docs/miplay-post-auth-safetydata-state-boundary.md:50-82,112-140,173-214`；`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayPostAuthSafetyDataCipherProfile.cs:22-36`、`.../MiPlaySafetyDataSessionCipher.cs:3-7`）。
```

## P10 §4.7 版本表（04:352-364）

**动作**：在表尾追加两行。

```markdown
| 小爱音箱 LX06，固件 `1.74.1`（`mico_all_b9cbb_1.74.1.bin`，HDR1 SHA-256 `73058C64CBED0CFC915A0E7F162FEF21F01DCA28B477377DA6285B115083624C`，2021-04-25 构建） | rootfs/ramdisk/kernel 中**无** SafetyAuth/SafetyData/MiPlay/8899/`0x1400-03` 字符串 | 该镜像**不能**证明 8899 SafetyAuth 接收端；LX06 证据链=1.74.1→1.88.51→1.94.13 三代，2.1.x 版本假设作废 |
| 手机 `com.milink.service 17.2.4.1.2606161948`（当前 APK SHA-256 `ABE48100CD90EF872ABD40C8B5CAFA34F3561E8A7871865BF60CA93D2DFB1C4E`，native `libaudiomirror-jni.so` SHA-256 `DADB024547BAE1B210BD99E4C4AC00AD9595A8924E438EBD1730AAD7DF200DDF`） | 8899 编解码器/常量与旧 APK 一致；root 抓包见 Mi13P | 现代路径的**当前**静态依据（04 现只列 12.4.8.13 与 18.0.0.3） |
```

来源：`.research/mpfw/docs/miplay-s12-firmware-static-evidence.md:1-97`、`.research/mpfw/docs/miplay-lx06-firmware-receiver-stack.md:1-170`、`.research/mpfw/docs/miplay-root-phone-capture-evidence.md:237-286`。

## P11 §4.7 之后（新增 §4.8）

**动作**：新增一节“IDM / Continuity 业务身份与云控”（22 §10.5 的压缩版；04 现只有 §4.5 Lyra 一段）。

```markdown
### 4.8 IDM / Continuity 业务身份与云控（C，第三方不可得）

| 事实 | 内容 | 来源 |
| --- | --- | --- |
| `IDMServiceProto.IDMService` 字段号 | serviceId=1、type=2、name=3、endpoint=4、originalServiceId=5、superType=6、appData=7 | `.research/mpfw/docs/miplay-idm-runtime-service-id-map.md:1-83` |
| runtime serviceId 成立条件 | 注册 server proc、非空 serverId/serviceUuid/runtime serviceId、accepted advertising result；同步返回串须等于异步 `result.serviceId` | `.research/mpfw/docs/miplay-idm-start-advertising-identity.md:1-99` |
| Continuity 监听器 | `RegisterChannelListener` 第一字 `0x40083`=BLUETOOTH\|BLE\|WIFI_LAN\|REMOTE（不含 `WIFI_P2P 0x20`），`confirm=true`、trust level、optional values | `.research/mpfw/docs/miplay-research.md:586-649` |
| trustLevel 映射 | sameAccount→16、missing/unknown/trustGroup→32、sharedAccount→40、everyOne→48；incoming 必须 ≤ 配置值，否则 `ERR_CODE_TRUST_LEVEL_TOO_LOW` | `.research/mpfw/docs/miplay-continuity-static-networking-service-config.md:1-65` |
| 服务类型顺序 | multi-screen-collaboration、micast-tv、**miplay-audio**、input、handoff、idm-test、notification-local、mihome-hub、milink | `.research/mpfw/docs/miplay-research.md:653-661` |
| miplay-audio URN | `urn:aiot-spec-v3:com.mi.idm:service:miplay-audio:00017803:1.0` | `.research/mpfw/docs/miplay-research.md:600-618` |
| 云控配置 | `CloudCtrlProto.ServiceConfig`：serviceTypeId=1、serviceType=2；本地表 `app_intent(serviceType, appid)` 允许 `(5, URN)` | `.research/mpfw/docs/miplay-cloudctrl-service-config.md:1-75` |

边界：这些是**业务身份/云控授权**层，不等于 8899 通道认证；未证明其可替代 Lyra 取得 `authKey/streamKey/streamIV`。
```

## P12 §5.1 阶段 2（04:381 附近）

**动作**：改 `0x0037` 为“可选/可后到”，并补本项目自主发送正例。

```markdown
- **`0x0037` 是可选、可后到**：fresh legacy 会话中手机在**未收到** `0x0037` 时已推进 `0x001e`/`0x0058`；它也可能在 `0x001e` 之后才到（`.research/mpfw/docs/miplay-fresh-legacy-receiver-bootstrap.md:12-38`，B）。04 把它写成固定阶段 2 步骤需放宽。
- **自主发送正例（本项目）**：LX06 1.94.13 上于 `state=3` 后发明文空 `0x001e(seq=2)`，收到同 seq `0x001f(seq=2)`、415 字节、SHA-256 `BF693DD245AFA365D04BB246032A2A86BF9E28FC3765D3D9C36DB1F3F1E8155F`；解析 `model=LX06`、`romVersion=1.94.13`、`support=audio`、`deviceType=4`、`miName=小爱音箱Pro`（`.research/mpfw/docs/miplay-lx06-mpas-receiver-evidence.md:843-1027`，B）。
```

## P13 §6.1 反向连接（04:448-458 之间）

**动作**：新增 RTSP 完整消息序列表（04 只有 transport 映射与响应串）。

```markdown
发送端（作为 WFD RTSP server）需按序应答；**Ready 仅在 `TIME_OFFSET` 被 ACK 后成立**（A/B）：

| 步骤 | 消息 | 关键字段 |
| --- | --- | --- |
| 1 | R→S `OPTIONS`（两个，CSeq 都=1，可任意先后） | `Require: org.wfa.wfd1.0`；`wfd_timer_server_port=<ipv4 数值>:<port>` |
| 2 | S→R `200 OK` | Date/Server/CSeq/Public |
| 3 | R→S `GET_PARAMETER` CSeq=2 | 能力查询 body（`wfd_audio_codecs`/`wfd_client_rtp_ports`/`wfd_tcp_enable`/…） |
| 4 | S→R `200 OK` + body | 声明 AAC-only、TCP interleaved 能力 |
| 5 | R→S `SET_PARAMETER` CSeq=3 | 选 AAC + `RTP/AVP/TCP;interleaved` + `mode=play` + `wfd_presentation_URL` |
| 6 | R→S `SET_PARAMETER` CSeq=4 | `wfd_trigger_method: SETUP` |
| 7 | R→S `SETUP` | Transport 头；S→R `200 OK` 带 `Session` |
| 8 | R→S `PLAY` | S→R `200 OK` 带 `Range: npt=now-` |
| 9 | R→S `TIME_OFFSET`（CSeq=5；运行期 CSeq 从 6 起） | S→R `200`；收到 ACK 后才 Ready |

URL：WfdTarget=`rtsp://localhost/wfd1.0`，StreamTarget=`rtsp://<sender-ip>/wfd1.0/streamid=0`；`Session;timeout=60`。来源：`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspMessages.cs:14-159`、`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdSourceRtspSession.cs:7-19,44,66-94`、`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:184-199`。
```

## P14 §6.1 transport 表后（04:458）

**动作**：更正“TCP interleaved 长度前缀/通道号”的说法。

```markdown
- **更正：媒体 TCP 分帧不是 RTSP 的 `$`+channel(1B)+u16 长度。** 真实抓包中第三条反向 TCP 使用 `$`(0x24) + **24-bit BE 长度** + RTP 包（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdInterleavedFrameCodec.cs:4-27`；`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:199`；`.research/mpfw/docs/miplay-real-legacy-source-fresh-session.md:142-143`，A/B）。04 现写“长度前缀/通道号”应改为该 24-bit 形式。
```

## P15 §6.2 参数列表后（04:486）

**动作**：补 ADTS 逐字节公式与 TS PID/PES 细节。

```markdown
- **ADTS 逐字节**（A，7 字节）：`FF F9`；byte2=`0x40+(freqIdx<<2)`；byte3=`0x80+(len>>11)`；byte4=`(len&0x7FF)>>3`；byte5=`((len&7)<<5)+0x1F`；byte6=`0xFC`。采样率索引：96000→0、48000→3、44100→4、32000→5、24000→6、22050→7、16000→8、11025→10、8000→11（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayAdtsHeader.cs:9-42`）。
- **MPEG-TS/PES**（A）：PAT PID `0x0000`、PMT PID `0x0100`、PCR PID `0x1000`、AAC PID `0x1100`；program_number=1、stream_type=`0x0F`、stream_id=`0xC0`；每 AU 一个 PES，PES 到 ADTS 间 16 字节；PAT/PMT 带 CRC32；含 PCR 的 AU 先发 PAT/PMT/PCR 三包；表刷新 AU 位置 0,10,15,20,…（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayMpegTsAudioMuxer.cs:15-38,83-88`）。
```

## P16 §6.2 参数列表后（04:486）

**动作**：补 RTP 头与发流节奏细节。

```markdown
- **RTP**（A）：12 字节固定头，V=2、PT=33、marker 置位；u16 BE seq、u32 BE 90kHz 时间戳、u32 BE SSRC（实测 `0xDEADBEEF`）；每包 1–7 个完整 188B TS 包（最大 1472=12+7×188）；每 1024 样本 AU 时间戳 +1920 tick；单 RTP 可装最大 AU 长 =`(TS 包数−(有 PCR?3:0))×184−16`（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayRtpPacketCodec.cs:11-36`、`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:199`）。
```

## P17 §6.3 + §6.4（04:488-512）

**动作**：更正“无 Lyra 不能投送”的适用范围；补时钟实测数值。

```markdown
- **媒体加密结论（A）**：legacy-clear 抓包中官方前 30 个 PES 重组 ADTS 尺寸 689/690/690/689/690，FFmpeg 解出 AAC-LC 48kHz stereo ≈258kbit/s → 该路径媒体**未加密**（无 Lyra `streamKey/streamIV`）。04 §6.3 “没有 Lyra 通道时…不能完成可用投送”应限定为 **Lyra 加密分支**（`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:337-338`）。
- **时钟实测（B）**：CSeq5 `TIME_OFFSET=9,633,364,443us`；首 PCR `866,913,276@90kHz`→`9,632,369,733.3us`，比 TIME_OFFSET 早约 **994,709.7us**（≈协议 1s 播放延迟）；实现把初 PCR 锚定在 `TIME_OFFSET−1,000,000us`；PCR 为 90kHz、模 `2^33`，27MHz 值=PCR×300。修正运行 `TIME_OFFSET=1,408,359,153,701us`、初 PCR `6,493,149,545`（33 位回绕）；另一次 `TIME_OFFSET=1,415,153,637,704us`、PCR `7,104,653,105`（`.research/mpfw/docs/miplay-windows-audio-source-transmitter.md:325,327,329,341-342,349-350,495`；`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayWfdMediaClock.cs:11-14,38-80`）。
```

## P18 §9.2 更正记录（04:603-613 之后）

**动作**：追加三条更正（#10–#12）。

```markdown
10. **设备 IP 是观测端点，不是设备身份**：2026-08-07 DHCP 更正——旧标签 `.4=小爱音箱-7503 / .7=小爱音箱-6333` 已过期；当前 `.3=小爱音箱-7503=次卧的小爱音箱 Pro`、`.4=小爱音箱-6333=客厅的小爱音箱 Art`；可听验证目标为 `.3`（`.research/mpfw/docs/miplay-research.md:663-677`）。本文件与 04 中按旧 IP 写的设备名需按此重标。
11. **app5 首 2 字节确实是端口字段，但 1155 不可用**：`MiPlayLegacyAppData` 把前 2 字节解码为 `controlPort=BE16`（1155），但两台 S12 的 1155/33540 均不可连，8899 才是控制口；不要据该字段硬连（`.research/mpfw/src/DLNACast.Core/MiPlay/MiPlayLegacyAppData.cs:10-21`、`.research/mpfw/docs/miplay-research.md:16-20`，A/B）。
12. **`0x0001` 存在但未恢复**：抓包记录中出现过类似 Open ACK 的 `0x0001`，源码常量表未收录、语义未验证（C）；不要与 `0x0041`/`0x0035` 混用。
```

---

## 结尾：建议补入 04 §9.1 的缺口（仅列新增/需改写者）

1. **出站 SafetyData IV 与 cipher-phase**（现 #3 的细化）：native type2 / observed type1 / 方向 fork 三候选都只到“合成向量”，fresh-session 的正确出站 IV 未验证（见 P09）。
2. **`0x0022` 完整字段表与值类型**（现 #5）：四种值类型已恢复，`mediaInfoEx` 11 字段仅单份观测，字段语义未定（见 P05）。
3. **RTSP 序列未与真机 pcap 逐包对比**（新增）：16 条消息、CSeq5 TIME_OFFSET 门、CSeq6 起运行期仅在实现侧复现（见 P13）。
4. **5355 / `_miplay_lan._tcp` 路线**（新增）：无 MPFW 证据，05 章该说法应按 C 降级或删除（见 P03）。
5. **IDM runtime serviceId 与云控授权链**（现 #1 的细化）：字段/trust 映射已恢复，但“业务身份→8899 信任/替代 Lyra”未验证（见 P11）。
6. **`0x0001` / `0x0416` / `0x0417` / `0x005a` 语义**（新增）：命令号存在，载荷与触发条件未恢复（见 P04、P18）。
7. **`0x0058` 首帧接受条件**（现 #4 的补充）：Windows 身份、官方复原身份、73B/105B 长度均已被排除为主因，剩余变量=会话阶段/cipher 状态（见 P07）。
