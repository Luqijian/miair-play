//! MiPlay WFD 接收端 RTSP 会话（移植自 `src/miair_play/miplay/rtsp.py`）。
//!
//! 真机硬事实（勿改）：能力集必须用 `wfd_audio_codecs_v2: 15 3 3`（旧 AAC v1 会被
//! TEARDOWN）；SETUP 必须带 `MultiPort`（image/multi 两条数据 socket 的本地源端口）；
//! SETUP ACK 后即 READY，**不主动发 PLAY**；OPTIONS 的 authMsg 挑战必须回
//! `authMsgAck = HMAC-SHA256(authKey, challenge)` 的 hex，否则手机会立刻 TEARDOWN。

use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::net::Ipv4Addr;

use super::group::{self, CommitKind, GroupMember};
use super::protocol::ProtocolError;
use super::timer_server::TimerServer;

const MAX_RTSP_MESSAGE: usize = 256 * 1024;

pub const CAPABILITIES: &[u8] = b"wfd_audio_codecs_v2: 15 3 3\r\n\
wfd_video_formats: none\r\n\
wfd_video_enctype: none\r\n\
wfd_video_gamuttype: none\r\n\
wfd_video_bitrate: none\r\n\
wfd_current_video_info: none\r\n\
wfd_client_rtp_ports: RTP/AVP/TCP;interleaved mode=play\r\n\
miplay_support_image: none\r\n\
wfd_standby_resume_capability: supported\r\n\
wfd_content_SP_protection: 4 1 256 3 1 1 0 0\r\n\
wfd_support_secure_win:enable\r\n\
device_info: -1 -1 -1 -1 -1 -1 -1\r\n";

