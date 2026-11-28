//! MiPlay WFD 会话编排（移植自 `src/miair_play/miplay/receiver.py::_run_wfd`）。
//!
//! OPEN 之后手机在 `wfd://<手机IP>:<port>` 上等接收端**主动回连 3 条 TCP**：
//! ① RTSP 控制 ② image（只 drain） ③ media（交错帧 RTP/MPEG-TS）。
//! 出站必须绑定虚拟音箱 IP，否则手机 `ip not match` → stopMirror → TEARDOWN。
//! ②③ 的本地源端口必须写进 SETUP 的 `MultiPort` 头。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::{mpsc, oneshot};

use super::media::{decode_rtp_mpegts, FfmpegDecoder, MediaFrameBuffer, TsDecryptor};
use super::rtsp::{ReceiverRtspSession, RtspBuffer, RtspPhase};

pub struct WfdConfig {
    pub source_host: String,
    pub source_port: u16,
    pub local_bind: Ipv4Addr,
    pub auth_key: Option<String>,
    pub stream_key: Option<Vec<u8>>,
    pub stream_iv: Option<Vec<u8>>,
    pub ffmpeg: String,
    pub ts_probe: bool,
    /// 该实例独立的 AirPlay 输出目标（P5 多实例，不能再用全局环境变量）。
    pub ap2_target: Option<String>,
    /// 本端虚拟音箱名（透传给接收端，同时供日志/事件区分实例）。
    pub speaker_name: String,
    /// P13 DACP：本实例的 DACP-ID（8 位 hex），RAOP 请求带此头，接收端
    /// 面板按钮才认领到本机 DACP 服务端。None = 不发该头（兼容旧行为）。
    pub dacp_id: Option<String>,
    /// P9/S1-03：每会话输出控制（暂停/恢复/音量/停止）。
    pub output_ctl: tokio::sync::watch::Receiver<crate::audio::OutputCtrl>,
}

async fn connect_bound(local: Ipv4Addr, peer: SocketAddr) -> Result<(TcpStream, u16), String> {
    let socket = TcpSocket::new_v4().map_err(|e| format!("创建 WFD socket 失败: {e}"))?;
    socket
        .bind(SocketAddr::new(IpAddr::V4(local), 0))
        .map_err(|e| format!("绑定虚拟 IP {local} 失败: {e}"))?;
    // P13 修复：真机复测出现"卡连接中"——手机 OPEN 后回连偶发超过 5s 超时，
    // 会话在建流前就被放弃。放宽到 12s，覆盖手机 TCP 接受较慢的情况；
    // 仍有上界，不会让死连接无限挂起。
    let stream = tokio::time::timeout(Duration::from_secs(12), socket.connect(peer))
        .await
        .map_err(|_| format!("WFD 回连 {peer} 超时"))?
        .map_err(|e| format!("WFD 回连 {peer} 失败: {e}"))?;
    let port = stream.local_addr().map_err(|e| e.to_string())?.port();
    Ok((stream, port))
}

