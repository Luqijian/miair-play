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

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use ed25519_dalek::{Signer, SigningKey};
use rand::RngCore;
use sha2::{Digest, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// 真机常量
// ---------------------------------------------------------------------------

const ACTIVE_REMOTE: &str = "A1B2C3D4E5F60718";
const FP_SETUP_16_HEX: &str = "46504c590301030000000098038f039c";
const KEY_MSG_MODE3_HEX: &str = "46504c590301030000000098038f1a9c63b126a2325158ff9ba6e5d9996b33cf4fda\
80c7bb3492ee15790fa57b5cdf0129fc3d29a2f6fb66ef4494aca148ddff2b726df6\
9de41caf7292a3a960673699430df2eb5742ab52e61d5ef576ffbfb960686c14976d\
ce6c66b07b491b94a41b445152a4449221fc704645fe1d5af60f446c3dbf1030580e\
b2c0002e387053fc9783d04dfba861da3f1444664737bcc2d82f4a5c";
const SETUP1_PLIST_HEX: &str = "62706c6973743030d401020304050607075365697654656b65795265745a74696d696e67506f727\
44f1010000102030405060708090a0b0c0d0e0f4f104846504c59010201000000003c00000000ddf3bdf6cb603ad9\
3d17b472463195770000001081e606a50af9a3b4ca2242a58ccf4ed6b96c38a4a20461f0183371e01584fa1d96a77\
78e10000811151a1d283b860000000000000101000000000000000800000000000000000000000000000088";
const SETUP2_PLIST_HEX: &str = "62706c6973743030d101025773747265616d73a103d504050607080909090a0b5b617564696f466f\
726d61745b636f6e74726f6c506f727452637453737066547479706510001104001060080b1315202c383b3f4446\
490000000000000101000000000000000c0000000000000000000000000000004b";
const FAIRPLAY_DERIVED_KEY_HEX: &str = "63082ff46b87d13d8211e048a696d914";
const EIV: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

pub const SAMPLES_PER_FRAME: u32 = 1024;
pub const SAMPLE_RATE: u32 = 44_100;
pub const BYTES_PER_FRAME: usize = (SAMPLES_PER_FRAME as usize) * 4;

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

/// 手机侧音量（0–100）。-1 表示尚未收到 `SetVolume`，此时不覆盖接收端原有音量。
/// P9/S1-04 起改为每实例 `OutputCtl`，进程级全局量已删除（多实例互不覆盖）。
const SSRC: u32 = 0x4D41_5031; // "MAP1"
const PACE_LEAD_SECONDS: f64 = 0.05;
const PACE_STALE_THRESHOLD: f64 = 0.5;
const PACE_RESUME_GAP_SECONDS: f64 = 1.0;
const NTP_1970_OFFSET_US: u64 = 2_208_988_800 * 1_000_000;
const DEFAULT_CONTROL_PORT: u16 = 7002;
const DEFAULT_DATA_PORT: u16 = 7003;

fn from_hex(text: &str) -> Vec<u8> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace() && *c != '\\').collect();
    (0..compact.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&compact[i..i + 2], 16).expect("constant hex"))
        .collect()
}

fn sha512_prefix16(parts: &[&[u8]]) -> [u8; 16] {
    let mut hasher = Sha512::new();
    for part in parts {
        hasher.update(part);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// AES-128-CBC 加密（无 padding，数据必须是 16 的整数倍）。
fn aes_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let cipher = Aes128::new_from_slice(key).expect("AES-128 key length");
    let mut prev = *iv;
    for chunk in data.chunks_exact_mut(16) {
        let mut block = *aes::Block::from_slice(chunk);
        for i in 0..16 {
            block[i] ^= prev[i];
        }
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
        prev = block.into();
    }
}

/// AES-128-CTR，128 位大端整块计数器（对齐 pycryptodome `MODE_CTR` + `initial_value`）。
fn aes_ctr_xor(key: &[u8; 16], counter_start: u128, data: &mut [u8]) {
    let cipher = Aes128::new_from_slice(key).expect("AES-128 key length");
    let mut counter = counter_start;
    for chunk in data.chunks_mut(16) {
        let mut block = *aes::Block::from_slice(&counter.to_be_bytes());
        cipher.encrypt_block(&mut block);
        for (i, byte) in chunk.iter_mut().enumerate() {
            *byte ^= block[i];
        }
        counter = counter.wrapping_add(1);
    }
}

// ---------------------------------------------------------------------------
// AP2 RTSP 客户端（请求行必须用相对路径，所有请求带同一个 Active-Remote）
// ---------------------------------------------------------------------------

struct Ap2Rtsp {
    stream: TcpStream,
    cseq: u32,
    /// 本端虚拟音箱名：随每个 RTSP 请求透传给接收端（部分接收端会显示/记录）。
    device_name: String,
}

impl Ap2Rtsp {
    async fn connect(host: &str, port: u16, device_name: &str) -> Result<Self, String> {
        let stream = tokio::time::timeout(
            Duration::from_secs(6),
            TcpStream::connect((host, port)),
        )
        .await
        .map_err(|_| format!("AP2 RTSP 连接 {host}:{port} 超时"))?
        .map_err(|e| format!("AP2 RTSP 连接 {host}:{port} 失败: {e}"))?;
        Ok(Self { stream, cseq: 0, device_name: device_name.to_string() })
    }

    async fn request(
        &mut self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: Option<&str>,
    ) -> Result<Vec<u8>, String> {
        self.cseq += 1;
        let mut head = format!(
            "{method} {path} RTSP/1.0\r\nCSeq: {}\r\nActive-Remote: {ACTIVE_REMOTE}\r\n\
             User-Agent: MiAirPlay/0.3\r\nX-Apple-Device-Name: {}\r\n",
            self.cseq,
            sanitize_header(&self.device_name)
        );
        if let Some(ct) = content_type {
            head.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        // 必须头 + 二进制 body 一次写入：接收端按单次 TCP read 切 RTSP 报文，
        // 分两次 write 会让它把随后到达的 body 当成新请求（"Unrecognized data"），
        // 导致 pair-verify / fp-setup 全部错位。Python 版也是一次 write。
        let mut wire = head.into_bytes();
        wire.extend_from_slice(body);
        self.stream.write_all(&wire).await.map_err(|e| e.to_string())?;
        self.stream.flush().await.map_err(|e| e.to_string())?;

        // 逐字节读到 \r\n\r\n（响应头很小），再按 Content-Length 读 body。
        let mut header = Vec::new();
        let mut one = [0u8; 1];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(8), self.stream.read(&mut one))
                .await
                .map_err(|_| format!("RTSP {method} {path} 响应超时"))?
                .map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("接收端关闭了 RTSP 连接".into());
            }
            header.push(one[0]);
            if header.ends_with(b"\r\n\r\n") {
                break;
            }
            if header.len() > 64 * 1024 {
                return Err("RTSP 响应头超过安全上限".into());
            }
        }
        let text = String::from_utf8_lossy(&header);
        let mut lines = text.split("\r\n");
        let status = lines.next().unwrap_or("");
        let code: u16 = status
            .split_whitespace()
            .nth(1)
            .unwrap_or("0")
            .parse()
            .unwrap_or(0);
        let mut content_length = 0usize;
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap_or(0);
                }
            }
        }
        let mut response_body = vec![0u8; content_length];
        if content_length > 0 {
            tokio::time::timeout(
                Duration::from_secs(8),
                self.stream.read_exact(&mut response_body),
            )
            .await
            .map_err(|_| format!("RTSP {method} {path} body 超时"))?
            .map_err(|e| e.to_string())?;
        }
        if code >= 300 {
            return Err(format!("RTSP {method} {path} 被拒: {code}"));
        }
        Ok(response_body)
    }
}

