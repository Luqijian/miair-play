# P2 收尾：真机抓到 Open / SetMirrorKey（2026-11-15 21:57，WorkBuddy 第 4 轮接续）

环境：Rust 容器 `miaird-p1` @ `192.168.50.252:8899`；手机 Mi 10 Pro `b9106c1` @ `.166`；
Python `miair-play:0.2.0` @ `.250/.251` 在线。本机设备指纹 `8211432f84a7`，与交出方一致（本机交接）。

## 1) 选中 Rust 行的可靠坐标（解决上轮误点"书房"）

`uiautomator dump` 仍为空（面板自绘），改用**截图视觉定位**，物理分辨率 1080x2340：

1. `input keyevent 224`（唤醒）+ `input keyevent 126`（确保播放，state=3）。
2. `input swipe 1050 60 1050 900 300` 展开控制中心。
3. **点媒体卡片右上角投送图标 `(456, 672)`** → 弹出带设备名的完整妙播列表（此前盲点设备磁贴会误点"书房"）。
4. 列表行位（物理坐标，列表弹出后再截图确认）：
   - 本机 `(400, 1157)`
   - 书房的书房的 Xiaomi 智能… `(400, 1328)`
   - **`MiAirPlay-Rust` `(480, 1475)`** ← 本次点这里
   - `MiAirPlay-Test` `(400, 1670)`
   - 行间距约 170px，点主标题文字区域不会误触相邻行。

投送后列表出现单选圈，选中行右侧显示「连接中」指示器。

## 2) Rust 容器日志（`docker logs --since 60s miaird-p1`）

```
13:57:36.653 DEBUG miaird::miplay::tcp  MiPlay 控制帧 cmd=0x0040 seq=330 payload=105B   # SetPlaySource
13:57:36.659 INFO  miaird::miplay::control SetMirrorKey 解析: streamKey=Some("90f98a7b39b04cac") streamIV=Some("3dca386dd7684dcc") authKey=Some("3fbc57002be549a7")
13:57:36.659 DEBUG miaird::miplay::tcp  MiPlay 控制帧 cmd=0x006c seq=331 payload=137B   # SetMirrorKey
13:57:36.665 DEBUG miaird::miplay::tcp  MiPlay 控制帧 cmd=0x0000 seq=332 payload=57B    # Open
13:57:36.665 INFO  miaird::miplay::tcp  MiPlay OpenDevice: wfd://192.168.50.166:39453 mirrorMode=1（媒体 P3 接入）
13:57:41.695 INFO  miaird::miplay::control SetMirrorKey 解析: streamKey=Some("8c04c728951343a4") streamIV=Some("8bdf263445b04caa") authKey=Some("665bdf1b79634e58")
13:57:41.700 INFO  miaird::miplay::tcp  MiPlay OpenDevice: wfd://192.168.50.166:39457 mirrorMode=1（媒体 P3 接入）
```

- 两轮（手机重试一次）都完整解析，**无 `拒绝` / 解密失败 / WARN / ERROR / 断开**。
- 心跳 `CMD_00FC` Ack 持续正常（`adb logcat`），TCP 长连接未断。
- 命令序与 `real-frame-facts.md` §5 一致：`0x0040 → 0x006c → 0x0000`。

## 3) 与 Python 逐字段对比

Python `miair-play` 历史日志（同一投送路径，格式锚点）：

```
INFO miair: SetMirrorKey 解析: streamKey=d39c6132077a4d43 streamIV=0232e68d0b074014 authKey=9a85c86e8fb74679
INFO miair: WFD 回连 192.168.50.166:41467（第 1/2/3 条连接，源 192.168.50.250）
INFO miair: MiPlay FFmpeg 首个 PCM: MPEG-TS 输入后 138ms
```

| 对比项 | Python | Rust | 结论 |
|---|---|---|---|
| 命令序列 | 0x0040 → 0x006c → 0x0000 | 同 | 一致 |
| SetMirrorKey 三字段 | `streamKey/streamIV/authKey`，16 字符小写 hex ASCII | 同 | 一致 |
| streamKey / streamIV 取前 16 字节 | `[:16].encode("ascii")` | `.chars().take(16)` | 一致 |
| authKey 完整保存 | 是 | 是 | 一致 |
| SetMirrorKeyAck | `0x006d`，载荷 `b"\x00"` | 同 | 一致 |
| OpenDeviceRequest.parse | `allow_missing_nul=self.safety is not None` | `self.safety.is_some()` | 一致 |
| OPEN 后回空 mediaInfoEx NOTIFY | 是（`_notification_sequence`） | 是（同名序列） | 一致 |
| 日志文本 | 裸值 | `Some("…")` 包装 | **唯一差异，已修** |
| OPEN 后启动 WFD 回连 | 是（`_run_wfd`） | **否（P3 缺口）** | 见 §4 |

**已修**：`miaird/src/miplay/control.rs` 的 `SetMirrorKey 解析` 日志改回裸值输出
（缺失打印 `None`），与 Python `%s` 格式逐字节对齐。本地 `cargo build --offline --release`
+ `cargo test --offline` 全绿（32 项），**此改动尚未部署到服务器容器**（容器仍跑旧镜像，
仅日志呈现差异，不影响协议）。

## 4) 用户观察到的「连接项一直转圈圈」——诊断结论

**不是 P2 控制层故障，是 P3 媒体层未实现的必然结果。**

- 手机 OPEN 里给的是 `wfd://<手机IP>:<动态端口>`，含义是「我已开 RTSP 端口，等接收端主动回连」。
- 按 `real-frame-facts.md` §3，接收端必须主动连手机 **3 条 TCP**（RTSP 控制 + image + media），
  且出站必须绑虚拟 IP；完成 OPTIONS 的 `authMsg` HMAC 挑战、SETUP 的 `MultiPort`、READY 后
  手机才判定投送建立成功。
- Rust 的 `MiplayTcpReceiver::handle_control()` 在 `open_request` 处**只打一条日志 + 回 NOTIFY**，
  没有任何 WFD 连接动作 → 手机停在「连接中」转圈，直到超时回落。
- Python 侧同一时刻日志有 3 条 `WFD 回连` + `首个 PCM`，正是 Rust 缺的这一段。

**恢复动作**：点列表「本机」`(400, 1157)` → 蓝色高亮回到本机，Rust 行转圈指示器消失，
音乐回本机播放。已完成并截图复核。

**结论**：P2 控制子集门禁（按定义：控制层握手 + 命令解析）通过；
但「投送连接成功 / 出声」必须等 P3（WFD/RTSP + TS 解密 + FFmpeg PCM）完成后才能成立。
P3 完成前不要选 Rust 行投送，否则必然转圈。
