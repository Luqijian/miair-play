# MiAirPlay

把局域网内的 AirPlay 设备（1 与 2）虚拟成小米妙播（MiPlay）音箱：小米手机/平板的妙播列表一键投送，音频经桥接转发到 AirPlay 输出。

## 特性

- **全自动设备发现**：启动后扫描局域网 mDNS（`_airplay._tcp` / `_raop._tcp`），发现到什么设备就自动创建什么虚拟音箱——**零配置**，不需要指定任何 target。
- **AirPlay 1 + 2 双协议**：classic RAOP（ALAC，支持 et=0/et=1 加密、DACP 播放控制、封面/元数据/进度）与标准 AirPlay 2（HAP 配对 + PTP 时钟同步 + ALAC）。
- **auto 协议选择**：每台设备默认 `auto`，每次投送实测用哪种协议能通；也可在 WebUI 设备页按设备固定 `ap2` / `classic`。
- **WebUI 控制台**：概览 / 设备（改名、选协议、启停）/ 活动 / 诊断 / 设置。
- **多设备组同步**：多台手机同时投不同虚拟音箱时按统一时间线对齐。

## 部署（一条命令）

要求：Linux 宿主（已在 iStoreOS / OpenWrt 类 br-lan 环境验证），Docker。

```sh
docker run -d --name miair \
  --network host --cap-add NET_ADMIN \
  -v /opt/miair-data:/data \
  -p 18082:18082 \
  miair_play-miaird:latest
```

就这两步。之后打开 `http://<host>:18082`，手机妙播列表里会出现与发现的 AirPlay 设备同名的虚拟音箱。

说明：

- `--cap-add NET_ADMIN` 用于在宿主网卡上自动挂载虚拟音箱 IP 别名（池默认 `192.168.50.250` 起 5 个，可用 `MIAIR_IP_BASE`/`MIAIR_IP_COUNT` 调整）。宿主已手工配好别名时可省略。
- 所有状态（设备偏好、虚拟 IP 分配、身份）持久化在 `/data`，重启不丢。
- 日志级别用 `RUST_LOG` 调整（默认 info）。

## 构建镜像

```sh
docker build --network host \
  --build-arg CARGO_FEATURES=ap2_std \
  -f miaird/Dockerfile.p1.nobuildkit \
  -t miair_play-miaird:latest .
```

（`ap2_std` 是标准 AirPlay 2 协议栈，建议始终开启。）

## 使用

1. 手机下拉控制中心 → 妙播/投送 → 设备列表出现虚拟音箱（名字 = 对应 AirPlay 设备的广播名）。
2. 点选即投。音频从手机 → miaird → 对应 AirPlay 设备。
3. 设备上下线自动跟随：AirPlay 设备关机，虚拟音箱约 6 分钟后从妙播列表消失；重新开机自动回来（保持同名同 IP，手机侧无感）。

## 配置（可选，全部有默认值）

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `MIAIR_IP_BASE` / `MIAIR_IP_COUNT` | `192.168.50.250` / `5` | 虚拟音箱 IP 池 |
| `MIAIR_WEB_PORT` | `18082` | WebUI 端口 |
| `MIAIR_DATA_DIR` | `/data` | 持久化目录 |
| `MIAIR_RAOP_ENCRYPT` | 关 | classic RAOP 音频加密（et=1），接收端要求时开启 |
| `RUST_LOG` | `miaird=info` | 日志级别 |

不再支持 `MIAIR_INSTANCES` 静态实例列表（2026-11-30 移除）：一切以自动发现为准，设备偏好（改名/协议/启停）在 WebUI 设备页设置并持久化。

## 协议与文档

- AirPlay 协议逆向与实现说明：`docs/02-airplay-protocol.md`
- MiPlay 协议：`docs/03-miplay-implementations.md` / `docs/04-miplay-protocol.md`
- 阶段记录：`docs/plan/phase-p1*.md`；剩余工作：`TODO.md`
