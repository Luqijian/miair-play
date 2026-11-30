# TODO — 剩余工作清单

> 生成于 2026-11-30，基于 P8–P13 全部提交与真机验证结果回顾。
> 项目目标（勿偏离）：**miaird = MiPlay sink + AirPlay source，同时兼容 AirPlay 1（RAOP）与 AirPlay 2（HAP/PTP）**。
> 约束：不改第三方接收端源码来迁就测试环境（用户 m02458）；不重复造轮子，优先开源方案（m04403）。
> 进度细节见 `.handoff/HANDOFF.md`、`docs/plan/phase-p13-record.md`、`docs/plan/phase-p13-live-test-report.md`。

## 0. 已完成（供对照，不再列待办）

| 项 | 提交 |
|---|---|
| 组同步 165s 误差（旧 deadline 复用 + 断连不 leave） | `ffd3ca7` |
| classic RAOP `et=1` 加密（RSA-OAEP + AES-CBC），物理音响真声 | `ce11bc3` |
| 元数据 tick 饿死（Track Info 不随切歌更新） | `1d91af7` |
| 进度条单位 + DACP 远程播放控制服务端 | `3fd62f4` |
| HyperOS3 平板发现（lyra 控制握手 54B 变体） | `854a372` `fa23f6d` |
| 卡顿/电流声：Zeno 死锁、滞后重锚、PCM 队列 300、pace 死区、暂停 debounce | `8f8d740` `9ea2f87` `1494a8d` `8b0f1de` |
| 丢拍根因：TsDecryptor 跨 RTP 帧加密前缀未解密 | `be1b554` |
| watch Err-spin 饿死 + resume 漏同步 paused（FLUSH 风暴） | `39253b6` |
| 起播延迟 6.7s→~4.3s（单成员跳过组门 + 预缓冲 1.5s） | `2eb1a23` |
| 「很难建立连接」：PCM 捕获 ENOSPC 秒死会话 | `c7cef80` |

## 1. WebUI「又不能用了」— 本轮已修复（提交 `0f1cee6`）

三个独立根因，叠加表现为 **页面能打开但设备页空白、目标全离线**：

| # | 根因 | 修复 | 状态 |
|---|---|---|---|
| ① | 服务器 `webui/dist` 停在 2026-11-18 旧版（`dist` 被 `.gitignore`，靠手工 scp 同步，之后所有镜像都打包旧 bundle）；`vite.config.ts` `emptyOutDir:false` 还堆了 14 个陈旧 hash 文件 | 本地重建 → 清陈旧 → 同步服务器 → 重建镜像 | ✅ 已部署 |
| ② | **发现层 0 结果**：lyra 每实例 mDNS 监听、发现浏览 socket、事件监听共 7 个 socket 都绑 `0.0.0.0:5353` + `SO_REUSEPORT`。Linux 对每个入站数据报只投递给组内**一个** socket → 浏览窗口收不到应答（`browse entry` 0 条），且 3 个实例互相抢答对方虚拟 IP 的单播查询 | `miaird/src/lyra/server.rs`：每实例 rx 改绑**自身虚拟 IP:5353**；`miaird/src/discovery/airplay_names.rs`：浏览 socket 改绑**临时端口**（RFC 6762 §6.7 应答回源端口，不再竞争） | ✅ 已部署，`browse entry` 恢复 |
| ③ | 目标在线判定匹配不上：`A 记录 == 应答源` 过严（本机 avahi 反射到虚拟 IP 别名 .251、Windows 从另一网卡 192.168.0.100 应答 → 真实地址 .2/.10 的 A 被丢）；`ap2std://` 前缀没剥，host 变成 `ap2std://192.168.50.<n>` | `airplay_names.rs`：保留全部私网 A 记录为候选 + 池地址让位；`miaird/src/web/mod.rs`：剥 `ap2std://`/`auto://` 前缀 | ✅ 已部署，classic 目标在线；AP2 目标见 §1.1 |

### 1.1 仍需做