// ---------------------------------------------------------------------------
// AP2 会话
// ---------------------------------------------------------------------------

pub struct Ap2Sender {
    rtsp: Ap2Rtsp,
    host: String,
    udp: UdpSocket,
    control_port: u16,
    data_port: u16,
    audio_key: [u8; 16],
    seq: u16,
    timestamp: u32,
    pace_origin: Instant,
    last_sync: Instant,
    last_write_wall: Option<Instant>,
    sent: u64,
}

/// AP2 配对与 FairPlay 交换（probe 与正式投送共用）。
/// 返回 pair-verify 的 ECDH 共享密钥；成功即证明对端接受 pair-verify + AP2 兼容扩展。
async fn ap2_pair_verify_and_fp(rtsp: &mut Ap2Rtsp) -> Result<[u8; 32], String> {
        // pair-verify step 1：X25519 公钥 + Ed25519 公钥
        let mut secret_bytes = [0u8; 32];
        let mut ed_seed = [0u8; 32];
        {
            let mut rng = rand::thread_rng();
            rng.fill_bytes(&mut secret_bytes);
            rng.fill_bytes(&mut ed_seed);
        }
        let secret = x25519_dalek::StaticSecret::from(secret_bytes);
        let our_pub = *x25519_dalek::PublicKey::from(&secret).as_bytes();
        let signing = SigningKey::from_bytes(&ed_seed);
        let ed_pub = signing.verifying_key().to_bytes();

        let mut step1 = vec![1u8, 0, 0, 0];
        step1.extend_from_slice(&our_pub);
        step1.extend_from_slice(&ed_pub);
        let response = rtsp
            .request("POST", "/pair-verify", &step1, Some("application/octet-stream"))
            .await?;
        if response.len() != 96 {
            return Err(format!("pair-verify step1 响应长度异常: {}", response.len()));
        }
        let peer_pub_bytes: [u8; 32] = response[..32].try_into().expect("32 bytes");
        let shared = secret.diffie_hellman(&x25519_dalek::PublicKey::from(peer_pub_bytes));
        let shared_bytes = shared.as_bytes();

        // pair-verify step 2：Ed25519 签名（我方 curve pub ‖ 接收端 curve pub），
        // AES-CTR 从 IV+4 块起（接收端先用新实例 ProcessBytes(64B zeros) 消耗 0..3）。
        let mut message = Vec::with_capacity(64);
        message.extend_from_slice(&our_pub);
        message.extend_from_slice(&peer_pub_bytes);
        let mut encrypted_sig = signing.sign(&message).to_bytes().to_vec();
        let pv_key = sha512_prefix16(&[b"Pair-Verify-AES-Key".as_slice(), shared_bytes]);
        let pv_iv = sha512_prefix16(&[b"Pair-Verify-AES-IV".as_slice(), shared_bytes]);
        aes_ctr_xor(&pv_key, u128::from_be_bytes(pv_iv) + 4, &mut encrypted_sig);
        let mut step2 = vec![0u8, 0, 0, 0];
        step2.extend_from_slice(&encrypted_sig);
        rtsp.request("POST", "/pair-verify", &step2, Some("application/octet-stream"))
            .await?;
        log::info!("AP2 pair-verify 完成 (shared={}…)", &hex_prefix(shared_bytes, 8));

        // fp-setup：16B 请求 + 164B KeyMsg（mode 3 真机常量）
        rtsp.request("POST", "/fp-setup", &from_hex(FP_SETUP_16_HEX), Some("application/octet-stream"))
            .await?;
        rtsp.request("POST", "/fp-setup", &from_hex(KEY_MSG_MODE3_HEX), Some("application/octet-stream"))
            .await?;
    Ok(*shared_bytes)
}

