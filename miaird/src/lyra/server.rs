//! lyra MPT 传输服务器（移植自 src/miair_play/lyra/mpt_server.py）。
//!
//! 事实依据（2026-11 抓包）：
//! - 手机按 SRV 端口学习 lyra 连接端口，但会把历史 mDNS 响应的 UDP 源端口
//!   持久缓存 → KCP 同时监听 SRV(56666) 与历史端口 60949（及控制端口 8899）。
//! - 响应源 IP 必须与 A 记录一致（tx socket 绑虚拟 IP），否则手机丢弃整条记录。
//! - KCP 必须周期 update()（10ms ticker）：kcp 0.1.6 的 enqueue 只入 snd_queue，
//!   只在收包时 update 会导致响应永远滞留 → 16006/4500ms 超时。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};

use log::{debug, info, warn};
use rand::RngCore;

/// S1-13：载荷日志统一入口 —— 默认 debug!（默认日志级别不输出），
/// 且只有开了 `MIAIR_DEBUG_PAYLOAD=1` 才带完整 hex，否则只带安全摘要。
macro_rules! payload_log {
    ($fmt:literal $($rest:tt)*) => {{
        if debug_payload_enabled() {
            info!($fmt $($rest)*);
        } else {
            debug!($fmt $($rest)*);
        }
    }};
}
use socket2::{Domain, Protocol, Socket as S2Socket, Type};
use tokio::net::UdpSocket;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};

use super::kcp::{epoch_ms, KcpSession};
use super::protocol::{
    build_control_auth_response, handle_payload, pb_bytes, pb_var, probe_int, parse_control_frame,
    PeerState,
};
use crate::identity::SpeakerIdentity;

pub const MPT_MAGIC: u32 = 0x12345678;
pub const LYRA_TYPE: &str = "_lyra-mdns._udp.local.";
pub const MI_CONNECT_TYPE: &str = "_mi-connect._udp.local.";
pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// 手机 lyra DeviceManager 缓存的历史连接端口（旧 zeroconf 响应源端口）。
pub const LEGACY_KCP_PORT: u16 = 60949;

const FRAME_HEAD: &[u8] = b"\x09\x04";

fn qname_bytes(service: &str) -> Vec<u8> {
    let service = service.strip_suffix('.').unwrap_or(service);
    let mut out = Vec::new();
    for label in service.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

pub fn lyra_qname() -> &'static [u8] {
    static Q: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    Q.get_or_init(|| qname_bytes(LYRA_TYPE))
}

pub fn micon_qname() -> &'static [u8] {
    static Q: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    Q.get_or_init(|| qname_bytes(MI_CONNECT_TYPE))
}

/// 单个 conv 的 KCP 会话 + 其输出 socket 选择。
struct SessionEntry {
    session: KcpSession,
    local_port: u16,
}

struct ServerState {
    /// (conv, peer_ip, peer_port) → 会话（手机重建物理连接会换 UDP 源端口）
    sessions: HashMap<(u32, IpAddr, u16), SessionEntry>,
    lyra_states: HashMap<(IpAddr, u16), PeerState>,
    packets_seen: u64,
    kcp_packets: u64,
    queries: u64,
    response_count: u64,
}