- [x] **提交上述 WebUI/发现修复**（`0f1cee6`），并补文档回执：`HANDOFF.md` §4.11 + `phase-p13-record.md` §6.14（2026-11-30 完成，另含 `479232b` 自动发现部署 / `a9a8c23` nowPlaying 残留 / `9e6eb4d` 设置页清理+主题持久化）。
- [ ] **侧边栏高亮疑似不同步**：headless 驱动点击「设备」后页面已切到设备页，但侧边栏高亮仍停在上一项「设置」（见 `.tmp/ui_设备.png`）。可能是真机不会出现的焦点残留，需人工点一遍确认。
- [x] **把 `webui/dist` 纳入构建链路**（commit `ed1d926`）：采用方案 (b)——`webui/dist` 入库随仓库分发（`.gitignore` 移除该规则），新增 `npm run check:dist`（`webui/scripts/check-dist.mjs`，源码比 dist 新则 exit 1，可挂发布前校验）；`vite.config.ts` `emptyOutDir` 恢复 `true`（本沙箱实测可清空，陈旧 hash 自动清理）。服务器构建目录已同步，dist sha256 与本地一致。
- [ ] **发现结果回归验证**：修复③后需用手机 + 平板各投一次，确认 picker 列表正常、无重复条目（放宽 A 记录后「一台音箱裂成多条」的风险由候选去重 + 探测择优兜底，但未做多样设备环境验证）。
- [ ] **WebUI 无 URL 路由**：页面状态只在 `useState`（`webui/src/App.tsx:55`），无法深链接/刷新保持页面，也无法被 headless 截图直接验证。建议加 hash 路由。
- [ ] 未知 `/api/*` 一律回落 `index.html`（`web/mod.rs` `.fallback(get(index))`）：错误路径应返回 404 JSON，否则前端拼错 API 时表现为「静默失效」。
- [ ] 诊断页/活动页逐页人工复核（本轮只确认概览、设置、设备三页渲染）。

## 2. AirPlay 2（ap2std）— 距离「端到端出声」差最后一步

- [ ] **AP2 端到端出声证据**：协议层全通（HAP 配对 / SETUP / eventPort / RECORD / PTP / ALAC）。**2026-11-30 用户指示删除了 iStoreOS 上的全部 shairport 测试接收端**（容器 sp-ap2b/sp-classic/sp-ap2c、镜像 mikebrady/shairport-sync:5.6.3 与 miair-shairport339、`/tmp/ap2audio`、`/tmp/nqptp-shared`、旧 pcap）——因此 AP2 与 classic 在服务器侧都失去了标准接收端，端到端验证载体只剩 Windows Shairport4w（AirPlay 1）。后续若要验证 AP2，需在某个有声卡的设备上重建 shairport-sync 接收端，或接受「协议层证据 + Windows AirPlay1 真声」作为当前验收线。
  - 当时卡点备忘：接收端 `pipe` 后端落盘 PCM 恒 0B（`audio_pipe.c` 的 `play()` 未触发），候选 `general { disable_synchronization = "yes"; }`；miaird raw-socket PTP master 与同机 nqptp 争抢 319/320 端口。
  - Windows 侧没有可用的标准 AP2 接收端（已定案）：UxPlay 是 Legacy Protocol 镜像服务器（只认 RTSP/1.0，走 et=3 FairPlay）；Shairport4w 是 AirPlay 1；SteeBono/airplayreceiver 的 `/pair-setup` 非标准 HAP。
- [ ] **多成员组 + 预缓冲交互未验证**：单成员跳过组 deadline 门、1.5s 预缓冲都只在单成员下测过；两台以上同时投（P13A+P13C）的起播对齐与同步误差需复测（设计目标见 `group.rs` `MAX_LEAD_US`）。
- [ ] AP2 腿的 DACP / 进度 / 封面 / 音量四项门禁（HANDOFF §4 任务 4）只在 classic 腿做过真机确认。
- [x] ~~服务器 `/tmp/miair-p12.env` 的 P13A/P13B target 仍指向已删除的 shairport 接收端~~（2026-11-30 自动发现改造后 `MIAIR_INSTANCES` 已移除，实例列表完全由 mDNS 发现驱动，陈旧 target 不再存在）。
- [ ] （记录）删除接收端后 avahi 缓存与发现宽限窗口（`MISS_GRACE_ROUNDS=45`≈6 分钟）会让已删设备在 dashboard 上仍显示 online=true 一段时间，属预期行为。
- [ ] `ap2_std` feature 仍是可选 feature（默认关），发布构建需确认 `docker-compose.ap2std.yml` 路径与文档一致。

## 3. AirPlay 1（classic RAOP）— 可用，遗留体验项

- [ ] **延迟再压缩**：现 ~4.3s = 管线 2.0s + 接收端 `START_FILL` 2.25s（Shairport4w 常量，按约束不改第三方）。要进 1 秒级只能换接收端或与接收端协商缓冲；属新需求，非缺陷。
- [ ] **DACP 面板按钮点击端到端**：服务端正确（mDNS 广播、按钮 enabled、curl 200、pause 真实生效），但 Shairport4w 用 Winsock `getaddrinfo` 解析 `<id>.local`，本机 Windows 不走 Bonjour → 连不上。属 Windows 环境限制；可用 hosts 条目验证（需管理员权限），或换支持 Bonjour 的接收端。
- [ ] **跳曲/快进命令**：`dacp.rs` 的 `nextitem/previtem/beginff/beginrew` 目前只记日志不动作（MiPlay sink 无反向控制源的能力，诚实边界）。若要支持需设计向手机回传控制的通道。
- [ ] `mArt base64 解码失败: Invalid symbol 10, offset 76`（封面偶发）：MIUI 封面字段含非法字符，需做容错解码（忽略空白/换行）。
- [ ] `astm` 时长被 `min(duration_ms, 65535)` 截断：>65.5s 的歌曲时长显示不准（DMAP `astm` 规范为 32 位，当前按 2 字节写）。

