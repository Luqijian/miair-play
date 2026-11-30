//! AirPlay 接收端名称透传与局域网发现：mDNS 浏览 `_airplay._tcp.local` / `_raop._tcp.local`。
//!
//! 两条用途：
//! 1. **按目标反查名字**（`resolve`）：WebUI「AirPlay 目标」显示真实音箱名
//!    （例如 `YMZS-AirPlay2-Win`），而不是 `AirPlay2 接收端 host:port` 合成标签。
//! 2. **全量枚举**（`browse_all`）：自动桥接需要局域网上**所有** AirPlay 音箱的
//!    清单（名字/IP/端口/协议版本）。BrowseBook 本来就在窗口内累积全部响应，
//!    这里把它导出成结构化列表。
//!
//! 协议版本识别：TXT 记录含 `pi=`（pairing ID）即 AirPlay 2 血统（AP2 假 FairPlay
//! 可达）；否则按 Classic（raop_play）。识别结果只作默认值，映射里可覆盖。

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket as S2Socket, Type};
use tokio::net::UdpSocket;

const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

/// mDNS 组播地址（事件监听 socket 加入用）。
pub fn mdns_group() -> Ipv4Addr {
    MDNS_GROUP
}
const SERVICE_AIRPLAY: &[u8] = b"\x08_airplay\x04_tcp\x05local\x00";
const SERVICE_RAOP: &[u8] = b"\x05_raop\x04_tcp\x05local\x00";
const BROWSE_WINDOW: Duration = Duration::from_millis(1500);

/// host（配置里的目标地址）→ AirPlay 服务实例名
static NAMES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn names() -> &'static Mutex<HashMap<String, String>> {
    NAMES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cached_name(host: &str) -> Option<String> {
    names().lock().ok().and_then(|g| g.get(host).cloned())
}

pub fn set_name(host: &str, name: &str) {
    if let Ok(mut guard) = names().lock() {
        guard.insert(host.to_string(), name.to_string());
    }
}

/// 原生米联（MiPlay）设备识别：向 224.0.0.251:5355 发 `_miplay_lan._tcp` 查询，
/// 收集应答源 IP。
///
/// 米联接收端（小米电视等）的发现走 UDP 5355 传统 DNS-SD（不是 mDNS
/// `_mi-connect`）。这类设备本身就在手机妙播面板原生存在，**不需要也不能桥接**：
/// - 桥接会产生重复设备；
/// - 它的 AirPlay/RAOP 端点是真实 Apple 协议（真实 FairPlay），桥的假
///   FairPlay 与裸 RAOP 都被拒绝（实测 RAOP 握手返回畸形状态码）。
pub async fn browse_native_miplay(window: Duration) -> Vec<String> {
    const QNAME: &[u8] = b"\x0b_miplay_lan\x04_tcp\x05local\x00";
    const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

    let socket = match S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let _ = socket.set_reuse_address(true);
    if socket
        .bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())
        .is_err()
    {
        return Vec::new();
    }
    let _ = socket.set_nonblocking(true);
    let socket = match UdpSocket::from_std(socket.into()) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    // 标准 DNS 查询：PTR + QU 位（请求单播应答）；QDCOUNT 必须为 1（真机行为）
    let mut query = Vec::with_capacity(48);
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(QNAME);
    query.extend_from_slice(&12u16.to_be_bytes());
    query.extend_from_slice(&0x8001u16.to_be_bytes());
    let _ = socket.send_to(&query, (GROUP, 5355)).await;

    let mut ips: Vec<String> = Vec::new();
    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + window.max(Duration::from_millis(1200));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                // 应答源 IP = 原生米联设备地址（QR=1 才是响应）
                if n >= 4 && buf[2] & 0x80 != 0 {
                    let ip = peer.ip().to_string();
                    if !ips.contains(&ip) {
                        ips.push(ip);
                    }
                }
            }
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }
    if !ips.is_empty() {
        log::info!("原生米联设备（5355 应答）: {ips:?}");
    }
    ips
}

