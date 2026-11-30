//! MiPlay WFD 媒体层（移植自 `src/miair_play/miplay/media.py`）。
//!
//! 链路：RTSP 交错帧（`$`|channel|u16 BE len）→ RTP(PT=33) → MPEG-TS →
//! `TsDecryptor` 逐 PES 解密前缀 → ffmpeg(AAC→s16le 48k/2ch) → WAV + 峰值日志。
//!
//! 硬事实（真机验证）：音频 PID 0x1100、PES IV 必须按 `pes[7]` 标志位跳可选头，
//! CBC 整段 elementary 前缀一次解完；`streamIV` 是持久状态，私有 IV 会覆盖。

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes128;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};

pub const MEDIA_MAGIC: u8 = 0x24;
pub const MEDIA_HEADER_SIZE: usize = 4;
pub const MAX_MEDIA_PAYLOAD: usize = 0xFFFF;
pub const RTP_HEADER_SIZE: usize = 12;
pub const RTP_MPEGTS_PAYLOAD_TYPE: u8 = 33;
pub const MPEGTS_PACKET_SIZE: usize = 188;
pub const AUDIO_PID: u16 = 0x1100;
pub const TS_SYNC_BYTE: u8 = 0x47;
pub const ENCRYPT_PREFIX: usize = 256;
pub const AES_BLOCK_LEN: usize = 16;
pub const PCM_READ_SIZE: usize = 48_000 * 2 * 2 / 50;

/// PCM → 输出任务的队列上限。每块 PCM_READ_SIZE=3840B=20ms(48k)，300 块 = 6s。
///
/// 历史教训（2026-11-29 真机「很卡顿」）：曾设 24（480ms）——平板经 WiFi 以
/// 突发形态送 TS，任何 >480ms 的突发都会把队列打满；泵 `try_send` 满则丢
/// **新**块，造成周期性内容空洞。而 PCM 捕获 WAV 写在丢弃点之前，速率看似
/// 正常、极具迷惑性。改 300：吸收真实网络突发，端到端延迟上限被容量封顶
/// （突发耗尽后队列自然回落），sink 场景连续性 > 低延迟。
const AP2_QUEUE_CAPACITY: usize = 300;
static FULL_DROPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

type MediaResult<T> = Result<T, String>;

/// RTSP 交错帧拆包。真机实测为 `$`+channel+u16BE（CastFabric 曾误用 24 位）。
/// P9/S2-03：新增首帧双格式探测——若 u16 解读失败而 `$`+24bitBE 长度能对上
/// 下一帧头，则切换 24bit 模式（报告 04 §6.8 口径），此后锁定不再反复猜。
#[derive(Debug, Default)]
pub struct MediaFrameBuffer {
    buffer: Vec<u8>,
    maximum: usize,
    /// None=未定（首帧探测）；Some(true)=u16+channel（真机口径）；Some(false)=24bit。
    format_u16: Option<bool>,
}

impl MediaFrameBuffer {
    pub fn new() -> Self {
        Self { buffer: Vec::new(), maximum: MAX_MEDIA_PAYLOAD, format_u16: None }
    }

    /// 对当前头部猜测一种格式，返回 (frame_total_len, channel)。两种格式头部都是
    /// 4B：u16 口径=`$`+channel+u16BE(len)；24bit 口径=`$`+u24BE(len)。
    /// 只有当完整帧可用且下一字节是 `$`（或缓冲耗尽）时才算确认，避免误判。
    fn probe(&self) -> Option<(usize, u8, bool)> {
        let buf = &self.buffer;
        if buf.len() < MEDIA_HEADER_SIZE || buf[0] != MEDIA_MAGIC {
            return None;
        }
        // 候选 A：channel+u16（真机口径，优先）。
        let len16 = u16::from_be_bytes([buf[2], buf[3]]) as usize;
        let total16 = MEDIA_HEADER_SIZE + len16;
        if len16 > 0 && len16 <= self.maximum {
            let confirmed = buf.len() == total16
                || (buf.len() > total16 && buf[total16] == MEDIA_MAGIC);
            if confirmed {
                return Some((total16, buf[1], true));
            }
        }
        // 候选 B：24bit 长度（报告口径）。
        let len24 = ((buf[1] as usize) << 16) | ((buf[2] as usize) << 8) | buf[3] as usize;
        let total24 = MEDIA_HEADER_SIZE + len24;
        if len24 > 0 && len24 <= self.maximum {
            let confirmed = buf.len() == total24
                || (buf.len() > total24 && buf[total24] == MEDIA_MAGIC);
            if confirmed {
                return Some((total24, 0, false));
            }
        }
        None
    }

