//! P13：40 字节 UDP 校时服务（`docs/04-miplay-protocol.md` §6.4）。
//!
//! 手机（发送端）在 `OPTIONS` 里用 `wfd_timer_server_port: <IPv4大端整数>:<port>`
//! 通告音箱（接收端）的校时端口；随后以 40 字节 UDP 缓冲收发：
//!
//! - 布局（小端，Stopwatch 单调微秒）：`+16` = 发送时刻、`+24` = 接收时刻；
//! - 请求：发送端在 `+16` 写入本方发送时刻；
//! - 响应：接收端回包时把**本方发送时刻写 `+16`、本方接收时刻写 `+24`**，
//!   其余字节原样保留（发送端据此算出 RTT 与偏移）；
//! - 原生实现对**任意正长度** UDP 包都应答：不足 40B 零填充、超长截断到 40B；
//!   0 长度忽略；不校验源 IP；`sendto` 失败不终止服务。
//!
//! 注意：发送端**不得**用 UDP RTT 反调 TIME_OFFSET（协议 §6.4）；本服务只负责
//! 应答，偏移拟合归手机侧。这里额外把应答次数记进 `group`，用于验收观测。

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;

use crate::miplay::group;

/// 校时包固定长度。
pub const TIMER_PACKET_LEN: usize = 40;
/// 发送时刻字段偏移。
pub const SEND_TIME_OFFSET: usize = 16;
/// 接收时刻字段偏移。
pub const RECEIVE_TIME_OFFSET: usize = 24;
/// 手机未在 OPTIONS 通告端口时的默认校时端口。
pub const DEFAULT_TIMER_PORT: u16 = 36524;
/// 单次读取缓冲（>40B，超长包截断到 40B 应答）。
const RECV_BUF_LEN: usize = 64;

/// 构造 40B 应答：保留请求字节（零填充/截断到 40B），写入本方发送/接收时刻。
///
/// `receive_us` 是收到请求的时刻，`send_us` 是回包时刻；两者都来自
/// [`group::now_us`] 的单调时钟。
pub fn build_reply(request: &[u8], receive_us: i64, send_us: i64) -> [u8; TIMER_PACKET_LEN] {
    let mut out = [0u8; TIMER_PACKET_LEN];
    let n = request.len().min(TIMER_PACKET_LEN);
    out[..n].copy_from_slice(&request[..n]);
    out[SEND_TIME_OFFSET..SEND_TIME_OFFSET + 8].copy_from_slice(&send_us.to_le_bytes());
    out[RECEIVE_TIME_OFFSET..RECEIVE_TIME_OFFSET + 8].copy_from_slice(&receive_us.to_le_bytes());
    out
}

/// 从应答里读回 `+16` / `+24`（测试与验收脚本共用）。
pub fn read_times(packet: &[u8]) -> Option<(i64, i64)> {
    if packet.len() < TIMER_PACKET_LEN {
        return None;
    }
    let mut send = [0u8; 8];
    let mut recv = [0u8; 8];
    send.copy_from_slice(&packet[SEND_TIME_OFFSET..SEND_TIME_OFFSET + 8]);
    recv.copy_from_slice(&packet[RECEIVE_TIME_OFFSET..RECEIVE_TIME_OFFSET + 8]);
    Some((i64::from_le_bytes(send), i64::from_le_bytes(recv)))
}

/// 运行中的校时服务；`Drop` 时自动停止。
pub struct TimerServer {
    handle: tokio::task::JoinHandle<()>,
    pub local_addr: SocketAddr,
    pub group: String,
    pub member: String,
}

