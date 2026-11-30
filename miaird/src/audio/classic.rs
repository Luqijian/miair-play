//! classic AirPlay 1 / RAOP 输出（`raop_play` 子进程管理）。
//!
//! P10 结构重构：内容自原 `audio.rs` 原样搬移，行为不变。

use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch};

use super::{OutputCtrl, Resampler};

/// classic AirPlay 1 / RAOP 输出：48k PCM 重采样到 44.1k 后喂给 `raop_play` 子进程。
///
/// 目标字符串形如 `classic://192.168.50.2:5000`（由 `media.rs` 去前缀后传入）。
/// `raop_play` 从旧 Python 镜像搬来（只依赖 libstdc++/libc），参数与 `raop_sink.py` 一致。
pub async fn run_classic_output(
    target: &str,
    mut pcm_rx: mpsc::Receiver<Vec<u8>>,
    encrypt: bool,
    dacp_id: Option<String>,
    mut ctl: watch::Receiver<OutputCtrl>,
    prebuffer: bool,
) -> Result<(), String> {
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(5000)),
        None => (target.to_string(), 5000),
    };

    // P11：原生 Rust RAOP 发送端（`MIAIR_CLASSIC_NATIVE=1`）。保留上面的
    // `raop_play` 子进程路径作为一版 fallback（D2a 金丝雀策略）。
    if std::env::var("MIAIR_CLASSIC_NATIVE").as_deref() == Ok("1") {
        return run_native_classic(&host, port, pcm_rx, dacp_id, ctl, prebuffer).await;
    }
    // `-a`（ALAC）是 AirPlay 标准编码，真机兼容性最好。实测（2026-11-17）：
    // shairport-sync 3.3.8 下 ALAC 与 L16 均精确还原（440Hz 探测比值 =1.0000，
    // 音乐互相关 0.78）；shairport 4.x 接收端对 L16 直接 fatal（could not
    // initialise the codec context）、对 ALAC 解码失真——勿用 4.x 做验证接收端。
    // `-e`：音频载荷 RSA/AES 加密（标准 RAOP 加密，libraop 内置 AirTunes 公钥）。
    // 真实 AirPlay 1 设备可能只接受加密流；探测到 401/403/456 时自动启用。
    let env_encrypt = std::env::var("MIAIR_RAOP_ENCRYPT").as_deref() == Ok("1");
    let encrypt = encrypt || env_encrypt;
    let mut args: Vec<String> = vec!["-a".into()];
    if encrypt {
        // `-u` 与 `-e` 成对：添加 Apple-Challenge 头
        args.push("-e".into());
        args.push("-u".into());
    }
    // 控制文件：桥侧 500ms 轮询媒体信息/封面，写入 DAAP/ART/PROGRESS 命令行
    // （temp+rename 原子替换，cliraop 读取后删除；被接收端拒绝的行由 cliraop
    // 保留重试，设备就绪前元数据不丢）。pid+port 保证并发实例不串文件。
    let cmdfile = std::env::temp_dir().join(format!("miair_raop_cmd_{}_{}", std::process::id(), port));
    args.extend([
        "-p".into(), port.to_string(),
        "-v".into(), "80".into(),
        "-m".into(), "0,1,2".into(),
        "-C".into(), cmdfile.to_string_lossy().into_owned(),
        "-t".into(), "0".into(),
        host.clone(),
        "-".into(),
    ]);
    log::info!(
        "classic RAOP 启动: raop_play {} → {host}:{port}",
        args.join(" ")
    );
    // P9 真机发现：暂停超过 ~12s 后接收端（AirCast/shairport）会主动拆掉 RAOP
    // 会话（dumpsys audio: started→paused→stopped+release），此时恢复只能收到静音。
    // 恢复时若暂停超过阈值则重启 raop_play 重建会话（重新 RTSP/UDP，~0.3s）。
    const PAUSE_RESTART_THRESHOLD: Duration = Duration::from_secs(6);

    async fn spawn_raop(args: &[String]) -> Result<(tokio::process::Child, tokio::process::ChildStdin), String> {
        let mut child = tokio::process::Command::new("raop_play")
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动 raop_play 失败: {e}"))?;
        let stdin = child.stdin.take().ok_or("raop_play stdin 不可用")?;
        Ok((child, stdin))
    }

    let (mut child, mut stdin) = spawn_raop(&args).await?;
    // P13 修复：raop_play 子进程路径同样需要真实输出存活信号。
    // 此前 guard 只加在 run_native_classic，导致 MIAIR_CLASSIC_NATIVE 未启用时
    // classic 腿真在推流却 outputAlive=0、health.ok=false 的假阴性。
    // Guard 覆盖正常 break / return Err 路径，长暂停重建子进程不影响其生命周期。
    let _output_guard = crate::web::OutputGuard::new();
    let mut resampler = Resampler::new();
    let mut first = true;
    let mut sent_bytes: u64 = 0;

    // stderr 并发读取（spawn 后立即启动）：①管道缓冲（64KB）填满会阻塞 raop_play
    // 本体——长会话（~18 分钟）即死锁，必须边产边读；②「每秒 played」是 INFO 噪声，
    // 会耗光转发行数额度，单独计数只转发其余行（含 DAAP/ART 验收日志）。
    let stderr_task = tokio::spawn({
        let stderr = child.stderr.take();
        async move {
            let Some(mut err) = stderr else { return };
            use tokio::io::AsyncBufReadExt;
            let mut lines = tokio::io::BufReader::new(&mut err).lines();
            let (mut forwarded, mut periodic, mut dropped) = (0usize, 0usize, 0usize);
            while let Ok(Some(line)) = lines.next_line().await {
                if line.contains(" ms after start), played ") {
                    periodic += 1;
                    continue;
                }
                if line.trim().is_empty() {
                    continue;
                }
                if forwarded < 200 {
                    log::info!("raop_play: {line}");
                } else {
                    dropped += 1;
                }
                forwarded += 1;
            }
            log::info!(
                "raop_play stderr 汇总: {forwarded} 行转发 / {periodic} 行周期进度 / {dropped} 行超限"
            );
        }
    });

    // ---- 元数据驱动（classic 通道）----
    // 手机对音频设备结构性不发位置（每秒 SetPosition 只发给带屏设备），进度按
    // 最后一次锚点 + 墙钟外推；DAAP/ART 仅在变化时写，PROGRESS 每秒重发一次
    // （raopcl_set_progress_ms 以 elapsed 重锚接收端 started_ts）。
    use base64::Engine as _;
    let b64 = |data: &[u8]| base64::engine::general_purpose::STANDARD.encode(data);
    let write_cmd = |cmdfile: &std::path::Path, body: &str| -> bool {
        let tmp = cmdfile.with_extension("tmp");
        std::fs::write(&tmp, body)
            .and_then(|_| std::fs::rename(&tmp, cmdfile))
            .map_err(|e| {
                log::warn!("classic 控制文件写入失败: {e}");
            })
            .is_ok()
    };
    let mut last_daap: Option<(String, String, String, u64)> = None;
    let mut last_art: u64 = 0;
    let mut last_progress: Option<Instant> = None;

    log::info!("classic RAOP 输出已启动 → {host}:{port}");
    // 元数据 tick 必须用循环外的 interval：select! 里每次迭代重建的 sleep 在
    // biased+音频持续就绪时会被无限饿死（实测控制文件一次都没写出来）。
    // interval 的 deadline 跨迭代累计，音频一有空隙 tick 即就绪。
    let mut meta_tick = tokio::time::interval(Duration::from_millis(500));
    meta_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // P9/S1-03：暂停=停送 PCM（管道保持，raop_play 播完缓冲即静音）；恢复=继续送。
    let mut paused = false;
    let mut paused_at: Option<Instant> = None;
    loop {
        tokio::select! {
            biased;
            _ = ctl.changed() => {
                let state = ctl.borrow().clone();
                if state.stop {
                    log::info!("classic 输出收到 Close：收尾退出");
                    break;
                }
                if state.paused != paused {
                    paused = state.paused;
                    if paused {
                        paused_at = Some(Instant::now());
                        log::info!("classic RAOP 暂停（停送 PCM，会话保持）");
                    } else {
                        let gap = paused_at.take().map(|t| t.elapsed()).unwrap_or_default();
                        log::info!("classic RAOP 恢复（暂停 {}ms）", gap.as_millis());
                        if gap >= PAUSE_RESTART_THRESHOLD {
                            // 接收端大概率已拆会话：重启 raop_play 重建 RAOP 流。
                            let _ = stderr_task.abort();
                            child.start_kill().ok();
                            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                            match spawn_raop(&args).await {
                                Ok((c, s)) => {
                                    child = c;
                                    stdin = s;
                                    first = true;
                                    log::info!("classic RAOP 已重建会话（长暂停后恢复）");
                                }
                                Err(e) => {
                                    log::warn!("classic RAOP 重启失败: {e}");
                                    break;
                                }
                            }
                        }
                    }
                }
                // classic/raop_play 固定 -v 80，暂不支持手机音量同步（S1-05 D2b）。
            }
            // 元数据 tick 必须排在 pcm_rx 之前：select! 是 `biased`（按声明顺序
            // 轮询并取第一个就绪分支），而 PCM 每 ~8ms 就到一块、`pcm_rx` 几乎
            // 每轮都就绪。把 tick 放在 pcm_rx 之后会让它被无限饿死——真机表现为
            // 建连瞬间发过一两条 DAAP/ART/PROGRESS，之后切歌、进度、封面全部
            // 停在首曲（2026-11-29 实测：CSeq=4~8 后 6 分钟零元数据）。
            _ = meta_tick.tick() => {
                let Some(info) = crate::web::media_info() else { continue };
                if !info.is_meaningful() {
                    continue;
                }
                let mut body = String::new();
                let dur_ms = info.duration_secs * 1000;
                let key = (info.title.clone(), info.artist.clone(), info.album.clone(), dur_ms);
                if last_daap.as_ref() != Some(&key) {
                    body.push_str(&format!(
                        "DAAP {} {} {} {}\n",
                        dur_ms,
                        b64(info.title.as_bytes()),
                        b64(info.artist.as_bytes()),
                        b64(info.album.as_bytes())
                    ));
                    last_daap = Some(key);
                }
                if let Some(art) = crate::artwork::snapshot() {
                    if art.version != last_art && !art.bytes.is_empty() {
                        body.push_str(&format!("ART {} {}\n", art.mime, b64(&art.bytes)));
                        last_art = art.version;
                    }
                }
                if last_progress.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(true) {
                    last_progress = Some(Instant::now());
                    let pos_ms = info.position_secs as u128 * 1000
                        + info.updated.map(|t| t.elapsed().as_millis()).unwrap_or(0);
                    body.push_str(&format!("PROGRESS {pos_ms} {dur_ms}\n"));
                }
                if !body.is_empty() && !write_cmd(&cmdfile, &body) {
                    // 写失败整批重发
                    last_daap = None;
                    last_art = 0;
                    last_progress = None;
                }
            }
            chunk = pcm_rx.recv() => {
                let Some(chunk) = chunk else { break };
                if paused {
                    // P13 真机教训（2026-11-28）：暂停期间丢弃 PCM 会让 raop_play
                    // 因 ~10s 无数据自行退出（stderr EOF），恢复后写 stdin 必然
                    // BrokenPipe。改为写等长静音保活：接收端听到的就是静音，
                    // 会话与编码器状态都保持，恢复时无缝接续真实 PCM。
                    let silence = vec![0u8; chunk.len()];
                    if let Err(e) = stdin.write_all(&silence).await {
                        log::warn!("raop_play 静音保活写入失败（子进程可能已退出）: {e}");
                        break;
                    }
                    continue;
                }
                let pcm = resampler.feed(&chunk);
                if pcm.is_empty() {
                    continue;
                }
                if let Err(e) = stdin.write_all(&pcm).await {
                    log::warn!("raop_play 写入失败（子进程可能已退出）: {e}");
                    break;
                }
                sent_bytes += pcm.len() as u64;
                crate::web::note_output_activity();
                if first {
                    first = false;
                    log::info!("classic RAOP 首个 PCM 块已推送 ({}B @44.1k)", pcm.len());
                }
            }
        }
    }
    drop(stdin);
    let _ = std::fs::remove_file(&cmdfile);
    match tokio::time::timeout(Duration::from_secs(8), child.wait()).await {
        Ok(Ok(status)) => log::warn!(
            "classic RAOP 退出: code={:?}，本次播放 {} 字节",
            status.code(),
            sent_bytes
        ),
        Ok(Err(e)) => log::warn!("classic RAOP 等待失败: {e}"),
        Err(_) => log::warn!("classic RAOP 未在 8s 内退出（kill_on_drop 处理）"),
    }
    // 等待 stderr 读取器收尾（子进程退出即 EOF，通常瞬间完成）
    let _ = tokio::time::timeout(Duration::from_secs(2), stderr_task).await;
    Ok(())
}


