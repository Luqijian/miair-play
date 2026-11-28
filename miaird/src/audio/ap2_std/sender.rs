//! P12 S5：标准 AP2 audio-only 发送端编排（feature `ap2_std` 门控）。
//!
//! 实现设计稿 §3.4–§3.9 / 报告 02 §6 的 7 步配方：
//!   GET /info(qualifier) → [HAP pairing 已由 hap.rs 完成] → 加密 RTSP 全量
//!   → SETUP#1(session) → 连 eventPort → RECORD → SETUP#2(stream) → RTP → FLUSH/TEARDOWN
//!
//! 真机门（S0）当前受阻（无严格 AP2 接收端环境），因此本模块把**可离线验证的
//! 协议逻辑**（请求字节构造、响应解析、状态机转换、音频包封装）与**网络 I/O**
//! 分离：前者有单测覆盖并与 golden vector 对齐，后者是薄封装，待 S0 打通后
//! 用真机抓包校准。所有编排放实验特性门后，不影响默认构建。

use super::audio_aead::{build_rtp_header, seal_rtp};
use super::plist::{self, PlistValue};
use super::rtsp_crypto::{derive_control_keys, open_message, seal_message, KeyPair};

// ---------------------------------------------------------------------------
// 常量（设计稿 §4 / 报告 02 §5–§7，B）
// ---------------------------------------------------------------------------

/// HAP transient 默认 PIN（报告 02 §5.2，A）。
pub const HAP_PIN: &str = "3939";
/// realtime 音频 PT（报告 02 §7.1，A）。
pub const AUDIO_PT: u8 = 96;
/// 44100 Hz 时每 ALAC 帧采样数（报告 02 §7.2，B）。
pub const SPF: u32 = 352;
/// 未压缩 ALAC 帧的 PCM 字节数（352 × 2ch × 16bit）。
pub const ALAC_PCM_BYTES: usize = 1408;
/// ALAC 解码帧字节数（首字节实际 0x20，见 raop.rs golden vector）。
pub const ALAC_FRAME_BYTES: usize = 1412;
/// `audioFormat` 掩码：ALAC / 44100 / 16-bit / 2ch（报告 02 §4.2，B）。
pub const AUDIO_FORMAT_ALAC_44100_16_2: i64 = 0x4_0000;
/// RTP 时基（Hz）；timestamp 每帧 += SPF。
pub const CLOCK_RATE: u32 = 44_100;
/// 默认 RTSP 控制端口（接收端 mDNS 声明，报告 02 §3，B）。
pub const DEFAULT_RTSP_PORT: u16 = 7000;
/// 响应缓冲软上限提示（transport.rs 用；16× 即单次响应最多约 16 个满帧）。
pub const MAX_FRAME_HINT: usize = 1024;

// ---------------------------------------------------------------------------
// 状态机（设计稿 §4 Phase 枚举）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// GET /info 已回、加密通道就绪。
    Info,
    /// SETUP#1 会话体已发、eventPort 已确认（尚未连）。
    SetupSession,
    /// event TCP 已连、event 帧收发就绪。
    EventReady,
    /// RECORD 已回 200（必须在 stream SETUP 之前）。
    Recorded,
    /// SETUP#2 stream 已回、dataPort 已知。
    SetupStream,
    /// RTP 音频推送中。
    Streaming,
    /// FLUSH 已发（暂停保留流）。
    Flushed,
    /// TEARDOWN 已发（会话结束）。
    Torndown,
}

impl Phase {
    /// 合法转换校验（防止在错误阶段发错命令——设计稿 §3.6：顺序错 → RECORD 500/FLUSH 455）。
    pub fn can_advance(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Info, Self::SetupSession)
                | (Self::SetupSession, Self::EventReady)
                | (Self::EventReady, Self::Recorded)
                | (Self::Recorded, Self::SetupStream)
                | (Self::SetupStream, Self::Streaming)
                | (Self::Streaming, Self::Flushed)
                | (Self::Streaming, Self::Torndown)
                | (Self::Flushed, Self::Streaming)
                | (Self::Flushed, Self::Torndown)
        )
    }
}

