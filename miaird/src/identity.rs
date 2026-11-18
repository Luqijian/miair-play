//! 虚拟设备身份（移植自 src/miair_play/miplay/identity.py）。
//!
//! 按真实小米智能音箱 Pro 抓包对齐的 TXT/appsData/AppData 生成。
//! 关键事实：实例名 = device_id = MAC[2:6] 大写 hex；idHash 无法从 MAC/UUID
//! 推导，取随机 3 字节 b64，但 mDNS 与 5355 通道必须逐字节一致（手机校验点）。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rand::RngCore;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// 真机抓包常量
// ---------------------------------------------------------------------------

/// mi-connect appsData 固定头部：`01 66` 之后载荷以 0000+端口(8899) 开头
pub const APPSDATA_HEADER: &[u8] = b"\x01\x66";
pub const APPSDATA_TAIL_CONST: &[u8] =
    b"\x00\x00\x01\x9f\x47\x04\x9b\xa4\x00\x00\x00\x00\x00\x00\x00\x00\x01";
pub const MICO_JSON_TEMPLATE: &str = "{\n\t\"mico\": {\n\t\t\"device_id\": \"{uuid}\" \n\t} \n} \n";

/// lyra AppData 常量块（device_id 字节之后、名称之前）
pub const LYRA_HEAD: &[u8] = b"\x00\x40\x05";
pub const LYRA_MID: &[u8] = b"\x00\x02\x01\x04\x0a\x03\x01\xee\x15\x01\x01\x40\x02";

pub const DEFAULT_VERSION: &str = "196608";
pub const DEFAULT_APPS: &str = "[5]";
pub const DEFAULT_FLAGS: &str = "AA==";
pub const DEFAULT_DEV: &str = "4";
pub const DEFAULT_SEC: &str = "0";
pub const DEFAULT_MEDIUM_TYPE: &str = "256";

/// device_id = MAC 后 4 字节大写 hex（真机规则）。
pub fn make_device_id(mac: &[u8]) -> String {
    mac[2..6].iter().map(|b| format!("{b:02X}")).collect()
}

/// mac TXT = base64(mac[0:3]) + base64(mac[3:6])（真机规则，已验证）。
pub fn encode_mac_txt(mac: &[u8]) -> String {
    format!("{}{}", B64.encode(&mac[0..3]), B64.encode(&mac[3..6]))
}

/// 4 字符 idHash：真机值不可从 MAC/UUID 推导，取随机但跨通道一致。
pub fn make_id_hash() -> String {
    let mut bytes = [0u8; 3];
    rand::thread_rng().fill_bytes(&mut bytes);
    B64.encode(bytes)
}

// ---------------------------------------------------------------------------
// S1-15 身份持久化：/data/identity.json
//
// id_hash 是每进程随机的，重启即换——手机妙播按 (device_id, idHash) 认设备，
// 频繁变化会触发重新配对/面板刷新。持久化后同一虚拟设备跨进程复用同一
// id_hash（旧设备零操作迁移兼容：首次写入即固定，之后不再变化）。
// 文件字段：device_id / uuid / id_hash / saved_at。uuid 本身已是 v5 确定性值，
// 持久化只为完整记录。写入失败仅 warn，不阻断启动。
// ---------------------------------------------------------------------------

static DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// 进程启动时由 main.rs 注入数据目录（env MIAIR_DATA_DIR 或 /data）。
pub fn set_data_dir(dir: std::path::PathBuf) {
    let _ = DATA_DIR.set(dir);
}

fn identity_json_path() -> Option<std::path::PathBuf> {
    DATA_DIR.get().map(|dir| dir.join("identity.json"))
}

fn saved_at_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 取（必要时生成并落盘）与 device_id 绑定的持久 id_hash。
///
/// 文件存在且 device_id 匹配 → 复用；否则生成新的并原子写回
/// （先 .tmp 再 rename；Windows std::fs::rename 覆盖已存在目标）。
pub fn persistent_id_hash(device_id: &str, device_uuid: &str) -> String {
    let Some(path) = identity_json_path() else {
        return make_id_hash();
    };
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(record) = serde_json::from_str::<serde_json::Value>(&text) {
            let saved_id = record.get("device_id").and_then(|v| v.as_str());
            if saved_id == Some(device_id) {
                if let Some(hash) = record.get("id_hash").and_then(|v| v.as_str()) {
                    if !hash.is_empty() {
                        return hash.to_string();
                    }
                }
            }
        }
    }
    let id_hash = make_id_hash();
    let record = serde_json::json!({
        "device_id": device_id,
        "uuid": device_uuid,
        "id_hash": id_hash,
        "saved_at": saved_at_secs(),
    });
    let tmp = path.with_extension("json.tmp");
    let write = std::fs::write(&tmp, serde_json::to_string_pretty(&record).unwrap_or_default())
        .and_then(|_| std::fs::rename(&tmp, &path));
    match write {
        Ok(()) => log::info!(
            "身份持久化: {} → {}（idHash={} 跨进程固定）",
            device_id,
            path.display(),
            id_hash
        ),
        Err(e) => log::warn!("identity.json 写入失败（仅本次会话生效）: {e}"),
    }
    id_hash
}

