# P11 阶段记录：原生 Rust classic RAOP 发送端

- 阶段：P11（D2=A，原生 Rust RAOP 发送端替换 `raop_play` 子进程）
- 状态：**完成并通过真机门禁**
- 记录时间：2026-11-19
- 基线：`f6501c6`（P10 收尾）

## 1. 交付内容

| 文件 | 规模 | 说明 |
| --- | --- | --- |
| `miaird/src/audio/raop.rs` | 1754 行 / 16 单测 | 原生 RAOP 发送端：RTSP 客户端、SDP、未压缩 ALAC CPE 帧、20B sync、32B timing、SET_PARAMETER（音量/进度/DMAP 元数据/封面）、FLUSH、TEARDOWN |
| `miaird/tests/raop_proto.rs` | 457 行 / 2 集成测试 | mock 接收端回声测试（含真实 socket 时序） |
| `miaird/src/audio/classic.rs` | +`run_native_classic` | `MIAIR_CLASSIC_NATIVE=1` 开关；复用 Resampler/volume_to_db；500ms 元数据/进度/封面 tick；暂停静音保活 |
| `miaird/src/audio/mod.rs` | +1 行 | `pub mod raop;` + `volume_to_db` 改 `pub(crate)` |
| `scripts/raop_proto.py` | ~250 行 | 验证原型（RTSP/socket/ALAC/sync/timing），非运行依赖 |
| `scripts/shairport339-setup.sh` | 修订 | 补 `mkdir -p /run/dbus /run/avahi-daemon`；必须 LF 行尾 |

## 2. 公开 API

```
RaopOptions { host, port, local_ip, dacp_id, active_remote }
RaopSender::connect / set_volume<D: Into<f64>> / set_progress / set_metadata
         / set_artwork / write_frames / flush / close(&mut self) / teardown(mut self)
alac_uncompressed_frame(&[i16]) -> Vec<u8>   // 1412B，MSB-first
build_sync_packet / build_timing_reply
```

- 未压缩 ALAC 首字节实为 `0x20`（此前任务书 `0x60` 是 RTP PT，属误记）。
- DMAP `mikd` 按规范写 4 字节长度 `1` + 1 字节 `0x02`（避免标签错位）。
- 明文会话（无 RSA/AES）：shairport 3.3.8/3.3.9 与 AirCast(libraop) 都验证可收；`set_volume` 用泛型以兼容 classic.rs 的 f64。
- 无 OpenSSL 依赖：Rust 原语自实现，替换掉了 `raop_play` 子进程的 `libcrypto.so.3` 运行约束。

## 3. 关键技术事实（逆向 + 实测，A/B 级）

1. RTSP 每请求必须带 `User-Agent`，否则 shairport-sync `dacp.c:418` 对 NULL `strstr` 段错误。
2. `server_port` 只在 `Transport` 响应头值内，不是独立响应头。
3. 20B sync 布局（shairport `rtp.c:300-360`）：`>BBHIIII` = `0x80,0xD4,7,(rtp_ts-11025),NTP秒,NTP小数,rtp_ts`。此前顺序错误导致 `la=1157565905` 被拒、只放一个静音帧。
4. 32B timing 应答须同时填 `receive(16:24)`/`transmit(24:32)` 为当前 NTP，并循环清空队列。
5. ALAC 未压缩 CPE 帧离线校验（`.tmp_alac/check.c`）：`create_alac(16,2)` → 先设 `setinfo_*` → 再 `allocate_buffers` → `decode_frame` 得 704 样本、peak=11999。
6. shairport 单会话独占：停流后旧会话仍占 `playing` 状态 → 新 `ANNOUNCE` 全被 453 拒绝。

## 4. 长暂停恢复：失败方案与最终方案

长暂停（>6s）恢复是该阶段最大难点。以下重连方案全部实测失败并弃用（详见提交 `da90b92`→`8b86857`）：

