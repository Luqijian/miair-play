//! 最小 PTPv2 grandmaster（Apple Vendor PTP profile，UDP 单播）。
//!
//! AP2 语义（对齐真 iPhone 行为）：**发送端就是 PTP 时钟 master**。
//! shairport-sync 在 SETUP 时向 nqptp 发 `T <RTSP 对端 IP>`（rtsp.c
//! `set_client_as_ptp_clock`），即按 **RTSP 连接的源 IP** 建立时钟记录；
//! nqptp（main 分支）处理 PTP 包的硬性要求：
//! 1. `sender_port == receiver_port`（319→319 / 320→320，nqptp.c 主循环）；
//! 2. 发送方 IP 字符串必须命中某客户端的时钟表（即上面的 `T` 目标 IP）；
//! 3. Sync/Follow_Up 必须在 Announce 之后（clock_id≠0 才被接受）；
//! 4. 公共头 **34B**（含 correctionField 后的 4B reserved，见
//!    nqptp-ptp-definitions.h `ptp_common_message_header`），
//!    Announce 全包 ≥78B、Sync/Follow_Up ≥44B。
//!
//! 模式选择（`start`）：
//! - **Bound**：绑定 `local:319/320` 普通发送。适用于发送端与接收端不同机
//!   （生产拓扑：miaird ↔ 真实音箱）。
//! - **Raw**（仅 Linux）：同机部署（如本仓库 S0 验收：miaird 与
//!   shairport-sync/nqptp 同宿主）时 319/320 被 nqptp 以裸 bind 占用
//!   （无 SO_REUSEPORT），普通 socket 无法绑定；改用 `IP_HDRINCL` raw
//!   socket 自拼 IPv4+UDP 头，伪造源端口 319/320 与源 IP=local。
//!   docker 默认能力集含 CAP_NET_RAW，容器内可用。
//!
//! nqptp 不校验 flags/域号细节（只读字段与长度），本实现按 IEEE 1588
//! 常规取值：Announce flags=0x0008、Sync flags=0x0002（two-step）、
//! Follow_Up flags=0x0000；transportSpecific=0x1（gPTP，字节高 4 位）。
//! Follow_Up 的 preciseOriginTimestamp 用 CLOCK_REALTIME（SystemTime），
//! 与 nqptp 的 reception time 构成平滑 offset（nqptp 自身也用墙钟系）。

use std::io;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// PTP 公共消息头长度（nqptp `ptp_common_message_header`，34B）。
const HEADER_LEN: usize = 34;
/// Announce 全包长度：34 + 44（originTimestamp10+utc2+res1+p1+quality4+p2+gmId8+steps2+timeSource1 = 44...）
/// 精确对齐 nqptp `ptp_announce_message`（78B）。
const ANNOUNCE_LEN: usize = HEADER_LEN + 44;
/// Sync / Follow_Up 全包长度：34 + 10B 时间戳。
const SYNC_LEN: usize = HEADER_LEN + 10;

/// 固定时钟标识（任意非零 8 字节；本实现用 miaird 专属 ID）。
const CLOCK_ID: [u8; 8] = [0x9a, 0x69, 0x44, 0x41, 0x50, 0x32, 0xfe, 0x01];
const SOURCE_PORT_ID: u16 = 1;
/// Announce 周期（logAnnounceInterval=0 → 1s）。
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(1);
/// Sync 周期（logSyncInterval=-3 → 125ms，两步：Sync(319)+Follow_Up(320)）。
const SYNC_INTERVAL: Duration = Duration::from_millis(125);
/// clockQuality：class=248 accuracy=254 variance=0x436A（与 nqptp 自身一致）。
const GM_CLOCK_QUALITY: u32 = 0xf8fe_436a;
const GM_PRIORITY1: u8 = 128;
const GM_PRIORITY2: u8 = 128;

