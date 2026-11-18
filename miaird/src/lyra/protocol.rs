//! lyra 应用层协议（移植自 src/miair_play/lyra/protocol.py，全量）。
//!
//! 传输层帧头（4B）: `<kind> 0x04 <u16 BE 整帧总长>`；kind 0x09=物理 / 0x11=逻辑 /
//! 0x21=加密通道。握手：物理 sync_device_info → 逻辑 sync_info → auth_handshake
//! (P-256 ECDH+HKDF) → connect(加密) → 0x21 通道协商。
//!
//! ⚠ 协议陷阱（真机验证，勿改）：
//! - connect request 无条件回 field11 ResponseOfPeerPort（缺失 → 52008）；
//! - mode=4 把 UserInfo 补到 40B（private_data 44B 与真机一致）；
//! - 设备 sync 响应必须回显 PhysConnFrame.field1（否则 16022）；
//! - session_key 按 logical_id 隔离（一条物理连接并发多条逻辑连接）。

use std::collections::HashMap;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use log::{debug, info};
use std::sync::OnceLock;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use rand::RngCore;
use serde_json::Value;
use sha2::Sha256;

use crate::identity::SpeakerIdentity;

pub const TRANSPORT_PHYSICAL: u8 = 0x09;
pub const TRANSPORT_LOGICAL: u8 = 0x11;
pub const TRANSPORT_CHANNEL: u8 = 0x21;

pub const PHYS_SYNC_DEVICE_INFO_REQUEST: u64 = 1;
pub const PHYS_SYNC_DEVICE_INFO_RESPONSE: u64 = 2;
pub const PHYS_KEEP_ALIVE_REQUEST: u64 = 4;
pub const PHYS_KEEP_ALIVE_RESPONSE: u64 = 5;

pub const LOGI_REQUEST: u64 = 1;
pub const LOGI_RESPONSE: u64 = 2;
pub const LOGI_RESPONSE_ACK: u64 = 3;
pub const LOGI_DISCONNECT: u64 = 4;
pub const LOGI_SYNC_INFO: u64 = 5;
pub const LOGI_AUTH_HANDSHAKE: u64 = 6;
pub const LOGI_UPGRADE: u64 = 7;

pub const LOGICAL_TRUST_LOCAL_NETWORK: u64 = 0x40;
pub const DEFAULT_SERVICE_NAME: &[u8] = b"com.milink.service:smartplay";
pub const LYRA_DEVICE_TYPE_SPEAKER: u64 = 0;
pub const DEFAULT_CONTROL_PORT: u16 = 8899;
pub const VERSION_STRING: &[u8] = b"5.1.251.10.fullCnRelease.0616209";

/// FusionPlay lyra.rs 的 HKDF-SHA256 salt。
pub const SESSION_KEY_SALT: &[u8] = &[
    0x5e, 0xd5, 0xa3, 0xf8, 0x36, 0xf6, 0xb5, 0x4f, 0x7b, 0x1e, 0xfa, 0xd0, 0x27, 0x14, 0xd5, 0x17,
    0x7b, 0x8a, 0x1f, 0x0f, 0x19, 0xe3, 0x69, 0xcc, 0x0b, 0xe8, 0xd9, 0x8b, 0xa6, 0x29, 0x73, 0x17,
];

pub const DEFAULT_PEER_CHANNEL_ID: u16 = 274;
pub const CHANNEL_PROTOCOL_RESPONSE_OF_PEER_PORT: u8 = 3;
pub const CONTROL_MAGIC: &[u8] = b"\x01\x01\xff\xff";
pub const CONTROL_CMD_HANDSHAKE: u16 = 3;
pub const CONTROL_CMD_AUTH: u16 = 5;

const PROBE_FILE: &str = "/data/lyra_probe.json";

// ---- protobuf 最小编解码 ---------------------------------------------------

pub fn pb_varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while value >= 0x80 {
        out.push((value & 0x7F) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
    out
}

pub fn pb_var(field: u32, value: u64) -> Vec<u8> {
    let mut out = pb_varint((field as u64) << 3);
    out.extend(pb_varint(value));
    out
}

pub fn pb_bytes(field: u32, value: &[u8]) -> Vec<u8> {
    let mut out = pb_varint(((field as u64) << 3) | 2);
    out.extend(pb_varint(value.len() as u64));
    out.extend_from_slice(value);
    out
}

fn decode_varint(data: &[u8], off: &mut usize) -> Result<u64, String> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    loop {
        if *off >= data.len() {
            return Err("truncated protobuf varint".into());
        }
        let byte = data[*off];
        *off += 1;
        value |= ((byte & 0x7F) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            return Err("protobuf varint too long".into());
        }
    }
}

