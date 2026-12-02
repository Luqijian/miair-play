//! 封面图（artwork）取回与分发。
//!
//! 手机 `SetMediaInfo(0x0012)` 里的 `mCoverUrl` / `mArt` 可能是：
//! - `http://…`：手机侧媒体服务地址（同网段可直接 GET）；
//! - `data:image/jpeg;base64,…`：内联图片；
//! - 裸 base64（部分 App 把 `mArt` 直接塞成 base64）。
//!
//! 取回后：① 供 WebUI `/api/artwork` 显示；② 通过 AP2 `SET_PARAMETER image/jpeg`
//! 转发给 AirPlay 接收端。同一 URL 只下载一次（投送过程中 SetMediaInfo 会反复推送）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

/// 单张封面上限（超过视为异常载荷，避免把内存写爆）。
const MAX_ARTWORK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Artwork {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub version: u64,
}

static CURRENT: OnceLock<Mutex<Option<Artwork>>> = OnceLock::new();
static VERSION: AtomicU64 = AtomicU64::new(0);
static LAST_SOURCE: OnceLock<Mutex<String>> = OnceLock::new();
/// 失败来源与时间：同一 URL 失败后 10 秒内不重试（避免每秒重试刷日志），
/// 但超过窗口允许重试（首次失败常因临时服务未起）。
static LAST_FAILED: OnceLock<Mutex<Option<(String, std::time::Instant)>>> = OnceLock::new();
static TX: OnceLock<watch::Sender<u64>> = OnceLock::new();

fn current_slot() -> &'static Mutex<Option<Artwork>> {
    CURRENT.get_or_init(|| Mutex::new(None))
}

fn last_source() -> &'static Mutex<String> {
    LAST_SOURCE.get_or_init(|| Mutex::new(String::new()))
}

fn last_failed() -> &'static Mutex<Option<(String, std::time::Instant)>> {
    LAST_FAILED.get_or_init(|| Mutex::new(None))
}

fn recently_failed(source: &str) -> bool {
    last_failed()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(s, t)| s == source && t.elapsed().as_secs() < 10))
        .unwrap_or(false)
}

