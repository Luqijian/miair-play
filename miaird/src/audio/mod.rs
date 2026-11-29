//! P4：AirPlay2 兼容音频发送端（纯 Rust，移植自 `ap2_sender.py`）。
//!
//! 注意：本模块走的不是 Apple 官方 FairPlay 授权通道，而是私有实现的
//! AP2 兼容扩展（experimental）——仅对实现了同样扩展的接收端有效。
//!
//! RTSP(5000)：OPTIONS → POST /pair-verify ×2 → POST /fp-setup ×2 →
//! ANNOUNCE → SETUP(ekey/eiv) → SETUP(streams) → RECORD；
//! 音频走 UDP 7003（0x56 RTP/L16，4096B/帧，逐帧 AES-128-CBC），
//! 同步走 UDP 7002（周期 0x54）。
//!
//! 关键简化（已与 Python 侧交叉验证）：
//! - `KEY_MSG_MODE3` / `EKEY_MODE3` 都是固定真机常量，所以 FairPlay3
//!   `decryptAESKey(...)` 的结果也是固定 16B —— 预计算为 `FAIRPLAY_DERIVED_KEY`
//!   （`63082ff46b87d13d8211e048a696d914`，即交接文档钉死的黄金向量），
//!   无需移植 6178 行表驱动算法。
//! - `eiv` 固定为 00..0f，两个 SETUP 的 binary plist 因此完全固定，硬编码模板；
//!   接收端下发的端口实测恒为 7002/7003（Python 也 fallback 到该默认值）。
//! - 重采样 48k→44.1k 在进程内用线性插值完成，不再依赖外部 ffmpeg/Python。
//!
//! P10 结构重构：本目录由原 `audio.rs` 原样拆分而来，对外公共 API 逐名不变：
//! - `mod.rs`：OutputCtrl/OutputCtl、Resampler、协议实测（probe/decide/auto）
//! - `classic.rs`：classic AirPlay 1 / RAOP 输出（raop_play 子进程）
//! - `ap2.rs`：AP2 兼容发送端（Ap2Rtsp / Ap2Sender / 硬编码常量与 golden vector）

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

mod ap2;
#[cfg(feature = "ap2_std")]
pub mod ap2_std;
mod classic;
pub mod raop;
mod raop_crypto;

pub use ap2::{probe_ap2, run_ap2_output, Ap2Sender};
pub use classic::run_classic_output;

pub const SAMPLES_PER_FRAME: u32 = 1024;
pub const SAMPLE_RATE: u32 = 44_100;
pub const BYTES_PER_FRAME: usize = (SAMPLES_PER_FRAME as usize) * 4;

/// 暂停确认窗：平板/手机 UI 会在 <500ms 内连发 Pause/Resume（真机 2026-11-29
/// 观测 450ms 内 6 Pause + 9 Resume，净静音 355ms，听感即「卡一下」）。
/// 输出任务把 Pause 延迟本窗落地；窗内出现 Resume 则整个吞掉，无静音缺口。
pub const PAUSE_DEBOUNCE: Duration = Duration::from_millis(300);

/// P9/S1-03+S1-04：每实例输出控制（音量/暂停/恢复/停止）。
///
/// 控制层（control.rs）持 `OutputCtl` 写入；输出任务（run_ap2/classic_output）
/// 持 `watch::Receiver<OutputCtrl>` 观察。用 epoch 计数避免同值命令被
/// watch 去重（连续两次 Pause 也能各触发一次）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputCtrl {
    pub epoch: u64,
    /// 手机音量 0–100；None = 尚未收到（不覆盖接收端原音量）。
    pub volume: Option<u32>,
    pub paused: bool,
    /// Close 命令：输出任务应尽快收尾退出。
    pub stop: bool,
}

#[derive(Clone)]
pub struct OutputCtl {
    tx: watch::Sender<OutputCtrl>,
}

static OUTPUT_CTL_EPOCH: AtomicU64 = AtomicU64::new(0);

