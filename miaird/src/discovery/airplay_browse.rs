//! 常驻发现服务：周期性浏览局域网全部 AirPlay/RAOP 音箱并维护在线状态。
//!
//! - `spawn(interval)`：后台循环浏览；每轮结束通知桥接调度器（`notify`）。
//! - `snapshot()`：当前发现列表（含 offline 标记，供 WebUI 展示与自动桥接）。
//! - `refresh_once()`：立即刷一轮（「重新发现设备」/映射保存后调用）。
//!
//! 可达性探测：对每台音箱的广播 IP:端口做一次 1s TCP 连接。部分接收器
//! （实测 AirPlay.exe）A 记录广播的是另一个网段的 IP，探测失败 → offline，
//! 不自动桥接，由用户手动映射到真实地址。

use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;

use crate::discovery::airplay_names::browse_all;

#[derive(Clone, Debug, serde::Serialize)]
pub struct SeenSpeaker {
    pub name: String,
    /// 设备身份键（发现层给出：实例名@IP）
    pub instance_key: String,
    pub ip: String,
    pub port: u16,
    /// 协议版本识别：`ap2` | `classic`（兼容字段）
    pub mode: &'static str,
    /// 展示用协议提示：aircast / airplay1 / airplay2 / airplay2+raop
    pub hint: &'static str,
    /// 原生米联（MiPlay）设备：手机面板已有原生入口，不桥接（见 browse_native_miplay）
    pub native: bool,
    /// 探测广播 IP:端口可达
    pub online: bool,
    /// 最近一次出现在浏览结果里的时间（epoch 秒）
    pub last_seen: u64,
}

/// 存活探测：TCP connect 成功即判定服务在线，**不发送任何应用层请求**。
///
/// 规范化说明（2026-11-17）：此前探测会向接收端发 OPTIONS/GET 请求，而
/// airplay2onwin 对无会话请求会抛未处理异常且连接不关闭，堆积后拒绝一切
/// 新连接——接收端不该被接收器探测请求打扰。误判风险已由上游消除：
/// fake-ip（198.18/15）与跨网段伪造记录在发现层被过滤，能进探测列表的
/// 都是 mDNS 真实广播的同网段设备，端口 accept 即代表服务存活。
pub async fn rtsp_alive(ip: String, port: u16) -> bool {
    if ip.is_empty() {
        return false;
    }
    tokio::time::timeout(Duration::from_secs(2), async move {
        tokio::net::TcpStream::connect((ip.as_str(), port))
            .await
            .is_ok()
    })
    .await
    .unwrap_or(false)
}

/// 批量探测映射目标（并发，2s 超时），返回 target -> alive。
pub async fn probe_targets(targets: Vec<(String, u16)>) -> std::collections::HashMap<String, bool> {
    let jobs = targets.into_iter().map(|(ip, port)| async move {
        let key = format!("{ip}:{port}");
        let alive = rtsp_alive(ip, port).await;
        (key, alive)
    });
    futures_util::future::join_all(jobs).await.into_iter().collect()
}

static DISCOVERIES: OnceLock<RwLock<Vec<SeenSpeaker>>> = OnceLock::new();

/// 连续缺席计数（key → 轮数）。mDNS 单轮漏采很常见（接收端宣告间隔、
/// 丢包），单轮未见就摘除会让手机面板设备闪断；连续两轮未见才真正移除。
/// 与「扫描不到就不保留」并不冲突：最多多保留一个发现周期（≤60s）。
static MISSES: OnceLock<std::sync::Mutex<std::collections::HashMap<String, u8>>> =
    OnceLock::new();

fn misses() -> &'static std::sync::Mutex<std::collections::HashMap<String, u8>> {
    MISSES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}
static NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();

fn discoveries() -> &'static RwLock<Vec<SeenSpeaker>> {
    DISCOVERIES.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn notify() -> Arc<Notify> {
    NOTIFY.get_or_init(|| Arc::new(Notify::new())).clone()
}