/// AP2 发送任务订阅封面版本变化（`changed()` 返回即表示有新封面）。
pub fn subscribe() -> watch::Receiver<u64> {
    TX.get_or_init(|| {
        let (tx, _rx) = watch::channel(0u64);
        tx
    })
    .subscribe()
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn snapshot() -> Option<Artwork> {
    current_slot().lock().ok().and_then(|g| g.clone())
}

/// 清空封面（会话结束，避免下一首沿用旧图）。
pub fn clear() {
    if let Ok(mut guard) = current_slot().lock() {
        *guard = None;
    }
    if let Ok(mut guard) = last_source().lock() {
        guard.clear();
    }
    // 指纹一并归零：清空后手机重推同一封面必须重新发布（version 从 1 再计），
    // 否则指纹仍命中会跳过、WebUI/接收端拿不到新封面。
    if let Ok(mut guard) = art_checksum().lock() {
        *guard = 0;
    }
    publish_version(0);
}

fn publish_version(version: u64) {
    VERSION.store(version, Ordering::Relaxed);
    if let Some(tx) = TX.get() {
        let _ = tx.send(version);
    }
}

/// 提交一个封面来源（异步取回，不阻塞控制帧处理）。
///
/// 相同来源与上次成功取回的一致时直接跳过：投送过程中手机会反复推送
/// `SetMediaInfo`，重复下载没有意义。
pub fn submit(source: &str) {
    let source = source.trim().to_string();
    if source.is_empty() {
        return;
    }
    if let Ok(guard) = last_source().lock() {
        if *guard == source {
            return;
        }
    }
    if recently_failed(&source) {
        return;
    }
    tokio::spawn(async move {
        match fetch_now(&source).await {
            Ok(size) => {
                log::info!(
                    "封面已获取: {} ({}KB)",
                    short_source(&source),
                    size / 1024
                );
                crate::web::emit("info", "封面已更新", &format!("{}KB", size / 1024));
            }
            Err(e) => {
                log::info!("封面取回失败: {} — {e}", short_source(&source));
                if let Ok(mut guard) = last_failed().lock() {
                    *guard = Some((source.clone(), std::time::Instant::now()));
                }
            }
        }
    });
}

/// 直接提交封面字节（手机 SetMediaInfo mArt 内嵌位图走这条通道，无需取回）。
/// 去重：与当前封面字节长度+简单校验和一致时跳过（手机会反复推送同一首）。
pub fn submit_bytes(bytes: Vec<u8>) {
    if bytes.len() < 64 {
        return;
    }
    let mime = sniff_mime(&bytes).to_string();
    if mime == "application/octet-stream" {
        log::debug!("mArt 字节不是已识别的图片格式（{}B），忽略", bytes.len());
        return;
    }
    // 去重指纹取自「原始输入的稳定内容」而非转码后的 JPEG：真机观测（2026-12-02）
    // 手机每 ~4s 重推同一封面时 WebP 字节本身就有差异（不同编码实例），转码出的
    // JPEG 也随之不同，旧的 JPEG 校验和永远不命中 → 每 4s 白转码一次。WebP 先
    // 解码成像素缓冲再取指纹，同图不同码也能命中。
    let fingerprint = artwork_fingerprint(&bytes, &mime);
    if let Ok(guard) = art_checksum().lock() {
        if *guard == fingerprint {
            return;
        }
    }
    let (bytes, mime) = to_jpeg(bytes, &mime);
    let version = version() + 1;
    if let Ok(mut guard) = current_slot().lock() {
        *guard = Some(Artwork { bytes: bytes.clone(), mime: mime.clone(), version });
    }
    if let Ok(mut guard) = art_checksum().lock() {
        *guard = fingerprint;
    }
    publish_version(version);
    persist(&bytes, &mime);
    log::info!("封面已获取: 内嵌位图 ({}KB, {})", bytes.len() / 1024, mime);
    crate::web::emit("info", "封面已更新", &format!("{}KB", bytes.len() / 1024));
}

/// 封面去重指纹：JPEG/其他格式按原始字节；WebP 解码后按像素缓冲（同一图像
/// 的不同 WebP 编码也能命中，见 `submit_bytes` 内注释）。解码失败回落字节指纹。
fn artwork_fingerprint(bytes: &[u8], mime: &str) -> u64 {
    let fold = |data: &[u8]| {
        data.iter().fold(0xcbf29ce484222325u64, |acc, b| {
            (acc ^ (*b as u64)).wrapping_mul(0x100000001b3)
        })
    };
    if mime == "image/webp" {
        if let Some((_, _, _, pixels)) = decode_webp(bytes) {
            return fold(&pixels);
        }
    }
    fold(bytes)
}

/// 解码 WebP 为像素缓冲；失败/超限返回 None（调用方保留原图）。
fn decode_webp(bytes: &[u8]) -> Option<(u32, u32, usize, Vec<u8>)> {
    let mut dec = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (w, h) = dec.dimensions();
    // 无 alpha 的 WebP 输出 3B/像素（RGB），有 alpha 为 4B
    let bpp = if dec.has_alpha() { 4 } else { 3 };
    let mut buf = vec![0u8; w as usize * h as usize * bpp];
    dec.read_image(&mut buf).ok()?;
    Some((w, h, bpp, buf))
}

/// 非 JPEG 封面统一转码为 JPEG。classic RAOP 接收端（AirConnect raop_server.c）只
/// 接受 Content-Type 含 image/jpeg 的 artwork，手机 mArt 是 WebP——不转码则 SHIELD
/// 等 AirCast 设备黑封面（SET_PARAMETER 被静默无视）。JPEG 直通；WebP 解码→JPEG
/// 重编码；其余格式原样保留。转码失败保留原图并告警（WebUI/AP2 路径对 JPEG 同样兼容）。
fn to_jpeg(bytes: Vec<u8>, mime: &str) -> (Vec<u8>, String) {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return (bytes, mime.to_string());
    }
    let is_webp = bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
    if !is_webp {
        return (bytes, mime.to_string());
    }
    let (w, h, bpp, pixels) = match decode_webp(&bytes) {
        Some(v) => v,
        None => {
            log::warn!("封面 WebP 解码失败，保留原图");
            return (bytes, mime.to_string());
        }
    };
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        log::warn!("封面尺寸 {}×{} 超出 JPEG 上限，保留原图", w, h);
        return (bytes, mime.to_string());
    }
    let color = if bpp == 4 {
        jpeg_encoder::ColorType::Rgba
    } else {
        jpeg_encoder::ColorType::Rgb
    };
    let mut out = Vec::new();
    let encode =
        jpeg_encoder::Encoder::new(&mut out, 85).encode(&pixels, w as u16, h as u16, color);
    match encode {
        Ok(()) => {
            log::info!(
                "封面已转码 WebP→JPEG ({}×{}, {}KB→{}KB)",
                w,
                h,
                bytes.len() / 1024,
                out.len() / 1024
            );
            (out, "image/jpeg".to_string())
        }
        Err(e) => {
            log::warn!("封面 JPEG 编码失败，保留原图: {e}");
            (bytes, mime.to_string())
        }
    }
}