// ---------------------------------------------------------------------------
// P11：原生 Rust classic RAOP 发送端（MIAIR_CLASSIC_NATIVE=1）
// ---------------------------------------------------------------------------

/// 352 帧 × 2ch × 16bit = 1408 字节 PCM（对应 1412 字节未压缩 ALAC 帧）。
const NATIVE_FRAME_BYTES: usize = 1408;
/// 暂停保活间隔：暂停期间持续发静音帧，保持 RAOP 会话活跃。
/// 目的：shairport 等接收端是单会话独占，一旦停流会释放会话，
/// 恢复时新 ANNOUNCE 会被 453 拒绝；用静音保活避免 teardown/reconnect 竞争。
const NATIVE_PAUSE_KEEPALIVE: Duration = Duration::from_millis(100);
/// 每组静音帧大小：100ms × 44100 samples/s × 2ch × 2B ≈ 17640B，
/// 取 14 个完整 ALAC 帧（1408B/帧）。
const NATIVE_SILENCE_BYTES: usize = NATIVE_FRAME_BYTES * 14;

async fn native_connect(host: &str, port: u16, dacp_id: Option<String>) -> Result<super::raop::RaopSender, String> {
    let opts = super::raop::RaopOptions {
        host: host.to_string(),
        port,
        local_ip: None,
        dacp_id,
        active_remote: None,
    };
    super::raop::RaopSender::connect(opts)
        .await
        .map_err(|e| format!("原生 RAOP 连接 {host}:{port} 失败: {e}"))
}

