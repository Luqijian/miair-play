//! P3：WFD RTSP 会话状态机单测（对照 `rtsp.py` 真机验证流程）。

use miaird::miplay::rtsp::{
    encode_rtsp, ReceiverRtspSession, RtspBuffer, RtspMessage, RtspPhase,
};

const AUTH_KEY: &str = "0123456789abcdef";
// HMAC-SHA256(AUTH_KEY, "live-challenge")，由 Python 侧独立计算，跨语言钉死。
const AUTH_MSG_ACK: &str = "e50fe9c3692b1124f7d1f4d620040a20e7f353c0b4329190252c1ac77431383e";

fn msg(start: &str, headers: Vec<(&str, &str)>, body: &[u8]) -> RtspMessage {
    RtspMessage::new(
        start,
        headers.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body.to_vec(),
    )
}

#[test]
fn rtsp_codec_roundtrip_and_incremental_feed() {
    let original = msg(
        "SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "4"), ("Content-Type", "text/parameters")],
        b"wfd_trigger_method: SETUP\r\n",
    );
    let wire = encode_rtsp(&original).unwrap();
    assert!(wire.ends_with(b"wfd_trigger_method: SETUP\r\n"));
    let text = String::from_utf8_lossy(&wire);
    assert!(text.contains(&format!("Content-Length: {}", original.body.len())));

    let mut parser = RtspBuffer::new();
    // 分两次喂入，验证增量缓冲。
    assert!(parser.feed(&wire[..10]).unwrap().is_empty());
    let parsed = parser.feed(&wire[10..]).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].start_line, original.start_line);
    assert_eq!(parsed[0].body, original.body);
    assert_eq!(parsed[0].header("cseq"), Some("4"));
    assert_eq!(parsed[0].cseq().unwrap(), 4);
}

#[test]
fn rtsp_parser_rejects_duplicate_headers_and_bad_length() {
    let mut parser = RtspBuffer::new();
    let dup = b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\nCSeq: 1\r\n\r\n";
    assert!(parser.feed(dup).is_err());
    let mut parser = RtspBuffer::new();
    let bad = b"OPTIONS * RTSP/1.0\r\nContent-Length: nope\r\n\r\n";
    assert!(parser.feed(bad).is_err());
}

#[test]
fn rtsp_handshake_reaches_ready_with_auth_and_multiport() {
    let mut session = ReceiverRtspSession::new(
        "192.168.50.166".into(),
        Some(AUTH_KEY.into()),
        Some((40000, 40001)),
    );
    assert_eq!(session.phase, RtspPhase::AwaitingSourceOptions);

    // 1) 手机 OPTIONS（带 authMsg 挑战）
    let t = session.process(&msg(
        "OPTIONS * RTSP/1.0",
        vec![("CSeq", "1"), ("authMsg", "live-challenge")],
        b"",
    ));
    assert!(t.accepted, "{}", t.reason);
    assert_eq!(t.writes.len(), 2);
    let response = String::from_utf8_lossy(&t.writes[0]);
    assert!(response.starts_with("RTSP/1.0 200 OK"));
    assert!(response.contains(&format!("authMsgAck: {AUTH_MSG_ACK}")));
    assert!(response.contains("authKeyType: 2"));
    assert!(response.contains("authAlgorithmVal: 4"));
    let receiver_options = String::from_utf8_lossy(&t.writes[1]);
    assert!(receiver_options.starts_with("OPTIONS * RTSP/1.0"));
    assert!(receiver_options.contains("authMsg: "));
    assert!(receiver_options.contains("Require: org.wfa.wfd1.0"));
    assert_eq!(session.phase, RtspPhase::AwaitingOptionsAck);

    // 2) 手机对我们 OPTIONS 的 200
    let t = session.process(&msg("RTSP/1.0 200 OK", vec![("CSeq", "1")], b""));
    assert!(t.accepted, "{}", t.reason);
    assert!(t.writes.is_empty());

    // 3) 能力查询：必须回 v2 codecs
    let t = session.process(&msg(
        "GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "2")],
        b"",
    ));
    assert!(t.accepted, "{}", t.reason);
    let capabilities = String::from_utf8_lossy(&t.writes[0]);
    assert!(capabilities.contains("wfd_audio_codecs_v2: 15 3 3"));
    assert!(capabilities.contains("wfd_video_formats: none"));

    // 4) 手机选定参数
    let t = session.process(&msg(
        "SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "3")],
        b"wfd_audio_codecs_v2: 1 1\r\n",
    ));
    assert!(t.accepted, "{}", t.reason);

    // 5) SETUP trigger：我方主动发 SETUP，带两条数据 socket 端口
    let t = session.process(&msg(
        "SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "4")],
        b"wfd_trigger_method: SETUP\r\n",
    ));
    assert!(t.accepted, "{}", t.reason);
    assert_eq!(t.writes.len(), 2);
    let setup = String::from_utf8_lossy(&t.writes[1]);
    assert!(setup.starts_with("SETUP rtsp://192.168.50.166/wfd1.0/streamid=0 RTSP/1.0"));
    assert!(setup.contains("MultiPort: image_port=40000;multi_port=40001"));
    assert!(setup.contains("Transport: RTP/AVP/TCP;interleaved=0-1"));

    // 6) SETUP ACK 后即 READY，不主动发 PLAY
    let t = session.process(&msg(
        "RTSP/1.0 200 OK",
        vec![("CSeq", "2"), ("Session", "123456;timeout=30")],
        b"",
    ));
    assert!(t.accepted, "{}", t.reason);
    assert!(t.ready);
    assert!(t.writes.is_empty());
    assert_eq!(session.phase, RtspPhase::Ready);

    // 7) READY 态 keepalive 必须回 200，且带 Session
    let t = session.process(&msg(
        "GET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "9")],
        b"",
    ));
    assert!(t.accepted, "{}", t.reason);
    assert!(t.ready);
    assert!(String::from_utf8_lossy(&t.writes[0]).contains("Session: 123456"));

    // 8) TEARDOWN trigger 以 SET_PARAMETER 形式到达，必须回 200
    let t = session.process(&msg(
        "SET_PARAMETER rtsp://localhost/wfd1.0 RTSP/1.0",
        vec![("CSeq", "10")],
        b"wfd_trigger_method: TEARDOWN\r\n",
    ));
    assert!(t.accepted, "{}", t.reason);
    assert_eq!(session.phase, RtspPhase::Stopped);
    let t = session.process(&msg("RTSP/1.0 200 OK", vec![("CSeq", "11")], b""));
    assert!(!t.accepted);
}

#[test]
fn rtsp_rejects_out_of_order_and_missing_session() {
    let mut session = ReceiverRtspSession::new("192.168.50.166".into(), None, None);
    let t = session.process(&msg("GET_PARAMETER * RTSP/1.0", vec![("CSeq", "2")], b""));
    assert!(!t.accepted);
    assert_eq!(session.phase, RtspPhase::Stopped);
}
