---
title: P9 控制语义与校准记录
status: gate-passed-partial
updated: 2026-11-19
confidence-rules: A=源码/官方直接证实；B=真机/多源证实；C=单源或推断；D=未知
---

# P9 校准记录（calibration）

规划文档 §P9 要求把三处"代码 vs 报告"冲突用实测定案。本文档随 P9 真机门禁逐步填充。

## 1. progress 单位（S2-01 / G-06）

| 项 | 内容 | 置信度 |
| --- | --- | --- |
| classic 通道 | `cliraop.c:273` `PROGRESS <elapsed_ms> <dur_ms>`——**毫秒**，桥侧现状正确 | A |
| AP2 通道（spec 口径） | openairplay spec audio/metadata：`SET_PARAMETER progress: start/curr/end` 用 **接收端 RTP 时基**（90kHz；对音频流即采样钟） | B |
| AP2 通道（代码现状） | `audio.rs send_progress` 直接送毫秒；且 ANNOUNCE SDP 未携带 rtptime 基准 | A |
| 结论 | 两者单位不一致是**既存事实**。是否改、怎么改取决于接收端实测：多数第三方接收端按"秒×1000"宽容解析，真实 Apple 设备按 RTP 时基。**P9 待办**：用 PC 接收端（shairport339 或 UxPlay）A/B 实测后定案；若实测失败，改为按本流 RTP ts（44.1kHz 采样钟）换算发送 | D（待测） |

## 2. 音量曲线（S2-02）

| 项 | 内容 | 置信度 |
| --- | --- | --- |
| 代码现状 | `volume_to_db = 20·log10(v/100)`：100%→0dB、50%→-6.02dB、10%→-20dB、0→-144dB（静音位） | A |
| 报告 05 口径 | Apple 常见为 -30dB…0dB 的感知曲线（shairport-sync 使用 `-30*(1-v)` 类） | B |
| 差异影响 | 50% 时 -6dB 只比全量小一半振幅，听感差异小；-30 曲线衰减更快 | C |
| 结论 | **保留 20·log10**（与 Python 0.2.0 行为一致、真机听感已接受）；待 PC 接收端 A/B（同曲同音量对比响度）后再决定是否加 `MIAIR_VOLUME_CURVE` 开关。不在本轮改曲线，避免无据行为变更 | D（待测） |

## 3. 媒体分帧 u16 vs 24-bit（S2-03）

| 项 | 内容 | 置信度 |
| --- | --- | --- |
| 真机实测 | 多轮真机（<test-phone>/MIUI 12 → S12/LX06）均为 `$`+channel+u16BE；CastFabric 的 24-bit 口径从未在真机出现 | B |
| 本次改动 | `MediaFrameBuffer` 首帧双格式探测：u16 优先；若只有 `$`+24bitBE 能对上下一帧头则切换并锁定，日志 `媒体分帧检测为 24-bit 长度格式` | A（代码） |
| 验收 | 正常投送不受影响（u16 路径回归通过）；24-bit 日志行出现即证明对端是报告口径 | 待真机 |

## 4. 控制语义落地（S1-03/S1-04）

| 命令 | 改动前 | 改动后（P9） | 机制 |
| --- | --- | --- | --- |
| Pause 0x0004 | 只回 ACK，音频继续 ≤480ms | 输出暂停：AP2=接收端立即静音（volume 0 → -144dB）+清积压+停送帧；classic=停送 PCM（管道保持，播完 ~0.25s 缓冲即静音） | 每实例 `OutputCtl`（watch，epoch 防同值去重） |
| Resume 0x0006 | 无效果 | AP2=重发原音量+继续送帧（现有滞后快进逻辑重锚时间戳，不破音）；classic=继续送 | 同上 |
| Close 0x0002 | 只标记 phase，靠 TCP 断开兜底 | 输出任务收到 stop 后立即收尾退出（补零尾帧+TEARDOWN/杀 raop_play） | 同上 |
| SetVolume 0x000c | 进程级全局 AtomicI32（多实例互相覆盖） | 每实例 `OutputCtl`，组播时各音箱音量独立 | S1-04 |
| classic 音量（S1-05 D2b） | raop_play 固定 `-v 80` | 维持不支持；WebUI Devices 页 classic 模式显示提示"音量请在接收端调节"（P11 原生 RAOP 发送端再补） | A |