pub struct LyraMptServer {
    identity: Arc<SpeakerIdentity>,
    port: u16,
    kcp_ports: Vec<u16>,
    kcp_socks: HashMap<u16, Arc<UdpSocket>>,
    dns_rx: Arc<UdpSocket>,
    dns_tx: Arc<UdpSocket>,
    state: Arc<Mutex<ServerState>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl LyraMptServer {
    pub fn kcp_ports(&self) -> &[u16] {
        &self.kcp_ports
    }

    /// 绑定全部 socket 并启动 ticker/announce/recv 任务。
    pub async fn start(
        identity: Arc<SpeakerIdentity>,
        port: u16,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut control_ports = vec![LEGACY_KCP_PORT, identity.control_port];
        control_ports.retain(|p| *p != port);
        control_ports.sort();
        control_ports.dedup();
        let kcp_ports: Vec<u16> = {
            let mut v = vec![port];
            v.extend(control_ports);
            v
        };

        let mut kcp_socks: HashMap<u16, Arc<UdpSocket>> = HashMap::new();
        for kcp_port in &kcp_ports {
            let sock = udp_socket_reuse()?;
            let addr: std::net::SocketAddr =
                format!("{}:{}", identity.address, kcp_port).parse()?;
            sock.bind(&addr.into())?;
            sock.set_nonblocking(true)?;
            let tokio_sock = Arc::new(UdpSocket::from_std(sock.into())?);
            kcp_socks.insert(*kcp_port, tokio_sock.clone());
        }

        // 查询监听 + 组播成员 + REUSEPORT（与 avahi 共存）。
        //
        // P13 真机回归修复（2026-11-30）：此前绑 `0.0.0.0:5353`。Linux 的
        // SO_REUSEPORT 把每个入站 UDP 数据报只投递给**同组一个** socket——
        // 3 个实例的通配 rx + 发现浏览 socket + mDNS 事件监听共 7 个
        // 通配 5353 socket 竞争同一份数据报，结果是：
        //   ① 发现浏览 socket 几乎收不到应答 → `browse entry` 0 条 →
        //     WebUI「Airplay 目标 0 个 / 全部离线」、设备页空白；
        //   ② 每个 rx 都收到所有实例的查询，3 个实例互相应答对方的
        //     单播查询（同一查询被处理 3 次，应答流量 ×3）。
        // 改为绑**本实例虚拟 IP:5353**：单播到该 IP 的查询由内核按
        // 「绑定地址优先于通配」精确送达本实例；组播查询每个实例各自
        // 以自己的身份应答一次。通配 5353 从此只留给发现层。
        let virtual_ip: Ipv4Addr = identity.address.parse()?;
        let rx = udp_socket_reuse()?;
        #[cfg(unix)]
        rx.set_reuse_port(true)?;
        rx.bind(&format!("{}:5353", identity.address).parse::<std::net::SocketAddr>()?.into())?;
        rx.join_multicast_v4(&MDNS_GROUP, &virtual_ip)?;
        rx.set_nonblocking(true)?;
        let dns_rx = Arc::new(UdpSocket::from_std(rx.into())?);

        // 发送 socket：同样绑虚拟 IP:5353，保证响应源 IP == A 记录 IP
        let tx = udp_socket_reuse()?;
        #[cfg(unix)]
        tx.set_reuse_port(true)?;
        tx.set_multicast_if_v4(&virtual_ip)?;
        tx.bind(&format!("{}:5353", identity.address).parse::<std::net::SocketAddr>()?.into())?;
        tx.set_nonblocking(true)?;
        let dns_tx = Arc::new(UdpSocket::from_std(tx.into())?);

        let server = Self {
            identity,
            port,
            kcp_ports: kcp_ports.clone(),
            kcp_socks,
            dns_rx,
            dns_tx,
            state: Arc::new(Mutex::new(ServerState {
                sessions: HashMap::new(),
                lyra_states: HashMap::new(),
                packets_seen: 0,
                kcp_packets: 0,
                queries: 0,
                response_count: 0,
            })),
            tasks: Vec::new(),
        };
        info!(
            "Lyra MPT 服务器已启动: KCP 端口 {:?} (SRV→{}) + 5353 收/发分离 (源 IP {}) + KCP 10ms ticker",
            server.kcp_ports, server.port, server.identity.address
        );
        Ok(server)
    }

    /// 启动后台任务（ticker / announce / 接收循环）。
    pub fn spawn(&mut self) {
        // ticker
        let state = self.state.clone();
        let socks = self.kcp_socks.clone();
        self.tasks.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(10));
            interval.tick().await; // 首次立即返回
            loop {
                interval.tick().await;
                let dead: Vec<(u32, IpAddr, u16)> = Vec::new();
                let mut to_send: Vec<(SocketAddr, Arc<UdpSocket>, Vec<u8>)> = Vec::new();
                if let Ok(mut st) = state.lock() {
                    let keys: Vec<(u32, IpAddr, u16)> = st.sessions.keys().cloned().collect();
                    for key in keys {
                        if let Some(entry) = st.sessions.get_mut(&key) {
                            entry.session.tick();
                            for pkt in entry.session.drain_outbox() {
                                to_send.push((
                                    entry.session.peer,
                                    socks[&entry.local_port].clone(),
                                    pkt,
                                ));
                            }
                        }
                    }
                }
                for (peer, sock, pkt) in to_send {
                    let _ = sock.send_to(&pkt, peer).await;
                }
                // 异常会话清理（tick panic 场景在 Rust 中由锁保证，保留结构）
                if !dead.is_empty() {
                    if let Ok(mut st) = state.lock() {
                        for key in dead {
                            st.sessions.remove(&key);
                        }
                    }
                }
                let _ = epoch_ms(); // 保持时钟工具被引用
            }
        }));

        // announce
        let identity = self.identity.clone();
        let dns_tx = self.dns_tx.clone();
        let port = self.port;
        self.tasks.push(tokio::spawn(async move {
            let mut round: u64 = 0;
            loop {
                round += 1;
                for (service, qname) in [
                    (LYRA_TYPE, lyra_qname().to_vec()),
                    (MI_CONNECT_TYPE, micon_qname().to_vec()),
                ] {
                    let reply = build_mdns_response(&identity, service, &qname, port);
                    let _ = dns_tx.send_to(&reply, (MDNS_GROUP, 5353)).await;
                }
                // P13 DACP：随 lyra 的通告循环一起广播 _dacp._tcp（复用同一 5353
                // 发送 socket，避免多 socket 绑同端口时 SO_REUSEPORT 抢包），
                // 接收端面板按钮依赖此服务发现 DACP 主机。端口 = 控制端口 + 600。
                {
                    let dacp_id = crate::dacp::dacp_id(&identity);
                    let dacp_port = port.saturating_add(600);
                    let reply = crate::dacp::build_dacp_mdns(&identity, &dacp_id, dacp_port);
                    let _ = dns_tx.send_to(&reply, (MDNS_GROUP, 5353)).await;
                }
                if round % 30 == 1 {
                    info!("mDNS 组播通告 #{round} 已发送");
                }
                tokio::time::sleep(std::time::Duration::from_millis(
                    if round > 3 { 4000 } else { 180 },
                ))
                .await;
            }
        }));

        // 每个 KCP socket 的接收循环
        for (local_port, sock) in self.kcp_socks.clone() {
            let state = self.state.clone();
            let identity = self.identity.clone();
            let main_port = self.port;
            self.tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                loop {
                    match sock.recv_from(&mut buf).await {
                        Ok((n, peer)) => {
                            let responses = {
                                let mut st = match state.lock() {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };
                                st.packets_seen += 1;
                                if st.packets_seen % 10 == 1 {
                                    info!(
                                        "MPT socket 收到包 #{} ({}B from {}, 本地端口 {})",
                                        st.packets_seen, n, peer, local_port
                                    );
                                }
                                handle_datagram(
                                    &mut st,
                                    &identity,
                                    &buf[..n],
                                    peer,
                                    local_port,
                                    main_port,
                                    &sock,
                                )
                            };
                            for (peer, pkt) in responses {
                                let _ = sock.send_to(&pkt, peer).await;
                            }
                        }
                        Err(e) => {
                            warn!("KCP socket {local_port} recv error: {e}");
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    }
                }
            }));
        }

        // mDNS rx 循环
        let state = self.state.clone();
        let identity = self.identity.clone();
        let dns_rx = self.dns_rx.clone();
        let dns_tx = self.dns_tx.clone();
        let port = self.port;
        self.tasks.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            loop {
                match dns_rx.recv_from(&mut buf).await {
                    Ok((n, peer)) => {
                        let replies = {
                            let mut st = match state.lock() {
                                Ok(s) => s,
                                Err(_) => return,
                            };
                            handle_dns_query(&mut st, &identity, &buf[..n], peer, port, &dns_tx)
                        };
                        for (peer, reply) in replies {
                            let _ = dns_tx.send_to(&reply, peer).await;
                        }
                    }
                    Err(e) => {
                        warn!("mDNS rx recv error: {e}");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }));
    }

    pub async fn stop(&mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }
}