    pub fn feed(&mut self, data: &[u8]) -> MediaResult<Vec<Vec<u8>>> {
        self.buffer.extend_from_slice(data);
        let mut frames = Vec::new();
        loop {
            if self.buffer.len() < MEDIA_HEADER_SIZE {
                break;
            }
            if self.buffer[0] != MEDIA_MAGIC {
                self.buffer.clear();
                return Err("invalid media-frame magic".into());
            }
            // 已锁定格式：按锁定口径拆（与旧行为完全一致）。
            let (frame_length, channel) = if let Some(use16) = self.format_u16 {
                let (length, ch) = if use16 {
                    (u16::from_be_bytes([self.buffer[2], self.buffer[3]]) as usize, self.buffer[1])
                } else {
                    let l = ((self.buffer[1] as usize) << 16)
                        | ((self.buffer[2] as usize) << 8)
                        | self.buffer[3] as usize;
                    (l, 0u8)
                };
                if length == 0 || length > self.maximum {
                    self.buffer.clear();
                    return Err("media payload length exceeds safety limit".into());
                }
                (MEDIA_HEADER_SIZE + length, ch)
            } else {
                // 未定：先探测；探测不出来则等更多数据。
                match self.probe() {
                    Some((total, ch, use16)) => {
                        self.format_u16 = Some(use16);
                        if !use16 {
                            log::info!("媒体分帧检测为 24-bit 长度格式（非真机 u16 口径）");
                        }
                        (total, ch)
                    }
                    None => {
                        // 两种口径都判不出：若三种长度字节全零则肯定非法
                        // （保持旧严格报错语义，单测依赖）；否则等更多数据再探。
                        if self.buffer[1] == 0 && self.buffer[2] == 0 && self.buffer[3] == 0 {
                            self.buffer.clear();
                            return Err("media payload length exceeds safety limit".into());
                        }
                        break;
                    }
                }
            };
            if self.buffer.len() < frame_length {
                break;
            }
            if channel == 0 {
                frames.push(self.buffer[MEDIA_HEADER_SIZE..frame_length].to_vec());
            }
            self.buffer.drain(..frame_length);
        }
        Ok(frames)
    }
}

pub fn validate_transport_stream(payload: &[u8]) -> MediaResult<()> {
    if payload.is_empty() || payload.len() % MPEGTS_PACKET_SIZE != 0 {
        return Err("MPEG-TS payload must contain complete 188-byte packets".into());
    }
    for off in (0..payload.len()).step_by(MPEGTS_PACKET_SIZE) {
        if payload[off] != TS_SYNC_BYTE {
            return Err("MPEG-TS sync byte is missing".into());
        }
    }
    Ok(())
}

pub fn decode_rtp_mpegts(packet: &[u8]) -> MediaResult<Vec<u8>> {
    if packet.len() < RTP_HEADER_SIZE + MPEGTS_PACKET_SIZE {
        return Err("RTP packet is truncated".into());
    }
    if packet[0] != 0x80 {
        return Err("unsupported RTP header flags".into());
    }
    let payload_type = packet[1] & 0x7F;
    if payload_type != RTP_MPEGTS_PAYLOAD_TYPE {
        return Err(format!("unsupported RTP payload type {payload_type}"));
    }
    let ts = packet[RTP_HEADER_SIZE..].to_vec();
    validate_transport_stream(&ts)?;
    Ok(ts)
}

fn is_adts(data: &[u8]) -> bool {
    data.len() >= 7 && data[0] == 0xFF && (data[1] & 0xF6) == 0xF0
}

/// 按 PES 可选头布局定位私有数据 IV（FusionPlay `pes_private_data_iv`）。
fn pes_private_data_iv(pes: &[u8], payload_offset: usize) -> Option<[u8; 16]> {
    if pes.len() < 9 || payload_offset > pes.len() {
        return None;
    }
    let flags = pes[7];
    if flags & 0x01 == 0 {
        return None;
    }
    let mut cursor = 9usize;
    if flags & 0x80 != 0 {
        cursor += 5;
        if flags & 0xC0 == 0xC0 {
            cursor += 5;
        }
    }
    if flags & 0x20 != 0 {
        cursor += 6;
    }
    if flags & 0x10 != 0 {
        cursor += 3;
    }
    if cursor + 17 > payload_offset || cursor >= pes.len() {
        return None;
    }
    if pes[cursor] & 0x80 == 0 {
        return None;
    }
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&pes[cursor + 1..cursor + 17]);
    Some(iv)
}

