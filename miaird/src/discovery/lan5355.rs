//! UDP 5355 传统 DNS-SD 响应器（移植自 miplay_advertise.py）。
//!
//! 手机每 4 秒向 224.0.0.251:5355 发 _miplay_lan._tcp 查询；响应/宣告必须
//! 经 tx socket（绑虚拟音箱 IP）发出以保证源 IP = 虚拟 IP。
//! 布局硬约束：QDCOUNT=0（回显问题段会让手机解析错位丢包）、SRV 端口=8899、
//! idhash 与 mDNS TXT 的 idHash 逐字节一致。

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use log::{info, warn};
use socket2::{Domain, Protocol, Socket as S2Socket, Type};
use tokio::net::UdpSocket;

use crate::identity::SpeakerIdentity;

const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const SERVICE_QNAME: &[u8] = b"\x0b_miplay_lan\x04_tcp\x05local\x00";
const LAN_ANNOUNCE_ROUNDS: u32 = 3;
const LAN_ANNOUNCE_INTERVAL_MS: u64 = 180;

type Announcer = (Arc<SpeakerIdentity>, Arc<UdpSocket>);

/// 各实例的公告器注册表，供 WebUI「重新发现设备」触发即时公告。
static ANNOUNCERS: std::sync::OnceLock<std::sync::Mutex<Vec<Announcer>>> =
    std::sync::OnceLock::new();

fn register_announcer(identity: Arc<SpeakerIdentity>, tx: Arc<UdpSocket>) {
    let list = ANNOUNCERS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut guard) = list.lock() {
        // 同地址重复 spawn 时替换，避免公告重复发送
        guard.retain(|(existing, _)| existing.address != identity.address);
        guard.push((identity, tx));
    }
}

/// 实例销毁时移除公告器，避免已停止的虚拟音箱仍被「重新发现」触发公告。
pub fn unregister_announcer(address: &str) {
    if let Some(list) = ANNOUNCERS.get() {
        if let Ok(mut guard) = list.lock() {
            guard.retain(|(existing, _)| existing.address != address);
        }
    }
}

/// 立即重发 3 轮 mDNS/5355 公告，让手机重新发现虚拟音箱。
/// 返回触发公告的实例数（0 表示实例尚未启动）。
pub fn trigger_rediscover() -> usize {
    let Some(list) = ANNOUNCERS.get() else {
        return 0;
    };
    let Ok(guard) = list.lock() else {
        return 0;
    };
    let entries: Vec<Announcer> = guard.iter().cloned().collect();
    drop(guard);
    let count = entries.len();
    for (identity, tx) in entries {
        tokio::spawn(async move {
            for _ in 0..LAN_ANNOUNCE_ROUNDS {
                let packet = build_lan_response(&identity, 0, false);
                let _ = tx.send_to(&packet, (MDNS_GROUP, 5355)).await;
                tokio::time::sleep(std::time::Duration::from_millis(LAN_ANNOUNCE_INTERVAL_MS))
                    .await;
            }
        });
    }
    count
}