impl TimerServer {
    /// 在 `bind:port` 上启动校时应答循环。
    ///
    /// 绑定到**虚拟音箱 IP**（而不是 `0.0.0.0`），这样同一主机上的多个实例各自
    /// 拥有独立的 40B 校时端点，互不干扰。
    pub async fn start(
        bind: Ipv4Addr,
        port: u16,
        group_key: String,
        member: String,
    ) -> std::io::Result<Self> {
        let sock = UdpSocket::bind(SocketAddr::new(IpAddr::V4(bind), port)).await?;
        let local_addr = sock.local_addr()?;
        let g = group_key.clone();
        let m = member.clone();
        let handle = tokio::spawn(async move {
            let mut buf = [0u8; RECV_BUF_LEN];
            loop {
                match sock.recv_from(&mut buf).await {
                    Ok((0, _)) => continue,
                    Ok((n, from)) => {
                        let receive_us = group::now_us();
                        let send_us = group::now_us();
                        let reply = build_reply(&buf[..n], receive_us, send_us);
                        match sock.send_to(&reply, from).await {
                            Ok(_) => {
                                group::note_sync_answer(&g, &m);
                                log::trace!("40B 校时应答 → {from}: {n}B 请求 / {}B 应答", reply.len());
                            }
                            Err(e) => {
                                // 协议要求：sendto 失败不终止服务
                                log::debug!("40B 校时应答发送失败（{from}）: {e}");
                            }
                        }
                    }
                    Err(e) => {
                        log::debug!("40B 校时接收失败: {e}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });
        log::info!(
            "40B 校时服务已启动 → {local_addr}（组 {group_key} / 成员 {member}）"
        );
        Ok(Self {
            handle,
            local_addr,
            group: group_key,
            member,
        })
    }

    /// 主动停止（`Drop` 也会停止）。
    pub fn abort(&self) {
        self.handle.abort();
    }
}

impl Drop for TimerServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_pads_short_request_to_40_bytes() {
        let request = [0xABu8; 12];
        let reply = build_reply(&request, 1_000, 2_000);
        assert_eq!(reply.len(), TIMER_PACKET_LEN);
        assert_eq!(&reply[..12], &request[..]);
        assert!(reply[12..SEND_TIME_OFFSET].iter().all(|b| *b == 0));
        assert_eq!(read_times(&reply), Some((2_000, 1_000)));
    }

    #[test]
    fn reply_truncates_long_request_to_40_bytes() {
        let mut request = [0u8; 64];
        for (i, b) in request.iter_mut().enumerate() {
            *b = i as u8;
        }
        let reply = build_reply(&request, 7, 8);
        assert_eq!(reply.len(), TIMER_PACKET_LEN);
        // 前 16 字节原样保留（含发送端写入的 +16 之前字段）
        assert_eq!(&reply[..SEND_TIME_OFFSET], &request[..SEND_TIME_OFFSET]);
        assert_eq!(read_times(&reply), Some((8, 7)));
    }

    #[test]
    fn reply_overwrites_sender_timestamp_with_own_clock() {
        // 请求方在 +16 写了自己的发送时刻（例如 12345）
        let mut request = [0u8; TIMER_PACKET_LEN];
        request[SEND_TIME_OFFSET..SEND_TIME_OFFSET + 8].copy_from_slice(&12345i64.to_le_bytes());
        let reply = build_reply(&request, 500, 900);
        assert_eq!(read_times(&reply), Some((900, 500)), "+16 必须改写为本方发送时刻");
    }

    #[test]
    fn read_times_rejects_short_packet() {
        assert_eq!(read_times(&[0u8; 39]), None);
    }

    #[tokio::test]
    async fn answers_roundtrip_over_loopback() {
        let member = format!("timer-test-{}", group::now_us());
        let server = TimerServer::start(Ipv4Addr::LOCALHOST, 0, "timer-group".into(), member.clone())
            .await
            .expect("start timer server");
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("bind client");
        let mut request = [0u8; TIMER_PACKET_LEN];
        request[SEND_TIME_OFFSET..SEND_TIME_OFFSET + 8].copy_from_slice(&777i64.to_le_bytes());
        client
            .send_to(&request, server.local_addr)
            .await
            .expect("send request");
        let mut buf = [0u8; 64];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buf))
            .await
            .expect("recv timeout")
            .expect("recv reply");
        assert_eq!(n, TIMER_PACKET_LEN);
        let (send_us, receive_us) = read_times(&buf[..n]).expect("times");
        assert!(send_us >= 0 && receive_us >= 0);
        assert!(send_us >= receive_us, "发送时刻不早于接收时刻");
    }

    #[tokio::test]
    async fn zero_length_datagram_is_ignored() {
        let member = format!("timer-zero-{}", group::now_us());
        let server = TimerServer::start(Ipv4Addr::LOCALHOST, 0, "timer-zero".into(), member)
            .await
            .expect("start timer server");
        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("bind client");
        client
            .send_to(&[], server.local_addr)
            .await
            .expect("send empty");
        let mut buf = [0u8; 64];
        let got = tokio::time::timeout(Duration::from_millis(150), client.recv_from(&mut buf)).await;
        assert!(got.is_err(), "0 长度包不应答");
    }
}