fn aes128_cbc_decrypt(key: &[u8], iv: &[u8; 16], ciphertext: &[u8]) -> MediaResult<Vec<u8>> {
    if key.len() != 16 || ciphertext.len() % 16 != 0 {
        return Err("AES-128-CBC input is misaligned".into());
    }
    let cipher = Aes128::new_from_slice(key).map_err(|e| e.to_string())?;
    let mut prev = *iv;
    let mut plain = Vec::with_capacity(ciphertext.len());
    for chunk in ciphertext.chunks_exact(16) {
        let mut block = *aes::Block::from_slice(chunk);
        let saved = block;
        cipher.decrypt_block(&mut block);
        for i in 0..16 {
            block[i] ^= prev[i];
        }
        prev = saved.into();
        plain.extend_from_slice(&block);
    }
    Ok(plain)
}

#[derive(Debug, Default, Clone)]
pub struct DecryptorStats {
    pub pes_completed: u64,
    pub pes_skipped_adts: u64,
    pub pes_no_iv: u64,
    pub decrypted_prefixes: u64,
}

/// 一个 span 记录 PES 载荷在某个解密输出 buffer 中的落点。
/// `live=false` 表示属于上一次 decrypt 调用（数据已交给 ffmpeg，无法回写），
/// 与 Python 实现行为等价。
#[derive(Debug, Clone, Copy)]
struct PesSpan {
    pos: usize,
    len: usize,
    out_offset: usize,
    live: bool,
}

pub struct TsDecryptor {
    key: Option<Vec<u8>>,
    initial_iv: Option<Vec<u8>>,
    stream_iv: [u8; 16],
    have_iv: bool,
    pes: Vec<u8>,
    spans: Vec<PesSpan>,
    /// 尚未解密完成的音频 PES 对应的整 TS 包（188B 对齐），扣下不发 ffmpeg，
    /// 下一次 decrypt() 调用时 prepend 到输入开头再处理。
    ///
    /// P13 真机教训（2026-11-29）：音频 PES 加密前缀（ENCRYPT_PREFIX=256B，
    /// 含 AAC 帧头）必须整体解密；若 PES 跨 decrypt() 调用（跨 RTP 帧），
    /// 旧逻辑里前缀字节会在上一个调用中被原样（加密态）写给 ffmpeg
    /// （live=false 的 span 无法回写），导致 ~9-20% 的 AAC 帧解不出 →
    /// 内容缺口 → 接收端周期性饥饿（听感"丢拍"）。实测 straddle 率 20%
    /// （wfd5.pcap 2776 个音频 PES 中 555 个跨帧）。扣下不完整的 PES
    /// 让它整包解密，代价是最多延迟一个 RTP 帧（~24ms）。
    pending_ts: Vec<u8>,
    pub stats: DecryptorStats,
}

impl TsDecryptor {
    pub fn new(key: Option<Vec<u8>>, initial_iv: Option<Vec<u8>>) -> Self {
        Self {
            key,
            initial_iv,
            stream_iv: [0u8; 16],
            have_iv: false,
            pes: Vec::new(),
            spans: Vec::new(),
            pending_ts: Vec::new(),
            stats: DecryptorStats::default(),
        }
    }

    pub fn reset(&mut self) {
        self.pes.clear();
        self.spans.clear();
        self.have_iv = false;
        self.pending_ts.clear();
    }