async fn run_native_classic(
    host: &str,
    port: u16,
    mut pcm_rx: mpsc::Receiver<Vec<u8>>,
    dacp_id: Option<String>,
    mut ctl: watch::Receiver<OutputCtrl>,
    prebuffer: bool,
) -> Result<(), String> {
    let mut sender = native_connect(host, port, dacp_id).await?;
    log::info!("classic RAOP 原生发送端已连接 → {host}:{port}（无 raop_play 子进程）");
    // P13 修复：与手机控制通道解耦的真实输出健康信号（Guard 覆盖所有退出路径）。
    let _output_guard = crate::web::OutputGuard::new();

    // 启动预缓冲：先囤最多 1.5s 输入音频再开始节流发送。仅单成员会话启用
    //（多成员组是首帧对齐开环同步，单独给 classic 成员加启动延迟会破坏组内
    // 对齐，故 `media.rs` 只在组内成员数 <=1 时传 true）。
    // 真机教训（2026-11-29）：平板 TS 平均速率≈实时、按 WiFi 突发到达，
    // 不预缓冲时任何 >0.5s 的供给停顿都会直接变成接收端静音（真机「卡顿」）。
    // 注意：`media.rs` 的组 deadline 门在首块 PCM 之前不供水，所以填充必须
    // 等「第一块到达」才开始（见主循环 chunk 分支），会话启动时就填只会
    // 填到 0ms（真机实测）。
    // 期间不轮询 ctl：Stop 最多延迟 ~3s 响应，可接受。
    // 1.5s（而非曾经的 4s）：4s 是「丢拍」根因（TsDecryptor 跨 RTP 帧不
    // 解密加密前缀 → 实际供给只有 ~93%）时期的权宜之计；根因修复
    // （be1b554）后供给恒 100%（真机 120s 速率 100.00%），1.5s 足以吸收
    // WiFi 突发。起播延迟 = 预缓冲 + 接收端 START_FILL（≈2.25s，第三方
    // 接收端常量不可改），压缩预缓冲是「起播延迟大」的最大杠杆。
    let prebuffer_target = 288_000; // 1.5s @48k 立体声 s16（192000B/s × 1.5）
    let mut prebuffer_queue: std::collections::VecDeque<Vec<u8>> = Default::default();
    let mut prebuffering = prebuffer;

    let mut resampler = Resampler::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut paused = false;
    let mut paused_at: Option<Instant> = None;
    // 暂停确认窗（`PAUSE_DEBOUNCE`）：平板 UI 会在 <500ms 内连发 Pause/Resume
    // （真机 450ms 内 6 Pause + 9 Resume，净静音 355ms，听感即「卡一下」）。
    // Pause 先登记不落地；窗内收到 Resume 则整个吞掉。
    let mut pending_pause: Option<Instant> = None;
    // 控制腿死活标志：watch sender 被 drop（控制腿结束、媒体腿继续）后
    // `ctl.changed()` 会永远立刻返回 Err——不处理的话 biased select! 会被
    // ctl 分支无限抢占，音频消费饿死（真机 75,601 块被泵丢弃 + 接收端 37 万
    // 条 FLUSH 风暴，即「丢拍」根因之一）。
    let mut ctl_open = true;
    let mut first = true;
    let mut sent_frames: u64 = 0;
    let mut applied_volume = ctl.borrow().volume;

    let mut last_meta: Option<(String, String, String, u64)> = None;
    let mut last_art: u64 = 0;
    let mut last_progress: Option<Instant> = None;

    let mut meta_tick = tokio::time::interval(Duration::from_millis(500));
    meta_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pause_tick = tokio::time::interval(NATIVE_PAUSE_KEEPALIVE);
    pause_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            biased;
            r = ctl.changed(), if ctl_open => {
                if r.is_err() {
                    // 控制腿已结束（sender dropped）：媒体腿继续放完，之后
                    // 不再轮询 ctl（否则 biased select! 被 Err 分支无限抢占，
                    // 音频消费饿死——真机 75,601 块被泵丢弃 + 接收端 37 万条
                    // FLUSH 风暴的根因之一）。
                    ctl_open = false;
                    log::info!("输出控制腿已关闭，媒体腿继续（忽略后续输出控制）");
                    continue;
                }
                let state = ctl.borrow().clone();
                if state.stop {
                    log::info!("classic 原生输出收到 Close：收尾退出");
                    break;
                }
                if let Some(vol) = state.volume {
                    if Some(vol) != applied_volume {
                        let db = super::volume_to_db(vol);
                        if let Err(e) = sender.set_volume(db).await {
                            log::warn!("原生 RAOP 音量下发失败: {e}");
                        } else {
                            log::info!("classic 原生音量已同步: {vol}% ({db:.1} dB)");
                            applied_volume = Some(vol);
                        }
                    }
                }
                if let Some(t0) = pending_pause {
                    // 确认窗开着：Resume → 整个吞掉（无静音缺口）；窗内重复
                    // Pause 忽略（已在窗内）；窗过则兜底落地（chunk 侧也可能
                    // 停住，ctl 分支只在这一刻能收到 changed）。
                    if !state.paused {
                        pending_pause = None;
                        log::info!(
                            "暂停抖动已吞掉（确认窗 {}ms 内收到 Resume，无静音缺口）",
                            super::PAUSE_DEBOUNCE.as_millis()
                        );
                    } else if t0.elapsed() >= super::PAUSE_DEBOUNCE {
                        pending_pause = None;
                        paused = true;
                        paused_at = Some(Instant::now());
                        log::info!("classic RAOP 暂停（原生：停送帧，会话保持；确认窗已过）");
                    }
                } else if state.paused != paused {
                    if state.paused {
                        // Pause 不立即落地：进确认窗（见 PAUSE_DEBOUNCE 注释）。
                        pending_pause = Some(Instant::now());
                    } else {
                        // 关键：同步本地 paused。漏掉它会让之后任何 ctl 事件
                        //（含 sender 关闭后的每次 select 轮询，若未加 ctl_open
                        // 门）都重入 resume 分支 → 无限 FLUSH 风暴（真机接收端
                        // 374,514 条 FLUSH、每 ~2.5ms 一条）。
                        paused = false;
                        let gap = paused_at.take().map(|t| t.elapsed()).unwrap_or_default();
                        log::info!("classic RAOP 恢复（原生，暂停 {}ms）", gap.as_millis());
                        // 会话全程由静音保活托住，无需 teardown/reconnect。
                        // FLUSH 丢掉接收端缓冲里的静音帧，让真实音频立即续上。
                        pending.clear();
                        if let Err(e) = sender.flush().await {
                            log::warn!("原生 RAOP 恢复 FLUSH 失败: {e}");
                        }
                        last_meta = None;
                        last_art = 0;
                        last_progress = None;
                        applied_volume = None;
                    }
                }
            }
            _ = pause_tick.tick() => {
                if paused {
                    // 静音保活：暂停期间发静音帧维持会话，接收端听感即"暂停"。
                    let silence = vec![0u8; NATIVE_SILENCE_BYTES];
                    if let Err(e) = sender.write_frames(&silence).await {
                        log::warn!("原生 RAOP 暂停保活发送失败: {e}");
                    }
                } else if let Some(t0) = pending_pause {
                    // 确认窗已过仍无 Resume → 真暂停，落地。
                    if t0.elapsed() >= super::PAUSE_DEBOUNCE {
                        pending_pause = None;
                        paused = true;
                        paused_at = Some(Instant::now());
                        log::info!("classic RAOP 暂停（原生：停送帧，会话保持；确认窗已过）");
                    }
                }
            }
            // 元数据 tick 必须排在 chunk 分支之前：select! 是 `biased`（按声明
            // 顺序轮询并取第一个就绪分支），PCM 每 ~8ms 一块会让 `chunk` 几乎
            // 每轮都就绪，排在它后面的 tick 被无限饿死。真机表现（2026-11-29）：
            // 建连瞬间发过 DAAP/ART/PROGRESS（CSeq=4~8），之后切歌、进度、封面
            // 全部停在首曲，接收端面板 Track Info 不再更新。
            _ = meta_tick.tick() => {
                let Some(info) = crate::web::media_info() else { continue };
                if !info.is_meaningful() {
                    continue;
                }
                let dur_ms = info.duration_secs * 1000;
                let key = (info.title.clone(), info.artist.clone(), info.album.clone(), dur_ms);
                if last_meta.as_ref() != Some(&key) {
                    if let Err(e) = sender
                        .set_metadata(&info.title, &info.artist, &info.album, dur_ms)
                        .await
                    {
                        log::warn!("原生 RAOP 元数据下发失败: {e}");
                    } else {
                        log::info!(
                            "原生 RAOP 元数据已更新: {} / {} / {}（{} ms）",
                            info.title,
                            info.artist,
                            info.album,
                            dur_ms
                        );
                        last_meta = Some(key);
                    }
                }
                if let Some(art) = crate::artwork::snapshot() {
                    if art.version != last_art && !art.bytes.is_empty() {
                        if let Err(e) = sender.set_artwork(&art.bytes).await {
                            log::warn!("原生 RAOP 封面上传失败: {e}");
                        } else {
                            last_art = art.version;
                        }
                    }
                }
                if last_progress.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(true) {
                    last_progress = Some(Instant::now());
                    let pos_ms = info.position_secs as u128 * 1000
                        + info.updated.map(|t| t.elapsed().as_millis()).unwrap_or(0);
                    if let Err(e) = sender.set_progress(0, pos_ms as u64, dur_ms).await {
                        log::warn!("原生 RAOP 进度下发失败: {e}");
                    }
                }
            }
            chunk = async {
                // 先消费启动预缓冲（见上方说明），空了再等上游 PCM。
                if let Some(chunk) = prebuffer_queue.pop_front() {
                    return Some(chunk);
                }
                pcm_rx.recv().await
            } => {
                let Some(chunk) = chunk else { break };
                if prebuffering {
                    // 首块到达才开始预缓冲：media.rs 的组 deadline 门在首块前
                    // 不供水，启动即填只会填到 0ms。上限 1.5s（供给慢就带
                    // 已有存量直接开送，不做无限等待）。
                    prebuffering = false;
                    let mut buffered = chunk.len();
                    prebuffer_queue.push_back(chunk);
                    let fill_deadline = Instant::now() + Duration::from_millis(3000);
                    while buffered < prebuffer_target && Instant::now() < fill_deadline {
                        match tokio::time::timeout(Duration::from_millis(400), pcm_rx.recv()).await
                        {
                            Ok(Some(c)) => {
                                buffered += c.len();
                                prebuffer_queue.push_back(c);
                            }
                            Ok(None) => break, // 上游已关闭
                            Err(_) => continue,
                        }
                    }
                    log::info!(
                        "classic RAOP 预缓冲 {}ms 后开始送流（目标 {}ms）",
                        buffered * 1000 / (48_000 * 4),
                        prebuffer_target * 1000 / (48_000 * 4)
                    );
                    continue;
                }
                if paused {
                    continue;
                }
                pending.extend_from_slice(&resampler.feed(&chunk));
                while pending.len() >= NATIVE_FRAME_BYTES {
                    let frame: Vec<u8> = pending.drain(..NATIVE_FRAME_BYTES).collect();
                    if let Err(e) = sender.write_frames(&frame).await {
                        log::warn!("原生 RAOP 写帧失败: {e}");
                        return Err(format!("原生 RAOP 写帧失败: {e}"));
                    }
                    crate::web::note_output_activity();
                    sent_frames += 1;
                    if first {
                        first = false;
                        log::info!("classic RAOP 原生首个 PCM 帧已推送（{} 帧累计）", sent_frames);
                    }
                }
            }
        }
    }

    if let Err(e) = sender.teardown().await {
        log::warn!("原生 RAOP TEARDOWN 失败: {e}");
    }
    log::info!("classic RAOP 原生输出结束，共推送 {sent_frames} 帧");
    Ok(())
}
