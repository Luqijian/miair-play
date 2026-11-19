//! P12 S5 网络传输层：把已验证的加密 RTSP 协议逻辑接上真实 TCP。
//!
//! 与 `sender.rs`（纯逻辑、golden vector 单测）分层：本模块只做 I/O —— TCP 连接、
//! 加密帧读写、响应重组。可用 mock 接收端（`tokio::net::TcpListener`）离线验证
//! 7 步字节流交互，不依赖 S0 真机门。
//!
//! 帧边界（报告 02 §5.3，A）：`uint16_le(N) ‖ ciphertext(N) ‖ tag(16)`；
//! 每个 RTSP 请求用 `seal_message` 分成若干帧，响应方向 counter 独立。

use super::rtsp_crypto::{self, TAG_LEN};
use super::sender::{EncryptedChannel, RtspRequest, RtspResponse, MAX_FRAME_HINT};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

/// 单帧/整体 I/O 超时（防止对端无响应时永久阻塞）。
const IO_TIMEOUT: Duration = Duration::from_secs(15);

/// 一条加密 RTSP 会话（TCP + 双向 KeyPair + CSeq + 读缓冲）。
pub struct EncryptedSession {
    stream: TcpStream,
    channel: EncryptedChannel,
    /// 已解密但尚未被完整响应消费的明文。
    read_buf: Vec<u8>,
}

impl EncryptedSession {
    /// 由配对 EncryptionKey 建立会话：TCP 连到接收端控制端口 + 派生 Control-Salt 密钥。
    pub async fn connect(
        host: &str,
        port: u16,
        ek: &[u8],
    ) -> Result<Self, String> {
        let addr = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("解析 {host}:{port} 失败: {e}"))?
            .find(|a| a.is_ipv4())
            .ok_or_else(|| format!("{host}:{port} 无 IPv4 地址"))?;
        let stream = timeout(IO_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| "TCP 连接超时".to_string())?
            .map_err(|e| format!("TCP 连接失败: {e}"))?;
        Ok(Self {
            stream,
            channel: EncryptedChannel::from_encryption_key(ek)?,
            read_buf: Vec::new(),
        })
    }

    /// 从已建立的 TcpStream 构造（mock 测试用，绕过 DNS）。
    pub fn from_stream(stream: TcpStream, ek: &[u8]) -> Result<Self, String> {
        Ok(Self {
            stream,
            channel: EncryptedChannel::from_encryption_key(ek)?,
            read_buf: Vec::new(),
        })
    }

    /// 分配下一个 CSeq（构造请求时用）。
    pub fn next_cseq(&mut self) -> u32 {
        self.channel.next_cseq()
    }

    /// 发送一条请求并读回 200/其它响应（加密全量）。
    pub async fn send_request(&mut self, req: &RtspRequest) -> Result<RtspResponse, String> {
        let frames = self.channel.seal_request(req)?;
        for frame in &frames {
            timeout(IO_TIMEOUT, self.stream.write_all(frame))
                .await
                .map_err(|_| format!("{} {} 发送超时", req.method, req.uri))?
                .map_err(|e| format!("{} {} 发送失败: {e}", req.method, req.uri))?;
        }
        self.read_message().await
    }

    /// 读一帧加密帧并解密（按 2B LE 长度边界）。
    async fn read_frame(&mut self) -> Result<Vec<u8>, String> {
        let mut prefix = [0u8; 2];
        timeout(IO_TIMEOUT, self.stream.read_exact(&mut prefix))
            .await
            .map_err(|_| "读取帧长度前缀超时".to_string())?
            .map_err(|e| format!("读取帧长度前缀失败: {e}"))?;
        let n = u16::from_le_bytes(prefix) as usize;
        if n > rtsp_crypto::MAX_CHUNK {
            return Err(format!("帧声明长度 {n} 超过上限"));
        }
        let mut rest = vec![0u8; n + TAG_LEN];
        timeout(IO_TIMEOUT, self.stream.read_exact(&mut rest))
            .await
            .map_err(|_| format!("读取 {n}B 密文超时"))?
            .map_err(|e| format!("读取密文失败: {e}"))?;
        let mut frame = Vec::with_capacity(2 + rest.len());
        frame.extend_from_slice(&prefix);
        frame.extend_from_slice(&rest);
        self.channel
            .read
            .open_frame(&frame)
            .map_err(|e| format!("帧解密失败: {e}"))
    }

    /// 持续读帧直到拼出一条完整 RTSP 响应。
    async fn read_message(&mut self) -> Result<RtspResponse, String> {
        loop {
            if let Some((resp, consumed)) = try_parse_full(&self.read_buf)? {
                self.read_buf.drain(..consumed);
                return Ok(resp);
            }
            if self.read_buf.len() > 16 * MAX_FRAME_HINT {
                return Err(format!("响应缓冲超过 {}B，放弃", 16 * MAX_FRAME_HINT));
            }
            let frame = self.read_frame().await?;
            self.read_buf.extend_from_slice(&frame);
        }
    }
}