    pub fn decrypt(&mut self, data: &[u8]) -> MediaResult<Vec<u8>> {
        let Some(key) = self.key.clone() else {
            return Ok(data.to_vec());
        };
        if !self.have_iv {
            if let Some(initial) = &self.initial_iv {
                let mut iv = [0u8; 16];
                let n = initial.len().min(16);
                iv[..n].copy_from_slice(&initial[..n]);
                self.stream_iv = iv;
                self.have_iv = true;
            }
        }
        // 上一次调用扣下的不完整 PES TS 包接在本次输入开头（188B 对齐保持）。
        let mut input = std::mem::take(&mut self.pending_ts);
        input.extend_from_slice(data);
        let mut out = input;
        for span in &mut self.spans {
            span.live = false;
        }
        let mut pos_in_pes = self.pes.len();
        // 当前累积中音频 PES 的第一个 TS 包在 out 里的字节偏移。
        // 若调用开始时已有未完成 PES（pending_ts 前置），它从 0 开始。
        let mut pes_start_off = 0usize;

        for off in (0..out.len().saturating_sub(MPEGTS_PACKET_SIZE - 1)).step_by(MPEGTS_PACKET_SIZE) {
            let pkt = &out[off..off + MPEGTS_PACKET_SIZE];
            if pkt[0] != TS_SYNC_BYTE {
                continue;
            }
            let pid = ((pkt[1] as u16 & 0x1F) << 8) | pkt[2] as u16;
            if pid != AUDIO_PID {
                continue;
            }
            let afc = (pkt[3] >> 4) & 0x03;
            if afc == 0 || afc == 2 {
                continue;
            }
            let pay_off = 4 + if afc == 3 { 1 + pkt[4] as usize } else { 0 };
            if pay_off >= MPEGTS_PACKET_SIZE {
                continue;
            }
            let pusi = pkt[1] & 0x40 != 0;
            if pusi {
                self.finish_pes(&key, &mut out)?;
                self.pes.clear();
                self.spans.clear();
                pos_in_pes = 0;
                pes_start_off = off;
            }
            let n = MPEGTS_PACKET_SIZE - pay_off;
            self.spans.push(PesSpan { pos: pos_in_pes, len: n, out_offset: off + pay_off, live: true });
            pos_in_pes += n;
            self.pes.extend_from_slice(&out[off + pay_off..off + MPEGTS_PACKET_SIZE]);
        }
        let completed = self.finish_pes(&key, &mut out)?;
        // PES 没在本调用内完成 → 扣下它的全部 TS 包（从 pes_start_off 到末尾），
        // 下次调用前置到输入开头重新解析。这样加密前缀（ENCRYPT_PREFIX）永远
        // 与 PES 完成处在同一次调用里，finish_pes 的写回能覆盖它。
        // 代价：该 PES 到达 ffmpeg 最多延迟一个 RTP 帧（~24ms）。
        if !completed && !self.pes.is_empty() {
            let hold_len = out.len() - pes_start_off;
            if hold_len % MPEGTS_PACKET_SIZE == 0 {
                self.pending_ts = out[pes_start_off..].to_vec();
                out.truncate(pes_start_off);
                // PES 字节整体都在 pending_ts 里，下次从头重新解析，避免重复累积。
                self.pes.clear();
                self.spans.clear();
            } else {
                // 防御：输入未按 188B 对齐时退回旧行为（转发未解密前缀），
                // 避免 pending_ts 破坏后续调用的包对齐。
                log::debug!("TS 解密: 输入未按 188B 对齐（尾差 {}B），跳过 PES 扣留", hold_len % MPEGTS_PACKET_SIZE);
            }
        }
        Ok(out)
    }

