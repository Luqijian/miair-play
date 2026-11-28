//! `miaird::audio::raop` 的协议线格式集成测试。
//!
//! 思路：在本机起一个「假接收端」（mock RTSP 服务 + 两个 UDP sink），让真实的
//! [`RaopSender`] 走完 connect → 元数据 → 音频 → FLUSH → TEARDOWN 全流程，
//! 然后对**收到的字节**做断言。不依赖真机、不联网、不 mock 发送端内部函数，
//! 因此能覆盖 async 网络路径（这是单元测试覆盖不到的部分）。
//!
//! 断言依据与 `raop.rs` 相同：Python 原型 `scripts/raop_proto.py` 真机验证过
//! 的线格式，以及 `downloads/libraop`（cliraop）源码。

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use miaird::audio::raop::{RaopOptions, RaopSender};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;

/// mock 接收端解析出来的一条 RTSP 请求。
#[derive(Debug, Clone)]
struct ParsedRequest {
    method: String,
    url: String,
    /// 键统一小写，方便大小写不敏感断言。
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl ParsedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// 从缓冲区里切出最多一条完整 RTSP 请求；不完整返回 `Ok(None)`。
fn parse_request(buf: &[u8]) -> io::Result<Option<(ParsedRequest, usize)>> {
    let Some(header_end) = find_subslice(buf, b"\r\n\r\n") else {
        return Ok(None);
    };
    let head = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "请求头不是 UTF-8"))?;
    let mut lines = head.split("\r\n");
    let first_line = lines.next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let url = parts.next().unwrap_or_default().to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let total = header_end + 4 + content_length;
    if buf.len() < total {
        return Ok(None);
    }
    Ok(Some((
        ParsedRequest {
            method,
            url,
            headers,
            body: buf[header_end + 4..total].to_vec(),
        },
        total,
    )))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// 从 `RTP/AVP/UDP;unicast;...;timing_port=52341` 这类值里取端口。
fn transport_port(value: &str, name: &str) -> Option<u16> {
    value.split(';').find_map(|part| {
        let (key, raw) = part.split_once('=')?;
        if key.trim().eq_ignore_ascii_case(name) {
            raw.trim().parse::<u16>().ok()
        } else {
            None
        }
    })
}

/// 假接收端：一条 TCP 连接上顺序应答 RTSP 请求，收到 TEARDOWN 后退出。
///
/// * 音频 RTP 发往 `audio_port`（测试里的 UDP sink）；
/// * sync 包发往 `control_port`；
/// * SETUP 时把发送端上报的 `timing_port` 通过 channel 交给测试主体，
///   测试主体据此向发送端 timing socket 发请求、验应答。
async fn run_mock_receiver(
    listener: TcpListener,
    audio_port: u16,
    control_port: u16,
    timing_port_tx: oneshot::Sender<u16>,
) -> io::Result<Vec<ParsedRequest>> {
    let (mut stream, _) = listener.accept().await?;
    let mut buffers = Vec::new();
    let mut requests = Vec::new();
    let mut timing_port_tx = Some(timing_port_tx);
    let mut chunk = [0u8; 4096];

    loop {
        if let Some((request, consumed)) = parse_request(&buffers)? {
            buffers.drain(..consumed);
            let cseq = request.header("cseq").unwrap_or("0").to_string();
            let mut response = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n");
            match request.method.as_str() {
                "ANNOUNCE" => {}
                "SETUP" => {
                    // 取出发送端本地的 timing 端口（UDP 是双向的，测试要主动问它）。
                    let transport = request.header("transport").unwrap_or_default();
                    if let Some(timing_port) = transport_port(transport, "timing_port") {
                        if let Some(tx) = timing_port_tx.take() {
                            let _ = tx.send(timing_port);
                        }
                    }
                    // 接收端端口写回 Transport 头的值里（真实设备的写法之一）。
                    // server_port 是音频目标端口，control_port 是 sync 目标端口。
                    response.push_str("Session: A1B2C3D4;timeout=60\r\n");
                    response.push_str(&format!(
                        "Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;\
                         server_port={audio_port};control_port={control_port};timing_port=59999\r\n"
                    ));
                }
                _ => {}
            }
            response.push_str("\r\n");
            stream.write_all(response.as_bytes()).await?;
            let method = request.method.clone();
            requests.push(request);
            if method == "TEARDOWN" {
                break;
            }
            continue;
        }

        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        buffers.extend_from_slice(&chunk[..read]);
    }
    Ok(requests)
}

