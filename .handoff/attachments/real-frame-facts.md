# 本轮真机帧事实（2026-11-14 ~ 11-15，WorkBuddy 收集）

> 全部来自真机抓包 + 手机 logcat 交叉验证。写单测 fixture 或排查协议层时以本文为准。

## 1. lyra 0x21 通道协商（解决 52008）

手机在 `OnChannelConfirm` 后发加密 negotiate 命令（约 60/65B 明文），20~25s 内收不到正确响应即报
`52008 channel negotiate timeout`，并移除投送入口。

**真机响应**：`21 04 00 3c 01 <12B nonce> <27B 明文密文> <16B tag>`（60B 帧）。

**27B 明文 = 16B ChannelProtocol 头 + 11B protobuf**：

| 偏移 | 值 | 含义 |
|---|---|---|
| [0] | 0x10 (16) | 头长度 |
| [2] | **3** | `protocol_type` = `response_of_peer_port`（枚举 0..7，只有 3 带端口被接受） |
| [3] | 0x10 (16) | 固定 |
| [4:6] | u16 BE | 整段明文总长（DisassembleProtocol 校验 input_len==total_len，必须按实际长度重写） |

protobuf 体（`ResponseOfPeerPort`）：
```
f1 = client_channel_id   # 必须回显 negotiate 请求 protobuf 的 f1（手机本地 channel id，实测 2/5）
f2 = peer_channel_id     # 服务端分配，实测 274/276/284/293
f3 = 8899                # 控制端口
f5 = 1
f6 = 0
```
错填 f1=peer_id 时手机报 `52013 channel invalid id`。ptype=6 也能建通道但 port=0，不可用。

**成功断言（logcat）**：
```
HandleChannelCreate:189 channel_info={channel_id=2, peer_id=274, role=2,
  device_id=A95000FA, service_name=com.milink.service:smartplay, is_socket=1,
  addr=192.168.50.250, port=8899, key=32}
```

## 2. UDP 8899 控制通道（KCP conv=0x12345678）

通道建立后手机另开 KCP 会话连 **UDP 8899**：

1. 30B 握手 `01 01 ff ff ...` → 真机**逐字节 echo**（不 echo 手机不继续）。
2. 176B `81 04 00 b0` 加密帧 → 用 negotiate 请求 protobuf **f4 的 32B 密钥**（AES-256-GCM，
   12B nonce 前缀，16B tag）解密得到 cmd5 认证 JSON：
```json
{"wlan0ip":"192.168.50.166","authKey":"<16 hex>","streamKey":"<16 hex>","streamIV":"<16 hex>"}
```
3. 不回响应 → 手机 `LOGI_DISCONNECT code=15024` 中止投送；回响应后消失。

响应明文结构（cmd5）：`01 01 ff ff | 00000088 | 0001 0100 0001 0000 | 007e | 0005 | ...JSON...`
（`build_control_auth_response(plain, local_ip, mode)`，mode=2 = 回显 JSON 但 wlan0ip 换成本机）。

## 3. WFD / RTSP（对照 FusionPlay 修正）

- 手机 OPEN 后**回连手机自己的 RTSP 端口**（真机 37947 动态），我们主动连它 3 条 TCP：
  RTSP 控制 + image + media；三条连接的**本地源端口**写进 SETUP 的
  `MultiPort: image_port=X;multi_port=Y`，手机按源端口匹配数据通道。
- 出站必须 `local_addr=(192.168.50.250, 0)`，否则手机 `index:1 and ip not match` → stopMirror → TEARDOWN。
- OPTIONS 带 `authMsg` 挑战 → 200 响应需 `authMsgAck = HMAC-SHA256(authKey, challenge)`（hex）
  + `authKeyType: 2` + `authAlgorithmVal: 4`；我方 OPTIONS 也要带 `authMsg`，校验手机回 Ack。
