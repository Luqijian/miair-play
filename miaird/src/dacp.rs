//! DACP 远程控制服务端（Digital Audio Control Protocol）。
//!
//! # 为什么需要它（P13 真机 2026-11-29）
//!
//! 接收端（Shairport4w 等实现完整 DACP 的客户端）的 Play/Pause/Next/Prev 按钮
//! 并不直接操作播放，而是向「DACP 主机」发 HTTP 请求
//! `GET /ctrl-int/1/<cmd>`（见 Shairport4w `src/MainDlg.cpp:369-430`
//! `CMainDlg::SendDacpCommand`）。真实 iPhone 会：
//!   1. 每条 RAOP 请求带 `DACP-ID: <8 位 hex>` + `Active-Remote: <token>` 头；
//!   2. 通过 mDNS 广播 `_dacp._tcp` 服务，实例名 `iTunes_Ctrl_<DACP-ID>`；
//!   3. 在该服务端口上提供 HTTP 端点处理控制命令。
//!
//! 接收端把 RAOP 头里的 `DACP-ID` 与 mDNS 服务名末尾的 hex 都经
//! `ToDacpID()`（`src/shared/utils.cpp:1112`，从字符串尾倒着解析 hex 直到非
//! hex 字符）归一化后比对，一致才点亮控制按钮，否则点击无处可发。
//!
//! miaird 作为 MiPlay sink + AirPlay source，此前只透传 `DACP-ID` 头、没有
//! DACP 服务端，导致接收端面板按钮全部无效。本模块补上这一环。
//!
//! # 指令映射（诚实边界）
//!
//! DACP 的 `play/pause/playpause/playresume` 语义是「让播放器暂停/继续」。
//! miaird 是真接收端（audio sink），能诚实控制的是**本地输出通道**
//! （`miplay::group::control_all` → `OutputCtl::pause/resume`，停送帧 + 静音
//! 保活）。`nextitem/previtem/beginff/beginrew` 需要「反向控制源设备切歌」，
//! MiPlay sink 没有该通道，返回 OK 但记录日志说明这是已知能力边界，绝不伪造。

use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use tokio::net::TcpListener;

use crate::identity::SpeakerIdentity;
use crate::miplay::group;

/// `_dacp._tcp` 服务类型。
pub const DACP_TYPE: &str = "_dacp._tcp.local.";
const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

/// 从虚拟设备身份派生稳定的 8 位十六进制 DACP-ID。
///
/// 必须跨进程稳定（接收端面板按 DACP-ID 记忆遥控绑定），取 device_id 的
/// 哈希前 8 位即可；真实 iPhone 用随机 8 位 hex，这里只要稳定且唯一（同网
/// 多实例按 MAC 派生天然不同）。
pub fn dacp_id(identity: &SpeakerIdentity) -> String {
    let did = identity.device_id();
    // 简单稳定的 FNV-1a，避免引入额外依赖；同 device_id 恒同值。
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in did.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:08X}", (hash >> 32) as u32) // 8 位大写 hex，与 iTunes 惯例一致
}

