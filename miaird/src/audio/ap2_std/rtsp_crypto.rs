//! 加密 RTSP 帧层（P12 S3）。
//!
//! 协议（报告 02 §5.3 / 实现 01 §5.1 airplay2-sender-cpp，A/B）：
//! ```text
//! frame = uint16_le(N) ‖ ciphertext(N) ‖ poly1305_tag(16)
//!         N ≤ 1024（超过拆多帧，对端按 length 独立解密）
//! AAD    = 那 2 字节长度前缀本身
//! nonce  = 0x00 0x00 0x00 0x00 ‖ uint64_le(counter)   counter 从 0 每帧 +1
//! key(C→S)=HKDF-SHA512(EncryptionKey,"Control-Salt","Control-Write-Encryption-Key",32)
//! key(S→C)=HKDF-SHA512(EncryptionKey,"Control-Salt","Control-Read-Encryption-Key",32)
//! ```
//! C→S 与 S→C 双向各自独立 key + counter。event channel 用 `Events-Salt`
//! 同构派生，且方向互换（发送端解密 eventIn 用 Write key、加密 eventOut 用 Read key）。
//!
//! 设计取舍：本层只做"字节帧的封/解封"，不碰 TCP 读写与连接状态（S5 负责）。

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use sha2::Sha512;

/// 单个加密帧的最大明文长度（airplay2-sender-cpp 实测，B）。
pub const MAX_CHUNK: usize = 1024;
/// Poly1305 tag 长度。
pub const TAG_LEN: usize = 16;
/// 2 字节长度前缀。
const LEN_PREFIX: usize = 2;

/// 从配对 EncryptionKey 派生一对双向 RTSP 控制密钥。
///
/// `salt` 通常为 `Control-Salt`；event channel 传 `Events-Salt`。
/// info 串固定（HAP 规范，报告 02 §5.3 标签表，B）。
pub fn derive_key(encryption_key: &[u8], salt: &[u8], info: &[u8]) -> Result<[u8; 32], String> {
    let hk = Hkdf::<Sha512>::new(Some(salt), encryption_key);
    let mut out = [0u8; 32];
    hk.expand(info, &mut out)
        .map_err(|e| format!("HKDF expand 失败: {e:?}"))?;
    Ok(out)
}

pub fn derive_control_keys(encryption_key: &[u8], salt: &[u8]) -> Result<(KeyPair, KeyPair), String> {
    let write = derive_key(encryption_key, salt, b"Control-Write-Encryption-Key")?;
    let read = derive_key(encryption_key, salt, b"Control-Read-Encryption-Key")?;
    Ok((KeyPair::from_key(write), KeyPair::from_key(read)))
}

/// 单向 AEAD 密钥 + 帧计数器。
pub struct KeyPair {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl KeyPair {
    pub fn from_key(key: [u8; 32]) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new((&key).into()),
            counter: 0,
        }
    }

    /// 当前帧计数器（调试/测试用）。
    pub fn counter(&self) -> u64 {
        self.counter
    }

    /// 复位计数器（会话重建时）。
    pub fn reset(&mut self) {
        self.counter = 0;
    }

    fn nonce(counter: u64) -> Nonce {
        let mut n = [0u8; 12];
        n[4..12].copy_from_slice(&counter.to_le_bytes());
        *Nonce::from_slice(&n)
    }

    /// 加密一帧：`uint16_le(N) ‖ ciphertext ‖ tag`，AAD=长度前缀。
    pub fn seal_frame(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        if plaintext.len() > MAX_CHUNK {
            return Err(format!("明文 {}B 超过单帧上限 {MAX_CHUNK}B，请先分片", plaintext.len()));
        }
        let n = plaintext.len() as u16;
        let prefix = n.to_le_bytes();
        let ct = self
            .cipher
            .encrypt(
                &Self::nonce(self.counter),
                Payload {
                    msg: plaintext,
                    aad: &prefix,
                },
            )
            .map_err(|e| format!("ChaCha20-Poly1305 加密失败: {e:?}"))?;
        self.counter = self.counter.wrapping_add(1);
        // ct = ciphertext(N) ‖ tag(16)
        let mut frame = Vec::with_capacity(LEN_PREFIX + ct.len());
        frame.extend_from_slice(&prefix);
        frame.extend_from_slice(&ct);
        Ok(frame)
    }

    /// 解密一帧：校验长度前缀与 AAD，返回明文。
    pub fn open_frame(&mut self, frame: &[u8]) -> Result<Vec<u8>, String> {
        if frame.len() < LEN_PREFIX + TAG_LEN {
            return Err(format!("帧长 {}B 短于最小 {}B", frame.len(), LEN_PREFIX + TAG_LEN));
        }
        let n = u16::from_le_bytes([frame[0], frame[1]]) as usize;
        if n > MAX_CHUNK {
            return Err(format!("帧声明长度 {n} 超过上限 {MAX_CHUNK}"));
        }
        if frame.len() != LEN_PREFIX + n + TAG_LEN {
            return Err(format!(
                "帧长不符：声明 {n}B 密文，实际 {}B（期望 {}B）",
                frame.len(),
                LEN_PREFIX + n + TAG_LEN
            ));
        }
        let pt = self
            .cipher
            .decrypt(
                &Self::nonce(self.counter),
                Payload {
                    msg: &frame[LEN_PREFIX..],
                    aad: &frame[..LEN_PREFIX],
                },
            )
            .map_err(|e| format!("ChaCha20-Poly1305 解密/tag 校验失败: {e:?}"))?;
        self.counter = self.counter.wrapping_add(1);
        Ok(pt)
    }
}