/// protobuf 字段值（wire1/5 定长类型跳过并记 Fixed）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PbValue {
    Varint(u64),
    Bytes(Vec<u8>),
    Fixed,
}

/// 保序解析 protobuf 字段；非法结构报错（对齐 Python pb_pairs）。
pub fn pb_pairs(data: &[u8]) -> Result<Vec<(u32, PbValue)>, String> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < data.len() {
        let tag = decode_varint(data, &mut off)?;
        let field = (tag >> 3) as u32;
        let wire = tag & 7;
        if field == 0 {
            return Err("invalid protobuf field 0".into());
        }
        match wire {
            0 => {
                let value = decode_varint(data, &mut off)?;
                out.push((field, PbValue::Varint(value)));
            }
            2 => {
                let length = decode_varint(data, &mut off)? as usize;
                if off + length > data.len() {
                    return Err("truncated protobuf bytes".into());
                }
                out.push((field, PbValue::Bytes(data[off..off + length].to_vec())));
                off += length;
            }
            1 => {
                if off + 8 > data.len() {
                    return Err("truncated fixed64".into());
                }
                out.push((field, PbValue::Fixed));
                off += 8;
            }
            5 => {
                if off + 4 > data.len() {
                    return Err("truncated fixed32".into());
                }
                out.push((field, PbValue::Fixed));
                off += 4;
            }
            other => return Err(format!("unsupported protobuf wire type {other}")),
        }
    }
    Ok(out)
}

/// field -> 最后一次出现的值（对齐 Python pb_fields 的 dict 语义）。
pub fn pb_fields(data: &[u8]) -> Result<HashMap<u32, PbValue>, String> {
    Ok(pb_pairs(data)?.into_iter().collect())
}

pub fn nested_bytes(data: &[u8], path: &[u32]) -> Option<Vec<u8>> {
    let mut data = data.to_vec();
    for field in path {
        let value = pb_fields(&data).ok()?.remove(field)?;
        match value {
            PbValue::Bytes(b) => data = b,
            _ => return None,
        }
    }
    Some(data)
}

pub fn varint_field(data: &[u8], wanted: u32, default: u64) -> u64 {
    if let Ok(pairs) = pb_pairs(data) {
        for (field, value) in pairs {
            if field == wanted {
                if let PbValue::Varint(v) = value {
                    return v;
                }
            }
        }
    }
    default
}

pub fn bytes_field(data: &[u8], wanted: u32) -> Option<Vec<u8>> {
    pb_pairs(data).ok()?.into_iter().find_map(|(field, value)| {
        if field == wanted {
            match value {
                PbValue::Bytes(b) => Some(b),
                _ => None,
            }
        } else {
            None
        }
    })
}

pub fn wrap_transport(kind: u8, body: &[u8]) -> Vec<u8> {
    let total = (body.len() + 4) as u16;
    let mut out = vec![kind, 0x04];
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(body);
    out
}

// ---- 帧解析 ---------------------------------------------------------------

/// 逻辑层帧解析结果。
#[derive(Debug, Clone, Default)]
pub struct LogicalFrame {
    pub outer_scalars: Vec<(u32, u64)>,
    pub logical_id: u64,
    pub client_channel: u64,
    pub encrypted: bool,
    pub inner_type: u64,
    pub inner: Vec<u8>,
    pub message: Option<Vec<u8>>,
}

/// 一条物理连接上的 lyra 握手状态（随手机重连重建）。
///
/// 一条物理连接并发多条逻辑连接，每条独立 ECDH —— 必须按 logical_id
/// 保存子状态，否则后一条密钥覆盖前一条，前一条的加密帧报 MAC check failed。
#[derive(Default)]
pub struct PeerState {
    pub session_key: Option<Vec<u8>>,
    pub account_hash: Vec<u8>,
    pub client_channel_id: Option<u64>,
    pub server_channel_id: Option<u64>,
    pub server_port: u16,
    /// negotiate 请求 f4 交付的 32B 控制通道密钥（UDP 8899 kind 0x81 帧用）
    pub control_key: Option<Vec<u8>>,
    pub logicals: HashMap<u64, PeerState>,
    pub channels: HashMap<u64, u64>,
}

impl PeerState {
    pub fn new() -> Self {
        Self { server_port: DEFAULT_CONTROL_PORT, ..Default::default() }
    }

    /// 取（或创建）某条逻辑连接的独立密钥状态；镜像父级 account_hash。
    pub fn for_logical(&mut self, logical_id: u64) -> &mut PeerState {
        let child = self.logicals.entry(logical_id).or_insert_with(PeerState::new);
        if !self.account_hash.is_empty() && child.account_hash.is_empty() {
            child.account_hash = self.account_hash.clone();
        }
        child
    }
}