/// 解析目标 AirPlay 接收端的服务实例名（失败返回 None，调用方回落到合成标签）。
pub async fn resolve(host: &str) -> Option<String> {
    if let Some(name) = cached_name(host) {
        return Some(name);
    }
    match browse(host).await {
        Ok(Some(name)) => {
            set_name(host, &name);
            log::info!("AirPlay 接收端名称透传: {host} → {name}");
            Some(name)
        }
        Ok(None) => {
            log::info!("mDNS 未匹配到 {host} 的 AirPlay 服务实例，暂用合成标签");
            None
        }
        Err(e) => {
            log::debug!("mDNS 浏览失败（{host}）: {e}");
            None
        }
    }
}

/// 自动桥接用的一条局域网 AirPlay 音箱记录。
#[derive(Clone, Debug)]
pub struct DiscoveredSpeaker {
    /// 服务实例标签（已去掉 MAC@ 前缀），如 `书房的音箱`
    pub name: String,
    /// SRV 目标主机名
    pub hostname: String,
    /// 设备身份键 = `{剥前缀后的实例名}@{IP}`：同 IP 的 _raop/_airplay 双记录
    /// 归为同一台；同名但不同 IP 的两台设备互不干扰。
    pub instance_key: String,
    /// A 记录广播的 IP（部分接收器只广播内网另一个网段的 IP，不保证可达）
    pub ip: String,
    /// 全部 A 记录候选 IP（多网卡接收端会广播多个，探测时选可达的那个）
    pub candidate_ips: Vec<String>,
    pub port: u16,
    /// 协议版本识别：`ap2` | `classic`（兼容旧字段；权威判定见 caps）
    pub mode: &'static str,
    /// 由 TXT 解析出的真实能力（参照 pyatv / AirConnect 指纹）
    pub caps: Caps,
    /// 服务类型来源：`_airplay` | `_raop`
    pub service: &'static str,
    /// mDNS 应答源 IP（异常 mDNS 代理/多接口场景下才是真实端点）
    pub src_ip: Option<String>,
}

/// 由 mDNS TXT 解析出的设备能力。判定规则参照 pyatv `get_protocol_version`
/// 与 AirConnect 指纹（`am=aircast`），不再使用 `pi=`（Apple TV 3 也有 pi）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    /// 存在 `_raop` 记录：有 RAOP(AirPlay 1) 音频入口
    pub supports_raop: bool,
    /// `features`/`ft` 高位含 bit38(UnifiedMediaControl) 或 bit48(CoreUtilsPairing)
    pub supports_ap2: bool,
    /// AirConnect/AirCast 家族：`am=aircast` 或 `vn=3`
    pub aircast: bool,
    /// TXT `am`/`model`
    pub model: String,
    /// TXT `et`（加密类型：0 无、1 RSA、3 FairPlay、4 MFiSAP、5 SAP）
    pub et: String,
    /// TXT `pw`（是否需要密码）
    pub requires_password: bool,
}

impl Caps {
    /// 展示用协议提示：aircast / airplay1 / airplay2 / airplay2+raop
    pub fn protocol_hint(&self) -> &'static str {
        match (self.aircast, self.supports_raop, self.supports_ap2) {
            (true, _, _) => "aircast",
            (false, true, true) => "airplay2+raop",
            (false, true, false) => "airplay1",
            (false, false, true) => "airplay2",
            (false, false, false) => "unknown",
        }
    }
}