    /// 尝试完成当前累积的音频 PES：加密前缀解密并写回 `out` 中本调用新增的
    /// TS 包位置（`span.live`）。返回 true 表示 PES 已被完整处理（此时
    /// pes/spans 已清空）；false 表示 PES 不完整或无法处理，调用方据此决定
    /// 是否把未完成部分扣留到下一次调用。
    fn finish_pes(&mut self, key: &[u8], out: &mut [u8]) -> MediaResult<bool> {
        if self.pes.len() < 9 || self.pes[..4] != [0x00, 0x00, 0x01, 0xC0] {
            // 不是合法音频 PES 头：丢弃累积，避免无界增长。
            if !self.pes.is_empty() {
                self.pes.clear();
                self.spans.clear();
            }
            return Ok(false);
        }
        let declared = ((self.pes[4] as usize) << 8) | self.pes[5] as usize;
        if declared > 0 && self.pes.len() < declared + 6 {
            return Ok(false); // 未收齐：保留累积，调用方扣留重试。
        }
        let payload_offset = 9 + self.pes[8] as usize;
        if payload_offset >= self.pes.len() {
            self.pes.clear();
            self.spans.clear();
            return Ok(false);
        }
        self.stats.pes_completed += 1;
        // 无论后续是否解密，这个 PES 都已消费完毕，清空避免下一个 pusi 时重复处理。
        // take 走所有权；spans 要留给下面的写回循环用，一并取出。
        let pes_full = std::mem::take(&mut self.pes);
        let spans = std::mem::take(&mut self.spans);
        let elementary = pes_full[payload_offset..].to_vec();
        if is_adts(&elementary) {
            self.stats.pes_skipped_adts += 1;
            return Ok(true);
        }
        if let Some(iv) = pes_private_data_iv(&pes_full, payload_offset) {
            self.stream_iv = iv;
            self.have_iv = true;
        } else if !self.have_iv {
            self.stats.pes_no_iv += 1;
            return Ok(true);
        }
        let enc_len = elementary.len().min(ENCRYPT_PREFIX) / AES_BLOCK_LEN * AES_BLOCK_LEN;
        if enc_len == 0 {
            return Ok(true);
        }
        let plain = aes128_cbc_decrypt(key, &self.stream_iv, &elementary[..enc_len])?;
        for span in spans {
            let seg_end = span.pos + span.len;
            let lo = span.pos.max(payload_offset);
            let hi = seg_end.min(payload_offset + enc_len);
            if hi > lo && span.live {
                let dst = span.out_offset + (lo - span.pos);
                let src = lo - payload_offset;
                let count = hi - lo;
                if dst + count <= out.len() && src + count <= plain.len() {
                    out[dst..dst + count].copy_from_slice(&plain[src..src + count]);
                }
            }
        }
        self.stats.decrypted_prefixes += 1;
        Ok(true)
    }
}

fn write_wav_header(file: &mut File, data_bytes: u32) -> std::io::Result<()> {
    let channels: u16 = 2;
    let sample_rate: u32 = 48_000;
    let bits: u16 = 16;
    let block_align = channels * bits / 8;
    let byte_rate = sample_rate * block_align as u32;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&sample_rate.to_le_bytes());
    h.extend_from_slice(&byte_rate.to_le_bytes());
    h.extend_from_slice(&block_align.to_le_bytes());
    h.extend_from_slice(&bits.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_bytes.to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&h)?;
    file.flush()
}

/// 清理调试产物：只保留最新的 `keep` 个 PCM 捕获 WAV。
///
/// P13 真机教训（2026-11-30）：/tmp tmpfs 只有 1.9G，capture-*.wav 以
/// ~176KB/s 累积，27 个文件就吃满整个 tmpfs → 后续所有会话在捕获头
/// 写入时 ENOSPC 秒死（「很难建立连接」）。必须在每次会话启动时主动
/// 收敛到有限数量。
fn prune_old_captures(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut caps: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("capture-") && n.ends_with(".wav"))
                .unwrap_or(false)
        })
        .filter_map(|p| {
            let meta = std::fs::metadata(&p).ok()?;
            let modified = meta.modified().ok()?;
            Some((modified, p))
        })
        .collect();
    if caps.len() <= keep {
        return;
    }
    caps.sort();
    let to_remove = caps.len() - keep;
    for (_, path) in caps.iter().take(to_remove) {
        if std::fs::remove_file(path).is_ok() {
            log::debug!("已清理旧 PCM 捕获: {}", path.display());
        }
    }
}

fn peak_of_pcm(chunk: &[u8]) -> i32 {
    let mut peak = 0i32;
    for pair in chunk.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as i32;
        peak = peak.max(sample.abs());
    }
    peak
}

const TS_PROBE_LIMIT: u64 = 512 * 1024;

fn probe_append(path: &str, data: &[u8]) {
    let used = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if used >= TS_PROBE_LIMIT {
        return;
    }
    let allowed = (TS_PROBE_LIMIT - used) as usize;
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(&data[..data.len().min(allowed)]);
    }
}

pub struct FfmpegDecoder {
    stdin: Option<ChildStdin>,
    child: Child,
    pcm_task: Option<tokio::task::JoinHandle<()>>,
    /// P4 纯 Rust：AP2 发送任务（由 MIAIR_AP2_TARGET 启用）。
    ap2_task: Option<tokio::task::JoinHandle<()>>,
    pub wav_path: PathBuf,
    first_input: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
    ts_probe: bool,
}

