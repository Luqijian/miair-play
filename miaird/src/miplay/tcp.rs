//! MiPlay TCP 8899 控制接收器（移植自 `src/miair_play/miplay/receiver.py` 控制路径）。
//!
//! P2：legacy challenge/auth + Safety + deviceInfo + 心跳，使设备常驻手机面板。
//! P3：OPEN 时启动 WFD（三条 TCP 回连 + RTSP/媒体），首个媒体帧经
//! `media_started()` 回传 NOTIFY，手机才会把「连接中」变为已连接/播放中。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::Rng;
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};

use super::control::LegacyReceiverSession;
use super::protocol::{Command, CommandFrameBuffer};
use super::wfd::{run_wfd, WfdConfig};
use crate::identity::SpeakerIdentity;

/// 每实例并发控制会话上限（S1-06）：超限新连接直接关闭。
const MAX_CONTROL_SESSIONS: usize = 4;
/// 控制连接空闲超时：认证后连续 15 分钟无完整帧即断开。
const CONTROL_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// 子任务登记表（S1-09）：stop() 时 abort 全部登记的任务（含运行中的 WFD 树）。
#[derive(Default)]
pub struct TaskRegistry {
    handles: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl TaskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, handle: &tokio::task::JoinHandle<()>) {
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        handles.retain(|h| !h.is_finished());
        handles.push(handle.abort_handle());
    }

    /// abort 全部仍在运行的任务（幂等）。
    pub fn abort_all(&self) {
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        for handle in handles.drain(..) {
            handle.abort();
        }
    }
}

pub struct MiplayTcpReceiver {
    listener: Arc<TcpListener>,
    identity: Arc<SpeakerIdentity>,
    port: u16,
    ap2_target: Option<String>,
    sessions: Arc<Semaphore>,
    /// 本实例全部控制会话/子任务的 abort 登记（instance.stop 用）。
    registry: Arc<TaskRegistry>,
}

impl MiplayTcpReceiver {
    pub async fn start(
        identity: Arc<SpeakerIdentity>,
        port: u16,
        ap2_target: Option<String>,
    ) -> std::io::Result<Self> {
        let listener = Arc::new(TcpListener::bind((identity.address.as_str(), port)).await?);
        log::info!("MiPlay TCP 控制接收器已启动: {}:{}", identity.address, port);
        Ok(Self {
            listener,
            identity,
            port,
            ap2_target,
            sessions: Arc::new(Semaphore::new(MAX_CONTROL_SESSIONS)),
            registry: Arc::new(TaskRegistry::new()),
        })
    }