| 方案 | 结果 |
| --- | --- |
| `close()` 只发 TEARDOWN 后重连 | 新 `ANNOUNCE` 453 |
| close + 退避重试 5 次（~3s） | 5 次全 453 |
| close + 15 次×1s（~15s） | 全 453；shairport 日志 Connection 15→29 均 "another connection is already playing" |
| close + `tcp.shutdown()` | 仍 453 |
| 静默 12s + 低频 3 次重试 | 未验证即弃（重试建连本身阻止状态释放） |

根因：shairport 以连接为单位判定 playing，重试建连反而阻止其释放；靠等待/重试无法可靠解决。

**最终方案（提交 `23f655d`，静音保活）**：暂停期间持续发静音帧（`NATIVE_PAUSE_KEEPALIVE=100ms`、`NATIVE_SILENCE_BYTES=1408×14`）维持会话活跃，恢复时 `flush()` 丢弃接收端缓冲的静音帧后继续真实音频，**彻底不做 teardown/reconnect**，从根上消除 453 竞争。暂停分支位于 `run_native_classic` 的 `select!`，初始化用循环外 `interval`（避免 biased + 音频持续就绪饿死 tick，同 P9 元数据 tick 教训）。

## 5. 真机门禁（2026-11-19 21:55–21:58，<test-phone> MIUI12 → shairtest/shairport 3.3.8）

投送路径：手机选 P11Test@.252 → `classic://192.168.50.<n>:5000`（原生，无 `raop_play` 子进程）。

| 项 | 证据 | 结论 |
| --- | --- | --- |
| 会话建立 | `MiPlay OpenDevice`→`WFD RTSP 握手完成，会话 READY`→`classic RAOP 原生发送端已连接（无 raop_play 子进程）`→`首帧已发送 seq=1 ts=0 → 192.168.50.<n>:6003`；PCM 744300→1896044 | ✅ |
| Pause-at-setup | `MiPlay Pause（媒体未开始，忽略）`；首帧正常推送 | 门控生效 ✅ |
| Pause | `MiPlay Pause → 输出暂停` + `classic RAOP 暂停（原生：停送帧，会话保持）`；静音帧持续写入（PCM 5508972→6918380），无保活失败/453 | ✅ |
| 长暂停恢复（18247ms） | `MiPlay Resume → 输出恢复` + `classic RAOP 恢复（原生，暂停 18247ms）`；**无 453/Unauthorized/重建/失败**；PCM 续增至 8910700；尾部 20000B 内 6274 个非静音采样 | ✅ 静音保活方案通过 |
| SetVolume | 手机音量键 → `MiPlay SetVolume: 44%` + `classic 原生音量已同步: 44% (-7.1 dB)` | ✅ |
| SetPosition | 每秒 `SetPosition ... 解析ms=...`（85987→104986ms 连续） | 推送正常（进度单位 D-待测见 calibration） ✅ |
| 封面/元数据 | `SetMediaInfo 字段: [..., mCoverUrl(0), ..., mArt(14801), ...]`→`封面已转码 WebP→JPEG (363×363, 10KB→22KB)`→`封面已获取 (22KB)` | ✅ |

## 6. 验收结论

P11 全部门禁通过：原生 Rust RAOP 发送端在无 `raop_play`、无 OpenSSL 依赖下完成 classic 音频投放，暂停/长暂停恢复/音量/进度/封面/元数据全链路 verified。长暂停恢复由静音保活方案根治（弃用所有 teardown/reconnect 变体）。

## 7. 回滚与遗留

- 回滚：`MIAIR_CLASSIC_NATIVE` 不设置即回到 `raop_play` 子进程路径（保留一版 fallback，按规划）。
- 遗留：`close()` 方法（提交 `8b86857`，含 `tcp.shutdown()`）虽不再用于暂停恢复路径，仍保留供显式 Close/TEARDOWN 使用，无害。
- 诊断物 `.tmp_alac/`（离线 ALAC 校验器）未纳入 git（工作区未跟踪），仅作验证锚点；`vendor/castfabric` 与 `webui/pnpm-lock.yaml` 的未跟踪/修改与 P11 无关。
- 部署：`docker rm -f miair-p11 && docker run ... miair-play:0.3.0` 必须 rm+run（`docker restart` 不换镜像，已踩）；解包用 `/mnt/vault/p11` 避开 root overlay ENOSPC。