/// 尝试从明文中解析出一条完整 RTSP 响应（含 Content-Length body）。
/// 返回 `(响应, 已消费字节数)`；不完整返回 `Ok(None)`。
fn try_parse_full(buf: &[u8]) -> Result<Option<(RtspResponse, usize)>, String> {
    let split = match buf.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(p) => p,
        None => return Ok(None),
    };
    let head_end = split + 4;
    let head = std::str::from_utf8(&buf[..split]).map_err(|e| format!("响应头非 UTF-8: {e}"))?;
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    if !status.starts_with("RTSP/1.0 ") {
        return Err(format!("非法状态行: {status:?}"));
    }
    let content_len = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let total = head_end + content_len;
    if buf.len() < total {
        return Ok(None);
    }
    let resp = RtspResponse::parse(&buf[..total])?;
    Ok(Some((resp, total)))
}

// ---------------------------------------------------------------------------
// mock 接收端集成测试：验证加密帧字节流交互，不依赖真机/S0
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ap2_std::rtsp_crypto::KeyPair;
    use tokio::net::TcpListener;

    const EK: &[u8] = b"test-encryption-key-0123456789abcdef";

    /// 服务端视角：解密 C→S 用 Control-Write key，加密 S→C 用 Control-Read key
    /// （同一方向收发共享同一 key，见 rtsp_crypto 澄清）。
    fn server_keys() -> (KeyPair, KeyPair) {
        let c2s = rtsp_crypto::derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let s2c = rtsp_crypto::derive_key(EK, b"Control-Salt", b"Control-Read-Encryption-Key").unwrap();
        (KeyPair::from_key(c2s), KeyPair::from_key(s2c))
    }

    async fn read_exact_frame(stream: &mut TcpStream, key: &mut KeyPair) -> Vec<u8> {
        let mut prefix = [0u8; 2];
        stream.read_exact(&mut prefix).await.unwrap();
        let n = u16::from_le_bytes(prefix) as usize;
        let mut rest = vec![0u8; n + TAG_LEN];
        stream.read_exact(&mut rest).await.unwrap();
        let mut frame = Vec::new();
        frame.extend_from_slice(&prefix);
        frame.extend_from_slice(&rest);
        key.open_frame(&frame).unwrap()
    }

    #[tokio::test]
    async fn encrypted_session_exchanges_framed_rtsp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (mut s_read, mut s_write) = server_keys();
            // 读客户端 GET /info（可能多帧，累积到 \r\n\r\n + body）
            let mut req = Vec::new();
            loop {
                req.extend_from_slice(&read_exact_frame(&mut sock, &mut s_read).await);
                if let Some(p) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    let text = String::from_utf8_lossy(&req[..p + 4]);
                    if text.starts_with("GET /info") {
                        break;
                    }
                }
            }
            assert!(String::from_utf8_lossy(&req).contains("txtAirPlay"));
            // 分两帧回一个带 body 的响应，验证重组
            let resp = b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Type: application/x-plist\r\nContent-Length: 4\r\n\r\nabcd";
            for chunk in resp.chunks(20) {
                let f = s_write.seal_frame(chunk).unwrap();
                sock.write_all(&f).await.unwrap();
            }
        });

        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut session = EncryptedSession::from_stream(stream, EK).unwrap();
        let cseq = session.next_cseq();
        assert_eq!(cseq, 1);
        let req = RtspRequest::new("GET", "/info", cseq)
            .header("Content-Type", "application/x-plist")
            .body(super::super::sender::get_info_body(), "application/x-plist");
        let resp = session.send_request(&req).await.unwrap();
        assert_eq!(resp.status_code, 200);
        assert_eq!(resp.get_header("CSeq"), Some("1"));
        assert_eq!(resp.body, b"abcd");
        server.await.unwrap();
    }
}