fn art_checksum() -> &'static Mutex<u64> {
    static ART_CHECKSUM: OnceLock<Mutex<u64>> = OnceLock::new();
    ART_CHECKSUM.get_or_init(|| Mutex::new(0))
}

/// 同步取回并写入当前封面（供 `POST /api/artwork` 立即返回结果）。
pub async fn fetch_now(source: &str) -> Result<usize, String> {
    let (bytes, mime) = fetch(source).await?;
    let (bytes, mime) = to_jpeg(bytes, &mime);
    let version = version() + 1;
    if let Ok(mut guard) = current_slot().lock() {
        *guard = Some(Artwork { bytes: bytes.clone(), mime: mime.clone(), version });
    }
    if let Ok(mut guard) = last_source().lock() {
        *guard = source.to_string();
    }
    if let Ok(mut guard) = last_failed().lock() {
        *guard = None;
    }
    publish_version(version);
    persist(&bytes, &mime);
    Ok(bytes.len())
}

fn short_source(source: &str) -> String {
    if source.len() <= 72 {
        source.replace('\n', " ")
    } else {
        format!("{}…", &source[..72])
    }
}

/// 落盘到 `/data`，便于排查与人工取用（失败不影响主链路）。
fn persist(bytes: &[u8], mime: &str) {
    let ext = if mime.contains("png") { "png" } else { "jpg" };
    let path = format!("/data/artwork-current.{ext}");
    if let Err(e) = std::fs::write(&path, bytes) {
        log::debug!("封面落盘失败 {path}: {e}");
    }
}

async fn fetch(source: &str) -> Result<(Vec<u8>, String), String> {
    if let Some(rest) = source.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',').ok_or("data URI 缺少逗号")?;
        if !meta.contains("base64") {
            return Err("仅支持 base64 编码的 data URI".into());
        }
        let bytes = decode_base64(payload)?;
        return Ok((bytes.clone(), sniff_mime(&bytes)));
    }
    if let Some(url) = source.strip_prefix("http://") {
        return http_get(url).await;
    }
    if source.starts_with("https://") {
        return Err("暂不支持 https 封面地址".into());
    }
    // 裸 base64（部分 App 的 mArt 字段）
    if source.len() > 256 {
        if let Ok(bytes) = decode_base64(source) {
            if !bytes.is_empty() {
                return Ok((bytes.clone(), sniff_mime(&bytes)));
            }
        }
    }
    Err("无法识别的封面来源".into())
}

fn sniff_mime(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg".into()
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png".into()
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp".into()
    } else {
        "application/octet-stream".into()
    }
}