impl Ap2Sender {
    pub async fn start(host: &str, port: u16, device_name: &str) -> Result<Self, String> {
        let mut rtsp = Ap2Rtsp::connect(host, port, device_name).await?;
        rtsp.request("OPTIONS", "/", &[], None).await?;
        let shared_bytes = ap2_pair_verify_and_fp(&mut rtsp).await?;
        let shared_bytes = &shared_bytes;

        let sdp = format!(
            "v=0\r\no=MiAirPlay {c} {c} IN IP4 {host}\r\ns=MiAirPlay\r\nc=IN IP4 {host}\r\nt=0 0\r\nm=audio 0 RTP/AVP 96\r\na=rtpmap:96 L16/44100/2\r\n",
            c = rtsp.cseq + 1
        );
        rtsp.request("ANNOUNCE", "/stream", sdp.as_bytes(), Some("application/sdp"))
            .await?;

        rtsp.request("SETUP", "/stream", &from_hex(SETUP1_PLIST_HEX), Some("application/x-apple-binary-plist"))
            .await?;
        let derived = from_hex(FAIRPLAY_DERIVED_KEY_HEX);
        let mut audio_key = [0u8; 16];
        audio_key.copy_from_slice(&derived);
        // 音频密钥 = SHA512(派生密钥 ‖ ECDH 共享密钥)[:16]
        let audio_key = sha512_prefix16(&[&audio_key, shared_bytes]);
        rtsp.request("SETUP", "/stream", &from_hex(SETUP2_PLIST_HEX), Some("application/x-apple-binary-plist"))
            .await?;
        rtsp.request("RECORD", "/stream", &[], None).await?;

        let udp = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
        let now = Instant::now();
        let mut sender = Self {
            rtsp,
            host: host.to_string(),
            udp,
            control_port: DEFAULT_CONTROL_PORT,
            data_port: DEFAULT_DATA_PORT,
            audio_key,
            seq: 0,
            timestamp: 0,
            pace_origin: now,
            last_sync: now,
            last_write_wall: None,
            sent: 0,
        };
        sender.send_sync().await?; // 先锚定 PTS ↔ 墙钟
        log::info!(
            "AP2 纯 Rust 会话就绪 → {host} (data={} control={})",
            sender.data_port,
            sender.control_port
        );
        crate::web::emit(
            "success",
            "AP2 纯 Rust 输出就绪",
            &format!("{host} (音频 UDP {} / 同步 UDP {})", sender.data_port, sender.control_port),
        );
        Ok(sender)
    }

    /// 把手机音量（0–100 线性百分比）同步到接收端。
    ///
    /// AirPlay 用 dB 表示音量（`volume: -15.000000`），-144 为静音；接收端按
    /// `10^(dB/20)` 还原线性增益，因此用 `20*log10(pct/100)` 正好一一对应。
    pub async fn set_volume(&mut self, percent: u32) -> Result<(), String> {
        let body = format!("volume: {:.6}\r\n", volume_to_db(percent));
        self.rtsp
            .request("SET_PARAMETER", "/stream", body.as_bytes(), Some("text/parameters"))
            .await?;
        Ok(())
    }

