//! KCP 会话封装：FFI 绑定 vendored ikcp.c，对齐 Python `kcp==0.1.6` 扩展语义。
//!
//! Python 侧语义（LyraMptServer._KcpSession，真机验证过的行为规范）：
//! - `KCP(conv)` + `set_performance_options(nodelay=True, interval=10, resend=False, nc=True)`
//! - `enqueue(data)` 只入队 + update()；真正 flush 由 10ms ticker 的 update() 驱动
//! - `receive(data)` = ikcp_input；`get_all_received()` = 循环 ikcp_recv
//! - 输出回调把 UDP 包直接发往 peer；>24B 的包带 payload，记 PUSH 日志

use std::collections::VecDeque;
use std::ffi::c_char;
use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rand::RngCore;

// vendored ikcp.c 的最小 FFI 表面
#[repr(C)]
struct IkcpCb {
    _private: [u8; 0],
}

extern "C" {
    fn ikcp_create(conv: u32, user: *mut std::ffi::c_void) -> *mut IkcpCb;
    fn ikcp_setoutput(kcp: *mut IkcpCb, output: Option<OutputFn>) -> i32;
    fn ikcp_nodelay(kcp: *mut IkcpCb, nodelay: i32, interval: i32, resend: i32, nc: i32) -> i32;
    fn ikcp_input(kcp: *mut IkcpCb, data: *const c_char, len: i32) -> i32;
    fn ikcp_send(kcp: *mut IkcpCb, buffer: *const c_char, len: i32) -> i32;
    fn ikcp_recv(kcp: *mut IkcpCb, buffer: *mut c_char, len: i32) -> i32;
    fn ikcp_update(kcp: *mut IkcpCb, current_ms: u32);
    fn ikcp_release(kcp: *mut IkcpCb);
}

type OutputFn = extern "C" fn(buf: *const c_char, len: i32, kcp: *mut IkcpCb, user: *mut std::ffi::c_void) -> i32;

/// KCP 输出缓冲：回调把 UDP 包入队，宿主在 update 后统一 sendto。
pub type Outbox = Arc<Mutex<VecDeque<Vec<u8>>>>;

extern "C" fn output_cb(buf: *const c_char, len: i32, _kcp: *mut IkcpCb, user: *mut std::ffi::c_void) -> i32 {
    if buf.is_null() || len <= 0 || user.is_null() {
        return -1;
    }
    let outbox = unsafe { &*(user as *const Outbox) };
    let slice = unsafe { std::slice::from_raw_parts(buf as *const u8, len as usize) };
    if let Ok(mut q) = outbox.lock() {
        q.push_back(slice.to_vec());
    }
    len
}

pub struct KcpSession {
    /// ikcpcb 指针；ikcp_create 失败（OOM 等）时为 null，此时会话进入
    /// dead 态：所有方法短路跳过，日志已记 error（S1-14）。
    kcp: *mut IkcpCb,
    outbox: Outbox,
    // outbox 的 into_raw 指针：KCP 的 user 字段持有，drop 时回收
    outbox_user: *mut Outbox,
    pub peer: SocketAddr,
    pub last_activity: Instant,
    pub frames_received: usize,
    pub outbound_pushes: usize,
}

/// ikcp_input 单次数据长度上限（4 MiB）：防误用把巨型缓冲塞进 FFI。
const MAX_INPUT_LEN: usize = 4 * 1024 * 1024;

// SAFETY: ikcpcb 原始指针仅在持有 ServerState 锁时访问（单线程语义）；
// output 回调只在 ikcp_update/input/send 的调用栈内同步触发，且仅通过
// outbox_user 操作独立的 Mutex 队列。KcpSession 从不跨线程共享可变访问
// （unsafe impl Send 仅用于把所有权 move 到 ticker/收包任务，不得多任务
// 同时引用同一实例——这是 Rust 侧的约定，编译器无法强制裸指针别名）。
unsafe impl Send for KcpSession {}

impl fmt::Debug for KcpSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KcpSession(peer={}, frames={})", self.peer, self.frames_received)
    }
}

