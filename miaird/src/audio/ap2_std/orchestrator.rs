//! P12 S5 编排层：把已验证的 AP2 协议原语串成 7 步发送流程。
//!
//! 7 步（设计稿 §3.1 / airplay2-sender-cpp A 级 / 报告 02 §6.1 B）：
//!   1. TCP 连 host:7000（发现由调用方/mDNS 完成，本层从 host:port 起）
//!   2. HAP transient pair-setup M1→M4（pairing.rs）→ EncryptionKey=K=SHA-512(S)（64B）、
//!      控制通道 HKDF(salt="Control-Salt", IKM=K)、shk=HKDF(salt="Events-Salt", IKM=K)[:32]
//!   3. 之后所有 RTSP 走加密帧（transport.rs EncryptedSession）
//!   4. GET /info `{qualifier:["txtAirPlay"]}`（sender.rs get_info_body）
//!   5. SETUP#1 会话体（设备信息+timing）→ 读 eventPort/timingPort
//!   6. TCP 连 eventPort（event channel 就绪）+ GET /info（无 body）+ RECORD
//!   7. SETUP#2 流（streams[{type96,shk,...}]）→ 读 dataPort/controlPort
//!
//! 失败即止条件见设计稿 §3.1。streaming/pause/resume/teardown 由
//! [`OrchestratedSession`] 提供，音频帧由 `AudioStream::seal_alac` 加密后 UDP 发往 dataPort。
//!
//! 本层可被 mock accessory 端到端测试（不依赖 S0）；真机门由 S0 接收端验证。

use super::pairing::{self, Pairing};
use super::sender::{self, Phase, SessionSetupParams, RtspRequest, RtspResponse};
use super::transport::EncryptedSession;
use std::time::Duration;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

const IO_TIMEOUT: Duration = Duration::from_secs(15);

/// 会话建立所需设备身份参数（与现有 ap2.rs role/identity 对齐）。
#[derive(Debug, Clone)]
pub struct SessionIdentity {
    pub device_id: String,
    pub model: String,
    pub name: String,
    pub mac_address: String,
    pub source_version: String,
    pub session_uuid: String,
    pub group_uuid: String,
    pub eiv: [u8; 16],
}

/// 会话建立选项。
#[derive(Debug, Clone)]
pub struct EstablishOptions<'a> {
    /// HAP PIN（默认 3939）。
    pub pin: &'a [u8],
    /// timingProtocol：`"PTP"`（严格 AP2 接收端，如 shairport-sync 5.6.3）
    /// 或 `"Ntp"`（legacy/Apple 设备回退）。
    pub timing_protocol: &'a str,
}

impl Default for EstablishOptions<'_> {
    fn default() -> Self {
        // S0 校准：严格 AP2 接收端拒绝 Ntp（501），默认改 PTP。
        Self { pin: b"3939", timing_protocol: "PTP" }
    }
}

/// 建立完成的编排会话：持有控制通道、event 通道、音频 UDP socket 与状态机。
pub struct OrchestratedSession {
    control: EncryptedSession,
    _event: TcpStream, // 保活占位；event channel 保活后续接入
    audio_sock: UdpSocket,
    /// AP2 PTP grandmaster（会话期运行，teardown 时停止）。
    ptp_master: super::ptp::PtpMaster,
    audio: AudioStreamHolder,
    phase: Phase,
    session_id: String,
}

/// 音频流封装（sender.rs::AudioStream 不暴露 nonce/seq 之外字段，这里只调度）。
struct AudioStreamHolder {
    inner: sender::AudioStream,
    remote: std::net::SocketAddr,
}

impl OrchestratedSession {
    /// 7 步建立会话。失败返回带阶段信息的错误（便于定位是哪一步被接收端拒绝）。
    pub async fn establish(
        host: &str,
        port: u16,
        identity: &SessionIdentity,
    ) -> Result<Self, String> {
        Self::establish_with(host, port, identity, EstablishOptions::default()).await
    }