fn contains_crlf(text: &str) -> bool {
    text.contains('\r') || text.contains('\n')
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> Result<String, ProtocolError> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key)
        .map_err(|_| ProtocolError("HMAC-SHA256 rejected the auth key".into()))?;
    mac.update(message);
    Ok(hex_lower(&mac.finalize().into_bytes()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspMessage {
    pub start_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RtspMessage {
    pub fn new(start_line: impl Into<String>, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Self { start_line: start_line.into(), headers, body }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn cseq(&self) -> Result<i64, ProtocolError> {
        self.header("CSeq")
            .unwrap_or("")
            .parse::<i64>()
            .map_err(|_| ProtocolError("RTSP message omitted numeric CSeq".into()))
    }
}

pub fn encode_rtsp(message: &RtspMessage) -> Result<Vec<u8>, ProtocolError> {
    if contains_crlf(&message.start_line) {
        return Err(ProtocolError("invalid RTSP start line".into()));
    }
    let mut lines = vec![message.start_line.clone()];
    let mut saw_length = false;
    for (name, value) in &message.headers {
        if contains_crlf(name) || contains_crlf(value) {
            return Err(ProtocolError("invalid RTSP header".into()));
        }
        if name.eq_ignore_ascii_case("content-length") {
            saw_length = true;
            lines.push(format!("{name}: {}", message.body.len()));
        } else {
            lines.push(format!("{name}: {value}"));
        }
    }
    if !message.body.is_empty() && !saw_length {
        lines.push(format!("Content-Length: {}", message.body.len()));
    }
    let mut out = format!("{}\r\n\r\n", lines.join("\r\n")).into_bytes();
    out.extend_from_slice(&message.body);
    Ok(out)
}

#[derive(Debug, Default)]
pub struct RtspBuffer {
    buffer: Vec<u8>,
    maximum: usize,
}

impl RtspBuffer {
    pub fn new() -> Self {
        Self { buffer: Vec::new(), maximum: MAX_RTSP_MESSAGE }
    }

    pub fn feed(&mut self, data: &[u8]) -> Result<Vec<RtspMessage>, ProtocolError> {
        self.buffer.extend_from_slice(data);
        if self.buffer.len() > self.maximum {
            self.buffer.clear();
            return Err(ProtocolError("RTSP input exceeds safety limit".into()));
        }
        let mut result = Vec::new();
        loop {
            let Some(header_end) = find_subslice(&self.buffer, b"\r\n\r\n") else {
                break;
            };
            let head = std::str::from_utf8(&self.buffer[..header_end])
                .map_err(|_| ProtocolError("RTSP headers are not ASCII".into()))?
                .to_string();
            let lines: Vec<&str> = head.split("\r\n").collect();
            if lines.is_empty() || lines[0].is_empty() {
                return Err(ProtocolError("RTSP start line is empty".into()));
            }
            let mut headers: Vec<(String, String)> = Vec::new();
            for line in &lines[1..] {
                let Some((name, value)) = line.split_once(':') else {
                    return Err(ProtocolError("malformed RTSP header".into()));
                };
                let name = name.trim().to_string();
                let value = value.trim().to_string();
                if name.is_empty() || headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(&name)) {
                    return Err(ProtocolError("duplicate or empty RTSP header".into()));
                }
                headers.push((name, value));
            }
            let length_text = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("0");
            let body_length: usize = length_text
                .parse()
                .map_err(|_| ProtocolError("invalid RTSP Content-Length".into()))?;
            if body_length > self.maximum {
                return Err(ProtocolError("RTSP body exceeds safety limit".into()));
            }
            let message_length = header_end + 4 + body_length;
            if self.buffer.len() < message_length {
                break;
            }
            let body = self.buffer[header_end + 4..message_length].to_vec();
            self.buffer.drain(..message_length);
            result.push(RtspMessage::new(lines[0].to_string(), headers, body));
        }
        Ok(result)
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtspPhase {
    AwaitingSourceOptions,
    AwaitingOptionsAck,
    AwaitingCapabilityQuery,
    AwaitingSelectedParameters,
    AwaitingSetupTrigger,
    AwaitingSetupAck,
    AwaitingPlayAck,
    AwaitingTimeOffset,
    Ready,
    Stopped,
}

#[derive(Debug, Clone)]
pub struct RtspTransition {
    pub accepted: bool,
    pub writes: Vec<Vec<u8>>,
    pub reason: String,
    pub ready: bool,
}

impl RtspTransition {
    fn ok(writes: Vec<Vec<u8>>, reason: &str, ready: bool) -> Self {
        Self { accepted: true, writes, reason: reason.into(), ready }
    }
    fn stop(reason: &str) -> Self {
        Self { accepted: false, writes: vec![], reason: reason.into(), ready: false }
    }
}

pub struct ReceiverRtspSession {
    pub source_address: String,
    auth_key: Option<String>,
    data_ports: Option<(u16, u16)>,
    local_auth_message: String,
    pub phase: RtspPhase,
    session_id: Option<String>,
    pub time_offset_us: Option<i64>,
    pub timer_endpoint: Option<(String, u16)>,
    /// P13：组时间线成员（`Some` 时才参与组 TIME_OFFSET 调度与组代次广播）。
    group: Option<GroupMember>,
    /// 虚拟音箱本地 IP：40B 校时服务的绑定地址（协议 §6.4）。
    local_bind: Option<Ipv4Addr>,
    /// 40B UDP 校时服务任务；发现 `wfd_timer_server_port` 后启动，会话结束即 abort。
    timer_task: Option<tokio::task::JoinHandle<()>>,
}

impl ReceiverRtspSession {
    pub fn new(source_address: String, auth_key: Option<String>, data_ports: Option<(u16, u16)>) -> Self {
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        Self {
            source_address,
            auth_key,
            data_ports,
            local_auth_message: hex_lower(&bytes),
            phase: RtspPhase::AwaitingSourceOptions,
            session_id: None,
            time_offset_us: None,
            timer_endpoint: None,
            group: None,
            local_bind: None,
            timer_task: None,
        }
    }

    /// P13：把本会话挂到组时间线。
    ///
    /// 组键 = 手机 IP（`source_address`）：同一台手机投给多个虚拟音箱即同组，
    /// 因此组内所有成员共享同一份 TIME_OFFSET 与同一个播放截止时刻。
    /// `local_bind` 是 40B 校时服务（协议 §6.4）的绑定地址，必须是虚拟音箱自己的 IP。
    pub fn with_group(mut self, local_bind: Ipv4Addr, member: impl Into<String>) -> Self {
        let key = self.source_address.clone();
        let member = GroupMember::new(key, member);
        // 先登记成员，TIME_OFFSET 到达时才能在快照里看到它。
        group::join(&member.key, &member.member);
        self.group = Some(member);
        self.local_bind = Some(local_bind);
        self
    }

    /// 启动 40B UDP 校时服务（协议 §6.4）：手机把虚拟音箱当时间服务器来对时。
    ///
    /// 只应答、不主动探测；应答里 `+16` 写本方发送时刻、`+24` 写本方接收时刻，
    /// 其余字节原样回显（不足 40B 零填充、超长截断）。
    fn start_timer_server(&mut self, port: u16) {
        if self.timer_task.is_some() {
            return;
        }
        let (Some(local_bind), Some(member)) = (self.local_bind, self.group.clone()) else {
            return;
        };
        let task = tokio::spawn(async move {
            match TimerServer::start(local_bind, port, member.key.clone(), member.member.clone()).await {
                Ok(server) => {
                    log::info!(
                        "P13 40B 校时服务已启动: {}:{}（组 {} / 成员 {}）",
                        local_bind,
                        port,
                        member.key,
                        member.member
                    );
                    // 服务随会话存活：Drop 时 abort 本任务。
                    std::future::pending::<()>().await;
                    drop(server);
                }
                Err(e) => log::warn!("P13 40B 校时服务启动失败 {}:{}: {e}", local_bind, port),
            }
        });
        self.timer_task = Some(task);
    }

    /// 把收到的 TIME_OFFSET 提交到组时间线（首个候选值被全员复用，见 `group` 模块）。
    fn commit_group_offset(&mut self, value_us: i64, kind: CommitKind, media_position: u64) {
        let Some(member) = self.group.clone() else {
            return;
        };
        let commit = group::commit_time_offset(&member.key, &member.member, kind, media_position, value_us);
        log::info!(
            "P13 组 TIME_OFFSET 已提交: {} µs（组 {} / 成员 {} / kind={} / 代次 {} / ordinal {} / 播放截止 {} µs）",
            commit.value_us,
            member.key,
            member.member,
            kind.as_str(),
            commit.generation,
            commit.ordinal,
            commit.deadline_us
        );
    }

    /// 组级控制广播（协议 §8.3）：Pause/Resume 是唯一走组代次广播的命令族。
    fn bump_group(&mut self, control: &str) {
        let Some(member) = self.group.clone() else {
            return;
        };
        let generation = group::bump_generation(&member.key, CommitKind::GroupResume);
        log::info!("P13 组控制广播: {control}（组 {}，代次 {generation}）", member.key);
    }

    pub fn process(&mut self, message: &RtspMessage) -> RtspTransition {
        if self.phase == RtspPhase::Stopped {
            return RtspTransition::stop("RTSP session is stopped");
        }
        let outcome = self.dispatch(message);
        match outcome {
            Ok(t) => t,
            Err(e) => {
                self.phase = RtspPhase::Stopped;
                RtspTransition::stop(&e.0)
            }
        }
    }

    /// 按消息类型分发，phase 只作记录、不再强制顺序。
    ///
    /// 手机切换投送目标时会复用上一条 WFD 会话的 RTSP 状态：可能跳过 SETUP
    /// 直接发 TIME_OFFSET，也可能沿用旧 CSeq。按 phase 严格推进会在这种场景
    /// 误判「握手失败」，导致第二台虚拟音箱拿不到媒体流。
    fn dispatch(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        if message.start_line.starts_with("RTSP/1.0") {
            return match self.phase {
                RtspPhase::AwaitingOptionsAck => self.options_ack(message),
                RtspPhase::AwaitingSetupAck => self.setup_ack(message),
                RtspPhase::AwaitingPlayAck => self.play_ack(message),
                // 已进入 Ready 后收到的 200 是对我方请求的确认：若带 Session
                // 头则补绑会话（TIME_OFFSET 可能先于该 200 到达，错过
                // AwaitingSetupAck 窗口；不绑定会被手机 TEARDOWN，媒体断流）。
                _ => Ok(self.late_response(message)),
            };
        }
        let method = message.start_line.split(' ').next().unwrap_or("");
        // 首包必须是 OPTIONS：否则视为与本次 WFD 会话无关的乱包（保留原防护）。
        if self.phase == RtspPhase::AwaitingSourceOptions && method != "OPTIONS" {
            return Err(ProtocolError(format!(
                "expected OPTIONS as first request, got {method}"
            )));
        }
        match method {
            "OPTIONS" => {
                if self.phase == RtspPhase::AwaitingSourceOptions {
                    self.source_options(message)
                } else {
                    self.ready_request(message)
                }
            }
            "TIME_OFFSET" => self.time_offset(message),
            "SET_PARAMETER"
                if find_subslice(&message.body, b"wfd_trigger_method: SETUP").is_some() =>
            {
                self.setup_trigger(message)
            }
            "SET_PARAMETER" if find_subslice(&message.body, b"wfd_audio_codecs").is_some() => {
                self.selected_parameters(message)
            }
            "GET_PARAMETER" if self.phase == RtspPhase::AwaitingCapabilityQuery => {
                self.capability_query(message)
            }
            _ => self.ready_request(message),
        }
    }

    fn source_options(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        // 手机切换投送目标时会延续上一条会话的 CSeq（实测从 1 跳到 6+），
        // 因此只校验方法，回复时回显实际 CSeq（RTSP 规范要求）。
        let cseq = self.expect_method(message, "OPTIONS")?;
        if let Some(timer) = message.header("wfd_timer_server_port") {
            let (address_value, port_value) = timer
                .split_once(':')
                .ok_or_else(|| ProtocolError("invalid WFD timer endpoint".into()))?;
            let value: u32 = address_value
                .parse()
                .map_err(|_| ProtocolError("invalid WFD timer endpoint".into()))?;
            let port: u16 = port_value
                .parse()
                .map_err(|_| ProtocolError("invalid WFD timer endpoint".into()))?;
            let address = format!(
                "{}.{}.{}.{}",
                (value >> 24) & 0xFF,
                (value >> 16) & 0xFF,
                (value >> 8) & 0xFF,
                value & 0xFF
            );
            self.timer_endpoint = Some((address, port));
            // P13：手机把虚拟音箱当 40B 校时服务器，收到端点后即开服务。
            self.start_timer_server(port);
        }

        let mut extra: Vec<(String, String)> = Vec::new();
        if let (Some(challenge), Some(key)) = (message.header("authMsg"), self.auth_key.as_ref()) {
            extra.push(("authKeyType".into(), "2".into()));
            extra.push(("authAlgorithmVal".into(), "4".into()));
            extra.push(("authMsgAck".into(), hmac_sha256_hex(key.as_bytes(), challenge.as_bytes())?));
        }
        let response = self.response(cseq, Vec::new(), extra)?;

        let mut receiver_headers = vec![
            ("CSeq".to_string(), "1".to_string()),
            ("Require".to_string(), "org.wfa.wfd1.0".to_string()),
            ("lib_version".to_string(), "audio-speaker-mico-cloud 2.1.5091615".to_string()),
        ];
        if self.auth_key.is_some() {
            receiver_headers.push(("authMsg".into(), self.local_auth_message.clone()));
        }
        let receiver_options = RtspMessage::new("OPTIONS * RTSP/1.0", receiver_headers, Vec::new());

        self.phase = RtspPhase::AwaitingOptionsAck;
        Ok(RtspTransition::ok(
            vec![response, encode_rtsp(&receiver_options)?],
            "bidirectional OPTIONS started",
            false,
        ))
    }

    fn options_ack(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        self.require_response(message)?;
        self.phase = RtspPhase::AwaitingCapabilityQuery;
        Ok(RtspTransition::ok(vec![], "receiver OPTIONS acknowledged", false))
    }

    fn capability_query(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        let cseq = self.expect_method(message, "GET_PARAMETER")?;
        self.phase = RtspPhase::AwaitingSelectedParameters;
        Ok(RtspTransition::ok(
            vec![self.response(cseq, CAPABILITIES.to_vec(), Vec::new())?],
            "capabilities returned",
            false,
        ))
    }

    fn selected_parameters(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        let cseq = self.expect_method(message, "SET_PARAMETER")?;
        let body = &message.body;
        let has_v1 = find_subslice(body, b"wfd_audio_codecs: AAC").is_some()
            && find_subslice(body, b"RTP/AVP/TCP").is_some();
        let has_v2 = find_subslice(body, b"wfd_audio_codecs_v2").is_some();
        if !(has_v1 || has_v2) {
            return Err(ProtocolError("source did not select an audio profile".into()));
        }
        self.phase = RtspPhase::AwaitingSetupTrigger;
        Ok(RtspTransition::ok(vec![self.response(cseq, Vec::new(), Vec::new())?], "selected parameters accepted", false))
    }

    fn setup_trigger(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        let cseq = self.expect_method(message, "SET_PARAMETER")?;
        if find_subslice(&message.body, b"wfd_trigger_method: SETUP").is_none() {
            return Err(ProtocolError("SET_PARAMETER did not contain the SETUP trigger".into()));
        }
        let target = format!("rtsp://{}/wfd1.0/streamid=0", self.source_address);
        let mut headers = vec![
            ("CSeq".to_string(), "2".to_string()),
            ("Transport".to_string(), "RTP/AVP/TCP;interleaved=0-1".to_string()),
        ];
        if let Some((image_port, multi_port)) = self.data_ports {
            headers.push((
                "MultiPort".into(),
                format!("image_port={image_port};multi_port={multi_port}"),
            ));
        }
        let setup = RtspMessage::new(format!("SETUP {target} RTSP/1.0"), headers, Vec::new());
        self.phase = RtspPhase::AwaitingSetupAck;
        Ok(RtspTransition::ok(
            vec![self.response(cseq, Vec::new(), Vec::new())?, encode_rtsp(&setup)?],
            "SETUP requested",
            false,
        ))
    }

    /// Ready 态收到的迟到我方请求响应：若带 `Session` 头则补绑会话 id。
    ///
    /// 场景（P13 组播副成员实测）：手机对副成员的时序是 SETUP 触发 → 我方
    /// SETUP → 手机 TIME_OFFSET 与 200 OK 几乎同时到达，TIME_OFFSET 先进
    /// Ready，随后 200 OK 落入 Ready 态。此前直接忽略导致 `session_id` 恒为
    /// `None`，手机随即 TEARDOWN、媒体流断（pes_completed=99 后停发）。
    fn late_response(&mut self, message: &RtspMessage) -> RtspTransition {
        if let Some(session_header) = message.header("Session") {
            let session_id = session_header.split(';').next().unwrap_or("").trim();
            if !session_id.is_empty() && session_id.bytes().all(|b| b.is_ascii_digit()) {
                if self.session_id.is_none() {
                    self.session_id = Some(session_id.to_string());
                    log::info!("WFD 迟到响应补绑会话: {session_id}");
                }
                return RtspTransition::ok(vec![], "late response session absorbed", false);
            }
        }
        RtspTransition::ok(vec![], "late response ignored", false)
    }

    fn setup_ack(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        self.require_response(message)?;
        let session_header = message
            .header("Session")
            .ok_or_else(|| ProtocolError("SETUP response omitted Session".into()))?;
        let session_id = session_header.split(';').next().unwrap_or("").trim();
        if session_id.is_empty() || !session_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ProtocolError("SETUP Session is not decimal".into()));
        }
        self.session_id = Some(session_id.to_string());
        // FusionPlay 验证流程：SETUP ACK 后即就绪，不主动发 PLAY。
        self.phase = RtspPhase::Ready;
        Ok(RtspTransition::ok(vec![], "WFD session ready", true))
    }

    fn play_ack(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        self.require_response(message)?;
        self.phase = RtspPhase::AwaitingTimeOffset;
        Ok(RtspTransition::ok(vec![], "PLAY acknowledged", false))
    }

    fn time_offset(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        let cseq = self.expect_method(message, "TIME_OFFSET")?;
        let value_us = self.parse_time_offset(message)?;
        self.time_offset_us = Some(value_us);
        self.commit_group_offset(value_us, CommitKind::Initial, 0);
        let mut writes = vec![self.response(cseq, Vec::new(), Vec::new())?];
        // 手机切换投送目标时会跳过 SETUP（复用上一会话的 RTP 绑定），
        // 导致新连接的媒体 socket 收不到数据（pes_completed=0 → ffmpeg 退出）。
        // 这里补发一次 SETUP，把 RTP 重新绑定到当前连接。
        if self.session_id.is_none() {
            if let Some((image_port, multi_port)) = self.data_ports {
                let target = format!("rtsp://{}/wfd1.0/streamid=0", self.source_address);
                let headers = vec![
                    ("CSeq".to_string(), cseq.wrapping_add(1).to_string()),
                    ("Transport".to_string(), "RTP/AVP/TCP;interleaved=0-1".to_string()),
                    (
                        "MultiPort".into(),
                        format!("image_port={image_port};multi_port={multi_port}"),
                    ),
                ];
                let setup = RtspMessage::new(format!("SETUP {target} RTSP/1.0"), headers, Vec::new());
                writes.push(encode_rtsp(&setup)?);
                log::info!("WFD 补发 SETUP（手机复用会话、未重新绑定 RTP）");
            }
        }
        self.phase = RtspPhase::Ready;
        Ok(RtspTransition::ok(writes, "WFD session ready", true))
    }

    fn ready_request(&mut self, message: &RtspMessage) -> Result<RtspTransition, ProtocolError> {
        let method = message.start_line.split(' ').next().unwrap_or("");
        let cseq = message.cseq()?;
        if find_subslice(&message.body, b"wfd_trigger_method: TEARDOWN").is_some() {
            self.phase = RtspPhase::Stopped;
            return Ok(RtspTransition::ok(vec![self.response(cseq, Vec::new(), Vec::new())?], "TEARDOWN acknowledged", false));
        }
        match method {
            "OPTIONS" | "GET_PARAMETER" | "SET_PARAMETER" => Ok(RtspTransition::ok(
                vec![self.response(cseq, Vec::new(), Vec::new())?],
                "keepalive acknowledged",
                true,
            )),
            "TIME_OFFSET" => {
                let value_us = self.parse_time_offset(message)?;
                self.time_offset_us = Some(value_us);
                self.commit_group_offset(value_us, CommitKind::TransportRecovery, 0);
                Ok(RtspTransition::ok(vec![self.response(cseq, Vec::new(), Vec::new())?], "time offset accepted", true))
            }
            "VIDEO_LATENCY" => Ok(RtspTransition::ok(vec![], "VIDEO_LATENCY observed", true)),
            "PAUSE" | "PLAY" => {
                self.bump_group(method);
                Ok(RtspTransition::ok(
                    vec![self.response(cseq, Vec::new(), Vec::new())?],
                    "playback control acknowledged",
                    true,
                ))
            }
            "TEARDOWN" => {
                self.phase = RtspPhase::Stopped;
                Ok(RtspTransition::ok(vec![self.response(cseq, Vec::new(), Vec::new())?], "TEARDOWN acknowledged", false))
            }
            other => Err(ProtocolError(format!("unsupported ready-state RTSP method {other}"))),
        }
    }

    fn parse_time_offset(&self, message: &RtspMessage) -> Result<i64, ProtocolError> {
        message
            .header("TimeOffset")
            .unwrap_or("")
            .parse::<i64>()
            .map_err(|_| ProtocolError("TIME_OFFSET omitted a numeric TimeOffset".into()))
    }

    fn response(
        &self,
        cseq: i64,
        body: Vec<u8>,
        extra: Vec<(String, String)>,
    ) -> Result<Vec<u8>, ProtocolError> {
        let mut headers = vec![("CSeq".to_string(), cseq.to_string())];
        if !body.is_empty() {
            headers.push(("Content-Type".into(), "text/parameters".into()));
        }
        if let Some(session) = &self.session_id {
            if cseq != 1 && cseq != 2 {
                headers.push(("Session".into(), session.clone()));
            }
        }
        for (name, value) in extra {
            if let Some(slot) = headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&name)) {
                slot.1 = value;
            } else {
                headers.push((name, value));
            }
        }
        encode_rtsp(&RtspMessage::new("RTSP/1.0 200 OK", headers, body))
    }

    /// 只校验请求方法，返回手机实际使用的 CSeq（不再假定它从 1 开始）。
    ///
    /// 硬编码 CSeq 会在「切换投送目标」时失败：手机会沿用上一条 WFD 会话的
    /// CSeq 计数（实测切到第二台虚拟音箱时首个 OPTIONS 已是 CSeq 6），
    /// 于是新会话误判为握手失败（`expected OPTIONS CSeq 1`）。
    fn expect_method(&self, message: &RtspMessage, method: &str) -> Result<i64, ProtocolError> {
        let expected = format!("{method} ");
        if !message.start_line.starts_with(&expected) {
            return Err(ProtocolError(format!(
                "expected {method} request, got: {}",
                message.start_line
            )));
        }
        message.cseq()
    }

    /// 只校验状态行 200。
    ///
    /// 手机切换投送目标时，对**我方发起**的 OPTIONS/SETUP 也会回显延续的 CSeq
    /// （实测 SETUP 的响应不是 CSeq 2），严格比对会误判握手失败。
    /// 本状态机按 phase 串行推进，收到 200 即视为当前步骤的确认。
    fn require_response(&self, message: &RtspMessage) -> Result<(), ProtocolError> {
        if !message.start_line.starts_with("RTSP/1.0 200") {
            return Err(ProtocolError(format!(
                "expected RTSP 200, got: {}",
                message.start_line
            )));
        }
        Ok(())
    }
}

impl Drop for ReceiverRtspSession {
    fn drop(&mut self) {
        // P13：校时服务随会话存活，会话结束必须停掉，避免端口泄漏。
        if let Some(task) = self.timer_task.take() {
            task.abort();
        }
    }
}