pub fn parse_physical_frame(body: &[u8]) -> Result<(u64, Option<Vec<u8>>), String> {
    let frame = nested_bytes(body, &[2, 2]).ok_or("missing physical frame")?;
    let mut frame_type = 0u64;
    let mut message = None;
    for (field, value) in pb_pairs(&frame)? {
        if field == 2 {
            if let PbValue::Varint(v) = value {
                frame_type = v;
            }
        } else if field >= 3 {
            if let PbValue::Bytes(b) = value {
                message = Some(b);
            }
        }
    }
    Ok((frame_type, message))
}

/// 不解密地读出 (logical_id=outer.f3, client_channel=outer.f2)。
pub fn peek_logical_outer(body: &[u8]) -> (u64, u64) {
    let outer = match nested_bytes(body, &[2, 1]) {
        Some(b) => b,
        None => return (0, 0),
    };
    let mut logical_id = 0u64;
    let mut client_channel = 0u64;
    if let Ok(pairs) = pb_pairs(&outer) {
        for (field, value) in pairs {
            if let PbValue::Varint(v) = value {
                if field == 3 {
                    logical_id = v;
                } else if field == 2 {
                    client_channel = v;
                }
            }
        }
    }
    (logical_id, client_channel)
}

pub fn parse_logical_frame(body: &[u8], session_key: Option<&[u8]>) -> Result<LogicalFrame, String> {
    let outer = nested_bytes(body, &[2, 1]).ok_or("missing logical frame")?;
    let mut scalars = Vec::new();
    let mut logical_id = 0u64;
    let mut client_channel = 0u64;
    let mut encrypted = false;
    let mut payload: Option<Vec<u8>> = None;
    for (field, value) in pb_pairs(&outer)? {
        match value {
            PbValue::Varint(v) if field <= 4 => {
                scalars.push((field, v));
                if field == 3 {
                    logical_id = v;
                } else if field == 2 {
                    client_channel = v;
                } else if field == 4 {
                    encrypted = v != 0;
                }
            }
            PbValue::Bytes(b) if field == 5 => payload = Some(b),
            _ => {}
        }
    }
    let payload = payload.ok_or("missing logical inner frame")?;
    let inner = if encrypted {
        let key = session_key.ok_or("encrypted logical frame before ECDH")?;
        decrypt_payload(&payload, key)?
    } else {
        payload
    };
    let mut inner_type = 0u64;
    let mut message = None;
    for (field, value) in pb_pairs(&inner)? {
        if field == 1 {
            if let PbValue::Varint(v) = value {
                inner_type = v;
            }
        } else if field >= 2 {
            if let PbValue::Bytes(b) = value {
                message = Some(b);
            }
        }
    }
    Ok(LogicalFrame {
        outer_scalars: scalars,
        logical_id,
        client_channel,
        encrypted,
        inner_type,
        inner: inner.clone(),
        message,
    })
}

pub fn wrap_logical(frame: &LogicalFrame, payload: &[u8]) -> Vec<u8> {
    let mut outer: Vec<u8> = frame
        .outer_scalars
        .iter()
        .flat_map(|(f, v)| pb_var(*f, *v))
        .collect();
    outer.extend(pb_bytes(5, payload));
    wrap_transport(TRANSPORT_LOGICAL, &pb_bytes(2, &pb_bytes(1, &outer)))
}

// ---- 加密（P-256 ECDH + HKDF-SHA256 + AES-256-GCM）-------------------------

pub fn encrypt_payload(payload: &[u8], key: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let cipher = Aes256Gcm::new_from_slice(key).expect("32B key");
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), payload)
        .expect("aes-gcm encrypt with valid key");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    out
}

pub fn decrypt_payload(payload: &[u8], key: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() < 28 {
        return Err("encrypted lyra payload too short".into());
    }
    let cipher = Aes256Gcm::new_from_slice(key).expect("32B key");
    cipher
        .decrypt(Nonce::from_slice(&payload[..12]), &payload[12..])
        .map_err(|_| "GCM MAC check failed".to_string())
}