#[cfg(test)]
mod tests {
    use super::*;

    // S1-15：持久化往返——首次生成落盘，二次读取复用同一 id_hash。
    // DATA_DIR 是 OnceLock，只允许一个测试注入（放到单个测试里做往返）。
    #[test]
    fn id_hash_persists_across_calls() {
        let dir = std::env::temp_dir().join(format!("miaird-identity-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create tmp dir");
        set_data_dir(dir.clone());
        let device_id = "5A50D40F";
        let uuid = uuid_for(device_id);
        let first = persistent_id_hash(device_id, &uuid);
        let second = persistent_id_hash(device_id, &uuid);
        assert_eq!(first, second, "同一 device_id 必须复用持久 id_hash");
        let text = std::fs::read_to_string(dir.join("identity.json")).expect("identity.json");
        let record: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(record["device_id"], device_id);
        assert_eq!(record["uuid"], uuid);
        assert_eq!(record["id_hash"], first.as_str());
        assert!(record["saved_at"].as_u64().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub fn build_mico_json(device_uuid: &str) -> Vec<u8> {
    MICO_JSON_TEMPLATE.replace("{uuid}", device_uuid).into_bytes()
}

fn uuid_for(device_id: &str) -> String {
    /// 由 device_id 确定性生成 UUID（真实设备是随机 UUID，这里求稳定）。
    Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("miair-play:{device_id}").as_bytes()).to_string()
}

/// _mi-connect TXT 的 appsData（104 字节，真机模板）。
pub fn build_appdata(mac: &[u8], device_uuid: &str) -> Vec<u8> {
    let payload: Vec<u8> = [
        b"\x00\x00\x22\xc3".as_slice(),
        mac,
        APPSDATA_TAIL_CONST,
        build_mico_json(device_uuid).as_slice(),
    ]
    .concat();
    assert!(payload.len() == 0x66, "appsData payload len {} != 102", payload.len());
    [APPSDATA_HEADER, payload.as_slice()].concat()
}

/// _lyra-mdns TXT 的 AppData（真机模板，~196 字节）。
///
/// 结构: `00 40 05 | device_id(4B) | 12B 常量 | len(1)+name | 0x24 len wlanMac JSON
/// | 0x24 len appsData 载荷(含 mico JSON)`
pub fn build_lyra_appdata(mac: &[u8], device_id: &str, display_name: &str) -> Vec<u8> {
    let device_id_bytes = hex_to_bytes(device_id);
    let name_bytes = display_name.as_bytes();
    let wlan_json: Vec<u8> = [
        b"{\n\t\"wlanMac\": \"".as_slice(),
        mac_to_upper_hex_colon(mac).as_bytes(),
        b"\" \n} \n".as_slice(),
    ]
    .concat();
    let mico_inner = build_mico_json(&uuid_for(device_id));
    // 内嵌 appsData 载荷: 端口 + MAC + 常量 + mico JSON（去掉 01 66 头与 0000）
    let apps_payload: Vec<u8> = [
        b"\x22\xc3".as_slice(),
        mac,
        APPSDATA_TAIL_CONST,
        mico_inner.as_slice(),
    ]
    .concat();
    [
        LYRA_HEAD,
        device_id_bytes.as_slice(),
        LYRA_MID,
        &[name_bytes.len() as u8],
        name_bytes,
        b"\x24",
        &[wlan_json.len() as u8],
        wlan_json.as_slice(),
        b"\x24",
        &[apps_payload.len() as u8],
        apps_payload.as_slice(),
    ]
    .concat()
}

/// 真机 DebugInfo 的 IP 混淆：中间两段做 数字→'#'+数字 的字符映射，首尾保持数字。
/// 例: 192.168.110.38 -> 192.$)+.$$.38
pub fn debug_info(ipv4: &str) -> String {
    format!("{{msg:reply, ifname:wlan0, v4:{}, v6:}}", obfuscate_ip(ipv4))
}

fn obfuscate_ip(ip: &str) -> String {
    let octets: Vec<&str> = ip.split('.').collect();
    if octets.len() != 4 {
        return ip.to_string();
    }
    let encode_seg = |seg: &str| -> String {
        seg.chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    char::from_u32('#' as u32 + c.to_digit(10).unwrap_or(0)).unwrap_or(c)
                } else {
                    c
                }
            })
            .collect()
    };
    format!(
        "{}.{}.{}.{}",
        octets[0],
        encode_seg(octets[1]),
        encode_seg(octets[2]),
        octets[3]
    )
}

