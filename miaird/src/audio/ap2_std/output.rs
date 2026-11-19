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

    let mut resampler = Resampler::new();
    let mut pending = Vec::<u8>::new();
    let mut paused = false;
    let mut applied_volume: Option<u32> = None;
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

    loop {
        tokio::select! {
            biased;
            _ = ctl.changed() => {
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
                if state.paused != paused {
                    paused = state.paused;
                    if paused {
                        log::info!("标准 AP2 暂停（FLUSH 保留流）");
                        if let Err(e) = session.pause().await {
                            log::warn!("标准 AP2 FLUSH 失败: {e}");
                        }
                    } else {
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
                    let silence = vec![0i16; AP2_FRAME_PCM_BYTES / 2];
                    let frame = crate::audio::raop::alac_uncompressed_frame(&silence);
                    if let Err(e) = session.push_alac(&frame).await {
                        log::warn!("标准 AP2 暂停保活发送失败: {e}");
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