/// DACP 服务实例：axum HTTP 服务 + mDNS `_dacp._tcp` 组播通告。
pub struct DacpServer {
    identity: Arc<SpeakerIdentity>,
    port: u16,
    dacp_id: String,
    task: Option<tokio::task::JoinHandle<()>>,
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl DacpServer {
    /// 绑定 `<虚拟IP>:<port>`（HTTP 控制端点）。
    ///
    /// **必须绑各自虚拟 IP，不能绑 0.0.0.0**：MIAIR_INSTANCES 里所有实例共用
    /// 同一个 `config.port`（MiPlay TCP 靠「不同虚拟 IP、同端口」共存），若 DACP
    /// 绑通配 0.0.0.0 会第二个实例起不来（`Address already in use`，真机日志
    /// 2026-11-29 已复现）。绑 IP 后与 MiPlay TCP 完全同构。
    pub async fn start(
        identity: Arc<SpeakerIdentity>,
        port: u16,
    ) -> Result<Self, String> {
        let bind_ip: std::net::IpAddr = identity
            .address
            .parse()
            .map_err(|e| format!("DACP 绑定地址非法 {}: {e}", identity.address))?;
        let listener = TcpListener::bind((bind_ip, port))
            .await
            .map_err(|e| format!("DACP 监听 {}:{port} 失败: {e}", identity.address))?;
        let dacp_id = dacp_id(&identity);
        let router = Router::new()
            .route("/ctrl-int/1/*cmd", get(handle_control))
            .route("/ctrl-int/1/", get(handle_control_root))
            // 有些实现请求根路径探测存活
            .route("/", get(|| async { (StatusCode::OK, "DACP") }));
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let serve = axum::serve(listener, router);
            tokio::select! {
                r = serve => {
                    if let Err(e) = r { log::warn!("DACP HTTP 服务结束: {e}"); }
                }
                _ = stop_rx => {
                    log::info!("DACP HTTP 服务收到停止信号");
                }
            }
        });
        log::info!(
            "DACP 控制服务已启动: {}:{port}（id={dacp_id}, _dacp._tcp 实例 iTunes_Ctrl_{dacp_id}）",
            identity.address
        );
        Ok(Self {
            identity,
            port,
            dacp_id,
            task: Some(task),
            stop_tx: Some(stop_tx),
        })
    }

    pub fn dacp_id(&self) -> &str {
        &self.dacp_id
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.task.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), t).await;
        }
    }
}

/// `/ctrl-int/1/<cmd>` 处理：把 DACP 命令映射为本地输出控制。
async fn handle_control(
    axum::extract::Path(cmd): axum::extract::Path<String>,
) -> impl IntoResponse {
    dispatch(&cmd);
    (StatusCode::OK, "HTTP/1.1 200 OK\r\n\r\n")
}

async fn handle_control_root() -> impl IntoResponse {
    (StatusCode::OK, "HTTP/1.1 200 OK\r\n\r\n")
}

/// 命令分发（独立函数便于单测）。
pub fn dispatch(cmd: &str) {
    // DACP 命令可能带查询串（如 `playpause?position=...`），取第一段。
    let cmd = cmd.split('?').next().unwrap_or(cmd);
    match cmd {
        "play" | "playresume" | "resume" => {
            let n = group::control_all(false);
            log::info!("DACP {cmd} → 恢复本地输出（{n} 个成员）");
        }
        "pause" | "playpause" => {
            // playpause：若当前有任一成员在播则暂停，否则恢复。简化：按暂停处理
            // （真机按钮多为「暂停」语义；Avahi 发现后按 toggle 逻辑可再增强）。
            let n = group::control_all(true);
            log::info!("DACP {cmd} → 暂停本地输出（{n} 个成员）");
        }
        "stop" => {
            let n = group::control_all(true);
            log::info!("DACP stop → 暂停本地输出（{n} 个成员）");
        }
        "nextitem" | "previtem" | "beginff" | "beginrew" | "advanceShuffleToggle" => {
            // MiPlay sink 无「反向控制源切歌」通道：诚实记录，不伪造成功。
            log::info!(
                "DACP {cmd} → 忽略：MiPlay sink 无反向控制源设备切歌能力（已知能力边界）"
            );
        }
        other => {
            log::debug!("DACP 未知命令忽略: {other}");
        }
    }
}

