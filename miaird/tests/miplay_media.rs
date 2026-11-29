//! P3：媒体帧拆包、RTP/TS 校验、PES IV 定位与 AES-128-CBC 解密黄金向量。
//!
//! 黄金向量由 Python(pycryptodome) 独立生成，跨语言钉死 FusionPlay 的
//! `finish_pes` 算法（PES IV 位置 ≠ 9+pes[8]，CBC 整段一次解）。

use miaird::miplay::media::{
    decode_rtp_mpegts, validate_transport_stream, MediaFrameBuffer, TsDecryptor,
};

const KEY: &[u8] = b"0123456789abcdef";
const IV: &[u8] = b"fedcba9876543210";
const PLAIN_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const CIPHER_HEX: &str = "fb01c02499f87b46c2a7b96a1ca5303b63cc4c74dbddbc0cfef618e64f4d3499";

fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// 一个 188B TS 包：PUSI + PID 0x1100、afc=1、载荷是一个完整加密 PES。
/// PES 头：00 00 01 C0 | len | 0x80 | flags=0x01(扩展) | hdr_len=17 |
///         0x80(private_data_flag) | 16B IV | 密文...
fn golden_ts() -> Vec<u8> {
    let mut pes = vec![0x00, 0x00, 0x01, 0xC0, 0x00, 0x00, 0x80, 0x01, 17, 0x80];
    pes.extend_from_slice(IV);
    pes.extend_from_slice(&from_hex(CIPHER_HEX));
    pes.resize(184, 0);
    let declared = (pes.len() - 6) as u16;
    pes[4] = (declared >> 8) as u8;
    pes[5] = (declared & 0xFF) as u8;

    let mut pkt = vec![0u8; 188];
    pkt[0] = 0x47;
    pkt[1] = 0x51; // PUSI | PID 高位 0x11
    pkt[2] = 0x00; // PID 低位 → 0x1100
    pkt[3] = 0x10; // afc=1（只有载荷）
    pkt[4..].copy_from_slice(&pes);
    pkt
}

#[test]
fn ts_decryptor_matches_pes_iv_and_cbc_golden_vector() {
    let ts = golden_ts();
    validate_transport_stream(&ts).unwrap();
    let mut decryptor = TsDecryptor::new(Some(KEY.to_vec()), Some(IV.to_vec()));
    let out = decryptor.decrypt(&ts).unwrap();
    let plain = from_hex(PLAIN_HEX);
    // 载荷起点 = pkt[4] + payload_offset(9+17=26) = out[30]
    assert_eq!(
        &out[30..30 + plain.len()],
        &plain[..],
        "PES elementary 前缀解密结果与 Python 向量不一致"
    );
    assert_eq!(decryptor.stats.pes_completed, 1);
    assert_eq!(decryptor.stats.decrypted_prefixes, 1);
    assert_eq!(decryptor.stats.pes_no_iv, 0);
    // PES 头与 IV 本身不能被改写
    assert_eq!(&out[4..10], &[0x00, 0x00, 0x01, 0xC0, 0x00, 0xB2]);
    assert_eq!(&out[14..30], IV);
}

#[test]
fn ts_decryptor_without_key_is_passthrough_and_reset_clears_state() {
    let ts = golden_ts();
    let mut decryptor = TsDecryptor::new(None, None);
    assert_eq!(decryptor.decrypt(&ts).unwrap(), ts);
    decryptor.reset();
    assert_eq!(decryptor.decrypt(&ts).unwrap(), ts);
}

/// 把 golden PES 拉长到跨两个 TS 包（PES 共 200B：pkt1 载荷 184B + pkt2 载荷 16B）。
/// 回归 P13 真机"丢拍"根因：PES 跨 decrypt() 调用时，加密前缀曾被原样
/// （加密态）发给 ffmpeg（live=false 的 span 无法回写）→ AAC 帧解不出。
/// 修复后未完成的 PES 整包扣留（pending_ts），下次调用前置重解析。
fn straddling_ts() -> (Vec<u8>, Vec<u8>) {
    let mut pes = vec![0x00, 0x00, 0x01, 0xC0, 0x00, 0x00, 0x80, 0x01, 17, 0x80];
    pes.extend_from_slice(IV);
    pes.extend_from_slice(&from_hex(CIPHER_HEX));
    pes.resize(200, 0); // 26B 头 + 32B 密文 + 142B 填充
    let declared = (pes.len() - 6) as u16;
    pes[4] = (declared >> 8) as u8;
    pes[5] = (declared & 0xFF) as u8;

    let mut pkt1 = vec![0u8; 188];
    pkt1[0] = 0x47;
    pkt1[1] = 0x51; // PUSI | PID 0x11
    pkt1[2] = 0x00;
    pkt1[3] = 0x10;
    pkt1[4..].copy_from_slice(&pes[..184]);

    let mut pkt2 = vec![0u8; 188];
    pkt2[0] = 0x47;
    pkt2[1] = 0x11; // 无 PUSI
    pkt2[2] = 0x00;
    pkt2[3] = 0x10;
    pkt2[4..20].copy_from_slice(&pes[184..]); // 16B 尾部 + 168B 填充

    (pkt1, pkt2)
}

