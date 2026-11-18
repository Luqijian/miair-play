# P2 控制子集 · 真机验证证据（2026-11-15 21:32–21:36）

环境：Rust 容器 `miaird-p1`（镜像 `miaird:p1`，ID `79cfca825fe4`）@ `192.168.50.252:8899`；
手机 Mi 10 Pro `b9106c1` @ `192.168.50.166`。Python `miair-play:0.2.0` 仍在 `.250/.251` 运行。

## 1) TCP 8899 控制握手（服务端日志，完整）

```
[13:32:09.221] miaird::miplay::tcp  MiPlay TCP 控制接收器已启动: 192.168.50.252:8899
[13:32:31.584] miaird::miplay::tcp  MiPlay TCP 控制连接建立: 192.168.50.166:43026 (challenge 已发)
[13:32:31.586] cmd=0x0036 seq=0 payload=12B     # SourceVersion
[13:32:31.588] cmd=0x0029 seq=0 payload=40B     # LegacyChallengeAck(HMAC-SHA1 hex) -> 认证通过
[13:32:31.588] cmd=0x1400 seq=1 payload=129B    # SafetyInfo  -> 回 SafetyInfoAck + SafetyAuth
[13:32:31.638] cmd=0x1402 seq=2 payload=73B     # SafetyAuth  -> 回 SafetyAuthAck
[13:32:31.638] cmd=0x1403 seq=0 payload=137B    # SafetyAuthAck -> 互信完成 + 加密空 mediaInfoEx
[13:32:31.671] cmd=0x001e seq=3 payload=25B     # GetDeviceInfo -> 回 deviceInfo(deviceType=4)
[13:32:31.677] cmd=0x0058 seq=4 payload=153B    # SetLocalDeviceInfo
[13:32:31.689] cmd=0x0058 seq=5 payload=41B
[13:32:31.690] cmd=0x0034 seq=6 payload=25B     # GetMirrorMode -> 回 1
[13:32:31.803] cmd=0x0058 seq=7 payload=41B
[13:32:31.971] cmd=0x0058 seq=8 payload=41B
[13:32:32.418] cmd=0x0416 seq=9 payload=41B     # SourceCapabilityUpdate（只观察不回）
[13:32:32.795] cmd=0x000e seq=10 payload=25B    # GetVolume -> 回 38
[13:32:36.094] cmd=0x001c seq=12 payload=25B    # GetState -> 回 3（未 OPEN）
[13:33:06.099] cmd=0x001e seq=20 payload=25B    # 再次 GetDeviceInfo（面板刷新）
[13:35:33.501] cmd=0x0040 seq=55 payload=89B    # SetPlaySource（一次投送尝试时到达）
```

无 `拒绝` / `解密失败`。心跳(0x001a)/GetMediaInfo(0x0014) 按设计不打 DEBUG 日志（与 Python 对齐）。

## 2) 手机侧 deviceInfo 判定（logcat，节选）

```
Cir_Miplay_MiplayClientCallBackProxy: deviceUpdate:MiDevice{name='MiAirPlay-Rust', ip='6850252',
  mac='00FC', port=8899, deviceType=4, needPos='1', canRevCtrl='1', isSupportMpAbility='audio',
  haveSupportField=true, mCanAlonePlayCtrl=1, canHeadsetCtrl=0, deviceId='A95000FC',
  mHasDeviceInfo=1, lyraDeviceId='A95000FC', videoFlowCapacity='null'}
Cir_Miplay_DeviceManager: cast device:MiDevice{name='MiAirPlay-Rust', ... deviceType=4, mHasDeviceInfo=1 ...}
```

与同机 Python 实例（`MiAirPlay-Test`，deviceId A95000FA，mHasDeviceInfo=1）字段完全同级。
`grep RemoveDeviceInfo|16033|15024` 对 `A95000FC/Rust` **无命中**。

## 3) 常驻复核

- 面板截图 t0 与 t+50s：两帧均显示 `MiAirPlay-Rust`（音箱图标 + "暂无歌名"副标题）。
- TCP 连接持续：`netstat -tn` → `192.168.50.252:8899  192.168.50.166:43026  ESTABLISHED`
  （握手时建立的同一端口，50s 后仍 ESTABLISHED）。

## 4) 未完成项（P2 收尾 / P3）

- 真机投送时**仅捕获到 SetPlaySource(0x0040)**，未捕获 `Open(0x0000)` / `SetMirrorKey(0x006c)`。
  原因：adb 盲点坐标误点到"书房"真实音箱组（面板为自绘，`uiautomator dump` 返回空），
  手机回落到"本机"播放；媒体（WFD/RTSP）本就属 P3，未实现时投送到 Rust 不会出声。
- 下一步：用可靠方式选中 MiAirPlay-Rust 行（有单选圈时点圈；屏幕物理分辨率 1080x2340），
  抓 `Open`/`SetMirrorKey` 与 Python 逐字段对比，完成 P2 门禁；随后进 P3。