    /// S1-09：本实例子任务登记表（stop_instance 时 abort 全部）。
    pub fn registry(&self) -> Arc<TaskRegistry> {
        self.registry.clone()
    }

    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let listener = self.listener.clone();
        let identity = self.identity.clone();
        let port = self.port;
        let ap2_target = self.ap2_target.clone();
        let sessions = self.sessions.clone();
        let registry = self.registry.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        // S1-06：并发控制会话上限 4，超限直接关新连接。
                        let Ok(permit) = sessions.clone().try_acquire_owned() else {
                            log::info!("MiPlay 控制连接超上限，拒绝 {peer}");
                            continue;
                        };
                        let identity = identity.clone();
                        let ap2_target = ap2_target.clone();
                        let session_registry = Arc::clone(&registry);
                        let handle = tokio::spawn(async move {
                            let _permit = permit; // 连接结束归还名额
                            if let Err(e) = handle_control(stream, identity, port, ap2_target, &session_registry).await {
                                log::debug!("MiPlay 控制连接结束 {peer}: {e}");
                            }
                        });
                        registry.register(&handle);
                    }
                    Err(e) => {
                        log::warn!("MiPlay TCP accept 失败: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        })
    }

    pub fn stop(self) {
        drop(self.listener);
        self.registry.abort_all();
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
    registry: &TaskRegistry,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let peer = stream.peer_addr()?;
    let local = (identity.address.clone(), port);
    let peer_endpoint = (peer.ip().to_string(), peer.port());
    let challenge = rand::thread_rng()
        .gen_range(100_000_000_000_000u64..1_000_000_000_000_000u64)
        .to_string()
        .into_bytes();
    let (output_ctl, output_ctl_rx) = crate::audio::OutputCtl::new();
    // P13：注册到组广播表（键=手机 IP 即组键，成员=虚拟音箱名），任一成员收到
    // Pause/Resume 时由 group::broadcast_control 广播全组（协议 §8.3）。
    super::group::register_ctl(&peer_endpoint.0, &identity.display_name, output_ctl.clone());
    let mut session = LegacyReceiverSession::new(
        challenge,
        0,
        Some(local),
        Some(peer_endpoint.clone()),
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
        output_ctl,
    )?;

    let (mut rd, mut wr) = tokio::io::split(stream);
    write_to(&mut wr, session.start()?).await?;
    log::info!("MiPlay TCP 控制连接建立: {peer} (challenge 已发)");

    let (media_tx, mut media_rx) = mpsc::unbounded_channel::<()>();
    let mut wfd: Option<tokio::task::JoinHandle<()>> = None;
    let mut decoder = CommandFrameBuffer::default();
    let mut buf = vec![0u8; 16 * 1024];
    // 认证前握手 15s 上限；认证后 S1-06 空闲超时 15 分钟（每读到完整帧重置）。
    let handshake_deadline = Instant::now() + Duration::from_secs(15);
    let mut idle_deadline = Instant::now() + CONTROL_IDLE_TIMEOUT;

    let outcome: Result<(), Box<dyn std::error::Error + Send + Sync>> = {
        let wfd_slot = &mut wfd;
        async {
            loop {
                let event = if !session.authenticated {
                    let remaining = handshake_deadline.saturating_duration_since(Instant::now());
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
                    // S1-06：空闲超时——select 读与 sleep，任何完整帧到达即重置 deadline。
                    let remaining = idle_deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("control session idle timeout (15m)".into());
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
                        Err(_) => {
                            log::info!("MiPlay 控制连接空闲超时（15 分钟无完整帧）");
                            return Err("control session idle timeout (15m)".into());
                        }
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
                        if !frames.is_empty() {
                            // S1-06：读到任何完整帧（心跳/业务命令都在内）即重置空闲计时。
                            idle_deadline = Instant::now() + CONTROL_IDLE_TIMEOUT;
                        }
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
                                    // P13 DACP：与实例 DACP 服务端一致的 8 位 hex id。
                                    dacp_id: Some(crate::dacp::dacp_id(&identity)),
                                    // P9：每会话输出控制（暂停/恢复/音量/停止）。
                                    output_ctl: output_ctl_rx.clone(),
                                };
                                let tx = media_tx.clone();
                                let handle = tokio::spawn(async move {
                                    if let Err(e) = run_wfd(cfg, tx).await {
                                        log::warn!("MiPlay WFD 会话结束: {e}");
                                    }
                                    // P13 兜底：媒体腿（TEARDOWN/断流）结束即释放会话信号。
                                    // 控制腿是长连接，pad 停止投送不会断开它，若只依赖
                                    // 控制腿退出时的 set_session(false)，WebUI 的
                                    // nowPlaying/outputAlive 会一直显示上一首（真机复现）。
                                    crate::web::set_session(false);
                                });
                                // S1-09：WFD 会话任务树登记，实例 stop 时可整树 abort。
                                registry.register(&handle);
                                *wfd_slot = Some(handle);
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
    // P13：会话结束，从组广播表注销本成员，并让其离开组时间线：
    // 组成员一旦残留，commits_by_key 里的旧 deadline 会被下一会话复用，
    // 与新首帧时刻相差分钟级（真机观测 165s 同步误差）。
    super::group::unregister_ctl(&peer_endpoint.0, &identity.display_name);
    super::group::leave(&peer_endpoint.0, &identity.display_name);
    crate::web::set_session(false);
    outcome
}