#[test]
fn ts_decryptor_holds_incomplete_pes_until_it_completes() {
    let (pkt1, pkt2) = straddling_ts();
    let mut decryptor = TsDecryptor::new(Some(KEY.to_vec()), Some(IV.to_vec()));

    // 调用 1：PES 未完成 → 加密前缀必须被扣留，不给 ffmpeg 半个密文字节。
    let out1 = decryptor.decrypt(&pkt1).unwrap();
    assert!(
        out1.is_empty(),
        "未完成 PES 的 TS 包不应发给 ffmpeg（修复前这里带着密文前缀）"
    );

    // 调用 2：pending 前置 + 新包 → PES 完成 → 前缀解密写回。
    let out2 = decryptor.decrypt(&pkt2).unwrap();
    assert_eq!(out2.len(), 376);
    let plain = from_hex(PLAIN_HEX);
    // 第一段密文块已解成明文（修复前这里是 fb01c024... 密文）。
    assert_eq!(&out2[30..30 + plain.len()], &plain[..]);
    // PES 头与 IV 不被改写。
    assert_eq!(&out2[4..10], &[0x00, 0x00, 0x01, 0xC0, 0x00, 0xC2]);
    assert_eq!(&out2[14..30], IV);
    assert_eq!(decryptor.stats.pes_completed, 1);
    assert_eq!(decryptor.stats.decrypted_prefixes, 1);
}

#[test]
fn ts_decryptor_same_call_multi_packet_pes_still_decrypted() {
    let (pkt1, pkt2) = straddling_ts();
    let mut both = pkt1.clone();
    both.extend_from_slice(&pkt2);
    let mut decryptor = TsDecryptor::new(Some(KEY.to_vec()), Some(IV.to_vec()));
    let out = decryptor.decrypt(&both).unwrap();
    assert_eq!(out.len(), 376);
    let plain = from_hex(PLAIN_HEX);
    assert_eq!(&out[30..30 + plain.len()], &plain[..]);
    assert_eq!(decryptor.stats.pes_completed, 1);
    assert_eq!(decryptor.stats.decrypted_prefixes, 1);
}

#[test]
fn media_frame_buffer_uses_u16_length_and_drops_rtcp() {
    let payload: Vec<u8> = (0..7).collect();
    let mut wire = vec![0x24, 0x00];
    wire.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    wire.extend_from_slice(&payload);
    let rtcp = vec![0x24, 0x01, 0x00, 0x02, 0xBB, 0xBB];
    wire.extend_from_slice(&rtcp);

    let mut buffer = MediaFrameBuffer::new();
    // 分片喂入：先 3 字节（还差长度字段），再补齐。
    assert!(buffer.feed(&wire[..3]).unwrap().is_empty());
    let frames = buffer.feed(&wire[3..]).unwrap();
    assert_eq!(frames, vec![payload]); // channel=1 的 RTCP 被丢弃
}

#[test]
fn media_frame_buffer_rejects_bad_magic_and_oversized_length() {
    let mut buffer = MediaFrameBuffer::new();
    assert!(buffer.feed(&[0x00, 0x00, 0x00, 0x01, 0xAA]).is_err());
    let mut buffer = MediaFrameBuffer::new();
    assert!(buffer.feed(&[0x24, 0x00, 0x00, 0x00, 0xAA]).is_err());
}

#[test]
fn rtp_mpegts_decode_validates_sync_and_alignment() {
    let mut rtp = vec![0x80, 0xA1, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 1];
    rtp.extend_from_slice(&golden_ts());
    let ts = decode_rtp_mpegts(&rtp).unwrap();
    assert_eq!(ts.len(), 188);

    let mut bad = rtp.clone();
    bad[1] = 0x08; // payload type 8
    assert!(decode_rtp_mpegts(&bad).is_err());
    assert!(decode_rtp_mpegts(&rtp[..20]).is_err());
    assert!(validate_transport_stream(&rtp[12..187]).is_err());
}