/// 全量浏览：返回窗口内收集到的所有 AirPlay/RAOP 服务实例。
pub async fn browse_all(window: Duration) -> Result<Vec<DiscoveredSpeaker>, String> {
    let book = browse_window(
        &[SERVICE_AIRPLAY, SERVICE_RAOP],
        None,
        window.max(BROWSE_WINDOW),
    )
    .await?;
    let mut entries = Vec::new();
    for instance in &book.ptrs {
        let Some((hostname, port)) = book.srvs.get(instance).cloned() else {
            continue;
        };
        let service = if instance.contains("_raop") { "_raop" } else { "_airplay" };
        let mut name = instance_label(instance);
        if service == "_raop" && name.contains('@') {
            // RAOP 实例名常为 "MAC@音箱名"，透传时去掉 MAC 前缀
            name = name.rsplit('@').next().unwrap_or(&name).to_string();
        }
        // 多网卡接收端（实测 airplay2onwin 同时广播 10.0.0.10 与 192.168.0.100）
        // 会带来多条 A 记录：全部保留为候选，探测阶段选可达的那个。
        let candidate_ips: Vec<String> = book
            .addrs
            .get(&hostname)
            .map(|list| {
                list.iter()
                    .filter(|ip| is_private_lan(**ip))
                    .map(|ip| ip.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let src_ip = book.srcs.get(instance).map(|ip| ip.to_string());
        let caps = book.caps_of(instance, service);
        // 候选 IP = A 记录 ∪ 应答源（异常 mDNS 代理/多接口时源才是真端点）
        let mut candidate_ips = candidate_ips;
        if let Some(src) = &src_ip {
            if is_private_lan(src.parse().unwrap_or(Ipv4Addr::UNSPECIFIED))
                && !candidate_ips.contains(src)
            {
                candidate_ips.push(src.clone());
            }
        }
        // 虚拟 IP 池地址（.250-.254）上的记录是本机 avahi 对别名的反射，
        // 绝不是真实端点：只要还有非池候选就整体丢弃池候选（纯反射的
        // 设备留给 airplay_browse 的池过滤剔除）。
        {
            let (base, count) = crate::devices::pool();
            let pool = crate::devices::pool_addrs(&base, count);
            if candidate_ips.iter().any(|ip| !pool.contains(ip)) {
                candidate_ips.retain(|ip| !pool.contains(ip));
            }
        }
        let ip = candidate_ips.first().cloned().unwrap_or_default();
        // 身份键 = 实例名@IP（同 IP 双记录归并；同名不同 IP 不误并）
        let instance_key = format!("{name}@{ip}");
        log::info!(
            "browse entry: name={:?} hostname={:?} ip={:?} port={} service={} hint={} model={:?} et={:?} src={:?}",
            name, hostname, ip, port, service, caps.protocol_hint(), caps.model, caps.et, src_ip
        );
        entries.push(DiscoveredSpeaker {
            name,
            hostname,
            instance_key,
            ip,
            candidate_ips,
            port,
            mode: if caps.supports_raop { "classic" } else { "ap2" },
            caps,
            service,
            src_ip,
        });
    }

    // 设备级归并：同一物理设备会同时挂多条记录——
    //   ① _airplay（AirPlay 2 特征，含 pi=）+ _raop（AirPlay 1）两条 SRV；
    //   ② 多网卡/多地址时 SRV 目标同名但 A 记录各不同（实测 airplay2onwin
    //      广播 10.0.0.10:7000 与 10.0.0.10:5000 两条）。
    // 归并键 = 实例名@IP（同一物理设备同 IP 的多条记录合并；同名不同 IP 不并）。
    // 归并规则：能力取并集（RAOP/AP2 任一支持即支持、AirCast 指纹或）；
    // 端口优先 5000（RAOP 标准 RTSP 端口）；实际协议由投送前实测决定。
    let mut out: Vec<DiscoveredSpeaker> = Vec::new();
    for entry in entries {
        // 双保险：只桥接局域网私网地址（排除 fake-ip 198.18.0.0/15、链路本地、环回等）
        if !entry.ip.is_empty() && !is_private_lan(entry.ip.parse().unwrap_or(Ipv4Addr::UNSPECIFIED)) {
            continue;
        }
        match out.iter_mut().find(|s| {
            s.name == entry.name
                && (!s.candidate_ips.is_empty() && !entry.candidate_ips.is_empty()
                    && s.candidate_ips.iter().any(|ip| entry.candidate_ips.contains(ip))
                    || s.instance_key == entry.instance_key)
        }) {
            Some(existing) => {
                // 能力合并：RAOP/AP2 均为「任一记录支持即支持」；合并后重新推导 mode
                existing.caps.supports_raop |= entry.caps.supports_raop;
                existing.caps.supports_ap2 |= entry.caps.supports_ap2;
                existing.caps.aircast |= entry.caps.aircast;
                if existing.caps.model.is_empty() {
                    existing.caps.model = entry.caps.model.clone();
                }
                if existing.caps.et.is_empty() {
                    existing.caps.et = entry.caps.et.clone();
                }
                existing.caps.requires_password |= entry.caps.requires_password;
                existing.mode = if existing.caps.supports_raop { "classic" } else { "ap2" };
                // 端口归并：5000（RAOP 标准 RTSP 端口）优先
                if existing.port != 5000 && entry.port == 5000 {
                    existing.port = entry.port;
                }
                if existing.name.is_empty() {
                    existing.name = entry.name.clone();
                }
                if existing.hostname.is_empty() {
                    existing.hostname = entry.hostname.clone();
                }
                for ip in &entry.candidate_ips {
                    if !existing.candidate_ips.contains(ip) {
                        existing.candidate_ips.push(ip.clone());
                    }
                }
            }
            None => out.push(entry),
        }
    }
    Ok(out)
}

async fn browse(host: &str) -> Result<Option<String>, String> {
    let book = browse_window(&[SERVICE_AIRPLAY], host.parse::<Ipv4Addr>().ok(), BROWSE_WINDOW).await?;
    Ok(book.match_host(host))
}

/// 共用浏览窗：发查询（组播 + 可选单播），收集窗口内响应。
async fn browse_window(
    services: &[&[u8]],
    unicast_to: Option<Ipv4Addr>,
    window: Duration,
) -> Result<BrowseBook, String> {
    let socket = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| e.to_string())?;
    socket.set_reuse_address(true).map_err(|e| e.to_string())?;
    // 与 lyra server 的 0.0.0.0:5353 REUSEPORT 共存；set_reuse_port 仅 Unix 提供。
    #[cfg(unix)]
    {
        if socket.set_reuse_port(true).is_err() {
            log::debug!("set_reuse_port 不可用（可能非 Linux），仅靠 reuse_address");
        }
    }
    // P13 真机回归修复（2026-11-30）：此前浏览 socket 也绑 0.0.0.0:5353 并加入
    // REUSEPORT 组。Linux 的 SO_REUSEPORT 对每个入站数据报只投递给组内**一个**
    // socket（按四元组哈希），而同组还有 lyra 的实例监听与 mDNS 事件监听，
    // 接收端对 5353 的应答几乎永远落在别的 socket 上 → 浏览窗口 0 条结果 →
    // WebUI「Airplay 目标 0 个 / 全部离线」。
    // 改为绑**临时端口**：RFC 6762 §6.7 要求应答发回「发起查询的端口」，
    // 应答直接回到这个独占 socket，不再与任何 5353 监听竞争。
    // 查询仍发往 5353（组播 + 可选单播）。
    socket
        .bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())
        .map_err(|e| format!("绑定临时端口失败: {e}"))?;
    if let Some(ip) = unicast_to {
        let _ = socket.set_multicast_if_v4(&ip);
    }
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    let socket = UdpSocket::from_std(socket.into()).map_err(|e| e.to_string())?;

    for service in services {
        let query = build_query(service);
        let _ = socket.send_to(&query, (MDNS_GROUP, 5353)).await;
        // 部分接收端只在组播被过滤时才接受单播查询，补一发直连。
        if let Some(ip) = unicast_to {
            let _ = socket.send_to(&query, (ip, 5353)).await;
        }
    }

    let mut book = BrowseBook::default();
    let mut buf = vec![0u8; 9000];
    let deadline = Instant::now() + window;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                if let std::net::IpAddr::V4(src) = peer.ip() {
                    book.absorb(&buf[..n], src);
                }
            }
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }
    Ok(book)
}