impl OutputCtl {
    pub fn new() -> (Self, watch::Receiver<OutputCtrl>) {
        let (tx, rx) = watch::channel(OutputCtrl::default());
        (Self { tx }, rx)
    }

    fn apply(&self, f: impl FnOnce(&mut OutputCtrl)) {
        let mut state = self.tx.borrow().clone();
        state.epoch = OUTPUT_CTL_EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
        f(&mut state);
        let _ = self.tx.send(state);
    }

    pub fn set_volume(&self, percent: u32) {
        let percent = percent.min(100);
        self.apply(|s| s.volume = Some(percent));
    }

    pub fn pause(&self) {
        self.apply(|s| s.paused = true);
    }

    pub fn resume(&self) {
        self.apply(|s| s.paused = false);
    }

    pub fn stop(&self) {
        self.apply(|s| s.stop = true);
    }
}

/// 线性百分比 → AirPlay 音量 dB（-144 为静音，0 为最大）。
pub(crate) fn volume_to_db(percent: u32) -> f64 {
    let percent = percent.min(100);
    if percent == 0 {
        -144.0
    } else {
        20.0 * (percent as f64 / 100.0).log10()
    }
}

// ---------------------------------------------------------------------------
// 48kHz → 44.1kHz 线性插值重采样（流式，跨 chunk 保持相位）
// ---------------------------------------------------------------------------

pub struct Resampler {
    queue: VecDeque<(i16, i16)>,
    base: u64,
    position: f64,
    step: f64,
}

impl Resampler {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            base: 0,
            position: 0.0,
            step: 48_000.0 / SAMPLE_RATE as f64,
        }
    }

    pub fn feed(&mut self, pcm: &[u8]) -> Vec<u8> {
        for pair in pcm.chunks_exact(4) {
            let left = i16::from_le_bytes([pair[0], pair[1]]);
            let right = i16::from_le_bytes([pair[2], pair[3]]);
            self.queue.push_back((left, right));
        }
        let mut out = Vec::new();
        loop {
            let index = self.position.floor() as u64;
            let available_end = self.base + self.queue.len() as u64;
            if index + 1 >= available_end || index < self.base {
                break;
            }
            let offset = (index - self.base) as usize;
            if offset + 1 >= self.queue.len() {
                break;
            }
            let frac = self.position - index as f64;
            let (l0, r0) = self.queue[offset];
            let (l1, r1) = self.queue[offset + 1];
            let left = (l0 as f64 + (l1 as f64 - l0 as f64) * frac).round() as i16;
            let right = (r0 as f64 + (r1 as f64 - r0 as f64) * frac).round() as i16;
            out.extend_from_slice(&left.to_le_bytes());
            out.extend_from_slice(&right.to_le_bytes());
            self.position += self.step;
            // 只保留插值仍可能用到的样本
            let keep_from = (self.position.floor() as u64).saturating_sub(1);
            while self.base < keep_from && !self.queue.is_empty() {
                self.queue.pop_front();
                self.base += 1;
            }
        }
        out
    }
}

impl Default for Resampler {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 协议实测：每次投送前先探测实际可用的协议（用户要求「每次实测选择」）
//
// 依据成熟实现：
// - RAOP(AirPlay 1)：OPTIONS → ANNOUNCE（ALAC/SDP）→ 视状态码判定；shairport-sync
//   rtsp.c 对无 rsaaeskey 的 ANNOUNCE 按清流处理，真实设备可能要求加密(-e)。
// - AirPlay 2：pair-verify（X25519+Ed25519）→ fp-setup（AP2 兼容扩展常量，私有实现）；
//   真实 Apple 设备需要 pair-setup(SRP) + 真 FairPlay，本桥不支持，探测会失败。
// ---------------------------------------------------------------------------

/// target(host:port) → 最近一次实测摘要（供 WebUI 展示，进程级）
static LAST_PROBES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::OnceLock::new();

fn record_probe(target: &str, summary: String) {
    let map = LAST_PROBES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(target.to_string(), summary);
    }
}