/// 返回 (session_key, server_public_sec1)。
fn derive_session_key(
    client_public: &[u8],
    client_nonce: &[u8],
    server_nonce: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    if client_nonce.len() != 32 || client_public.len() != 65 || client_public[0] != 4 {
        return Err("invalid P-256 client notify".into());
    }
    let peer = p256::PublicKey::from_sec1_bytes(client_public)
        .map_err(|_| "invalid P-256 client public key".to_string())?;
    let server_secret = p256::SecretKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let server_public = server_secret.public_key().to_encoded_point(false);
    let shared = p256::ecdh::diffie_hellman(&server_secret.to_nonzero_scalar(), peer.as_affine());
    let hk = Hkdf::<Sha256>::new(Some(SESSION_KEY_SALT), shared.raw_secret_bytes());
    let mut session_key = [0u8; 32];
    hk.expand(&[client_nonce, server_nonce].concat(), &mut session_key)
        .expect("hkdf expand 32B");
    Ok((session_key.to_vec(), server_public.as_bytes().to_vec()))
}

// ---- 响应构造 -------------------------------------------------------------

pub fn build_device_sync_response(identity: &SpeakerIdentity, body: &[u8], state: &mut PeerState) -> Vec<u8> {
    /// sync_device_info_response：完整设备信息（名字/类型/账号哈希）。
    /// device.field6 是手机读取的显示名；field5 是 lyra 设备类型（Speaker=0）。
    let mut account_hash = Vec::new();
    if let Some(request) = nested_bytes(body, &[2, 2, 3]) {
        if let Some(device) = bytes_field(&request, 2) {
            account_hash = bytes_field(&device, 4).unwrap_or_default();
        }
    }
    state.account_hash = account_hash.clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let device_id = identity.device_id().into_bytes();
    let name = identity.display_name.as_bytes().to_vec();
    let platform = b"Linux";
    let detail = [pb_bytes(1, platform), pb_bytes(2, b"MiAirPlay")].concat();
    let device: Vec<u8> = [
        pb_var(1, now),
        pb_bytes(2, &device_id),
        pb_bytes(4, &account_hash),
        pb_var(5, LYRA_DEVICE_TYPE_SPEAKER),
        pb_bytes(6, &name),
        pb_bytes(8, platform),
        pb_var(9, 0x40080),
        pb_bytes(10, &detail),
        pb_bytes(11, VERSION_STRING),
        pb_bytes(12, &pb_var(1, 1)),
    ]
    .concat();
    let response: Vec<u8> = [pb_var(1, now), pb_bytes(2, &device), pb_var(3, 0x100), pb_var(5, 0)].concat();
    // PhysConnFrame.field1 原样回显手机的握手标识（不 echo 手机报 16022）
    let echo_id = nested_bytes(body, &[2, 2])
        .map(|phys| varint_field(&phys, 1, 1))
        .unwrap_or(1);
    let physical: Vec<u8> = [
        pb_var(1, echo_id),
        pb_var(2, PHYS_SYNC_DEVICE_INFO_RESPONSE),
        pb_bytes(4, &response),
    ]
    .concat();
    wrap_transport(TRANSPORT_PHYSICAL, &pb_bytes(2, &pb_bytes(2, &physical)))
}

pub fn build_keep_alive_response(request: Option<&[u8]>) -> Vec<u8> {
    let mut physical = pb_var(2, PHYS_KEEP_ALIVE_RESPONSE);
    if let Some(req) = request {
        if !req.is_empty() {
            physical.extend(pb_bytes(7, req));
        }
    }
    wrap_transport(TRANSPORT_PHYSICAL, &pb_bytes(2, &pb_bytes(2, &physical)))
}

pub fn build_logical_sync_response(frame: &LogicalFrame) -> Vec<u8> {
    /// inner_type=5 (SYNC_INFO)：回 timeout + trust_level + service_name。
    let sync = frame.message.clone().unwrap_or_default();
    let timeout = varint_field(&sync, 1, 10_000);
    let service = bytes_field(&sync, 4).unwrap_or_else(|| DEFAULT_SERVICE_NAME.to_vec());
    let response_sync: Vec<u8> = [
        pb_var(1, timeout),
        pb_var(2, LOGICAL_TRUST_LOCAL_NETWORK),
        pb_bytes(4, &service),
    ]
    .concat();
    let response_inner = [pb_var(1, LOGI_SYNC_INFO), pb_bytes(6, &response_sync)].concat();
    wrap_logical(frame, &response_inner)
}