/// 单个 datagram 的分发（持锁调用）；返回需要立即发出的 (addr, packet) 列表。
fn handle_datagram(
    st: &mut ServerState,
    identity: &SpeakerIdentity,
    data: &[u8],
    addr: SocketAddr,
    local_port: u16,
    main_port: u16,
    sock: &Arc<UdpSocket>,
) -> Vec<(SocketAddr, Vec<u8>)> {
    let mut out: Vec<(SocketAddr, Vec<u8>)> = Vec::new();
    if data.len() < 12 {
        return out;
    }
    let _ = sock; // Python 侧按 inbound socket 选 transport；Rust 侧 recv socket 即发送 socket
    // KCP/MPT: magic 0x12345678 (LE: 78 56 34 12)
    if data.len() >= 24 && data[..4] == MPT_MAGIC.to_le_bytes() {
        st.kcp_packets += 1;
        let conv = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let key = (conv, addr.ip(), addr.port());
        let is_new = !st.sessions.contains_key(&key);
        if is_new {
            let outbox: KcpOutbox = Arc::new(Mutex::new(Default::default()));
            st.sessions
                .insert(key, SessionEntry { session: KcpSession::new(conv, addr, outbox), local_port });
            // 手机每次重建物理连接都换 UDP 源端口，lyra 握手状态必须重来
            st.lyra_states.insert((addr.ip(), addr.port()), PeerState::new());
            if st.sessions.len() > 32 {
                // 淘汰最旧的半数，避免长期运行无限增长
                let mut by_activity: Vec<_> = st
                    .sessions
                    .iter()
                    .map(|(k, v)| (k.clone(), v.session.last_activity))
                    .collect();
                by_activity.sort_by_key(|(_, t)| *t);
                let keep_from = by_activity.len() / 2;
                let evict: Vec<_> = by_activity[..keep_from].iter().map(|(k, _)| k.clone()).collect();
                for k in evict {
                    st.sessions.remove(&k);
                }
            }
            info!("新 MPT 会话: conv=0x{conv:x} 来自 {}:{}", addr.ip(), addr.port());
        }
        // 1) ikcp_input + 取出完整应用帧
        let frames = {
            let entry = st.sessions.get_mut(&key).expect("just inserted");
            entry.session.input(data);
            entry.session.poll()
        };
        // 2) 帧路由（需要 lyra_states，须在会话借用结束后）
        let mut responses: Vec<Vec<u8>> = Vec::new();
        for frame in frames {
            payload_log!(
                "MPT 应用帧 {}B from {}: {}",
                frame.len(),
                addr.ip(),
                hex_preview(&frame, 512)
            );
            let resp = if local_port == identity.control_port {
                control_frame_handler(frame, &addr, identity, st)
            } else {
                default_app_frame_handler(frame, &addr, identity, st)
            };
            for chunk in resp {
                info!("MPT 响应帧 {}B 已入 KCP 发送队列（由 ticker flush）", chunk.len());
                responses.push(chunk);
            }
        }
        // 3) 入队响应 + 立即 flush（对齐 Python outbound handler 的即时发送）
        if let Some(entry) = st.sessions.get_mut(&key) {
            for chunk in &responses {
                entry.session.send(chunk);
            }
            for pkt in entry.session.drain_outbox() {
                if pkt.len() > 24 {
                    entry.session.outbound_pushes += 1;
                }
                out.push((entry.session.peer, pkt));
            }
        }
        let _ = main_port;
        return out;
    }

    // DNS 查询（QR 位未置）
    if data.len() >= 4 {
        let flags = u16::from_be_bytes([data[2], data[3]]);
        if flags & 0x8000 == 0 {
            out.extend(handle_dns_query(st, identity, data, addr, main_port, sock));
        }
    }
    out
}

