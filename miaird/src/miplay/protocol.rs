//! MiPlay legacy 命令协议编解码（移植自 src/miair_play/miplay/protocol.py）。
//!
//! 帧格式：`0x24 | cmd u16 BE | seq u16 BE | len u32 BE | payload`（上限 4 MiB）。

use std::collections::BTreeMap;
use std::fmt;

use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use sha1::Sha1;

pub const MAGIC: u8 = 0x24;
pub const HEADER_SIZE: usize = 9; // >BHHI
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
pub const DEVICE_INFO_STRING: u8 = 0x0C;
pub const DEVICE_INFO_MAGIC: &[u8] = b"\x00\x01\x55";

pub const OPACK_STRING: u8 = 0x04;
pub const OPACK_U32: u8 = 0x07;
pub const OPACK_U64: u8 = 0x09;
pub const OPACK_DEVICE_STRING: u8 = 0x0C;

/// 线格式违规。
#[derive(Debug, Clone)]
pub struct ProtocolError(pub String);

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for ProtocolError {}

/// MiPlay legacy 命令号（完整 0x0000–0x1403 表，勿增删）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Command {
    Open = 0x0000,
    Close = 0x0002,
    Pause = 0x0004,
    PauseAck = 0x0005,
    Resume = 0x0006,
    ResumeAck = 0x0007,
    SetVolume = 0x000C,
    SetVolumeAck = 0x000D,
    GetVolume = 0x000E,
    GetVolumeAck = 0x000F,
    GetPosition = 0x0010,
    GetPositionAck = 0x0011,
    SetMediaInfo = 0x0012,
    SetMediaInfoAck = 0x0013,
    GetMediaInfo = 0x0014,
    GetMediaInfoAck = 0x0015,
    Heartbeat = 0x001A,
    HeartbeatAck = 0x001B,
    GetState = 0x001C,
    GetStateAck = 0x001D,
    GetDeviceInfo = 0x001E,
    GetDeviceInfoAck = 0x001F,
    Notify = 0x0022,
    LegacyChallenge = 0x0028,
    LegacyChallengeAck = 0x0029,
    AddMirror = 0x002E,
    AddMirrorAck = 0x002F,
    GetMirrorMode = 0x0034,
    GetMirrorModeAck = 0x0035,
    SourceVersion = 0x0036,
    SourceVersionAck = 0x0037,
    SetPlaySource = 0x0040,
    SetPlaySourceAck = 0x0041,
    SetLocalDeviceInfo = 0x0058,
    SetLocalDeviceInfoAck = 0x0059,
    SetPosition = 0x0056,
    SetPositionAck = 0x0057,
    SetMediaState = 0x005E,
    SetMediaStateAck = 0x005F,
    SetMirrorKey = 0x006C,
    SetMirrorKeyAck = 0x006D,
    SourceCapabilityUpdate = 0x0416,
    SourceCapabilityUpdateAck = 0x0417,
    SafetyInfo = 0x1400,
    SafetyInfoAck = 0x1401,
    SafetyAuth = 0x1402,
    SafetyAuthAck = 0x1403,
}

impl TryFrom<u16> for Command {
    type Error = ProtocolError;
    fn try_from(v: u16) -> Result<Self, Self::Error> {
        Self::from_u16(v).ok_or_else(|| ProtocolError(format!("unknown command 0x{v:04x}")))
    }
}