/// 读取某目标的最近实测摘要（如 `classic=500 ap2=500 不可用`）。
pub fn last_probe(target: &str) -> Option<String> {
    LAST_PROBES
        .get()
        .and_then(|m| m.lock().ok().and_then(|g| g.get(target).cloned()))
}

/// 本次实测的结论。
#[derive(Clone, Debug)]
pub struct ProbeReport {
    /// classic 探测：Ok(状态码) 或 Err(传输错误)
    pub classic: Result<u16, String>,
    /// AP2 探测：Ok(200) 或 Err(失败步骤)
    pub ap2: Result<u16, String>,
}

fn split_host_port(target: &str) -> (String, u16) {
    match target.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().unwrap_or(5000)),
        None => (target.to_string(), 5000),
    }
}

/// 发一条 RTSP 请求并读回状态码（classic 探测用，独立于 Ap2Rtsp）。
async fn classic_rtsp(
    stream: &mut TcpStream,
    request_line: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<u16, String> {
    // 头集合刻意与真实发送端 raop_play(libraop) 一致：它不发送 Active-Remote。
    // airplay2onwin 类接收端缺少 Active-Remote 会异常/不响应，因此 classic 探测
    // 必须同样失败，才能让 auto 正确退到 AP2（探测必须代表真实播放路径）。
    let mut head = format!("{request_line}
CSeq: 1
User-Agent: AirPlay/999.0.0 (libraop)
");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    let mut wire = head.into_bytes();
    wire.extend_from_slice(body);
    stream.write_all(&wire).await.map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;

    // 读到响应头结束
    let mut buf = Vec::with_capacity(1024);
    let mut one = [0u8; 1];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut one))
            .await
            .map_err(|_| "响应超时".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("连接被关闭".into());
        }
        buf.push(one[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            return Err("响应头过长".into());
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let first = text.lines().next().unwrap_or("");
    // 形如 "RTSP/1.0 200 OK"
    first
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("无法解析状态行: {first}"))
}

/// classic(RAOP) 探测：OPTIONS → ANNOUNCE(ALAC, 清流) → 状态码 → TEARDOWN。
pub async fn probe_classic(host: &str, port: u16) -> Result<u16, String> {
    let mut stream = tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| "连接超时".to_string())?
    .map_err(|e| format!("连接失败: {e}"))?;

    let options = classic_rtsp(&mut stream, "OPTIONS * RTSP/1.0", &[], &[]).await?;
    if options != 200 {
        return Ok(options);
    }
    let sdp = format!(
        "v=0\r\no=MiAirPlay {} 0 IN IP4 {host}\r\ns=MiAirPlay\r\nc=IN IP4 {host}\r\nt=0 0\r\n\
         m=audio 0 RTP/AVP 96\r\na=rtpmap:96 AppleLossless\r\n\
         a=fmtp:96 352 0 16 40 10 14 2 255 0 0 44100\r\n",
        std::process::id()
    );
    let announce = format!("ANNOUNCE rtsp://{host}:{port}/probe RTSP/1.0");
    let code = classic_rtsp(
        &mut stream,
        &announce,
        &[("Content-Type", "application/sdp".to_string())],
        sdp.as_bytes(),
    )
    .await?;
    // 尽力清理探测会话，避免占住接收端
    let teardown = format!("TEARDOWN rtsp://{host}:{port}/probe RTSP/1.0");
    let _ = classic_rtsp(&mut stream, &teardown, &[], &[]).await;
    Ok(code)
}