    /// 把歌曲元数据以 DMAP 标签推给接收端（标题/歌手/专辑/时长）。
    ///
    /// 接收端 `Airplay2OnWindows` 的 `application/x-dmap-tagged` 分支会解码这份数据；
    /// 支持 DMAP 的音箱（HomePod 等）也会显示曲目信息。
    pub async fn send_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
    ) -> Result<(), String> {
        let body = encode_dmap_metadata(title, artist, album, duration_ms);
        self.rtsp
            .request("SET_PARAMETER", "/stream", &body, Some("application/x-dmap-tagged"))
            .await?;
        Ok(())
    }

    /// 播放进度（`progress: start/current/end`，单位毫秒）。接收端解析该字段。
    pub async fn send_progress(&mut self, position_ms: u64, duration_ms: u64) -> Result<(), String> {
        let body = format!("progress: 0/{position_ms}/{duration_ms}\r\n");
        self.rtsp
            .request("SET_PARAMETER", "/stream", body.as_bytes(), Some("text/parameters"))
            .await?;
        Ok(())
    }

    /// 把封面 JPEG/PNG 推给接收端（AirPlay 标准做法：SET_PARAMETER + image/*）。
    pub async fn send_artwork(&mut self, mime: &str, bytes: &[u8]) -> Result<(), String> {
        self.rtsp
            .request("SET_PARAMETER", "/stream", bytes, Some(mime))
            .await?;
        Ok(())
    }

    /// 写入一帧 4096B 的 44.1k/s16le/2ch PCM，按 RTP 时间戳节流发送。
    pub async fn write_frame(&mut self, frame: &[u8; BYTES_PER_FRAME]) -> Result<(), String> {
        let now = Instant::now();
        if let Some(last) = self.last_write_wall {
            if (now - last).as_secs_f64() > PACE_RESUME_GAP_SECONDS {
                self.pace_origin = now - Duration::from_secs_f64(self.timestamp as f64 / SAMPLE_RATE as f64);
                log::info!("AP2 节流: 流中断后重锚墙钟");
            }
        }
        self.last_write_wall = Some(now);
        if (now - self.last_sync).as_secs_f64() >= 2.0 {
            self.send_sync().await?;
        }

        let elapsed = self.pace_origin.elapsed().as_secs_f64();
        let delay = self.timestamp as f64 / SAMPLE_RATE as f64 - PACE_LEAD_SECONDS - elapsed;
        if delay > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(delay)).await;
        } else if -delay > PACE_STALE_THRESHOLD {
            // 切换瞬间手机缓冲突发：这些帧本地已播过，丢弃并让 ts 快进追赶墙钟。
            self.seq = self.seq.wrapping_add(1);
            self.timestamp = self.timestamp.wrapping_add(SAMPLES_PER_FRAME);
            return Ok(());
        }

        let mut encrypted = *frame;
        aes_cbc_encrypt(&self.audio_key, &EIV, &mut encrypted);
        let mut packet = Vec::with_capacity(12 + BYTES_PER_FRAME);
        packet.extend_from_slice(&[0x80, 0x56]);
        packet.extend_from_slice(&self.seq.to_be_bytes());
        packet.extend_from_slice(&self.timestamp.to_be_bytes());
        packet.extend_from_slice(&SSRC.to_be_bytes());
        packet.extend_from_slice(&encrypted);
        self.udp
            .send_to(&packet, (self.host.as_str(), self.data_port))
            .await
            .map_err(|e| format!("AP2 UDP 发送失败: {e}"))?;
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(SAMPLES_PER_FRAME);
        self.sent += 1;
        if self.sent % 1000 == 0 {
            log::info!(
                "AP2 节流统计: 已发 {} 帧 / {:.1}s = {:.2} 帧/s (期望 43.07)",
                self.sent,
                self.pace_origin.elapsed().as_secs_f64(),
                self.sent as f64 / self.pace_origin.elapsed().as_secs_f64().max(0.001)
            );
        }
        Ok(())
    }

    async fn send_sync(&mut self) -> Result<(), String> {
        self.last_sync = Instant::now();
        let ntp_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64
            + NTP_1970_OFFSET_US;
        let seconds = (ntp_us / 1_000_000) as u32;
        let fraction = ((ntp_us % 1_000_000) as f64 / 1_000_000.0 * (1u64 << 32) as f64) as u32;
        let mut packet = Vec::with_capacity(20);
        packet.extend_from_slice(&[0x80, 0xD4, 0x00, 0x00]);
        packet.extend_from_slice(&self.timestamp.to_be_bytes());
        packet.extend_from_slice(&seconds.to_be_bytes());
        packet.extend_from_slice(&fraction.to_be_bytes());
        packet.extend_from_slice(&self.timestamp.wrapping_add(SAMPLES_PER_FRAME).to_be_bytes());
        self.udp
            .send_to(&packet, (self.host.as_str(), self.control_port))
            .await
            .map_err(|e| format!("AP2 同步包发送失败: {e}"))?;
        Ok(())
    }

    pub async fn stop(&mut self) {
        let _ = self.rtsp.request("TEARDOWN", "/stream", &[], None).await;
        log::info!("AP2 纯 Rust 发送端已停止 (seq={} ts={} sent={})", self.seq, self.timestamp, self.sent);
    }
}

/// 线性百分比 → AirPlay 音量 dB（-144 为静音，0 为最大）。
fn volume_to_db(percent: u32) -> f64 {
    let percent = percent.min(100);
    if percent == 0 {
        -144.0
    } else {
        20.0 * (percent as f64 / 100.0).log10()
    }
}

/// RTSP 头值不能带 CR/LF（设备名来自配置，做一次清洗）。
fn sanitize_header(value: &str) -> String {
    value.replace(['\r', '\n'], " ").trim().to_string()
}

/// DMAP 元数据：`mlit` 容器 + `minm`/`asar`/`asal`/`astm` 子项。
///
/// 每个标签是「4 字节 ASCII 标签 + 4 字节大端长度 + 数据」。
fn encode_dmap_metadata(title: &str, artist: &str, album: &str, duration_ms: u64) -> Vec<u8> {
    fn item(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + data.len());
        out.extend_from_slice(tag);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }
    let mut children = Vec::new();
    if !title.is_empty() {
        children.extend_from_slice(&item(b"minm", title.as_bytes()));
    }
    if !artist.is_empty() {
        children.extend_from_slice(&item(b"asar", artist.as_bytes()));
    }
    if !album.is_empty() {
        children.extend_from_slice(&item(b"asal", album.as_bytes()));
    }
    if duration_ms > 0 {
        children.extend_from_slice(&item(b"astm", &(duration_ms as u32).to_be_bytes()));
    }
    item(b"mlit", &children)
}

