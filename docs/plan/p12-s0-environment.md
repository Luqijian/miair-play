# P12 S0：AP2 realtime ALAC（type 96）验收接收端环境

> 本文件由 S0 环境子任务产出，是**唯一允许写入**的交付文件。
> 结论口径：接收端环境 **PASS**；`timingProtocol:"NTP"` 路径 **FAIL**；`timingProtocol:"PTP"` 路径 **PASS（控制面 + realtime ALAC type 96 RTP 全通）**。
> 不把"接收端能起"等同于"S0 达成"——真正的音频解码完整性需真 ALAC sender/真机验证（见 §6）。

---

## 1. 最终选定方案

**官方 Docker 镜像 `mikebrady/shairport-sync:5.6.3`，部署在服务器（ssh `Home-PVE-iStoreOS`）上，用 `--network host`。**

- Pull 结果：Digest `sha256:8ae074fc6ca71dc9e52789afc21e59319d878efe5b06d2ac4e9a08db78ad329c`。
- 版本串（verbatim）：
  `5.6.3-dirty-AirPlay2-smi11-OpenSSL-Avahi-ALSA-PulseAudio-PipeWire-dummy-stdout-pipe-soxr-convolution-metadata-mqtt-dbus-mpris-sysconfdir:/etc`
- 该镜像是设计稿 `docs/plan/p12-ap2-standard-design.md` §S0 首选（shairport-sync 5.6+，唯一同时支持 AP2 realtime ALAC + Linux 的开源接收端）。
- ENTRYPOINT=`./run.sh`，ENV `ENABLE_AVAHI=1`；run.sh 自动启动 dbus / avahi-daemon / nqptp。
- 关键开关：`--service-type=airplay2`（强制 AP2 模式）、`-a <name>`（播放名）、`-v`（verbose）、`-o stdout`（音频写 stdout）、`-p 7000`（RTSP 端口）。
- 可选 mDNS backend：avahi、metadata；可选 audio backend：alsa(default)、pipewire、pulseaudio、pipe、stdout、dummy。

为何不用其它方案（失败原因见 §5）：宿主 apt 源只有 3.3.8（AirPlay1），离线 pip 装 PyAV 无 wheel，`--dns` 在 bridge 网络下解析失败。官方 5.6.3 镜像一步到位。

---

## 2. 完整可复现启动命令（服务器）

```bash
ssh Home-PVE-iStoreOS 'docker rm -f sp-ap2b >/dev/null 2>&1; docker run -d --network host --name sp-ap2b -e ENABLE_AVAHI=1 mikebrady/shairport-sync:5.6.3 --service-type=airplay2 -a P12S0Recv -v -o stdout -p 7000 -- output_rate=44100 output_format=S16_LE output_channels=2'
```

要点 / 坑：

1. **必须 `--network host`**。bridge 网络下即使 `--dns 114.114.114.114` / `223.5.5.5`，容器仍 `Temporary failure in name resolution`；host 网络下 `getent hosts deb.debian.org` 成功。（宿主 `/etc/resolv.conf` nameserver=127.0.0.1，Docker bridge 的 DNS 转发不通。）
2. **必须 `-e ENABLE_AVAHI=1`**（默认值）。设为 0 时 run.sh 死等 `/var/run/avahi-daemon/pid`，每 5 s 打印 `Warning: avahi is not running`，NQPTP/AP2 起不来。
3. host 上已有多个 avahi-daemon / miaird 占用 UDP 5353，但容器内 avahi 用 host 网络仍可广播（见 §3 mDNS 证据）；TCP 7000 空闲可用。
4. 看日志：`ssh Home-PVE-iStoreOS 'docker logs -f sp-ap2b'`。
5. 容器内端口核对：`ssh Home-PVE-iStoreOS 'docker exec sp-ap2b netstat -tulpn'` → TCP `0.0.0.0:7000` LISTEN（shairport-sync），UDP 319/320 由 nqptp 绑定。