/// SSRF 加固（S1-10）：校验 http 封面 URL 的目标主机。
/// - 拒绝回环（127.0.0.0/8、::1）、链路本地（169.254.0.0/16）、私网
///   （10/8、172.16/12、192.168/16）——除非设置 MIAIR_ARTWORK_ALLOW_PRIVATE=1
///   （默认拒绝；典型封面是用户手动填的公网 URL）。
/// - data: 来源不经过此处（fetch 分支直解 base64）。
/// - 同时供 `GET /api/artwork`（手机推送）与 `POST /api/artwork`（手动指定）
///   复用：校验在 http_get 内统一执行。
fn reject_private_host(host: &str) -> Result<(), String> {
    let allow_private = std::env::var("MIAIR_ARTWORK_ALLOW_PRIVATE")
        .map(|v| v == "1")
        .unwrap_or(false);
    if allow_private {
        return Ok(());
    }
    // 先尝试 IP 字面量；域名再解析，任一解析结果落在受限网段即拒绝。
    let mut addrs: Vec<std::net::IpAddr> = Vec::new();
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        addrs.push(ip);
    } else {
        let probe = format!("{host}:0");
        match std::net::ToSocketAddrs::to_socket_addrs(probe.as_str()) {
            Ok(iter) => addrs.extend(iter.map(|s| s.ip())),
            Err(_) => return Err(format!("无法解析封面主机 {host}")),
        }
    }
    for ip in &addrs {
        let blocked = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => {
                // is_unique_local() 在 rust 1.83 仍 unstable，手写判断（fc00::/7）
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
            }
        };
        if blocked {
            return Err(format!("封面地址 {host} 指向内网/回环，已拒绝 (SSRF 防护)"));
        }
    }
    Ok(())
}

/// 最小 HTTP/1.1 GET（只支持 http://，手机侧封面服务都是明文）。
///
/// 注意：本实现**不跟随重定向**（自写 TCP，3xx 直接按「非 200」报错处理），
/// 这同时是 SSRF 防护的一部分——重定向无法把请求带去未校验的内网地址。
async fn http_get(url: &str) -> Result<(Vec<u8>, String), String> {
    let (host_port, path) = match url.split_once('/') {
        Some((host, rest)) => (host, format!("/{rest}")),
        None => (url, "/".to_string()),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| "端口非法")?),
        None => (host_port.to_string(), 80),
    };
    reject_private_host(&host)?;
    let mut stream = tokio::time::timeout(Duration::from_secs(4), TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| "连接封面服务超时")?
        .map_err(|e| format!("连接 {host}:{port} 失败: {e}"))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUser-Agent: MiAirPlay/0.3\r\nAccept: image/*,*/*\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("请求封面失败: {e}"))?;

    let mut raw = Vec::with_capacity(64 * 1024);
    let mut buf = [0u8; 16 * 1024];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(6), stream.read(&mut buf))
            .await
            .map_err(|_| "读取封面超时")?
            .map_err(|e| format!("读取封面失败: {e}"))?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..read]);
        if raw.len() > MAX_ARTWORK_BYTES + 64 * 1024 {
            return Err("封面响应过大".into());
        }
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("封面响应缺少头部分隔")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = raw[split + 4..].to_vec();
    let mut status_ok = false;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    let mut content_type = String::new();
    for (i, line) in head.split("\r\n").enumerate() {
        if i == 0 {
            status_ok = line.split_whitespace().nth(1).map(|c| c == "200").unwrap_or(false);
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().ok();
            } else if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = value.split(';').next().unwrap_or("").trim().to_string();
            }
        }
    }
    if !status_ok {
        return Err("封面服务返回非 200".into());
    }
    let body = if chunked { decode_chunked(&body)? } else { body };
    let body = match content_length {
        Some(len) if len <= body.len() => body[..len].to_vec(),
        _ => body,
    };
    if body.is_empty() {
        return Err("封面响应体为空".into());
    }
    if body.len() > MAX_ARTWORK_BYTES {
        return Err("封面超过 4MB".into());
    }
    let mime = if content_type.starts_with("image/") {
        content_type
    } else {
        sniff_mime(&body)
    };
    Ok((body, mime))
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut index = 0usize;
    loop {
        let line_end = body[index..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("chunk 长度行不完整")?
            + index;
        let line = String::from_utf8_lossy(&body[index..line_end]).to_string();
        let size_text = line.split(';').next().unwrap_or("").trim().to_string();
        let size = usize::from_str_radix(&size_text, 16).map_err(|_| "chunk 长度非法")?;
        index = line_end + 2;
        if size == 0 {
            break;
        }
        if index + size > body.len() {
            return Err("chunk 数据不完整".into());
        }
        out.extend_from_slice(&body[index..index + size]);
        index += size + 2;
        if out.len() > MAX_ARTWORK_BYTES {
            return Err("封面超过 4MB".into());
        }
    }
    Ok(out)
}