/// 当前发现快照（offline 的也返回，映射不删）。
pub fn snapshot() -> Vec<SeenSpeaker> {
    discoveries()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// 立即刷一轮：浏览 + 探测 + 合并（保留 last_seen，连续缺席 3 轮标记 offline）。
pub async fn refresh_once() -> usize {
    let mut fresh = match browse_all(Duration::from_secs(3)).await {
        Ok(list) => list,
        Err(e) => {
            log::debug!("mDNS 全量浏览失败: {e}");
            return snapshot().len();
        }
    };
    // 虚拟 IP 池地址上的 AirPlay 服务 100% 是本机 avahi 对别名的反射
    // （真实音箱不可能用我们造的 .250-.254），从发现结果剔除。
    let (base, count) = crate::devices::pool();
    let pool = crate::devices::pool_addrs(&base, count);
    fresh.retain(|d| !d.ip.is_empty() && !pool.contains(&d.ip));
    // 逐台探测：多候选 IP 时按顺序试到第一个可达的（多网卡接收端会广播
    // 多个 A 记录，只有其中一个对服务器可达）。探测只做 TCP connect，
    // 不向接收端发任何应用层请求（避免打扰 airplay2onwin 等实现）。
    let mut probes: Vec<(crate::discovery::airplay_names::DiscoveredSpeaker, bool)> = Vec::new();
    for d in fresh {
        let mut candidates = d.candidate_ips.clone();
        if candidates.is_empty() && !d.ip.is_empty() {
            candidates.push(d.ip.clone());
        }
        let mut chosen: Option<String> = None;
        for ip in &candidates {
            if rtsp_alive(ip.clone(), d.port).await {
                chosen = Some(ip.clone());
                break;
            }
        }
        match chosen {
            Some(ip) => {
                let mut alive = d;
                alive.instance_key = format!("{}@{}", alive.name, ip);
                alive.ip = ip;
                probes.push((alive, true));
            }
            None => probes.push((d, false)),
        }
    }

    let native_ips = crate::discovery::airplay_names::browse_native_miplay(Duration::from_secs(2)).await;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut next: Vec<SeenSpeaker> = probes
        .into_iter()
        .filter(|(_, online)| *online)
        .map(|(d, _)| {
            let native = native_ips.iter().any(|ip| ip == &d.ip);
            SeenSpeaker {
                name: d.name,
                instance_key: d.instance_key,
                ip: d.ip,
                port: d.port,
                mode: d.mode,
                hint: d.caps.protocol_hint(),
                native,
                online: true,
                last_seen: now,
            }
        })
        .collect();

    // 宽限：本轮未出现的设备连续多轮缺席才移除（发现抖动不应导致虚拟音箱
    // 下线/上线闪断——手机侧会把消失的设备从 MiPlay 列表里移除，重建后发现
    // 很难恢复）。45 轮 × 8s ≈ 6 分钟；真机彻底关机后最多 6 分钟从列表消失。
    const MISS_GRACE_ROUNDS: u32 = 45;
    let present: Vec<String> = next.iter().map(|d| d.instance_key.clone()).collect();
    if let Ok(mut miss_guard) = misses().lock() {
        if let Ok(prev) = discoveries().read() {
            for old in prev.iter() {
                if present.contains(&old.instance_key) {
                    miss_guard.remove(&old.instance_key);
                    continue;
                }
                let count = miss_guard.entry(old.instance_key.clone()).or_insert(0);
                *count += 1;
                if *count < MISS_GRACE_ROUNDS {
                    let mut carried = old.clone();
                    carried.last_seen = now;
                    next.push(carried);
                }
            }
        }
        miss_guard.retain(|key, _| present.contains(key) || next.iter().any(|d| &d.instance_key == key));
    }
    next.sort_by(|a, b| a.instance_key.cmp(&b.instance_key));
    let count = next.len();
    if let Ok(mut guard) = discoveries().write() {
        *guard = next;
    }
    notify().notify_waiters();
    count
}

/// 后台发现循环：定时全量刷新 + mDNS 事件触发即时刷新。
pub fn spawn(interval_secs: u64) {
    // 常驻组播监听：AirPlay 设备上线（ANNOUNCE）与下线（goodbye TTL=0）都会
    // 发 _airplay/_raop 组播——收到即触发一轮刷新，把发现/下线延迟从
    // 「最坏一个周期」压到秒级。REUSEPORT 与 lyra/浏览 socket 共存。
    tokio::spawn(async move {
        loop {
            if let Err(e) = listen_mdns_events().await {
                log::debug!("mDNS 事件监听暂不可用（{e}），退化为纯定时刷新");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    });
    tokio::spawn(async move {
        loop {
            refresh_once().await;
            let notify = notify();
            tokio::select! {
                _ = notify.notified() => {},
                _ = tokio::time::sleep(Duration::from_secs(interval_secs.max(10))) => {},
            }
        }
    });
}

/// 常驻监听 5353 组播，收到 AirPlay/RAOP 记录即触发刷新（3s 冷却防抖）。
async fn listen_mdns_events() -> Result<(), String> {
    use socket2::{Domain, Protocol, Socket as S2Socket, Type};
    let socket = S2Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| e.to_string())?;
    socket.set_reuse_address(true).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let _ = socket.set_reuse_port(true);
    socket
        .bind(&std::net::SocketAddr::from((Ipv4Addr::UNSPECIFIED, 5353)).into())
        .map_err(|e| format!("绑定 5353 失败: {e}"))?;
    let _ = socket.join_multicast_v4(&crate::discovery::airplay_names::mdns_group(), &Ipv4Addr::UNSPECIFIED);
    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
    let socket = tokio::net::UdpSocket::from_std(socket.into()).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 4096];
    let mut last_notify = tokio::time::Instant::now() - Duration::from_secs(10);
    loop {
        let n = socket.recv(&mut buf).await.map_err(|e| e.to_string())?;
        let has_ap = twoway_contains(&buf[..n], b"_airplay") || twoway_contains(&buf[..n], b"_raop");
        if has_ap && last_notify.elapsed() > Duration::from_secs(3) {
            last_notify = tokio::time::Instant::now();
            notify().notify_waiters();
        }
    }
}

fn twoway_contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}
