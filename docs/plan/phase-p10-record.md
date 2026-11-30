# P10 阶段记录：结构重构（行为不变）

> 阶段：P10（规划 §P8 阶段计划中的结构重构阶段）
> 完成时间：2026-11-19
> 结论：**通过**（行为对等门禁：单设备 classic 暂停/恢复、长暂停重建会话）

## 1. 范围与约束

- 只做结构重构，**不改协议行为**；红线（MultiPort/bind 虚拟 IP、3 条 NOTIFY、mediaInfoEx 补发、私有兼容常量）不动。
- 子代理分工互斥：`p10-audio`（audio 模块拆分）、`p10-web`（web 模块拆分 + instance supervisor 化）。
- 提交：`88dd34a`（audio）、`760f628`（web/instance）、`41564de`（控制日志带对端地址）。

## 2. 变更前后指标

| 项 | P9 结束 | P10 结束 |
| --- | --- | --- |
| `audio.rs` | 1372 行单文件 | `audio/mod.rs` 401 + `audio/classic.rs` 252 + `audio/ap2.rs` 759 |
| `web.rs` | 967 行单文件 | `web/mod.rs` 683 + `web/state.rs` 222 + `web/events.rs` 181 |
| `instance.rs` | 314 行（Manager 直管停止） | 373 行（`InstanceCtx` + `TaskRegistry`，`ctx.cancel()` 幂等整树 abort） |
| `main.rs` | 266 行 | 266 行（未改） |
| unsafe 行 | 10（全在 `lyra/kcp.rs`） | 10（未新增） |
| 测试 | 9 套 | 9 套 / 92 passed（lib 44、identity 9、lyra_protocol 12、miplay_media 5、miplay_protocol 8、miplay_rtsp 4、python_parity 10、main 0、doc 0） |
| 依赖 | — | 无新增（未引 tokio-util，沿用 AbortHandle） |

## 3. 部署要点

- **`tar -xf` 只增不删**：从单文件拆成目录后，服务器上残留旧 `src/audio.rs`/`src/web.rs` 会触发 `E0761: file for module found at both`。部署脚本必须先 `rm -f` 被替换/移除的旧文件。
- 服务器 rust 1.83 与本地 1.100 仍有差异，构建必须在服务器验证。

## 4. 行为对等门禁（真机 · <test-phone> → SHIELD/AirCast classic）

单设备投送 `.253`（`classic://192.168.50.<n>:35489`），会话建立：`sessions=1`、`classic RAOP 首个 PCM 块已推送 (3528B @44.1k)`。

| 操作 | 期望日志 | 实测 |
| --- | --- | --- |
| 暂停 | `MiPlay Pause → 输出暂停` + `classic RAOP 暂停（停送 PCM，会话保持）` | ✅ 12:26:39.340 两条同时出现（重复 Pause 幂等，仅一次 classic 日志） |
| 恢复（暂停 14s > 6s 阈值） | `classic RAOP 恢复（暂停 14000ms）` + `classic RAOP 已重建会话（长暂停后恢复）` + 新 PCM | ✅ 12:26:53.340/.341/.361 |
| 切回本机（Close） | WFD 收尾 + 解密统计 + PCM 捕获收尾 | ✅ 12:27:15 `pes_completed: 4449`、捕获 9080832B |

**组播行为说明**（重要，非缺陷）：群组投送时手机只对**主成员**下发 Pause/Resume，副成员收不到控制命令，因此副成员 classic 不会暂停。P8 阶段观察到的"暂停只有 control 日志、没有 classic 日志"即由此导致（当时主成员是卡死的真电视 MITV）。**控制语义门禁应以单设备投送为准。**

## 5. 已知遗留（不阻塞 P10）

1. 切回本机后 `sessions` 仍为 1 一段时间：手机保持 TCP 8899 控制连接（P8 加的空闲超时 15 分钟兜底）。
2. `MiPlay AP2 输出任务收尾超时`（8s）：classic 实例收尾路径仍在等 AP2 输出任务句柄，属既有行为，待 P11 统一输出层时清理。
3. 真电视 MITV（`.50:47000`）RTSP 状态行乱码 → `raop_play` 卡在 RTSP 失败并阻塞 stdin 写入，导致该目标暂停/恢复无日志（环境问题，非回归）。