停止/清理：`ssh Home-PVE-iStoreOS 'docker rm -f sp-ap2b'`。

---

## 3. 已验证的接收端 PASS 证据（日志锚点，verbatim）

启动阶段（`docker logs sp-ap2b`）：

```
Shairport Sync Startup (Thu Nov 19 15:02:54 UTC 2026)
Starting NQPTP (Thu Nov 19 15:02:54 UTC 2026)
shairport.c:1906 nqptp shared memory interface name derived from name: "/nqptp-P12S0Recv".
shairport.c:2168 NQPTP service found.
shairport.c:3075 Startup in AirPlay 2 mode, with features 0x401c4a00,0x5c340 on device "96:1e:ad:77:b4:bd".
shairport.c:3482 rtsp listening port is 7000.
shairport.c:3485 player name is "P12S0Recv".
```

mDNS：`avahi-browse -at` 可见 `961EAD77B4BD@P12S0Recv _raOP._tcp local`（br-lan / vlan1 均广播；实际为 `_raop._tcp`）。

发现/连接：本机 `pyatv 0.18.0` 扫到 `P12S0Recv@192.168.50.254`（也见 `10.0.0.2`），`pyatv.connect()` 成功，metadata 读到 `Media type: Unknown / Device state: Idle`。

⇒ 接收端本身（容器、AP2 模式、NQPTP 319/320、mDNS、RTSP 7000、pyatv 可连）**全部 PASS**。

---

## 4. 关键协议校准：NTP FAIL / PTP PASS

### 4.1 NTP 路径 FAIL（对应设计稿 §6.1 前置门 R1 风险）

本机用 pyatv `atv.stream.stream_file('downloads/test_tone.wav')` 推流，触发真实 AP2 初始 SETUP。接收端日志（verbatim）：

```
rtsp.c:2504 Connection 3: SETUP: NTP setup from 10.0.0.10:1925 ("pyatv") to self at 10.0.0.2:7000.
rtsp.c:2658 SETUP on Connection 3: ntp stream handling is not implemented!
rtsp.c:2660 *warning: Shairport Sync can not handle NTP streams.
```

pyatv 侧：`HttpError('RTSP/1.0 method SETUP failed with code 501: Not Implemented')`。无 RECORD / 无音频 RTP / 无 PCM 输出。

**根因（shairport 5.6.3 源码 `rtsp.c:2657-2660`）**：NTP 分支只打印未实现警告，直接落到 501，从不处理。配置里无强制 NTP 开关；`use_precision_timing="auto"` 与 timingProtocol  Negotiation 无关（config 行 204）。

失败请求的 SETUP#1 body（完整，供发送端校准，verbatim JSON）：

```json
{"deviceID":"AA:BB:CC:DD:EE:FF","sessionUUID":"16083D64-83C0-47B7-A4A7-C5B916DBB49D","timingPort":63397,"timingProtocol":"NTP","isMultiSelectAirPlay":true,"groupContainsGroupLeader":false,"macAddress":"AA:BB:CC:DD:EE:FF","model":"iPhone14,3","name":"pyatv","osBuildVersion":"20F66","osName":"iPhone OS","osVersion":"16.5","senderSupportsRelay":false,"sourceVersion":"690.7.1","statsCollectionEnabled":false}
```

### 4.2 PTP 路径 PASS（控制面 + realtime ALAC type 96）

pyatv 0.18 **没有公开 PTP 开关**——`pyatv/protocols/raop/protocols/airplayv2.py:61` 硬编码 `"timingProtocol": "NTP"`，`timing.py` 全为 NTP 实现；`ap2_session.py:124` 的 remote-control-only 会话用 `"None"`。shairport 侧亦无 `--ap2` / force-PTP-only 参数（NQPTP 存在即接受 PTP）。

