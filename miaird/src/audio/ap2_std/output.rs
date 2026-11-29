//! P12 运行时对接：把标准 AP2 编排层接到音频输出管线（OutputCtrl + 48k PCM）。
//!
//! 入口 `run_native_ap2_std` 由 `audio/mod.rs::run_auto_output` 在
//! `MIAIR_AP2_STD_NATIVE=1` 时调用。与 classic 原生分支同构：
//!   - 48k PCM → Resampler → 44.1k → 未压缩 ALAC 帧（1412B）
//!   - `OrchestratedSession::push_alac` 发 AEAD RTP
//!   - 音量/暂停/恢复/停止走 watch::Receiver<OutputCtrl>
//!   - 暂停期间静音保活（沿用 classic 教训：避免接收端会话释放竞争）

use super::orchestrator::{EstablishOptions, OrchestratedSession, SessionIdentity};
use crate::audio::{OutputCtrl, Resampler};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

const AP2_FRAME_PCM_BYTES: usize = 1408; // 352 帧 × 2ch × 16bit（44.1k）

/// 从 target 解析 host:port（默认 7000）。
fn split_ap2_target(target: &str) -> (String, u16) {
    match target.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(7000)),
        None => (target.to_string(), 7000),
    }
}

/// 判定一条错误是否为「传输层致命错误」（TCP 已断/对端关闭/超时）。
///
/// `transport.rs` 当前把所有错误都包成 `String`，协议层错误（如 `返回 4xx`）
/// 与传输层错误混在一起。这里按 transport.rs 实际产生的错误文案识别致命类，
/// 使 meta_tick 在连接死亡时能立即退场，而不是每 500ms 刷一条 warn 永不退出
/// （P13 真机复测：初始现场累计 9005 条 Broken pipe）。
fn is_fatal_transport_error(err: &str) -> bool {
    const FATAL: &[&str] = &[
        "发送失败",              // transport.rs:72  write_all → Broken pipe / reset
        "发送超时",              // transport.rs:71
        "读取帧长度前缀失败",    // transport.rs:83  read_exact → early eof
        "读取帧长度前缀超时",    // transport.rs:82
        "读取密文失败",          // transport.rs:92
        "密文超时",              // transport.rs:91
        "TCP 连接失败",          // transport.rs:43 / orchestrator step1
        "TCP 连接超时",          // transport.rs:42 / orchestrator step1
        "Broken pipe",
        "early eof",
        "Connection reset",
        "connection reset",
    ];
    FATAL.iter().any(|marker| err.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::is_fatal_transport_error as fatal;

    #[test]
    fn detects_transport_death() {
        assert!(fatal("SET_PARAMETER rtsp://x 发送失败: Broken pipe (os error 32)"));
        assert!(fatal("进度下发失败: SET_PARAMETER rtsp://x 发送失败: Connection reset by peer"));
        assert!(fatal("读取帧长度前缀失败: early eof"));
        assert!(fatal("GET /info 发送超时"));
        assert!(fatal("[step1] TCP 连接失败: refused"));
    }

    #[test]
    fn keeps_protocol_errors_non_fatal() {
        assert!(!fatal("SET_PARAMETER metadata 返回 400"));
        assert!(!fatal("当前阶段 Flushed 不可推流"));
        assert!(!fatal("封面为空"));
    }
}

/// 标准 AP2 audio-only 原生输出主循环。
pub async fn run_native_ap2_std(
    target: &str,
    device_name: &str,
    mut pcm_rx: mpsc::Receiver<Vec<u8>>,
    mut ctl: watch::Receiver<OutputCtrl>,
) -> Result<(), String> {
    let (host, port) = split_ap2_target(target);
    let identity = SessionIdentity {
        device_id: "AABBCCDDEEFF".into(),
        model: "AirPlay2Sender".into(),
        name: device_name.to_string(),
        mac_address: "AA:BB:CC:DD:EE:FF".into(),
        source_version: "400.328.2".into(),
        session_uuid: uuid_v4_like(),
        group_uuid: uuid_v4_like(),
        eiv: [0u8; 16],
    };
    // S0 校准：默认 PTP（shairport 5.6.3 拒绝 Ntp）；legacy 设备可用环境变量回退。
    let timing = std::env::var("MIAIR_AP2_TIMING")
        .unwrap_or_else(|_| "PTP".into());
    let options = EstablishOptions {
        pin: b"3939",
        timing_protocol: &timing,
    };
    let mut session = OrchestratedSession::establish_with(&host, port, &identity, options)
        .await
        .map_err(|e| format!("标准 AP2 会话建立失败: {e}"))?;
    log::info!(
        "标准 AP2 原生发送端已连接 → {host}:{port}（PTP, type96 ALAC, 无私有兼容路径）"
    );
    // P13 修复：输出任务真实存活信号（与手机控制通道 sessions 解耦）。
    // Guard 在任意退出路径 Drop 时自动降级，避免"输出死了 UI 还显示健康"。
    let _output_guard = crate::web::OutputGuard::new();

    let mut resampler = Resampler::new();
    let mut pending = Vec::<u8>::new();
    let mut paused = false;
    // 暂停确认窗（`crate::audio::PAUSE_DEBOUNCE`）：平板 UI 会在 <500ms 内连发
    // Pause/Resume（真机 450ms 内 6 Pause + 9 Resume，净静音 355ms，听感即
    // 「卡一下」）。Pause 先登记不落地；窗内收到 Resume 则整个吞掉。
    let mut pending_pause: Option<Instant> = None;
    // 控制腿死活标志：watch sender 被 drop（控制腿结束、媒体腿继续）后
    // `ctl.changed()` 永远立刻返回 Err——biased select! 会被 ctl 分支无限
    // 抢占、音频消费饿死（classic 真机 75,601 块被泵丢弃的同型 bug）。
    let mut ctl_open = true;
    let mut applied_volume: Option<u32> = None;
    // P13 修复：手机在整段投送中通常不发 SetVolume，接收端保持 shairport 默认
    // -24 AirPlay dB（换算输出≈-54.89dB，几乎静音）。建连即下发满音量作为基线，
    // 后续真收到 state.volume 再覆盖，避免"帧到了却听不见"。
    if let Err(e) = session.set_volume(100).await {
        log::warn!("标准 AP2 初始音量基线下发失败: {e}");
    } else {
        applied_volume = Some(100);
        log::info!("标准 AP2 初始音量基线已下发: 100%");
    }
    let mut sent_frames: u64 = 0;
    let mut first = true;

    let mut pause_tick = tokio::time::interval(Duration::from_millis(100));
    pause_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // 元数据/封面/进度：与 classic 原生分支同构（AP2 与 AP1 共用 SET_PARAMETER 通道）。
    let mut last_meta: Option<(String, String, String, u64)> = None;
    let mut last_art: u64 = 0;
    let mut last_progress: Option<Instant> = None;
    let mut meta_tick = tokio::time::interval(Duration::from_millis(500));
    meta_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    'main: loop {
        tokio::select! {
            biased;
            r = ctl.changed(), if ctl_open => {
                if r.is_err() {
                    ctl_open = false;
                    log::info!("输出控制腿已关闭，媒体腿继续（忽略后续输出控制）");
                    continue;
                }
                let state = ctl.borrow().clone();
                if state.stop {
                    log::info!("标准 AP2 输出收到 Close：TEARDOWN 收尾");
                    break;
                }
                if let Some(vol) = state.volume {
                    if Some(vol) != applied_volume {
                        if let Err(e) = session.set_volume(vol).await {
                            log::warn!("标准 AP2 音量下发失败: {e}");
                        } else {
                            log::info!("标准 AP2 音量已同步: {vol}%");
                            applied_volume = Some(vol);
                        }
                    }
                }
                if let Some(t0) = pending_pause {
                    // 确认窗开着：Resume → 整个吞掉；窗过则兜底落地。
                    if !state.paused {
                        pending_pause = None;
                        log::info!(
                            "暂停抖动已吞掉（确认窗 {}ms 内收到 Resume，无静音缺口）",
                            crate::audio::PAUSE_DEBOUNCE.as_millis()
                        );
                    } else if t0.elapsed() >= crate::audio::PAUSE_DEBOUNCE {
                        pending_pause = None;
                        paused = true;
                        log::info!("标准 AP2 暂停（FLUSH 保留流；确认窗已过）");
                        if let Err(e) = session.pause().await {
                            log::warn!("标准 AP2 FLUSH 失败: {e}");
                        }
                    }
                } else if state.paused != paused {
                    if state.paused {
                        // Pause 不立即落地：进确认窗（见 PAUSE_DEBOUNCE 注释）。
                        pending_pause = Some(Instant::now());
                    } else {
                        // 同步本地 paused（漏掉会无限重入 resume → FLUSH 风暴）。
                        paused = false;
                        log::info!("标准 AP2 恢复");
                        if let Err(e) = session.resume() {
                            log::warn!("标准 AP2 恢复失败: {e}");
                        }
                        pending.clear();
                    }
                }
            }
            _ = pause_tick.tick() => {
                if paused {
                    // 静音保活：暂停期间发静音 ALAC 帧维持会话（classic 教训）。
                    // P12 真机实测：FLUSH 后接收端 phase=Flushed，push_alac 被拒属预期
                    // （shairport AP2 在 Flushed 阶段本就丢弃音频包），保活意义由 PTP
                    // 时钟与 RECORD 会话维持，因此这里不再发帧，避免每 100ms 一条 warn。
                    continue;
                }
                if let Some(t0) = pending_pause {
                    // 确认窗已过仍无 Resume → 真暂停，落地。
                    if t0.elapsed() >= crate::audio::PAUSE_DEBOUNCE {
                        pending_pause = None;
                        paused = true;
                        log::info!("标准 AP2 暂停（FLUSH 保留流；确认窗已过）");
                        if let Err(e) = session.pause().await {
                            log::warn!("标准 AP2 FLUSH 失败: {e}");
                        }
                    }
                }
            }
            _ = meta_tick.tick() => {
                let Some(info) = crate::web::media_info() else { continue };
                if !info.is_meaningful() {
                    continue;
                }
                let dur_ms = info.duration_secs * 1000;
                let key = (info.title.clone(), info.artist.clone(), info.album.clone(), dur_ms);
                if last_meta.as_ref() != Some(&key) {
                    if let Err(e) = session
                        .set_metadata(&info.title, &info.artist, &info.album, dur_ms)
                        .await
                    {
                        if is_fatal_transport_error(&e) {
                            log::warn!("标准 AP2 元数据下发连接已断，结束输出任务: {e}");
                            break 'main;
                        }
                        log::warn!("标准 AP2 元数据下发失败: {e}");
                    } else {
                        log::info!(
                            "标准 AP2 元数据已下发: {} / {} / {}",
                            info.title, info.artist, info.album
                        );
                        last_meta = Some(key);
                    }
                }
                if let Some(art) = crate::artwork::snapshot() {
                    if art.version != last_art && !art.bytes.is_empty() {
                        if let Err(e) = session.set_artwork(&art.bytes).await {
                            if is_fatal_transport_error(&e) {
                                log::warn!("标准 AP2 封面上传连接已断，结束输出任务: {e}");
                                break 'main;
                            }
                            log::warn!("标准 AP2 封面上传失败: {e}");
                        } else {
                            log::info!("标准 AP2 封面已上传 ({}B)", art.bytes.len());
                            last_art = art.version;
                        }
                    }
                }
                if last_progress.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(true) {
                    last_progress = Some(Instant::now());
                    let pos_ms = info.position_secs as u128 * 1000
                        + info.updated.map(|t| t.elapsed().as_millis()).unwrap_or(0);
                    if let Err(e) = session.set_progress(0, pos_ms as u64, dur_ms).await {
                        if is_fatal_transport_error(&e) {
                            log::warn!("标准 AP2 进度下发连接已断，结束输出任务: {e}");
                            break 'main;
                        }
                        log::warn!("标准 AP2 进度下发失败: {e}");
                    }
                }
            }
            chunk = pcm_rx.recv() => {
                let Some(chunk) = chunk else { break };
                if paused { continue; }
                pending.extend_from_slice(&resampler.feed(&chunk));
                while pending.len() >= AP2_FRAME_PCM_BYTES {
                    let pcm: Vec<u8> = pending.drain(..AP2_FRAME_PCM_BYTES).collect();
                    let samples: Vec<i16> = pcm
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    let frame = crate::audio::raop::alac_uncompressed_frame(&samples);
                    if let Err(e) = session.push_alac(&frame).await {
                        log::warn!("标准 AP2 推流失败: {e}");
                        return Err(format!("标准 AP2 推流失败: {e}"));
                    }
                    crate::web::note_output_activity();
                    sent_frames += 1;
                    if first {
                        first = false;
                        log::info!("标准 AP2 首个 ALAC 帧已推送（seq 起, {sent_frames} 帧）");
                    }
                }
            }
        }
    }

    session.teardown().await?;
    log::info!("标准 AP2 输出已收尾（共 {sent_frames} 帧）");
    Ok(())
}

/// 生成一个 UUIDv4-like 字符串（无需真随机语义，仅作会话标识）。
fn uuid_v4_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!(
        "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
        (nanos as u32).wrapping_mul(2654435761),
        (nanos >> 32) as u16 & 0xffff,
        (nanos >> 16) as u16 & 0x0fff,
        (nanos >> 8) as u16 & 0x0fff,
        nanos & 0xffff_ffff_ffff,
    )
}