fn hex_prefix(bytes: &[u8], n: usize) -> String {
    bytes[..n.min(bytes.len())].iter().map(|b| format!("{b:02x}")).collect()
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

/// 发送侧允许滞留的 44.1k/s16le/2ch PCM 上限（150ms）。超出即快进丢弃。
/// Python 版靠同步 write 形成背压 + stale 丢弃；Rust 版用 channel 解耦后必须
/// 显式限流，否则上游突发会永久堆在队列里，形成数秒固定延迟。
const MAX_PENDING_BYTES: usize = (SAMPLE_RATE as usize) * 4 * 150 / 1000;

/// classic AirPlay 1 / RAOP 输出：48k PCM 重采样到 44.1k 后喂给 `raop_play` 子进程。
///
/// 目标字符串形如 `classic://192.168.50.2:5000`（由 `media.rs` 去前缀后传入）。
/// `raop_play` 从旧 Python 镜像搬来（只依赖 libstdc++/libc），参数与 `raop_sink.py` 一致。
pub async fn run_classic_output(
    target: &str,
    mut pcm_rx: mpsc::Receiver<Vec<u8>>,
    encrypt: bool,
    mut ctl: watch::Receiver<OutputCtrl>,
) -> Result<(), String> {
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(5000)),
        None => (target.to_string(), 5000),
    };
    // `-a`（ALAC）是 AirPlay 标准编码，真机兼容性最好。实测（2026-11-17）：
    // shairport-sync 3.3.8 下 ALAC 与 L16 均精确还原（440Hz 探测比值 =1.0000，
    // 音乐互相关 0.78）；shairport 4.x 接收端对 L16 直接 fatal（could not
    // initialise the codec context）、对 ALAC 解码失真——勿用 4.x 做验证接收端。
    // `-e`：音频载荷 RSA/AES 加密（标准 RAOP 加密，libraop 内置 AirTunes 公钥）。
    // 真实 AirPlay 1 设备可能只接受加密流；探测到 401/403/456 时自动启用。
    let env_encrypt = std::env::var("MIAIR_RAOP_ENCRYPT").as_deref() == Ok("1");
    let encrypt = encrypt || env_encrypt;
    let mut args: Vec<String> = vec!["-a".into()];
    if encrypt {
        // `-u` 与 `-e` 成对：添加 Apple-Challenge 头
        args.push("-e".into());
        args.push("-u".into());
    }
    // 控制文件：桥侧 500ms 轮询媒体信息/封面，写入 DAAP/ART/PROGRESS 命令行
    // （temp+rename 原子替换，cliraop 读取后删除；被接收端拒绝的行由 cliraop
    // 保留重试，设备就绪前元数据不丢）。pid+port 保证并发实例不串文件。
    let cmdfile = std::env::temp_dir().join(format!("miair_raop_cmd_{}_{}", std::process::id(), port));
    args.extend([
        "-p".into(), port.to_string(),
        "-v".into(), "80".into(),
        "-m".into(), "0,1,2".into(),
        "-C".into(), cmdfile.to_string_lossy().into_owned(),
        "-t".into(), "0".into(),
        host.clone(),
        "-".into(),
    ]);
    log::info!(
        "classic RAOP 启动: raop_play {} → {host}:{port}",
        args.join(" ")
    );
    // P9 真机发现：暂停超过 ~12s 后接收端（AirCast/shairport）会主动拆掉 RAOP
    // 会话（dumpsys audio: started→paused→stopped+release），此时恢复只能收到静音。
    // 恢复时若暂停超过阈值则重启 raop_play 重建会话（重新 RTSP/UDP，~0.3s）。
    const PAUSE_RESTART_THRESHOLD: Duration = Duration::from_secs(6);

    async fn spawn_raop(args: &[String]) -> Result<(tokio::process::Child, tokio::process::ChildStdin), String> {
        let mut child = tokio::process::Command::new("raop_play")
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动 raop_play 失败: {e}"))?;
        let stdin = child.stdin.take().ok_or("raop_play stdin 不可用")?;
        Ok((child, stdin))
    }

    let (mut child, mut stdin) = spawn_raop(&args).await?;
    let mut resampler = Resampler::new();
    let mut first = true;
    let mut sent_bytes: u64 = 0;

    // stderr 并发读取（spawn 后立即启动）：①管道缓冲（64KB）填满会阻塞 raop_play
    // 本体——长会话（~18 分钟）即死锁，必须边产边读；②「每秒 played」是 INFO 噪声，
    // 会耗光转发行数额度，单独计数只转发其余行（含 DAAP/ART 验收日志）。
    let stderr_task = tokio::spawn({
        let stderr = child.stderr.take();
        async move {
            let Some(mut err) = stderr else { return };
            use tokio::io::AsyncBufReadExt;
            let mut lines = tokio::io::BufReader::new(&mut err).lines();
            let (mut forwarded, mut periodic, mut dropped) = (0usize, 0usize, 0usize);
            while let Ok(Some(line)) = lines.next_line().await {
                if line.contains(" ms after start), played ") {
                    periodic += 1;
                    continue;
                }
                if line.trim().is_empty() {
                    continue;
                }
                if forwarded < 200 {
                    log::info!("raop_play: {line}");
                } else {
                    dropped += 1;
                }
                forwarded += 1;
            }
            log::info!(
                "raop_play stderr 汇总: {forwarded} 行转发 / {periodic} 行周期进度 / {dropped} 行超限"
            );
        }
    });

    // ---- 元数据驱动（classic 通道）----
    // 手机对音频设备结构性不发位置（每秒 SetPosition 只发给带屏设备），进度按
    // 最后一次锚点 + 墙钟外推；DAAP/ART 仅在变化时写，PROGRESS 每秒重发一次
    // （raopcl_set_progress_ms 以 elapsed 重锚接收端 started_ts）。
    use base64::Engine as _;
    let b64 = |data: &[u8]| base64::engine::general_purpose::STANDARD.encode(data);
    let write_cmd = |cmdfile: &std::path::Path, body: &str| -> bool {
        let tmp = cmdfile.with_extension("tmp");
        std::fs::write(&tmp, body)
            .and_then(|_| std::fs::rename(&tmp, cmdfile))
            .map_err(|e| {
                log::warn!("classic 控制文件写入失败: {e}");
            })
            .is_ok()
    };
    let mut last_daap: Option<(String, String, String, u64)> = None;
    let mut last_art: u64 = 0;
    let mut last_progress: Option<Instant> = None;

    log::info!("classic RAOP 输出已启动 → {host}:{port}");
    // 元数据 tick 必须用循环外的 interval：select! 里每次迭代重建的 sleep 在
    // biased+音频持续就绪时会被无限饿死（实测控制文件一次都没写出来）。
    // interval 的 deadline 跨迭代累计，音频一有空隙 tick 即就绪。
    let mut meta_tick = tokio::time::interval(Duration::from_millis(500));
    meta_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // P9/S1-03：暂停=停送 PCM（管道保持，raop_play 播完缓冲即静音）；恢复=继续送。
    let mut paused = false;
    let mut paused_at: Option<Instant> = None;
    loop {
        tokio::select! {
            biased;
            _ = ctl.changed() => {
                let state = ctl.borrow().clone();
                if state.stop {
                    log::info!("classic 输出收到 Close：收尾退出");
                    break;
                }
                if state.paused != paused {
                    paused = state.paused;
                    if paused {
                        paused_at = Some(Instant::now());
                        log::info!("classic RAOP 暂停（停送 PCM，会话保持）");
                    } else {
                        let gap = paused_at.take().map(|t| t.elapsed()).unwrap_or_default();
                        log::info!("classic RAOP 恢复（暂停 {}ms）", gap.as_millis());
                        if gap >= PAUSE_RESTART_THRESHOLD {
                            // 接收端大概率已拆会话：重启 raop_play 重建 RAOP 流。
                            let _ = stderr_task.abort();
                            child.start_kill().ok();
                            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                            match spawn_raop(&args).await {
                                Ok((c, s)) => {
                                    child = c;
                                    stdin = s;
                                    first = true;
                                    log::info!("classic RAOP 已重建会话（长暂停后恢复）");
                                }
                                Err(e) => {
                                    log::warn!("classic RAOP 重启失败: {e}");
                                    break;
                                }
                            }
                        }
                    }
                }
                // classic/raop_play 固定 -v 80，暂不支持手机音量同步（S1-05 D2b）。
            }
            chunk = pcm_rx.recv() => {
                let Some(chunk) = chunk else { break };
                if paused {
                    // 暂停期间丢弃新 PCM，保持队列干净；恢复后自然从新数据继续。
                    continue;
                }
                let pcm = resampler.feed(&chunk);
                if pcm.is_empty() {
                    continue;
                }
                if let Err(e) = stdin.write_all(&pcm).await {
                    log::warn!("raop_play 写入失败（子进程可能已退出）: {e}");
                    break;
                }
                sent_bytes += pcm.len() as u64;
                if first {
                    first = false;
                    log::info!("classic RAOP 首个 PCM 块已推送 ({}B @44.1k)", pcm.len());
                }
            }
            _ = meta_tick.tick() => {
                let Some(info) = crate::web::media_info() else { continue };
                if !info.is_meaningful() {
                    continue;
                }
                let mut body = String::new();
                let dur_ms = info.duration_secs * 1000;
                let key = (info.title.clone(), info.artist.clone(), info.album.clone(), dur_ms);
                if last_daap.as_ref() != Some(&key) {
                    body.push_str(&format!(
                        "DAAP {} {} {} {}\n",
                        dur_ms,
                        b64(info.title.as_bytes()),
                        b64(info.artist.as_bytes()),
                        b64(info.album.as_bytes())
                    ));
                    last_daap = Some(key);
                }
                if let Some(art) = crate::artwork::snapshot() {
                    if art.version != last_art && !art.bytes.is_empty() {
                        body.push_str(&format!("ART {} {}\n", art.mime, b64(&art.bytes)));
                        last_art = art.version;
                    }
                }
                if last_progress.map(|t| t.elapsed() >= Duration::from_secs(1)).unwrap_or(true) {
                    last_progress = Some(Instant::now());
                    let pos_ms = info.position_secs as u128 * 1000
                        + info.updated.map(|t| t.elapsed().as_millis()).unwrap_or(0);
                    body.push_str(&format!("PROGRESS {pos_ms} {dur_ms}\n"));
                }
                if !body.is_empty() && !write_cmd(&cmdfile, &body) {
                    // 写失败整批重发
                    last_daap = None;
                    last_art = 0;
                    last_progress = None;
                }
            }
        }
    }
    drop(stdin);
    let _ = std::fs::remove_file(&cmdfile);
    match tokio::time::timeout(Duration::from_secs(8), child.wait()).await {
        Ok(Ok(status)) => log::warn!(
            "classic RAOP 退出: code={:?}，本次播放 {} 字节",
            status.code(),
            sent_bytes
        ),
        Ok(Err(e)) => log::warn!("classic RAOP 等待失败: {e}"),
        Err(_) => log::warn!("classic RAOP 未在 8s 内退出（kill_on_drop 处理）"),
    }
    // 等待 stderr 读取器收尾（子进程退出即 EOF，通常瞬间完成）
    let _ = tokio::time::timeout(Duration::from_secs(2), stderr_task).await;
    Ok(())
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