impl FfmpegDecoder {
    pub async fn start(
        ffmpeg: &str,
        ts_probe: bool,
        ap2_target: Option<&str>,
        speaker_name: &str,
        dacp_id: Option<String>,
        output_ctl: tokio::sync::watch::Receiver<crate::audio::OutputCtrl>,
        // P13 多设备同步：组时间线成员；`Some` 时首个音频块按组截止时刻释放。
        group: Option<crate::miplay::group::GroupMember>,
    ) -> MediaResult<Self> {
        let mut child = Command::new(ffmpeg)
            .args([
                "-hide_banner", "-loglevel", "error",
                "-f", "mpegts",
                "-flags", "low_delay", "-probesize", "4096", "-analyzeduration", "0",
                "-fflags", "+nobuffer", "-max_delay", "0",
                "-i", "pipe:0",
                "-vn", "-acodec", "pcm_s16le", "-ar", "48000", "-ac", "2",
                "-f", "s16le", "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("启动 ffmpeg 失败: {e}"))?;

        let stdin = child.stdin.take().ok_or("ffmpeg stdin 不可用")?;
        let mut stdout = child.stdout.take().ok_or("ffmpeg stdout 不可用")?;
        let mut stderr = child.stderr.take().ok_or("ffmpeg stderr 不可用")?;

        let epoch_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let _ = std::fs::create_dir_all("/data");
        // P13 真机教训（2026-11-30）：PCM 捕获是调试产物，/tmp tmpfs 只有
        // 1.9G。反复投送会以 ~176KB/s 累积 capture-*.wav，塞满后新会话的
        // 捕获头写入 ENOSPC → 媒体会话秒死（现象即「很难建立连接」，且
        // 与音频链路无关）。①启动时清理旧捕获，只保留最新 5 个；
        // ②捕获文件创建失败不再致命——置 None 走无捕获路径，音频照常。
        prune_old_captures(Path::new("/data"), 5);
        let wav_path = PathBuf::from(format!("/data/capture-{epoch_ms}.wav"));
        let mut wav: Option<File> = match File::create(&wav_path) {
            Ok(mut f) => match f.write_all(&[0u8; 44]) {
                Ok(()) => Some(f),
                Err(e) => {
                    log::warn!("PCM 捕获头写入失败（本次不落盘，音频不受影响）: {e}");
                    let _ = std::fs::remove_file(&wav_path);
                    None
                }
            },
            Err(e) => {
                log::warn!("PCM 捕获文件创建失败（本次不落盘，音频不受影响）: {e}");
                None
            }
        };
        if wav.is_some() {
            log::info!("MiPlay PCM 捕获文件: {}", wav_path.display());
        }

        // P4 音频输出：解码后的 48k PCM 通过 channel 交给纯 Rust AP2 发送任务
        // （进程内重采样 44.1k + 假 FairPlay 加密 + UDP）。未设置 MIAIR_AP2_TARGET
        // 时只落 WAV（P3 行为不变）。
        // 队列必须有界：无界 channel 会把上游突发全部堆起来，按 43.07 帧/s
        // 实时消化，形成几秒固定延迟。AP2 任务会排空队列并只保留最新一段。
        // 输出任务是否启用启动预缓冲：按组内当前成员数判断——多成员组是
        // 首帧对齐开环同步，单独给 classic 成员加启动延迟会破坏组内对齐，
        // 故仅单成员会话预缓冲（WFD 会话在媒体流到达前已全部 join）。
        let prebuffer = group
            .as_ref()
            .map(|m| crate::miplay::group::member_count(&m.key) <= 1)
            .unwrap_or(true);
        let mut ap2_tx: Option<tokio::sync::mpsc::Sender<Vec<u8>>> = None;
        let mut ap2_task: Option<tokio::task::JoinHandle<()>> = None;
        if let Some(target) = ap2_target {
            let target = target.to_string();
            let task_target = target.clone();
            let task_name = speaker_name.to_string();
            let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(AP2_QUEUE_CAPACITY);
            ap2_tx = Some(tx);
            // `auto://host:port` → 每次实测选协议；`classic://` → RAOP；其余 → 纯 Rust AP2。
            if let Some(rest) = target.strip_prefix("auto://") {
                let auto_target = rest.to_string();
                let log_target = auto_target.clone();
                let ctl = output_ctl.clone();
                ap2_task = Some(tokio::spawn(async move {
                    if let Err(e) = crate::audio::run_auto_output(&auto_target, &task_name, rx, ctl, prebuffer).await {
                        log::warn!("自动协议输出结束: {e}");
                    }
                }));
                log::info!("MiPlay 自动协议输出（先实测）→ {log_target}");
            } else if let Some(rest) = target.strip_prefix("classic://") {
                let classic_target = rest.to_string();
                let ctl = output_ctl.clone();
                let dacp_id = dacp_id.clone();
                ap2_task = Some(tokio::spawn(async move {
                    if let Err(e) = crate::audio::run_classic_output(&classic_target, rx, false, dacp_id, ctl, prebuffer).await {
                        log::warn!("classic RAOP 输出结束: {e}");
                    }
                }));
                log::info!("MiPlay classic RAOP 输出已启动 → {rest}");
            } else if let Some(rest) = target.strip_prefix("ap2://") {
                let ap2_target = rest.to_string();
                let ctl = output_ctl.clone();
                ap2_task = Some(tokio::spawn(async move {
                    if let Err(e) = crate::audio::run_ap2_output(&ap2_target, &task_name, rx, ctl).await {
                        log::warn!("AP2 纯 Rust 输出结束: {e}");
                    }
                }));
                log::info!("MiPlay AP2 音频输出(纯 Rust)已启动 → {rest}");
            } else if let Some(rest) = target.strip_prefix("ap2std://") {
                // P12 标准 AP2 audio-only（D1=B；feature ap2_std 门控）。
                #[cfg(feature = "ap2_std")]
                {
                    let std_target = rest.to_string();
                    let name = task_name.clone();
                    let ctl = output_ctl.clone();
                    ap2_task = Some(tokio::spawn(async move {
                        if let Err(e) = crate::audio::ap2_std::output::run_native_ap2_std(
                            &std_target, &name, rx, ctl,
                        ).await {
                            log::warn!("标准 AP2 输出结束: {e}");
                        }
                    }));
                    log::info!("MiPlay 标准 AP2 audio-only 输出已启动 → {rest}");
                }
                #[cfg(not(feature = "ap2_std"))]
                {
                    let _ = (rest, &task_name, &output_ctl, &rx);
                    log::warn!("ap2std:// 目标需要 ap2_std feature（当前构建未启用）");
                }
            } else {
                let ctl = output_ctl.clone();
                ap2_task = Some(tokio::spawn(async move {
                    if let Err(e) = crate::audio::run_ap2_output(&task_target, &task_name, rx, ctl).await {
                        log::warn!("AP2 纯 Rust 输出结束: {e}");
                    }
                }));
                log::info!("MiPlay AP2 音频输出(纯 Rust)已启动 → {target}");
            }
        }

        let first_input_shared = std::sync::Arc::new(std::sync::Mutex::new(None::<Instant>));
        let task_first_input = first_input_shared.clone();
        // P13：组时间线成员（首个 PCM 块按组截止时刻释放后即置 None）。
        let mut group_gate = group;
        let pcm_task = tokio::spawn(async move {
            let mut ap2_tx = ap2_tx;
            let mut buf = vec![0u8; PCM_READ_SIZE];
            let mut first_pcm: Option<Instant> = None;
            let mut audible_reported = false;
            let mut data_bytes: u32 = 0;
            let task_start = Instant::now();
            loop {
                match stdout.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        let input_start = {
                            let guard = task_first_input.lock().ok();
                            guard.and_then(|g| *g).unwrap_or(task_start)
                        };
                        if first_pcm.is_none() {
                            first_pcm = Some(Instant::now());
                            log::info!(
                                "MiPlay FFmpeg 首个 PCM: MPEG-TS 输入后 {}ms",
                                input_start.elapsed().as_millis()
                            );
                        }
                        if !audible_reported {
                            let peak = peak_of_pcm(chunk);
                            if peak >= 128 {
                                audible_reported = true;
                                crate::web::report_peak(peak);
                                crate::web::emit(
                                    "success",
                                    "检测到非静音 PCM",
                                    &format!("输入后 {}ms，peak={}", input_start.elapsed().as_millis(), peak),
                                );
                                log::info!(
                                    "MiPlay 检测到非静音 PCM: 输入后 {}ms, peak={}",
                                    input_start.elapsed().as_millis(),
                                    peak
                                );
                            }
                        }
                        // 「停止捕获」只影响落盘，音频转发不受影响
                        crate::web::note_pcm_activity();
                        if crate::web::capture_enabled() {
                            if let Some(f) = wav.as_mut() {
                                if f.write_all(chunk).is_ok() {
                                    data_bytes = data_bytes.saturating_add(n as u32);
                                }
                            }
                        }
                        // P13 多设备同步：首个音频块按组时间线截止时刻释放，
                        // 同组所有虚拟音箱因此从同一时刻开始播放。
                        if let Some(member) = group_gate.take() {
                            // 单成员会话跳过组 deadline 门：TIME_OFFSET 的
                            // initial lead 会被 clamp 到 MAX_LEAD_US(3s)——那是
                            // 为多设备首帧对齐设计的；对齐对象不存在时它就是
                            // 纯起播延迟（真机单成员每次都等满 ~3.3s，用户
                            // 「延迟大」诉求的第二杠杆）。多成员组保持原逻辑。
                            if crate::miplay::group::member_count(&member.key) > 1 {
                                let waited = crate::miplay::group::wait_for_deadline(
                                    &member,
                                    std::time::Duration::from_millis(200),
                                    std::time::Duration::from_millis(3_000),
                                )
                                .await;
                                if let Some(waited) = waited {
                                    if waited > 0 {
                                        log::info!(
                                            "P13 组调度等待 {} ms 后开播（组 {} / 成员 {}）",
                                            waited / 1000,
                                            member.key,
                                            member.member
                                        );
                                    }
                                }
                            }
                            if let Some(skew) =
                                crate::miplay::group::note_first_output(&member.key, &member.member)
                            {
                                log::info!(
                                    "P13 首输出同步误差: {skew} µs（组 {} / 成员 {}）",
                                    member.key,
                                    member.member
                                );
                            }
                        }
                        if let Some(tx) = ap2_tx.as_ref() {
                            match tx.try_send(chunk.to_vec()) {
                                Ok(()) => {}
                                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                                    log::warn!("AP2 输出任务已结束，停止音频转发");
                                    ap2_tx = None;
                                }
                                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                    // 队列满说明上游突发超出缓冲；丢弃新块由输出任务
                                    // 按实时排空，绝不阻塞解码链路。丢的是内容——必须
                                    // 可观测（2026-11-29 真机「卡顿」根因曾被静默吞掉）。
                                    let drops = FULL_DROPS
                                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                        + 1;
                                    if drops % 50 == 1 {
                                        log::warn!("PCM 队列满，丢弃第 {drops} 块（突发超出输出缓冲）");
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // drop sender → AP2 任务收到 EOF 后发 TEARDOWN 并收尾
            drop(ap2_tx.take());
            if let Some(f) = wav.as_mut() {
                let _ = write_wav_header(f, data_bytes);
            }
            log::info!("MiPlay PCM 捕获收尾: {}B 音频数据", data_bytes);
        });

        let _ = tokio::spawn(async move {
            let mut sink = Vec::new();
            let _ = stderr.read_to_end(&mut sink).await;
            if !sink.is_empty() {
                log::warn!("ffmpeg stderr: {}", String::from_utf8_lossy(&sink[..sink.len().min(1000)]));
            }
        });

        Ok(Self {
            stdin: Some(stdin),
            child,
            pcm_task: Some(pcm_task),
            ap2_task,
            wav_path,
            first_input: first_input_shared,
            ts_probe,
        })
    }

    pub async fn write_ts(&mut self, decrypted: &[u8], raw: &[u8]) -> MediaResult<()> {
        validate_transport_stream(decrypted)?;
        if self.ts_probe {
            probe_append("/data/ts_probe_raw.bin", raw);
            probe_append("/data/ts_probe.bin", decrypted);
        }
        if let Ok(mut guard) = self.first_input.lock() {
            if guard.is_none() {
                *guard = Some(Instant::now());
            }
        }
        let stdin = self.stdin.as_mut().ok_or("ffmpeg stdin 已关闭")?;
        stdin.write_all(decrypted).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn stop(mut self) -> MediaResult<()> {
        // 关闭 stdin 让 ffmpeg 收尾并退出。
        drop(self.stdin.take());
        let status = self.child.wait().await.map_err(|e| e.to_string())?;
        if let Some(task) = self.pcm_task.take() {
            let _ = task.await;
        }
        if let Some(task) = self.ap2_task.take() {
            match tokio::time::timeout(Duration::from_secs(8), task).await {
                Ok(_) => log::info!("MiPlay AP2 纯 Rust 输出任务已结束"),
                Err(_) => log::warn!("MiPlay AP2 输出任务收尾超时"),
            }
        }
        if !status.success() {
            return Err(format!("ffmpeg 退出码 {status}"));
        }
        Ok(())
    }
}
