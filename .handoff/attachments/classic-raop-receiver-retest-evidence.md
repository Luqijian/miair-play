# classic RAOP 复测证据（2026-11-16 深夜 ～ 11-17 凌晨，ZCode 第 6 轮接续）

## 结论

- **桥代码零缺陷**：`run_classic_output`（`-a` ALAC）在健康接收端上音高精确、内容保真。用户真机听感确认「OK」（2026-11-17）。
- **根因 = shairport-sync 4.x 验证接收端**，三层叠加：
  1. L16（无 `-a`）announce → 4.x 直接 **fatal 退出**（`connection N: could not initialise the codec context`，即 p7 时代那个错误；旧容器被反复探测污染，加重了误判为「shairport 自身老毛病」）。
  2. ALAC 模式 → 4.x 能出流但**解码失真**（音调偏移+噪声；440Hz 探测进去出来是散谱，FFT 主分量 3142/10492Hz，无 440 峰）。
  3. 测试容器入口点的 **socat 方向写反**（`-u TCP-LISTEN:9999 -` 数据从 TCP 流向 stdout，shairport 的 PCM 送不到客户端；正确为 `socat -u - TCP-LISTEN:9999,...`）。
- shairport 3.3.x 两种模式均精确还原；4.x 不可用作验证接收端。

## 修复与部署（服务器 192.168.50.2）

- 测试接收端容器 **`shairport339`**：Debian bookworm **apt 版 shairport-sync 3.3.8**（版本串含 `-stdout-` 后端），入口点要点：
  - `mkdir -p /run/dbus /run/avahi-daemon`（slim 镜像没有，缺了 dbus 起不来）
  - dbus + avahi 必须启动（shairport 无 mDNS 广播会 fatal exit：`Could not establish mDNS advertisement!`）
  - 输出链：`shairport-sync -v -o stdout -- output_rate=44100 output_format=S16_LE output_channels=2 | socat -u - TCP-LISTEN:9999,reuseaddr,fork`
  - 镜像已 commit 为 `miair-shairport339:latest`；一键重建脚本 **`scripts/shairport339-setup.sh`**（含清理残留 raop_play、旧容器）
- 本地实时听流/抓流工具 **`scripts/pcm_tcp_player.py`**：连 `.2:9999`，sounddevice 实时播放（默认输出 DELL U2723QX）+ 每 2s 打印 bytes/frames/peak/速率 + `--out` 抓原始 PCM 供 FFT/互相关分析。

## 验证数据

| 项 | 结果 |
|---|---|
| 440Hz 探测 @3.3.8 ALAC | 输出 **440.0Hz，比值 1.0000**，rms 676（= 956/√2 理论值，频谱干净） |
| 440Hz 探测 @3.3.8 L16 | 同样 440.0Hz |
| 440Hz 探测 @4.x ALAC | 散谱（3142/10492Hz…），无 440 峰 |
| 音乐互相关（cast 段 vs 源 WAV 同段） | **0.78 强匹配**，偏移 3s ≈ raop_play 1250ms 延迟 + shairport 缓冲 |
| 真机 `.253` → classic → 3.3.8 → PC 音箱 | 用户确认音调正确、无噪声 |
| 桥日志 | OpenDevice → WFD READY → 首个 PCM 168/171ms（peak 15441/22643）→ 首块推送 3528B，无错误 |

## 排查方法备忘

- `raop_play` 参数语义（strings 提取 usage）：`-a`=ALAC 压缩；`-m <0[,1][,2]>`=mDNS 元数据能力（text/artwork/progress），**与音频无关**；`-p`=设备端口（不是本地端口）；EOF 后**不退出**，会占住接收端会话，每次探测后必须 kill 残留进程。
- raop_play ALAC 的 ANNOUNCE fmtp：`352 0 16 40 10 14 2 255 0 0 44100`（tcpdump 抓的，声明正确——排除速率声明问题）。
- 抓 RTSP/流内容：`tcpdump -i any -A -s 2000 host 192.168.50.2 and port 5000`，grep `ANNOUNCE|fmtp`。
- shairport `-o stdout` **只在有活跃会话时出流**（不持续输出静音）。
- 服务器 ssh shell 是 **zsh**：`rm /tmp/a*.out` glob 不匹配会整条中止，用显式文件名。
- Rust ffmpeg（media.rs:383）输出 48k，Resampler（audio.rs:524）数学正确——排查时先分清「探测直喂 raop_play（绕过 Resampler）」与「全链路」的差异可快速二分定位。
- **已知输入频率探测法**：推 440Hz 正弦 → 对抓取流 FFT 求比值，是验证音频链路音高最快最硬的手段（比音乐互相关快得多，后者受对齐影响易误判）。

## 收尾状态（2026-11-17 00:24）

- miaird 已恢复默认 compose 配置：`MiAirPlay-Rust (A95000FC @ .252) → 192.168.50.10:5000`（AP2）。
- shairport339 保留为 classic 常备测试接收端（`.2:5000`，PCM 经 `.2:9999`）。
- `audio.rs` 仅修正注释（:600–603，记录实测结论），功能代码未动，无需重建镜像。
- 手机投送已切回本机；`/tmp` 探测文件已清理。