type KcpOutbox = Arc<Mutex<std::collections::VecDeque<Vec<u8>>>>;

/// 统一交给 lyra.protocol 分发：物理 / 逻辑 / 加密通道帧。
fn default_app_frame_handler(
    frame: Vec<u8>,
    peer: &SocketAddr,
    identity: &SpeakerIdentity,
    st: &mut ServerState,
) -> Vec<Vec<u8>> {
    let state = st.lyra_states.entry((peer.ip(), peer.port())).or_insert_with(PeerState::new);
    match handle_payload(&frame, state, identity) {
        Ok(Some(chunks)) => {
            let mut out = Vec::new();
            for chunk in chunks {
                st.response_count += 1;
                payload_log!(
                    "lyra 响应 #{} {}B to {}: {}",
                    st.response_count,
                    chunk.len(),
                    peer,
                    hex_preview(&chunk, 64)
                );
                out.push(chunk);
            }
            out
        }
        Ok(None) => Vec::new(),
        Err(exc) => {
            warn!("lyra 帧处理失败 {}B from {}: {exc}", frame.len(), peer);
            Vec::new()
        }
    }
}

/// 控制通道 KCP 帧处理：`0101ffff` 握手回显（长度不限，手机 30B / 平板 54B）+ kind 0x81 加密认证响应。
fn control_frame_handler(
    frame: Vec<u8>,
    peer: &SocketAddr,
    identity: &SpeakerIdentity,
    st: &mut ServerState,
) -> Vec<Vec<u8>> {
    // P13 真机教训（2026-11-29，HyperOS3 平板）：握手长度不能写死 30B——
    // Mi 10 Pro（MIUI）发 30B，Xiaomi Pad 6 Pro（HyperOS3 / OS3.0.7.0）发
    // 54B（`0101ffff 0000002e 0000010000000000 0000240003...`，多带 negotiate
    // 参数段）。两者 4B 头相同、语义一致，都只需原样回显；写死 30B 会让平板
    // 的握手被静默丢弃 → 控制通道不建立 → picker 永远列不出设备。
    if frame.len() >= 8 && frame[..4] == *b"\x01\x01\xff\xff" {
        info!("控制通道握手 {}B，回显", frame.len());
        return vec![frame];
    }
    if frame[0] == 0x81 && frame.len() > 36 {
        let body = &frame[4..];
        // body 已去掉 4B 帧头：nonce=body[..12]，密文=body[12..len-16]，tag=末 16B。
        // 切勿再 +4（曾误写 body[4+12..] 导致密文少 4B、GCM 必失败 → 手机 15024/16033 断开）。
        let (nonce, ciphertext) = (&body[..12], &body[12..body.len() - 16]);
        let tag = &frame[frame.len() - 16..];
        let ct_tag = [ciphertext, tag].concat();
        // 多条物理连接各自 negotiate 交付不同 control_key，HashMap 迭代序随机，
        // 不能只取一个（曾 .last() 取错密钥致解密失败）。逐个试到 GCM 通过为止。
        let candidate_keys: Vec<Vec<u8>> = st
            .lyra_states
            .values()
            .filter_map(|s| s.control_key.clone())
            .collect();
        if candidate_keys.is_empty() {
            warn!("控制通道 0x81 帧到达但无控制密钥（{}B）", frame.len());
            return Vec::new();
        }
        let mut found: Option<(Vec<u8>, Vec<u8>)> = None;
        for key in &candidate_keys {
            let cipher = Aes256Gcm::new_from_slice(key).expect("32B key");
            if let Ok(p) = cipher.decrypt(Nonce::from_slice(nonce), ct_tag.as_slice()) {
                found = Some((p, key.clone()));
                break;
            }
        }
        let Some((plain, ctrl_key)) = found else {
            warn!("控制通道 0x81 帧解密失败（试过 {} 个密钥）", candidate_keys.len());
            return Vec::new();
        };
        // S1-13：解密明文/认证 JSON 只在 MIAIR_DEBUG_PAYLOAD=1 时完整输出；
        // 默认只给 debug! 摘要（长度），避免敏感载荷进日志。
        payload_log!(
            "控制通道 0x81 解密 {}B ctrl_key={} 前缀={}",
            plain.len(),
            key_preview(&ctrl_key),
            hex_preview(&plain, 16)
        );
        payload_log!(
            "控制通道认证请求 JSON: {}",
            String::from_utf8_lossy(&plain[26.min(plain.len())..])
        );
        let mode = probe_int("ctrl_mode", 2);
        let Some(response_plain) = build_control_auth_response(&plain, &identity.address, mode)
        else {
            return Vec::new();
        };
        payload_log!(
            "控制通道认证响应 mode={mode} {}B: {}",
            response_plain.len(),
            hex_preview(&response_plain, 80)
        );
        let mut out_nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut out_nonce);
        let out_cipher = Aes256Gcm::new_from_slice(&ctrl_key).expect("32B key");
        let encrypted = out_cipher
            .encrypt(Nonce::from_slice(&out_nonce), response_plain.as_slice())
            .expect("gcm encrypt");
        let total = 4 + out_nonce.len() + encrypted.len();
        let mut out = vec![0x81u8, 0x04];
        out.extend_from_slice(&(total as u16).to_be_bytes());
        out.extend_from_slice(&out_nonce);
        out.extend_from_slice(&encrypted);
        return vec![out];
    }
    Vec::new()
}