// ---------------------------------------------------------------------------
// RTSP 请求/响应（纯逻辑，可单测）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtspRequest {
    pub method: String,
    pub uri: String,
    pub cseq: u32,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RtspRequest {
    /// 构造一条 RTSP/1.0 请求（自动带 CSeq；调用方按需追加其他头）。
    pub fn new(method: &str, uri: &str, cseq: u32) -> Self {
        Self {
            method: method.into(),
            uri: uri.into(),
            cseq,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn body(mut self, b: Vec<u8>, content_type: &str) -> Self {
        self.body = b;
        if !self.body.is_empty() {
            self.headers
                .push(("Content-Type".into(), content_type.into()));
            self.headers
                .push(("Content-Length".into(), self.body.len().to_string()));
        }
        self
    }

    /// 序列化为明文 RTSP 字节（交给 rtsp_crypto 加密后上线）。
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = format!(
            "{} {} RTSP/1.0\r\nCSeq: {}\r\n",
            self.method, self.uri, self.cseq
        )
        .into_bytes();
        for (k, v) in &self.headers {
            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&self.body);
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RtspResponse {
    pub status_code: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RtspResponse {
    /// 解析一条 RTSP 响应。
    ///
    /// **只对 header 段做 UTF-8 解码**：body 常为二进制 bplist00（dict marker 0xDx、
    /// Real 字节等），对整个响应做 from_utf8 必然失败（E2E 实测 step4 GET /info 触发）。
    pub fn parse(raw: &[u8]) -> Result<Self, String> {
        // 字节级定位 header 结束（\r\n\r\n），只把该段解码为 UTF-8。
        let head_end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|i| i + 4)
            .unwrap_or(raw.len());
        let head = std::str::from_utf8(&raw[..head_end])
            .map_err(|e| format!("RTSP 响应头非 UTF-8: {e}"))?;
        let text = head;
        let mut lines = text.split("\r\n");
        let status = lines.next().ok_or("缺少状态行")?;
        let mut parts = status.splitn(3, ' ');
        let proto = parts.next().unwrap_or("");
        if proto != "RTSP/1.0" {
            return Err(format!("非 RTSP/1.0 状态行: {proto:?}"));
        }
        let code: u16 = parts
            .next()
            .ok_or("缺少状态码")?
            .parse()
            .map_err(|_| format!("非法状态码: {status:?}"))?;
        let mut headers = Vec::new();
        for line in lines.by_ref() {
            if line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                headers.push((k.trim().into(), v.trim().into()));
            }
        }
        // body = header 之后的原始字节（可为二进制 bplist，不解码）。
        let body = raw.get(head_end..).unwrap_or_default().to_vec();
        Ok(Self {
            status_code: code,
            headers,
            body,
        })
    }

    pub fn get_header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

// ---------------------------------------------------------------------------
// 请求 body 构造（用 S4 plist 编码器）
// ---------------------------------------------------------------------------

/// `GET /info` 请求体：`{qualifier:["txtAirPlay"]}`（设计稿 §3.4，B）。
pub fn get_info_body() -> Vec<u8> {
    plist::to_bplist(&PlistValue::Dict(vec![(
        "qualifier".into(),
        PlistValue::Array(vec![PlistValue::Str("txtAirPlay".into())]),
    )]))
}

/// 从接收端 `GET /info` 响应解析 `initialVolume`（dB；设计稿 §3.4，B）。
/// 未知键一律忽略；解析失败返回明确错误（审计 S2-3：不得静默降级）。
pub fn parse_info_volume(body: &[u8]) -> Result<Option<f64>, String> {
    let v = plist::from_bplist(body)?;
    match plist::dict_get(&v, "initialVolume") {
        None => Ok(None),
        Some(PlistValue::Real(f)) => Ok(Some(*f)),
        Some(PlistValue::Int(i)) => Ok(Some(*i as f64)),
        Some(other) => Err(format!("initialVolume 类型异常: {other:?}")),
    }
}

/// SETUP#1 会话体字段（设计稿 §3.5，B）。
pub struct SessionSetupParams<'a> {
    pub device_id: &'a str,
    pub model: &'a str,
    pub name: &'a str,
    pub session_uuid: &'a str,
    pub group_uuid: &'a str,
    pub mac_address: &'a str,
    pub source_version: &'a str,
    pub eiv: [u8; 16],
}

/// 构造 SETUP#1 的 bplist body（`et=0` 省略 ekey，设计稿 §3.5）。
/// 默认 Ntp（保持 golden vector 兼容）；严格 AP2 接收端用
/// [`setup_session_body_timing`] 切到 PTP。
pub fn setup_session_body(p: &SessionSetupParams<'_>) -> Vec<u8> {
    setup_session_body_timing(p, "Ntp")
}

/// 可配置 `timingProtocol` 的 SETUP#1 body。
///
/// # S0 校准（2026-11-19）
/// 官方 `mikebrady/shairport-sync:5.6.3` 实测**拒绝 `timingProtocol:"Ntp"`**
/// （`ntp stream handling is not implemented!` → SETUP 501）。报告 02 §7.5
/// 亦指出 AP2 正确路径是 PTP（bit41）。因此严格 AP2 接收端须传 `"PTP"`。
///
/// # 待校准缺口
/// PTP 时 `timingPeerInfo`/`timingPeerList` 必填（报告 02 §6.3，A），
/// 其精确二进制格式（ID 是 UUID string 还是 16B data、Addresses 数组结构）
/// 待 p12-s0-env 抓包定案；本函数暂只切 `timingProtocol` 字符串，
/// 不臆造 timingPeerInfo 结构（避免编造）。
pub fn setup_session_body_timing(p: &SessionSetupParams<'_>, protocol: &str) -> Vec<u8> {
    use PlistValue::*;
    let entries = vec![
        ("deviceID".into(), Str(p.device_id.into())),
        ("model".into(), Str(p.model.into())),
        ("name".into(), Str(p.name.into())),
        ("osName".into(), Str("Linux".into())),
        ("sourceVersion".into(), Str(p.source_version.into())),
        ("sessionUUID".into(), Str(p.session_uuid.into())),
        ("groupUUID".into(), Str(p.group_uuid.into())),
        ("groupContainsGroupLeader".into(), Bool(true)),
        ("isMultiSelectAirPlay".into(), Bool(false)),
        ("senderSupportsRelay".into(), Bool(false)),
        ("macAddress".into(), Str(p.mac_address.into())),
        ("eiv".into(), Data(p.eiv.to_vec())),
        ("et".into(), Int(0)),
        ("timingProtocol".into(), Str(protocol.into())),
    ];
    plist::to_bplist(&Dict(entries))
}

/// 从 SETUP#1 响应解析 `eventPort`/`timingPort`（设计稿 §3.5，B）。
pub fn parse_setup_session_response(
    body: &[u8],
) -> Result<(Option<u16>, Option<u16>), String> {
    let v = plist::from_bplist(body)?;
    let event = plist::get_int(&v, "eventPort").and_then(|n| u16::try_from(n).ok());
    let timing = plist::get_int(&v, "timingPort").and_then(|n| u16::try_from(n).ok());
    Ok((event, timing))
}

/// SETUP#2 stream body（设计稿 §3.7，B）。`shk` 为 32B 音频 key（pairing secret 前 32B）。
pub fn setup_stream_body(shk: &[u8; 32], control_port: u16) -> Vec<u8> {
    use PlistValue::*;
    let stream = Dict(vec![
        ("type".into(), Int(AUDIO_PT as i64)),
        ("ct".into(), Int(2)), // ALAC
        ("audioFormat".into(), Int(AUDIO_FORMAT_ALAC_44100_16_2)),
        ("audioMode".into(), Str("default".into())),
        // shairport-sync 5.6.3 实测要求 `sr`（缺省时打日志
        // "No sample rate (sr) property found in setup" 且 player 线程不跑）；
        // pyatv airplayv2.py 同样始终带 sr:44100。
        ("sr".into(), Int(CLOCK_RATE as i64)),
        ("shk".into(), Data(shk.to_vec())),
        ("spf".into(), Int(SPF as i64)),
        ("isMedia".into(), Bool(true)),
        ("latencyMin".into(), Int(11_025)),
        ("latencyMax".into(), Int(88_200)),
        ("controlPort".into(), Int(control_port as i64)),
        ("supportsDynamicStreamID".into(), Bool(false)),
    ]);
    plist::to_bplist(&Dict(vec![
        ("streams".into(), Array(vec![stream])),
        ("eventPort".into(), Int(0)), // 占位：真实值由 SETUP#1 响应回填，见 sender 编排
    ]))
}

/// 从 SETUP#2 响应解析接收端回给的 `dataPort`/`controlPort`（禁止硬编码 7002/7003）。
pub fn parse_setup_stream_response(body: &[u8]) -> Result<(Option<u16>, Option<u16>), String> {
    let v = plist::from_bplist(body)?;
    let streams = match plist::dict_get(&v, "streams") {
        Some(PlistValue::Array(s)) if !s.is_empty() => s,
        _ => return Err("SETUP#2 响应无 streams[]".into()),
    };
    let s = &streams[0];
    let data = plist::get_int(s, "dataPort").and_then(|n| u16::try_from(n).ok());
    let control = plist::get_int(s, "controlPort").and_then(|n| u16::try_from(n).ok());
    Ok((data, control))
}

// ---------------------------------------------------------------------------
// 加密 RTSP 通道
// ---------------------------------------------------------------------------

/// 已配对会话的加密 RTSP 控制通道（设计稿 §3.3）。
/// CSeq 自增、方向 key 分离、counter 分离，全部封装在此。
pub struct EncryptedChannel {
    pub write: KeyPair, // C→S
    pub read: KeyPair,  // S→C
    cseq: u32,
}

impl EncryptedChannel {
    /// 由配对 EncryptionKey 派生 Control-Salt 双向 key。
    pub fn from_encryption_key(ek: &[u8]) -> Result<Self, String> {
        let (write, read) = derive_control_keys(ek, b"Control-Salt")?;
        Ok(Self {
            write,
            read,
            cseq: 1,
        })
    }

    pub fn next_cseq(&mut self) -> u32 {
        let n = self.cseq;
        self.cseq = self.cseq.wrapping_add(1);
        n
    }

    /// 把请求序列化 + 分片加密成待发送的帧列表。
    pub fn seal_request(&mut self, req: &RtspRequest) -> Result<Vec<Vec<u8>>, String> {
        seal_message(&mut self.write, &req.serialize())
    }

    /// 把收到的帧列表解密 + 解析为 RTSP 响应。
    pub fn open_response(&mut self, frames: &[Vec<u8>]) -> Result<RtspResponse, String> {
        let raw = open_message(&mut self.read, frames)?;
        RtspResponse::parse(&raw)
    }
}

// ---------------------------------------------------------------------------
// 音频 RTP 流
// ---------------------------------------------------------------------------

/// realtime 音频 RTP 发送状态（设计稿 §3.8）。
pub struct AudioStream {
    pub shk: [u8; 32],
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    nonce_tail: u64,
}

impl AudioStream {
    pub fn new(shk: [u8; 32], ssrc: u32) -> Self {
        Self {
            shk,
            seq: 0,
            timestamp: 0,
            ssrc,
            nonce_tail: 0,
        }
    }

    /// 把一个未压缩 ALAC 帧（1412B）封成加密 RTP 包。
    pub fn seal_alac(&mut self, alac_frame: &[u8]) -> Result<Vec<u8>, String> {
        let header = build_rtp_header(false, AUDIO_PT, self.seq, self.timestamp, self.ssrc);
        let packet = seal_rtp(&self.shk, &header, alac_frame, self.nonce_tail)?;
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(SPF);
        self.nonce_tail = self.nonce_tail.wrapping_add(1);
        Ok(packet)
    }
}

// ---------------------------------------------------------------------------
// 单测（纯逻辑，无需真机）
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_transitions_follow_fourteen_step_order() {
        assert!(Phase::Info.can_advance(Phase::SetupSession));
        assert!(Phase::SetupSession.can_advance(Phase::EventReady));
        assert!(Phase::EventReady.can_advance(Phase::Recorded));
        assert!(Phase::Recorded.can_advance(Phase::SetupStream));
        assert!(Phase::SetupStream.can_advance(Phase::Streaming));
        assert!(Phase::Streaming.can_advance(Phase::Flushed));
        assert!(Phase::Flushed.can_advance(Phase::Streaming));
        // 乱序禁止
        assert!(!Phase::Info.can_advance(Phase::Streaming));
        assert!(!Phase::EventReady.can_advance(Phase::SetupStream));
        assert!(!Phase::Torndown.can_advance(Phase::Streaming));
    }

    #[test]
    fn request_serialization_has_cseq_and_crlf() {
        let req = RtspRequest::new("GET", "/info", 7)
            .header("Content-Type", "application/x-plist")
            .body(vec![1, 2, 3], "application/x-plist");
        let raw = req.serialize();
        let s = String::from_utf8_lossy(&raw);
        assert!(s.starts_with("GET /info RTSP/1.0\r\nCSeq: 7\r\n"));
        assert!(s.contains("Content-Length: 3\r\n"));
        assert!(s.contains("\r\n\r\n"));
        assert_eq!(&raw[raw.len() - 3..], &[1, 2, 3]);
    }

    #[test]
    fn response_parse_and_header_lookup() {
        let raw = b"RTSP/1.0 200 OK\r\nCSeq: 7\r\nServer: AirPlay\r\n\r\nbody";
        let r = RtspResponse::parse(raw).unwrap();
        assert_eq!(r.status_code, 200);
        assert_eq!(r.get_header("cseq"), Some("7"));
        assert_eq!(r.body, b"body");
        assert!(RtspResponse::parse(b"HTTP/1.1 200 OK\r\n\r\n").is_err());
    }

    #[test]
    fn get_info_body_is_valid_plist() {
        let body = get_info_body();
        let v = plist::from_bplist(&body).unwrap();
        assert_eq!(
            plist::dict_get(&v, "qualifier"),
            Some(&PlistValue::Array(vec![PlistValue::Str(
                "txtAirPlay".into()
            )]))
        );
    }

    #[test]
    fn info_volume_parse() {
        // 用 plist::to_bplist 造 initialVolume = -120.0
        let body = plist::to_bplist(&PlistValue::Dict(vec![(
            "initialVolume".into(),
            PlistValue::Real(-120.0),
        )]));
        assert_eq!(parse_info_volume(&body).unwrap(), Some(-120.0));
        let empty = plist::to_bplist(&PlistValue::Dict(vec![]));
        assert_eq!(parse_info_volume(&empty).unwrap(), None);
    }

    #[test]
    fn setup_bodies_roundtrip_through_plist() {
        let p = SessionSetupParams {
            device_id: "AABBCCDDEEFF",
            model: "AirPlay2Sender",
            name: "P11Test",
            session_uuid: "E5D8A3F0-1234-4ABC-8DEF-112233445566",
            group_uuid: "00112233-4455-4677-899A-BBCCDDEEFF00",
            mac_address: "AA:BB:CC:DD:EE:FF",
            source_version: "400.328.2",
            eiv: [0u8; 16],
        };
        let body = setup_session_body(&p);
        let v = plist::from_bplist(&body).unwrap();
        assert_eq!(plist::get_str(&v, "deviceID"), Some("AABBCCDDEEFF"));
        assert_eq!(plist::get_int(&v, "et"), Some(0));

        let shk = [7u8; 32];
        let sb = setup_stream_body(&shk, 6003);
        let sv = plist::from_bplist(&sb).unwrap();
        assert_eq!(
            plist::dict_get(&sv, "streams").map(|x| matches!(x, PlistValue::Array(_))),
            Some(true)
        );
    }

    #[test]
    fn encrypted_channel_roundtrip() {
        const EK: &[u8] = b"test-encryption-key-0123456789abcdef";
        let mut ch = EncryptedChannel::from_encryption_key(EK).unwrap();
        assert_eq!(ch.next_cseq(), 1);
        assert_eq!(ch.next_cseq(), 2);
        let req = RtspRequest::new("GET", "/info", 2).body(get_info_body(), "application/x-plist");
        let frames = ch.seal_request(&req).unwrap();
        assert_eq!(frames.len(), 1); // 请求较短，单帧
        // 接收端用 Read 方向的 key 回包（对称方向约定，见 rtsp_crypto 澄清）。
        let read_key = super::super::rtsp_crypto::derive_key(
            EK,
            b"Control-Salt",
            b"Control-Read-Encryption-Key",
        ).unwrap();
        let mut server_write = KeyPair::from_key(read_key);
        let resp_frames = server_write.seal_frame(b"RTSP/1.0 200 OK\r\nCSeq: 2\r\n\r\n").unwrap();
        let resp = ch.open_response(&[resp_frames]).unwrap();
        assert_eq!(resp.status_code, 200);
        assert_eq!(resp.get_header("CSeq"), Some("2"));
    }

    #[test]
    fn audio_stream_seals_rtp_packets() {
        let mut a = AudioStream::new([9u8; 32], 0xDEADBEEF);
        let frame = vec![0x20u8; ALAC_FRAME_BYTES];
        let p1 = a.seal_alac(&frame).unwrap();
        let p2 = a.seal_alac(&frame).unwrap();
        assert_eq!(p1.len(), 12 + ALAC_FRAME_BYTES + 16 + 8);
        assert_eq!(p1[1], AUDIO_PT);
        assert_eq!(a.seq, 2);
        assert_eq!(a.timestamp, SPF * 2);
        // nonce_tail 逐包递增 → 两包不同
        assert_ne!(p1, p2);
        // 解密验证（用 super::audio_aead::open_rtp）
        let (h, pt) = super::super::audio_aead::open_rtp(&[9u8; 32], &p1).unwrap();
        assert_eq!(h[1], AUDIO_PT);
        assert_eq!(pt, frame);
    }
}
