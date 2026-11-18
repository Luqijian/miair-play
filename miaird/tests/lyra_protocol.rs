//! lyra 通道协商与 UDP 控制通道协议回归（镜像 tests/lyra/test_lyra_protocol.py）。
//! fixture 结构依据真机抓包事实（.handoff/attachments/real-frame-facts.md）。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use miaird::lyra::protocol::{
    build_channel_negotiate_response, build_control_auth_response, build_control_frame,
    parse_control_frame, pb_bytes, pb_var, varint_field, CONTROL_CMD_AUTH, CONTROL_CMD_HANDSHAKE,
};

const AUTH_KEY: &str = "e4b06abdd81a4ef0";
const STREAM_KEY: &str = "36cb5186f3224b3c";
const STREAM_IV: &str = "37b354b358f2467c";
const AUTH_JSON: &str = "{\"wlan0ip\":\"192.168.50.166\",\"authKey\":\"e4b06abdd81a4ef0\",\"streamKey\":\"36cb5186f3224b3c\",\"streamIV\":\"37b354b358f2467c\"}";

/// 构造手机 0x21 negotiate 请求明文：16B 头 + f1/f2/f3/f4 protobuf。
fn negotiate_request(client_channel_id: u64, peer_channel_id: u64, port: u16, key: &[u8]) -> Vec<u8> {
    let body: Vec<u8> = [
        pb_var(1, client_channel_id),
        pb_var(2, peer_channel_id),
        pb_var(3, port as u64),
        pb_bytes(4, key),
    ]
    .concat();
    let mut header = vec![16u8, 0, 2, 16];
    header.extend_from_slice(&((16 + body.len()) as u16).to_be_bytes());
    header.extend_from_slice(&[0u8; 10]);
    [header, body].concat()
}

fn auth_request() -> Vec<u8> {
    build_control_frame(CONTROL_CMD_AUTH, AUTH_JSON.as_bytes(), 0x0001_0000)
}

#[test]
fn negotiate_response_uses_ptype3_and_echoes_request_f1() {
    let request = negotiate_request(2, 274, 8899, &(0u8..32).collect::<Vec<u8>>());
    let plain =
        build_channel_negotiate_response(&request, 0, 274, 8899, 0, 0);

    // 16B ChannelProtocol 头
    assert_eq!(plain[0], 16);
    assert_eq!(plain[2], 3); // response_of_peer_port；其余 ptype 手机不接受
    assert_eq!(plain[3], 16);
    // DisassembleProtocol 校验 input_len == total_len，必须按实际长度重写
    assert_eq!(u16::from_be_bytes([plain[4], plain[5]]) as usize, plain.len());

    let body = &plain[16..];
    assert_eq!(varint_field(body, 1, 0), 2); // f1 = 请求 f1（手机本地 channel id）
    assert_eq!(varint_field(body, 2, 0), 274); // f2 = 服务端分配的 peer id
    assert_eq!(varint_field(body, 3, 0), 8899); // f3 = 控制端口
    assert_eq!(varint_field(body, 5, 0), 1);
    assert_eq!(varint_field(body, 6, 0), 0);
}

#[test]
fn negotiate_response_f1_fallback_chain() {
    let empty_header = [0u8; 16];
    // 请求无 f1 时回退到 client_channel_hint，再回退到 1
    let plain = build_channel_negotiate_response(&empty_header, 5, 274, 8899, 0, 0);
    assert_eq!(varint_field(&plain[16..], 1, 0), 5);

    let plain = build_channel_negotiate_response(&empty_header, 0, 274, 8899, 0, 0);
    assert_eq!(varint_field(&plain[16..], 1, 0), 1);

    // f1_mode=1：优先取 0x21 帧首字节 channel_id
    let request = negotiate_request(2, 274, 8899, &[0u8; 32]);
    let plain = build_channel_negotiate_response(&request, 0, 274, 8899, 1, 7);
    assert_eq!(varint_field(&plain[16..], 1, 0), 7);

    // f1_mode=3：固定 1
    let plain = build_channel_negotiate_response(&request, 0, 274, 8899, 3, 0);
    assert_eq!(varint_field(&plain[16..], 1, 0), 1);
}

#[test]
fn control_frame_layout_matches_real_capture() {
    let payload = b"{\"a\":1}";
    let wire = build_control_frame(CONTROL_CMD_AUTH, payload, 0x0001_0000);

    assert_eq!(&wire[..4], b"\x01\x01\xff\xff");
    assert_eq!(u32::from_be_bytes([wire[4], wire[5], wire[6], wire[7]]) as usize, wire.len() - 8);
    assert_eq!(&wire[8..10], b"\x00\x01");
    assert_eq!(&wire[10..12], b"\x01\x00");
    assert_eq!(u32::from_be_bytes([wire[12], wire[13], wire[14], wire[15]]), 0x0001_0000);
    assert_eq!(u16::from_be_bytes([wire[16], wire[17]]) as usize, wire.len() - 18);
    assert_eq!(u16::from_be_bytes([wire[18], wire[19]]), CONTROL_CMD_AUTH);
    assert_eq!(u16::from_be_bytes([wire[24], wire[25]]) as usize, payload.len());
    assert_eq!(&wire[26..], payload);
}

