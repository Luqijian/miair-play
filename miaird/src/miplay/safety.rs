//! MiPlay modern SafetyData 控制通道（移植自 src/miair_play/miplay/safety.py）。
//!
//! AES-128-CBC（零填充、独立双向 IV 状态）+ MPEG2 CRC32 完整性 + 互信 HMAC-SHA256。
//! 出站 IV 恒用 type-1 材料（真机 quirks）；入站先试 type-2 再回退 type-1。

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use sha2::Sha256;

use super::protocol::{
    encode_command, Command, CommandFrame, CommandFrameBuffer, ProtocolError,
};

const SAFETY_VALUE_TYPE: u8 = 30;
const HEADER_SIZE: usize = 9; // >HBBBI
const FLAGS: u8 = 0xE0;

fn selection_json() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "result": "0",
        "authKeyType": "1",
        "authAlgorithmType": "4",
        "integrityType": "1",
        "aesKeyType": "1",
        "aesIvType": "2",
    }))
    .expect("selection is serializable")
}

pub fn encode_envelope(payload: &[u8], acknowledgement: bool) -> Vec<u8> {
    let tag: &[u8] = if acknowledgement { b"ack" } else { b"cmd" };
    let mut out = Vec::with_capacity(1 + tag.len() + 1 + 4 + payload.len());
    out.push(tag.len() as u8);
    out.extend_from_slice(tag);
    out.push(SAFETY_VALUE_TYPE);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn decode_envelope(data: &[u8], acknowledgement: Option<bool>) -> Result<Vec<u8>, ProtocolError> {
    if data.len() < 9 {
        return Err(ProtocolError("Safety envelope is truncated".into()));
    }
    let tag_length = data[0] as usize;
    let header_length = 1 + tag_length + 1 + 4;
    if data.len() < header_length {
        return Err(ProtocolError("Safety envelope header is truncated".into()));
    }
    let tag = &data[1..1 + tag_length];
    if tag != b"cmd" && tag != b"ack" {
        return Err(ProtocolError("Safety envelope tag is invalid".into()));
    }
    let is_ack = tag == b"ack";
    if let Some(want) = acknowledgement {
        if is_ack != want {
            return Err(ProtocolError("Safety envelope direction is invalid".into()));
        }
    }
    if data[1 + tag_length] != SAFETY_VALUE_TYPE {
        return Err(ProtocolError("Safety envelope value type is unsupported".into()));
    }
    let payload_length = u32::from_be_bytes([
        data[2 + tag_length],
        data[3 + tag_length],
        data[4 + tag_length],
        data[5 + tag_length],
    ]) as usize;
    if payload_length > 4 * 1024 * 1024 || data.len() != header_length + payload_length {
        return Err(ProtocolError("Safety envelope length is invalid".into()));
    }
    Ok(data[header_length..].to_vec())
}

/// type-1 材料：本端/对端 ip+port 拼接，数字 0-9 映射 a-j，md5 hex ASCII。
pub fn derive_type1_auth_key(local: (&str, u16), peer: (&str, u16)) -> Vec<u8> {
    let material = format!("{}{}{}{}", local.0, local.1, peer.0, peer.1);
    let translated: String = material
        .chars()
        .map(|c| match c {
            '0'..='9' => (b'a' + (c as u8 - b'0')) as char,
            _ => c,
        })
        .collect();
    format!("{:x}", Md5::digest(translated.as_bytes())).into_bytes()
}

pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &value in data {
        crc ^= (value as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn native_integrity(data: &[u8]) -> u32 {
    crc32_mpeg2(data).swap_bytes()
}

/// 有状态 AES-CBC codec（零填充），每个方向独立实例。
pub struct SafetyCipher {
    cipher: Aes128,
    iv: [u8; 16],
}

impl SafetyCipher {
    pub fn new(key: &[u8], iv: &[u8]) -> Result<Self, ProtocolError> {
        if key.len() != 16 || iv.len() != 16 {
            return Err(ProtocolError("SafetyData requires a 16-byte AES key and IV".into()));
        }
        let mut k = [0u8; 16];
        k.copy_from_slice(key);
        let mut i = [0u8; 16];
        i.copy_from_slice(iv);
        Ok(Self { cipher: Aes128::new_from_slice(&k).expect("16B key"), iv: i })
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let padding = 16 - (plaintext.len() % 16);
        let mut padded = plaintext.to_vec();
        padded.resize(plaintext.len() + padding, 0);
        let mut ct = Vec::with_capacity(padded.len());
        for chunk in padded.chunks_exact(16) {
            let mut block = [0u8; 16];
            for j in 0..16 {
                block[j] = chunk[j] ^ self.iv[j];
            }
            let mut b = *aes::Block::from_slice(&block);
            self.cipher.encrypt_block(&mut b);
            self.iv.copy_from_slice(&b);
            ct.extend_from_slice(&b);
        }
        let mut out = Vec::with_capacity(HEADER_SIZE + ct.len());
        out.extend_from_slice(&7u16.to_be_bytes());
        out.push(1);
        out.push(FLAGS);
        out.push(padding as u8);
        out.extend_from_slice(&native_integrity(&ct).to_be_bytes());
        out.extend_from_slice(&ct);
        out
    }

    pub fn decrypt(&mut self, data: &[u8]) -> Result<Vec<u8>, ProtocolError> {
        if data.len() < HEADER_SIZE + 16 {
            return Err(ProtocolError("SafetyData is truncated".into()));
        }
        let header_length = u16::from_be_bytes([data[0], data[1]]);
        let version = data[2];
        let flags = data[3];
        let padding = data[4] as usize;
        let integrity = u32::from_be_bytes([data[5], data[6], data[7], data[8]]);
        let ct = &data[HEADER_SIZE..];
        if header_length != 7
            || version != 1
            || flags != FLAGS
            || !(1..=16).contains(&padding)
            || ct.len() % 16 != 0
            || native_integrity(ct) != integrity
        {
            return Err(ProtocolError("SafetyData header or integrity is invalid".into()));
        }
        let mut pt = Vec::with_capacity(ct.len());
        for chunk in ct.chunks_exact(16) {
            let mut b = *aes::Block::from_slice(chunk);
            let saved = b;
            self.cipher.decrypt_block(&mut b);
            for j in 0..16 {
                b[j] ^= self.iv[j];
            }
            self.iv.copy_from_slice(&saved);
            pt.extend_from_slice(&b);
        }
        if padding > pt.len() || pt[pt.len() - padding..].iter().any(|&x| x != 0) {
            return Err(ProtocolError("SafetyData padding is invalid".into()));
        }
        pt.truncate(pt.len() - padding);
        Ok(pt)
    }
}

fn decode_json(payload: &[u8]) -> Result<serde_json::Value, ProtocolError> {
    let value: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|_| ProtocolError("Safety payload is not JSON".into()))?;
    if !value.is_object() {
        return Err(ProtocolError("Safety payload is not an object".into()));
    }
    Ok(value)
}

fn mask(value: Option<&serde_json::Value>, field: &str) -> Result<u32, ProtocolError> {
    let s = value
        .and_then(|v| v.as_str())
        .ok_or_else(|| ProtocolError(format!("SafetyInfo {field} is invalid")))?;
    let result: u64 = s
        .parse()
        .map_err(|_| ProtocolError(format!("SafetyInfo {field} is invalid")))?;
    if result > 0xFFFF_FFFF {
        return Err(ProtocolError(format!("SafetyInfo {field} is out of range")));
    }
    Ok(result as u32)
}

pub struct SafetyResult {
    pub writes: Vec<Vec<u8>>,
    pub plaintext: Option<CommandFrame>,
}

pub struct ModernSafetyReceiver {
    auth_key: Vec<u8>,
    encrypt: SafetyCipher,
    decrypt_candidates: Vec<(&'static str, SafetyCipher)>,
    decrypt: Option<SafetyCipher>,
    pub inbound_iv_mode: Option<String>,
    local_auth_message: Option<String>,
    peer_auth_message: Option<String>,
    peer_auth_sequence: Option<u16>,
    pub auth_key_mode: Option<String>,
    peer_challenge_acknowledged: bool,
    local_challenge_verified: bool,
    pub phase: String,
}

impl ModernSafetyReceiver {
    pub fn new(local: (&str, u16), peer: (&str, u16)) -> Result<Self, ProtocolError> {
        let auth_key = derive_type1_auth_key(local, peer);
        let key = &auth_key[..16];
        let nominal_iv = &auth_key[16..];
        let encrypt = SafetyCipher::new(key, key)?;
        let candidates = vec![
            ("type-2", SafetyCipher::new(key, nominal_iv)?),
            ("type-1-compat", SafetyCipher::new(key, key)?),
        ];
        Ok(Self {
            auth_key,
            encrypt,
            decrypt_candidates: candidates,
            decrypt: None,
            inbound_iv_mode: None,
            local_auth_message: None,
            peer_auth_message: None,
            peer_auth_sequence: None,
            auth_key_mode: None,
            peer_challenge_acknowledged: false,
            local_challenge_verified: false,
            phase: "created".into(),
        })
    }

    pub fn mutual_auth_complete(&self) -> bool {
        self.peer_challenge_acknowledged && self.local_challenge_verified
    }

    pub fn accept_info(&mut self, frame: &CommandFrame) -> Result<SafetyResult, ProtocolError> {
        if self.phase != "created" || frame.command != Command::SafetyInfo as u16 {
            return Err(ProtocolError("unexpected SafetyInfo command".into()));
        }
        let offer = decode_json(&decode_envelope(&frame.payload, Some(false))?)?;
        for (field, selected) in [
            ("authKeyTypes", 1u32),
            ("authAlgorithmTypes", 4),
            ("integrityTypes", 1),
            ("aesKeyTypes", 1),
            ("aesIvTypes", 2),
        ] {
            if mask(offer.get(field), field)? & selected != selected {
                return Err(ProtocolError(
                    "SafetyInfo offer does not support receiver selection".into(),
                ));
            }
        }
        let timestamp_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(0);
        let local = format!("{:x}", Md5::digest(timestamp_us.to_string().as_bytes()));
        self.local_auth_message = Some(local.clone());
        let selection = encode_envelope(&selection_json(), true);
        let challenge = encode_envelope(
            &serde_json::to_vec(&serde_json::json!({ "authMsg": local })).expect("json"),
            false,
        );
        self.phase = "awaiting-mutual-auth".into();
        Ok(SafetyResult {
            writes: vec![
                encode_command(Command::SafetyInfoAck, frame.sequence, &selection)?,
                encode_command(Command::SafetyAuth, 0, &self.encrypt.encrypt(&challenge))?,
            ],
            plaintext: None,
        })
    }

    pub fn process(&mut self, frame: &CommandFrame) -> Result<SafetyResult, ProtocolError> {
        if frame.command == Command::SafetyAuth as u16 {
            if self.peer_challenge_acknowledged {
                return Err(ProtocolError("duplicate peer SafetyAuth challenge".into()));
            }
            let payload = self.decrypt_envelope(&frame.payload, false)?;
            let value = decode_json(&payload)?;
            let challenge = value
                .get("authMsg")
                .and_then(|v| v.as_str())
                .filter(|s| s.len() == 32)
                .ok_or_else(|| ProtocolError("peer SafetyAuth challenge is invalid".into()))?
                .to_string();
            self.peer_auth_message = Some(challenge.clone());
            self.peer_auth_sequence = Some(frame.sequence);
            let digest = self.auth_digest(&challenge, "ascii-full");
            let ack = encode_envelope(
                &serde_json::to_vec(&serde_json::json!({ "result": "0", "authMsgAck": digest }))
                    .expect("json"),
                true,
            );
            self.peer_challenge_acknowledged = true;
            self.update_phase();
            return Ok(SafetyResult {
                writes: vec![encode_command(
                    Command::SafetyAuthAck,
                    frame.sequence,
                    &self.encrypt.encrypt(&ack),
                )?],
                plaintext: None,
            });
        }

        if frame.command == Command::SafetyAuthAck as u16 {
            if self.local_auth_message.is_none() || self.local_challenge_verified {
                return Err(ProtocolError(
                    "unsolicited or duplicate SafetyAuth acknowledgement".into(),
                ));
            }
            let payload = self.decrypt_envelope(&frame.payload, true)?;
            let value = decode_json(&payload)?;
            let received = value.get("authMsgAck").and_then(|v| v.as_str());
            let mode = received.and_then(|r| self.match_auth_ack(r));
            let result_ok = value
                .get("result")
                .map(|v| matches!(v.as_str(), Some("0") | Some("1")))
                .unwrap_or(false);
            if !result_ok || mode.is_none() {
                return Err(ProtocolError(
                    "peer SafetyAuth acknowledgement failed verification".into(),
                ));
            }
            let mode = mode.unwrap();
            self.auth_key_mode = Some(mode.clone());
            self.local_challenge_verified = true;
            self.update_phase();
            if mode != "ascii-full" {
                if let Some(peer) = self.peer_auth_message.clone() {
                    let digest = self.auth_digest(&peer, &mode);
                    let ack = encode_envelope(
                        &serde_json::to_vec(
                            &serde_json::json!({ "result": "0", "authMsgAck": digest }),
                        )
                        .expect("json"),
                        true,
                    );
                    let sequence = self.peer_auth_sequence.unwrap_or(frame.sequence);
                    return Ok(SafetyResult {
                        writes: vec![encode_command(
                            Command::SafetyAuthAck,
                            sequence,
                            &self.encrypt.encrypt(&ack),
                        )?],
                        plaintext: None,
                    });
                }
            }
            return Ok(SafetyResult { writes: vec![], plaintext: None });
        }

        if !self.mutual_auth_complete() {
            return Err(ProtocolError("business command arrived before mutual SafetyAuth".into()));
        }
        let plaintext = self.decrypt_payload(&frame.payload)?;
        Ok(SafetyResult {
            writes: vec![],
            plaintext: Some(CommandFrame {
                command: frame.command,
                sequence: frame.sequence,
                payload: plaintext,
            }),
        })
    }

    pub fn wrap_writes(&mut self, writes: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, ProtocolError> {
        let mut wrapped = Vec::new();
        for wire in writes {
            let mut decoder = CommandFrameBuffer::default();
            let frames = decoder.feed(wire)?;
            if frames.len() != 1 {
                return Err(ProtocolError("outbound command encoding is incomplete".into()));
            }
            let f = &frames[0];
            let cmd = Command::from_u16(f.command)
                .ok_or_else(|| ProtocolError("unknown outbound command".into()))?;
            wrapped.push(encode_command(cmd, f.sequence, &self.encrypt.encrypt(&f.payload))?);
        }
        Ok(wrapped)
    }

    fn decrypt_payload(&mut self, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
        match self.decrypt.as_mut() {
            Some(c) => c.decrypt(payload),
            None => Err(ProtocolError("SafetyData inbound cipher is not selected".into())),
        }
    }

    fn decrypt_envelope(&mut self, payload: &[u8], ack: bool) -> Result<Vec<u8>, ProtocolError> {
        if let Some(c) = self.decrypt.as_mut() {
            return decode_envelope(&c.decrypt(payload)?, Some(ack));
        }
        let mut last_err = ProtocolError("SafetyAuth payload did not decrypt".into());
        let mut chosen: Option<usize> = None;
        let mut decoded: Option<Vec<u8>> = None;
        for (idx, (_mode, cipher)) in self.decrypt_candidates.iter_mut().enumerate() {
            match cipher.decrypt(payload).and_then(|pt| decode_envelope(&pt, Some(ack))) {
                Ok(pt) => {
                    chosen = Some(idx);
                    decoded = Some(pt);
                    break;
                }
                Err(e) => last_err = e,
            }
        }
        if let Some(idx) = chosen {
            let (mode, cipher) = self.decrypt_candidates.remove(idx);
            self.inbound_iv_mode = Some(mode.to_string());
            self.decrypt = Some(cipher);
            self.decrypt_candidates.clear();
            return Ok(decoded.unwrap());
        }
        Err(last_err)
    }

    fn update_phase(&mut self) {
        self.phase = if self.mutual_auth_complete() { "ready" } else { "awaiting-mutual-auth" }.into();
    }

    fn match_auth_ack(&self, received: &str) -> Option<String> {
        let local = self.local_auth_message.as_ref()?;
        for mode in ["ascii-full", "ascii-half", "binary-md5"] {
            let expected = self.auth_digest(local, mode);
            if received.to_lowercase() == expected {
                return Some(mode.to_string());
            }
        }
        None
    }

    fn auth_digest(&self, message: &str, mode: &str) -> String {
        let key: Vec<u8> = match mode {
            "ascii-full" => self.auth_key.clone(),
            "ascii-half" => self.auth_key[..16].to_vec(),
            "binary-md5" => {
                let s = std::str::from_utf8(&self.auth_key).expect("ascii key");
                (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
            }
            _ => panic!("unsupported SafetyAuth key representation"),
        };
        let mut mac = <Hmac::<Sha256> as Mac>::new_from_slice(&key).expect("hmac any key");
        mac.update(message.as_bytes());
        format!("{:x}", mac.finalize().into_bytes())
    }
}