/// 把一个任意长消息切成多个 ≤MAX_CHUNK 的加密帧。
pub fn seal_message(key: &mut KeyPair, msg: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    if msg.is_empty() {
        return Ok(vec![key.seal_frame(&[])?]);
    }
    let mut frames = Vec::with_capacity(msg.len() / MAX_CHUNK + 1);
    for chunk in msg.chunks(MAX_CHUNK) {
        frames.push(key.seal_frame(chunk)?);
    }
    Ok(frames)
}

/// 解密并拼接多个帧（按发送顺序）。
pub fn open_message(key: &mut KeyPair, frames: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        out.extend_from_slice(&key.open_frame(f).map_err(|e| format!("第 {i} 帧: {e}"))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EK: &[u8] = b"test-encryption-key-0123456789abcdef";

    #[test]
    fn roundtrip_single_frame() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let frame = w.seal_frame(b"GET /info RTSP/1.0\r\n\r\n").unwrap();
        // 帧结构 = 2B 长度 + 密文 + 16B tag
        let n = u16::from_le_bytes([frame[0], frame[1]]) as usize;
        assert_eq!(n, b"GET /info RTSP/1.0\r\n\r\n".len());
        assert_eq!(frame.len(), 2 + n + TAG_LEN);
        let pt = r.open_frame(&frame).unwrap();
        assert_eq!(pt, b"GET /info RTSP/1.0\r\n\r\n");
        assert_eq!(w.counter(), 1);
        assert_eq!(r.counter(), 1);
    }

    #[test]
    fn bidirectional_independent() {
        // HAP 双向独立 key：C→S 用 Write key，S→C 用 Read key。
        // 每方向上收发双方共享同一个方向 key（accessory 反向使用标签）。
        let (mut c_write, mut s_write) = {
            let k = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
            (KeyPair::from_key(k), KeyPair::from_key(k))
        };
        let (mut c_read, mut s_read) = {
            let k = derive_key(EK, b"Control-Salt", b"Control-Read-Encryption-Key").unwrap();
            (KeyPair::from_key(k), KeyPair::from_key(k))
        };
        let a = c_write.seal_frame(b"client req").unwrap();
        let b = s_read.seal_frame(b"server resp").unwrap();
        assert_eq!(s_write.open_frame(&a).unwrap(), b"client req");
        assert_eq!(c_read.open_frame(&b).unwrap(), b"server resp");
    }

    #[test]
    fn empty_frame_valid() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let frame = w.seal_frame(b"").unwrap();
        assert_eq!(frame.len(), 2 + TAG_LEN);
        assert!(r.open_frame(&frame).unwrap().is_empty());
    }

    #[test]
    fn chunking_over_1024() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let msg: Vec<u8> = (0..2500).map(|i| (i % 251) as u8).collect();
        let frames = seal_message(&mut w, &msg).unwrap();
        assert_eq!(frames.len(), 3); // 1024 + 1024 + 452
        for f in &frames {
            let n = u16::from_le_bytes([f[0], f[1]]) as usize;
            assert!(n <= MAX_CHUNK);
        }
        assert_eq!(open_message(&mut r, &frames).unwrap(), msg);
    }

    #[test]
    fn tamper_tag_rejected() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let mut frame = w.seal_frame(b"important").unwrap();
        let last = frame.len() - 1;
        frame[last] ^= 0x01;
        assert!(r.open_frame(&frame).is_err());
    }

    #[test]
    fn tamper_aad_length_rejected() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let mut frame = w.seal_frame(b"important").unwrap();
        frame[0] ^= 0x01; // 改长度前缀 → AAD 失配
        assert!(r.open_frame(&frame).is_err());
    }

    #[test]
    fn wrong_counter_rejected() {
        let raw = derive_key(EK, b"Control-Salt", b"Control-Write-Encryption-Key").unwrap();
        let (mut w, mut r) = (KeyPair::from_key(raw), KeyPair::from_key(raw));
        let f1 = w.seal_frame(b"one").unwrap();
        let _f2 = w.seal_frame(b"two").unwrap();
        // 接收端先跳号（跳到 counter=2）再解 f1（counter=0）→ 失败
        let _ = r.seal_frame(b"skip"); // 让 r.counter 前进（用 seal 仅为推进计数，语义无碍）
        let _ = r.seal_frame(b"skip2");
        assert!(r.open_frame(&f1).is_err());
    }

    #[test]
    fn events_salt_different_keys() {
        let (mut wc, _rc) = derive_control_keys(EK, b"Control-Salt").unwrap();
        let (_we, mut re) = derive_control_keys(EK, b"Events-Salt").unwrap();
        let fc = wc.seal_frame(b"same").unwrap();
        // 不同 salt 派生的 key 不能互解（Events 的 read key 解不了 Control 的帧）
        assert!(re.open_frame(&fc).is_err());
    }

    #[test]
    fn oversize_rejected() {
        let (mut w, _) = derive_control_keys(EK, b"Control-Salt").unwrap();
        assert!(w.seal_frame(&vec![0u8; MAX_CHUNK + 1]).is_err());
    }
}
