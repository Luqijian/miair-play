//! AP2 音频 RTP 包 AEAD 加/解密（P12 S6 音频核心，可独立验证）。
//!
//! 格式（报告 02 §5.4 / airplay2-sender-cpp，A/B）：
//! ```text
//! packet = <12B RTP 头> <ciphertext(payload)> <16B Poly1305 tag> <8B nonce tail>
//! AAD    = RTP 头 offset[4..12] = Timestamp(4B BE) ‖ SSRC(4B BE)
//! nonce  = 0x00 0x00 0x00 0x00 ‖ nonce_tail(8B)   （tail 从 0/随机初值逐包 +1）
//! key    = shk（32B，SETUP#2 明文下发）
//! ```
//! realtime(96)/buffered(103) 共用本 AEAD，仅承载不同（UDP / TCP+uint16 长度前缀）。

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};

/// RTP 固定头长度。
pub const RTP_HEADER_LEN: usize = 12;
/// Poly1305 tag 长度。
pub const TAG_LEN: usize = 16;
/// nonce 尾部长度（逐包递增部分）。
pub const NONCE_TAIL_LEN: usize = 8;

/// 构造 nonce：4B 零 + 8B 小端计数器（报告 02 §5.4 明确 nonce tail 逐包递增）。
fn make_nonce(tail: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..12].copy_from_slice(&tail.to_le_bytes());
    *Nonce::from_slice(&n)
}

/// AAD = RTP 头的 Timestamp(4..8) + SSRC(8..12)。
fn aad_from_header(header: &[u8]) -> Result<[u8; 8], String> {
    if header.len() < RTP_HEADER_LEN {
        return Err(format!("RTP 头 {}B 短于 {RTP_HEADER_LEN}B", header.len()));
    }
    let mut aad = [0u8; 8];
    aad.copy_from_slice(&header[4..12]);
    Ok(aad)
}

/// 加密一个 RTP 音频包：返回 `12B 头 ‖ ciphertext ‖ tag ‖ 8B nonce_tail`。
///
/// `header` 必须为完整 12B RTP 头（含 marker/PT/seq/timestamp/ssrc）。
/// `nonce_tail` 由调用方给定（首包起始值，之后逐包 +1）。
pub fn seal_rtp(shk: &[u8; 32], header: &[u8], payload: &[u8], nonce_tail: u64) -> Result<Vec<u8>, String> {
    let aad = aad_from_header(header)?;
    let cipher = ChaCha20Poly1305::new(shk.into());
    let ct = cipher
        .encrypt(
            &make_nonce(nonce_tail),
            Payload { msg: payload, aad: &aad },
        )
        .map_err(|e| format!("音频 AEAD 加密失败: {e:?}"))?;
    let mut out = Vec::with_capacity(RTP_HEADER_LEN + ct.len() + NONCE_TAIL_LEN);
    out.extend_from_slice(&header[..RTP_HEADER_LEN]);
    out.extend_from_slice(&ct); // ciphertext ‖ 16B tag
    out.extend_from_slice(&nonce_tail.to_le_bytes());
    Ok(out)
}

/// 解密一个 RTP 音频包：返回 `(12B 头, 明文 payload)`。
pub fn open_rtp(shk: &[u8; 32], packet: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if packet.len() < RTP_HEADER_LEN + TAG_LEN + NONCE_TAIL_LEN {
        return Err(format!(
            "包长 {}B 短于最小 {}B",
            packet.len(),
            RTP_HEADER_LEN + TAG_LEN + NONCE_TAIL_LEN
        ));
    }
    let header = &packet[..RTP_HEADER_LEN];
    let aad = aad_from_header(header)?;
    let tail_start = packet.len() - NONCE_TAIL_LEN;
    let nonce_tail = u64::from_le_bytes(packet[tail_start..].try_into().unwrap());
    let ct = &packet[RTP_HEADER_LEN..tail_start];
    let cipher = ChaCha20Poly1305::new(shk.into());
    let pt = cipher
        .decrypt(
            &make_nonce(nonce_tail),
            Payload { msg: ct, aad: &aad },
        )
        .map_err(|e| format!("音频 AEAD 解密/tag 校验失败: {e:?}"))?;
    Ok((header.to_vec(), pt))
}

/// 构造一个标准 12B RTP 头（marker/PT/seq/timestamp/ssrc 均为大端）。
pub fn build_rtp_header(marker: bool, pt: u8, seq: u16, timestamp: u32, ssrc: u32) -> [u8; 12] {
    let mut h = [0u8; 12];
    h[0] = 0x80; // V=2, P=0, X=0, CC=0
    h[1] = (if marker { 0x80 } else { 0 }) | (pt & 0x7f);
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(&timestamp.to_be_bytes());
    h[8..12].copy_from_slice(&ssrc.to_be_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHK: &[u8; 32] = b"0123456789abcdef0123456789abcdef";

    #[test]
    fn roundtrip() {
        let header = build_rtp_header(true, 96, 1, 0x1234_5678, 0xDEAD_BEEF);
        let payload = b"uncompressed ALAC frame bytes here";
        let pkt = seal_rtp(SHK, &header, payload, 0).unwrap();
        assert_eq!(pkt.len(), 12 + payload.len() + 16 + 8);
        let (h, pt) = open_rtp(SHK, &pkt).unwrap();
        assert_eq!(h, header);
        assert_eq!(pt, payload);
    }

    #[test]
    fn nonce_tail_stored_le() {
        let header = build_rtp_header(false, 96, 2, 100, 7);
        let pkt = seal_rtp(SHK, &header, b"x", 0x0102_0304_0506_0708).unwrap();
        let tail = &pkt[pkt.len() - 8..];
        assert_eq!(tail, &[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]);
    }

    #[test]
    fn tamper_aad_timestamp_rejected() {
        let header = build_rtp_header(true, 96, 1, 0x1234_5678, 0xDEAD_BEEF);
        let pkt = seal_rtp(SHK, &header, b"audio", 0).unwrap();
        let mut tampered = pkt.clone();
        tampered[4] ^= 0x01; // 改 timestamp（AAD 的一部分）
        assert!(open_rtp(SHK, &tampered).is_err());
    }

    #[test]
    fn tamper_ciphertext_rejected() {
        let header = build_rtp_header(true, 96, 1, 0x1234_5678, 0xDEAD_BEEF);
        let mut pkt = seal_rtp(SHK, &header, b"audio", 0).unwrap();
        pkt[12] ^= 0x01;
        assert!(open_rtp(SHK, &pkt).is_err());
    }

    #[test]
    fn wrong_shk_rejected() {
        let header = build_rtp_header(true, 96, 1, 1, 2);
        let pkt = seal_rtp(SHK, &header, b"audio", 0).unwrap();
        let other = b"ffffffffffffffffffffffffffffffff";
        assert!(open_rtp(other, &pkt).is_err());
    }

    #[test]
    fn sequence_of_packets() {
        let mut pkts = Vec::new();
        for i in 0..5u64 {
            let h = build_rtp_header(i == 0, 96, i as u16, i as u32 * 352, 0xAAAA);
            pkts.push(seal_rtp(SHK, &h, &[i as u8; 16], i).unwrap());
        }
        for (i, p) in pkts.iter().enumerate() {
            let (h, pt) = open_rtp(SHK, p).unwrap();
            assert_eq!(pt, vec![i as u8; 16]);
            assert_eq!(h[2..4], (i as u16).to_be_bytes());
        }
    }

    #[test]
    fn short_packet_rejected() {
        assert!(open_rtp(SHK, &[0u8; 10]).is_err());
    }
}
