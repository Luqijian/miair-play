//! classic RAOP（AirPlay 1）原生发送端。
//!
//! P11 阶段的可落盘实现：不再依赖 `raop_play` / `libraop` 子进程，而是在 Rust
//! 进程内直接完成 RTSP 协商（ANNOUNCE / SETUP / RECORD / SET_PARAMETER /
//! FLUSH / TEARDOWN）、ALAC 未压缩帧封装、RTP 音频分包、sync 包与 timing 应答。
//!
//! # 协议来源
//!
//! 本模块的线格式**不是猜的**，全部来自两条 A 级证据：
//!
//! 1. `scripts/raop_proto.py`：Python 原型，已在真机（shairport-sync 3.3.9）
//!    上验证出声，本文的 SDP / 5040 端口协商 / RTP 头 / sync 包 / timing 应答
//!    均照抄它。
//! 2. `downloads/libraop/`（cliraop，即当前 classic 路径在用的 `raop_play`
//!    源码）：`raop_client.c` / `rtsp_client.c` 是同一套协议的另一份实现，
//!    本文在 DMAP 元数据、tone 位布局、header 细节上以它为准。
//!
//! 关键坑（真机验证过，改顺序/缺字段会出问题）：
//!
//! * 每个 RTSP 请求都必须带 `User-Agent`——缺它会让 shairport-sync 段错误；
//! * timing UDP socket 必须在 SETUP **之前**打开（接收端可能立刻来询问）；
//! * sync 包字段顺序是 `type, seq, ts-latency, NTP秒, NTP小数, ts`，
//!   顺序错会让接收端判定 latency 非法而静音；
//! * ALAC 未压缩帧是 MSB-first 位流，1412 字节（见 [`alac_uncompressed_frame`]）。
//!
//! # 与任务书的已知偏差
//!
//! * DMAP 头里的 `mikd` 按 libraop（真机可用）写成「长度 1 + 字节 0x02」，
//!   而不是任务书里字面的 `00 00 00 02`（见 `encode_dmap_metadata` 注释）；
//! * `set_volume` 的入参用 `D: Into<f64>` 而非严格的 `f32`：任务书要求 f32，
//!   但 `classic.rs`（P11 接线，非本模块文件）已按 `volume_to_db()` 的 f64
//!   调用，泛型可同时兼容两者（f32 仍可直接传）。

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::Rng;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

use super::raop_crypto;

// ===========================================================================
// 常量
// ===========================================================================

/// RAOP 固定采样率：44.1 kHz / 16 bit / 立体声。
const RAOP_SAMPLE_RATE: u32 = 44_100;

/// 每个 ALAC 帧的采样帧数（352 帧 = 8ms@44.1k，AirPlay 1 的标准分包大小）。
const FRAMES_PER_ALAC_FRAME: usize = 352;

/// 每个 ALAC 帧包含的 i16 样本数：352 × 2 声道 = 704（交错 L,R）。
const ALAC_FRAME_SAMPLES: usize = FRAMES_PER_ALAC_FRAME * 2;

/// 每个 ALAC 帧对应的 PCM 字节数：704 × 2 = 1408（s16le 交错）。
const ALAC_FRAME_PCM_BYTES: usize = ALAC_FRAME_SAMPLES * 2;

/// 未压缩 ALAC 帧的线格式字节数（真机验证值：1412 字节）。
const ALAC_RAW_FRAME_BYTES: usize = 1412;

/// sync 包里的 latency（采样数）：11025 = 250ms@44.1k。
///
/// shairport/Apple 用「当前播放时间戳 - 250ms」告诉接收端校准时钟。
const RTP_LATENCY_SAMPLES: u32 = 11_025;

/// RTP 音频包的载荷类型字节：0x60（PT=96 的 marker 位由 first 标志叠加）。
const RTP_AUDIO_TYPE: u8 = 0x60;

/// RTP 固定头长度（V=2, PT, seq, timestamp, ssrc）。
const RTP_HEADER_BYTES: usize = 12;

/// RTP 头长度 + ALAC 载荷 = 单个音频 UDP 包长度。
const RTP_AUDIO_PACKET_BYTES: usize = RTP_HEADER_BYTES + ALAC_RAW_FRAME_BYTES;

/// sync 包长度（type=0xD4）。
const SYNC_PACKET_BYTES: usize = 20;

/// sync 包的固定序号：协议里没有真实含义，shairport/libraop 都写 7。
const SYNC_SEQUENCE: u16 = 7;

/// sync 包类型字节（PT=84 | marker）。
const SYNC_PACKET_TYPE: u8 = 0xD4;

/// timing 请求类型（PT=82，接收端来问「现在几点」）。
const TIMING_REQUEST_TYPE: u8 = 0x52;

/// timing 应答类型（PT=83）。
const TIMING_REPLY_TYPE: u8 = 0xD3;

/// NTP 纪元（1900-01-01）到 Unix 纪元（1970-01-01）的秒数。
const NTP_UNIX_EPOCH_DELTA: u64 = 2_208_988_800;

/// sync 包发送间隔。
const SYNC_INTERVAL: Duration = Duration::from_secs(1);

/// 音频节流：按「已发送采样数 vs 墙钟」派发，领先这么多就 sleep。
const PACE_LEAD: Duration = Duration::from_millis(50);

/// 音频节流：落后超过该阈值就丢弃过时帧（手机缓冲突发/握手期间囤积的旧音频）。
///
/// 注意：`write_frames` 批量入口的重锚阈值是 [`PACE_STALE`] 减去
/// [`PACE_LEAD`]（与逐包 due 的 lead 对齐），保证逐包 Drop 在正常批量边界
/// 不可达，只剩「极端积压」兜底语义——否则两阈值之间的死区会让 Drop 以
/// 到达速度空转（Zeno），成片丢内容（2026-11-29 平板真机实测）。
const PACE_STALE: Duration = Duration::from_millis(500);

/// 两次 write 间隔超过该值视为「流中断」（暂停后恢复），重锚墙钟而不是狂丢帧。
const PACE_RESUME_GAP: Duration = Duration::from_millis(1000);

/// 连续丢弃这么多包仍不收敛 → 判定节流时钟错锚，重锚墙钟接受现有延迟。
///
/// 真机教训（2026-11-29，HyperOS3 平板）：流出现 0.5~1s 的短暂停顿（小于
/// [`PACE_RESUME_GAP`]，不触发中断重锚）后，接收循环按接收节拍逐包丢弃——
/// 每丢一包媒体时钟快进 352/44100 ≈ 7.98ms，而下一包恰好 ~8ms 后才到，
/// 「追赶」速度 == 墙钟速度，滞后永远不收敛，音频被全部丢弃（Zeno 死锁，
/// 真机表现为无限刷「丢弃过时缓冲帧 N（落后 Xs）」+ 零 RTP 包发出）。
/// 手机流带有突发冗余能冲出该状态，按实时匀速到达的流则永久静音。
/// 此时唯一正确的动作是重锚墙钟接受延迟，恢复送流。
const PACE_REANCHOR_DROPS: u32 = 64;

/// RTSP 连接超时。
const RTSP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// RTSP 请求/响应超时。
const RTSP_TIMEOUT: Duration = Duration::from_secs(10);

/// 单次 RTSP 响应体上限（防御异常接收端给出超大 Content-Length）。
const MAX_RTSP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// 本端 SSRC：沿用原型/AP2 的 "MAP1"，接收端不校验，但保持全家一致便于抓包。
const DEFAULT_SSRC: u32 = 0x4D41_5031;

// ===========================================================================
// ALAC 未压缩帧
// ===========================================================================

/// MSB-first 位写入器：ALAC 帧要求按位、且高位先填。
///
/// 实现要点：`bits` 是当前已写入的位总数，目标字节是 `bits / 8`，
/// 目标位是 `7 - bits % 8`（MSB-first）。写满一个字节后自动扩展新字节。
struct BitWriter {
    buf: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    fn with_capacity(bytes: usize) -> Self {
        Self {
            buf: Vec::with_capacity(bytes),
            bits: 0,
        }
    }

    /// 写入 `count` 位的无符号值（高位先写，`count <= 32`）。
    fn write_bits(&mut self, value: u32, count: u32) {
        debug_assert!(count <= 32);
        for shift in (0..count).rev() {
            let bit = (value >> shift) & 1;
            let byte_index = self.bits / 8;
            let bit_index = 7 - (self.bits % 8);
            if byte_index >= self.buf.len() {
                self.buf.push(0);
            }
            if bit != 0 {
                self.buf[byte_index] |= 1 << bit_index;
            }
            self.bits += 1;
        }
    }

    /// 补 0 到字节边界（ALAC 帧尾 END 之后的对齐要求）。
    fn align_to_byte(&mut self) {
        let remainder = self.bits % 8;
        if remainder != 0 {
            self.write_bits(0, (8 - remainder) as u32);
        }
    }
}