## 5. 其他

- S2-05（部分）：ACK 版本可配 `MIAIR_SOURCE_VERSION`（默认仍 `2.1.5091615`）。
- S2-04：Open 前置告警不拒绝——P8 已做，本轮核对无回退。
- S2-06：needLrc 默认 0——P8 已做，本轮核对无回退。

## 6. 真机门禁记录（2026-11-19 01:43–01:57，<test-phone> MIUI12 → SHIELD .253 classic）

| 项 | 操作 | 服务器日志 | 接收端证据 | 结论 |
| --- | --- | --- | --- | --- |
| Pause-at-setup | 投送建立时 MIUI 在首帧前发 Pause（之后不发 Resume） | `MiPlay Pause（媒体未开始，忽略）`；首个 PCM 140ms 后推送 | capture wav 192KB/s 持续 | 门控生效，手机在播音箱有声 ✅ |
| Pause | 媒体卡暂停键 (672,738) | `MiPlay Pause → 输出暂停` + `classic RAOP 暂停（停送 PCM，会话保持）` | SHIELD dumpsys：piid 4015 `started→paused`（01:56:43） | ✅ |
| 长暂停恢复（>12s） | 暂停 26879ms 后按播放键 | `classic RAOP 恢复（暂停 26879ms）` + `已重建会话（长暂停后恢复）` + `首个 PCM 块已推送` | SHIELD：旧 piid 4015 stopped/releasing（01:57:05）→ **新 piid 4023 started**（01:57:11）；wav 577KB/3s | 长暂停重建 raop_play 会话修复生效 ✅ |
| 发现 | 暂停 >~12s 接收端拆 RAOP 会话（旧逻辑恢复后无声） | 同上 | dumpsys started→paused→stopped+releasing | 记为 SHIELD/AirCast 类接收端行为，桥侧自适应 |
| SetVolume | 未测（classic 不支持音量、AP2 无真机接收端） | — | — | 留待 P12 AP2 接收端实测 |
| Close | 未单独测（投送结束=手机断开 3 TCP，走既有收尾） | — | — | P10 后补测 |

> 手机状态判读：`dumpsys media_session` state 值与实际不符，以服务器 wav 增长 + SHIELD `dumpsys audio` player 生命周期为准。

## 7. P11 原生 RAOP 补测（2026-11-19 21:55–21:58，<test-phone> → shairtest/shairport 3.3.8）

P11 以原生 Rust RAOP 发送端（`MIAIR_CLASSIC_NATIVE=1`，无 `raop_play` 子进程）复测，策略与上表（子进程路径的"长暂停重建会话"）不同：暂停期间改为**静音保活**，恢复时 FLUSH，彻底不做 teardown/reconnect。详细阶段记录见 `docs/plan/phase-p11-record.md`。

| 项 | 服务器日志 / 证据 | 结论 |
| --- | --- | --- |
| 长暂停恢复策略 | `classic RAOP 恢复（原生，暂停 18247ms）`；无 453/Unauthorized/重建/失败；PCM 尾部 6274 非静音采样 | **静音保活通过**，取代子进程重建方案 ✅ |
| 暂停保活 | 静音帧持续写入（PCM 5508972→6918380），`classic RAOP 暂停（原生：停送帧，会话保持）` | ✅ |
| SetVolume（P11 补测） | `MiPlay SetVolume: 44%` + `classic 原生音量已同步: 44% (-7.1 dB)` | 20·log10 曲线生效 ✅ |
| SetPosition | 每秒 `SetPosition ... 解析ms=...`（85987→104986ms 连续） | 推送正常；classic `progress: 0/cur/dur` 单位=ms 已证，AP2 时基仍 D-待测 |
| 封面/元数据 | `mArt(14801)`→`封面已转码 WebP→JPEG (363×363, 10KB→22KB)`→`封面已获取 (22KB)` | ✅ |

> 关键教训：`ANNOUNCE 453` 竞争无法靠 teardown+退避重试解决（5 次/15 次/shutdown/静默均失败）；静音保活从根上消除竞争。播放器状态以真实 PCM 内容（非静音采样计数）判定，而非仅看文件大小。
