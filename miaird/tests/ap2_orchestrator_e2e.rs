#![cfg(feature = "ap2_std")]

//! P12 标准 AP2 发送端 7 步编排层端到端集成测试（mock accessory，无需真机）。
//!
//! 验证 `OrchestratedSession::establish()` 串起的完整字节流交互：
//!   1. TCP 连接（动态端口）
//!   2. 明文 HTTP POST /pair-setup M1→M4（真实 SRP-6a 3072/SHA-512/PIN 3939）
//!   3. 之后全量 RTSP 走 ChaCha20-Poly1305 加密帧（Control-Write/Read 双向 key）
//!   4. GET /info（qualifier body）→ 200 bplist(initialVolume)
//!   5. SETUP#1 → 200 bplist(eventPort/timingPort)，立即连 event 通道
//!   6. GET /info（无 body）→ 200；RECORD → 200
//!   7. SETUP#2 → 200 bplist(streams[].dataPort)；UDP 推流（合法 AEAD RTP）
//!   收尾：FLUSH → 200、TEARDOWN → 200
//!
//! 用 `tokio::test` + `TcpListener::bind("127.0.0.1:0")` 动态端口；所有 I/O 有超时保护。

use miaird::audio::ap2_std::audio_aead::{open_rtp, RTP_HEADER_LEN, TAG_LEN as AUDIO_TAG_LEN};
use miaird::audio::ap2_std::hap::HAP_USERNAME;
use miaird::audio::ap2_std::orchestrator::{OrchestratedSession, SessionIdentity};
use miaird::audio::ap2_std::plist::{dict_get, from_bplist, to_bplist, PlistValue};
use miaird::audio::ap2_std::rtsp_crypto::{derive_key, KeyPair, TAG_LEN};
use miaird::audio::ap2_std::sender::Phase;
use miaird::audio::ap2_std::tlv8;
use miaird::audio::ap2_std::srp6a::Srp6a;
use num_bigint::BigUint;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;

const TEST_TIMEOUT: Duration = Duration::from_secs(20);
const PIN: &[u8] = b"3939";
const SALT: &[u8; 32] = b"0123456789abcdef0123456789abcdef";
const B_PRIV: &[u8; 32] = &[0x42u8; 32];

fn identity() -> SessionIdentity {
    SessionIdentity {
        device_id: "AABBCCDDEEFF".into(),
        model: "AirPlay2Sender".into(),
        name: "P12E2ETest".into(),
        mac_address: "AA:BB:CC:DD:EE:FF".into(),
        source_version: "400.328.2".into(),
        session_uuid: "E5D8A3F0-1234-4ABC-8DEF-112233445566".into(),
        group_uuid: "00112233-4455-4677-899A-BBCCDDEEFF00".into(),
        eiv: [0u8; 16],
    }
}

// ---------------------------------------------------------------------------
// mock accessory 基础工具
// ---------------------------------------------------------------------------