/// 每次投送前实测：classic 优先（覆盖 AirCast/AirPlay1/多数 AP2 设备的 RAOP 回退），
/// 失败再测 AP2。返回 (选用模式, 探测报告, 是否启用 RSA 加密)。
pub async fn decide_protocol(host: &str, port: u16) -> (String, ProbeReport, bool) {
    let key = format!("{host}:{port}");
    let classic = probe_classic(host, port).await;
    match &classic {
        Ok(200) => {
            log::info!("协议实测 {host}:{port}: classic=200 → 使用 Classic RAOP（清流）");
            record_probe(&key, "classic=200 → Classic RAOP".into());
            return (
                "classic".into(),
                ProbeReport { classic, ap2: Ok(0) },
                false,
            );
        }
        Ok(code) if matches!(code, 401 | 403 | 456) => {
            log::warn!(
                "协议实测 {host}:{port}: classic={code}（需加密/认证）→ 尝试 Classic RAOP + RSA 加密(-e)"
            );
            record_probe(&key, format!("classic={code} → Classic + RSA 加密"));
            return (
                "classic".into(),
                ProbeReport { classic, ap2: Ok(0) },
                true,
            );
        }
        Ok(code) => log::warn!("协议实测 {host}:{port}: classic={code} → 改测 AP2"),
        Err(e) => log::warn!("协议实测 {host}:{port}: classic 失败（{e}）→ 改测 AP2"),
    }
    let ap2 = probe_ap2(host, port).await;
    match &ap2 {
        Ok(code) => {
            log::info!("协议实测 {host}:{port}: ap2={code} → 使用 AP2 兼容通道（私有实现，仅对支持该扩展的接收端有效）");
            record_probe(&key, format!("ap2={code} → AP2 兼容通道"));
            ("ap2".into(), ProbeReport { classic, ap2 }, false)
        }
        Err(e) => {
            log::error!(
                "协议实测 {host}:{port}: 两种协议均不可用（ap2: {e}）——请核对接收端是否支持 AirPlay 音频投送"
            );
            let c = match &classic {
                Ok(code) => format!("classic={code}"),
                Err(err) => format!("classic=失败({err})"),
            };
            record_probe(&key, format!("{c} ap2=失败 不可用"));
            ("classic".into(), ProbeReport { classic, ap2 }, false)
        }
    }
}

/// `auto://host:port` 输出任务：实测后委派给对应通道。
pub async fn run_auto_output(
    target: &str,
    device_name: &str,
    pcm_rx: mpsc::Receiver<Vec<u8>>,
    ctl: watch::Receiver<OutputCtrl>,
    prebuffer: bool,
) -> Result<(), String> {
    let (host, port) = split_host_port(target);
    let (mode, _report, encrypt) = decide_protocol(&host, port).await;
    if mode == "ap2" {
        #[cfg(feature = "ap2_std")]
        if std::env::var("MIAIR_AP2_STD_NATIVE").as_deref() == Ok("1") {
            return ap2_std::output::run_native_ap2_std(target, device_name, pcm_rx, ctl).await;
        }
        run_ap2_output(target, device_name, pcm_rx, ctl).await
    } else {
        run_classic_output(target, pcm_rx, encrypt, None, ctl, prebuffer).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_percent_maps_to_airplay_db() {
        // 100% → 0dB（接收端 10^(0/20)=1.0），0% → -144dB（接收端判静音）
        assert_eq!(volume_to_db(100), 0.0);
        assert_eq!(volume_to_db(0), -144.0);
        // 50% ≈ -6.02dB（半幅），10% ≈ -20dB
        assert!((volume_to_db(50) + 6.0206).abs() < 0.001);
        assert!((volume_to_db(10) + 20.0).abs() < 0.001);
        assert!(volume_to_db(10) < volume_to_db(50));
        // 越界值按 100% 处理
        assert_eq!(volume_to_db(150), 0.0);
    }


    #[test]
    fn resampler_downconverts_48k_to_44100() {
        let mut resampler = Resampler::new();
        let mut pcm = Vec::with_capacity(48_000 * 4);
        for i in 0..48_000u32 {
            let sample = ((i % 1000) as i16).wrapping_sub(500);
            pcm.extend_from_slice(&sample.to_le_bytes());
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        let out = resampler.feed(&pcm);
        let samples = out.len() / 4;
        assert!((44_050..44_150).contains(&samples), "输出采样数 {samples}");
        assert!(out.len() % 4 == 0);
    }

}