/// 带超时的 UDP 收包（超时即测试失败，避免挂死）。
async fn recv_udp(socket: &UdpSocket, what: &str) -> Vec<u8> {
    let mut buffer = vec![0u8; 4096];
    let (read, peer) = tokio::time::timeout(Duration::from_secs(3), socket.recv_from(&mut buffer))
        .await
        .unwrap_or_else(|_| panic!("等待 {what} 超时"))
        .unwrap_or_else(|e| panic!("接收 {what} 失败: {e}"));
    assert_eq!(peer.ip().to_string(), "127.0.0.1", "{what} 来源应为本机");
    buffer.truncate(read);
    buffer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_session_emits_spec_compliant_wire_format() {
    // ---- 假接收端与三个 UDP sink ----
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let receiver_port = listener.local_addr().unwrap().port();
    let audio_sink = UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let control_sink = UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let audio_port = audio_sink.local_addr().unwrap().port();
    let control_port = control_sink.local_addr().unwrap().port();

    let (timing_tx, timing_rx) = oneshot::channel::<u16>();
    let server = tokio::spawn(run_mock_receiver(
        listener,
        audio_port,
        control_port,
        timing_tx,
    ));

    // ---- 真实发送端走完整握手 ----
    let mut sender = RaopSender::connect(RaopOptions {
        host: "127.0.0.1".to_string(),
        port: receiver_port,
        local_ip: None,
        dacp_id: Some("AABBCCDDEEFF".to_string()),
        active_remote: Some("42".to_string()),
    })
    .await
    .expect("classic RAOP 应与 mock 接收端握手成功");

    // ---- timing：接收端主动询问，发送端必须回 0xD3 ----
    let timing_port = tokio::time::timeout(Duration::from_secs(3), timing_rx)
        .await
        .expect("SETUP 请求里应带 timing_port")
        .expect("timing_port 应通过 channel 传出");
    let timing_client = UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let mut timing_request = [0u8; 32];
    timing_request[0] = 0x80;
    timing_request[1] = 0xD2; // timing 请求（PT=82 | marker）
    timing_request[2..4].copy_from_slice(&0x1234u16.to_be_bytes());
    timing_request[4..8].copy_from_slice(&[0xA0, 0xA1, 0xA2, 0xA3]);
    timing_request[8..16].copy_from_slice(&[0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7]);
    timing_client
        .send_to(&timing_request, ("127.0.0.1", timing_port))
        .await
        .unwrap();
    let timing_reply = recv_udp(&timing_client, "timing 应答").await;
    assert_eq!(timing_reply.len(), 32, "timing 应答必须是 32 字节");
    assert_eq!(timing_reply[0], 0x80);
    assert_eq!(timing_reply[1], 0xD3, "type 必须是 0xD3");
    assert_eq!(&timing_reply[2..4], &timing_request[2..4], "seq 原样回填");
    assert_eq!(&timing_reply[4..8], &timing_request[4..8], "filler 原样回填");
    assert_eq!(&timing_reply[8..16], &timing_request[8..16], "origin 原样回填");
    assert_ne!(&timing_reply[16..32], &[0u8; 16], "receive/transmit 应填当前 NTP");
    // receive 与 transmit 都是「现在」，应完全相等。
    assert_eq!(&timing_reply[16..24], &timing_reply[24..32]);

    // ---- 元数据 ----
    sender.set_volume(-20.0f32).await.unwrap();
    sender.set_progress(0, 1_000, 60_000).await.unwrap();
    sender
        .set_metadata("标题", "歌手", "专辑", 60_000)
        .await
        .unwrap();
    sender.set_artwork(&[0xFF, 0xD8, 0xFF, 0xD9]).await.unwrap();

    // ---- 音频：两帧 352 samples（16ms）----
    let pcm = vec![0u8; 1408 * 2];
    sender.write_frames(&pcm).await.unwrap();
    sender.flush().await.unwrap();
    sender.teardown().await.unwrap();

    // ---- 收 RTSP 请求并断言 ----
    let requests = server.await.expect("mock 接收端任务不应 panic").expect("mock 接收端不应出错");
    let methods: Vec<&str> = requests.iter().map(|request| request.method.as_str()).collect();
    assert_eq!(
        methods,
        vec![
            "ANNOUNCE",
            "SETUP",
            "RECORD",
            "SET_PARAMETER",
            "SET_PARAMETER",
            "SET_PARAMETER",
            "SET_PARAMETER",
            "FLUSH",
            "TEARDOWN",
        ],
        "RTSP 方法顺序应符合握手/控制流程"
    );

    // CSeq 从 1 起严格递增；每个请求都必须带 User-Agent 与唯一的 Client-Instance。
    let mut expected_cseq = 1u32;
    let mut client_instance: Option<&str> = None;
    for request in &requests {
        let cseq = request
            .header("cseq")
            .expect("每个请求都要带 CSeq")
            .parse::<u32>()
            .unwrap();
        assert_eq!(cseq, expected_cseq, "CSeq 应连续递增");
        expected_cseq += 1;
        assert_eq!(
            request.header("user-agent"),
            Some("AirPlay/1.0"),
            "缺 User-Agent 会让 shairport-sync 段错误"
        );
        let instance = request.header("client-instance").expect("必须带 Client-Instance");
        assert!(
            instance.starts_with("raop_") && instance.len() > "raop_".len(),
            "Client-Instance 形如 raop_<hex>，实际 {instance:?}"
        );
        match client_instance {
            Some(first) => assert_eq!(first, instance, "同一会话内 Client-Instance 必须一致"),
            None => client_instance = Some(instance),
        }
        assert_eq!(request.header("dacp-id"), Some("AABBCCDDEEFF"));
        assert_eq!(request.header("active-remote"), Some("42"));
    }

    // ANNOUNCE：SDP body + 会话 URL。
    let announce = &requests[0];
    assert_eq!(
        announce.header("content-type"),
        Some("application/sdp"),
        "ANNOUNCE 必须声明 SDP"
    );
    let sdp = announce.body_text();
    for line in [
        "v=0\r\n",
        "s=iTunes\r\n",
        "c=IN IP4 127.0.0.1\r\n",
        "t=0 0\r\n",
        "m=audio 0 RTP/AVP 96\r\n",
        "a=rtpmap:96 AppleLossless\r\n",
        "a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n",
        "a=control:rtsp://127.0.0.1:",
    ] {
        assert!(sdp.contains(line), "SDP 缺少 {line:?}：\n{sdp}");
    }
    let session_id = announce.url.rsplit('/').next().unwrap();
    assert_eq!(session_id.len(), 10, "ANNOUNCE URL 里的 session_id 是 10 位");
    assert!(session_id.chars().all(|c| c.is_ascii_digit()));
    assert!(sdp.contains(&format!("o=iTunes {session_id} 0 IN IP4 127.0.0.1\r\n")));

    // SETUP：控制 URL、UDP 传输参数。
    let setup = &requests[1];
    assert!(setup.url.ends_with("/stream"), "SETUP 应打到 /stream：{}", setup.url);
    let transport = setup.header("transport").expect("SETUP 必须带 Transport");
    assert!(transport.starts_with("RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;"));
    assert!(
        transport_port(transport, "control_port").is_some(),
        "SETUP 必须上报本端 control 端口：{transport}"
    );
    assert_eq!(
        transport_port(transport, "timing_port"),
        Some(timing_port),
        "SETUP 上报的 timing 端口应与实际监听端口一致"
    );

    // RECORD：Range + RTP-Info 必须与首个音频包一致（seq=1、rtptime=0）。
    let record = &requests[2];
    assert_eq!(record.header("range"), Some("npt=0-"));
    assert_eq!(record.header("rtp-info"), Some("seq=1;rtptime=0"));

    // 四条 SET_PARAMETER：音量、进度、DMAP 元数据、封面。
    let parameters = &requests[3..7];
    assert_eq!(parameters[0].body_text(), "volume: -20.000000\r\n");
    assert_eq!(parameters[0].header("content-type"), Some("text/parameters"));
    // 进度行的三个数字是 44100Hz 采样帧时间戳（DACP/libraop 语义），不是毫秒：
    // set_progress(0, 1000ms, 60000ms) 在当前 RTP ts=0 时换算为
    // started = 0 - 1000ms*44.1 = 0 - 44100（u32 回绕）= 4294923196；now = 0；
    // end = started + 60000ms*44.1 = started + 2646000。
    assert_eq!(
        parameters[1].body_text(),
        "progress: 4294923196/0/2601900\r\n"
    );
    assert_eq!(
        parameters[2].header("content-type"),
        Some("application/x-dmap-tagged")
    );
    let dmap = parameters[2].body.clone();
    assert_eq!(&dmap[0..4], b"mlit", "DMAP 容器必须是 mlit");
    assert!(find_subslice(&dmap, b"mikd").is_some());
    assert!(find_subslice(&dmap, b"minm").is_some());
    assert!(find_subslice(&dmap, b"asar").is_some());
    assert!(find_subslice(&dmap, b"asal").is_some());
    assert!(find_subslice(&dmap, b"astm").is_some());
    assert!(
        parameters[2].header("rtp-info").is_some(),
        "元数据要带 RTP-Info 对齐播放时间线"
    );
    assert_eq!(parameters[3].header("content-type"), Some("image/jpeg"));
    assert_eq!(parameters[3].body, vec![0xFF, 0xD8, 0xFF, 0xD9]);

    // FLUSH / TEARDOWN。
    let flush = &requests[7];
    assert_eq!(flush.header("session"), Some("A1B2C3D4"), "后续请求必须带 Session");
    let teardown = &requests[8];
    assert_eq!(teardown.header("session"), Some("A1B2C3D4"));
    assert!(teardown.url.ends_with("/stream"));

    // ---- 音频 RTP 包：12B 头 + 1412B 未压缩 ALAC ----
    let first_audio = recv_udp(&audio_sink, "第 1 个音频包").await;
    let second_audio = recv_udp(&audio_sink, "第 2 个音频包").await;
    assert_eq!(first_audio.len(), 12 + 1412, "音频包 = RTP 头 + ALAC 帧");
    assert_eq!(first_audio[0], 0x80, "RTP 版本 2");
    assert_eq!(first_audio[1], 0xE0, "首包 0x60 | marker 0x80");
    assert_eq!(second_audio[1], 0x60, "非首包只有 0x60");
    assert_eq!(u16::from_be_bytes([first_audio[2], first_audio[3]]), 1, "seq 从 1 开始");
    assert_eq!(
        u16::from_be_bytes([second_audio[2], second_audio[3]]),
        2,
        "seq 逐包 +1"
    );
    assert_eq!(
        u32::from_be_bytes([first_audio[4], first_audio[5], first_audio[6], first_audio[7]]),
        0,
        "首包 rtp timestamp = 0（与 RECORD RTP-Info 一致）"
    );
    assert_eq!(
        u32::from_be_bytes([second_audio[4], second_audio[5], second_audio[6], second_audio[7]]),
        352,
        "每包 +352 采样"
    );
    assert_eq!(&first_audio[8..12], &second_audio[8..12], "同一会话 SSRC 不变");
    // ALAC 载荷：全零样本时头部字节固定，END=7 在末尾。
    for audio in [&first_audio, &second_audio] {
        let payload = &audio[12..];
        assert_eq!(payload.len(), 1412);
        assert_eq!(payload[0], 0x20);
        assert_eq!(payload[2], 0x02);
        assert_eq!(payload[1411], 0xC0, "END=7 + 对齐补零");
    }

    // ---- sync 包：20 字节，字段顺序照 shairport rtp.c ----
    let sync = recv_udp(&control_sink, "sync 包").await;
    assert_eq!(sync.len(), 20);
    assert_eq!(sync[0], 0x80);
    assert_eq!(sync[1], 0xD4, "sync 类型 PT=84");
    assert_eq!(u16::from_be_bytes([sync[2], sync[3]]), 7, "固定 seq=7");
    assert_eq!(
        u32::from_be_bytes([sync[4], sync[5], sync[6], sync[7]]),
        352u32.wrapping_sub(11_025),
        "[4..8] 必须是 rtp_ts - 11025（顺序错会静音）"
    );
    assert_eq!(
        u32::from_be_bytes([sync[16], sync[17], sync[18], sync[19]]),
        352,
        "[16..20] 是下一包的 RTP 时间戳"
    );
    // NTP 秒应该在 2026 年之后（NTP 纪元 1900 + Unix 偏移）。
    let ntp_seconds = u32::from_be_bytes([sync[8], sync[9], sync[10], sync[11]]);
    assert!(
        ntp_seconds > 3_900_000_000,
        "NTP 秒看起来不对：{ntp_seconds}（应先加 2208988800 偏移）"
    );
}

/// 接收端拒绝 ANNOUNCE 时，connect 必须返回 Err 而不是继续硬撑。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_fails_when_receiver_rejects_announce() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = vec![0u8; 4096];
        // 读到第一条请求后直接拒绝（真机上常见于通知/权限类错误）。
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"RTSP/1.0 403 Forbidden\r\nCSeq: 1\r\n\r\n")
            .await
            .unwrap();
        // 保持连接一会儿，避免发送端读到 EOF 而不是状态码。
        tokio::time::sleep(Duration::from_millis(100)).await;
    });

    let result = RaopSender::connect(RaopOptions {
        host: "127.0.0.1".to_string(),
        port,
        local_ip: None,
        dacp_id: None,
        active_remote: None,
    })
    .await;

    let error = match result {
        Ok(_) => panic!("接收端拒绝 ANNOUNCE 时 connect 必须失败"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("403"),
        "错误信息应带状态码，实际: {error}"
    );
    let _ = server.await;
}