/// 构造 `_dacp._tcp` 的 mDNS 应答：PTR + SRV + TXT + A（additional）。
///
/// 实例名 `iTunes_Ctrl_<dacp_id>`（`ToDacpID` 从尾部解析 hex，前缀 `_` 处中断，
/// 故取到的正是 dacp_id）。TXT 含 `txtvers=1`、`DvNm=<name>`、`Ver=65537`、
/// `DvTy=iTunes` 等 iTunes DACP 惯用键；接收端只需 PTR/SRV/A 定位主机端口。
pub fn build_dacp_mdns(identity: &SpeakerIdentity, dacp_id: &str, port: u16) -> Vec<u8> {
    let ttl = 120u32;
    let instance = format!("iTunes_Ctrl_{dacp_id}");
    let service_qname = qname_bytes(DACP_TYPE);
    let mut host_labels: Vec<u8> = Vec::new();
    for label in [identity.device_id(), "local".to_string()] {
        host_labels.push(label.len() as u8);
        host_labels.extend_from_slice(label.as_bytes());
    }
    host_labels.push(0);

    let txt_entries: Vec<Vec<u8>> = [
        "txtvers=1".to_string(),
        format!("DvNm={}", identity.display_name),
        "Ver=65537".to_string(),
        "DvTy=iTunes".to_string(),
        format!("DvID={}", dacp_id),
    ]
    .iter()
    .map(|s| s.as_bytes().to_vec())
    .collect();

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes()); // txid
    out.extend_from_slice(&0x8400u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // QD
    out.extend_from_slice(&1u16.to_be_bytes()); // AN
    out.extend_from_slice(&0u16.to_be_bytes()); // NS
    out.extend_from_slice(&3u16.to_be_bytes()); // AR

    // PTR（service -> 完整实例名）
    out.extend_from_slice(&service_qname);
    let mut instance_wire: Vec<u8> = vec![instance.len() as u8];
    instance_wire.extend_from_slice(instance.as_bytes());
    instance_wire.extend_from_slice(&service_qname);
    out.extend_from_slice(&12u16.to_be_bytes()); // PTR
    out.extend_from_slice(&1u16.to_be_bytes()); // IN
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(instance_wire.len() as u16).to_be_bytes());
    let instance_off = out.len();
    out.extend_from_slice(&instance_wire);

    // SRV（cache-flush），target = device_id.local
    out.extend_from_slice(&(0xC000u16 | instance_off as u16).to_be_bytes());
    out.extend_from_slice(&33u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    let srv_len_pos = out.len() - 2;
    let srv_rdata = out.len();
    out.extend_from_slice(&0u16.to_be_bytes()); // priority
    out.extend_from_slice(&0u16.to_be_bytes()); // weight
    out.extend_from_slice(&port.to_be_bytes());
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
    for entry in &txt_entries {
        out.push(entry.len() as u8);
        out.extend_from_slice(entry);
    }
    let txt_len = (out.len() - txt_rdata) as u16;
    out[txt_len_pos..txt_len_pos + 2].copy_from_slice(&txt_len.to_be_bytes());

    // A
    out.extend_from_slice(&(0xC000u16 | host_off as u16).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    let ip: Ipv4Addr = identity.address.parse().unwrap_or(Ipv4Addr::LOCALHOST);
    out.extend_from_slice(&ip.octets());

    out
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dacp_id_is_stable_and_8_hex() {
        let mut id = SpeakerIdentity::new(vec![0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF], "T", "10.0.0.1");
        id.id_hash = "abcd".into();
        let a = dacp_id(&id);
        let b = dacp_id(&id);
        assert_eq!(a, b);
        assert_eq!(a.len(), 8);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn dacp_mdns_contains_instance_and_service() {
        let id = SpeakerIdentity::new(vec![0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF], "书房音箱", "10.0.0.1");
        let packet = build_dacp_mdns(&id, "DEADBEEF", 5001);
        let text = String::from_utf8_lossy(&packet);
        assert!(text.contains("iTunes_Ctrl_DEADBEEF"));
        assert!(text.contains("_dacp"));
        assert!(text.contains("_tcp"));
        // SRV 里的端口大端两字节应出现在包中（5001 = 0x1389）
        assert!(packet.windows(2).any(|w| w == [0x13, 0x89]));
    }

    #[test]
    fn dispatch_routes_known_commands() {
        // 无注册 ctl 时 control_all 返回 0，仅验证不 panic。
        dispatch("playpause");
        dispatch("nextitem");
        dispatch("unknown-command");
        dispatch("playresume?position=1000");
    }
}