fn parse_control_frame_len_guard(frame: &[u8]) {}

fn _unused_parse_helper() {
    // parse_control_frame 在 protocol.rs 中导出；此处占位防止 unused 导入告警
    let _ = parse_control_frame(b"");
    let _ = pb_var(1, 1);
    let _ = pb_bytes(2, b"");
}

/// mDNS 查询处理：包含目标 QNAME 时按服务分别单播响应。
fn handle_dns_query(
    st: &mut ServerState,
    identity: &SpeakerIdentity,
    data: &[u8],
    peer: SocketAddr,
    port: u16,
    _dns_tx: &Arc<UdpSocket>,
) -> Vec<(SocketAddr, Vec<u8>)> {
    let is_lyra = contains_qname(data, lyra_qname());
    let is_micon = contains_qname(data, micon_qname());
    let is_dacp = data.windows(5).any(|w| w == b"_dacp")
        || String::from_utf8_lossy(data).contains("_dacp");
    if !is_lyra && !is_micon && !is_dacp {
        return Vec::new();
    }
    st.queries += 1;
    let mut replies = Vec::new();
    if is_lyra {
        replies.push(build_mdns_response(identity, LYRA_TYPE, lyra_qname(), port));
    }
    if is_micon {
        replies.push(build_mdns_response(identity, MI_CONNECT_TYPE, micon_qname(), port));
    }
    if is_dacp {
        let dacp_id = crate::dacp::dacp_id(identity);
        let dacp_port = port.saturating_add(600);
        replies.push(crate::dacp::build_dacp_mdns(identity, &dacp_id, dacp_port));
    }
    info!(
        "mDNS 单播响应已发至 {} (lyra={is_lyra} micon={is_micon} dacp={is_dacp}, src={}:5353)",
        peer, identity.address
    );
    replies.into_iter().map(|r| (peer, r)).collect()
}