/// 标准 base64 解码（容忍换行/空白，缺省 padding 自动补齐）。
fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for ch in text.bytes() {
        let value = match ch {
            b'A'..=b'Z' => ch - b'A',
            b'a'..=b'z' => ch - b'a' + 26,
            b'0'..=b'9' => ch - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err("base64 含非法字符".into()),
        } as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_with_padding_and_whitespace() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVs\nbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        // URL-safe 变体
        assert_eq!(decode_base64("-_8=").unwrap(), vec![0xFB, 0xFF]);
    }

    #[test]
    fn sniffs_image_formats() {
        assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), "image/jpeg");
        assert_eq!(sniff_mime(&[0x89, b'P', b'N', b'G', 0x0D]), "image/png");
        assert_eq!(sniff_mime(b"RIFF0000WEBPVP8 "), "image/webp");
        assert_eq!(sniff_mime(b"plain text"), "application/octet-stream");
    }

    #[test]
    fn webp_transcodes_to_jpeg() {
        // ffmpeg 生成的 16×16 无损 WebP（红色纯色）
        use base64::Engine as _;
        let webp = base64::engine::general_purpose::STANDARD
            .decode("UklGRhwAAABXRUJQVlA4TA8AAAAvD8ADAAcQ9Y/+ByKi/wEA")
            .unwrap();
        assert_eq!(sniff_mime(&webp), "image/webp");

        let (out, mime) = to_jpeg(webp.clone(), "image/webp");
        assert_eq!(mime, "image/jpeg");
        assert_eq!(sniff_mime(&out), "image/jpeg", "输出必须是合法 JPEG");

        // 同一份图重复提交按转码后字节去重（submit_bytes 以 JPEG 校验和存储）
        let (out2, _) = to_jpeg(webp, "image/webp");
        assert_eq!(out, out2);
    }

    #[test]
    fn jpeg_passthrough_untouched() {
        // JPEG SOI 头直接直通，不做任何重编码
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let (out, mime) = to_jpeg(jpeg.clone(), "image/jpeg");
        assert_eq!(out, jpeg);
        assert_eq!(mime, "image/jpeg");
    }

    #[test]
    fn decodes_chunked_body() {
        let body = b"4\r\nabcd\r\n3\r\nefg\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(body).unwrap(), b"abcdefg");
    }

    #[test]
    fn rejects_non_base64_payload() {
        assert!(decode_base64("不是 base64!!").is_err());
    }

    #[test]
    fn ssrf_guard_rejects_private_targets() {
        assert!(reject_private_host("127.0.0.1").is_err());
        assert!(reject_private_host("10.0.0.5").is_err());
        assert!(reject_private_host("172.16.1.1").is_err());
        assert!(reject_private_host("192.168.1.1").is_err());
        assert!(reject_private_host("169.254.169.254").is_err());
        assert!(reject_private_host("::1").is_err());
        assert!(reject_private_host("0.0.0.0").is_err());
    }
}