/// 读一条明文 HTTP POST：状态行+头（\r\n\r\n）+ Content-Length body。
async fn read_http_post(stream: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut one = [0u8; 1];
    loop {
        timeout(TEST_TIMEOUT, stream.read(&mut one))
            .await
            .expect("读 HTTP 头超时")
            .expect("读 HTTP 头失败");
        buf.push(one[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        assert!(buf.len() < 8192, "HTTP 头超过 8KiB");
    }
    let head = String::from_utf8_lossy(&buf).to_string();
    // 客户端在 M1 之前会先发 `POST /pair-pin-start`（HAP transient 前置）：
    // 回 200 空体后重新读一条请求。
    if head.starts_with("POST /pair-pin-start ") {
        send_http_response(&mut *stream, b"").await;
        return Box::pin(read_http_post(stream)).await;
    }
    assert!(
        head.starts_with("POST /pair-setup HTTP/1.1"),
        "期望 POST /pair-setup，实际: {head:?}"
    );
    let clen = head
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
        .and_then(|l| l.split_once(':'))
        .expect("缺 Content-Length")
        .1
        .trim()
        .parse::<usize>()
        .expect("非法 Content-Length");
    let head_len = buf.len();
    buf.resize(head_len + clen, 0);
    timeout(TEST_TIMEOUT, stream.read_exact(&mut buf[head_len..]))
        .await
        .expect("读 HTTP body 超时")
        .expect("读 HTTP body 失败");
    buf[head_len..].to_vec()
}

async fn send_http_response(stream: &mut TcpStream, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .expect("写 HTTP 头失败");
    stream.write_all(body).await.expect("写 HTTP body 失败");
}

/// 接收端视角：解密 C→S 用 Control-Write key，加密 S→C 用 Control-Read key。
fn server_keys(ek: &[u8]) -> (KeyPair, KeyPair) {
    let c2s = derive_key(ek, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
    let s2c = derive_key(ek, b"Control-Salt", b"Control-Read-Encryption-Key").unwrap();
    (KeyPair::from_key(c2s), KeyPair::from_key(s2c))
}

/// 读一个加密帧（2B LE len + ct + 16B tag）并解密。
async fn read_frame(stream: &mut TcpStream, key: &mut KeyPair) -> Vec<u8> {
    let mut prefix = [0u8; 2];
    timeout(TEST_TIMEOUT, stream.read_exact(&mut prefix))
        .await
        .expect("读加密帧长度前缀超时")
        .expect("读加密帧长度前缀失败");
    let n = u16::from_le_bytes(prefix) as usize;
    assert!(n <= 1024, "帧声明长度 {n} 超过 1024");
    let mut rest = vec![0u8; n + TAG_LEN];
    timeout(TEST_TIMEOUT, stream.read_exact(&mut rest))
        .await
        .expect("读加密帧密文超时")
        .expect("读加密帧密文失败");
    let mut frame = Vec::with_capacity(2 + rest.len());
    frame.extend_from_slice(&prefix);
    frame.extend_from_slice(&rest);
    key.open_frame(&frame).expect("解密 C→S 帧失败")
}

/// 把一条明文 RTSP 响应分片加密写到流上（验证多帧重组）。
async fn send_rtsp_response(stream: &mut TcpStream, key: &mut KeyPair, body: &[u8]) {
    for chunk in body.chunks(512) {
        let frame = key.seal_frame(chunk).expect("加密 S→C 帧失败");
        stream.write_all(&frame).await.expect("写加密帧失败");
    }
}

fn rtsp_200(cseq: u32, body: &[u8], content_type: Option<&str>) -> Vec<u8> {
    let mut out = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n").into_bytes();
    if let Some(ct) = content_type {
        out.extend_from_slice(format!("Content-Type: {ct}\r\n").as_bytes());
    }
    if !body.is_empty() {
        out.extend_from_slice(format!("Content-Length: {}\r\n", body.len()).as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body);
    out
}

/// 从累积明文中解析出一条完整 RTSP 请求（头 + 可选 body），返回 (头文本, body, 消费字节数)。
fn parse_rtsp_request(buf: &[u8]) -> Option<(String, Vec<u8>, usize)> {
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head_end = split + 4;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let clen = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let total = head_end + clen;
    if buf.len() < total {
        return None;
    }
    Some((head, buf[head_end..total].to_vec(), total))
}

/// 读下一条完整 RTSP 请求（可能跨多个加密帧），返回 (头文本, body)。
async fn read_request(stream: &mut TcpStream, key: &mut KeyPair) -> (String, Vec<u8>) {
    let mut buf = Vec::new();
    loop {
        if let Some((head, body, _consumed)) = parse_rtsp_request(&buf) {
            return (head, body);
        }
        buf.extend_from_slice(&read_frame(stream, key).await);
        assert!(buf.len() < 256 * 1024, "RTSP 请求缓冲超过 256KiB");
    }
}

fn plist_dict(pairs: Vec<(&str, PlistValue)>) -> Vec<u8> {
    to_bplist(&PlistValue::Dict(
        pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    ))
}

fn cseq_of(head: &str) -> u32 {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("CSeq"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .expect("RTSP 请求缺 CSeq")
}

// ---------------------------------------------------------------------------
// mock accessory 的明文 pair-setup M1→M4（真实 SRP 服务端）。
// ---------------------------------------------------------------------------

async fn accessory_pair_setup(control: &mut TcpStream) -> Result<Vec<u8>, String> {
    // M1
    let m1 = read_http_post(control).await;
    let items = tlv8::decode(&m1).map_err(|e| e.to_string())?;
    if tlv8::get(&items, 0x00) != Some(&[0x00][..]) {
        return Err("M1 Method 不是 Transient".into());
    }
    if tlv8::get(&items, 0x06) != Some(&[0x01][..]) {
        return Err("M1 State 不是 1".into());
    }

    // 计算 verifier v 与服务端 B（srptools 兼容的 SRP-6a 3072/SHA-512）。
    let srp = Srp6a::hap();
    let b = BigUint::from_bytes_be(B_PRIV);
    let identity_hash = srp.identity_hash(HAP_USERNAME, PIN);
    let x = srp.x(SALT, &identity_hash);
    let v = srp.v(&x);
    let b_pub = srp.b_pub(&b, &v);
    let b_pub_bytes = b_pub.to_bytes_be();

    // 回 M2。
    let m2 = tlv8::encode(&[
        tlv8::one(0x02, SALT.to_vec()),
        tlv8::one(0x03, b_pub_bytes),
        tlv8::one(0x06, vec![0x02]),
    ]);
    send_http_response(control, &m2).await;

    // M3
    let m3 = read_http_post(control).await;
    let items = tlv8::decode(&m3).map_err(|e| e.to_string())?;
    let a_pub = tlv8::get(&items, 0x03)
        .ok_or("M3 缺 A public")?
        .to_vec();
    let proof = tlv8::get(&items, 0x04)
        .ok_or("M3 缺 client proof")?
        .to_vec();

    let a_pub_big = BigUint::from_bytes_be(&a_pub);
    let u = srp.u(&a_pub_big, &b_pub);
    let premaster = srp.server_premaster(&a_pub_big, &v, &b, &u);
    let key = srp.session_key(&premaster);
    let m1 = srp.m1(HAP_USERNAME, SALT, &a_pub_big, &b_pub, &key);
    srp.verify_m1(&m1, &proof)
        .map_err(|e| format!("SRP client proof 校验失败: {e}"))?;

    // M4 回 server proof（M2 = H(A|M1|K)）。
    let m4 = tlv8::encode(&[
        tlv8::one(0x04, srp.m2(&a_pub_big, &m1, &key).to_vec()),
        tlv8::one(0x06, vec![0x04]),
    ]);
    send_http_response(control, &m4).await;

    // transient 的 EncryptionKey = K = H(S)，64B。
    let ek = key.to_vec();
    if ek.len() != 64 {
        return Err(format!("EncryptionKey 长度 {} != 64", ek.len()));
    }
    Ok(ek)
}

// ---------------------------------------------------------------------------
// mock accessory：完整 7 步严格 AP2 接收端
// ---------------------------------------------------------------------------

/// 返回收到的 RTSP 方法顺序（供测试断言）。
async fn accessory_flow(
    listener: TcpListener,
    event_listener: TcpListener,
    data_sock: UdpSocket,
    data_port: u16,
) -> Result<Vec<String>, String> {
    let mut seen: Vec<String> = Vec::new();

    // 步 1+2：等连接 + 明文 pair-setup。
    let (mut control, _) = listener.accept().await.map_err(|e| e.to_string())?;
    let ek = accessory_pair_setup(&mut control).await?;

    // 步 3：派生控制通道双向 key。
    let (mut s_read, mut s_write) = server_keys(&ek);

    // 步 4：GET /info（qualifier body）→ 200 bplist(initialVolume)。
    let (head, body) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("GET /info RTSP/1.0") {
        return Err(format!("步4 不是 GET /info: {head:?}"));
    }
    if !body.windows(10).any(|w| w == b"txtAirPlay") {
        return Err("步4 GET /info 缺 qualifier txtAirPlay".into());
    }
    seen.push("GET_INFO_QUAL".into());
    let info_body = plist_dict(vec![
        ("initialVolume", PlistValue::Real(-120.0)),
        ("statusFlags", PlistValue::Int(0)),
    ]);
    send_rtsp_response(
        &mut control,
        &mut s_write,
        &rtsp_200(cseq_of(&head), &info_body, Some("application/x-plist")),
    )
    .await;

    // 步 5：SETUP#1 → 200 bplist(eventPort/timingPort)。
    let (head, _body) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("SETUP rtsp://") {
        return Err(format!("步5 不是 SETUP: {head:?}"));
    }
    seen.push("SETUP_SESSION".into());
    let event_port = event_listener.local_addr().map_err(|e| e.to_string())?.port();
    let setup1_body = plist_dict(vec![
        ("eventPort", PlistValue::Int(event_port as i64)),
        ("timingPort", PlistValue::Int(0)),
    ]);
    send_rtsp_response(
        &mut control,
        &mut s_write,
        &rtsp_200(cseq_of(&head), &setup1_body, Some("application/x-plist")),
    )
    .await;

    // 接受 event 通道 TCP 连接（发送端必须在 RECORD 前连上）。
    let _event_conn = timeout(TEST_TIMEOUT, event_listener.accept())
        .await
        .map_err(|_| "等 event 连接超时".to_string())?
        .map_err(|e| e.to_string())?
        .0;

    // 步 6a：GET /info（无 body）→ 200。
    let (head, body) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("GET /info RTSP/1.0") {
        return Err(format!("步6a 不是 GET /info: {head:?}"));
    }
    if !body.is_empty() {
        return Err(format!("步6a GET /info 不应带 body，实际 {}B", body.len()));
    }
    seen.push("GET_INFO_PLAIN".into());
    let volume_body = plist_dict(vec![("initialVolume", PlistValue::Real(-120.0))]);
    send_rtsp_response(
        &mut control,
        &mut s_write,
        &rtsp_200(cseq_of(&head), &volume_body, Some("application/x-plist")),
    )
    .await;

    // 步 6b：RECORD → 200。
    let (head, _body) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("RECORD rtsp://") {
        return Err(format!("步6b 不是 RECORD: {head:?}"));
    }
    seen.push("RECORD".into());
    send_rtsp_response(&mut control, &mut s_write, &rtsp_200(cseq_of(&head), &[], None)).await;

    // 步 7：SETUP#2 → 200 bplist(streams[].dataPort)。
    let (head, body) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("SETUP rtsp://") {
        return Err(format!("步7 不是 SETUP#2: {head:?}"));
    }
    seen.push("SETUP_STREAM".into());
    let plist = from_bplist(&body).map_err(|e| format!("SETUP#2 body bplist 解析失败: {e}"))?;
    let mut shk = [0u8; 32];
    if let Some(PlistValue::Array(streams)) = dict_get(&plist, "streams") {
        if let Some(PlistValue::Data(s)) = dict_get(&streams[0], "shk") {
            if s.len() != 32 {
                return Err(format!("shk 长度 {} != 32", s.len()));
            }
            shk.copy_from_slice(s);
        }
    }
    let stream_body = to_bplist(&PlistValue::Dict(vec![(
        "streams".into(),
        PlistValue::Array(vec![PlistValue::Dict(vec![
            ("type".into(), PlistValue::Int(96)),
            ("dataPort".into(), PlistValue::Int(data_port as i64)),
            ("controlPort".into(), PlistValue::Int(0)),
        ])]),
    )]));
    send_rtsp_response(
        &mut control,
        &mut s_write,
        &rtsp_200(cseq_of(&head), &stream_body, Some("application/x-plist")),
    )
    .await;

    // 收 UDP 包并校验 AEAD RTP 格式（12B 头 + ciphertext + 16B tag + 8B nonce tail）。
    let mut buf = vec![0u8; 4096];
    let (n, _) = timeout(TEST_TIMEOUT, data_sock.recv_from(&mut buf))
        .await
        .map_err(|_| "等 UDP 音频包超时".to_string())?
        .map_err(|e| e.to_string())?;
    let pkt = &buf[..n];
    let expected_len = RTP_HEADER_LEN + 1412 + AUDIO_TAG_LEN + 8;
    if pkt.len() != expected_len {
        return Err(format!("RTP 包长 {} != {expected_len}", pkt.len()));
    }
    if pkt[0] != 0x80 {
        return Err(format!("RTP 头字节0=0x{:02x} != 0x80", pkt[0]));
    }
    if pkt[1] & 0x7f != 96 {
        return Err(format!("RTP PT={} != 96", pkt[1] & 0x7f));
    }
    let (_header, plaintext) =
        open_rtp(&shk, pkt).map_err(|e| format!("AEAD RTP 校验失败: {e}"))?;
    if plaintext != vec![0u8; 1412] {
        return Err("ALAC 明文不是 1412 个 0".into());
    }
    seen.push("UDP_PACKET".into());

    // FLUSH → 200（uri 为 rtsp://<session_uuid>）。
    let (head, _) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("FLUSH rtsp://") {
        return Err(format!("收尾不是 FLUSH: {head:?}"));
    }
    seen.push("FLUSH".into());
    send_rtsp_response(&mut control, &mut s_write, &rtsp_200(cseq_of(&head), &[], None)).await;

    // TEARDOWN → 200。
    let (head, _) = read_request(&mut control, &mut s_read).await;
    if !head.starts_with("TEARDOWN rtsp://") {
        return Err(format!("收尾不是 TEARDOWN: {head:?}"));
    }
    seen.push("TEARDOWN".into());
    send_rtsp_response(&mut control, &mut s_write, &rtsp_200(cseq_of(&head), &[], None)).await;

    Ok(seen)
}

// ---------------------------------------------------------------------------
// 端到端测试
// ---------------------------------------------------------------------------

#[tokio::test]
async fn end_to_end_full_flow() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // event listener 保持存活，由 accessory task 在 SETUP#1 后 accept。
    let event_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    // UDP dataPort：先绑定拿动态端口，再转移给 accessory 收包。
    let data_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let data_port = data_sock.local_addr().unwrap().port();

    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Vec<String>, String>>();
    let server = tokio::spawn(async move {
        let res = accessory_flow(listener, event_listener, data_sock, data_port).await;
        let _ = tx.send(res.clone());
        res
    });

    // establish() 的 PIN 由 EstablishOptions::default() 提供（3939）。
    let mut session = timeout(
        TEST_TIMEOUT,
        OrchestratedSession::establish("127.0.0.1", port, &identity()),
    )
    .await
    .expect("establish() 超时")
    .expect("establish() 失败");
    assert_eq!(session.phase(), Phase::Streaming, "establish 后应为 Streaming");

    // push_alac：让 mock 收到一个合法 AEAD RTP 包。
    session
        .push_alac(&vec![0u8; 1412])
        .await
        .expect("push_alac 失败");

    session.pause().await.expect("pause 失败");
    assert_eq!(session.phase(), Phase::Flushed, "pause 后应为 Flushed");
    session.resume().expect("resume 失败");
    assert_eq!(session.phase(), Phase::Streaming, "resume 后应为 Streaming");
    session.teardown().await.expect("teardown 失败");

    let seen = timeout(TEST_TIMEOUT, rx)
        .await
        .expect("等 accessory 结果超时")
        .expect("accessory 被取消")
        .expect("accessory 断言失败");
    assert_eq!(
        seen,
        vec![
            "GET_INFO_QUAL",
            "SETUP_SESSION",
            "GET_INFO_PLAIN",
            "RECORD",
            "SETUP_STREAM",
            "UDP_PACKET",
            "FLUSH",
            "TEARDOWN",
        ]
    );
    server.await.expect("accessory task panic").unwrap();
}

/// 诊断用：确认 to_bplist 生成的响应体能否被 RtspResponse::parse 的 UTF-8 检查接受。
#[test]
fn probe_bplist_utf8_validity() {
    let body = plist_dict(vec![
        ("initialVolume", PlistValue::Real(-120.0)),
        ("statusFlags", PlistValue::Int(0)),
    ]);
    eprintln!("bplist = {:02x?}", body);
    eprintln!("utf8_valid = {}", std::str::from_utf8(&body).is_ok());
    assert_eq!(&body[..8], b"bplist00", "必须是 bplist00");
}