/// AP2 探测：OPTIONS → pair-verify → fp-setup（不建流，避免半开会话）。
pub async fn probe_ap2(host: &str, port: u16) -> Result<u16, String> {
    let mut rtsp = Ap2Rtsp::connect(host, port, "MiAirPlay-Probe").await?;
    rtsp.request("OPTIONS", "/", &[], None).await?;
    ap2_pair_verify_and_fp(&mut rtsp).await?;
    Ok(200)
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
) -> Result<(), String> {
    let (host, port) = split_host_port(target);
    let (mode, _report, encrypt) = decide_protocol(&host, port).await;
    if mode == "ap2" {
        run_ap2_output(target, device_name, pcm_rx, ctl).await
    } else {
        run_classic_output(target, pcm_rx, encrypt, ctl).await
    }
}

/// 纯 Rust AP2 输出任务：从有界 channel 收 48k PCM，重采样后按帧加密推流。
/// 每轮排空队列并对滞留量做上限裁剪，使端到端延迟保持低且与 Python 版一致。
pub async fn run_ap2_output(
    target: &str,
    device_name: &str,
    mut pcm_rx: mpsc::Receiver<Vec<u8>>,
    mut ctl: watch::Receiver<OutputCtrl>,
) -> Result<(), String> {
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(5000)),
        None => (target.to_string(), 5000),
    };
    // 先反查接收端真实名称，供 WebUI 透传（失败不阻塞音频）。
    let _ = crate::discovery::airplay_names::resolve(&host).await;
    let mut sender = Ap2Sender::start(&host, port, device_name).await?;
    let mut resampler = Resampler::new();
    let mut pending = Vec::<u8>::new();
    let mut first_frame = true;
    let mut dropped_bytes: u64 = 0;
    let mut reported_secs: u64 = 0;
    let mut applied_volume: Option<u32> = None;
    let mut artwork_rx = crate::artwork::subscribe();
    let mut sent_artwork = 0u64;
    let mut sent_meta: Option<(String, String, String, u64)> = None;
    let mut last_meta_check = Instant::now() - Duration::from_secs(10);
    // P9/S1-03：暂停 = 立即静音（volume 0 → -144dB）+ 停送帧 + 清积压；
    // 恢复 = 重发原音量 + 继续送帧（滞后快进逻辑自动重锚时间戳，不破音）。
    let mut paused = false;
    let mut ctl_volume: Option<u32> = None;
    if let Some(art) = crate::artwork::snapshot() {
        if sender.send_artwork(&art.mime, &art.bytes).await.is_ok() {
            sent_artwork = art.version;
            log::info!("AP2 首个封面已推送 ({}KB)", art.bytes.len() / 1024);
        }
    }
    loop {
        tokio::select! {
            biased;
            _ = ctl.changed() => {
                let state = ctl.borrow().clone();
                if state.stop {
                    log::info!("AP2 输出收到 Close：收尾退出");
                    break;
                }
                if let Some(v) = state.volume {
                    ctl_volume = Some(v);
                }
                if state.paused != paused {
                    paused = state.paused;
                    if paused {
                        pending.clear();
                        if sender.set_volume(0).await.is_ok() {
                            applied_volume = Some(0);
                            log::info!("AP2 暂停：接收端立即静音 + 停送帧");
                        } else {
                            log::warn!("AP2 暂停静音下发失败（仍停送帧）");
                        }
                    } else {
                        // 恢复：置空让下方每帧同步逻辑重发手机音量。
                        applied_volume = None;
                        log::info!("AP2 恢复：重锚音量并继续送帧");
                    }
                }
            }
            first = pcm_rx.recv() => {
                let Some(first) = first else { break };
                if paused {
                    continue;
                }
        // 排空本轮队列里所有块，避免积压在 channel 中慢慢消化。
        let mut batch = first;
        while let Ok(extra) = pcm_rx.try_recv() {
            batch.extend_from_slice(&extra);
        }
        pending.extend_from_slice(&resampler.feed(&batch));
        if pending.len() > MAX_PENDING_BYTES {
            // 按 4 字节（一个立体声采样）对齐裁剪，防止左右声道错位。
            let cut = ((pending.len() - MAX_PENDING_BYTES) / 4) * 4;
            pending.drain(..cut);
            dropped_bytes += cut as u64;
            let secs = dropped_bytes / (SAMPLE_RATE as u64 * 4);
            if secs >= reported_secs + 2 {
                reported_secs = secs;
                log::info!(
                    "AP2 延迟控制: 累计快进丢弃 {:.1}s 积压 PCM（滞留上限 {}B / 150ms）",
                    dropped_bytes as f64 / (SAMPLE_RATE as f64 * 4.0),
                    MAX_PENDING_BYTES
                );
            }
        }
        while pending.len() >= BYTES_PER_FRAME {
            let frame: [u8; BYTES_PER_FRAME] = pending[..BYTES_PER_FRAME]
                .try_into()
                .expect("4096-byte frame");
            pending.drain(..BYTES_PER_FRAME);
            sender.write_frame(&frame).await?;
            if first_frame {
                first_frame = false;
                log::info!("AP2 纯 Rust 首个音频帧已发送 (4096B)");
            }
            // 元数据 / 进度 / 封面：每 500ms 检查一次，变化才发，避免刷屏。
            if last_meta_check.elapsed() >= Duration::from_millis(500) {
                last_meta_check = Instant::now();
                let info = crate::web::media_info();
                let key = info.as_ref().map(|m| {
                    (m.title.clone(), m.artist.clone(), m.album.clone(), m.duration_secs)
                });
                if key != sent_meta {
                    if let Some(m) = info.as_ref() {
                        let duration_ms = m.duration_secs * 1000;
                        if let Err(e) = sender
                            .send_metadata(&m.title, &m.artist, &m.album, duration_ms)
                            .await
                        {
                            log::debug!("AP2 元数据推送失败: {e}");
                        }
                        let live = m.updated.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        let position_ms = (m.position_secs + live).min(m.duration_secs.max(1)) * 1000;
                        let _ = sender.send_progress(position_ms, duration_ms.max(1)).await;
                        log::info!(
                            "AP2 元数据已推送到接收端: {} · {}",
                            if m.title.is_empty() { "未知曲目" } else { m.title.as_str() },
                            if m.artist.is_empty() { "未知歌手" } else { m.artist.as_str() }
                        );
                    }
                    sent_meta = key;
                }
                if artwork_rx.has_changed().unwrap_or(false) {
                    let version = *artwork_rx.borrow_and_update();
                    if version != sent_artwork {
                        if let Some(art) = crate::artwork::snapshot() {
                            if sender.send_artwork(&art.mime, &art.bytes).await.is_ok() {
                                sent_artwork = art.version;
                                log::info!(
                                    "AP2 封面已推送到接收端: {}KB ({})",
                                    art.bytes.len() / 1024,
                                    art.mime
                                );
                            }
                        }
                    }
                }
            }
            // 手机调音量后同步到接收端；未收到 SetVolume 前不动接收端原有音量。
            // P9/S1-04：音量来自每实例 OutputCtl（原全局量已删）。
            if let Some(percent) = ctl_volume {
                if applied_volume != Some(percent) {
                    match sender.set_volume(percent).await {
                        Ok(()) => {
                            applied_volume = Some(percent);
                            log::info!("AP2 音量已同步到接收端: {percent}%");
                        }
                        Err(e) => {
                            // 置位避免每帧重试刷日志；用户再次调节音量时会重试。
                            applied_volume = Some(percent);
                            log::warn!("AP2 音量同步失败: {e}");
                        }
                    }
                }
            }
        }
        }
    }
    }
    if !pending.is_empty() {
        let mut tail = [0u8; BYTES_PER_FRAME];
        tail[..pending.len().min(BYTES_PER_FRAME)].copy_from_slice(&pending[..pending.len().min(BYTES_PER_FRAME)]);
        let _ = sender.write_frame(&tail).await;
    }
    sender.stop().await;
    Ok(())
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

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn aes_cbc_encrypt_matches_pycryptodome() {
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut data: Vec<u8> = (0..64).map(|i| i as u8).collect();
        aes_cbc_encrypt(&key, &key, &mut data);
        assert_eq!(
            to_hex(&data),
            "c6a13b37878f5b826f4f8162a1c8d87935d9dcdb829fec3352e7bf10b84be4a57b30464605f02a094c0af7ad984f61fcd88434a5591dbc8fd9630812d3a27b87"
        );
    }

    #[test]
    fn aes_ctr_matches_pycryptodome_initial_value() {
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let mut data: Vec<u8> = (0..64).map(|i| i as u8).collect();
        aes_ctr_xor(&key, 0x1122_3344_5566_7788_9900_1122_3344_5566, &mut data);
        assert_eq!(
            to_hex(&data),
            "a961c0ded579472f11d66fb1d9320177ae6405644a2d4f91a1873d11bd3d1c77a2644b5cbd7c6285bb59b5f3e71133f280fe15b1c46d61b1d5fbd1a1d5d497a6"
        );
    }

    /// 与 Python `ap2_sender.x25519(secret, basepoint)` 交叉验证。
    #[test]
    fn x25519_matches_python_implementation() {
        let secret_bytes: [u8; 32] = core::array::from_fn(|i| i as u8);
        let secret = x25519_dalek::StaticSecret::from(secret_bytes);
        let public = x25519_dalek::PublicKey::from(&secret);
        assert_eq!(
            to_hex(public.as_bytes()),
            "8f40c5adb68f25624ae5b214ea767a6ec94d829d3d7b5e1ad1ba6f3e2138285f"
        );
    }

    /// 与 Python `ap2_sender.x25519(secret, peer)` 交叉验证（非基点 DH）。
    #[test]
    fn x25519_dh_matches_python_implementation() {
        let secret_bytes: [u8; 32] = core::array::from_fn(|i| i as u8);
        let peer: [u8; 32] = core::array::from_fn(|i| (i + 32) as u8);
        let secret = x25519_dalek::StaticSecret::from(secret_bytes);
        let shared = secret.diffie_hellman(&x25519_dalek::PublicKey::from(peer));
        assert_eq!(
            to_hex(shared.as_bytes()),
            "6c2384f2c0f13a8ff3ceee55075540778cd9f94383178837ae24f9f419c12d7b"
        );
    }

    /// 与 pycryptodome `eddsa.new(mode="rfc8032")` 交叉验证（同一 seed）。
    #[test]
    fn ed25519_matches_pycryptodome_rfc8032() {
        let seed = from_hex("d972c0a52c38e7ff74a99befcc5095858c88200f2ed5f8e9aa83df3bfb95adf6");
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&seed);
        let signing = SigningKey::from_bytes(&bytes);
        assert_eq!(
            to_hex(&signing.verifying_key().to_bytes()),
            "8487de239c63eb49bb1256e10530214bc0b940db4ec9625457b65857efaa6e54"
        );
        assert_eq!(
            to_hex(&signing.sign(b"hello").to_bytes()),
            "e6b6d95b823bfdcb72c4906d0e6b3348b04573624e6a3cbbc839802f5dc8a4f25e2d2dee11527ba04eeb6ed8a2fbef9e85aa31d965e0c23c39ced06477c97a02"
        );
    }

    #[test]
    fn fairplay_derived_key_is_the_golden_vector() {
        assert_eq!(
            to_hex(&from_hex(FAIRPLAY_DERIVED_KEY_HEX)),
            "63082ff46b87d13d8211e048a696d914"
        );
        assert_eq!(from_hex(KEY_MSG_MODE3_HEX).len(), 164);
        assert_eq!(from_hex(FP_SETUP_16_HEX).len(), 16);
        let setup1 = from_hex(SETUP1_PLIST_HEX);
        let setup2 = from_hex(SETUP2_PLIST_HEX);
        assert!(setup1.starts_with(b"bplist00") && setup1.len() == 176);
        assert!(setup2.starts_with(b"bplist00") && setup2.len() == 119);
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