impl KcpSession {
    pub fn new(conv: u32, peer: SocketAddr, outbox: Outbox) -> Self {
        unsafe {
            let outbox_user = Box::into_raw(Box::new(outbox.clone()));
            // ikcp_create 的 user 指针会原样传给 output 回调
            let kcp = ikcp_create(conv, outbox_user as *mut std::ffi::c_void);
            if kcp.is_null() {
                // S1-14：FFI 创建失败不得继续使用空指针——会话标记 dead，
                // 各方法短路跳过；释放 user 指针避免泄漏。
                log::error!("ikcp_create 失败（conv={conv} peer={peer}），KCP 会话不可用");
                drop(Box::from_raw(outbox_user));
                return Self {
                    kcp: std::ptr::null_mut(),
                    outbox,
                    outbox_user: std::ptr::null_mut(),
                    peer,
                    last_activity: Instant::now(),
                    frames_received: 0,
                    outbound_pushes: 0,
                };
            }
            ikcp_setoutput(kcp, Some(output_cb));
            // 对齐 Python set_performance_options(True, 10, False, True)
            ikcp_nodelay(kcp, 1, 10, 0, 1);
            Self {
                kcp,
                outbox,
                outbox_user,
                peer,
                last_activity: Instant::now(),
                frames_received: 0,
                outbound_pushes: 0,
            }
        }
    }

    /// S1-14：会话是否已 dead（ikcp_create 失败）。
    pub fn is_dead(&self) -> bool {
        self.kcp.is_null()
    }

    /// 10ms ticker 驱动：flush snd_queue / ACK / 重传。
    pub fn tick(&mut self) {
        if self.kcp.is_null() {
            return;
        }
        unsafe { ikcp_update(self.kcp, epoch_ms()) };
    }

    /// 收到原始 KCP UDP 包：ikcp_input + update。
    pub fn input(&mut self, data: &[u8]) {
        self.last_activity = Instant::now();
        if self.kcp.is_null() {
            return;
        }
        if data.len() > MAX_INPUT_LEN {
            // S1-14：长度上限防误用（i32 溢出/巨缓冲），丢弃并记录。
            log::error!("ikcp_input 长度 {} 超上限 {MAX_INPUT_LEN}，丢弃", data.len());
            return;
        }
        unsafe {
            ikcp_input(self.kcp, data.as_ptr() as *const c_char, data.len() as i32);
            ikcp_update(self.kcp, epoch_ms());
        }
    }

    /// 取出所有完整应用帧。
    pub fn poll(&mut self) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        if self.kcp.is_null() {
            return frames;
        }
        let mut buf = vec![0u8; 65536];
        unsafe {
            loop {
                let n = ikcp_recv(self.kcp, buf.as_mut_ptr() as *mut c_char, buf.len() as i32);
                if n <= 0 {
                    break;
                }
                frames.push(buf[..n as usize].to_vec());
                self.frames_received += 1;
            }
            // 收包后同样驱动一次 update（对齐 Python input() 行为）
            ikcp_update(self.kcp, epoch_ms());
        }
        frames
    }

    /// 应用层发送：ikcp_send 入队 + update（连续 update 有 10ms 门槛）。
    pub fn send(&mut self, data: &[u8]) {
        if self.kcp.is_null() {
            return;
        }
        unsafe {
            ikcp_send(self.kcp, data.as_ptr() as *const c_char, data.len() as i32);
            ikcp_update(self.kcp, epoch_ms());
        }
    }

    /// 取走输出缓冲（update 后 flush 出的 UDP 包）。
    pub fn drain_outbox(&mut self) -> Vec<Vec<u8>> {
        match self.outbox.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// ikcp 只要求一致的毫秒时钟（rto 计时）；用 epoch 毫秒即可。
pub fn epoch_ms() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u32)
        .unwrap_or(0)
}

impl Drop for KcpSession {
    fn drop(&mut self) {
        unsafe {
            // S1-14：所有释放路径统一走 Drop；dead 会话（null）无 ikcp 可释放。
            if !self.kcp.is_null() {
                ikcp_release(self.kcp);
            }
            if !self.outbox_user.is_null() {
                drop(Box::from_raw(self.outbox_user));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> KcpSession {
        KcpSession::new(1, "127.0.0.1:10000".parse().unwrap(), Arc::new(Mutex::new(VecDeque::new())))
    }

    // S1-14：ikcp_input 长度上限防误用——超限数据丢弃，不 panic 不进 FFI。
    #[test]
    fn input_over_cap_is_dropped_safely() {
        let mut s = session();
        assert!(!s.is_dead());
        let big = vec![0u8; MAX_INPUT_LEN + 1];
        s.input(&big);
        assert_eq!(s.frames_received, 0);
        // 正常长度仍然可用：不 panic，会话存活（对端未接入时 rmt_wnd=0，
        // KCP 不会 flush 出 UDP 包，outbox 为空属正常）。
        s.input(b"\x00\x01");
        s.tick();
        s.send(b"ping");
        assert!(!s.is_dead());
        assert_eq!(s.frames_received, 0);
    }
}