/// 一个虚拟妙播音箱的完整身份。
pub struct SpeakerIdentity {
    pub mac: Vec<u8>,
    pub display_name: String,
    pub address: String,
    pub control_port: u16,
    pub coap_port: u16,
    pub mdns_port: u16,
    pub version: String,
    pub apps: String,
    pub flags: String,
    pub dev: String,
    pub sec: String,
    pub id_hash: String,
}

impl SpeakerIdentity {
    pub fn new(mac: Vec<u8>, display_name: &str, address: &str) -> Self {
        Self {
            mac,
            display_name: display_name.to_string(),
            address: address.to_string(),
            control_port: 8899,
            coap_port: 56666,
            mdns_port: 5353,
            version: DEFAULT_VERSION.into(),
            apps: DEFAULT_APPS.into(),
            flags: DEFAULT_FLAGS.into(),
            dev: DEFAULT_DEV.into(),
            sec: DEFAULT_SEC.into(),
            id_hash: make_id_hash(),
        }
    }

    pub fn device_id(&self) -> String {
        make_device_id(&self.mac)
    }

    pub fn device_uuid(&self) -> String {
        uuid_for(&self.device_id())
    }

    pub fn mac_txt(&self) -> String {
        encode_mac_txt(&self.mac)
    }

    pub fn appsdata(&self) -> Vec<u8> {
        build_appdata(&self.mac, &self.device_uuid())
    }

    pub fn lyra_appdata(&self) -> Vec<u8> {
        build_lyra_appdata(&self.mac, &self.device_id(), &self.display_name)
    }

    /// _mi-connect TXT 条目（`k=v` 字节串列表）。
    pub fn mi_connect_txt(&self) -> Vec<Vec<u8>> {
        let entries = [
            ("version", self.version.clone()),
            ("apps", self.apps.clone()),
            ("flags", self.flags.clone()),
            ("name", self.display_name.clone()),
            ("idHash", self.id_hash.clone()),
            ("dev", self.dev.clone()),
            ("sec", self.sec.clone()),
            ("appsData", B64.encode(self.appsdata())),
            ("mac", self.mac_txt()),
            ("MediumType", DEFAULT_MEDIUM_TYPE.into()),
            ("DebugInfo", debug_info(&self.address)),
        ];
        entries
            .iter()
            .map(|(k, v)| format!("{k}={v}").into_bytes())
            .collect()
    }

    /// lyra AppData 超 255 字节，按真机策略拆成多条 `AppData=` 字符串。
    ///
    /// 第一段固定装 240 个 b64 字符（=180 字节，`AppData=` 前缀 8 字节 →
    /// 248 字节 ≤255）；手机拼接两条 AppData 值后整体 base64 解码。
    /// 第一段过短（如对半拆）会让部分解析路径失败并降级显示 IP/默认类型。
    pub fn lyra_txt(&self) -> Vec<Vec<u8>> {
        let raw = B64.encode(self.lyra_appdata());
        let first_chunk = 240;
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut cursor = 0usize;
        while cursor < raw.len() {
            let end = (cursor + first_chunk).min(raw.len());
            chunks.push(format!("AppData={}", &raw[cursor..end]).into_bytes());
            cursor = end;
        }
        chunks.push(format!("MediumType={DEFAULT_MEDIUM_TYPE}").into_bytes());
        chunks.push(format!("DebugInfo={}", debug_info(&self.address)).into_bytes());
        chunks
    }

    /// UDP 5355 传统 DNS-SD 响应中的 appdata JSON（`appdata=<json>`，真机模板）。
    ///
    /// `"type":3` 是参考实现申报 TV 的字段；实测改 4 手机仍归入 nearby/TV 且
    /// 音频列表不显示——该字段不是分类决定因素，保留硬件验证过的原值 3。
    pub fn lan_5355_txt(&self) -> Vec<u8> {
        let stable_id =
            (u32::from_be_bytes([self.mac[2], self.mac[3], self.mac[4], self.mac[5]]) & 0x7FFF_FFFF) as u64;
        let appdata_json = format!(
            "{{\"supportLyra\":true,\"mac\":\"{}\",\"ID\":{stable_id},\"type\":3,\"idhash\":\"{}\",\"extraAbility\":0}}",
            mac_to_upper_hex_colon(&self.mac),
            self.id_hash
        );
        format!("appdata={appdata_json}").into_bytes()
    }

    pub fn instance_name(&self) -> String {
        self.device_id()
    }

    pub fn lyra_ts(&self) -> String {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        ms.to_string()
    }
}

fn mac_to_upper_hex_colon(mac: &[u8]) -> String {
    mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn hex_to_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