/// 把 704 个交错 i16 样本封装成「未压缩 ALAC CPE 帧」（1412 字节）。
///
/// # 位布局（MSB-first，与 AirPlay 2 的 ALAC 帧一致，真机验证）
///
/// ```text
/// 3bit  tag = 1              // 1 = CPE（立体声对）
/// 4bit  element instance = 0 // 元素实例号
/// 12bit = 0                  // 保留
/// 1bit  has_size = 0         // 帧头不带 size 字段
/// 2bit  uncompressed bytes = 0 // 每样本字节数 - 1（0 → 2 字节 = 16bit）
/// 1bit  is_not_compressed = 1  // 本帧是裸 PCM，非熵编码
/// 352 × (L 16bit, R 16bit)   // 大端、MSB-first
/// 3bit  END = 7              // 元素结束标记
/// 补 0 到字节边界
/// ```
///
/// # 字节推导（全零样本时，供测试断言参考）
///
/// 头部位数 = 3 + 4 + 12 + 1 + 2 + 1 = 23 位。
///
/// * 首字节 = 高 8 位 `0010_0000` = `0x20`：`001` 是 CPE=1，接着 4 位 element=0，
///   再取 1 位保留 0；
/// * 第 3 字节（bit16..23）最后两位是 `10`（has_size=0、uncompressed=0 占 bit20/21，
///   bit22 是 is_not_compressed=1）→ `0x02`；
/// * 载荷共 704 × 16 = 11264 位，加头 23 位、END 3 位 = 11290 位，
///   向上取整 1412 字节（最后一字节只有 2 位有效数据 + 6 位补零）；
/// * END 三位落在 bit11287..11289：bit11287 是第 1411 个字节（下标 1410）的最低位，
///   bit11288/11289 是下标 1411 字节的最高两位 → 字节 1410 的最低位 = 1、
///   字节 1411 = `0b1100_0000` = `0xC0`。
///
/// 任务书里「首字节 0x60」是误记（那是 RTP 载荷类型字节），真实首字节是 `0x20`。
///
/// # Panics
///
/// `samples.len()` 必须恰好等于 704（352 帧 × 2 声道），否则 panic。
pub fn alac_uncompressed_frame(samples: &[i16]) -> Vec<u8> {
    assert_eq!(
        samples.len(),
        ALAC_FRAME_SAMPLES,
        "ALAC 未压缩帧需要 704 个交错样本（352 帧 × 立体声），实际 {}",
        samples.len()
    );

    let mut writer = BitWriter::with_capacity(ALAC_RAW_FRAME_BYTES);
    // 元素头：CPE + 实例号 + 保留位 + 无 size + 16bit + 未压缩标志。
    writer.write_bits(1, 3); // tag = CPE
    writer.write_bits(0, 4); // 元素实例号 = 0
    writer.write_bits(0, 12); // 保留
    writer.write_bits(0, 1); // has_size = 0
    writer.write_bits(0, 2); // uncompressed_bytes = 0（即 2 字节/样本）
    writer.write_bits(1, 1); // is_not_compressed = 1
    // 载荷：i16 原样按 16 位大端写入（MSB-first 等价于高字节在前）。
    for sample in samples {
        writer.write_bits(*sample as u16 as u32, 16);
    }
    // 元素结束标记 + 字节对齐。
    writer.write_bits(7, 3);
    writer.align_to_byte();

    let frame = writer.buf;
    debug_assert_eq!(
        frame.len(),
        ALAC_RAW_FRAME_BYTES,
        "ALAC 未压缩帧长度应为 {ALAC_RAW_FRAME_BYTES} 字节，实际 {}",
        frame.len()
    );
    frame
}

// ===========================================================================
// NTP / sync / timing
// ===========================================================================

/// 把 Unix 系统时间换算成 NTP 时间戳（秒 + 小数），NTP 纪元 = 1900-01-01。
///
/// 早于 Unix 纪元的时间按 0 处理（不该出现，防御式）。
fn ntp_from_unix(unix_time: SystemTime) -> (u32, u32) {
    let since_epoch = unix_time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let seconds = since_epoch
        .as_secs()
        .wrapping_add(NTP_UNIX_EPOCH_DELTA) as u32;
    // NTP 小数部分 = 纳秒 × 2^32 / 1e9（u64 内不会溢出：1e9 << 32 ≈ 4.29e18）。
    let fraction = ((since_epoch.subsec_nanos() as u64) << 32) / 1_000_000_000;
    (seconds, fraction as u32)
}

/// 构造 20 字节 sync 包（发往接收端 control_port，每 1 秒一次）。
///
/// # 布局（字段顺序经 shairport-sync `rtp.c:300-360` 与 libraop 双重验证）
///
/// ```text
/// [0]     0x80                     RTP 版本 2
/// [1]     0xD4                     PT=84 | marker
/// [2..4]  seq = 7                  固定值
/// [4..8]  rtp_ts - 11025           延迟补偿后的播放时间戳
/// [8..12] NTP 秒                    当前墙钟
/// [12..16] NTP 小数
/// [16..20] rtp_ts                   下一次音频包的 RTP 时间戳
/// ```
///
/// 注意：**不要**调换 [4..8] 与 [8..12]——顺序错了接收端会判定 latency
/// 非法，表现是协商全成功但完全没声音。
pub fn build_sync_packet(rtp_ts: u32, unix_time: SystemTime) -> [u8; SYNC_PACKET_BYTES] {
    let (ntp_sec, ntp_frac) = ntp_from_unix(unix_time);
    let mut packet = [0u8; SYNC_PACKET_BYTES];
    packet[0] = 0x80;
    packet[1] = SYNC_PACKET_TYPE;
    packet[2..4].copy_from_slice(&SYNC_SEQUENCE.to_be_bytes());
    packet[4..8].copy_from_slice(&rtp_ts.wrapping_sub(RTP_LATENCY_SAMPLES).to_be_bytes());
    packet[8..12].copy_from_slice(&ntp_sec.to_be_bytes());
    packet[12..16].copy_from_slice(&ntp_frac.to_be_bytes());
    packet[16..20].copy_from_slice(&rtp_ts.to_be_bytes());
    packet
}

/// 构造 timing 应答（32 字节）；请求不合法（太短 / 不是 PT=82）时返回 `None`。
///
/// # 布局
///
/// ```text
/// [0]     0x80
/// [1]     0xD3                     应答类型
/// [2..4]  seq                       原样回填
/// [4..8]  filler                    原样回填
/// [8..16] origin（接收端发送时间）   原样回填
/// [16..24] receive_time = 当前 NTP
/// [24..32] transmit_time = 当前 NTP
/// ```
///
/// 真机上 receive/transmit 都填「当前时间」即可（接收端只用差值估算 RTT）。
pub fn build_timing_reply(req: &[u8], now: SystemTime) -> Option<[u8; 32]> {
    if req.len() < 32 {
        return None;
    }
    // 接收端发来的是 0xD2（PT=82|marker）或 0x52；按类型低位判断。
    if req[1] & 0x7F != TIMING_REQUEST_TYPE {
        return None;
    }
    let (ntp_sec, ntp_frac) = ntp_from_unix(now);
    let mut reply = [0u8; 32];
    reply[0] = 0x80;
    reply[1] = TIMING_REPLY_TYPE;
    // seq + filler + origin 原样拷贝（[2..16]）。
    reply[2..16].copy_from_slice(&req[2..16]);
    reply[16..20].copy_from_slice(&ntp_sec.to_be_bytes());
    reply[20..24].copy_from_slice(&ntp_frac.to_be_bytes());
    reply[24..28].copy_from_slice(&ntp_sec.to_be_bytes());
    reply[28..32].copy_from_slice(&ntp_frac.to_be_bytes());
    Some(reply)
}

// ===========================================================================
// SDP
// ===========================================================================

/// 构造 ANNOUNCE 的 SDP body。
///
/// `local_ip` 是本机在到达接收端那条链路上的地址（由 UDP connect 反查，
/// 或调用方显式指定）；SDP 的 `c=` 行决定接收端往哪发 timing 请求。
///
/// `encryption` 为 `Some` 时插入 AP1 标准的加密两行（`a=rsaaeskey` /
/// `a=aesiv`），此时接收端按 `et=1` 解密音频载荷；为 `None` 时保持明文
/// ALAC（`et=0`，兼容只接受明文的私有接收端）。
fn build_sdp(
    session_id: &str,
    local_ip: &str,
    host: &str,
    port: u16,
    encryption: Option<&RaopEncryption>,
) -> String {
    let mut sdp = format!(
        "v=0\r\n\
         o=iTunes {session_id} 0 IN IP4 {local_ip}\r\n\
         s=iTunes\r\n\
         c=IN IP4 {local_ip}\r\n\
         t=0 0\r\n\
         m=audio 0 RTP/AVP 96\r\n\
         a=rtpmap:96 AppleLossless\r\n\
         a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n"
    );
    if let Some(encryption) = encryption {
        // 顺序与真实 iTunes / libraop 一致：rsaaeskey 在前，aesiv 在后，
        // 都在 a=control 之前；两处 base64 都必须去掉 `=` 填充。
        sdp.push_str(&format!(
            "a=rsaaeskey:{}\r\n",
            raop_crypto::base64_no_pad(&encryption.rsaaeskey)
        ));
        sdp.push_str(&format!(
            "a=aesiv:{}\r\n",
            raop_crypto::base64_no_pad(&encryption.iv)
        ));
    }
    sdp.push_str(&format!("a=control:rtsp://{host}:{port}/stream\r\n"));
    sdp
}

// ===========================================================================
// RTSP 响应解析
// ===========================================================================

/// 一条 RTSP 响应（头 + body）。
#[derive(Debug, Clone, Default)]
struct RtspResponse {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RtspResponse {
    /// 按名字取头（大小写不敏感；同名取第一个）。
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// 在字节串里找子串（`needle` 非空）。
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// 尝试从缓冲区解析一条完整 RTSP 响应。
///
/// 返回：
/// * `Ok(Some((响应, 消耗字节数)))`：解析成功；
/// * `Ok(None)`：数据还不够（body 未读满），继续读 TCP；
/// * `Err(_)`：格式错误（非 UTF-8 头、状态行非法、Content-Length 过大等）。
fn parse_rtsp_response(buf: &[u8]) -> io::Result<Option<(RtspResponse, usize)>> {
    let Some(header_end) = find_subslice(buf, b"\r\n\r\n") else {
        return Ok(None);
    };
    // 头部必须是 ASCII/UTF-8；接收端不会发非 ASCII 头。
    let head = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "RTSP 响应头不是合法 UTF-8"))?;

    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut status_parts = status_line.splitn(3, ' ');
    let protocol = status_parts.next().unwrap_or_default();
    let status = status_parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("RTSP 状态行非法: {status_line:?}"),
            )
        })?;
    let reason = status_parts.next().unwrap_or_default().to_string();
    if !protocol.starts_with("RTSP/") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RTSP 状态行缺少协议版本: {status_line:?}"),
        ));
    }

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.push((key.trim().to_string(), value.trim().to_string()));
        }
    }

    let content_length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > MAX_RTSP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RTSP 响应体过大: {content_length} 字节"),
        ));
    }

    let body_start = header_end + 4;
    let total = body_start + content_length;
    if buf.len() < total {
        return Ok(None);
    }
    Ok(Some((
        RtspResponse {
            status,
            reason,
            headers,
            body: buf[body_start..total].to_vec(),
        },
        total,
    )))
}

/// SETUP 响应里的三个接收端端口。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TransportPorts {
    server: Option<u16>,
    control: Option<u16>,
    timing: Option<u16>,
}

