//! Python 测试对等迁移（原 `tests/` 下 69 项 pytest 的核心断言）。
//!
//! 迁移原则：只钉「跨语言必须一致」的字节级事实（真机抓包向量、报文布局、
//! 错误分支），不重复 Rust 模块内已有的单元测试。每项都注明对应的 Python 用例。

use miaird::discovery::lan5355::build_lan_response;
use miaird::identity::{encode_mac_txt, make_device_id, SpeakerIdentity};
use miaird::miplay::protocol::{
    decode_device_info, decode_scalar, encode_command, encode_device_info, encode_scalar,
    legacy_challenge_response, Command, CommandFrameBuffer, OpenDeviceRequest,
};

/// 2026-11-14 真机抓包：Xiaomi 智能音箱 Pro 左声道
const REAL_MAC: [u8; 6] = [0xd4, 0x53, 0x2a, 0x2f, 0xc8, 0xb7];

// tests/test_identity.py::test_mac_txt_derivation_matches_real_device
#[test]
fn mac_txt_matches_real_device_both_channels() {
    assert_eq!(encode_mac_txt(&REAL_MAC), "1FMqL8i3");
    // 右声道真机 TXT
    assert_eq!(
        encode_mac_txt(&[0x50, 0xfe, 0x39, 0xf1, 0x2c, 0x3c]),
        "UP458Sw8"
    );
}

// tests/test_identity.py::test_appdata_matches_real_device_bytes（长度与结构部分）
#[test]
fn appdata_length_and_mico_payload_match_real_device() {
    let identity = SpeakerIdentity::new(
        REAL_MAC.to_vec(),
        "Xiaomi 智能音箱 Pro 左声道",
        "192.168.50.227",
    );
    let appsdata = identity.appsdata();
    assert_eq!(appsdata.len(), 104);
    assert!(appsdata.starts_with(b"\x01\x66"));
    let needle = b"\"device_id\"";
    assert!(appsdata.windows(needle.len()).any(|w| w == needle));

    // device_id = MAC 后 4 字节大写 hex
    assert_eq!(make_device_id(&REAL_MAC), identity.device_id());
    // device_id = MAC 后 4 字节大写 hex（真机规则）
    assert_eq!(identity.device_id(), "2A2FC8B7");
}

// tests/miplay/test_miplay_protocol.py::test_legacy_challenge_response_matches_recovered_vector
#[test]
fn legacy_challenge_response_matches_recovered_vector() {
    // 函数返回的是「小写 hex 文本的字节」，不是 20 字节原始摘要
    assert_eq!(
        String::from_utf8(legacy_challenge_response(b"legacy-challenge")).expect("ascii"),
        "1bfbbecf1244c16add4362959aa0ccc7b6e8a0c4"
    );
}

// tests/miplay/test_miplay_protocol.py::test_command_frame_round_trip_and_incremental_buffering
#[test]
fn command_frame_survives_incremental_buffering() {
    let wire = encode_command(Command::GetDeviceInfo, 0x42, b"payload").expect("encode");
    let mut decoder = CommandFrameBuffer::new(4 * 1024 * 1024);
    assert!(decoder.feed(&wire[..4]).expect("partial").is_empty());
    assert!(decoder.feed(&wire[4..10]).expect("partial").is_empty());
    let frames = decoder.feed(&wire[10..]).expect("帧");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].command, Command::GetDeviceInfo as u16);
    assert_eq!(frames[0].sequence, 0x42);
    assert_eq!(frames[0].payload, b"payload");
}

// tests/miplay/test_miplay_protocol.py::test_command_buffer_splits_coalesced_frames
#[test]
fn command_buffer_splits_coalesced_frames() {
    let mut wire = encode_command(Command::Heartbeat, 1, b"").expect("encode");
    wire.extend_from_slice(&encode_command(Command::GetState, 2, b"").expect("encode"));
    let mut decoder = CommandFrameBuffer::new(4 * 1024 * 1024);
    let frames = decoder.feed(&wire).expect("帧");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].command, Command::Heartbeat as u16);
    assert_eq!(frames[1].command, Command::GetState as u16);
}