/// PTP master 句柄：drop/stop 时结束发送线程。
pub struct PtpMaster {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

enum Transport {
    /// 普通绑定：319/320 各一个 socket（源端口即目的端口）。
    Bound([UdpSocket; 2]),
    /// Linux raw socket（IP_HDRINCL），伪造源端口与源 IP。
    #[cfg(target_os = "linux")]
    Raw(RawSock),
}

impl PtpMaster {
    /// 启动 PTP grandmaster 线程。`receiver` = 接收端（shairport/nqptp 所在主机），
    /// `local` = 本机 RTSP 连接源 IP（必须与之一致，nqptp 按 IP 匹配时钟）。
    pub fn start(receiver: Ipv4Addr, local: Ipv4Addr) -> PtpMaster {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("ap2-ptp-master".into())
            .spawn(move || run(receiver, local, stop2))
            .ok();
        PtpMaster { stop, thread }
    }

    /// 停止并回收线程。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PtpMaster {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(receiver: Ipv4Addr, local: Ipv4Addr, stop: Arc<AtomicBool>) {
    let transport = match open_transport(local) {
        Ok(t) => t,
        Err(e) => {
            log::warn!("[ptp] PTP master 无法启动（bind/raw 均失败: {e}）；接收端将无时钟源，不会开始播放");
            return;
        }
    };
    let mode = match transport {
        Transport::Bound(_) => "bound",
        #[cfg(target_os = "linux")]
        Transport::Raw(_) => "raw(IP_HDRINCL)",
    };
    log::info!(
        "[ptp] PTP master 已启动（{mode}）: local={local} → receiver={receiver}，Announce 1s + Sync/Follow_Up 125ms"
    );

    let mut seq: u16 = 0;
    let mut last_announce = Instant::now() - ANNOUNCE_INTERVAL;
    let mut last_sync = Instant::now() - SYNC_INTERVAL;
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= last_announce + ANNOUNCE_INTERVAL {
            let (s, n) = realtime_parts();
            let pkt = build_announce(seq, &origin_timestamp(s, n));
            send(&transport, receiver, 320, &pkt);
            last_announce = now;
        }
        if now >= last_sync + SYNC_INTERVAL {
            // 两步 Sync：Sync 帧的 originTimestamp 置零（two-step），真实时刻
            // 放在 Follow_Up 的 preciseOriginTimestamp（IEEE 1588 两步机制）。
            let (s, n) = realtime_parts();
            let ts = origin_timestamp(s, n);
            let sync = build_sync(seq, &[0u8; 10]);
            let fu = build_follow_up(seq, &ts);
            send(&transport, receiver, 319, &sync);
            send(&transport, receiver, 320, &fu);
            last_sync = now;
            seq = seq.wrapping_add(1);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    log::info!("[ptp] PTP master 已停止");
}

fn open_transport(local: Ipv4Addr) -> io::Result<Transport> {
    // 优先 Bound（跨机生产拓扑）。同机时 nqptp 已占 319/320 → EADDRINUSE。
    match (|| -> io::Result<[UdpSocket; 2]> {
        let e = UdpSocket::bind((local, 319))?;
        let g = UdpSocket::bind((local, 320))?;
        Ok([e, g])
    })() {
        Ok(sockets) => return Ok(Transport::Bound(sockets)),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            log::info!("[ptp] 本机 319/320 已被占用（疑似同机 nqptp），回退 raw socket 模式");
        }
        Err(e) => return Err(e),
    }
    #[cfg(target_os = "linux")]
    {
        Ok(Transport::Raw(RawSock::new(local)?))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "319/320 被占用且本平台不支持 raw socket 回退（仅 Linux）",
        ))
    }
}

fn send(t: &Transport, receiver: Ipv4Addr, port: u16, pkt: &[u8]) {
    let dst = (receiver, port);
    match t {
        Transport::Bound(sockets) => {
            let s = if port == 319 { &sockets[0] } else { &sockets[1] };
            if let Err(e) = s.send_to(pkt, dst) {
                log::debug!("[ptp] 发送失败 port={port}: {e}");
            }
        }
        #[cfg(target_os = "linux")]
        Transport::Raw(raw) => {
            raw.send_to(pkt, receiver, port, port); // 源端口 = 目的端口
        }
    }
}