impl Command {
    /// 对照 Python `Command(int)` 的运行时映射（含未定义命令号的拒绝语义）。
    pub fn from_u16(v: u16) -> Option<Self> {
        use Command::*;
        Some(match v {
            0x0000 => Open,
            0x0002 => Close,
            0x0004 => Pause,
            0x0005 => PauseAck,
            0x0006 => Resume,
            0x0007 => ResumeAck,
            0x000C => SetVolume,
            0x000D => SetVolumeAck,
            0x000E => GetVolume,
            0x000F => GetVolumeAck,
            0x0010 => GetPosition,
            0x0011 => GetPositionAck,
            0x0012 => SetMediaInfo,
            0x0013 => SetMediaInfoAck,
            0x0014 => GetMediaInfo,
            0x0015 => GetMediaInfoAck,
            0x001A => Heartbeat,
            0x001B => HeartbeatAck,
            0x001C => GetState,
            0x001D => GetStateAck,
            0x001E => GetDeviceInfo,
            0x001F => GetDeviceInfoAck,
            0x0022 => Notify,
            0x0028 => LegacyChallenge,
            0x0029 => LegacyChallengeAck,
            0x002E => AddMirror,
            0x002F => AddMirrorAck,
            0x0034 => GetMirrorMode,
            0x0035 => GetMirrorModeAck,
            0x0036 => SourceVersion,
            0x0037 => SourceVersionAck,
            0x0040 => SetPlaySource,
            0x0041 => SetPlaySourceAck,
            0x0058 => SetLocalDeviceInfo,
            0x0059 => SetLocalDeviceInfoAck,
            0x0056 => SetPosition,
            0x0057 => SetPositionAck,
            0x005E => SetMediaState,
            0x005F => SetMediaStateAck,
            0x006C => SetMirrorKey,
            0x006D => SetMirrorKeyAck,
            0x0416 => SourceCapabilityUpdate,
            0x0417 => SourceCapabilityUpdateAck,
            0x1400 => SafetyInfo,
            0x1401 => SafetyInfoAck,
            0x1402 => SafetyAuth,
            0x1403 => SafetyAuthAck,
            _ => return None,
        })
    }
}

/// 完整命令帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandFrame {
    pub command: u16,
    pub sequence: u16,
    pub payload: Vec<u8>,
}