## 4. TV 腿 — 已结案（记录结论，不再投入）

- SHIELD `io.github.jqssun.airplay` v0.0.36：AirPlay 1 伪装 `AppleTV3,2`，标准 ANNOUNCE → 501，仅私有 `et=3` FairPlay v3 可用。
- 「<test-tv>」= HAOS aircast（MITV.local 192.168.50.<n>:47000）：ANNOUNCE 200 但 SETUP 恒 400（含 session-URL 变体）。
- 两者都非标，为它们改发送端属偏离目标。要重开需用户拿到**标准 RAOP/AirPlay2 接收端**接电视（如 shairport-sync / owntone 的电视盒子）。

## 5. 代码与仓库卫生

- [x] **仓库根目录 30 个误入 git 的调试产物**：`.tmp_*.png`、`.tmp_*.xml`、`dbg.xml`（`git ls-files | grep -E "^(\.tmp_|dbg\.xml)"`），应 `git rm --cached` 并补 `.gitignore`。
- [x] `.workbuddy/`、`.zcode/` 已加 `.gitignore`（commit `24a0972`）。
- [ ] `vendor/castfabric` gitlink 一直 dirty（子模块内部 docs/plans 有本地修改；不影响构建与 vendor 校验，暂保留现状）。
- [x] `docs/plan/ptp_master_test.py` 已入库（PTP master 测试脚本，留存复用）。
- [x] `docs/plan/__pycache__/`：`.gitignore` 既有 `__pycache__/` 与 `*.pyc` 规则，已覆盖。
- [x] **`.handoff/HANDOFF.md` §3/§4 已重写**（§3 改为当前状态汇总 + 遗留/阻塞指向 TODO §7；§4 任务规划指向 TODO，§4.1–§4.11 回执保留）：仍写着「P13 真机验收未通过」「P12 容器已重启尚未重新投送验证」等 11-28 的状态，与 §4.1–§4.10 的回执自相矛盾。需整体重写 §3（当前进度）与 §4（任务规划）。
- [x] `docs/02-airplay-protocol.md` TLV8 tag 表核实已为 `6 State、7 Error`（:419，P12 期间已修正，无需再改）。
- [x] `README.md` 已重写（一条命令部署 + 能力清单，commit `479232b`）。
- [x] `docker-compose.ap2std.yml` 已删除（仅 8 行 build 片段且指向未使用的 BuildKit Dockerfile，实际部署统一为 README 一条命令）。
- [ ] `git push origin main`（HANDOFF 收尾项，尚未执行）。

## 6. 稳定性 / 运维（真机反复踩到的坑，值得产品化）

- [ ] **Shairport4w waveOut 句柄过期**：显示器休眠后默认设备消失，接收端解码正常但零输出。这是接收端缺陷，但 miaird 可加**接收端活性探测**（周期性 RTSP 探测 + 日志提示「接收端无输出，请重启」）。
- [ ] `/tmp` tmpfs 被 PCM 捕获吃满已根治（`prune_old_captures`），但抓包 pcap 等手工产物仍会堆积；考虑把 `MIAIR_DATA_DIR` 默认指向非 tmpfs 或加磁盘水位告警。
- [ ] WebUI 指标口径：`speakers[].online = sessions>0 && outputs_alive>0` 是入站口径，与 `airplayTargets[].online`（发现口径）含义不同，页面上未解释，易误读为「假健康」。建议分列「手机已连接」与「接收端可达」。
- [ ] 长会话（>30 分钟）回归：`39253b6` 之前的 FLUSH 风暴/Err-spin 都是长会话才暴露；修复后最长连续验证约 25 分钟，建议做一次 1 小时 soak。
- [ ] 手机 <phone-serial> 曾进入 sideload 状态不可用；多设备并发（手机 + 平板同时投不同实例）未系统测试。

## 7. 建议的处理顺序

1. 提交 §1 的三个文件 + 补文档（防止成果丢失）。
2. §5 仓库卫生 + 重写 HANDOFF §3/§4 + README（接手成本）。
3. §1.1 dist 构建链路（防止 WebUI 再次陈旧）。
4. §2 AP2 端到端出声（项目目标的最后一块硬证据）。
5. §2 多成员组复测、§6 soak。
6. §3 体验项按需。