    /// 可配置 timingProtocol 的建立流程（S0 校准后默认 PTP）。
    pub async fn establish_with(
        host: &str,
        port: u16,
        identity: &SessionIdentity,
        options: EstablishOptions<'_>,
    ) -> Result<Self, String> {
        // 步 1+2：TCP 连 + pair-setup M1→M4
        let addr = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("[step1] 解析 {host}:{port} 失败: {e}"))?
            .find(|a| a.is_ipv4())
            .ok_or_else(|| format!("[step1] {host}:{port} 无 IPv4 地址"))?;
        let mut plain = timeout(IO_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| "[step1] TCP 连接超时".to_string())?
            .map_err(|e| format!("[step1] TCP 连接失败: {e}"))?;
        let pairing: Pairing = pairing::pair_setup(&mut plain, options.pin)
            .await
            .map_err(|e| format!("[step2] pair-setup 失败: {e}"))?;

        // 步 3：切加密 RTSP（复用同一 TCP 流）
        let mut control = EncryptedSession::from_stream(plain, &pairing.encryption_key)
            .map_err(|e| format!("[step3] 加密通道建立失败: {e}"))?;

        let session_id = identity.session_uuid.clone();
        let session_uri = format!("rtsp://{host}/{session_id}");

        // 步 4：GET /info
        let cseq = control.next_cseq();
        let req = RtspRequest::new("GET", "/info", cseq)
            .body(sender::get_info_body(), "application/x-plist");
        let resp = control.send_request(&req).await.map_err(|e| format!("[step4] GET /info 失败: {e}"))?;
        require_200(&resp, "step4 GET /info")?;
        let initial_volume = sender::parse_info_volume(&resp.body).ok().flatten();

        // 步 5：SETUP#1 会话体
        let params = SessionSetupParams {
            device_id: &identity.device_id,
            model: &identity.model,
            name: &identity.name,
            session_uuid: &identity.session_uuid,
            group_uuid: &identity.group_uuid,
            mac_address: &identity.mac_address,
            source_version: &identity.source_version,
            eiv: identity.eiv,
        };
        let setup1_body = sender::setup_session_body_timing(&params, options.timing_protocol);
        let cseq = control.next_cseq();
        let req = RtspRequest::new("SETUP", &session_uri, cseq)
            .header("Transport", "RTP/AVP/UDP;unicast")
            .body(setup1_body, "application/x-plist");
        let resp = control.send_request(&req).await.map_err(|e| format!("[step5] SETUP#1 失败: {e}"))?;
        require_200(&resp, "step5 SETUP#1")?;
        let (event_port, _timing_port) = sender::parse_setup_session_response(&resp.body)
            .map_err(|e| format!("[step5] 解析 eventPort 失败: {e}"))?;
        let event_port = event_port.ok_or("[step5] 响应缺 eventPort（失败即止）")?;

        // 步 6：连 eventPort（须在 RECORD 之前）+ GET /info（无 body）+ RECORD
        let event_addr = std::net::SocketAddr::new(addr.ip(), event_port);
        let event = timeout(IO_TIMEOUT, TcpStream::connect(event_addr))
            .await
            .map_err(|_| "[step6] 连 eventPort 超时".to_string())?
            .map_err(|e| format!("[step6] 连 eventPort 失败: {e}"))?;

        let cseq = control.next_cseq();
        let req = RtspRequest::new("GET", "/info", cseq);
        let resp = control.send_request(&req).await.map_err(|e| format!("[step6] GET /info(无 body) 失败: {e}"))?;
        require_200(&resp, "step6 GET /info")?;
        if let Some(v) = sender::parse_info_volume(&resp.body).ok().flatten().or(initial_volume) {
            log::debug!("AP2 接收端初始音量: {v}");
        }

        let cseq = control.next_cseq();
        let req = RtspRequest::new("RECORD", &session_uri, cseq)
            .header("Range", "npt=0-");
        let resp = control.send_request(&req).await.map_err(|e| format!("[step6] RECORD 失败: {e}"))?;
        require_200(&resp, "step6 RECORD")?;

