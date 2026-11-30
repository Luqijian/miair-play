<div align="center">

# MiAirPlay

**把局域网内的 AirPlay 设备（1 与 2）虚拟成小米妙播音箱**

小米手机 / 平板的妙播列表里一键投送，音频经桥接转发到真实的 AirPlay 输出。

![status](https://img.shields.io/badge/status-%E5%BC%80%E5%8F%91%E6%97%A9%E6%9C%9F-orange) ![platform](https://img.shields.io/badge/platform-Linux%20%7C%20Docker-blue) ![license](https://img.shields.io/badge/license-MIT-green)

</div>

---

## 这是什么

小米的妙播（MiPlay 音频投送）只能投给小米生态的音箱；苹果设备的 AirPlay 只能被 AirPlay 接收端接收。MiAirPlay 在两者之间架一座桥：

```
 小米手机 / 平板                    MiAirPlay（Linux 宿主）                局域网 AirPlay 设备
┌────────────────┐   MiPlay/WFD   ┌──────────────────────────┐  AirPlay 1/2   ┌──────────────────┐
│  妙播设备列表    │ ─────────────► │  虚拟音箱 ×N（各占一个 IP）│ ─────────────► │ HomePod / AppleTV │
│  「客厅的音箱」  │ ◄───────────── │  mDNS 自动发现 + 协议桥接  │ ◄───────────── │ shairport-sync    │
└────────────────┘   控制状态回传   └──────────────────────────┘  RAOP / AP2    └──────────────────┘
```

启动后它扫描局域网 mDNS，**发现多少 AirPlay 设备就自动创建多少同名虚拟音箱**——手机妙播列表里点「HomePod」，声音真的从 HomePod 出来；AirPlay 设备关机，虚拟音箱自动消失，开机自动回来。

## 特性

- **全自动设备发现**：零配置，不需要指定任何 target。设备上下线自动跟随，偏好（改名 / 协议 / 启停）持久化。
- **AirPlay 1 + 2 双协议栈**：
  - classic RAOP：ALAC 音频，`et=0` 明文与 `et=1` 加密（RSA-OAEP + AES-CBC，AirPort Express 标准密钥）、DACP 播放控制（mDNS 广播 + `/ctrl-int/1/*` 服务端）、封面 / 元数据 / 进度条。
  - 标准 AirPlay 2（`ap2_std` feature）：HAP transient 配对（SRP-6a / Ed25519 / Curve25519 + TLV8）、加密 RTSP、PTP 时钟同步（内置 PTP master）、SETUP / RECORD / ALAC 推流。
- **auto 协议选择**：每台设备默认 `auto`，每次投送实测哪种协议能通；也可在 WebUI 按设备固定 `ap2` / `classic`。
- **多设备组同步**：多台手机同时投不同虚拟音箱时按统一时间线对齐（实测同步误差毫秒级）。
- **WebUI 控制台**：概览 / 设备 / 活动 / 诊断 / 设置，明暗主题持久化。
- **部署傻瓜化**：一条 `docker run`，虚拟音箱 IP 别名自动挂载，无需手工配网。

## 部署

要求：Linux 宿主（已在 iStoreOS / OpenWrt 类 `br-lan` 环境验证）+ Docker。

```sh
docker run -d --name miair \
  --network host --cap-add NET_ADMIN \
  -v /opt/miair-data:/data \
  -p 18082:18082 \
  miair_play-miaird:latest
```

打开 `http://<host>:18082` 即是控制台；手机妙播列表里会出现与发现的 AirPlay 设备同名的虚拟音箱。

说明：

- `--cap-add NET_ADMIN` 用于在宿主网卡自动挂载虚拟音箱 IP 别名（池默认 `192.168.50.250` 起 5 个，可用 `MIAIR_IP_BASE` / `MIAIR_IP_COUNT` 调整）。宿主已手工配好别名时可省略。
- 所有状态（设备偏好、虚拟 IP 分配、身份）持久化在 `/data`，重启不丢。
- 日志级别用 `RUST_LOG` 调整（默认 `miaird=info`）。

### 配置（可选，全部有默认值）

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `MIAIR_IP_BASE` / `MIAIR_IP_COUNT` | `192.168.50.250` / `5` | 虚拟音箱 IP 池 |
| `MIAIR_WEB_PORT` | `18082` | WebUI 端口 |
| `MIAIR_DATA_DIR` | `/data` | 持久化目录 |
| `MIAIR_RAOP_ENCRYPT` | 关 | classic RAOP 音频加密（et=1），接收端要求时开启 |
| `RUST_LOG` | `miaird=info` | 日志级别 |

> 静态实例列表 `MIAIR_INSTANCES` 已移除（2026-11-30）：一切以自动发现为准。

### 构建镜像

```sh
docker build --network host \
  --build-arg CARGO_FEATURES=ap2_std \
  -f miaird/Dockerfile.p1.nobuildkit \
  -t miair_play-miaird:latest .
```

WebUI 前端产物已随仓库分发（`webui/dist`），构建镜像无需 Node；改动前端后在本机 `cd webui && npm run build` 重新提交 dist 即可（`npm run check:dist` 可校验 dist 是否落后于源码）。

## 使用

1. 手机下拉控制中心 → 妙播 / 投送 → 设备列表出现虚拟音箱（名字 = 对应 AirPlay 设备的广播名）。
2. 点选即投，音频从手机 → miaird → 对应 AirPlay 设备。
3. WebUI 设备页可改名、固定协议、临时停用；概览页可见当前播放、会话与输出状态。
4. AirPlay 设备关机后虚拟音箱约 6 分钟从妙播列表消失；重新开机自动回来（同名同 IP，手机侧无感）。

## 项目状态：开发早期，请如实评估

> **本项目处于开发早期，尚未达到"开箱即用"的成熟度。** 它在作者的真实家庭环境（iStoreOS 路由 + 小米手机 / 平板 + AirPlay 接收端）里端到端跑通并被日常使用，但这不代表它在你的环境里也能开箱即用。

**已验证可用**（真机端到端）：

- AirPlay 1（classic RAOP）投送链路：含 et=1 加密、真声输出、元数据 / 封面 / 进度条、DACP 播放控制（暂停 / 恢复）。
- 卡顿 / 丢拍 / 延迟问题的多轮根治：供给缺口（解密层跨帧 PES）、节流死锁、暂停抖动等；稳定播放时 PCM 速率 100%、组同步误差毫秒级。
- 自动发现 + 零配置部署 + WebUI。

**尚未完成 / 已知限制**（完整清单见 [TODO.md](TODO.md)）：

- **AirPlay 2 腿只有协议层证据**：HAP 配对 / SETUP / PTP / ALAC 推流全部打通（shairport-sync 实测解码），但"端到端出声"的客观验证尚未闭环；AP2 腿的 DACP / 进度 / 封面 / 音量四项门禁未真机确认。
- **TV（AppleTV / 电视）类接收端不可用**：实测的第三方接收端（jqssun app、aircast）均非标准实现，会话建立失败；本项目仅承诺标准 AirPlay 音频接收端。
- **多成员组场景未充分测试**：组同步 / 预缓冲只在单成员下做过系统验证。
- **接收端兼容性矩阵窄**：只对 shairport-sync 5.6.3 与个别 Windows 实现做过验证；真实 AirPlay 接收端行为差异（加密要求、端口协商）可能暴露新问题。
- **无 CI、无发布版本、无自动化测试矩阵**：148 个单元测试 + 若干集成测试是唯一的回归防线。
- **文档与代码存在时差**：协议文档基于第三方逆向，随固件变化可能过时。
- 体验类遗留：WebUI 无 URL 路由（刷新回到概览页）、部分诊断页未逐页复核等，见 TODO §1.1。

**欢迎 issue / PR**——尤其是不同接收端、不同手机 / 平板机型、不同路由器环境下的真机反馈。

## 文档

| 文档 | 内容 |
|---|---|
| [`docs/02-airplay-protocol.md`](docs/02-airplay-protocol.md) | AirPlay 1/2 协议逆向（发现、配对、加密、元数据、同步） |
| [`docs/03-miplay-implementations.md`](docs/03-miplay-implementations.md) / [`docs/04-miplay-protocol.md`](docs/04-miplay-protocol.md) | MiPlay 协议与已知实现 |
| [`docs/05-bridge-and-gaps.md`](docs/05-bridge-and-gaps.md) | AirPlay ↔ MiPlay 互操作映射与缺口 |
| [`docs/06-sources.md`](docs/06-sources.md) | 逆向资料来源 |
| [`docs/plan/`](docs/plan/) | 各阶段实施记录（P1–P13） |
| [`TODO.md`](TODO.md) | 当前剩余工作清单（实时维护） |
| [`.handoff/HANDOFF.md`](.handoff/HANDOFF.md) | 面向接手者的架构速览与历史回执 |

## 致谢

协议实现大量参考了开源社区的逆向成果：[shairport-sync](https://github.com/mikebrady/shairport-sync)、[libraop](https://github.com/circular17/libraop)、[airplay2-receiver](https://github.com/OpenAirPlay/airplay2-receiver)、[UxPlay](https://github.com/FDH2/UxPlay)、[Shairport4w](https://github.com/Frank-Friemel/Shairport4w) 等——没有这些先行者，这个项目无从谈起。

## License

[MIT](LICENSE)