// ---------------------------------------------------------------------------
// 包构造
// ---------------------------------------------------------------------------

/// 公共消息头（34B，字段序见 nqptp-ptp-definitions.h）。
/// `msg_type`：0x00 Sync / 0x08 Follow_Up / 0x0B Announce。
pub(crate) fn build_header(
    msg_type: u8,
    total_len: u16,
    seq: u16,
    flags: u16,
    control_field: u8,
    log_message_interval: u8,
) -> [u8; HEADER_LEN] {
    let mut b = [0u8; HEADER_LEN];
    b[0] = 0x10 | msg_type; // transportSpecific=1（gPTP）<<4 | messageType
    b[1] = 0x02; // minorSdoId/versionPTP
    b[2..4].copy_from_slice(&total_len.to_be_bytes());
    b[4] = 0; // domainNumber
    b[5] = 0; // reserved
    b[6..8].copy_from_slice(&flags.to_be_bytes());
    // b[8..16] correctionField = 0
    // b[16..20] reserved（nqptp 特有 4B）
    b[20..28].copy_from_slice(&CLOCK_ID);
    b[28..30].copy_from_slice(&SOURCE_PORT_ID.to_be_bytes());
    b[30..32].copy_from_slice(&seq.to_be_bytes());
    b[32] = control_field;
    b[33] = log_message_interval;
    b
}

/// 10B PTP 时间戳：48bit 秒（BE）+ 32bit 纳秒（BE）。
pub(crate) fn origin_timestamp(secs: u64, nanos: u32) -> [u8; 10] {
    let mut b = [0u8; 10];
    b[..6].copy_from_slice(&secs.to_be_bytes()[2..8]);
    b[6..10].copy_from_slice(&nanos.to_be_bytes());
    b
}

fn announce_body(origin: &[u8; 10]) -> [u8; 44] {
    let mut b = [0u8; 44];
    b[0..10].copy_from_slice(origin);
    b[10..12].copy_from_slice(&37u16.to_be_bytes()); // currentUtcOffset
    b[12] = 0; // reserved
    b[13] = GM_PRIORITY1;
    b[14..18].copy_from_slice(&GM_CLOCK_QUALITY.to_be_bytes());
    b[18] = GM_PRIORITY2;
    b[19..27].copy_from_slice(&CLOCK_ID); // grandmasterIdentity
    b[27..29].copy_from_slice(&0u16.to_be_bytes()); // stepsRemoved
    b[29] = 0xa0; // timeSource: internal oscillator
    b
}

pub(crate) fn build_announce(seq: u16, origin: &[u8; 10]) -> [u8; ANNOUNCE_LEN] {
    let mut pkt = [0u8; ANNOUNCE_LEN];
    pkt[..HEADER_LEN].copy_from_slice(&build_header(0x0b, ANNOUNCE_LEN as u16, seq, 0x0008, 5, 0));
    pkt[HEADER_LEN..].copy_from_slice(&announce_body(origin));
    pkt
}

pub(crate) fn build_sync(seq: u16, origin: &[u8; 10]) -> [u8; SYNC_LEN] {
    let mut pkt = [0u8; SYNC_LEN];
    pkt[..HEADER_LEN].copy_from_slice(&build_header(0x00, SYNC_LEN as u16, seq, 0x0002, 0, 0xfd));
    pkt[HEADER_LEN..].copy_from_slice(origin);
    pkt
}

pub(crate) fn build_follow_up(seq: u16, precise: &[u8; 10]) -> [u8; SYNC_LEN] {
    let mut pkt = [0u8; SYNC_LEN];
    pkt[..HEADER_LEN].copy_from_slice(&build_header(0x08, SYNC_LEN as u16, seq, 0x0000, 2, 0xfd));
    pkt[HEADER_LEN..].copy_from_slice(precise);
    pkt
}