pub fn encode_command(command: Command, sequence: u16, payload: &[u8]) -> Result<Vec<u8>, ProtocolError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(ProtocolError("payload exceeds safety limit".into()));
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + payload.len());
    out.push(MAGIC);
    out.extend_from_slice(&(command as u16).to_be_bytes());
    out.extend_from_slice(&sequence.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// 增量式 TCP 帧拆包器；违规即清空缓冲并报错（对齐 Python 语义）。
pub struct CommandFrameBuffer {
    max_payload: usize,
    buffer: Vec<u8>,
}

impl Default for CommandFrameBuffer {
    fn default() -> Self {
        Self::new(MAX_PAYLOAD)
    }
}

impl CommandFrameBuffer {
    pub fn new(max_payload: usize) -> Self {
        Self { max_payload, buffer: Vec::new() }
    }

    pub fn feed(&mut self, data: &[u8]) -> Result<Vec<CommandFrame>, ProtocolError> {
        self.buffer.extend_from_slice(data);
        let mut frames = Vec::new();
        while self.buffer.len() >= HEADER_SIZE {
            if self.buffer[0] != MAGIC {
                self.buffer.clear();
                return Err(ProtocolError("invalid command-frame magic".into()));
            }
            let payload_len = u32::from_be_bytes([
                self.buffer[5], self.buffer[6], self.buffer[7], self.buffer[8],
            ]) as usize;
            if payload_len > self.max_payload {
                self.buffer.clear();
                return Err(ProtocolError("command payload exceeds safety limit".into()));
            }
            let frame_len = HEADER_SIZE + payload_len;
            if self.buffer.len() < frame_len {
                break;
            }
            frames.push(CommandFrame {
                command: u16::from_be_bytes([self.buffer[1], self.buffer[2]]),
                sequence: u16::from_be_bytes([self.buffer[3], self.buffer[4]]),
                payload: self.buffer[HEADER_SIZE..frame_len].to_vec(),
            });
            self.buffer.drain(..frame_len);
        }
        Ok(frames)
    }
}

/// 恢复的 0x0029 小写 HMAC-SHA1 文本：key = md5("0.0.0.0") 的 hex ASCII。
pub fn legacy_challenge_response(challenge: &[u8]) -> Vec<u8> {
    let legacy_key = format!("{:x}", Md5::digest(b"0.0.0.0"));
    let mut mac = Hmac::<Sha1>::new_from_slice(legacy_key.as_bytes()).expect("hmac accepts any key length");
    mac.update(challenge);
    format!("{:x}", mac.finalize().into_bytes()).into_bytes()
}

pub fn encode_scalar(value: u32) -> Vec<u8> {
    let mut out = vec![0u8];
    out.extend_from_slice(&value.to_be_bytes());
    out
}

pub fn decode_scalar(payload: &[u8]) -> Result<u32, ProtocolError> {
    if payload.len() != 5 || payload[0] != 0 {
        return Err(ProtocolError("invalid five-byte scalar".into()));
    }
    Ok(u32::from_be_bytes([payload[1], payload[2], payload[3], payload[4]]))
}

/// GetDeviceInfo 回复体：固定魔术 `00 01 55` + OPack 字段（硬件验证格式）。
pub fn encode_device_info(fields: &[(String, String)]) -> Result<Vec<u8>, ProtocolError> {
    if fields.is_empty() {
        return Err(ProtocolError("device info requires at least one field".into()));
    }
    let mut body = Vec::new();
    for (name, value) in fields {
        let name_bytes = name.as_bytes().to_vec();
        let value_bytes = value.as_bytes().to_vec();
        if !(1..=255).contains(&name_bytes.len()) {
            return Err(ProtocolError("device-info name length out of range".into()));
        }
        if value_bytes.len() > 0xFFFF {
            return Err(ProtocolError("device-info value length out of range".into()));
        }
        body.push(name_bytes.len() as u8);
        body.extend_from_slice(&name_bytes);
        body.push(DEVICE_INFO_STRING);
        body.extend_from_slice(&(value_bytes.len() as u16).to_be_bytes());
        body.extend_from_slice(&value_bytes);
    }
    if body.len() > 0xFFFF {
        return Err(ProtocolError("device-info body length out of range".into()));
    }
    let mut out = DEVICE_INFO_MAGIC.to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}

/// 解析设备信息体（兼容固定魔术与长度前缀两种历史格式）。
pub fn decode_device_info(payload: &[u8]) -> Result<BTreeMap<String, String>, ProtocolError> {
    if payload.len() < 3 {
        return Err(ProtocolError("device-info length header is truncated".into()));
    }
    let body = &payload[3..];
    if &payload[..3] != DEVICE_INFO_MAGIC {
        let declared = u32::from_be_bytes([0, payload[0], payload[1], payload[2]]) as usize;
        if body.len() != declared {
            return Err(ProtocolError(
                "device-info declared length does not match payload".into(),
            ));
        }
    }
    let mut result = BTreeMap::new();
    let mut offset = 0usize;
    while offset < body.len() {
        let name_len = body[offset] as usize;
        offset += 1;
        if name_len == 0 || offset + name_len + 3 > body.len() {
            return Err(ProtocolError("device-info field length is invalid".into()));
        }
        let name = String::from_utf8(body[offset..offset + name_len].to_vec())
            .map_err(|_| ProtocolError("device-info name is not ASCII".into()))?;
        offset += name_len;
        if body[offset] != DEVICE_INFO_STRING {
            return Err(ProtocolError("unsupported device-info value type".into()));
        }
        offset += 1;
        if offset + 2 > body.len() {
            return Err(ProtocolError("device-info value length is truncated".into()));
        }
        let value_len = u16::from_be_bytes([body[offset], body[offset + 1]]) as usize;
        offset += 2;
        if offset + value_len > body.len() {
            return Err(ProtocolError("device-info value length is truncated".into()));
        }
        if result.contains_key(&name) {
            return Err(ProtocolError("duplicate device-info field".into()));
        }
        let value = String::from_utf8(body[offset..offset + value_len].to_vec())
            .map_err(|_| ProtocolError("device-info value is not UTF-8".into()))?;
        result.insert(name, value);
        offset += value_len;
    }
    Ok(result)
}

/// Open 命令载荷：`wfd://<IPv4>:<port>?mirrorMode=<mode>[NUL]`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDeviceRequest {
    pub host: String,
    pub port: u16,
    pub mirror_mode: u16,
}