pub fn build_auth_server_notify(frame: &LogicalFrame, state: &mut PeerState) -> Result<Vec<u8>, String> {
    /// inner_type=6：完成 P-256 密钥协商并保存 session_key。
    let auth = frame.message.clone().ok_or("missing lyra auth frame")?;
    let key_index = varint_field(&auth, 1, 0);
    let handshake = bytes_field(&auth, 2).ok_or("missing auth handshake")?;
    let key_agree = bytes_field(&handshake, 8).or_else(|| bytes_field(&handshake, 6)).ok_or("missing key-agree frame")?;
    let client_notify = bytes_field(&key_agree, 2).ok_or("missing client notify")?;
    let supported = bytes_field(&client_notify, 1).ok_or("missing cipher suites")?;
    let client_nonce = bytes_field(&supported, 2).ok_or("missing client nonce / public key")?;
    let generic_key = bytes_field(&supported, 5);
    let client_public = generic_key.and_then(|g| bytes_field(&g, 2));
    let client_public = client_public.ok_or("missing client nonce / public key")?;

    let mut server_nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut server_nonce);
    let (session_key, server_public) = derive_session_key(&client_public, &client_nonce, &server_nonce)?;
    state.session_key = Some(session_key.clone());

    let generic_public = [pb_var(1, 1), pb_bytes(2, &server_public)].concat();
    let selected: Vec<u8> = [
        pb_var(1, 1),
        pb_bytes(2, &server_nonce),
        pb_var(3, 32),
        pb_var(4, 2),
        pb_bytes(5, &generic_public),
    ]
    .concat();
    let server_notify = pb_bytes(1, &selected);
    let key_agree_response = [pb_var(1, 2), pb_bytes(3, &server_notify)].concat();
    let handshake_response = [pb_var(1, 5), pb_var(2, 6), pb_bytes(8, &key_agree_response)].concat();
    let auth_response = [pb_var(1, key_index), pb_bytes(2, &handshake_response)].concat();
    let inner = [pb_var(1, LOGI_AUTH_HANDSHAKE), pb_bytes(7, &auth_response)].concat();
    Ok(wrap_logical(frame, &inner))
}

/// ChannelProto.UserInfo 里的 peer-port 协商（缺失会让手机报 52008）。
///
/// 本机 HyperOS 的 connect request 不发 field10，但手机仍等 field11 的
/// ResponseOfPeerPort —— 因此无条件构造响应。mode=4（默认）同时把 UserInfo
/// 补到 40B（private_data 44B，与真机一致）。
fn build_logical_connect_response(request: &[u8], client_channel_hint: u64) -> Result<(Vec<u8>, Option<(u64, u64, u16)>), String> {
    let request_user_info = bytes_field(request, 3).ok_or("missing user info")?;
    let client_channel_id = match bytes_field(&request_user_info, 10) {
        Some(request_peer_port) => varint_field(&request_peer_port, 1, 1),
        None => {
            if client_channel_hint != 0 {
                client_channel_hint
            } else {
                1
            }
        }
    };
    let server_channel_id = 1u64;
    let response_peer_port: Vec<u8> = [
        pb_var(1, client_channel_id),
        pb_var(2, server_channel_id),
        pb_var(3, DEFAULT_CONTROL_PORT as u64),
        pb_var(5, 1),
        pb_var(6, 0),
    ]
    .concat();
    let mode = probe_int("connect_mode", 4);
    let mut response_user_info: Vec<u8> = Vec::new();
    if mode == 0 {
        // 原样回显手机 UserInfo（跳过 f10/f11 与定长字段）
        for (field, value) in pb_pairs(&request_user_info)? {
            if field == 10 || field == 11 || value == PbValue::Fixed {
                continue;
            }
            match value {
                PbValue::Varint(v) => response_user_info.extend(pb_var(field, v)),
                PbValue::Bytes(b) => response_user_info.extend(pb_bytes(field, &b)),
                PbValue::Fixed => {}
            }
        }
    } else if mode == 1 {
        // 只保留 f1/f2，丢弃 95B 的 userData
        for (field, value) in pb_pairs(&request_user_info)? {
            if field != 1 && field != 2 || value == PbValue::Fixed {
                continue;
            }
            match value {
                PbValue::Varint(v) => response_user_info.extend(pb_var(field, v)),
                PbValue::Bytes(b) => response_user_info.extend(pb_bytes(field, &b)),
                PbValue::Fixed => {}
            }
        }
    }
    if mode == 0 || mode == 1 || mode == 3 || mode == 4 {
        response_user_info.extend(pb_bytes(11, &response_peer_port));
    }
    if mode == 4 {
        // UserInfo 补到 40B，令 private_data 恰好 44B（真机值）
        let target = 40usize;
        if response_user_info.len() < target {
            let pad = target - response_user_info.len() - 2;
            if pad > 0 {
                response_user_info.extend(pb_bytes(15, &vec![0u8; pad]));
            }
        }
    }
    if mode == 2 {
        return Ok((
            pb_var(1, 0),
            Some((client_channel_id, server_channel_id, DEFAULT_CONTROL_PORT)),
        ));
    }
    let response = [pb_var(1, 0), pb_bytes(2, &response_user_info)].concat();
    Ok((response, Some((client_channel_id, server_channel_id, DEFAULT_CONTROL_PORT))))
}