fn realtime_parts() -> (u64, u32) {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs(), d.subsec_nanos())
}

// ---------------------------------------------------------------------------
// Linux raw socket（同机部署回退）
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
struct RawSock {
    fd: libc::c_int,
    local: Ipv4Addr,
}

#[cfg(target_os = "linux")]
impl RawSock {
    fn new(local: Ipv4Addr) -> io::Result<Self> {
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_RAW, libc::IPPROTO_RAW) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let one: libc::c_int = 1;
        let rc = unsafe {
            libc::setsockopt(
                fd,
                libc::IPPROTO_IP,
                libc::IP_HDRINCL,
                &one as *const libc::c_int as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if rc != 0 {
            let e = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }
        Ok(RawSock { fd, local })
    }

    /// 发送自拼 UDP 包：源端口=目的端口=port，源 IP=local（raw socket 不绑定端口）。
    fn send_to(&self, payload: &[u8], dst: Ipv4Addr, sport: u16, dport: u16) {
        let packet = build_raw_udp(self.local, dst, sport, dport, payload);
        let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = 0;
        sa.sin_addr = libc::in_addr {
            s_addr: u32::from(dst).to_be(),
        };
        let rc = unsafe {
            libc::sendto(
                self.fd,
                packet.as_ptr() as *const libc::c_void,
                packet.len(),
                0,
                &sa as *const libc::sockaddr_in as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            log::debug!("[ptp] raw 发送失败: {}", io::Error::last_os_error());
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for RawSock {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

/// 构造 IPv4(20B)+UDP(8B) 包（UDP 校验和置 0，IPv4 合法）。
#[allow(dead_code)] // 非 Linux 平台仅单测使用
pub(crate) fn build_raw_udp(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    sport: u16,
    dport: u16,
    payload: &[u8],
) -> Vec<u8> {
    let udp_len = 8 + payload.len();
    let total = 20 + udp_len;
    let mut p = Vec::with_capacity(total);
    p.push(0x45); // version 4, IHL 5
    p.push(0); // TOS
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]); // id
    p.extend_from_slice(&0x4000u16.to_be_bytes()); // DF
    p.push(64); // TTL
    p.push(17); // proto UDP
    p.extend_from_slice(&[0, 0]); // checksum 占位
    p.extend_from_slice(&src.octets());
    p.extend_from_slice(&dst.octets());
    p.extend_from_slice(&sport.to_be_bytes());
    p.extend_from_slice(&dport.to_be_bytes());
    p.extend_from_slice(&(udp_len as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]); // UDP checksum = 0
    p.extend_from_slice(payload);
    let csum = ip_checksum(&p[..20]);
    p[10..12].copy_from_slice(&csum.to_be_bytes());
    p
}

/// IPv4 头校验和（16 位反码和）。
#[allow(dead_code)]
pub(crate) fn ip_checksum(hdr: &[u8]) -> u16 {
    let mut sum = 0u32;
    for chunk in hdr.chunks(2) {
        let w = if chunk.len() == 2 {
            u16::from_be_bytes([chunk[0], chunk[1]]) as u32
        } else {
            (chunk[0] as u32) << 8
        };
        sum += w;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout_matches_nqptp_34_bytes() {
        let h = build_header(0x0b, 78, 0x1234, 0x0008, 5, 0);
        assert_eq!(h.len(), 34);
        assert_eq!(h[0], 0x1b); // 0x10 | 0x0B
        assert_eq!(h[1], 0x02);
        assert_eq!(&h[2..4], &78u16.to_be_bytes());
        assert_eq!(h[4], 0); // domain
        assert_eq!(&h[6..8], &0x0008u16.to_be_bytes()); // flags big-endian
        assert_eq!(&h[8..16], &[0u8; 8]); // correctionField
        assert_eq!(&h[16..20], &[0u8; 4]); // reserved_l（nqptp 特有）
        assert_eq!(&h[20..28], &CLOCK_ID);
        assert_eq!(&h[28..30], &SOURCE_PORT_ID.to_be_bytes());
        assert_eq!(&h[30..32], &0x1234u16.to_be_bytes());
        assert_eq!(h[32], 5);
        assert_eq!(h[33], 0);
    }

    #[test]
    fn announce_is_78_bytes_and_body_fields_match_srptools_peer() {
        let ts = origin_timestamp(1_700_000_000, 123_456_789);
        let pkt = build_announce(1, &ts);
        assert_eq!(pkt.len(), 78);
        // body: origin(10) utc(2) res(1) p1(1) quality(4) p2(1) gmId(8) steps(2) timeSource(1)
        assert_eq!(&pkt[34..44], &ts);
        assert_eq!(&pkt[44..46], &37u16.to_be_bytes());
        assert_eq!(pkt[46], 0);
        assert_eq!(pkt[47], 128);
        assert_eq!(&pkt[48..52], &GM_CLOCK_QUALITY.to_be_bytes());
        assert_eq!(pkt[52], 128);
        assert_eq!(&pkt[53..61], &CLOCK_ID);
        assert_eq!(&pkt[61..63], &0u16.to_be_bytes());
        assert_eq!(pkt[63], 0xa0);
    }

    #[test]
    fn sync_and_follow_up_are_44_bytes() {
        let ts = origin_timestamp(42, 7);
        let sync = build_sync(9, &[0u8; 10]);
        let fu = build_follow_up(9, &ts);
        assert_eq!(sync.len(), 44);
        assert_eq!(fu.len(), 44);
        assert_eq!(sync[0] & 0x0f, 0x00); // Sync
        assert_eq!(&sync[6..8], &0x0002u16.to_be_bytes()); // two-step
        assert_eq!(fu[0] & 0x0f, 0x08); // Follow_Up
        assert_eq!(&fu[34..44], &ts);
        assert_eq!(sync[32], 0);
        assert_eq!(fu[32], 2);
    }

    #[test]
    fn origin_timestamp_uses_48bit_seconds_be() {
        let ts = origin_timestamp(0x0011_2233_4455, 0xaabb_ccdd);
        assert_eq!(
            ts,
            [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0xaa, 0xbb, 0xcc, 0xdd]
        );
    }

    #[test]
    fn raw_udp_checksum_and_layout() {
        let src: Ipv4Addr = "192.168.50.2".parse().unwrap();
        let dst: Ipv4Addr = "192.168.50.2".parse().unwrap();
        let payload = [1u8, 2, 3];
        let p = build_raw_udp(src, dst, 319, 319, &payload);
        assert_eq!(p.len(), 20 + 8 + 3);
        assert_eq!(p[0], 0x45);
        assert_eq!(p[8], 64); // ttl
        assert_eq!(p[9], 17); // udp
        assert_eq!(&p[12..16], &src.octets());
        assert_eq!(&p[16..20], &dst.octets());
        assert_eq!(&p[20..22], &319u16.to_be_bytes());
        assert_eq!(&p[22..24], &319u16.to_be_bytes());
        assert_eq!(&p[24..26], &11u16.to_be_bytes()); // udp len
        // 校验和自验：把校验和字段清零后重算，应等于字段现值
        let stored = u16::from_be_bytes([p[10], p[11]]);
        let mut zeroed = p.clone();
        zeroed[10] = 0;
        zeroed[11] = 0;
        assert_eq!(ip_checksum(&zeroed[..20]), stored);
    }

    #[test]
    fn realtime_parts_monotonic_nonzero() {
        let (s, n) = realtime_parts();
        assert!(s > 1_600_000_000); // 合理墙钟
        assert!(n < 1_000_000_000);
    }
}