// tests/miplay/test_miplay_protocol.py::test_command_buffer_rejects_invalid_magic_and_oversized_payload
#[test]
fn command_buffer_rejects_invalid_magic_and_oversized_payload() {
    let mut decoder = CommandFrameBuffer::new(4 * 1024 * 1024);
    let err = decoder.feed(b"!\0\0\0\0\0\0\0\0").expect_err("magic 必须被拒");
    assert!(err.0.contains("magic"), "错误信息应提到 magic: {}", err.0);

    let oversized = encode_command(Command::GetState, 1, b"12345").expect("encode");
    let mut small = CommandFrameBuffer::new(4);
    let err = small.feed(&oversized).expect_err("超长载荷必须被拒");
    assert!(err.0.to_lowercase().contains("payload"), "错误信息: {}", err.0);
}

// tests/miplay/test_miplay_protocol.py::test_scalar_and_device_info_codecs_round_trip
#[test]
fn scalar_and_device_info_codecs_round_trip() {
    assert_eq!(decode_scalar(&encode_scalar(38)).expect("scalar"), 38);

    let fields = vec![
        ("name".to_string(), "OpenXiaoCast".to_string()),
        ("model".to_string(), "openxiaocast.gateway".to_string()),
        ("support".to_string(), "audio".to_string()),
    ];
    let encoded = encode_device_info(&fields).expect("encode");
    let decoded = decode_device_info(&encoded).expect("decode");
    for (key, value) in &fields {
        assert_eq!(decoded.get(key), Some(value));
    }
}

// tests/miplay/test_miplay_protocol.py::test_device_info_decoder_rejects_truncation
#[test]
fn device_info_decoder_rejects_truncation() {
    let payload = encode_device_info(&[("name".to_string(), "OpenXiaoCast".to_string())])
        .expect("encode");
    let err = decode_device_info(&payload[..payload.len() - 1]).expect_err("截断必须报错");
    assert!(
        err.0.to_lowercase().contains("length") || err.0.contains("截断"),
        "错误信息: {}",
        err.0
    );
}

// tests/miplay/test_miplay_protocol.py::test_open_device_request_requires_ipv4_wfd_url_and_nul
#[test]
fn open_device_request_parses_wfd_url_and_requires_nul() {
    let request =
        OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1\0", false).expect("解析");
    assert_eq!(request.host, "192.168.31.8");
    assert_eq!(request.port, 7274);
    assert_eq!(request.mirror_mode, 1);

    let err = OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1", false)
        .expect_err("缺 NUL 必须被拒");
    assert!(err.0.contains("NUL"), "错误信息: {}", err.0);

    // Safety 加密通道下允许缺 NUL（真机实测行为）
    assert!(OpenDeviceRequest::parse(b"wfd://192.168.31.8:7274?mirrorMode=1", true).is_ok());
}

// tests/miplay/test_miplay_mdns.py：5355 应答布局（QDCOUNT=0 / 端口 8899 / 虚拟 IP）
#[test]
fn lan5355_response_layout_matches_device_profile() {
    let identity = SpeakerIdentity::new(REAL_MAC.to_vec(), "MiAirPlay-Test", "192.168.50.252");
    let packet = build_lan_response(&identity, 0, false);

    // header: TXID=0 FLAGS=0x8400 QDCOUNT=0 ANCOUNT=1 NSCOUNT=0 ARCOUNT=3
    assert_eq!(&packet[0..2], &[0, 0]);
    assert_eq!(u16::from_be_bytes([packet[2], packet[3]]), 0x8400);
    assert_eq!(u16::from_be_bytes([packet[4], packet[5]]), 0);
    assert_eq!(u16::from_be_bytes([packet[6], packet[7]]), 1);
    assert_eq!(u16::from_be_bytes([packet[10], packet[11]]), 3);

    // 服务名与实例名
    let text = String::from_utf8_lossy(&packet);
    assert!(text.contains("_miplay_lan"));
    assert!(text.contains(&identity.instance_name()));

    // SRV 端口 = 控制端口 8899
    assert!(
        packet.windows(2).any(|w| w == 8899u16.to_be_bytes()),
        "SRV 端口应为 8899"
    );
    // A 记录 = 虚拟音箱 IP
    assert!(packet.ends_with(&[192, 168, 50, 252]));
}