pub fn build_connect_success_response(frame: &LogicalFrame, state: &mut PeerState) -> Result<Vec<u8>, String> {
    /// inner_type=1 (加密 REQUEST)：回 inner_type=2 的加密 RESPONSE。
    let session_key = state
        .session_key
        .clone()
        .ok_or("missing lyra session key")?;
    let (connect_response, peer_port) =
        build_logical_connect_response(frame.message.as_deref().unwrap_or(&[]), frame.client_channel)?;
    if let Some((client, server, port)) = peer_port {
        state.client_channel_id = Some(client);
        state.server_channel_id = Some(server);
        state.server_port = port;
    }
    let plain = [pb_var(1, LOGI_RESPONSE), pb_bytes(3, &connect_response)].concat();
    Ok(wrap_logical(frame, &encrypt_payload(&plain, &session_key)))
}

// ---- 通道协商（0x21）-------------------------------------------------------

/// 运行时诊断开关（/data/lyra_probe.json），缺省即正式行为。
pub fn probe_config() -> serde_json::Map<String, serde_json::Value> {
    match std::fs::read_to_string(PROBE_FILE) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => Default::default(),
    }
}

pub fn probe_int(name: &str, default: u64) -> u64 {
    probe_config()
        .get(name)
        .and_then(|v| v.as_u64())
        .unwrap_or(default)
}

pub fn build_channel_negotiate_response(
    plain: &[u8],
    client_channel_hint: u64,
    peer_channel_id: u16,
    port: u16,
    f1_mode: u64,
    channel_id: u8,
) -> Vec<u8> {
    let mut header = if plain.len() >= 16 {
        plain[..16].to_vec()
    } else {
        vec![0u8; 16]
    };
    let req_body: &[u8] = if plain.len() > 16 { &plain[16..] } else { &[] };
    // 对齐 Python `or` 链：f1 → hint → 1
    let req_f1 = {
        let f1 = varint_field(req_body, 1, 0);
        let hint = if f1 != 0 { f1 } else { client_channel_hint };
        if hint != 0 {
            hint
        } else {
            1
        }
    };
    let client_id = match f1_mode {
        1 => {
            if channel_id != 0 {
                channel_id as u64
            } else {
                req_f1
            }
        }
        2 => {
            let f2 = varint_field(req_body, 2, 0);
            if f2 != 0 {
                f2
            } else {
                req_f1
            }
        }
        3 => 1,
        _ => req_f1,
    };
    let response: Vec<u8> = [
        pb_var(1, client_id),
        pb_var(2, peer_channel_id as u64),
        pb_var(3, port as u64),
        pb_var(5, 1),
        pb_var(6, 0),
    ]
    .concat();
    header[2] = CHANNEL_PROTOCOL_RESPONSE_OF_PEER_PORT;
    header[4] = ((16 + response.len()) >> 8) as u8;
    header[5] = ((16 + response.len()) & 0xFF) as u8;
    [header.as_slice(), response.as_slice()].concat()
}

pub fn wrap_channel_response(channel_id: u8, plain: &[u8], key: &[u8]) -> Vec<u8> {
    // 0x21 帧：`21 04 <u16 BE 整帧总长> <channel_id> <AES-GCM ...>`
    let mut body = vec![channel_id];
    body.extend(encrypt_payload(plain, key));
    wrap_transport(TRANSPORT_CHANNEL, &body)
}

// ---- UDP 8899 控制通道帧 ---------------------------------------------------

pub fn parse_control_frame(plain: &[u8]) -> Option<(u16, &[u8])> {
    if plain.len() < 26 || &plain[..4] != CONTROL_MAGIC {
        return None;
    }
    let cmd = u16::from_be_bytes([plain[18], plain[19]]);
    let json_len = u16::from_be_bytes([plain[24], plain[25]]) as usize;
    let end = (26 + json_len).min(plain.len());
    Some((cmd, &plain[26..end]))
}

