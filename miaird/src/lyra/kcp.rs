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
use std::time::{Duration, Instant};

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
    kcp: *mut IkcpCb,
    outbox: Outbox,
    // outbox 的 into_raw 指针：KCP 的 user 字段持有，drop 时回收
    outbox_user: *mut Outbox,
    pub peer: SocketAddr,
    pub last_activity: Instant,
    pub frames_received: usize,
    pub outbound_pushes: usize,
}

// SAFETY: ikcpcb 原始指针仅在持有 ServerState 锁时访问（单线程语义）；
// output 回调只在 ikcp_update/input/send 的调用栈内同步触发，且仅通过
// outbox_user 操作独立的 Mutex 队列。KcpSession 从不跨线程共享可变访问。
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

    /// 10ms ticker 驱动：flush snd_queue / ACK / 重传。
    pub fn tick(&mut self) {
        unsafe { ikcp_update(self.kcp, epoch_ms()) };
    }

    /// 收到原始 KCP UDP 包：ikcp_input + update。
    pub fn input(&mut self, data: &[u8]) {
        self.last_activity = Instant::now();
        unsafe {
            ikcp_input(self.kcp, data.as_ptr() as *const c_char, data.len() as i32);
            ikcp_update(self.kcp, epoch_ms());
        }
    }

    /// 取出所有完整应用帧。
    pub fn poll(&mut self) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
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
            ikcp_release(self.kcp);
            drop(Box::from_raw(self.outbox_user));
        }
    }
}
