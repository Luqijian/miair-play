//! MiPlay TCP 8899 控制接收器（移植自 `src/miair_play/miplay/receiver.py` 控制路径）。
//!
//! P2：legacy challenge/auth + Safety + deviceInfo + 心跳，使设备常驻手机面板。
//! P3：OPEN 时启动 WFD（三条 TCP 回连 + RTSP/媒体），首个媒体帧经
//! `media_started()` 回传 NOTIFY，手机才会把「连接中」变为已连接/播放中。

use std::sync::Arc;
use std::time::{Duration, Instant};

use rand::Rng;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::control::LegacyReceiverSession;
use super::protocol::{Command, CommandFrameBuffer};
use super::wfd::{run_wfd, WfdConfig};
use crate::identity::SpeakerIdentity;

pub struct MiplayTcpReceiver {
    listener: Arc<TcpListener>,
    identity: Arc<SpeakerIdentity>,
    port: u16,
    ap2_target: Option<String>,
}

impl MiplayTcpReceiver {
    pub async fn start(
        identity: Arc<SpeakerIdentity>,
        port: u16,
        ap2_target: Option<String>,
    ) -> std::io::Result<Self> {
        let listener = Arc::new(TcpListener::bind((identity.address.as_str(), port)).await?);
        log::info!("MiPlay TCP 控制接收器已启动: {}:{}", identity.address, port);
        Ok(Self { listener, identity, port, ap2_target })
    }

    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let listener = self.listener.clone();
        let identity = self.identity.clone();
        let port = self.port;
        let ap2_target = self.ap2_target.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let identity = identity.clone();
                        let ap2_target = ap2_target.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_control(stream, identity, port, ap2_target).await {
                                log::debug!("MiPlay 控制连接结束 {peer}: {e}");
                            }
                        });
                    }
                    Err(e) => {
                        log::warn!("MiPlay TCP accept 失败: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        })
    }

    pub async fn stop(self) {
        drop(self.listener);
    }
}

async fn write_to<W: AsyncWrite + Unpin>(writer: &mut W, writes: Vec<Vec<u8>>) -> std::io::Result<()> {
    for w in writes {
        writer.write_all(&w).await?;
    }
    writer.flush().await
}

enum LoopEvent {
    Data(std::io::Result<usize>),
    MediaStarted,
}

