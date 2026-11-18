//! MiPlay legacy 协议编解码测试（镜像 tests/miplay/test_miplay_protocol.py）。

use miaird::miplay::protocol::{
    decode_device_info, decode_scalar, encode_command, encode_device_info, encode_scalar,
    legacy_challenge_response, Command, CommandFrame, CommandFrameBuffer, OpenDeviceRequest,
    ProtocolError,
};

#[test]
fn command_frame_round_trip_and_incremental_buffering() {
    let wire = encode_command(Command::GetDeviceInfo, 0x42, b"payload").unwrap();
    let mut decoder = CommandFrameBuffer::default();

    assert_eq!(decoder.feed(&wire[..4]).unwrap(), vec![]);
    assert_eq!(decoder.feed(&wire[4..10]).unwrap(), vec![]);
    assert_eq!(
        decoder.feed(&wire[10..]).unwrap(),
        vec![CommandFrame { command: Command::GetDeviceInfo as u16, sequence: 0x42, payload: b"payload".to_vec() }]
    );
}

#[test]
fn command_buffer_splits_coalesced_frames() {
    let first = encode_command(Command::Heartbeat, 1, b"").unwrap();
    let second = encode_command(Command::GetState, 2, b"").unwrap();

    let mut decoder = CommandFrameBuffer::default();
    assert_eq!(
        decoder.feed(&[first, second].concat()).unwrap(),
        vec![
            CommandFrame { command: Command::Heartbeat as u16, sequence: 1, payload: vec![] },
            CommandFrame { command: Command::GetState as u16, sequence: 2, payload: vec![] },
        ]
    );
}

#[test]
fn command_buffer_rejects_invalid_magic_and_oversized_payload() {
    let mut decoder = CommandFrameBuffer::default();
    let err = decoder.feed(&[b'!', 0, 0, 0, 0, 0, 0, 0, 0]).unwrap_err();
    assert!(err.0.contains("magic"));

    let mut small = CommandFrameBuffer::new(4);
    let err = small
        .feed(&encode_command(Command::GetState, 1, b"12345").unwrap())
        .unwrap_err();
    assert!(err.0.contains("payload"));
}

#[test]
fn legacy_challenge_response_matches_recovered_vector() {
    assert_eq!(
        legacy_challenge_response(b"legacy-challenge"),
        b"1bfbbecf1244c16add4362959aa0ccc7b6e8a0c4".to_vec()
    );
}

#[test]
fn scalar_and_device_info_codecs_round_trip() {
    assert_eq!(decode_scalar(&encode_scalar(38)).unwrap(), 38);
    let fields = vec![
        ("name".to_string(), "OpenXiaoCast".to_string()),
        ("model".to_string(), "openxiaocast.gateway".to_string()),
        ("support".to_string(), "audio".to_string()),
    ];
    let decoded = decode_device_info(&encode_device_info(&fields).unwrap()).unwrap();
    let expected: std::collections::BTreeMap<_, _> = fields.into_iter().collect();
    assert_eq!(decoded, expected);
}

#[test]
fn device_info_decoder_rejects_truncation() {
    let payload = encode_device_info(&[("name".to_string(), "OpenXiaoCast".to_string())]).unwrap();
    let err = decode_device_info(&payload[..payload.len() - 1]).unwrap_err();
    assert!(err.0.contains("length"));
}

#[test]
fn open_device_request_requires_ipv4_wfd_url_and_nul() {
    let request =
        OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1\0", false).unwrap();
    assert_eq!(request.host, "192.168.31.8");
    assert_eq!(request.port, 7274);
    assert_eq!(request.mirror_mode, 1);

    let err = OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1", false).unwrap_err();
    assert!(err.0.contains("NUL"));

    let modern =
        OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1", true).unwrap();
    assert_eq!(modern, request);
}

#[test]
fn protocol_error_is_std_error() {
    let err: Box<dyn std::error::Error> = Box::new(ProtocolError("x".into()));
    assert_eq!(err.to_string(), "x");
}