/// 从 Transport 头值里解析 `server_port` / `control_port` / `timing_port`。
///
/// 注意：这些端口在**响应 Transport 头的值内**，不是独立头（不同接收端
/// 两种写法都有，调用方应再兜底查一次独立头）。值可能是 `6000` 或 `6000-6001`
/// 区间写法，取第一个数字。
fn parse_transport_ports(value: &str) -> TransportPorts {
    let mut ports = TransportPorts::default();
    for part in value.split(';') {
        let Some((key, raw_value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let number = raw_value
            .trim()
            .split(['-', ','])
            .next()
            .unwrap_or_default()
            .trim()
            .parse::<u16>()
            .ok();
        let Some(number) = number else {
            continue;
        };
        match key.as_str() {
            "server_port" => ports.server = Some(number),
            "control_port" => ports.control = Some(number),
            "timing_port" => ports.timing = Some(number),
            _ => {}
        }
    }
    ports
}

/// Session 头值形如 `1A2B3C4D;timeout=60`，只取分号前的主体。
fn parse_session(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

// ===========================================================================
// DMAP 元数据
// ===========================================================================

/// 一个 DMAP 条目：`4B ASCII 标签 + 4B 大端长度 + 数据`。
fn dmap_item(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + data.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// 构造 `application/x-dmap-tagged` 元数据 body：`mlit` 容器 + 子项。
///
/// 布局与 libraop `rtsp_client.c:314-370`（`rtspcl_set_daap`）一致，
/// 也就是当前 classic 路径 `raop_play` 在真机上用的那一份：
///
/// ```text
/// mlit + 4B 子项总长
///   mikd + 00 00 00 01 + 0x02       // item kind = 2（曲目），长度 1 字节
///   minm + 4B 长度 + 标题 UTF-8
///   asar + 4B 长度 + 歌手
///   asal + 4B 长度 + 专辑
///   astm + 00 00 00 02 + 2B 大端毫秒 // DMAP 整型：长度 2 → uint16
/// ```
///
/// # 关于任务书的 `mikd + 00 00 00 02`
///
/// 任务书写的是「`mikd`+`00 00 00 02`」。按 DMAP 规范（`docs/drafts/12`：
/// `mikd` = item kind，类型 UInt8）和 libraop 的真实代码，`mikd` 后面是
/// 4 字节长度 `00 00 00 01` 再加 1 字节值 `0x02`；字面的 `00 00 00 02`
/// 只出现在后面 `astm` 的整型条目上。此处选择与真机验证过的 libraop
/// 完全一致（错误长度会让接收端把后续标签错位）。
pub(crate) fn encode_dmap_metadata(title: &str, artist: &str, album: &str, duration_ms: u64) -> Vec<u8> {
    let mut children = Vec::new();
    // item kind：2 = 曲目。
    children.extend_from_slice(&dmap_item(b"mikd", &[0x02]));
    for (tag, value) in [
        (b"minm", title),
        (b"asar", artist),
        (b"asal", album),
    ] {
        if !value.is_empty() {
            children.extend_from_slice(&dmap_item(tag, value.as_bytes()));
        }
    }
    if duration_ms > 0 {
        // 与 libraop 一致：长度 2 + 2 字节大端（DMAP 解析器按长度决定宽度）。
        let millis = duration_ms.min(u16::MAX as u64) as u16;
        children.extend_from_slice(&dmap_item(b"astm", &millis.to_be_bytes()));
    }
    dmap_item(b"mlit", &children)
}

// ===========================================================================
// 对外配置
// ===========================================================================

/// classic RAOP 连接参数。
#[derive(Debug, Clone)]
pub struct RaopOptions {
    /// 接收端主机名或 IPv4 地址。
    pub host: String,
    /// 接收端 RTSP 端口（AirPlay 1 默认 5000）。
    pub port: u16,
    /// 本机 SDP 宣告地址；`None` 时用 UDP connect 自动探测出口网卡地址。
    pub local_ip: Option<String>,
    /// 可选：DACP-ID 头（遥控器配对 ID，纯透传）。
    pub dacp_id: Option<String>,
    /// 可选：Active-Remote 头（遥控器 token，纯透传）。
    pub active_remote: Option<String>,
}

/// classic RAOP 的 `et=1` 音频加密参数（AP1 标准：RSA-OAEP 封 AES 密钥）。
///
/// `rsaaeskey` 是 16 字节 AES-128 密钥用接收端 RSA 公钥做 RSA-OAEP(SHA-1)
/// 后的 256 字节密文（SDP 里 base64 去填充）；`iv` 是每包 reset 的 CBC IV。
/// 二者都由 `announce()` 在每次会话开始时重新生成——真实 iTunes/iPhone
/// 也是每个会话一条新密钥。
#[derive(Clone)]
struct RaopEncryption {
    /// RSA-OAEP 封装后的 AES-128 密钥（256 字节，SDP `a=rsaaeskey`）。
    rsaaeskey: [u8; raop_crypto::RSA_KEY_BYTES],
    /// AES-128-CBC 的 IV（16 字节，SDP `a=aesiv`）。
    iv: [u8; raop_crypto::AES_BLOCK_BYTES],
    /// 明文 AES-128 密钥（只用于逐包加密载荷，不写到 SDP）。
    key: [u8; raop_crypto::AES_BLOCK_BYTES],
}

/// classic RAOP 发送端：一次连接 = 一条 RTSP 会话 + 3 个 UDP socket。
///
/// 生命周期：`connect()` 完成 ANNOUNCE/SETUP/RECORD 后返回；之后可反复
/// `write_frames` 喂 PCM、按需下发音量/进度/元数据/封面；结束时 `teardown()`
/// 或直接 drop（drop 会中止 timing 应答任务，但不会发 TEARDOWN）。
pub struct RaopSender {
    // ---- 连接参数与身份 ----
    host: String,
    port: u16,
    local_ip: IpAddr,
    remote_ip: IpAddr,
    client_instance: String,
    dacp_id: Option<String>,
    active_remote: Option<String>,
    /// `et=1` 音频加密参数；`None` 表示明文 ALAC（`et=0`）。
    encryption: Option<RaopEncryption>,

    // ---- RTSP 通道 ----
    tcp: TcpStream,
    read_buf: Vec<u8>,
    cseq: u32,
    session_id: String,
    session: String,

    // ---- UDP 通道 ----
    audio_sock: UdpSocket,
    control_sock: UdpSocket,
    audio_remote: Option<SocketAddr>,
    control_remote: Option<SocketAddr>,
    timing_task: Option<tokio::task::JoinHandle<()>>,

    // ---- RTP 状态 ----
    seq: u16,
    timestamp: u32,
    ssrc: u32,
    first_audio_packet: bool,

    // ---- 实时节流 ----
    pace_origin: Option<Instant>,
    last_write_at: Option<Instant>,
    paced_samples: u64,
    stale_drops: u64,
    consecutive_stale_drops: u32,
    sent_frames: u64,
    pcm_frame: [i16; ALAC_FRAME_SAMPLES],

    // ---- sync ----
    last_sync_at: Option<Instant>,
}

/// P13 真机教训（2026-11-28）：部分接收端（SteeBono/airplayreceiver 等严格
/// 实现）把 `Active-Remote` 当必填头，缺它就抛
/// `KeyNotFoundException: The given key 'Active-Remote'` 并直接断开，表现为
/// 「连接建立但从不回 RTSP 响应」（实测 `http_read_line timeout` + CLOSE_WAIT）。
/// 真实 iPhone 每条 RAOP 请求都带该头，所以这里对 `None` 兜底生成一个遥控器
/// token（纯透传，shairport-sync 只当日志/元数据，无副作用）。
fn fallback_active_remote(active_remote: Option<String>) -> Option<String> {
    Some(active_remote.unwrap_or_else(|| format!("{:010}", rand::random::<u32>())))
}

/// 是否启用 `et=1` 音频加密（环境变量 `MIAIR_RAOP_ENCRYPT=1`）。
///
/// 与 `classic.rs` 里 `raop_play` 子进程路径读同一个变量，保证两条实现
/// 的开关语义一致（子进程路径把它翻译成 `-e -u` 参数）。
fn raop_encryption_enabled() -> bool {
    std::env::var("MIAIR_RAOP_ENCRYPT").as_deref() == Ok("1")
}

impl RaopEncryption {
    /// 为一条新会话生成加密参数：随机 AES-128 密钥 + 随机 IV，密钥用
    /// AirPort Express 公开标准公钥做 RSA-OAEP(SHA-1) 封装。
    fn generate() -> Self {
        let mut key = [0u8; raop_crypto::AES_BLOCK_BYTES];
        let mut iv = [0u8; raop_crypto::AES_BLOCK_BYTES];
        rand::thread_rng().fill(&mut key[..]);
        rand::thread_rng().fill(&mut iv[..]);
        let rsaaeskey = raop_crypto::rsa_oaep_sha1_encrypt(&key);
        Self {
            rsaaeskey,
            iv,
            key,
        }
    }

    /// 按 RAOP 语义加密一个 RTP 载荷：12 字节 RTP 头不动，只加密载荷的
    /// 16 字节整块部分，尾部（1412 % 16 = 4 字节）保持明文。
    fn encrypt_payload(&self, payload: &mut [u8]) {
        raop_crypto::encrypt_audio_payload(&self.key, &self.iv, payload);
    }
}

impl RaopSender {
    /// 建立一条 classic RAOP 会话（TCP + 3 个 UDP socket + ANNOUNCE/SETUP/RECORD）。
    ///
    /// 返回时接收端已进入 `RECORD` 状态，可以直接 `write_frames` 推 PCM。
    pub async fn connect(opts: RaopOptions) -> io::Result<Self> {
        let RaopOptions {
            host,
            port,
            local_ip,
            dacp_id,
            active_remote,
        } = opts;

        if host.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "classic RAOP 接收端 host 为空",
            ));
        }

        // 1) 解析接收端地址。SDP 的 c= 行写死 `IN IP4`，所以只支持 IPv4。
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| {
                io::Error::new(e.kind(), format!("解析接收端地址 {host}:{port} 失败: {e}"))
            })?
            .collect();
        let remote = addresses
            .iter()
            .copied()
            .find(|addr| addr.is_ipv4())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("{host}:{port} 没有可用的 IPv4 地址（classic RAOP 仅支持 IPv4）"),
                )
            })?;

        // 2) 确定本机出口地址：显式指定 > UDP connect 反查。
        let local_ip = match local_ip {
            Some(raw) => raw.parse::<IpAddr>().map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("local_ip 不是合法 IP 地址: {raw}"),
                )
            })?,
            None => {
                // 用一个临时 UDP socket 连接接收端，内核会选好出口源地址。
                let probe = UdpSocket::bind(("0.0.0.0", 0))
                    .await
                    .map_err(|e| io::Error::new(e.kind(), format!("绑定探测 UDP socket 失败: {e}")))?;
                probe.connect(remote).await.map_err(|e| {
                    io::Error::new(e.kind(), format!("UDP 探测出口地址失败: {e}"))
                })?;
                probe
                    .local_addr()
                    .map_err(|e| io::Error::new(e.kind(), format!("读取探测 socket 本机地址失败: {e}")))?
                    .ip()
            }
        };
        if !local_ip.is_ipv4() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("本机出口地址 {local_ip} 不是 IPv4（classic RAOP 仅支持 IPv4）"),
            ));
        }

        // 3) UDP socket。timing socket 必须在 SETUP 之前打开（真机要求）。
        let audio_sock = UdpSocket::bind(("0.0.0.0", 0))
            .await
            .map_err(|e| io::Error::new(e.kind(), format!("绑定音频 UDP socket 失败: {e}")))?;
        let control_sock = UdpSocket::bind(("0.0.0.0", 0))
            .await
            .map_err(|e| io::Error::new(e.kind(), format!("绑定控制 UDP socket 失败: {e}")))?;
        let timing_sock = UdpSocket::bind(("0.0.0.0", 0))
            .await
            .map_err(|e| io::Error::new(e.kind(), format!("绑定 timing UDP socket 失败: {e}")))?;
        let control_local_port = control_sock
            .local_addr()
            .map_err(|e| io::Error::new(e.kind(), format!("读取控制 socket 端口失败: {e}")))?
            .port();
        let timing_local_port = timing_sock
            .local_addr()
            .map_err(|e| io::Error::new(e.kind(), format!("读取 timing socket 端口失败: {e}")))?
            .port();

        // 4) RTSP TCP。
        let tcp = timeout(RTSP_CONNECT_TIMEOUT, TcpStream::connect(remote))
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "连接接收端 {remote} 超时（{}s）",
                        RTSP_CONNECT_TIMEOUT.as_secs()
                    ),
                )
            })?
            .map_err(|e| io::Error::new(e.kind(), format!("连接接收端 {remote} 失败: {e}")))?;
        tcp.set_nodelay(true)
            .map_err(|e| io::Error::new(e.kind(), format!("设置 TCP_NODELAY 失败: {e}")))?;

        // 5) 会话身份：session_id 用于 URL/SDP，client-instance 每个会话唯一。
        let session_id = format!("{:010}", rand::random::<u32>());
        let client_instance = format!("raop_{:016x}", rand::random::<u64>());
        // P13 真机教训（2026-11-28）：部分接收端（SteeBono/airplayreceiver 等
        // 严格实现）把 `Active-Remote` 当必填头，缺它就抛
        // `KeyNotFoundException: The given key 'Active-Remote'` 并直接断开，
        // 表现为「连接建立但从不回 RTSP 响应」。真实 iPhone 每条 RAOP 请求都
        // 带该头，所以这里对 `None` 兜底生成一个遥控器 token（纯透传，
        // shairport-sync 只当日志/元数据，无副作用）。
        let active_remote = fallback_active_remote(active_remote);

        // `et=1` 音频加密（D2a 范围内）：真实 AirPlay 1 设备（AirPort Express、
        // Apple TV 1/2、shairport-sync 默认 `ek=1`）只接受 RSA/AES 加密流。
        // 开关走环境变量而不是 `RaopOptions` 字段，理由：`RaopOptions` 有 4 处
        // 构造点（classic.rs / 本文件测试 / tests/raop_proto.rs ×2），加字段会
        // 让纯测试代码被迫关心加密；且加密与否是「部署环境能力」而非「单次
        // 会话参数」，与 `MIAIR_CLASSIC_NATIVE` 同级。
        let encryption = if raop_encryption_enabled() {
            Some(RaopEncryption::generate())
        } else {
            None
        };

        let mut sender = Self {
            host,
            port,
            local_ip,
            remote_ip: remote.ip(),
            client_instance,
            dacp_id,
            active_remote,
            encryption,
            tcp,
            read_buf: Vec::with_capacity(4096),
            cseq: 1,
            session_id,
            session: String::new(),
            audio_sock,
            control_sock,
            audio_remote: None,
            control_remote: None,
            timing_task: None,
            seq: 1,
            timestamp: 0,
            ssrc: DEFAULT_SSRC,
            first_audio_packet: true,
            pace_origin: None,
            last_write_at: None,
            paced_samples: 0,
            stale_drops: 0,
            consecutive_stale_drops: 0,
            sent_frames: 0,
            pcm_frame: [0i16; ALAC_FRAME_SAMPLES],
            last_sync_at: None,
        };

        log::debug!(
            "classic RAOP 原生协商开始: 接收端 {remote}，本机 {}（audio/control/timing 端口动态分配，control={control_local_port} timing={timing_local_port}）",
            sender.local_ip
        );

        // 6) 三步握手。
        sender.announce().await?;
        sender.setup(control_local_port, timing_local_port).await?;
        // SETUP 之后再起 timing 应答任务（此时接收端才知道我们的端口）。
        let timing_socket = Arc::new(timing_sock);
        sender.timing_task = Some(spawn_timing_responder(timing_socket));
        sender.record().await?;

        log::info!(
            "classic RAOP 原生会话就绪: 接收端 {}:{}，session={}，audio_remote={:?}",
            sender.host,
            sender.port,
            sender.session,
            sender.audio_remote
        );
        Ok(sender)
    }

    // ---------------- RTSP 底层 ----------------

    /// 控制类请求统一使用 `/stream` 资源路径（任务书要求；shairport 忽略路径）。
    fn control_url(&self) -> String {
        format!("rtsp://{}:{}/stream", self.host, self.port)
    }

    /// 发一条 RTSP 请求并断言 200。
    async fn request(
        &mut self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        content_type: Option<&str>,
        body: Option<&[u8]>,
    ) -> io::Result<RtspResponse> {
        let cseq = self.cseq;
        self.cseq = self.cseq.wrapping_add(1);
        let body_len = body.map(|bytes| bytes.len()).unwrap_or(0);

        // 头顺序：请求行 → CSeq → 身份头 → Session → 业务头 → 实体头。
        let mut head = String::with_capacity(320);
        head.push_str(method);
        head.push(' ');
        head.push_str(url);
        head.push_str(" RTSP/1.0\r\n");
        head.push_str(&format!("CSeq: {cseq}\r\n"));
        // 这个 User-Agent 是硬性要求：缺失会让 shairport-sync 段错误。
        head.push_str("User-Agent: AirPlay/1.0\r\n");
        head.push_str(&format!("Client-Instance: {}\r\n", self.client_instance));
        if !self.session.is_empty() {
            head.push_str(&format!("Session: {}\r\n", self.session));
        }
        if let Some(dacp_id) = &self.dacp_id {
            head.push_str(&format!("DACP-ID: {dacp_id}\r\n"));
        }
        if let Some(active_remote) = &self.active_remote {
            head.push_str(&format!("Active-Remote: {active_remote}\r\n"));
        }
        for (key, value) in extra_headers {
            head.push_str(key);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        if let Some(content_type) = content_type {
            head.push_str(&format!("Content-Type: {content_type}\r\n"));
        }
        if body_len > 0 {
            head.push_str(&format!("Content-Length: {body_len}\r\n"));
        }
        head.push_str("\r\n");

        log::debug!(
            "classic RAOP → {method} {url}（CSeq={cseq}，body={body_len}B，头：{}）",
            head.replace("\r\n", " | ")
        );

        let mut wire = head.into_bytes();
        if let Some(bytes) = body {
            wire.extend_from_slice(bytes);
        }
        timeout(RTSP_TIMEOUT, self.tcp.write_all(&wire))
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("发送 {method} 超时（{}s）", RTSP_TIMEOUT.as_secs()),
                )
            })?
            .map_err(|e| io::Error::new(e.kind(), format!("发送 {method} 失败: {e}")))?;

        let response = self.read_response(method).await?;
        if response.status != 200 {
            let snippet = String::from_utf8_lossy(&response.body[..response.body.len().min(200)]);
            return Err(io::Error::other(format!(
                "{method} {url} 返回 HTTP {} {}（body={snippet}）",
                response.status, response.reason
            )));
        }
        log::debug!(
            "classic RAOP ← {method} 200（{} 个头，body={}B）",
            response.headers.len(),
            response.body.len()
        );
        Ok(response)
    }

    /// 读一条 RTSP 响应（跳过可能出现的交错数据帧）。
    async fn read_response(&mut self, method: &str) -> io::Result<RtspResponse> {
        loop {
            // UDP 模式下不会出现 `$` 交错帧，但防御式跳过，避免污染响应解析。
            if self.read_buf.first() == Some(&0x24) {
                if self.read_buf.len() >= 4 {
                    let payload_len =
                        u16::from_be_bytes([self.read_buf[2], self.read_buf[3]]) as usize;
                    if self.read_buf.len() >= 4 + payload_len {
                        self.read_buf.drain(..4 + payload_len);
                        continue;
                    }
                }
            } else if let Some((response, consumed)) = parse_rtsp_response(&self.read_buf)? {
                self.read_buf.drain(..consumed);
                return Ok(response);
            }

            let mut chunk = [0u8; 4096];
            let read = match timeout(RTSP_TIMEOUT, self.tcp.read(&mut chunk)).await {
                Ok(Ok(0)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("等待 {method} 响应时连接被对端关闭"),
                    ))
                }
                Ok(Ok(read)) => read,
                Ok(Err(e)) => {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("读取 {method} 响应失败: {e}"),
                    ))
                }
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!(
                            "等待 {method} 响应超时（{}s）",
                            RTSP_TIMEOUT.as_secs()
                        ),
                    ))
                }
            };
            self.read_buf.extend_from_slice(&chunk[..read]);
        }
    }

    // ---------------- 握手三步 ----------------

    /// ANNOUNCE：把 SDP 编码能力告知接收端。
    ///
    /// 明文 ALAC（`et=0`）时 SDP 只有编码能力；`MIAIR_RAOP_ENCRYPT=1` 时额外
    /// 带 `a=rsaaeskey` / `a=aesiv`，接收端据此按 `et=1` 解密后续音频载荷。
    async fn announce(&mut self) -> io::Result<()> {
        let sdp = build_sdp(
            &self.session_id,
            &self.local_ip.to_string(),
            &self.host,
            self.port,
            self.encryption.as_ref(),
        );
        log::debug!("classic RAOP ANNOUNCE SDP:\n{sdp}");
        let url = format!("rtsp://{}:{}/{}", self.host, self.port, self.session_id);
        self.request(
            "ANNOUNCE",
            &url,
            &[],
            Some("application/sdp"),
            Some(sdp.as_bytes()),
        )
        .await?;
        Ok(())
    }

    /// SETUP：上报本端 control/timing 端口，并从响应 Transport 解析接收端端口。
    async fn setup(&mut self, control_port: u16, timing_port: u16) -> io::Result<()> {
        let url = self.control_url();
        let transport = format!(
            "RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;control_port={control_port};timing_port={timing_port}"
        );
        let response = self
            .request(
                "SETUP",
                &url,
                &[("Transport".to_string(), transport)],
                None,
                None,
            )
            .await?;

        // 端口可能写在 Transport 头的值里，也可能作为独立头出现，两种都兜底。
        let transport_value = response.header("transport").unwrap_or_default();
        let mut ports = parse_transport_ports(transport_value);
        if ports.server.is_none() {
            ports.server = port_from_header(&response, "server_port");
        }
        if ports.control.is_none() {
            ports.control = port_from_header(&response, "control_port");
        }
        if ports.timing.is_none() {
            ports.timing = port_from_header(&response, "timing_port");
        }
        let server_port = ports.server.ok_or_else(|| {
            io::Error::other(format!(
                "SETUP 响应缺少 server_port（Transport={transport_value:?}）"
            ))
        })?;
        self.audio_remote = Some(SocketAddr::new(self.remote_ip, server_port));
        self.control_remote = Some(SocketAddr::new(
            self.remote_ip,
            ports.control.unwrap_or(server_port),
        ));

        // Session 头是后续所有请求的通行证（分号后是超时参数，丢掉）。
        let session = response
            .header("session")
            .map(parse_session)
            .filter(|session| !session.is_empty());
        self.session = session.ok_or_else(|| io::Error::other("SETUP 响应缺少 Session 头"))?;

        log::debug!(
            "classic RAOP SETUP 完成: server_port={server_port} control_port={:?} timing_port={:?} session={}",
            ports.control,
            ports.timing,
            self.session
        );
        Ok(())
    }

    /// RECORD：宣告开始收流，RTP-Info 必须与会话首个音频包的头一致。
    async fn record(&mut self) -> io::Result<()> {
        let url = self.control_url();
        let rtp_info = format!("seq={};rtptime={}", self.seq, self.timestamp);
        self.request(
            "RECORD",
            &url,
            &[
                ("Range".to_string(), "npt=0-".to_string()),
                ("RTP-Info".to_string(), rtp_info),
            ],
            None,
            None,
        )
        .await?;
        Ok(())
    }

    // ---------------- PCM → RTP ----------------

    /// 实时推进一帧的节流决策（照抄 Python 版 AP2/classic 已验证的行为）。
    ///
    /// 返回 `Some(需要 sleep 的时长)` 表示该帧应延迟发送，`None` 表示立刻发。
    /// 落后超过 [`PACE_STALE`] 时返回 [`PaceAction::Drop`]，由调用方丢弃该帧
    /// 并让 RTP 时间戳快进（兜底语义；正常情况下批量入口的重锚——阈值
    /// `[PACE_STALE] - [PACE_LEAD]`——已把可能触发 Drop 的滞后全部消化）。
    fn pace_action(&self, origin: Instant) -> PaceAction {
        let media_offset = Duration::from_secs_f64(
            self.paced_samples as f64 / f64::from(RAOP_SAMPLE_RATE),
        )
        .saturating_sub(PACE_LEAD);
        let due = origin + media_offset;
        let now = Instant::now();
        if due > now {
            PaceAction::Wait(due - now)
        } else if now.saturating_duration_since(due) > PACE_STALE {
            PaceAction::Drop(now.saturating_duration_since(due))
        } else {
            PaceAction::Send
        }
    }

    /// 写一段 44.1kHz / 16bit / 立体声 / s16le 交错 PCM。
    ///
    /// 内部按 352 帧（1408 字节）切包，逐包做 ALAC 封装 + RTP 头发送，并按
    /// 已发送采样数与墙钟实时节流：
    ///
    /// * 领先墙钟 → `tokio::time::sleep` 等到点；
    /// * 落后超过 500ms → 丢弃该包、时间戳快进（追赶），保证不会永久落后；
    /// * 两次调用间隔超过 1s（暂停恢复）→ 重锚墙钟，不误丢。
    ///
    /// 尾部不足 1408 字节时补零成整包（保持接收端帧边界稳定）。
    pub async fn write_frames(&mut self, pcm_s16le_stereo_44k: &[u8]) -> io::Result<()> {
        let Some(audio_remote) = self.audio_remote else {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "classic RAOP 会话未完成 SETUP（没有 audio_remote）",
            ));
        };
        if pcm_s16le_stereo_44k.len() % 4 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "classic RAOP 需要 16bit 立体声交错 PCM（4 字节/采样帧），实际 {} 字节",
                    pcm_s16le_stereo_44k.len()
                ),
            ));
        }
        if pcm_s16le_stereo_44k.is_empty() {
            return Ok(());
        }

        // 暂停后恢复：两次 write 间隔过大 → 重锚节流基准（否则会按「落后」狂丢）。
        let now = Instant::now();
        if let (Some(last_write), Some(_)) = (self.last_write_at, self.pace_origin) {
            let gap = now.saturating_duration_since(last_write);
            if gap > PACE_RESUME_GAP {
                let media_offset = Duration::from_secs_f64(
                    self.paced_samples as f64 / f64::from(RAOP_SAMPLE_RATE),
                );
                self.pace_origin = Some(now.checked_sub(media_offset).unwrap_or(now));
                log::info!(
                    "classic RAOP 节流: 流中断 {}ms 后重锚墙钟（不丢帧）",
                    gap.as_millis()
                );
            }
        }
        self.last_write_at = Some(now);
        let mut origin = *self.pace_origin.get_or_insert(now);

        // 真机教训（2026-11-29，HyperOS3 平板投 P13C）：平板侧 PCM 按 MiPlay/WFD
        // 的节拍成簇到达，簇间存在 0.5~1s 的停顿。停顿期间墙钟照走，恢复后
        // `due` 落在墙钟之后超过 [`PACE_STALE`]，旧逻辑开始「丢过时帧」——但
        // 丢包推进媒体时钟的速度恰好等于到达速度（每包 7.98ms），滞后永不
        // 收敛，内容被成片丢弃（用户听到「电流声、大量丢包、时间错乱」）。
        // 接收端是单向扬声器，延迟无感知、连续性第一：滞后超阈值时直接重锚
        // 墙钟接受延迟，绝不为追时钟丢弃音频；`pace_action` 的 Drop 只剩
        // 「批量内部极端积压」的兜底语义。
        {
            let media_offset = Duration::from_secs_f64(
                self.paced_samples as f64 / f64::from(RAOP_SAMPLE_RATE),
            );
            let due = origin + media_offset;
            let lag = now.saturating_duration_since(due);
            // 阈值必须与 `pace_action` 的逐包判定对齐：pace_action 的 due 减了
            // [`PACE_LEAD`]，若这里仍用不带 lead 的 [`PACE_STALE`]，就会出现
            // 「批量 lag 在 (450ms, 500ms] 的死区」——批量检查不重锚、逐包
            // lateness 却已 >500ms 触发 Drop，而 Drop 推进媒体时钟的速度恰好
            // 等于到达速度，滞后不收敛，成片丢内容（真机 2026-11-29 实测
            // 6.3s 内丢弃 50 包、每次 Drop 都报「落后 0.50s」）。对齐后
            // 任何会触发逐包 Drop 的滞后都会先在这里被重锚消化。
            if lag > PACE_STALE.saturating_sub(PACE_LEAD) {
                origin = now.checked_sub(media_offset).unwrap_or(now);
                self.pace_origin = Some(origin);
                log::info!(
                    "classic RAOP 节流: 流滞后 {}ms，重锚墙钟接受延迟（不丢帧）",
                    lag.as_millis()
                );
            }
        }

        let mut offset = 0usize;
        while offset < pcm_s16le_stereo_44k.len() {
            let end = (offset + ALAC_FRAME_PCM_BYTES).min(pcm_s16le_stereo_44k.len());
            let chunk = &pcm_s16le_stereo_44k[offset..end];
            offset = end;

            match self.pace_action(origin) {
                PaceAction::Wait(delay) => tokio::time::sleep(delay).await,
                PaceAction::Drop(late) => {
                    // 丢弃这一包，但让 seq/时间戳照样前进，保持接收端时间线连续。
                    self.stale_drops += 1;
                    if self.stale_drops % 50 == 1 {
                        log::info!(
                            "classic RAOP 节流: 丢弃过时缓冲帧 {}（落后 {:.2}s）",
                            self.stale_drops,
                            late.as_secs_f32()
                        );
                    }
                    self.advance_clock_without_send();
                    // 连续丢包不收敛 → 节流时钟错锚（Zeno 死锁，见
                    // PACE_REANCHOR_DROPS 注释）：重锚墙钟接受延迟，恢复送流。
                    self.consecutive_stale_drops += 1;
                    if self.consecutive_stale_drops >= PACE_REANCHOR_DROPS {
                        let media_offset = Duration::from_secs_f64(
                            self.paced_samples as f64 / f64::from(RAOP_SAMPLE_RATE),
                        );
                        self.pace_origin = Some(
                            Instant::now()
                                .checked_sub(media_offset)
                                .unwrap_or_else(Instant::now),
                        );
                        self.consecutive_stale_drops = 0;
                        log::info!(
                            "classic RAOP 节流: 连续丢弃 {} 包仍落后 {:.2}s，重锚墙钟接受延迟",
                            PACE_REANCHOR_DROPS,
                            late.as_secs_f32()
                        );
                    }
                    continue;
                }
                PaceAction::Send => {
                    self.consecutive_stale_drops = 0;
                }
            }

            self.fill_pcm_frame(chunk);
            let mut payload = alac_uncompressed_frame(&self.pcm_frame);
            // `et=1`：只加密载荷（RTP 头 12 字节保持明文），每包从 `a=aesiv`
            // 重新开始 CBC，尾部不足 16 字节的部分留明文（libraop 同款语义）。
            if let Some(encryption) = &self.encryption {
                encryption.encrypt_payload(&mut payload);
            }
            let mut packet = [0u8; RTP_AUDIO_PACKET_BYTES];
            packet[0] = 0x80; // V=2
            packet[1] = RTP_AUDIO_TYPE
                | if self.first_audio_packet { 0x80 } else { 0x00 };
            packet[2..4].copy_from_slice(&self.seq.to_be_bytes());
            packet[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
            packet[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
            packet[RTP_HEADER_BYTES..].copy_from_slice(&payload);

            let is_first = self.first_audio_packet;
            self.audio_sock
                .send_to(&packet, audio_remote)
                .await
                .map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        format!("classic RAOP 音频包发送失败（{audio_remote}）: {e}"),
                    )
                })?;
            self.first_audio_packet = false;
            self.seq = self.seq.wrapping_add(1);
            self.timestamp = self.timestamp.wrapping_add(FRAMES_PER_ALAC_FRAME as u32);
            self.paced_samples += FRAMES_PER_ALAC_FRAME as u64;
            self.sent_frames += FRAMES_PER_ALAC_FRAME as u64;

            if is_first {
                log::info!(
                    "classic RAOP 首帧已发送: seq={} ts={} → {audio_remote}",
                    self.seq.wrapping_sub(1),
                    self.timestamp.wrapping_sub(FRAMES_PER_ALAC_FRAME as u32)
                );
            } else if self.sent_frames % (RAOP_SAMPLE_RATE as u64) == 0 {
                log::debug!(
                    "classic RAOP 已发送 {} 帧（seq={} ts={}）",
                    self.sent_frames,
                    self.seq,
                    self.timestamp
                );
            }

            // 每 1 秒补一个 sync 包（接收端靠它校准播放时钟）。
            self.maybe_send_sync().await?;
        }
        Ok(())
    }

    /// 把一段 s16le 交错 PCM 填进 `pcm_frame`（不足部分补零）。
    fn fill_pcm_frame(&mut self, chunk: &[u8]) {
        self.pcm_frame = [0i16; ALAC_FRAME_SAMPLES];
        for (index, pair) in chunk.chunks_exact(2).enumerate().take(ALAC_FRAME_SAMPLES) {
            self.pcm_frame[index] = i16::from_le_bytes([pair[0], pair[1]]);
        }
    }

    /// 丢弃一包时让序号/时间戳/节流计数照常前进（内容不发送）。
    fn advance_clock_without_send(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(FRAMES_PER_ALAC_FRAME as u32);
        self.paced_samples += FRAMES_PER_ALAC_FRAME as u64;
    }

    /// 若距上次 sync 已超过 1 秒，发一个 20 字节 sync 包到接收端 control_port。
    async fn maybe_send_sync(&mut self) -> io::Result<()> {
        let Some(control_remote) = self.control_remote else {
            return Ok(());
        };
        let due = match self.last_sync_at {
            Some(last) => last.elapsed() >= SYNC_INTERVAL,
            None => true,
        };
        if !due {
            return Ok(());
        }
        let packet = build_sync_packet(self.timestamp, SystemTime::now());
        self.control_sock
            .send_to(&packet, control_remote)
            .await
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("classic RAOP sync 包发送失败（{control_remote}）: {e}"),
                )
            })?;
        self.last_sync_at = Some(Instant::now());
        log::debug!(
            "classic RAOP sync 已发送: ts={} → {control_remote}",
            self.timestamp
        );
        Ok(())
    }

    // ---------------- 元数据 / 控制 ----------------

    /// 下发音量（dB，0 = 最大，-144 = 静音）。
    ///
    /// 入参用 `Into<f64>` 以同时兼容规格要求的 `f32` 与 `classic.rs` 现有
    /// 的 `f64` 调用点（两者都能直接传，无需改调用方）。
    pub async fn set_volume<D>(&mut self, db: D) -> io::Result<()>
    where
        D: Into<f64>,
    {
        let body = format!("volume: {:.6}\r\n", db.into());
        self.set_parameter("text/parameters", body.as_bytes()).await
    }

    /// 下发播放进度（`progress: start/cur/end`）。
    ///
    /// # 单位坑（P13 真机 2026-11-29）
    ///
    /// 入参是**毫秒**，但 `progress:` 协议行的三个数字**不是毫秒**，而是以
    /// `sample_rate`（44100）计的 RTP 采样帧时间戳——接收端拿它除以采样率换
    /// 算秒数（Shairport4w `Shairport4w.cpp:625` `(end-start)/m_lfFreq`；
    /// libraop `raop_client.c:791` `raopcl_set_progress` 用
    /// `NTP2TS(..., sample_rate)`）。若直接发毫秒，接收端会把 240000ms 当
    /// 帧数算成 `240000/44100≈5.4s`，进度条严重错乱（真机已复现）。
    ///
    /// 换算对齐 libraop：以当前 RTP 时间戳 `self.timestamp` 为「now」，
    /// `started = now - elapsed_frames`，`end = started + duration_frames`。
    /// 单调递增的 `now` 让接收端 `started_ts` 每次重锚，进度条连续。
    pub async fn set_progress(
        &mut self,
        start_ms: u64,
        cur_ms: u64,
        end_ms: u64,
    ) -> io::Result<()> {
        let _ = start_ms; // 保留签名兼容；实际以 cur 为 elapsed 重锚（同 libraop）
        let sr = u64::from(RAOP_SAMPLE_RATE);
        let to_frames = |ms: u64| -> u32 { ((ms as u128 * sr as u128) / 1000) as u32 };
        let now = self.timestamp;
        let elapsed = to_frames(cur_ms);
        let started = now.wrapping_sub(elapsed);
        let end = if end_ms > 0 {
            started.wrapping_add(to_frames(end_ms))
        } else {
            now
        };
        let body = format!("progress: {started}/{now}/{end}\r\n");
        self.set_parameter("text/parameters", body.as_bytes()).await
    }

    /// 下发曲目元数据（DMAP `mlit`；接收端面板显示标题/歌手/专辑/时长）。
    pub async fn set_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
    ) -> io::Result<()> {
        let body = encode_dmap_metadata(title, artist, album, duration_ms);
        self.set_parameter("application/x-dmap-tagged", &body).await
    }

    /// 下发封面 JPEG（`image/jpeg` + `RTP-Info: rtptime=<当前 ts>`）。
    pub async fn set_artwork(&mut self, jpeg: &[u8]) -> io::Result<()> {
        if jpeg.is_empty() {
            log::debug!("classic RAOP 忽略空封面");
            return Ok(());
        }
        self.set_parameter("image/jpeg", jpeg).await
    }

    /// 所有 SET_PARAMETER 的共同部分：带 `RTP-Info: rtptime=<ts>`（接收端用它
    /// 把元数据对齐到播放时间线，封面尤其依赖它）。
    async fn set_parameter(&mut self, content_type: &str, body: &[u8]) -> io::Result<()> {
        let url = self.control_url();
        let rtp_info = format!("rtptime={}", self.timestamp);
        self.request(
            "SET_PARAMETER",
            &url,
            &[("RTP-Info".to_string(), rtp_info)],
            Some(content_type),
            Some(body),
        )
        .await?;
        Ok(())
    }

    // ---------------- 收尾 ----------------

    /// 通知接收端清空缓冲（接收端会丢弃已排队音频并重置播放时间线）。
    pub async fn flush(&mut self) -> io::Result<()> {
        let url = self.control_url();
        let rtp_info = format!("seq={};rtptime={}", self.seq, self.timestamp);
        self.request(
            "FLUSH",
            &url,
            &[("RTP-Info".to_string(), rtp_info)],
            None,
            None,
        )
        .await?;
        // FLUSH 后是全新时间线：节流基准清零、下一包重新打 marker。
        self.pace_origin = None;
        self.last_write_at = None;
        self.paced_samples = 0;
        self.sent_frames = 0;
        self.last_sync_at = None;
        self.first_audio_packet = true;
        log::debug!("classic RAOP FLUSH 完成，seq={} ts={}", self.seq, self.timestamp);
        Ok(())
    }

    /// 结束会话：中止 timing 应答任务并发送 TEARDOWN。
    /// 不消耗 self 的 TEARDOWN（P11 长暂停恢复前释放旧会话）：接收端在旧会话
    /// 未拆时会对新 ANNOUNCE 返回 453（shairport 单会话独占），因此重连前必须
    /// 先用本方法把旧会话拆掉。
    pub async fn close(&mut self) -> io::Result<()> {
        if let Some(task) = self.timing_task.take() {
            task.abort();
        }
        if self.session.is_empty() {
            return Ok(());
        }
        let url = self.control_url();
        let result = self.request("TEARDOWN", &url, &[], None, None).await;
        // 主动关闭 TCP 并清空 session：shairport 以连接为单位判定"still playing"，
        // 仅发 TEARDOWN 但保留 socket 会让后续 ANNOUNCE 一直被 453 拒绝
        // （"another connection is already playing"）。
        let _ = self.tcp.shutdown().await;
        self.session.clear();
        if let Err(e) = result {
            return Err(e);
        }
        log::info!("classic RAOP 原生会话已 TEARDOWN（close，socket 已关闭）");
        Ok(())
    }

    pub async fn teardown(mut self) -> io::Result<()> {
        if let Some(task) = self.timing_task.take() {
            task.abort();
        }
        if self.session.is_empty() {
            return Ok(());
        }
        let url = self.control_url();
        self.request("TEARDOWN", &url, &[], None, None).await?;
        log::info!("classic RAOP 原生会话已 TEARDOWN: {}", self.session);
        Ok(())
    }
}