用临时脚本在运行时把 `RtspSession.setup` 的 body dict 中 `timingProtocol` 从 `"NTP"` 改写为 `"PTP"`（不改任何业务代码、不改 site-packages），再跑同一 `stream_file()`：

- pyatv 侧：`stream_file RETURNED OK`（不再 501）。
- 接收端日志：
  ```
  rtsp.c:2653 SETUP on Connection 6: PTP setup -- no timingPeerInfo plist.
  ```
  （即拿到 200，进入 PTP 分支。）
- 第二个 SETUP（stream）body 为 realtime ALAC：
  ```json
  {"streams":[{"audioFormat":2048,"audioMode":"default","controlPort":54937,"ct":1,"isMedia":true,"latencyMax":88200,"latencyMin":11025,"shk":"<32B>","spf":352,"sr":44100,"type":96,"supportsDynamicStreamID":false,"streamConnectionID":1352799957}]}
  ```
- RTP 包持续到达（每包 1408 B，`player.c:1358` 反复打印 `error -1094995529 during decoding. Gross data size: 1408`），直至
  ```
  rtsp.c:2366 Connection 6 from "pyatv": TEARDOWN (AP2 PTP) rtsp://10.0.0.10/1352799957 ...
  ```

⇒ **PTP SETUP 被接受、ALAC type 96 stream 被接受、音频 RTP 真实到达**。这就是 S0 要的"能接收标准 AP2 realtime ALAC"的验收环境。发送端 fallback 默认值应为 `PTP`（lead 已提交 f49e21a，把 timingProtocol 改为可配置、默认 PTP）。

### 4.3 解码错误的归因（重要 caveat）

RTP 到达但 ALAC 解码报 `AVERROR_INVALIDDATA`（-1094995529），**这是 pyatv 发送端限制，不是接收端问题**：pyatv 在 SETUP#2 声明 `type:96`（ALAC）却发送 raw PCM（`airplayv2.py:134 `"ct":1, # Raw PCM`；`audio_source.py` 头部注释 "raw PCM frames"），接收端按 ALAC 解码必然失败。真实 iPhone / 我们真发 ALAC 帧的 sender 不会出现此错误。此环节需真机/真 ALAC sender 验证，本环境无法用 pyatv 完成"听到声音"的终验。

---

## 5. timingPeerInfo / timingPeerList 精确结论（shairport 5.6.3）

针对 lead 关于报告 02 §6.3"PTP 时 timingPeerInfo/timingPeerList 必填"的质疑，逐行核对源码 `rtsp.c:2554-2656`：

| 字段 | 5.6.3 源码行为 | 是否必填 |
| --- | --- | --- |
| `timingProtocol` | `:2489-2510` 解析；`"PTP"`→`ptp_stream`/`ts_ptp`；`"NTP"`→501；`"None"`→remote-control | **必填且必须为 PTP** |
| `timingPeerInfo` | `:2616` 仅检查**请求里是否存在**；存在→接收端**自行构造响应** `{Addresses:[IPv4/IPv6 str...], ID:<self_ip_string str>}`（`:2618-2651`）；不存在→`:2653 debug("no timingPeerInfo plist.")`，仍 `:2656 resp=200` | **非必填** |
| `timingPeerList` | 5.6.3 `rtsp.c` 全文**零引用** | **非必填** |
| `SupportsClockPortMatchingOverride` | 全文**零引用** | **非必填** |
| `groupUUID` | `:2555` 读 string；缺省仅 debug level 3 "No groupUUID in SETUP" | 可选 |
| `groupContainsGroupLeader` | `:2571-2577` 读 `plist_get_bool_val`（**bool**）；可选 | 可选 |

响应体仅含：`eventPort`(uint)、`timingPort`(uint，PTP 下为 `0` dummy)、可选 `timingPeerInfo`。