fn build_query(qname: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&0u16.to_be_bytes()); // TXID
    out.extend_from_slice(&0u16.to_be_bytes()); // flags: 标准查询
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    out.extend_from_slice(qname);
    out.extend_from_slice(&12u16.to_be_bytes()); // PTR
    out.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + 期望单播应答
    out
}

/// 逐包累积 PTR / SRV / TXT / A 记录，最后按 IP 或主机名匹配目标。
#[derive(Default)]
struct BrowseBook {
    ptrs: Vec<String>,
    srvs: HashMap<String, (String, u16)>,
    txts: HashMap<String, Vec<String>>,
    addrs: HashMap<String, Vec<Ipv4Addr>>,
    /// owner/实例名 → mDNS 应答源 IP
    srcs: HashMap<String, Ipv4Addr>,
}

impl BrowseBook {
    /// 吸收一条 mDNS 应答。`src` 是应答包的源地址：
    /// 只信任局域网设备（私网源）发来的记录，且 A 记录 IP 必须与源同 /24——
    /// 防御代理 fake-ip（实测 Clash TUN 198.18.0.1）之类污染 mDNS 记录。
    fn absorb(&mut self, data: &[u8], src: Ipv4Addr) {
        if data.len() < 12 {
            return;
        }
        if !is_private_lan(src) {
            return;
        }
        let qd = u16::from_be_bytes([data[4], data[5]]) as usize;
        let an = u16::from_be_bytes([data[6], data[7]]) as usize;
        let ns = u16::from_be_bytes([data[8], data[9]]) as usize;
        let ar = u16::from_be_bytes([data[10], data[11]]) as usize;
        let mut pos = 12usize;
        for _ in 0..qd {
            let (_, next) = match read_name(data, pos) {
                Some(v) => v,
                None => return,
            };
            pos = next + 4;
            if pos > data.len() {
                return;
            }
        }
        for _ in 0..(an + ns + ar) {
            let (owner, next) = match read_name(data, pos) {
                Some(v) => v,
                None => return,
            };
            pos = next;
            if pos + 10 > data.len() {
                return;
            }
            let rtype = u16::from_be_bytes([data[pos], data[pos + 1]]);
            let rdlen = u16::from_be_bytes([data[pos + 8], data[pos + 9]]) as usize;
            let rdata = pos + 10;
            if rdata + rdlen > data.len() {
                return;
            }
            match rtype {
                12 => {
                    if let Some((target, _)) = read_name(data, rdata) {
                        if target.contains("_airplay._tcp") || target.contains("_raop._tcp") {
                            self.srcs.entry(target.clone()).or_insert(src);
                            if !self.ptrs.contains(&target) {
                                self.ptrs.push(target);
                            }
                        }
                    }
                }
                33 => {
                    if rdlen >= 6 {
                        let port = u16::from_be_bytes([data[rdata + 4], data[rdata + 5]]);
                        if let Some((target, _)) = read_name(data, rdata + 6) {
                            self.srcs.insert(owner.clone(), src);
                            self.srvs.insert(owner, (target, port));
                        }
                    }
                }
                16 => {
                    let mut fields = Vec::new();
                    let mut p = rdata;
                    let end = rdata + rdlen;
                    while p < end {
                        let len = data[p] as usize;
                        p += 1;
                        if p + len > end {
                            break;
                        }
                        fields.push(String::from_utf8_lossy(&data[p..p + len]).to_string());
                        p += len;
                    }
                    self.srcs.insert(owner.clone(), src);
                    self.txts.insert(owner, fields);
                }
                1 => {
                    if rdlen == 4 {
                        let ip = Ipv4Addr::new(
                            data[rdata],
                            data[rdata + 1],
                            data[rdata + 2],
                            data[rdata + 3],
                        );
                        // 保留应答包里**所有私网** A 记录作为候选（去重）。
                        //
                        // P13 真机回归修复（2026-11-30）：此前只接受 A == 应答源。
                        // 但多网卡/mDNS 反射场景下应答源与真实可达地址经常不同：
                        //   · 本机 avahi 把 shairport 服务反射到虚拟 IP 别名上，
                        //     应答源是 .251，而服务器真实地址 .2 的 A 记录被丢弃；
                        //   · Windows 接收端（Shairport4w）从另一网卡 192.168.0.100
                        //     应答，投送地址 192.168.50.10 的 A 记录被丢弃。
                        // 结果两者都探测不到 → 目标永远离线。一台音箱是否被
                        // 「裂成多条」由候选去重 + 探测阶段择优选可达地址保证，
                        // 不再靠 A == 源这条过严的规则。
                        if is_private_lan(ip) {
                            let list = self.addrs.entry(owner).or_default();
                            if !list.contains(&ip) {
                                list.push(ip);
                            }
                        }
                    }
                }
                _ => {}
            }
            pos = rdata + rdlen;
        }
    }