async fn handle_control(
    stream: TcpStream,
    identity: Arc<SpeakerIdentity>,
    port: u16,
    ap2_target: Option<String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let local = (identity.address.clone(), port);
    let peer_endpoint = (peer.ip().to_string(), peer.port());
    let challenge = rand::thread_rng()
        .gen_range(100_000_000_000_000u64..1_000_000_000_000_000u64)
        .to_string()
        .into_bytes();
    let mut session = LegacyReceiverSession::new(
        challenge,
        0,
        Some(local),
        Some(peer_endpoint),
        identity.device_id(),
        // deviceType 语义（电视端实测 2026-11-17）：手机按它决定 SetMediaInfo
        // 是否附带 mArt 封面位图与 mLrc 歌词——2=带屏设备（电视，实测收到位图
        // 封面），4=纯音箱（永收空）。env 可配，默认 2 以启用封面。
        std::env::var("MIAIR_DEVICE_TYPE")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "2".into())
            .into(),
        "Android TV".into(),
    )?;

    let (mut rd, mut wr) = tokio::io::split(stream);
    write_to(&mut wr, session.start()?).await?;
    log::info!("MiPlay TCP 控制连接建立: {peer} (challenge 已发)");

    let (media_tx, mut media_rx) = mpsc::unbounded_channel::<()>();
    let mut wfd: Option<tokio::task::JoinHandle<()>> = None;
    let mut decoder = CommandFrameBuffer::default();
    let mut buf = vec![0u8; 16 * 1024];
    let deadline = Instant::now() + Duration::from_secs(15);

    let outcome: Result<(), Box<dyn std::error::Error + Send + Sync>> = {
        let wfd_slot = &mut wfd;
        async {
            loop {
                let event = if !session.authenticated {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("handshake timeout".into());
                    }
                    match tokio::time::timeout(remaining, async {
                        tokio::select! {
                            r = rd.read(&mut buf) => LoopEvent::Data(r),
                            _ = media_rx.recv() => LoopEvent::MediaStarted,
                        }
                    })
                    .await
                    {
                        Ok(event) => event,
                        Err(_) => return Err("handshake timeout".into()),
                    }
                } else {
                    tokio::select! {
                        r = rd.read(&mut buf) => LoopEvent::Data(r),
                        _ = media_rx.recv() => LoopEvent::MediaStarted,
                    }
                };

                match event {
                    LoopEvent::MediaStarted => {
                        let writes = session.media_started();
                        if !writes.is_empty() {
                            write_to(&mut wr, writes).await?;
                            log::info!("MiPlay 媒体开始：已回传播放状态 NOTIFY");
                        }
                    }
                    LoopEvent::Data(Ok(0)) => break,
                    LoopEvent::Data(Ok(n)) => {
                        let frames = decoder.feed(&buf[..n])?;
                        for frame in frames {
                            let frame_result = session.process(&frame);
                            if frame.command != Command::Heartbeat as u16
                                && frame.command != Command::GetMediaInfo as u16
                            {
                                log::debug!(
                                    "MiPlay 控制帧 cmd=0x{:04x} seq={} payload={}B",
                                    frame.command,
                                    frame.sequence,
                                    frame.payload.len()
                                );
                            }
                            if !frame_result.writes.is_empty() {
                                write_to(&mut wr, frame_result.writes).await?;
                            }
                            if !frame_result.accepted {
                                log::warn!(
                                    "MiPlay 控制帧被拒绝: cmd=0x{:04x} reason={}",
                                    frame.command,
                                    frame_result.reason
                                );
                                return Err(frame_result.reason.into());
                            }
                            if let Some(req) = frame_result.open_request {
                                // 带虚拟 IP 前缀：多实例同一容器时用于区分是哪台音箱被投送。
                                log::info!(
                                    "[{}] MiPlay OpenDevice: wfd://{}:{} mirrorMode={}",
                                    identity.address,
                                    req.host,
                                    req.port,
                                    req.mirror_mode
                                );
                                crate::web::set_session(true);
                                crate::web::emit(
                                    "info",
                                    "新投送会话已建立",
                                    &format!(
                                        "{} ← 手机 {}，WFD 端口 {}",
                                        identity.display_name,
                                        peer.ip(),
                                        req.port
                                    ),
                                );
                                if let Some(old) = wfd_slot.take() {
                                    old.abort();
                                }
                                let keys = session
                                    .mirror_key
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone();
                                let local_ip = identity.address.parse()?;
                                let cfg = WfdConfig {
                                    source_host: req.host,
                                    source_port: req.port,
                                    local_bind: local_ip,
                                    auth_key: keys.auth_key,
                                    stream_key: keys.stream_key,
                                    stream_iv: keys.stream_iv_ascii,
                                    ffmpeg: std::env::var("MIAIR_FFMPEG")
                                        .unwrap_or_else(|_| "ffmpeg".into()),
                                    ts_probe: std::env::var("MIAIR_TS_PROBE").as_deref() == Ok("1"),
                                    ap2_target: ap2_target.clone(),
                                    speaker_name: identity.display_name.clone(),
                                };
                                let tx = media_tx.clone();
                                *wfd_slot = Some(tokio::spawn(async move {
                                    if let Err(e) = run_wfd(cfg, tx).await {
                                        log::warn!("MiPlay WFD 会话结束: {e}");
                                    }
                                }));
                            }
                        }
                    }
                    LoopEvent::Data(Err(e)) => return Err(e.into()),
                }
            }
            Ok(())
        }
        .await
    };

    if let Some(handle) = wfd.take() {
        handle.abort();
    }
    crate::web::set_session(false);
    outcome
}