pub fn build_control_frame(cmd: u16, payload: &[u8], seq: u32) -> Vec<u8> {
    let total = 26 + payload.len();
    let mut out = CONTROL_MAGIC.to_vec();
    out.extend_from_slice(&((total - 8) as u32).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0x0100u16.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&((total - 18) as u16).to_be_bytes());
    out.extend_from_slice(&cmd.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn build_control_auth_response(req_plain: &[u8], our_ip: &str, mode: u64) -> Option<Vec<u8>> {
    let (cmd, payload) = parse_control_frame(req_plain)?;
    if cmd != CONTROL_CMD_AUTH {
        return None;
    }
    let info: Value = serde_json::from_slice(payload).unwrap_or_default();
    match mode {
        1 => Some(req_plain.to_vec()),
        2 => {
            let mut out = if info.is_object() {
                info.clone()
            } else {
                serde_json::Value::Object(Default::default())
            };
            out["wlan0ip"] = Value::String(our_ip.to_string());
            Some(build_control_frame(CONTROL_CMD_AUTH, out.to_string().as_bytes(), 0x0001_0000))
        }
        3 => {
            let auth_key = info.get("authKey").and_then(|v| v.as_str()).unwrap_or("");
            let body = format!("{{\"wlan0ip\":\"{our_ip}\",\"authKey\":\"{auth_key}\"}}");
            Some(build_control_frame(CONTROL_CMD_AUTH, body.as_bytes(), 0x0001_0000))
        }
        4 => Some(build_control_frame(CONTROL_CMD_AUTH, b"{\"result\":\"0\"}", 0x0001_0000)),
        5 => Some(build_control_frame(CONTROL_CMD_AUTH, b"", 0x0001_0000)),
        _ => None,
    }
}

// ---- 顶层分发 -------------------------------------------------------------

pub fn handle_payload(
    frame: &[u8],
    state: &mut PeerState,
    identity: &SpeakerIdentity,
) -> Result<Option<Vec<Vec<u8>>>, String> {
    /// 按传输层 kind / 帧类型返回响应字节；无需回复时返回 None。
    if frame.len() < 4 || frame[1] != 0x04 {
        return Err("invalid lyra transport header".into());
    }
    let declared = u16::from_be_bytes([frame[2], frame[3]]) as usize;
    if declared != frame.len() {
        return Err(format!("transport length mismatch: {declared} != {}", frame.len()));
    }
    let kind = frame[0];
    let body = &frame[4..];

    if kind == TRANSPORT_PHYSICAL {
        let (frame_type, message) = parse_physical_frame(body)?;
        if frame_type == PHYS_SYNC_DEVICE_INFO_REQUEST {
            return Ok(Some(vec![build_device_sync_response(identity, body, state)]));
        }
        if frame_type == PHYS_KEEP_ALIVE_REQUEST {
            return Ok(Some(vec![build_keep_alive_response(message.as_deref())]));
        }
        return Ok(None);
    }

    if kind == TRANSPORT_LOGICAL {
        let (logical_id, client_channel) = peek_logical_outer(body);
        let child_key = {
            let parent_key = state.session_key.clone();
            let child = state.for_logical(logical_id);
            // 兼容早期单逻辑连接：子状态无密钥时退回物理连接的镜像密钥
            let key = child.session_key.clone().or(parent_key);
            if key.is_some() {
                child.session_key = key.clone();
            }
            key
        };
        let logical = parse_logical_frame(body, child_key.as_deref())?;
        if logical.client_channel != 0 {
            state.channels.insert(logical.client_channel, logical_id);
        }
        info!(
            "lyra 逻辑帧 inner_type={} encrypted={} logical_id=0x{:x} channel={} message={}B",
            logical.inner_type,
            logical.encrypted,
            logical.logical_id,
            logical.client_channel,
            logical.message.as_ref().map(|m| m.len()).unwrap_or(0)
        );
        if logical.encrypted {
            // S1-13：解密后的 inner/message 含密钥材料与认证载荷，默认只 debug!
            // （默认日志级别不输出）；MIAIR_DEBUG_PAYLOAD=1 才完整输出。
            if crate::lyra::server::debug_payload_enabled() {
                info!("lyra 解密 inner={}", hex_encode(&logical.inner));
                info!(
                    "lyra 解密 message={}",
                    logical.message.as_ref().map(|m| hex_encode(m)).unwrap_or_default()
                );
            } else {
                debug!(
                    "lyra 解密 inner={}B message={}B",
                    logical.inner.len(),
                    logical.message.as_ref().map(|m| m.len()).unwrap_or(0)
                );
            }
        }
        match logical.inner_type {
            LOGI_SYNC_INFO => {
                return Ok(Some(vec![build_logical_sync_response(&logical)]));
            }
            LOGI_AUTH_HANDSHAKE => {
                let response = build_auth_server_notify(&logical, &mut state.for_logical(logical_id))?;
                // 镜像，兼容单连接调用方
                state.session_key = state
                    .logicals
                    .get(&logical_id)
                    .and_then(|c| c.session_key.clone());
                info!(
                    "lyra 安全通道已建立: logical_id=0x{:x} session_key={}B",
                    logical_id,
                    state.session_key.as_ref().map(|k| k.len()).unwrap_or(0)
                );
                return Ok(Some(vec![response]));
            }
            LOGI_REQUEST if logical.encrypted => {
                let (response, client_channel_id, server_channel_id) = {
                    let child = state.for_logical(logical_id);
                    let response = build_connect_success_response(&logical, child)?;
                    (
                        response,
                        child.client_channel_id.clone(),
                        child.server_channel_id.clone(),
                    )
                };
                state.client_channel_id = client_channel_id;
                state.server_channel_id = server_channel_id;
                if client_channel != 0 {
                    state.channels.insert(client_channel, logical_id);
                }
                let client = state.client_channel_id.map(|v| v.to_string()).unwrap_or_else(|| "None".into());
                let server = state.server_channel_id.map(|v| v.to_string()).unwrap_or_else(|| "None".into());
                let port = state.server_port;
                info!(
                    "lyra 逻辑连接已接受: logical_id=0x{:x} client_channel={client} server_channel={server} port={port}",
                    logical_id
                );
                return Ok(Some(vec![response]));
            }
            // 3 = confirm、4 = disconnect、其余未定义类型：无需回复
            _ => return Ok(None),
        }
    }

    if kind == TRANSPORT_CHANNEL {
        // 0x21 通道帧：手机在 OnChannelConfirm 后发 negotiate 并启动 25s 定时器；
        // 不回响应就报 52008 channel negotiate timeout 并移除投送入口。
        if body.len() > 1 {
            let channel_id = body[0];
            let payload = &body[1..];
            // 候选密钥：先按 channels 映射的 logical，再试物理连接与所有 logical
            let mut candidates: Vec<Vec<u8>> = Vec::new();
            if let Some(logical_id) = state.channels.get(&(channel_id as u64)) {
                if let Some(child) = state.logicals.get(logical_id) {
                    if let Some(key) = &child.session_key {
                        candidates.push(key.clone());
                    }
                }
            }
            if let Some(key) = &state.session_key {
                if !candidates.contains(key) {
                    candidates.push(key.clone());
                }
            }
            for child in state.logicals.values() {
                if let Some(key) = &child.session_key {
                    if !candidates.contains(key) {
                        candidates.push(key.clone());
                    }
                }
            }
            for key in candidates {
                let plain = match decrypt_payload(payload, &key) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                // S1-13：解密后的通道协商载荷默认 debug! 摘要；只有
                // MIAIR_DEBUG_PAYLOAD=1 才完整输出（含 32B 控制密钥明文）。
                if crate::lyra::server::debug_payload_enabled() {
                    info!(
                        "lyra 加密通道帧 channel_id={} 解密 {}B: {}",
                        channel_id,
                        plain.len(),
                        hex_encode(&plain)
                    );
                } else {
                    debug!(
                        "lyra 加密通道帧 channel_id={} 解密 {}B",
                        channel_id,
                        plain.len()
                    );
                }
                // negotiate 请求 protobuf：f4 = 32B 控制通道密钥
                let req_body: &[u8] = if plain.len() > 16 { &plain[16..] } else { &[] };
                if let Some(ctrl_key) = bytes_field(req_body, 4) {
                    if ctrl_key.len() == 32 {
                        state.control_key = Some(ctrl_key.clone());
                        // S1-13：密钥只给长度 + 前 4 字节 hex，绝不整段输出
                        debug!(
                            "lyra 控制通道密钥已保存 {}B[{}…]",
                            ctrl_key.len(),
                            hex_encode(&ctrl_key[..4])
                        );
                    }
                }
                // neg_mode 只是诊断开关：0 关闭响应，其余值都回唯一正式响应
                if probe_int("neg_mode", 1) == 0 {
                    return Ok(None);
                }
                let peer_channel_id = probe_int("peer_id", DEFAULT_PEER_CHANNEL_ID as u64) as u16;
                let server_port = probe_int("neg_port", DEFAULT_CONTROL_PORT as u64) as u16;
                let f1_mode = probe_int("neg_f1_mode", 0);
                let response_plain = build_channel_negotiate_response(
                    &plain,
                    state.client_channel_id.unwrap_or(0),
                    peer_channel_id,
                    server_port,
                    f1_mode,
                    channel_id,
                );
                info!(
                    "lyra 通道协商响应 channel_id={} peer_channel={} port={} {}B",
                    channel_id,
                    peer_channel_id,
                    server_port,
                    response_plain.len()
                );
                return Ok(Some(vec![wrap_channel_response(channel_id, &response_plain, &key)]));
            }
        }
        return Ok(None);
    }

    Ok(None)
}

fn hex_encode(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}