impl Drop for RaopSender {
    fn drop(&mut self) {
        // 未显式 teardown 时至少把后台任务收掉，避免 socket 泄漏。
        if let Some(task) = self.timing_task.take() {
            task.abort();
        }
    }
}

/// 节流决策。
enum PaceAction {
    /// 等到 `due` 再发（领先墙钟）。
    Wait(Duration),
    /// 落后超过阈值，丢帧追赶（携带落后时长，用于日志）。
    Drop(Duration),
    /// 立刻发送。
    Send,
}

/// 从响应头的独立字段里取端口（`server_port: 6000` 这种写法）。
fn port_from_header(response: &RtspResponse, name: &str) -> Option<u16> {
    response
        .header(name)
        .and_then(|value| value.trim().parse::<u16>().ok())
}

/// 起一个 timing 应答循环：接收端定期问「现在几点」，我们回当前 NTP 时间。
///
/// 用 `Arc<UdpSocket>` 与主任务共享 socket：主任务只负责在 SETUP 时上报
/// 端口，之后的读写都在这个任务里完成。任务在 `teardown` / drop 时 abort。
fn spawn_timing_responder(socket: Arc<UdpSocket>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buffer = [0u8; 128];
        loop {
            match socket.recv_from(&mut buffer).await {
                Ok((read, peer)) => {
                    if let Some(reply) = build_timing_reply(&buffer[..read], SystemTime::now()) {
                        if let Err(e) = socket.send_to(&reply, peer).await {
                            log::debug!("classic RAOP timing 应答发送失败（{peer}）: {e}");
                        }
                    } else {
                        log::debug!("classic RAOP 忽略非 timing 请求: {read} 字节，来自 {peer}");
                    }
                }
                Err(e) => {
                    // UDP 接收错误通常可恢复；退避一下避免空转。
                    log::debug!("classic RAOP timing 接收失败: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    })
}

// ===========================================================================
// 测试
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试辅助：MSB-first 位读取器（用于把 ALAC 帧逐位解码回样本）。
    struct BitReader<'a> {
        data: &'a [u8],
        bit: usize,
    }

    impl<'a> BitReader<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self { data, bit: 0 }
        }

        fn read(&mut self, count: u32) -> u32 {
            let mut value = 0u32;
            for _ in 0..count {
                let byte = self.data[self.bit / 8];
                let bit = (byte >> (7 - (self.bit % 8))) & 1;
                value = (value << 1) | u32::from(bit);
                self.bit += 1;
            }
            value
        }

        fn remaining_bits(&self) -> usize {
            self.data.len() * 8 - self.bit
        }
    }

    fn fixed_time(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn active_remote_is_never_missing() {
        // 显式给值：原样透传（不许改写用户的 token）。
        assert_eq!(
            fallback_active_remote(Some("42".to_string())),
            Some("42".to_string())
        );

        // 未给值：兜底生成，且必须是 10 位十进制——严格接收端
        // （SteeBono/airplayreceiver）缺该头会 KeyNotFoundException 直接断开，
        // 空串同样会被判为「头存在但值非法」。
        for _ in 0..32 {
            let token = fallback_active_remote(None).expect("兜底后必须是 Some");
            assert_eq!(token.len(), 10, "Active-Remote 应为 10 位十进制，实际 {token:?}");
            assert!(
                token.chars().all(|c| c.is_ascii_digit()),
                "Active-Remote 只含数字，实际 {token:?}"
            );
        }
    }

    #[test]
    fn alac_uncompressed_frame_all_zero_is_1412_bytes() {
        let frame = alac_uncompressed_frame(&[0i16; ALAC_FRAME_SAMPLES]);
        assert_eq!(frame.len(), 1412, "未压缩 ALAC 帧长度必须是 1412 字节");

        // 头部 23 位：001（CPE）0000（element）000000000000（保留）
        // 0（has_size）00（uncompressed）1（isNotCompressed）
        // → 首字节 0b0010_0000 = 0x20；第 3 字节最后两位是 10 = 0x02。
        assert_eq!(frame[0], 0x20, "首字节应为 0x20（CPE=1 + element=0 + 保留位）");
        assert_eq!(frame[1], 0x00);
        assert_eq!(frame[2], 0x02, "isNotCompressed=1 落在 bit22 → 第 3 字节 0x02");
        // 全零样本时载荷区全 0。
        assert!(frame[3..1410].iter().all(|byte| *byte == 0));

        // END=7 落在 bit11287..11289：字节 1410 的最低位 + 字节 1411 的最高两位。
        assert_eq!(frame[1410] & 0x01, 0x01, "END 的 bit11287 应在字节 1410 最低位");
        assert_eq!(frame[1411], 0xC0, "END 的剩余两位 + 6 位补零 = 0xC0");
        let end = ((frame[1410] & 0x01) << 2) | (frame[1411] >> 6);
        assert_eq!(end, 7, "ALAC 元素结束标记必须是 7");
    }

    #[test]
    fn alac_uncompressed_frame_payload_is_msb_first_big_endian() {
        let mut samples = [0i16; ALAC_FRAME_SAMPLES];
        for (index, sample) in samples.iter_mut().enumerate() {
            // 覆盖正数、负数、极值、奇偶位，确保位序与大端都正确。
            *sample = match index % 4 {
                0 => 0x1234,
                1 => -1,
                2 => i16::MIN,
                _ => 0x00FF,
            };
        }
        let frame = alac_uncompressed_frame(&samples);
        assert_eq!(frame.len(), 1412);

        let mut reader = BitReader::new(&frame);
        assert_eq!(reader.read(3), 1, "tag 应为 CPE");
        assert_eq!(reader.read(4), 0, "element 实例号应为 0");
        assert_eq!(reader.read(12), 0, "保留位应为 0");
        assert_eq!(reader.read(1), 0, "has_size 应为 0");
        assert_eq!(reader.read(2), 0, "uncompressed_bytes 应为 0");
        assert_eq!(reader.read(1), 1, "is_not_compressed 应为 1");

        for (index, expected) in samples.iter().enumerate() {
            let decoded = reader.read(16) as u16;
            assert_eq!(
                decoded,
                *expected as u16,
                "第 {index} 个样本（16bit 大端 MSB-first）解码不一致"
            );
        }
        assert_eq!(reader.read(3), 7, "尾部 END 标记应为 7");
        // END 之后只剩补零位（< 8 位且全零）。
        let padding = reader.remaining_bits();
        assert!(padding < 8, "对齐补零应少于 8 位，实际 {padding} 位");
        assert_eq!(reader.read(padding as u32), 0, "对齐补零必须全 0");
    }

    #[test]
    fn alac_uncompressed_frame_rejects_wrong_sample_count() {
        let result = std::panic::catch_unwind(|| alac_uncompressed_frame(&[0i16; 700]));
        assert!(result.is_err(), "样本数不是 704 应 panic（规格要求）");
    }

    #[test]
    fn build_sync_packet_layout() {
        // 固定时间戳便于断言：1700000000 + NTP 偏移明显落在 u32 内。
        let now = fixed_time(1_700_000_000);
        let rtp_ts: u32 = 123_456;
        let packet = build_sync_packet(rtp_ts, now);
        assert_eq!(packet.len(), 20);
        assert_eq!(packet[0], 0x80, "[0] 版本位");
        assert_eq!(packet[1], 0xD4, "[1] sync 类型（PT=84）");
        assert_eq!(
            u16::from_be_bytes([packet[2], packet[3]]),
            SYNC_SEQUENCE,
            "[2..4] 固定序号 7"
        );
        assert_eq!(
            u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
            rtp_ts - RTP_LATENCY_SAMPLES,
            "[4..8] 应是 rtp_ts - 11025（顺序错了接收端静音）"
        );
        let ntp_seconds = 1_700_000_000u64 + NTP_UNIX_EPOCH_DELTA;
        assert_eq!(
            u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
            ntp_seconds as u32,
            "[8..12] NTP 秒"
        );
        assert_eq!(
            u32::from_be_bytes([packet[12], packet[13], packet[14], packet[15]]),
            0,
            "整秒时间的 NTP 小数应为 0"
        );
        assert_eq!(
            u32::from_be_bytes([packet[16], packet[17], packet[18], packet[19]]),
            rtp_ts,
            "[16..20] 当前 RTP 时间戳"
        );
    }

    #[test]
    fn build_sync_packet_latency_wraps_like_u32() {
        // 会话刚开始时 ts < 11025，减法必须按 u32 回绕，而不是 panic/饱和。
        let packet = build_sync_packet(352, fixed_time(1_700_000_000));
        let latency_ts =
            u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        assert_eq!(latency_ts, 352u32.wrapping_sub(RTP_LATENCY_SAMPLES));
    }

    #[test]
    fn build_timing_reply_keeps_origin_and_sets_type() {
        let mut request = [0u8; 32];
        request[0] = 0x80;
        request[1] = 0x52; // timing 请求
        request[2] = 0x12;
        request[3] = 0x34;
        for (index, byte) in request[4..8].iter_mut().enumerate() {
            *byte = 0xA0 + index as u8; // filler
        }
        for (index, byte) in request[8..16].iter_mut().enumerate() {
            *byte = 0xD0 + index as u8; // origin（接收端发送时间）
        }

        let now = fixed_time(1_700_000_000);
        let reply = build_timing_reply(&request, now).expect("合法请求应产生应答");
        assert_eq!(reply.len(), 32);
        assert_eq!(reply[0], 0x80);
        assert_eq!(reply[1], 0xD3, "类型必须改成 timing 应答");
        assert_eq!(&reply[2..4], &request[2..4], "seq 原样保留");
        assert_eq!(&reply[4..8], &request[4..8], "filler 原样保留");
        assert_eq!(&reply[8..16], &request[8..16], "origin 原样保留");

        let ntp = ntp_from_unix(now);
        assert_eq!(&reply[16..20], &ntp.0.to_be_bytes(), "receive 秒 = 当前 NTP");
        assert_eq!(&reply[20..24], &ntp.1.to_be_bytes(), "receive 小数 = 当前 NTP");
        assert_eq!(&reply[24..28], &ntp.0.to_be_bytes(), "transmit 秒 = 当前 NTP");
        assert_eq!(&reply[28..32], &ntp.1.to_be_bytes(), "transmit 小数 = 当前 NTP");
    }

    #[test]
    fn build_timing_reply_rejects_bad_requests() {
        assert!(build_timing_reply(&[0u8; 31], fixed_time(0)).is_none(), "太短");
        let mut wrong_type = [0u8; 32];
        wrong_type[1] = 0xD4; // sync 包类型
        assert!(
            build_timing_reply(&wrong_type, fixed_time(0)).is_none(),
            "非 timing 类型"
        );
        // 带 marker 位的 0xD2 也应接受。
        let mut marked = [0u8; 32];
        marked[1] = 0xD2;
        assert!(build_timing_reply(&marked, fixed_time(0)).is_some());
    }

    #[test]
    fn sdp_contains_expected_lines() {
        let sdp = build_sdp("0012345678", "192.168.1.10", "10.0.0.2", 5000, None);
        for expected in [
            "v=0\r\n",
            "o=iTunes 0012345678 0 IN IP4 192.168.1.10\r\n",
            "s=iTunes\r\n",
            "c=IN IP4 192.168.1.10\r\n",
            "t=0 0\r\n",
            "m=audio 0 RTP/AVP 96\r\n",
            "a=rtpmap:96 AppleLossless\r\n",
            "a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n",
            "a=control:rtsp://10.0.0.2:5000/stream\r\n",
        ] {
            assert!(sdp.contains(expected), "SDP 缺少关键行 {expected:?}");
        }
        // SDP 必须全 CRLF 结尾（接收端按行解析）。
        assert!(sdp.ends_with("\r\n"));
        assert!(!sdp.contains("\n\n"), "不允许出现空行");
        // 明文路径不得出现加密行（否则接收端会按 et=1 解密而拿到乱码）。
        assert!(!sdp.contains("a=rsaaeskey:"));
        assert!(!sdp.contains("a=aesiv:"));
    }

    /// `et=1` 时 SDP 必须带 `a=rsaaeskey` / `a=aesiv`，且都在 `a=control` 之前、
    /// 值都不含 base64 填充 `=`。
    #[test]
    fn sdp_contains_encryption_lines_when_enabled() {
        let encryption = RaopEncryption::generate();
        let sdp = build_sdp(
            "0012345678",
            "192.168.1.10",
            "10.0.0.2",
            5000,
            Some(&encryption),
        );
        let key_line = format!(
            "a=rsaaeskey:{}\r\n",
            raop_crypto::base64_no_pad(&encryption.rsaaeskey)
        );
        let iv_line = format!("a=aesiv:{}\r\n", raop_crypto::base64_no_pad(&encryption.iv));
        assert!(sdp.contains(&key_line), "缺少 rsaaeskey 行");
        assert!(sdp.contains(&iv_line), "缺少 aesiv 行");
        assert!(!sdp.contains("a=rsaaeskey:="), "rsaaeskey 不得带填充");
        // 加密行必须在 a=control 之前（与真实 iTunes 的 SDP 行序一致）。
        let key_at = sdp.find("a=rsaaeskey:").expect("有 rsaaeskey");
        let iv_at = sdp.find("a=aesiv:").expect("有 aesiv");
        let control_at = sdp.find("a=control:").expect("有 control");
        assert!(key_at < iv_at, "rsaaeskey 应在 aesiv 之前");
        assert!(iv_at < control_at, "加密行应在 a=control 之前");
    }

    #[test]
    fn parse_rtsp_response_reads_session_and_transport_ports() {
        let raw = b"RTSP/1.0 200 OK\r\n\
CSeq: 2\r\n\
Session: 1A2B3C4D;timeout=60\r\n\
Transport: RTP/AVP/UDP;unicast;interleaved=0-1;mode=record;server_port=6000;control_port=6001;timing_port=6002\r\n\
\r\n";
        let (response, consumed) = parse_rtsp_response(raw)
            .expect("解析不应失败")
            .expect("完整响应应可解析");
        assert_eq!(consumed, raw.len());
        assert_eq!(response.status, 200);
        assert_eq!(response.reason, "OK");
        assert_eq!(response.header("session"), Some("1A2B3C4D;timeout=60"));
        assert_eq!(parse_session(response.header("session").unwrap()), "1A2B3C4D");

        let transport = response.header("transport").unwrap();
        let ports = parse_transport_ports(transport);
        assert_eq!(ports.server, Some(6000), "server_port 是音频目标端口");
        assert_eq!(ports.control, Some(6001), "control_port 是 sync 目标端口");
        assert_eq!(ports.timing, Some(6002));
    }

    #[test]
    fn parse_rtsp_response_waits_for_complete_body() {
        let full = b"RTSP/1.0 200 OK\r\nCSeq: 7\r\nContent-Length: 5\r\n\r\nhello";
        // 只给到 body 的前两个字节 → 需要继续读。
        assert!(parse_rtsp_response(&full[..full.len() - 3])
            .expect("未完整时不应报错")
            .is_none());
        let (response, consumed) = parse_rtsp_response(full)
            .expect("完整响应应可解析")
            .expect("完整响应应可解析");
        assert_eq!(consumed, full.len());
        assert_eq!(response.body, b"hello");
    }

    #[test]
    fn parse_rtsp_response_handles_no_body_and_bad_status() {
        let raw = b"RTSP/1.0 403 Forbidden\r\nCSeq: 1\r\n\r\n";
        let (response, _) = parse_rtsp_response(raw)
            .expect("格式合法")
            .expect("完整响应");
        assert_eq!(response.status, 403);
        assert!(response.body.is_empty());

        // 体大到不合理的响应要显式报错，而不是无限等。
        let huge = b"RTSP/1.0 200 OK\r\nContent-Length: 999999999\r\n\r\n";
        assert!(parse_rtsp_response(huge).is_err());
        // 非 UTF-8 头也要报错。
        assert!(parse_rtsp_response(b"\xff\xfe\r\n\r\n").is_err());
    }

    #[test]
    fn parse_transport_ports_supports_ranges_and_case() {
        // 有些接收端写 `server_port=6000,6001` 或大写键。
        let ports = parse_transport_ports("RTP/AVP/UDP;unicast;Server_Port=6000,6001;CONTROL_PORT=7000");
        assert_eq!(ports.server, Some(6000));
        assert_eq!(ports.control, Some(7000));
        assert_eq!(ports.timing, None, "没写的端口保持 None");

        let empty = parse_transport_ports("RTP/AVP/UDP;unicast;mode=record");
        assert_eq!(empty, TransportPorts::default(), "没有端口字段时全 None");
    }

    #[test]
    fn dmap_metadata_layout_matches_libraop() {
        let body = encode_dmap_metadata("标题", "歌手", "专辑", 12345);
        // 容器：mlit + 4B 子项总长。
        assert_eq!(&body[0..4], b"mlit");
        let children_len = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
        assert_eq!(body.len(), 8 + children_len, "mlit 长度字段应等于后续字节数");

        // 子项 1：mikd（item kind）= 长度 1 + 0x02。
        assert_eq!(&body[8..12], b"mikd");
        assert_eq!(&body[12..16], &[0, 0, 0, 1], "mikd 长度应为 1");
        assert_eq!(body[16], 0x02, "item kind = 2（曲目）");

        // 子项 2：minm = 4B 长度 + UTF-8 数据。
        assert_eq!(&body[17..21], b"minm");
        let title_len = u32::from_be_bytes([body[21], body[22], body[23], body[24]]) as usize;
        assert_eq!(title_len, "标题".len());
        assert_eq!(&body[25..25 + title_len], "标题".as_bytes());
        // 后续标签确实按顺序排列（错位会找不到）。
        assert!(find_subslice(&body, b"asar").is_some());
        assert!(find_subslice(&body, b"asal").is_some());
        assert!(find_subslice(&body, b"astm").is_some());

        // astm：长度 2 + 2B 大端毫秒。
        let astm_offset = find_subslice(&body, b"astm").unwrap();
        assert_eq!(
            &body[astm_offset + 4..astm_offset + 8],
            &[0, 0, 0, 2],
            "astm 是长度 2 的整型条目"
        );
        assert_eq!(
            u16::from_be_bytes([body[astm_offset + 8], body[astm_offset + 9]]),
            12345
        );
    }

    #[test]
    fn ntp_conversion_matches_reference_value() {
        // 2026-01-01 00:00:00 UTC = Unix 1767225600 → NTP 3976214400。
        let (seconds, fraction) = ntp_from_unix(fixed_time(1_767_225_600));
        assert_eq!(seconds, 3_976_214_400);
        assert_eq!(fraction, 0);
        // 500ms → 小数 2^31。
        let (_, fraction) = ntp_from_unix(UNIX_EPOCH + Duration::from_millis(500));
        assert_eq!(fraction, 1u64.wrapping_shl(31) as u32);
    }

    /// 编译期断言：对外 API 与任务书签名逐一对得上。
    ///
    /// 这里只做「函数项/字段能按指定类型取用」的检查，不真正联网；任何签名
    /// 漂移（例如把 `alac_uncompressed_frame` 改成返回 `Result`）都会编译失败。
    #[test]
    fn alac_frame_matches_python_prototype_golden_vector() {
        // 黄金向量来自真机验证过的 Python 原型 scripts/raop_proto.py：
        //   python -c "import raop_proto as rp; ..."（样本 i*137-20000 按 i16 回绕）
        // 这里断言字节级完全一致，确保 Rust 实现与已验证原型没有漂移。
        let samples: Vec<i16> = (0..ALAC_FRAME_SAMPLES)
            .map(|index| (index as i32 * 137 - 20_000) as i16)
            .collect();
        let frame = alac_uncompressed_frame(&samples);
        assert_eq!(frame.len(), 1412);
        assert_eq!(&frame[0..8], &[0x20, 0x00, 0x03, 0x63, 0xc1, 0x64, 0xd3, 0x65]);
        assert_eq!(&frame[1404..1412], &[0xf8, 0x52, 0x0a, 0x53, 0x1c, 0x54, 0x2f, 0xc0]);
        // 全帧校验：字节和与异或都和原型一致（任意位序/字节序错误都会破坏它）。
        let sum: u32 = frame.iter().map(|byte| u32::from(*byte)).sum();
        assert_eq!(sum & 0xFFFF, 49_198, "字节和应与 Python 原型一致");
        let xor = frame.iter().fold(0u8, |acc, byte| acc ^ byte);
        assert_eq!(xor, 0x14, "字节异或应与 Python 原型一致（20 = 0x14）");
    }

    #[test]
    fn public_api_is_as_specified() {
        // 自由函数：签名逐字节对照任务书。
        let _: fn(&[i16]) -> Vec<u8> = alac_uncompressed_frame;
        let _: fn(u32, SystemTime) -> [u8; 20] = build_sync_packet;
        let _: fn(&[u8], SystemTime) -> Option<[u8; 32]> = build_timing_reply;

        // 异步方法：函数项可取用即签名存在；set_volume 两种入参都要能编译。
        let _ = RaopSender::connect;
        let _ = RaopSender::set_volume::<f32>;
        let _ = RaopSender::set_volume::<f64>;
        let _ = RaopSender::set_progress;
        let _ = RaopSender::set_metadata;
        let _ = RaopSender::set_artwork;
        let _ = RaopSender::write_frames;
        let _ = RaopSender::flush;
        let _ = RaopSender::teardown;

        // 配置结构体：字段名/类型/顺序与任务书一致（结构体字面量必须能全字段初始化）。
        let options = RaopOptions {
            host: "127.0.0.1".to_string(),
            port: 5000,
            local_ip: None,
            dacp_id: None,
            active_remote: None,
        };
        assert_eq!(options.host, "127.0.0.1");
        assert_eq!(options.port, 5000);
        assert!(options.local_ip.is_none());
    }
}
