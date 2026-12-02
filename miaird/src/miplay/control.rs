//! MiPlay legacy-clear 控制会话状态机（移植自 src/miair_play/miplay/control.py）。
//!
//! 顺序硬约束：legacy 认证后先发明文 NOTIFY 5/6/7，再进 Safety；SafetyAuthAck
//! 互信完成后立刻补加密空 mediaInfoEx，否则 HyperOS 不装元数据回调。

use super::protocol::{
    encode_command, encode_device_info, encode_notify_scalar, encode_scalar,
    legacy_challenge_response, opack_decode_fields, Command, CommandFrame, OpenDeviceRequest,
    ProtocolError, EMPTY_MEDIA_INFO_EX,
};
use super::safety::ModernSafetyReceiver;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlPhase {
    Created,
    AwaitingAuth,
    Ready,
    Opened,
    Stopped,
}

pub struct ControlResult {
    pub accepted: bool,
    pub writes: Vec<Vec<u8>>,
    pub reason: String,
    pub open_request: Option<OpenDeviceRequest>,
}

impl ControlResult {
    fn ok(writes: Vec<Vec<u8>>, reason: &str) -> Self {
        Self { accepted: true, writes, reason: reason.into(), open_request: None }
    }
    fn stop(reason: &str) -> Self {
        Self { accepted: false, writes: vec![], reason: reason.into(), open_request: None }
    }
}

#[derive(Default, Clone)]
pub struct MirrorKeyState {
    pub auth_key: Option<String>,
    pub stream_key: Option<Vec<u8>>,
    pub stream_iv_ascii: Option<Vec<u8>>,
}

pub struct LegacyReceiverSession {
    challenge: Vec<u8>,
    challenge_sequence: u16,
    pub volume: u32,
    phase: ControlPhase,
    pub authenticated: bool,
    source_version: Option<String>,
    pub source_name: Option<String>,
    set_play_source_seen: bool,
    media_started: bool,
    notification_sequence: u16,
    local_endpoint: Option<(String, u16)>,
    peer_endpoint: Option<(String, u16)>,
    pub safety: Option<ModernSafetyReceiver>,
    pub device_id: String,
    pub device_type: String,
    pub model: String,
    /// WFD 任务在 OPEN 时取快照；SetMirrorKey 可能晚于/重试于 OPEN，故共享。
    pub mirror_key: Arc<Mutex<MirrorKeyState>>,
    pub last_open_request: Option<OpenDeviceRequest>,
    /// P9/S1-03+S1-04：每实例输出控制（音量/暂停/恢复/停止），tcp.rs 创建传入。
    pub output_ctl: crate::audio::OutputCtl,
}