fn contains_qname(data: &[u8], qname: &[u8]) -> bool {
    // QNAME 以长度前缀编码出现在报文中
    if find_subslice(data, qname).is_some() {
        return true;
    }
    // 某些查询会压缩/截断；退化为文本包含检查（label 文本形式）
    let text = String::from_utf8_lossy(data);
    let labels = std::str::from_utf8(&qname[..qname.len() - 1]).unwrap_or("");
    text.contains(labels.replace('\0', "").trim_start_matches(|c: char| c.is_ascii_digit()))
        || text.contains("_lyra-mdns") && qname.starts_with(b"\x0b_lyra-mdns")
        || text.contains("_mi-connect") && qname.starts_with(b"\x0c_mi-connect")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn hex_preview(data: &[u8], max: usize) -> String {
    data.iter().take(max).map(|b| format!("{b:02x}")).collect()
}

/// S1-13：仅在 `MIAIR_DEBUG_PAYLOAD=1` 时允许把解密明文/原始帧整段打进日志。
/// 默认关闭，防止明文载荷（含 authKey 等敏感字段）泄漏到日志文件。
pub fn debug_payload_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MIAIR_DEBUG_PAYLOAD")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}

/// 密钥类内容的安全日志预览：只给长度 + 前 4 字节 hex，绝不整段输出。
fn key_preview(key: &[u8]) -> String {
    format!("{}B[{}…]", key.len(), hex_preview(key, 4))
}

/// 标准 mDNS 应答: PTR(answer) + SRV/TXT/A(additional)，cache-flush。
fn build_mdns_response(
    identity: &SpeakerIdentity,
    service: &str,
    service_qname: &[u8],
    srv_port: u16,
) -> Vec<u8> {
    let ttl = 120u32;
    let instance = identity.instance_name();
    let txt_entries = if service == LYRA_TYPE {
        identity.lyra_txt()
    } else {
        identity.mi_connect_txt()
    };
    let mut host_labels: Vec<u8> = Vec::new();
    for label in [identity.device_id(), "local".to_string()] {
        host_labels.push(label.len() as u8);
        host_labels.extend_from_slice(label.as_bytes());
    }
    host_labels.push(0);

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes()); // txid
    out.extend_from_slice(&0x8400u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // QD
    out.extend_from_slice(&1u16.to_be_bytes()); // AN
    out.extend_from_slice(&0u16.to_be_bytes()); // NS
    out.extend_from_slice(&3u16.to_be_bytes()); // AR

    // PTR（service -> 完整实例名）
    let service_off = out.len();
    out.extend_from_slice(service_qname);
    let mut instance_wire: Vec<u8> = vec![instance.len() as u8];
    instance_wire.extend_from_slice(instance.as_bytes());
    instance_wire.extend_from_slice(service_qname);
    out.extend_from_slice(&12u16.to_be_bytes()); // PTR type
    out.extend_from_slice(&1u16.to_be_bytes()); // class IN
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(instance_wire.len() as u16).to_be_bytes());
    let instance_off = out.len();
    out.extend_from_slice(&instance_wire);

    // SRV（cache-flush），target = device_id.local
    out.extend_from_slice(&(0xC000u16 | instance_off as u16).to_be_bytes());
    out.extend_from_slice(&33u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // rdata len 占位
    let srv_len_pos = out.len() - 2;
    let srv_rdata = out.len();
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&srv_port.to_be_bytes());
    let host_off = out.len();
    out.extend_from_slice(&host_labels);
    let srv_len = (out.len() - srv_rdata) as u16;
    out[srv_len_pos..srv_len_pos + 2].copy_from_slice(&srv_len.to_be_bytes());

    // TXT
    out.extend_from_slice(&(0xC000u16 | instance_off as u16).to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    let txt_len_pos = out.len() - 2;
    let txt_rdata = out.len();
    for entry in txt_entries {
        out.push(entry.len() as u8);
        out.extend_from_slice(&entry);
    }
    let txt_len = (out.len() - txt_rdata) as u16;
    out[txt_len_pos..txt_len_pos + 2].copy_from_slice(&txt_len.to_be_bytes());

    // A
    out.extend_from_slice(&(0xC000u16 | host_off as u16).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    let ip: Ipv4Addr = identity.address.parse().expect("identity address is IPv4");
    out.extend_from_slice(&ip.octets());

    out
}

fn udp_socket_reuse() -> std::io::Result<S2Socket> {
    let sock = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = sock.set_reuse_port(true);
    Ok(sock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyra::protocol::{build_control_frame, CONTROL_CMD_AUTH};

    fn test_identity() -> SpeakerIdentity {
        SpeakerIdentity::new(
            vec![0x02, 0x1D, 0xA9, 0x50, 0x00, 0xFC],
            "MiAirPlay-Rust",
            "192.168.50.252",
        )
    }

    fn empty_state() -> ServerState {
        ServerState {
            sessions: HashMap::new(),
            lyra_states: HashMap::new(),
            packets_seen: 0,
            kcp_packets: 0,
            queries: 0,
            response_count: 0,
        }
    }

    /// 锁定 0x81 认证帧密文切片：body 已去 4B 帧头，密文=body[12..len-16]。
    /// 曾误写 body[4+12..] 使密文少 4B、GCM 必失败 → 手机 15024/16033 主动断开。
    #[test]
    fn control_auth_frame_decrypts_and_responds() {
        let key = [0x42u8; 32];
        let identity = test_identity();
        let mut st = empty_state();
        let peer: SocketAddr = "192.168.50.166:42277".parse().unwrap();
        let mut peer_state = PeerState::new();
        peer_state.control_key = Some(key.to_vec());
        st.lyra_states.insert((peer.ip(), peer.port()), peer_state);

        let json = br#"{"wlan0ip":"192.168.50.166","authKey":"0011223344556677","streamKey":"8899aabbccddeeff","streamIV":"0102030405060708"}"#;
        let plain = build_control_frame(CONTROL_CMD_AUTH, json, 0x0001_0000);
        let nonce = [0x11u8; 12];
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let encrypted = cipher.encrypt(Nonce::from_slice(&nonce), plain.as_slice()).unwrap();
        let total = 4 + 12 + encrypted.len();
        let mut frame = vec![0x81u8, 0x04];
        frame.extend_from_slice(&(total as u16).to_be_bytes());
        frame.extend_from_slice(&nonce);
        frame.extend_from_slice(&encrypted);

        let responses = control_frame_handler(frame, &peer, &identity, &mut st);
        assert_eq!(responses.len(), 1, "认证帧应解密成功并回响应（密文切片偏移回归）");

        let resp = &responses[0];
        assert_eq!(resp[0], 0x81);
        let rbody = &resp[4..];
        let rnonce = &rbody[..12];
        let rct = &rbody[12..rbody.len() - 16];
        let rtag = &rbody[rbody.len() - 16..];
        let rcipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let rplain = rcipher
            .decrypt(Nonce::from_slice(rnonce), [rct, rtag].concat().as_slice())
            .unwrap();
        let rjson = String::from_utf8_lossy(&rplain[26..]);
        assert!(rjson.contains("192.168.50.252"), "响应 wlan0ip 应换成本机 IP: {rjson}");
    }

    #[test]
    fn control_handshake_30b_echoed() {
        let identity = test_identity();
        let mut st = empty_state();
        let peer: SocketAddr = "192.168.50.166:42277".parse().unwrap();
        let mut frame = vec![0x01, 0x01, 0xff, 0xff];
        frame.resize(30, 0);
        let responses = control_frame_handler(frame.clone(), &peer, &identity, &mut st);
        assert_eq!(responses, vec![frame]);
    }

    /// HyperOS3 平板（Xiaomi Pad 6 Pro, OS3.0.7.0）的握手是 54B 变体
    ///（`0101ffff 0000002e ...`，比手机的 30B 多带 negotiate 参数段）。
    /// 长度写死 30B 时平板握手被静默丢弃 → picker 永远列不出设备（真机复现）。
    #[test]
    fn control_handshake_54b_tablet_variant_echoed() {
        let identity = test_identity();
        let mut st = empty_state();
        let peer: SocketAddr = "192.168.50.25:54179".parse().unwrap();
        let frame: Vec<u8> = "0101ffff0000002e0000010000000000002400030000000000040000011200030001000000040000000100030002000000040000ff00"
            .chars()
            .collect::<Vec<_>>()
            .chunks(2)
            .map(|p| u8::from_str_radix(p.iter().collect::<String>().as_str(), 16).unwrap())
            .collect();
        assert_eq!(frame.len(), 54);
        let responses = control_frame_handler(frame.clone(), &peer, &identity, &mut st);
        assert_eq!(responses, vec![frame], "54B 平板握手必须原样回显");
    }

    /// 多条物理连接各交付不同 control_key 时，必须逐个试密钥而非取 HashMap 随机一个。
    /// 曾 .last() 取错密钥 → 部分认证帧解密失败 → 手机断开移除设备。
    #[test]
    fn control_auth_finds_key_among_multiple_states() {
        let identity = test_identity();
        let mut st = empty_state();
        let correct_key = [0x77u8; 32];
        // 插入多个带不同 control_key 的物理连接状态（HashMap 迭代序随机）
        for (i, key) in [[0x11u8; 32], correct_key, [0x33u8; 32]].iter().enumerate() {
            let peer: SocketAddr = format!("192.168.50.166:{}", 40000 + i).parse().unwrap();
            let mut ps = PeerState::new();
            ps.control_key = Some(key.to_vec());
            st.lyra_states.insert((peer.ip(), peer.port()), ps);
        }
        let peer: SocketAddr = "192.168.50.166:50000".parse().unwrap();
        let json = br#"{"wlan0ip":"192.168.50.166","authKey":"0011223344556677","streamKey":"8899aabbccddeeff","streamIV":"0102030405060708"}"#;
        let plain = build_control_frame(CONTROL_CMD_AUTH, json, 0x0001_0000);
        let nonce = [0x22u8; 12];
        let cipher = Aes256Gcm::new_from_slice(&correct_key).unwrap();
        let encrypted = cipher.encrypt(Nonce::from_slice(&nonce), plain.as_slice()).unwrap();
        let total = 4 + 12 + encrypted.len();
        let mut frame = vec![0x81u8, 0x04];
        frame.extend_from_slice(&(total as u16).to_be_bytes());
        frame.extend_from_slice(&nonce);
        frame.extend_from_slice(&encrypted);

        let responses = control_frame_handler(frame, &peer, &identity, &mut st);
        assert_eq!(responses.len(), 1, "应在多个候选密钥中找到正确密钥并回响应");
    }
}