#[test]
fn control_frame_roundtrip() {
    let payload = AUTH_JSON.as_bytes();
    let wire = build_control_frame(CONTROL_CMD_AUTH, payload, 0x0001_0000);

    let (cmd, got) = parse_control_frame(&wire).unwrap();
    assert_eq!(cmd, CONTROL_CMD_AUTH);
    assert_eq!(got, payload);
    let handshake = build_control_frame(CONTROL_CMD_HANDSHAKE, b"", 0x0001_0000);
    let (cmd, got) = parse_control_frame(&handshake).unwrap();
    assert_eq!(cmd, CONTROL_CMD_HANDSHAKE);
    assert!(got.is_empty());
}

#[test]
fn parse_control_frame_rejects_malformed() {
    assert!(parse_control_frame(b"").is_none());
    assert!(parse_control_frame(b"garbage-not-a-frame").is_none());
    let wire = build_control_frame(CONTROL_CMD_AUTH, b"{}", 0x0001_0000);
    let mut bad_magic = b"\x00\x02\xff\xff".to_vec();
    bad_magic.extend_from_slice(&wire[4..]);
    assert!(parse_control_frame(&bad_magic).is_none());
}

#[test]
fn auth_response_mode2_swaps_wlan0ip_only() {
    let resp = build_control_auth_response(&auth_request(), "192.168.50.250", 2).unwrap();
    let (cmd, payload) = parse_control_frame(&resp).unwrap();
    assert_eq!(cmd, CONTROL_CMD_AUTH);

    let info: serde_json::Value = serde_json::from_slice(payload).unwrap();
    assert_eq!(info["wlan0ip"], "192.168.50.250");
    assert_eq!(info["authKey"], AUTH_KEY);
    assert_eq!(info["streamKey"], STREAM_KEY);
    assert_eq!(info["streamIV"], STREAM_IV);
}

#[test]
fn auth_response_mode1_echoes_request_frame() {
    let request = auth_request();
    assert_eq!(
        build_control_auth_response(&request, "192.168.50.250", 1).unwrap(),
        request
    );
}

#[test]
fn auth_response_mode3_strips_stream_keys() {
    let resp = build_control_auth_response(&auth_request(), "192.168.50.250", 3).unwrap();
    let (_, payload) = parse_control_frame(&resp).unwrap();
    let info: serde_json::Value = serde_json::from_slice(payload).unwrap();
    let obj = info.as_object().unwrap();
    assert_eq!(obj.len(), 2);
    assert_eq!(info["wlan0ip"], "192.168.50.250");
    assert_eq!(info["authKey"], AUTH_KEY);
}

#[test]
fn auth_response_mode4_and_mode5() {
    let resp = build_control_auth_response(&auth_request(), "192.168.50.250", 4).unwrap();
    let (_, payload) = parse_control_frame(&resp).unwrap();
    assert_eq!(payload, b"{\"result\":\"0\"}");

    let resp = build_control_auth_response(&auth_request(), "192.168.50.250", 5).unwrap();
    let (cmd, payload) = parse_control_frame(&resp).unwrap();
    assert_eq!(cmd, CONTROL_CMD_AUTH);
    assert!(payload.is_empty());
}

#[test]
fn auth_response_rejects_non_auth_frames_and_unknown_modes() {
    let request = auth_request();
    let handshake = build_control_frame(CONTROL_CMD_HANDSHAKE, b"", 0x0001_0000);
    assert!(build_control_auth_response(&handshake, "192.168.50.250", 2).is_none());
    assert!(build_control_auth_response(b"garbage", "192.168.50.250", 2).is_none());
    assert!(build_control_auth_response(&request, "192.168.50.250", 0).is_none());
}

#[test]
fn auth_response_mode2_survives_broken_json() {
    let resp = build_control_auth_response(
        &build_control_frame(CONTROL_CMD_AUTH, b"{not-json", 0x0001_0000),
        "192.168.50.250",
        2,
    )
    .unwrap();
    let (_, payload) = parse_control_frame(&resp).unwrap();
    let info: serde_json::Value = serde_json::from_slice(payload).unwrap();
    assert_eq!(info, serde_json::json!({"wlan0ip": "192.168.50.250"}));
}

#[test]
fn base64_engine_is_available_for_identity_tests() {
    // 占位：确保 base64 测试依赖可用（identity.rs 测试所在文件已覆盖真用途）
    assert!(!B64.encode(b"x").is_empty());
}