- 能力集：`wfd_audio_codecs_v2: 15 3 3`（旧 `wfd_audio_codecs: AAC ...` 会被 TEARDOWN）。
- 手机 SET_PARAMETER 下发 `wfd_audio_codecs_v2: 1 1`；随后 `wfd_trigger_method: SETUP`，
  我方回 200 并主动发 SETUP（带 MultiPort），收到 200 + Session 后**即就绪，不发 PLAY**（发了被 TEARDOWN）。
- 手机随后发 `TIME_OFFSET`（RTSP method，CSeq=5），我方回 200。
- TEARDOWN 以 `SET_PARAMETER wfd_trigger_method: TEARDOWN` 形式到达，READY 态必须回 200，否则手机
  `TEARDOWN trigger timed out, forcing disconnection`。

## 4. 媒体：MPEG-TS / PES 加密（FusionPlay `finish_pes` 算法）

- 音频 PID = **0x1100**，stream_id 0xC0，一个 ADTS 帧一个 PES（declared 长度跨 2 个 TS 包）。
- 密钥：SetMirrorKey(0x006C) JSON 的 `streamKey`/`streamIV` 各取 16 **ASCII** 字节（非 hex 解码）。
- IV 定位（关键）：`pes[7]` 标志位跳转可选头：
  ```
  cursor = 9
  if flags & 0x80: cursor += 5; if flags & 0xC0 == 0xC0: cursor += 5
  if flags & 0x20: cursor += 6
  if flags & 0x10: cursor += 3
  # cursor 处为扩展标志字节；bit7 置位时 IV = pes[cursor+1 : cursor+17]
  ```
  `9 + pes[8]` 是载荷起点（密文区），不是 IV 位置——这是本轮最大的错误来源。
- 解密：`elementary = pes[9+pes[8]:]`；若已是明文 ADTS（`FF F?`）跳过；否则
  `enc_len = min(len(elementary), 256) // 16 * 16`，AES-128-CBC 从 `elementary[0]` 一次解完。
- `stream_iv` 持久：初始 = SetMirrorKey 的 streamIV；每帧有私有 IV 则覆盖；无则沿用上一帧。
- 原始流特征：PES 载荷前 256B 全随机（密文），之后明文（实测静音帧为大量 0x00 + `37ed80`）。
- 成功断言（容器日志）：
  ```
  MiPlay FFmpeg 首个 PCM: MPEG-TS 输入后 121ms
  MiPlay 检测到非静音 PCM: 输入后 NNNms, peak=1594
  ```
  此前错误实现为 93723ms / 122623ms。

## 5. TCP 8899 legacy 命令序（一次成功投送）

`SOURCE_VERSION(0x0036)` → `SAFETY_INFO(0x1400)` → `SAFETY_AUTH(0x1402)` →
`SET_PLAY_SOURCE(0x0040)` → `SET_MIRROR_KEY(0x006C)` → `OPEN(0x0000)` →
WFD 回连 → 之后每秒 `SET_POSITION(0x0056)`、`SET_MEDIA_INFO(0x0012)`、`GET_PARAMETER` keepalive。

`0x006C` 的 payload 在 Safety 层加密，原始 hex 像 `000701e00a...`；解析后日志：
```
SetMirrorKey 解析: streamKey=36cb5186f3224b3c streamIV=37b354b358f2467c authKey=e4b06abdd81a4ef0
```

## 6. 失败诊断速查（手机 logcat）

| 现象 | 含义 |
|---|---|
| `52008 channel negotiate timeout` | 0x21 响应没发/格式错 |
| `52013 channel invalid id` | 响应 f1 填成了 peer_id |
| `15024` + `LOGI_DISCONNECT` | UDP 8899 cmd5 认证无响应 |
| `index:1 and ip:XXXX not match` → stopMirror | WFD 出站源 IP 不是 .250 |
| `Connection reset by peer` → closeCmdSession | 我方接收端异常断开（查容器 traceback） |
| `TEARDOWN trigger timed out` | READY 态未回 SET_PARAMETER 200 |
| `finishPlay: ctrl_type[-1] video_play[1] audio_play[1]` | 通道/媒体握手已完成，进入播放判断 |