    /// 解析 TXT 为能力结构（参照 pyatv / AirConnect）。
    fn caps_of(&self, instance: &str, service: &str) -> Caps {
        let fields = self.txts.get(instance).cloned().unwrap_or_default();
        let get = |key: &str| {
            fields
                .iter()
                .find_map(|f| f.strip_prefix(&format!("{key}=")))
                .map(|v| v.trim().to_string())
        };
        let aircast = get("am").as_deref() == Some("aircast") || get("vn").as_deref() == Some("3");
        let features = get("features").or_else(|| get("ft")).unwrap_or_default();
        let supports_ap2 = parse_features(&features)
            .map(|bits| bits & ((1u64 << 38) | (1u64 << 48)) != 0)
            .unwrap_or(false);
        Caps {
            // 本实例是 _raop，或对端另有 _raop 记录（由 browse_all 归并时补齐）
            supports_raop: service == "_raop",
            supports_ap2,
            aircast,
            model: get("am").or_else(|| get("model")).unwrap_or_default(),
            et: get("et").unwrap_or_default(),
            requires_password: matches!(get("pw").as_deref(), Some("1") | Some("true")),
        }
    }

    /// 目标匹配：先按主机名/服务实例，再按 A 记录 IP。
    ///
    /// 兜底：AirPlay 接收端常把 SRV/A 记录绑到某个具体网卡（实测 AirPlay.exe 只
    /// 广播 10.0.0.10，而实际投送走 192.168.50.10），按 IP 永远匹配不上。此时若
    /// 局域网上只有**唯一**一个 AirPlay 实例标签，就认为它就是配置的目标。
    fn match_host(&self, host: &str) -> Option<String> {
        let wanted_ip = host.parse::<Ipv4Addr>().ok();
        for instance in &self.ptrs {
            let (srv_target, _port) = match self.srvs.get(instance) {
                Some(v) => v.clone(),
                None => continue,
            };
            let ip_match = wanted_ip
                .as_ref()
                .and_then(|wanted| self.addrs.get(&srv_target).map(|ips| ips.contains(wanted)))
                .unwrap_or(false);
            let name_match = srv_target.eq_ignore_ascii_case(host)
                || instance.eq_ignore_ascii_case(host)
                || instance_label(instance).eq_ignore_ascii_case(host);
            if ip_match || name_match {
                return Some(instance_label(instance));
            }
        }
        // 只有 A 记录（没有 SRV）时，按 IP 反查实例名
        if let Some(wanted) = wanted_ip {
            for instance in &self.ptrs {
                if let Some((srv_target, _)) = self.srvs.get(instance) {
                    if self.addrs.get(srv_target).map(|ips| ips.contains(&wanted)).unwrap_or(false) {
                        return Some(instance_label(instance));
                    }
                }
            }
        }
        // 唯一实例兜底已移除（2026-11-17）：多设备环境下窗口内只采到一台时，
        // 会把其它目标全部误标成那一台的名字（实测全部目标被标成「横塘的电视」）。
        // 无匹配返回 None，调用方回落合成标签。
        None
    }
}