/// 构造 _miplay_lan._tcp 的 DNS-SD 应答（严格对齐硬件验证报文布局）。
pub fn build_lan_response(identity: &SpeakerIdentity, txid: u16, is_unicast: bool) -> Vec<u8> {
    let ttl = if is_unicast { 10u32 } else { 60u32 };
    let record_class = 0x8001u16; // SRV/TXT/A 带 cache-flush 位
    let control_port = identity.control_port;
    let lan_hostname = format!(
        "miplay-{:02X}{:02X}{:02X}",
        identity.mac[3], identity.mac[4], identity.mac[5]
    );

    let mut out: Vec<u8> = Vec::new();
    // header: TXID flags=0x8400 QD=0 AN=1 NS=0 AR=3
    out.extend_from_slice(&txid.to_be_bytes());
    out.extend_from_slice(&0x8400u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());

    // --- PTR answer ---
    let service_off = out.len();
    out.extend_from_slice(SERVICE_QNAME);
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    let instance = identity.instance_name();
    out.extend_from_slice(&((instance.len() + 3) as u16).to_be_bytes());
    let instance_off = out.len();
    out.push(instance.len() as u8);
    out.extend_from_slice(instance.as_bytes());
    out.extend_from_slice(&(0xC000u16 | service_off as u16).to_be_bytes());

    // --- SRV: 端口必须是 8899（appsData 里的 0x22C3 与之一致）---
    out.extend_from_slice(&(0xC000u16 | instance_off as u16).to_be_bytes());
    out.extend_from_slice(&33u16.to_be_bytes());
    out.extend_from_slice(&record_class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    let srv_len_pos = out.len() - 2;
    let srv_rdata = out.len();
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&control_port.to_be_bytes());
    let host_off = out.len();
    out.push(lan_hostname.len() as u8);
    out.extend_from_slice(lan_hostname.as_bytes());
    out.extend_from_slice(b"\x05local\x00");
    let srv_len = (out.len() - srv_rdata) as u16;
    out[srv_len_pos..srv_len_pos + 2].copy_from_slice(&srv_len.to_be_bytes());

    // --- TXT: appdata JSON（idhash 与 mDNS 逐字节一致）---
    let txt = identity.lan_5355_txt();
    out.extend_from_slice(&(0xC000u16 | instance_off as u16).to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(&record_class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&((txt.len() + 1) as u16).to_be_bytes());
    out.push(txt.len() as u8);
    out.extend_from_slice(&txt);

    // --- A: 虚拟音箱 IP（标准大端；降级路径也保证可达）---
    let ip: Ipv4Addr = identity.address.parse().expect("identity address is IPv4");
    out.extend_from_slice(&(0xC000u16 | host_off as u16).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&record_class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&ip.octets());

    out
}

/// UDP 5355 socket 创建（绑定优先级对齐硬件验证：通配 → 组播目标 → 虚拟 IP）。
fn create_lan_socket(address: &str) -> std::io::Result<S2Socket> {
    let virtual_ip: Ipv4Addr = address.parse().expect("identity address is IPv4");
    let mut last_error = None;
    for bind_addr in ["0.0.0.0", MDNS_GROUP.to_string().as_str(), address] {
        let sock = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        let bind_target: SocketAddr = format!("{bind_addr}:5355")
            .parse()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        match sock.bind(&bind_target.into()) {
            Ok(()) => {
                // 加入组播组（虚拟音箱 IP 所在接口）——收到手机查询的关键
                sock.join_multicast_v4(&MDNS_GROUP, &virtual_ip)?;
                sock.set_multicast_loop_v4(false)?;
                sock.set_multicast_if_v4(&virtual_ip)?;
                info!("LAN 5355 socket 绑定 {bind_addr}:5355");
                return Ok(sock);
            }
            Err(e) => {
                last_error = Some(e);
                continue;
            }
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        format!("无法绑定 UDP 5355（wsdd2 冲突？）: {:?}", last_error),
    ))
}

/// UDP 5355 组播监听 + 主动宣告。
pub struct Lan5355Responder {
    identity: Arc<SpeakerIdentity>,
    rx: Arc<UdpSocket>,
    /// 绑虚拟 IP:5355 的专用 socket：收**单播**查询。
    ///
    /// 多个进程（如 Python 0.2.0 实例）同时绑 0.0.0.0:5355 + SO_REUSEADDR 时，
    /// Linux 对**单播** UDP 只投递给其中一个 socket（选谁由内核决定），后绑的
    /// 实例会永远收不到手机发往本机 IP 的 5355 查询。绑定具体 IP 的 socket
    /// 在路由上更具体，能稳定拿到单播包。
    rx_unicast: Arc<UdpSocket>,
    tx: Arc<UdpSocket>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Lan5355Responder {
    pub async fn start(identity: Arc<SpeakerIdentity>) -> Result<Self, Box<dyn std::error::Error>> {
        let rx = create_lan_socket(&identity.address)?;
        rx.set_nonblocking(true)?;
        let rx = Arc::new(UdpSocket::from_std(rx.into())?);

        // 专用单播 socket（与通配 socket 共存，SO_REUSEADDR）
        let uni = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        uni.set_reuse_address(true)?;
        uni.bind(&format!("{}:5355", identity.address).parse::<SocketAddr>()?.into())?;
        uni.set_nonblocking(true)?;
        let rx_unicast = Arc::new(UdpSocket::from_std(uni.into())?);

        let tx_sock = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        tx_sock.set_reuse_address(true)?;
        tx_sock.bind(
            &format!("{}:5355", identity.address).parse::<SocketAddr>()?.into(),
        )?;
        tx_sock.set_nonblocking(true)?;
        let tx = Arc::new(UdpSocket::from_std(tx_sock.into())?);

        info!(
            "LAN 5355 响应器已启动: {}:5355（通配收组播 + 专用 IP 收单播）",
            identity.address
        );
        Ok(Self { identity, rx, rx_unicast, tx, tasks: Vec::new() })
    }

    pub fn spawn(&mut self) {
        // 注册到全局，供 WebUI「重新发现设备」触发一次即时公告。
        register_announcer(self.identity.clone(), self.tx.clone());
        // 上线主动宣告 3 轮（180ms 间隔，TTL 60 组播包）
        let identity = self.identity.clone();
        let tx = self.tx.clone();
        self.tasks.push(tokio::spawn(async move {
            for round in 1..=LAN_ANNOUNCE_ROUNDS {
                let packet = build_lan_response(&identity, 0, false);
                let _ = tx.send_to(&packet, (MDNS_GROUP, 5355)).await;
                info!(
                    "LAN 宣告 {round}/{} 已发送 ({} 字节)",
                    LAN_ANNOUNCE_ROUNDS,
                    packet.len()
                );
                tokio::time::sleep(std::time::Duration::from_millis(LAN_ANNOUNCE_INTERVAL_MS)).await;
            }
        }));

        // 查询响应循环 ×2：通配 socket（组播查询）+ 专用 IP socket（单播查询）
        for (label, rx) in [("mcast", self.rx.clone()), ("unicast", self.rx_unicast.clone())] {
            let identity = self.identity.clone();
            let tx = self.tx.clone();
            self.tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                loop {
                    match rx.recv_from(&mut buf).await {
                        Ok((n, peer)) => {
                            if let Some(reply) = answer_query(&identity, &buf[..n]) {
                                let _ = tx.send_to(&reply, peer).await;
                                info!("LAN -> _miplay_lan reply to {} ({label})", peer.ip());
                            }
                        }
                        Err(e) => {
                            warn!("LAN 5355 recv error ({label}): {e}");
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                }
            }));
        }
    }

    pub async fn stop(&mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

/// 判断是否为 `_miplay_lan._tcp` 查询；是则构造单播应答。
///
/// 只应答查询：QR=1（响应）或 QDCOUNT=0（宣告）直接忽略。
fn answer_query(identity: &SpeakerIdentity, data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }
    let dns_flags = u16::from_be_bytes([data[2], data[3]]);
    let qdcount = u16::from_be_bytes([data[4], data[5]]);
    if dns_flags & 0x8000 != 0 || qdcount == 0 {
        return None;
    }
    if !contains_subslice(data, SERVICE_QNAME) {
        return None;
    }
    let txid = u16::from_be_bytes([data[0], data[1]]);
    Some(build_lan_response(identity, txid, true))
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    needle.len() <= haystack.len()
        && haystack.windows(needle.len()).any(|w| w == needle)
}