impl OpenDeviceRequest {
    pub fn parse(payload: &[u8], allow_missing_nul: bool) -> Result<Self, ProtocolError> {
        let has_terminator = payload.last() == Some(&0);
        if !has_terminator && !allow_missing_nul {
            return Err(ProtocolError("Open payload must have one NUL terminator".into()));
        }
        let content = if has_terminator { &payload[..payload.len() - 1] } else { payload };
        if content.contains(&0) {
            return Err(ProtocolError("Open payload contains an embedded NUL".into()));
        }
        let text = String::from_utf8(content.to_vec())
            .map_err(|_| ProtocolError("Open payload is not UTF-8".into()))?;
        let rest = text
            .strip_prefix("wfd://")
            .ok_or_else(|| ProtocolError("invalid Open WFD URL".into()))?;
        let (host_port, mode_str) = rest
            .split_once("?mirrorMode=")
            .ok_or_else(|| ProtocolError("invalid Open WFD URL".into()))?;
        // 严格性对齐原正则：host 无 :/?，mode 全数字
        let (host, port_str) = host_port
            .rsplit_once(':')
            .ok_or_else(|| ProtocolError("invalid Open WFD URL".into()))?;
        if host.is_empty() || host.contains([':', '/', '?']) {
            return Err(ProtocolError("invalid Open WFD URL".into()));
        }
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ProtocolError("invalid Open WFD URL".into()));
        }
        if mode_str.is_empty() || !mode_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ProtocolError("invalid Open WFD URL".into()));
        }
        if !is_ipv4(host) {
            return Err(ProtocolError("Open WFD host must be an IPv4 address".into()));
        }
        let port: u16 = port_str.parse().map_err(|_| ProtocolError("Open WFD port out of range".into()))?;
        if port == 0 {
            return Err(ProtocolError("Open WFD port out of range".into()));
        }
        Ok(Self { host: host.to_string(), port, mirror_mode: mode_str.parse().unwrap_or(0) })
    }
}

fn is_ipv4(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets.iter().all(|o| {
            !o.is_empty() && o.len() <= 3 && o.bytes().all(|b| b.is_ascii_digit())
                && o.parse::<u16>().map(|v| v <= 255).unwrap_or(false)
                // 前导零拒绝（ipaddress 模块语义）
                && !(o.len() > 1 && o.starts_with('0'))
        })
}

pub fn encode_notify_scalar(label: &str, value: u8) -> Result<Vec<u8>, ProtocolError> {
    let label_bytes = label.as_bytes();
    if !(1..=255).contains(&label_bytes.len()) {
        return Err(ProtocolError("notify scalar out of range".into()));
    }
    let mut out = vec![label_bytes.len() as u8];
    out.extend_from_slice(label_bytes);
    out.push(0x03);
    out.push(value);
    Ok(out)
}

/// 29 字节空 mediaInfoEx NOTIFY 载荷（硬件验证参考实现）。
/// HyperOS 消费一条加密空 mediaInfoEx 后才安装 reverse-control / 元数据回调。
pub const EMPTY_MEDIA_INFO_EX: [u8; 29] = *b"\x0bmediaInfoEx\x16\x00\x00\x00\x0c\x06mTitle\x14\x00\x00\x00\x00";

pub fn opack_encode_string_field(key: &str, value: &[u8], value_type: u8) -> Result<Vec<u8>, ProtocolError> {
    let key_bytes = key.as_bytes();
    if !(1..=255).contains(&key_bytes.len()) || value.len() > 0xFFFF {
        return Err(ProtocolError("opack field length out of range".into()));
    }
    let mut out = vec![key_bytes.len() as u8];
    out.extend_from_slice(key_bytes);
    out.push(value_type);
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value);
    Ok(out)
}

/// 字段齐全的空 mediaInfoEx（NOTIFY 6 / Safety 后 / Open 后共用）。
pub fn opack_encode_empty_media_info_ex() -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in [
        ("id", ""),
        ("audioId", ""),
        ("title", ""),
        ("artist", ""),
        ("album", ""),
        ("coverUrl", ""),
        ("duration", "0"),
        ("position", "0"),
        ("state", "0"),
    ] {
        out.extend_from_slice(
            &opack_encode_string_field(key, value.as_bytes(), OPACK_STRING)
                .expect("fixed keys are valid"),
        );
    }
    out
}

/// 解析 `keyLen+key+type+valueLen(2BE)+value` 序列；容忍首块异常字节。
pub fn opack_decode_fields(payload: &[u8]) -> Vec<(String, u8, Vec<u8>)> {
    let mut fields = Vec::new();
    let mut offset = 0usize;
    while offset + 1 < payload.len() {
        let key_len = payload[offset] as usize;
        offset += 1;
        if key_len == 0 || offset + key_len + 3 > payload.len() {
            break;
        }
        let Ok(key) = std::str::from_utf8(&payload[offset..offset + key_len]) else {
            break;
        };
        offset += key_len;
        let value_type = payload[offset];
        let value_len =
            u16::from_be_bytes([payload[offset + 1], payload[offset + 2]]) as usize;
        offset += 3;
        if offset + value_len > payload.len() {
            break;
        }
        fields.push((key.to_string(), value_type, payload[offset..offset + value_len].to_vec()));
        offset += value_len;
    }
    fields
}