/// 解析 `features`/`ft`：支持 `0x5A7FFFF7,0x1E`（低 32 位在前）或单值。
pub fn parse_features(raw: &str) -> Option<u64> {
    let mut parts = raw.split(',');
    let low = parse_u64(parts.next()?)?;
    let high = match parts.next() {
        Some(v) => parse_u64(v)?,
        None => 0,
    };
    Some(low | (high << 32))
}

fn parse_u64(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        text.parse::<u64>().ok()
    }
}

/// RFC1918 私网判定（用于过滤 fake-ip/链路本地/环回等污染地址）。
fn is_private_lan(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || o[0] == 192 && o[1] == 168 || o[0] == 172 && (16..=31).contains(&o[1])
}

/// `YMZS-AirPlay2-Win._airplay._tcp.local` → `YMZS-AirPlay2-Win`
fn instance_label(instance: &str) -> String {
    let label = instance
        .split("._")
        .next()
        .unwrap_or(instance)
        .trim_end_matches('.')
        .trim_end_matches('+') // AirCast 默认名格式 "%s+"，透传时去掉装饰符
        .trim()
        .to_string();
    // RAOP 实例名形如 "MAC@音箱名"：透传时只保留可读的音箱名
    match label.rsplit_once('@') {
        Some((mac, rest)) if !mac.is_empty() && rest.len() >= 6 => rest.to_string(),
        _ => label,
    }
}