pub async fn run_wfd(cfg: WfdConfig, media_signal: mpsc::UnboundedSender<()>) -> Result<(), String> {
    let peer: SocketAddr = format!("{}:{}", cfg.source_host, cfg.source_port)
        .parse()
        .map_err(|e| format!("OPEN 的 WFD 地址非法: {e}"))?;

    let mut connections: Vec<(TcpStream, u16)> = Vec::with_capacity(3);
    for index in 0..3 {
        log::info!(
            "WFD 回连 {}:{}（第 {} 条连接，源 {}）",
            cfg.source_host,
            cfg.source_port,
            index + 1,
            cfg.local_bind
        );
        connections.push(connect_bound(cfg.local_bind, peer).await?);
    }
    let (rtsp_stream, _) = connections.remove(0);
    let (image_stream, image_port) = connections.remove(0);
    let (media_stream, media_port) = connections.remove(0);
    log::info!("WFD MultiPort: image_port={image_port} multi_port={media_port}");

    let (ready_tx, ready_rx) = oneshot::channel::<Result<(), String>>();
    // S1-07：JoinSet::spawn 返回 AbortHandle（不可 await），RTSP 结束信号走
    // oneshot 通知媒体循环收尾。
    let (rtsp_done_tx, mut rtsp_done_rx) = oneshot::channel::<()>();
    let source_address = cfg.source_host.clone();
    let auth_key = cfg.auth_key.clone();
    // P13 多设备同步：组键=手机 IP，成员=虚拟音箱名；校时服务绑定虚拟音箱 IP。
    let group_local_bind = cfg.local_bind;
    let group_member = cfg.speaker_name.clone();
    // S1-07：全部子任务收敛进一个 JoinSet——任何退出路径（握手失败、RTSP
    // 结束、媒体结束）统一 abort_all，不留泄漏的 drain/控制任务。
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(async move {
        let mut session = ReceiverRtspSession::new(
            source_address,
            auth_key,
            Some((image_port, media_port)),
        )
        .with_group(group_local_bind, group_member);
        let mut parser = RtspBuffer::new();
        let (mut rd, mut wr) = tokio::io::split(rtsp_stream);
        let mut buf = vec![0u8; 16 * 1024];
        let mut ready_tx = Some(ready_tx);
        let mut failure: Option<String> = None;
        loop {
            let n = match rd.read(&mut buf).await {
                Ok(0) => {
                    failure = Some("WFD source closed RTSP control".into());
                    break;
                }
                Ok(n) => n,
                Err(e) => {
                    failure = Some(format!("RTSP 读取失败: {e}"));
                    break;
                }
            };
            let messages = match parser.feed(&buf[..n]) {
                Ok(m) => m,
                Err(e) => {
                    failure = Some(e.0);
                    break;
                }
            };
            for message in messages {
                log::debug!("RTSP 报文: {} | body={}B", message.start_line, message.body.len());
                let transition = session.process(&message);
                log::debug!(
                    "RTSP 处理 accepted={} ready={} reason={} writes={}",
                    transition.accepted,
                    transition.ready,
                    transition.reason,
                    transition.writes.len()
                );
                if !transition.accepted {
                    failure = Some(transition.reason.clone());
                    break;
                }
                for write in &transition.writes {
                    if let Err(e) = wr.write_all(write).await {
                        failure = Some(format!("RTSP 写回失败: {e}"));
                        break;
                    }
                }
                if let Err(e) = wr.flush().await {
                    failure = Some(format!("RTSP flush 失败: {e}"));
                    break;
                }
                if transition.ready {
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(Ok(()));
                    }
                }
                if session.phase == RtspPhase::Stopped {
                    break;
                }
            }
            if failure.is_some() || session.phase == RtspPhase::Stopped {
                break;
            }
        }
        if let Some(tx) = ready_tx.take() {
            let _ = tx.send(Err(failure.unwrap_or_else(|| "RTSP 会话提前结束".into())));
        }
        let _ = rtsp_done_tx.send(());
    });

    let handshake = match tokio::time::timeout(Duration::from_secs(8), ready_rx).await {
        Ok(Ok(Ok(()))) => {
            log::info!("WFD RTSP 握手完成，会话 READY");
            crate::web::emit(
                "success",
                "WFD RTSP 握手完成",
                &format!("三条 TCP 回连 {}，SETUP MultiPort 就绪", cfg.source_host),
            );
            Ok(())
        }
        Ok(Ok(Err(e))) => Err(format!("WFD RTSP 握手失败: {e}")),
        Ok(Err(_)) => Err("WFD RTSP ready channel 意外关闭".into()),
        Err(_) => Err("WFD RTSP 握手超时（8s）".into()),
    };

    let mut outcome: Result<(), String> = handshake;
    if outcome.is_ok() {
        // image socket 只收垃圾数据；不读会塞满 TCP 缓冲导致手机阻塞。
        tasks.spawn(async move {
            let (mut rd, _wr) = tokio::io::split(image_stream);
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n) = rd.read(&mut buf).await {
                if n == 0 {
                    break;
                }
            }
        });

        let group_for_media = crate::miplay::group::GroupMember::new(
            cfg.source_host.clone(),
            cfg.speaker_name.clone(),
        );
        let decoder_start =
            FfmpegDecoder::start(&cfg.ffmpeg, cfg.ts_probe, cfg.ap2_target.as_deref(), &cfg.speaker_name, cfg.dacp_id.clone(), cfg.output_ctl.clone(), Some(group_for_media)).await;
        let mut decoder = match decoder_start {
            Ok(d) => d,
            Err(e) => {
                outcome = Err(e);
                decoder_cleanup(&mut tasks).await;
                return outcome;
            }
        };
        if outcome.is_ok() {
            let mut decryptor = TsDecryptor::new(cfg.stream_key.clone(), cfg.stream_iv.clone());
            let mut media_buffer = MediaFrameBuffer::new();
            let (mut media_read, _media_write) = tokio::io::split(media_stream);
            let mut buf = vec![0u8; 32 * 1024];
            let mut first_media = true;
            // 组播场景：手机会给组内非主成员提前关闭 RTSP 控制腿，但媒体腿继续。
            // RTSP 关闭不再立即收尾，改为「5s 无媒体才收尾」；单播场景手机停止
            // 投送时会关媒体 socket（Ok(0) 分支）或触发上层空闲超时，不受影响。
            let mut rtsp_ended = false;
            let mut media_grace: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;

            outcome = 'media: loop {
                tokio::select! {
                    read = media_read.read(&mut buf) => {
                        let n = match read {
                            Ok(0) => break 'media Ok(()),
                            Ok(n) => n,
                            Err(e) => break 'media Err(format!("media socket 读取失败: {e}")),
                        };
                        let frames = match media_buffer.feed(&buf[..n]) {
                            Ok(f) => f,
                            Err(e) => break 'media Err(format!("媒体交错帧解析失败: {e}")),
                        };
                        for frame in frames {
                            let ts = match decode_rtp_mpegts(&frame) {
                                Ok(ts) => ts,
                                Err(e) => break 'media Err(format!("RTP/TS 解析失败: {e}")),
                            };
                            let decrypted = match decryptor.decrypt(&ts) {
                                Ok(d) => d,
                                Err(e) => break 'media Err(format!("PES 解密失败: {e}")),
                            };
                            if let Err(e) = decoder.write_ts(&decrypted, &ts).await {
                                break 'media Err(e);
                            }
                            if first_media {
                                first_media = false;
                                media_grace = None;
                                log::info!(
                                    "MiPlay WFD 首个媒体帧: {}B TS，解密统计 {:?}",
                                    ts.len(),
                                    decryptor.stats
                                );
                                let _ = media_signal.send(());
                            }
                        }
                    }
                    _ = &mut rtsp_done_rx, if !rtsp_ended => {
                        rtsp_ended = true;
                        media_grace = Some(Box::pin(tokio::time::sleep(Duration::from_secs(5))));
                        log::info!("WFD RTSP 控制腿提前结束（组播副成员正常现象），媒体腿继续，5s 无媒体则收尾");
                    }
                    _ = async {
                        if let Some(g) = media_grace.as_mut() {
                            g.await;
                        }
                    }, if media_grace.is_some() => {
                        log::info!("RTSP 关闭后媒体静默 5s，WFD 会话收尾");
                        break 'media Ok(());
                    }
                }
            };
            log::info!(
                "MiPlay WFD 会话结束: 解密统计 {:?}, 捕获 /data",
                decryptor.stats
            );
            let stop_result = decoder.stop().await;
            if outcome.is_ok() {
                outcome = stop_result;
            }
        }
    }

    // S1-07：统一收敛（RTSP 控制 + image drain），失败原因已在各分支记录。
    decoder_cleanup(&mut tasks).await;
    outcome
}

/// abort 全部 WFD 子任务并等待退出（幂等，只清一次）。
async fn decoder_cleanup(tasks: &mut tokio::task::JoinSet<()>) {
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}