impl LegacyReceiverSession {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        challenge: Vec<u8>,
        challenge_sequence: u16,
        local_endpoint: Option<(String, u16)>,
        peer_endpoint: Option<(String, u16)>,
        device_id: String,
        device_type: String,
        model: String,
        output_ctl: crate::audio::OutputCtl,
    ) -> Result<Self, ProtocolError> {
        if !(12..=17).contains(&challenge.len()) || !challenge.iter().all(|b| b.is_ascii_digit()) {
            return Err(ProtocolError("legacy challenge must be 12 to 17 ASCII digits".into()));
        }
        Ok(Self {
            challenge,
            challenge_sequence,
            volume: 38,
            phase: ControlPhase::Created,
            authenticated: false,
            source_version: None,
            source_name: None,
            set_play_source_seen: false,
            media_started: false,
            notification_sequence: 8,
            local_endpoint,
            peer_endpoint,
            safety: None,
            device_id,
            device_type,
            model,
            mirror_key: Arc::new(Mutex::new(MirrorKeyState::default())),
            last_open_request: None,
            output_ctl,
        })
    }

    pub fn start(&mut self) -> Result<Vec<Vec<u8>>, ProtocolError> {
        if self.phase != ControlPhase::Created {
            return Err(ProtocolError("control session already started".into()));
        }
        self.phase = ControlPhase::AwaitingAuth;
        Ok(vec![encode_command(Command::LegacyChallenge, self.challenge_sequence, &self.challenge)?])
    }

    pub fn process(&mut self, frame: &CommandFrame) -> ControlResult {
        if self.phase == ControlPhase::Stopped {
            return ControlResult::stop("control session is stopped");
        }
        let cmd = frame.command;
        if cmd == Command::SafetyInfo as u16 {
            return self.start_safety(frame);
        }
        if cmd == Command::SafetyAuth as u16 || cmd == Command::SafetyAuthAck as u16 {
            return self.process_safety(frame);
        }
        if cmd == Command::SafetyInfoAck as u16 {
            return ControlResult::stop("unexpected SafetyInfo acknowledgement");
        }
        if cmd == Command::SourceVersion as u16 {
            return self.source_version(frame);
        }
        if cmd == Command::LegacyChallengeAck as u16 {
            return self.authenticate(frame);
        }
        if !self.authenticated {
            return ControlResult::stop("authentication must complete before business commands");
        }
        if self.phase != ControlPhase::Ready && self.phase != ControlPhase::Opened {
            return ControlResult::stop("business command arrived in an invalid phase");
        }

        let mut frame = frame.clone();
        if let Some(safety) = self.safety.as_mut() {
            match safety.process(&frame) {
                Ok(decoded) => {
                    if let Some(pt) = decoded.plaintext {
                        frame = pt;
                    }
                }
                Err(e) => return ControlResult::stop(&e.to_string()),
            }
        }

        // MIAIR_CMD_TRACE=1：dump 每条控制命令（类型/seq/长度），用于对比真机
        // 接收器（电视）的命令流差异（默认关）。
        if std::env::var("MIAIR_CMD_TRACE").as_deref() == Ok("1") {
            log::info!(
                "MiPlay cmd 0x{:04X} seq={} len={}",
                frame.command,
                frame.sequence,
                frame.payload.len()
            );
        }
        let mut result = self.process_business(&frame);
        if result.accepted && self.safety.is_some() && !result.writes.is_empty() {
            match self.safety.as_mut().unwrap().wrap_writes(&result.writes) {
                Ok(w) => result.writes = w,
                Err(e) => return ControlResult::stop(&e.to_string()),
            }
        }
        result
    }

    fn process_business(&mut self, frame: &CommandFrame) -> ControlResult {
        // S1-02 容错：协议里未收录的命令号（固件/新 App 扩展）不再断连，
        // 记 warn 后静默忽略（不回包）。已收录但无实现的命令见下方 match 尾部。
        let Some(cmd) = Command::from_u16(frame.command) else {
            log::warn!("忽略未知 MiPlay 命令 0x{:04x} seq={}", frame.command, frame.sequence);
            return ControlResult::ok(vec![], "unknown command ignored");
        };
        match cmd {
            Command::GetPosition => {
                // 0x0010 GetPosition：手机查询播放进度。无进度源时回安全标量 0
                // （\x00 + u32BE(0)，同 encode_scalar 格式），避免手机侧等待超时。
                log::debug!("MiPlay GetPosition：无进度源，回 0");
                self.ack(Command::GetPositionAck, frame.sequence, &encode_scalar(0))
            }
            Command::AddMirror => {
                // 0x002E AddMirror：未实现多路镜像，回拒绝标量（同格式，值 0）。
                log::info!("MiPlay AddMirror：未实现，回拒绝标量 0");
                self.ack(Command::AddMirrorAck, frame.sequence, &encode_scalar(0))
            }
            Command::GetDeviceInfo => self.get_device_info(frame),
            Command::SetLocalDeviceInfo => self.set_local_device_info(frame),
            Command::SourceCapabilityUpdate => ControlResult::ok(vec![], "source capability update observed"),
            Command::GetMirrorMode => self.empty_query_ack(frame, Command::GetMirrorModeAck, &encode_scalar(1)),
            Command::GetVolume => self.empty_query_ack(frame, Command::GetVolumeAck, &encode_scalar(self.volume)),
            Command::SetVolume => self.set_volume(frame),
            Command::GetState => self.get_state(frame),
            Command::GetMediaInfo => self.empty_query_ack(frame, Command::GetMediaInfoAck, b""),
            Command::Heartbeat => self.empty_query_ack(frame, Command::HeartbeatAck, b""),
            Command::SetPlaySource => self.set_play_source(frame),
            Command::Open => self.open(frame),
            Command::SetMediaInfo => self.set_media_info(frame),
            Command::Pause => {
                // P9/S1-03：暂停落到音频（停送帧 + AP2 立即静音），不再只回 ACK。
                // 真机发现：MIUI 投送建立时会在首帧媒体之前发一次 Pause 且之后
                // 不发 Resume——若不门控会导致「手机在播、音箱无声」。媒体未开始
                // 时只回 ACK 不落暂停。
                if self.media_started {
                    self.output_ctl.pause();
                    log::info!("MiPlay Pause → 输出暂停（{:?}）", self.peer_endpoint);
                    // P13 §8.3：Pause 是组广播命令族——同组其他成员（同手机 IP）
                    // 一并暂停，否则手机只恢复一路时其余成员永远停在暂停态。
                    if let Some((ip, _)) = self.peer_endpoint.as_ref() {
                        super::group::broadcast_control(ip, true, None);
                    }
                } else {
                    log::info!("MiPlay Pause（媒体未开始，忽略）");
                }
                self.ack(Command::PauseAck, frame.sequence, b"")
            }
            Command::Resume => {
                if self.media_started {
                    self.output_ctl.resume();
                    log::info!("MiPlay Resume → 输出恢复（{:?}）", self.peer_endpoint);
                    // P13 §8.3：Resume 同样组广播（真机验证手机只恢复一路会话）。
                    if let Some((ip, _)) = self.peer_endpoint.as_ref() {
                        super::group::broadcast_control(ip, false, None);
                    }
                } else {
                    log::info!("MiPlay Resume（媒体未开始，忽略）");
                }
                self.ack(Command::ResumeAck, frame.sequence, b"")
            }
            Command::Close => {
                // P9/S1-03：通知输出任务收尾（停止送帧/退出 raop_play），再停控制会话。
                self.output_ctl.stop();
                self.phase = ControlPhase::Stopped;
                log::info!("MiPlay Close → 输出收尾");
                ControlResult::ok(vec![], "source closed the session")
            }
            Command::SetMirrorKey => self.set_mirror_key(frame),
            Command::SetPosition => self.set_position(frame),
            Command::SetMediaState => self.ack(Command::SetMediaStateAck, frame.sequence, b""),
            // S1-02：其余已收录但无实现的命令（ACK 回显等）：记录后忽略，
            // 不回包不断连。
            _ => {
                log::warn!(
                    "忽略未实现 MiPlay 命令 0x{:04x} seq={}",
                    frame.command,
                    frame.sequence
                );
                ControlResult::ok(vec![], "unimplemented command ignored")
            }
        }
    }

    fn start_safety(&mut self, frame: &CommandFrame) -> ControlResult {
        if !self.authenticated {
            return ControlResult::stop("SafetyInfo arrived before legacy authentication");
        }
        if self.safety.is_some() {
            return ControlResult::stop("duplicate SafetyInfo offer");
        }
        let (Some(local), Some(peer)) = (self.local_endpoint.clone(), self.peer_endpoint.clone()) else {
            return ControlResult::stop("modern Safety protocol requires TCP endpoint context");
        };
        let mut safety = match ModernSafetyReceiver::new((&local.0, local.1), (&peer.0, peer.1)) {
            Ok(s) => s,
            Err(e) => return ControlResult::stop(&e.to_string()),
        };
        match safety.accept_info(frame) {
            Ok(result) => {
                self.safety = Some(safety);
                ControlResult::ok(result.writes, "SafetyInfo negotiated")
            }
            Err(e) => ControlResult::stop(&e.to_string()),
        }
    }

    fn process_safety(&mut self, frame: &CommandFrame) -> ControlResult {
        let was_auth_ack = frame.command == Command::SafetyAuthAck as u16;
        let already_ready = match self.safety.as_ref() {
            Some(s) => s.mutual_auth_complete(),
            None => return ControlResult::stop("SafetyAuth arrived before SafetyInfo"),
        };
        let result = match self.safety.as_mut().unwrap().process(frame) {
            Ok(r) => r,
            Err(e) => return ControlResult::stop(&e.to_string()),
        };
        let mut writes = result.writes;
        let phase = self.safety.as_ref().unwrap().phase.clone();
        let now_ready = self.safety.as_ref().unwrap().mutual_auth_complete();
        if was_auth_ack && !already_ready && now_ready {
            writes.extend(self.safety_notify());
        }
        ControlResult::ok(writes, &phase)
    }

    fn source_version(&mut self, frame: &CommandFrame) -> ControlResult {
        if self.source_version.is_some() {
            return ControlResult::stop("duplicate source version");
        }
        if frame.payload.last() != Some(&0) {
            return ControlResult::stop("source version is not NUL terminated");
        }
        let Ok(text) = std::str::from_utf8(&frame.payload[..frame.payload.len() - 1]) else {
            return ControlResult::stop("source version is not ASCII");
        };
        self.source_version = Some(text.to_string());
        // P9/S2-05：ACK 版本可配（默认仍是真机实测 2.1.5091615；不同固件年代
        // 音箱可能校验版本区间，可 MIAIR_SOURCE_VERSION 覆盖）。
        let ack_version = std::env::var("MIAIR_SOURCE_VERSION")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "2.1.5091615".into());
        let mut ack = ack_version.into_bytes();
        ack.push(0);
        match encode_command(Command::SourceVersionAck, frame.sequence, &ack) {
            Ok(w) => ControlResult::ok(vec![w], "source version acknowledged"),
            Err(e) => ControlResult::stop(&e.to_string()),
        }
    }

    fn authenticate(&mut self, frame: &CommandFrame) -> ControlResult {
        if self.authenticated {
            return ControlResult::stop("duplicate legacy authentication");
        }
        let expected = legacy_challenge_response(&self.challenge);
        if frame.sequence != self.challenge_sequence || frame.payload != expected {
            return ControlResult::stop("legacy authentication failed");
        }
        self.authenticated = true;
        self.phase = ControlPhase::Ready;
        let writes = vec![
            encode_command(Command::Notify, 5, &encode_notify_scalar("mode", 2).unwrap()),
            encode_command(Command::Notify, 6, &EMPTY_MEDIA_INFO_EX),
            encode_command(Command::Notify, 7, &encode_notify_scalar("state", 0).unwrap()),
        ];
        if writes.iter().any(|w| w.is_err()) {
            return ControlResult::stop("notify encode failed");
        }
        ControlResult::ok(writes.into_iter().map(|w| w.unwrap()).collect(), "legacy authentication verified")
    }

    /// 手机告知当前播放位置（毫秒）。payload 格式未定，宽松解析：JSON 字段 →
    /// OPACK 字段 → 大端标量。解析到即重锚 WebUI 进度（从实际位置继续走墙钟），
    /// 解析不到则原样记录 payload 供校准。
    fn set_position(&mut self, frame: &CommandFrame) -> ControlResult {
        let payload = &frame.payload;
        let mut ms: Option<u64> = None;
        if payload.first() == Some(&b'{') {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(payload) {
                for key in ["position", "mPosition", "positionMs", "mPositionMs", "progress"] {
                    if let Some(n) = value.get(key).and_then(|x| x.as_u64()) {
                        ms = Some(n);
                        break;
                    }
                }
            }
        }
        if ms.is_none() {
            for (key, _kind, value) in opack_decode_fields(payload) {
                if matches!(key.as_str(), "position" | "mPosition" | "progress") {
                    if let Some(text) = opack_scalar(&value) {
                        ms = text.trim().parse().ok();
                    }
                    if ms.is_none() && !value.is_empty() && value.len() <= 8 {
                        let mut buf = [0u8; 8];
                        buf[8 - value.len()..].copy_from_slice(&value);
                        ms = Some(u64::from_be_bytes(buf));
                    }
                    if ms.is_some() {
                        break;
                    }
                }
            }
        }
        if ms.is_none() && (payload.len() == 4 || payload.len() == 8) {
            let mut buf = [0u8; 8];
            buf[8 - payload.len()..].copy_from_slice(payload);
            ms = Some(u64::from_be_bytes(buf));
        }
        log::info!(
            "MiPlay SetPosition: payload({}B) hex={} 解析ms={:?}",
            payload.len(),
            payload.iter().map(|b| format!("{b:02X}")).collect::<String>(),
            ms
        );
        if let Some(ms_value) = ms {
            crate::web::set_media_position(ms_value / 1000);
        }
        self.ack(Command::SetPositionAck, frame.sequence, b"")
    }

    fn get_device_info(&mut self, frame: &CommandFrame) -> ControlResult {
        if !frame.payload.is_empty() {
            return ControlResult::stop("getDeviceInfo payload must be empty");
        }
        let fields: Vec<(String, String)> = [
            ("alonePlayCapacity", "0"),
            ("canAlonePlayCtrl", "1"),
            ("canHeadsetCtrl", "0"),
            ("canRevCtrl", "1"),
            ("channel", ""),
            ("deviceId", self.device_id.as_str()),
            ("deviceType", self.device_type.as_str()),
            ("model", self.model.as_str()),
            // need 字段随 deviceType 一起可配（实验矩阵用；电视端实测 type=2
            // + 两 need=1 时手机附带 mArt 位图与歌词，type=4 时恒为空）。
            (
                "needAblum",
                std::env::var("MIAIR_NEED_ALBUM").as_deref().unwrap_or("1"),
            ),
            (
                "needLrc",
                // S2-06：needLrc 默认 0（不声明歌词能力，避免手机下发歌词载荷
                // 进未见过的字段）；显式 env MIAIR_NEED_LRC=1 才恢复声明 1。
                if std::env::var("MIAIR_NEED_LRC").as_deref() == Ok("1") {
                    "1"
                } else {
                    "0"
                },
            ),
            ("needPos", "1"),
            ("romVersion", ""),
            ("support", "audio"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        match encode_device_info(&fields) {
            Ok(payload) => self.ack(Command::GetDeviceInfoAck, frame.sequence, &payload),
            Err(e) => ControlResult::stop(&e.to_string()),
        }
    }

    fn set_local_device_info(&mut self, frame: &CommandFrame) -> ControlResult {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&frame.payload) else {
            return ControlResult::stop("setLocalDeviceInfo payload is not JSON");
        };
        if !value.is_object() {
            return ControlResult::stop("setLocalDeviceInfo payload is not an object");
        }
        if let Some(name) = value.get("sourceName").and_then(|v| v.as_str()) {
            if !name.is_empty() {
                self.source_name = Some(name.chars().take(120).collect());
            }
        }
        self.ack(Command::SetLocalDeviceInfoAck, frame.sequence, b"")
    }

    fn set_volume(&mut self, frame: &CommandFrame) -> ControlResult {
        if frame.payload.len() != 4 {
            return ControlResult::stop("setVolume payload must be a four-byte integer");
        }
        let volume = u32::from_be_bytes([frame.payload[0], frame.payload[1], frame.payload[2], frame.payload[3]]);
        if volume > 100 {
            return ControlResult::stop("volume out of range");
        }
        self.volume = volume;
        // 同步到本实例输出任务（SET_PARAMETER volume），手机音量键控制对应音箱。
        self.output_ctl.set_volume(volume);
        // 供 WebUI nowPlaying.volume 显示真实值（替代前端硬编码的 80% 假音量条）。
        crate::web::set_volume_percent(volume);
        log::info!("MiPlay SetVolume: {volume}%");
        self.ack(Command::SetVolumeAck, frame.sequence, b"")
    }

    fn get_state(&mut self, frame: &CommandFrame) -> ControlResult {
        let state = if self.media_started || self.phase == ControlPhase::Opened { 2 } else { 3 };
        self.empty_query_ack(frame, Command::GetStateAck, &encode_scalar(state))
    }

    fn set_play_source(&mut self, frame: &CommandFrame) -> ControlResult {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&frame.payload) else {
            return ControlResult::stop("setPlaySource payload is not JSON");
        };
        if !value.is_object() {
            return ControlResult::stop("setPlaySource payload is not an object");
        }
        self.set_play_source_seen = true;
        self.ack(Command::SetPlaySourceAck, frame.sequence, b"")
    }

    fn set_mirror_key(&mut self, frame: &CommandFrame) -> ControlResult {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&frame.payload) else {
            return ControlResult::stop("setMirrorKey payload is not JSON");
        };
        if !value.is_object() {
            return ControlResult::stop("setMirrorKey payload is not an object");
        }
        let stream_key = value.get("streamKey").and_then(|v| v.as_str());
        let stream_iv = value.get("streamIV").and_then(|v| v.as_str());
        let auth_key = value.get("authKey").and_then(|v| v.as_str());
        {
            let mut keys = self.mirror_key.lock().unwrap_or_else(|e| e.into_inner());
            if let (Some(sk), Some(iv)) = (stream_key, stream_iv) {
                keys.stream_key = Some(sk.chars().take(16).collect::<String>().into_bytes());
                keys.stream_iv_ascii = Some(iv.chars().take(16).collect::<String>().into_bytes());
            }
            if let Some(ak) = auth_key {
                keys.auth_key = Some(ak.to_string());
            }
        }
        // 与 Python control.py 的日志逐字段对齐：裸值输出，缺失时打印 None，
        // 便于两轨日志直接 diff（勿改回 {:?}，那会带 Some("…") 包装）。
        log::info!(
            "SetMirrorKey 解析: streamKey={} streamIV={} authKey={}",
            stream_key.unwrap_or("None"),
            stream_iv.unwrap_or("None"),
            auth_key.unwrap_or("None"),
        );
        self.ack(Command::SetMirrorKeyAck, frame.sequence, b"\x00")
    }

    fn open(&mut self, frame: &CommandFrame) -> ControlResult {
        // S1-02：Open 先于 setPlaySource 到达（部分手机 App 顺序不定）不再 stop
        // 整条连接——warn 后放行，交由后续 SetPlaySource/SetMirrorKey 补齐状态。
        if !self.set_play_source_seen && self.safety.is_none() {
            log::warn!("Open arrived before setPlaySource（放行继续，不终止连接）");
        }
        let request = match OpenDeviceRequest::parse(&frame.payload, self.safety.is_some()) {
            Ok(r) => r,
            Err(e) => return ControlResult::stop(&e.to_string()),
        };
        self.phase = ControlPhase::Opened;
        self.last_open_request = Some(request.clone());
        let seq = self.notification_sequence;
        match encode_command(Command::Notify, seq, &EMPTY_MEDIA_INFO_EX) {
            Ok(w) => ControlResult { accepted: true, writes: vec![w], reason: "WFD source endpoint accepted".into(), open_request: Some(request) },
            Err(e) => ControlResult::stop(&e.to_string()),
        }
    }

    fn set_media_info(&mut self, frame: &CommandFrame) -> ControlResult {
        let payload = &frame.payload;
        let mut pairs: Vec<(String, String)> = Vec::new();
        if payload.first() == Some(&b'{') || payload.first() == Some(&b'[') {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(payload) else {
                return ControlResult::stop("setMediaInfo payload is not JSON");
            };
            let Some(object) = value.as_object() else {
                return ControlResult::stop("setMediaInfo payload is not an object");
            };
            for (key, value) in object {
                if let Some(text) = json_scalar(value) {
                    pairs.push((key.clone(), text));
                }
            }
            // deviceType=2（带屏设备）时手机附带 mArt：内嵌封面位图的 Base64
            // （实测 WebP，约 8KB）。解码直接进 artwork 通道，WebUI 与 AirPlay
            // 接收端同步显示——不占用 mCoverUrl（手机从不在妙播通道给 URL）。
            if let Some(art_b64) = object
                .get("mArt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                use base64::Engine as _;
                // 真机实测：MiPlay 的 mArt 是**按行折行**的 Base64（每 76 字符
                // 插一个 `\n`），标准解码器会报 `Invalid symbol 10, offset 76`。
                // 必须先剥掉所有空白再解码，否则封面永远解码失败。
                let cleaned: String = art_b64
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                match base64::engine::general_purpose::STANDARD.decode(cleaned) {
                    Ok(bytes) => crate::artwork::submit_bytes(bytes),
                    Err(e) => log::debug!("mArt base64 解码失败: {e}"),
                }
            }
        } else {
            let fields = opack_decode_fields(payload);
            if fields.is_empty() {
                return ControlResult::stop("setMediaInfo payload is not OPack fields");
            }
            for (key, _kind, value) in fields {
                if let Some(text) = opack_scalar(&value) {
                    pairs.push((key, text));
                }
            }
        }
        // 字段名随 App / 系统版本变化，只记录键名集合（不记值，避免把听歌内容写进日志），
        // 真机首次投送据此确认实际字段，再收紧映射表。
        log::info!(
            "MiPlay SetMediaInfo 字段: {:?}",
            pairs
                .iter()
                .map(|(key, value)| format!("{key}({})", value.len()))
                .collect::<Vec<_>>()
        );
        // MIAIR_DUMP_MEDIA=1：dump 原始载荷（TLV type/len + hex），用于排查
        // 「手机是否用二进制类型塞了封面」这类解析层疑问（默认关）。
        if std::env::var("MIAIR_DUMP_MEDIA").as_deref() == Ok("1") {
            log::info!(
                "SetMediaInfo payload({}B): {}",
                payload.len(),
                payload.iter().map(|b| format!("{b:02X}")).collect::<String>()
            );
        }
        let info = media_info_from_pairs(&pairs);
        if info.is_meaningful() {
            // 封面单独走 artwork 模块：手机 URL 由服务端取回后同时供 WebUI 与
            // AirPlay 接收端使用（浏览器/接收端都直连不到手机侧地址）。
            if !info.cover_url.is_empty() {
                crate::artwork::submit(&info.cover_url);
            }
            crate::web::set_media_info(info);
        }
        self.ack(Command::SetMediaInfoAck, frame.sequence, b"")
    }

    pub fn safety_notify(&mut self) -> Vec<Vec<u8>> {
        let seq = self.notification_sequence;
        self.notification_sequence = self.notification_sequence.wrapping_add(1);
        let write = match encode_command(Command::Notify, seq, &EMPTY_MEDIA_INFO_EX) {
            Ok(w) => w,
            Err(_) => return vec![],
        };
        if let Some(safety) = self.safety.as_mut() {
            return safety.wrap_writes(&[write]).unwrap_or_default();
        }
        vec![write]
    }

    pub fn media_started(&mut self) -> Vec<Vec<u8>> {
        if self.phase != ControlPhase::Opened || self.media_started {
            return vec![];
        }
        self.media_started = true;
        let first = self.notify("first-audiopcm", 1);
        let state = self.notify("state", 2);
        let writes = vec![first, state];
        if let Some(safety) = self.safety.as_mut() {
            return safety.wrap_writes(&writes).unwrap_or_default();
        }
        writes
    }

    fn notify(&mut self, label: &str, value: u8) -> Vec<u8> {
        let seq = self.notification_sequence;
        self.notification_sequence = seq.wrapping_add(1);
        encode_command(Command::Notify, seq, &encode_notify_scalar(label, value).unwrap()).unwrap()
    }

    fn empty_query_ack(&mut self, frame: &CommandFrame, command: Command, payload: &[u8]) -> ControlResult {
        if !frame.payload.is_empty() {
            return ControlResult::stop(&format!("command 0x{:04x} payload must be empty", frame.command));
        }
        self.ack(command, frame.sequence, payload)
    }

    fn ack(&mut self, command: Command, sequence: u16, payload: &[u8]) -> ControlResult {
        match encode_command(command, sequence, payload) {
            Ok(w) => ControlResult::ok(vec![w], "acknowledged"),
            Err(e) => ControlResult::stop(&e.to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// SetMediaInfo(0x0012) 载荷 → 歌曲元数据
//
// 手机推送的是 JSON 对象或 OPack 字段序列，字段名随 App / MIUI 版本变化，
// 这里按候选名大小写不敏感匹配；缺哪个字段就留空，由上层逐字段回落。
// ---------------------------------------------------------------------------

fn json_scalar(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// OPack 值没有类型自描述：先按可打印 UTF-8，再按大端整数尝试。
fn opack_scalar(value: &[u8]) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(value) {
        if !text.is_empty() && text.chars().all(|c| !c.is_control()) {
            return Some(text.to_string());
        }
    }
    if value.len() <= 8 {
        let mut buf = [0u8; 8];
        buf[8 - value.len()..].copy_from_slice(value);
        return Some(u64::from_be_bytes(buf).to_string());
    }
    None
}

fn pick_field<'a>(pairs: &'a [(String, String)], names: &[&str]) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(key, _)| names.iter().any(|name| key.eq_ignore_ascii_case(name)))
        .map(|(_, value)| value.as_str())
}