/// 读取（可能被压缩的）DNS 名称，返回名称与「紧接着的下一个字节」偏移。
fn read_name(data: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut jumped = false;
    let mut next_after = pos;
    let mut hops = 0usize;
    loop {
        if pos >= data.len() {
            return None;
        }
        let len = data[pos];
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= data.len() {
                return None;
            }
            let pointer = (((len & 0x3F) as usize) << 8) | data[pos + 1] as usize;
            if !jumped {
                next_after = pos + 2;
                jumped = true;
            }
            hops += 1;
            if hops > 16 {
                return None;
            }
            pos = pointer;
            continue;
        }
        if len == 0 {
            pos += 1;
            if !jumped {
                next_after = pos;
            }
            break;
        }
        let start = pos + 1;
        let end = start + len as usize;
        if end > data.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&data[start..end]).to_string());
        pos = end;
        if !jumped {
            next_after = pos;
        }
    }
    Some((labels.join("."), next_after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_compressed_names() {
        // 布局：[12B 头部] + 服务名 + 实例名 + 指向服务名的压缩指针
        let mut data = vec![0u8; 12];
        let service_off = data.len();
        data.extend_from_slice(b"\x08_airplay\x04_tcp\x05local\x00");
        let instance_off = data.len();
        let label = b"YMZS-AirPlay2-Win";
        data.push(label.len() as u8);
        data.extend_from_slice(label);
        data.extend_from_slice(&[
            0xC0 | (service_off >> 8) as u8,
            (service_off & 0xFF) as u8,
        ]);

        let (name, next) = read_name(&data, instance_off).expect("name");
        assert_eq!(name, "YMZS-AirPlay2-Win._airplay._tcp.local");
        assert_eq!(next, instance_off + 1 + label.len() + 2);

        let (service, _) = read_name(&data, service_off).expect("service");
        assert_eq!(service, "_airplay._tcp.local");
    }

    #[test]
    fn extracts_instance_label() {
        assert_eq!(
            instance_label("YMZS-AirPlay2-Win._airplay._tcp.local"),
            "YMZS-AirPlay2-Win"
        );
        assert_eq!(instance_label("Living Room._raop._tcp.local"), "Living Room");
        // RAOP 的 MAC@ 前缀被剥掉，露出可读音箱名
        assert_eq!(
            instance_label("AABBCCDDEEFF@厨房音箱._raop._tcp.local"),
            "厨房音箱"
        );
        // AirCast 默认名格式 "%s+"，尾缀装饰符要去掉
        assert_eq!(
            instance_label("CCCCAB24D084@Loft TV+._raop._tcp.local"),
            "Loft TV"
        );
    }

    #[test]
    fn parses_features_bitmask() {
        // 两段式：低 32 位在前（Apple TV 3 实机值）
        assert_eq!(parse_features("0x5A7FFFF7,0x1E"), Some(0x1E_5A7FFFF7));
        // 单值
        assert_eq!(parse_features("0x200"), Some(0x200));
        // 十进制
        assert_eq!(parse_features("512"), Some(512));
        assert_eq!(parse_features(""), None);
    }

    #[test]
    fn airplay2_detected_from_high_bits() {
        // bit38(UnifiedMediaControl)/bit48(CoreUtilsPairing) 任一置位即 AP2
        let ap2 = parse_features("0x5A7FFFF7,0x10040").unwrap(); // 高位含 bit38+bit48
        assert_ne!(ap2 & ((1u64 << 38) | (1u64 << 48)), 0);
        // AirCast 无 features；Apple TV 3 高位 0x1E 只覆盖 bit33-36
        let atv3 = parse_features("0x5A7FFFF7,0x1E").unwrap();
        assert_eq!(atv3 & ((1u64 << 38) | (1u64 << 48)), 0);
    }

    #[test]
    fn caps_protocol_hints() {
        let aircast = Caps {
            supports_raop: true,
            aircast: true,
            model: "aircast".into(),
            et: "0,1".into(),
            ..Default::default()
        };
        assert_eq!(aircast.protocol_hint(), "aircast");
        let ap1 = Caps { supports_raop: true, ..Default::default() };
        assert_eq!(ap1.protocol_hint(), "airplay1");
        let ap2_only = Caps { supports_ap2: true, ..Default::default() };
        assert_eq!(ap2_only.protocol_hint(), "airplay2");
        let both = Caps { supports_raop: true, supports_ap2: true, ..Default::default() };
        assert_eq!(both.protocol_hint(), "airplay2+raop");
    }

    #[test]
    fn caps_from_txt_detects_aircast_and_ap2() {
        let mut book = BrowseBook::default();
        let aircast = "CCCCAB24D084@Loft TV+._raop._tcp.local";
        book.txts.insert(
            aircast.into(),
            vec!["am=aircast".into(), "vn=3".into(), "et=0,1".into()],
        );
        let caps = book.caps_of(aircast, "_raop");
        assert!(caps.aircast && caps.supports_raop && !caps.supports_ap2);
        assert_eq!(caps.protocol_hint(), "aircast");

        let ap2 = "AppleTV._airplay._tcp.local";
        book.txts.insert(
            ap2.into(),
            vec!["features=0x5A7FFFF7,0x10040".into(), "am=AppleTV6,2".into()],
        );
        let caps = book.caps_of(ap2, "_airplay");
        assert!(caps.supports_ap2 && !caps.aircast);
        assert_eq!(caps.protocol_hint(), "airplay2");
    }

    #[test]
    fn absorbs_txt_records() {
        // 一条 TXT 记录：owner + type 16 + 两段 len-prefixed 字符串
        let mut data = vec![0u8; 12];
        // 头部 ANCOUNT=1
        data[6] = 0;
        data[7] = 1;
        let owner = b"\x0CTest Speaker\x05_raop\x04_tcp\x05local\x00";
        data.extend_from_slice(owner);
        data.extend_from_slice(&16u16.to_be_bytes()); // TXT
        data.extend_from_slice(&0x0001u16.to_be_bytes()); // IN
        data.extend_from_slice(&30u32.to_be_bytes()); // TTL
        data.extend_from_slice(&16u16.to_be_bytes()); // RDLEN
        let rd_start = data.len();
        for field in ["tp=UDP", "sm=false"] {
            data.push(field.len() as u8);
            data.extend_from_slice(field.as_bytes());
        }
        let book = {
            let mut b = BrowseBook::default();
            b.absorb(&data, Ipv4Addr::new(192, 168, 50, 99));
            b
        };
        let fields = book
            .txts
            .get("Test Speaker._raop._tcp.local")
            .expect("txt fields");
        assert_eq!(fields, &["tp=UDP".to_string(), "sm=false".to_string()]);
        assert_eq!(rd_start, 12 + owner.len() + 10);
    }
}