        // 步 7：SETUP#2 流（控制端口用一个临时 UDP 端口占位，真实音频发往 dataPort）
        let audio_sock = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| format!("[step7] UDP bind 失败: {e}"))?;
        let control_port = audio_sock.local_addr().map_err(|e| format!("[step7] local_addr 失败: {e}"))?.port();
        let setup2_body = sender::setup_stream_body(&pairing.shk, control_port);
        let cseq = control.next_cseq();
        let req = RtspRequest::new("SETUP", &session_uri, cseq)
            .body(setup2_body, "application/x-plist");
        let resp = control.send_request(&req).await.map_err(|e| format!("[step7] SETUP#2 失败: {e}"))?;
        require_200(&resp, "step7 SETUP#2")?;
        let (data_port, _peer_control) = sender::parse_setup_stream_response(&resp.body)
            .map_err(|e| format!("[step7] 解析 dataPort 失败: {e}"))?;
        let data_port = data_port.ok_or("[step7] 响应缺 dataPort（禁止硬编码，失败即止）")?;
        let audio_target = std::net::SocketAddr::new(addr.ip(), data_port);

        // 步 8：PTP grandmaster（AP2 语义：发送端即 PTP 时钟）。
        // shairport SETUP 时向 nqptp 发 `T <RTSP 对端 IP>`，nqptp 只接受
        // 「源 IP = 该 IP 且源端口=目的端口 319/320」的 Announce/Sync/Follow_Up；
        // 无时钟则接收端拿到音频包也不播放（静默丢弃）。
        let local_ip = audio_sock
            .local_addr()
            .map_err(|e| format!("[step8] local_addr 失败: {e}"))?
            .ip();
        let ptp_master = super::ptp::PtpMaster::start(
            match addr.ip() {
                std::net::IpAddr::V4(v4) => v4,
                other => return Err(format!("[step8] 非 IPv4 接收端地址: {other}")),
            },
            match local_ip {
                std::net::IpAddr::V4(v4) => v4,
                other => return Err(format!("[step8] 非 IPv4 本机地址: {other}")),
            },
        );

        Ok(Self {
            control,
            _event: event,
            audio_sock,
            ptp_master,
            audio: AudioStreamHolder {
                inner: sender::AudioStream::new(pairing.shk, 0x44415032),
                remote: audio_target,
            },
            phase: Phase::Streaming,
            session_id,
        })
    }

    /// 推送一个未压缩 ALAC 帧（1412B）：AEAD 加密后 UDP 发往 dataPort。
    pub async fn push_alac(&mut self, alac_frame: &[u8]) -> Result<(), String> {
        if self.phase != Phase::Streaming {
            return Err(format!("当前阶段 {:?} 不可推流", self.phase));
        }
        let packet = self.audio.inner.seal_alac(alac_frame)?;
        self.audio_sock
            .send_to(&packet, self.audio.remote)
            .await
            .map_err(|e| format!("UDP 发送失败: {e}"))?;
        Ok(())
    }

    /// 暂停：FLUSH（保留流）。
    pub async fn pause(&mut self) -> Result<(), String> {
        if !self.phase.can_advance(Phase::Flushed) {
            return Err(format!("当前阶段 {:?} 不可 FLUSH", self.phase));
        }
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("FLUSH", &format!("rtsp://{}", self.session_id), cseq);
        let resp = self.control.send_request(&req).await?;
        require_200(&resp, "FLUSH")?;
        self.phase = Phase::Flushed;
        Ok(())
    }

    /// 恢复：Flushed→Streaming（无需重建会话）。
    pub fn resume(&mut self) -> Result<(), String> {
        if !self.phase.can_advance(Phase::Streaming) {
            return Err(format!("当前阶段 {:?} 不可恢复", self.phase));
        }
        self.phase = Phase::Streaming;
        Ok(())
    }

    /// 音量：SET_PARAMETER volume（text/parameters）。
    pub async fn set_volume(&mut self, percent: u32) -> Result<(), String> {
        let db = super::super::volume_to_db(percent);
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("SET_PARAMETER", &format!("rtsp://{}", self.session_id), cseq)
            .header("Content-Type", "text/parameters")
            .body(format!("volume: {db:.1}\r\n").into_bytes(), "text/parameters");
        let resp = self.control.send_request(&req).await?;
        require_200(&resp, "SET_PARAMETER volume")
    }

    /// 元数据：`SET_PARAMETER` + `application/x-dmap-tagged`（DMAP `mlit`）。
    ///
    /// AP2 与 AP1 共用这条元数据通道（shairport-sync 5.6.3 已实测接受）。
    pub async fn set_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
    ) -> Result<(), String> {
        let body = super::super::raop::encode_dmap_metadata(title, artist, album, duration_ms);
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("SET_PARAMETER", &format!("rtsp://{}", self.session_id), cseq)
            .header("Content-Type", "application/x-dmap-tagged")
            .header("RTP-Info", &format!("rtptime={}", self.audio.inner.timestamp))
            .body(body, "application/x-dmap-tagged");
        let resp = self.control.send_request(&req).await?;
        require_200(&resp, "SET_PARAMETER metadata")
    }

    /// 封面：`SET_PARAMETER` + `image/jpeg`（接收端用它显示专辑图）。
    pub async fn set_artwork(&mut self, jpeg: &[u8]) -> Result<(), String> {
        if jpeg.is_empty() {
            return Ok(());
        }
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("SET_PARAMETER", &format!("rtsp://{}", self.session_id), cseq)
            .header("Content-Type", "image/jpeg")
            .header("RTP-Info", &format!("rtptime={}", self.audio.inner.timestamp))
            .body(jpeg.to_vec(), "image/jpeg");
        let resp = self.control.send_request(&req).await?;
        require_200(&resp, "SET_PARAMETER artwork")
    }

    /// 播放进度：`SET_PARAMETER` + `text/parameters`（`progress: start/cur/end`，单位 ms）。
    pub async fn set_progress(
        &mut self,
        start_ms: u64,
        cur_ms: u64,
        end_ms: u64,
    ) -> Result<(), String> {
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("SET_PARAMETER", &format!("rtsp://{}", self.session_id), cseq)
            .header("Content-Type", "text/parameters")
            .body(
                format!("progress: {start_ms}/{cur_ms}/{end_ms}\r\n").into_bytes(),
                "text/parameters",
            );
        let resp = self.control.send_request(&req).await?;
        require_200(&resp, "SET_PARAMETER progress")
    }

    /// 结束：TEARDOWN {}（销毁流）。
    ///
    /// P13 修复：对端已断连时 TEARDOWN 发送必然失败（Broken pipe / early eof）。
    /// 这种情况不再把错误上抛，且**无论如何都先停掉 PTP master**，避免输出任务
    /// 因 teardown 失败而无法干净收尾、时钟线程泄漏。
    pub async fn teardown(mut self) -> Result<(), String> {
        let cseq = self.control.next_cseq();
        let req = RtspRequest::new("TEARDOWN", &format!("rtsp://{}", self.session_id), cseq);
        let send_res = self.control.send_request(&req).await;
        self.ptp_master.stop(); // 无论对端存活与否都停钟（P13 断连收尾）
        self.phase = Phase::Torndown;
        match send_res {
            Ok(resp) => require_200(&resp, "TEARDOWN"),
            Err(e) => {
                log::warn!("标准 AP2 TEARDOWN 发送失败（对端可能已断开，按已收尾处理）: {e}");
                Ok(())
            }
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
}

fn require_200(resp: &RtspResponse, what: &str) -> Result<(), String> {
    if resp.status_code == 200 {
        Ok(())
    } else {
        Err(format!("{what} 返回 {}", resp.status_code))
    }
}