**结论**：报告 02 §6.3 那条"PTP 必填 timingPeerInfo/timingPeerList"对 shairport 5.6.3 **不成立**（C 级校准，仅对该接收端；Apple 接收端仍可能需要，但本机无真机 SETUP#1 捕获，不臆造其精确二进制类型）。当前 `setup_session_body_timing` **不应**臆造 `SupportsClockPortMatchingOverride` 等字段——无权威格式，加了反而有风险。实测 PTP body 只需 `timingProtocol:"PTP"` + 常规 device/session 字段即可通过。

---

## 6. 每种尝试的失败原因与下一步建议

| # | 尝试 | 失败原因 |
| --- | --- | --- |
| 1 | `debian:bookworm-slim` + `apt-get update` | 卡死（bridge 网络 DNS/源不可达） |
| 2 | `python:3.11-slim` + `pip install av==8.1.0` | 仅 sdist 无 wheel，缺 distutils/编译链失败 |
| 3 | 容器 `--dns 114.114.114.114`/`223.5.5.5`（bridge） | `Temporary failure in name resolution`；宿主 `resolv.conf`=127.0.0.1，Docker bridge DNS 转发不通 |
| 4 | 宿主 apt 装 shairport-sync | 源仅 3.3.8-1+b2（AirPlay1）；旧 3.3.8 容器 `shairport339` 在 SETUP 后 `Segmentation fault` |
| 5 | 源码编译容器（sps-build/sps-build2） | apt 源仍只有 3.3.8，放弃并删除 |
| 6 | pyatv 默认 NTP 推流 | 接收端 501 `ntp stream handling is not implemented!`（§4.1） |
| 7 | pyatv 改写 PTP 后"听到声音" | RTP 到达但解码 -1094995529，因 pyatv 声明 ALAC 却发 raw PCM（§4.3），非接收端问题 |

已清理：容器 `shairtest` / `shairport339` / `elated_leakey` / `sps-build*` 全部删除；仅保留运行中的 `sp-ap2b` 供后续验证。

**下一步建议**：

1. 发送端保持 `timingProtocol` 默认 `PTP`（已改），`setup_session_body_timing` 不臆造 timingPeerInfo/timingPeerList。
2. S0 门禁判定应以"PTP SETUP 拿到 200 + SETUP#2 type 96 被接受 + RTP 到达"为准（本环境已满足，见 §4.2）；不要以 pyatv 的 PCM/ALAC 解码错误否定接收端能力。
3. 真机终验：用 P12 发送端（真 ALAC 帧）push 到本机 `P12S0Recv`，确认无 `error -1094995529 during decoding`、有实际音频输出，再做听感/字节流核对。
4. 若需在 Apple 真机接收端验证，另开任务抓真机 SETUP#1 body 以确定 `timingPeerInfo` 精确格式——本环境无法提供该证据。

---

## 7. 环境信息速查

- 工作目录：`E:\Project\miair_play`；服务器：`ssh Home-PVE-iStoreOS`（iStoreOS 6.6.119 x86_64，Docker 27.3.1）。
- 服务器宿主 IP：`192.168.50.2` 及 `.250`–`.254` 别名；容器 host 网络看到 `10.0.0.2`。
- 本机（Windows）Python 3.10.6，pip 23.1.2，索引 `https://mirror.nju.edu.cn/pypi/web/simple`（可达）。
- 本机已装：pyatv 0.18.0、cryptography 50.0.2、zeroconf、ifaddr；`srptools` 已降级到 1.0.0（2.0.0 与 pyatv 0.18 不兼容：`TypeError: SRPClientSession.__init__() takes 2 positional arguments but 3 were given`，见 `pyatv/auth/hap_srp.py:147` / `pyatv/protocols/airplay/srp.py:159`）。
- 测试素材：`downloads/test_tone.wav`。
- pyatv scan 需传 loop：`pyatv.scan(loop=asyncio.get_running_loop(), timeout=5)`；device 无 `.protocols`，只有 `.services`。