/// 时长/位置解析：纯数字自适应毫秒或秒（>10000 视为毫秒），也接受 mm:ss / hh:mm:ss。
fn parse_seconds(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(raw) = text.parse::<u64>() {
        return Some(if raw > 10_000 { raw / 1000 } else { raw });
    }
    let parts: Vec<u64> = text
        .split(':')
        .filter_map(|part| part.trim().parse::<u64>().ok())
        .collect();
    match parts.len() {
        2 => Some(parts[0] * 60 + parts[1]),
        3 => Some(parts[0] * 3600 + parts[1] * 60 + parts[2]),
        _ => None,
    }
}

fn media_info_from_pairs(pairs: &[(String, String)]) -> crate::web::MediaInfo {
    // 2026-11-16 真机实测载荷键名：
    // ["mArtist","mAlbum","mTitle","mDuration","id","mCoverUrl","status","volume",
    //  "mExtension","mArt","mSourceName","mDeviceState"]
    // 带 `m` 前缀的排在前面；无前缀别名保留，兼容其它 App / 系统版本。
    const TITLE: &[&str] = &[
        "mTitle", "title", "songName", "song", "trackName", "track", "mediaTitle", "name",
        "displayName",
    ];
    const ARTIST: &[&str] = &["mArtist", "artist", "artistName", "singer", "author", "performer"];
    const ALBUM: &[&str] = &["mAlbum", "album", "albumName", "albumTitle"];
    // 实测 mSourceName 是「发送设备名」（如 "横塘的Mi 10 Pro"），不是音乐 App 名。
    const SOURCE: &[&str] = &["mSourceName", "sourceName", "appName", "source"];
    const COVER: &[&str] = &[
        "mCoverUrl", "coverUrl", "cover", "albumArtUrl", "artwork", "icon", "picUrl",
    ];
    // `mArt` 实测可能为空字符串，也可能是内联 base64 —— 作为封面的第二来源。
    const ART: &[&str] = &["mArt", "art", "artworkData"];
    const DURATION: &[&str] = &[
        "mDuration", "duration", "durationMs", "totalTime", "length", "mediaDuration", "total",
    ];
    const POSITION: &[&str] = &[
        "position", "positionMs", "currentTime", "playPosition", "pos", "startTime",
    ];

    crate::web::MediaInfo {
        title: pick_field(pairs, TITLE).unwrap_or_default().to_string(),
        artist: pick_field(pairs, ARTIST).unwrap_or_default().to_string(),
        album: pick_field(pairs, ALBUM).unwrap_or_default().to_string(),
        source_name: pick_field(pairs, SOURCE).unwrap_or_default().to_string(),
        cover_url: pick_field(pairs, COVER)
            .filter(|v| !v.is_empty())
            .or_else(|| pick_field(pairs, ART).filter(|v| !v.is_empty()))
            .unwrap_or_default()
            .to_string(),
        duration_secs: pick_field(pairs, DURATION).and_then(parse_seconds).unwrap_or(0),
        position_secs: pick_field(pairs, POSITION).and_then(parse_seconds).unwrap_or(0),
        updated: Some(std::time::Instant::now()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手机真机载荷的键名（2026-11-16 实测），值用占位数据。
    fn real_miui_pairs() -> Vec<(String, String)> {
        vec![
            ("mArtist".into(), "曹杨".into()),
            ("mAlbum".into(), "如诗一般的形容妳".into()),
            ("mTitle".into(), "如诗一般的形容妳".into()),
            ("mDuration".into(), "266000".into()),
            ("id".into(), "1234567".into()),
            ("mCoverUrl".into(), "http://example.invalid/cover.jpg".into()),
            ("status".into(), "2".into()),
            ("volume".into(), "10".into()),
            ("mExtension".into(), String::new()),
            ("mArt".into(), String::new()),
            ("mSourceName".into(), "小米音乐".into()),
            ("mDeviceState".into(), "1".into()),
        ]
    }

    #[test]
    fn parses_real_miui_media_info() {
        let info = media_info_from_pairs(&real_miui_pairs());
        assert_eq!(info.title, "如诗一般的形容妳");
        assert_eq!(info.artist, "曹杨");
        assert_eq!(info.album, "如诗一般的形容妳");
        assert_eq!(info.source_name, "小米音乐");
        assert_eq!(info.cover_url, "http://example.invalid/cover.jpg");
        // 266000ms → 266s
        assert_eq!(info.duration_secs, 266);
        assert!(info.is_meaningful());
    }

    #[test]
    fn falls_back_to_alias_field_names() {
        let pairs = vec![
            ("songName".to_string(), "A".to_string()),
            ("singer".to_string(), "B".to_string()),
            ("totalTime".to_string(), "04:26".to_string()),
        ];
        let info = media_info_from_pairs(&pairs);
        assert_eq!(info.title, "A");
        assert_eq!(info.artist, "B");
        assert_eq!(info.duration_secs, 266);
    }

    #[test]
    fn ignores_payload_without_song_fields() {
        let pairs = vec![
            ("id".to_string(), "1".to_string()),
            ("status".to_string(), "2".to_string()),
        ];
        let info = media_info_from_pairs(&pairs);
        assert!(!info.is_meaningful());
    }

    #[test]
    fn parses_seconds_in_ms_secs_and_clock_forms() {
        assert_eq!(parse_seconds("266000"), Some(266));
        assert_eq!(parse_seconds("266"), Some(266));
        assert_eq!(parse_seconds("04:26"), Some(266));
        assert_eq!(parse_seconds("1:02:03"), Some(3723));
        assert_eq!(parse_seconds(""), None);
        assert_eq!(parse_seconds("abc"), None);
    }

    #[test]
    fn decodes_opack_text_and_integer_values() {
        assert_eq!(opack_scalar("曹杨".as_bytes()), Some("曹杨".into()));
        // 4 字节整数按大端解析，不是当成 4 字符字符串
        assert_eq!(opack_scalar(&[0, 0, 0, 42]), Some("42".into()));
        assert_eq!(opack_scalar(&[]), None);
    }

    // S1-02：未知/未实现命令容错 + Open 前置放行。
    fn authenticated_session() -> LegacyReceiverSession {
        let challenge = b"123456789012".to_vec();
        let mut session = LegacyReceiverSession::new(challenge.clone(), 0, None, None, "5A50D40F".into(), "2".into(), "Android TV".into(), crate::audio::OutputCtl::new().0)
            .expect("session");
        session.start().expect("start");
        let ack = CommandFrame {
            command: Command::LegacyChallengeAck as u16,
            sequence: 0,
            payload: legacy_challenge_response(&challenge),
        };
        let result = session.process(&ack);
        assert!(result.accepted, "auth must pass: {}", result.reason);
        session
    }

    #[test]
    fn unknown_command_is_ignored_not_fatal() {
        let mut session = authenticated_session();
        let frame = CommandFrame { command: 0x0777, sequence: 42, payload: vec![1, 2, 3] };
        let result = session.process(&frame);
        assert!(result.accepted, "unknown command must not stop session: {}", result.reason);
        assert!(result.writes.is_empty(), "unknown command must not reply");
        // 连接仍可用：后续合法命令继续处理
        let hb = CommandFrame { command: Command::Heartbeat as u16, sequence: 43, payload: vec![] };
        assert!(session.process(&hb).accepted);
    }

    #[test]
    fn get_position_replies_zero_scalar() {
        let mut session = authenticated_session();
        let frame = CommandFrame { command: Command::GetPosition as u16, sequence: 7, payload: vec![] };
        let result = session.process(&frame);
        assert!(result.accepted);
        assert_eq!(result.writes.len(), 1);
        // 线帧由 encode_command 封装（'$' 起始）；断言 ack 命令号与 5 字节标量在场。
        let ack_cmd = Command::GetPositionAck as u16;
        assert!(result.writes[0].windows(2).any(|w| w == [(ack_cmd >> 8) as u8, (ack_cmd & 0xff) as u8]));
        // 标量应答：\x00 + u32BE(0)
        assert!(result.writes[0].windows(5).any(|w| w == [0u8, 0, 0, 0, 0]));
    }

    #[test]
    fn add_mirror_replies_reject_scalar() {
        let mut session = authenticated_session();
        let frame = CommandFrame { command: Command::AddMirror as u16, sequence: 8, payload: vec![] };
        let result = session.process(&frame);
        assert!(result.accepted);
        assert_eq!(result.writes.len(), 1);
        // 线帧由 encode_command 封装（'$' 起始）；断言 ack 命令号与拒绝标量在场。
        let ack_cmd = Command::AddMirrorAck as u16;
        assert!(result.writes[0].windows(2).any(|w| w == [(ack_cmd >> 8) as u8, (ack_cmd & 0xff) as u8]));
        assert!(result.writes[0].windows(5).any(|w| w == [0u8, 0, 0, 0, 0]));
    }

    #[test]
    fn open_before_set_play_source_is_allowed() {
        let mut session = authenticated_session();
        // legacy 无 Safety：payload 需带 NUL 终止；主机端口合法即可进入 Opened
        let frame = CommandFrame {
            command: Command::Open as u16,
            sequence: 9,
            payload: b"wfd://192.168.1.9:7236?mirrorMode=1\0".to_vec(),
        };
        let result = session.process(&frame);
        assert!(result.accepted, "Open 前置不得断连: {}", result.reason);
        assert_eq!(session.phase, ControlPhase::Opened);
    }
}