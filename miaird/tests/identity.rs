//! 身份生成与真机抓包的字节级对照测试（镜像 tests/test_identity.py）。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use miaird::identity::{make_device_id, encode_mac_txt, SpeakerIdentity};

const REAL_MAC: &[u8] = &[0xd4, 0x53, 0x2a, 0x2f, 0xc8, 0xb7];
const REAL_NAME: &str = "Xiaomi 智能音箱 Pro 左声道";
const REAL_IDHASH: &str = "V3l6";
const REAL_MAC_TXT: &str = "1FMqL8i3";
const REAL_MAC_RIGHT: &[u8] = &[0x50, 0xfe, 0x39, 0xf1, 0x2c, 0x3c];

// hex 常量直接由 Python 测试模块导出（避免 b64 手工转录错误）
const REAL_APPSDATA_HEX: &str =
    "0166000022C3D4532A2FC8B70000019F47049BA40000000000000000017B0A09226D69636F223A207B0A0909226465766963655F6964223A202231373537336533302D303431302D343931652D613835302D32646137623637636239323022200A097D200A7D200A";
const REAL_LYRA_HEX: &str =
    "0040055B2CE7D7000201040A0301EE1501014002215869616F6D6920E699BAE883BDE99FB3E7AEB12050726F20E5B7A6E5A3B0E9819324267B0A0922776C616E4D6163223A202244343A35333A32413A32463A43383A423722200A7D200A246422C3D4532A2FC8B70000019F47049BA40000000000000000017B0A09226D69636F223A207B0A0909226465766963655F6964223A202231373537336533302D303431302D343931652D613835302D32646137623637636239323022200A097D200A7D200A";

fn decode_hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn real_appsdata() -> Vec<u8> {
    decode_hex(REAL_APPSDATA_HEX)
}

fn real_lyra() -> Vec<u8> {
    decode_hex(REAL_LYRA_HEX)
}

fn identity(id_hash: &str) -> SpeakerIdentity {
    let mut ident = SpeakerIdentity::new(REAL_MAC.to_vec(), REAL_NAME, "192.168.50.227");
    ident.id_hash = id_hash.to_string();
    ident
}

fn normalize_uuid(blob: &[u8]) -> Vec<u8> {
    let marker = b"\"device_id\": \"";
    let mut found = None;
    for i in 0..blob.len().saturating_sub(marker.len()) {
        if &blob[i..i + marker.len()] == marker {
            found = Some(i + marker.len());
            break;
        }
    }
    match found {
        Some(start) => {
            let mut out = blob[..start].to_vec();
            out.extend_from_slice(b"<UUID>");
            out.extend_from_slice(&blob[start + 36..]);
            out
        }
        None => blob.to_vec(),
    }
}

#[test]
fn mac_txt_derivation_matches_real_device() {
    assert_eq!(encode_mac_txt(REAL_MAC), REAL_MAC_TXT);
    // 右声道 mac=UP458Sw8（真机 TXT）
    assert_eq!(encode_mac_txt(REAL_MAC_RIGHT), "UP458Sw8");
}

#[test]
fn appdata_matches_real_device_bytes() {
    let ident = identity(REAL_IDHASH);
    assert_eq!(ident.appsdata().len(), 104);
    assert_eq!(real_appsdata().len(), 104);
    assert_eq!(normalize_uuid(&ident.appsdata()), normalize_uuid(&real_appsdata()));
}

#[test]
fn appdata_port_and_mac_fields() {
    let blob = identity(REAL_IDHASH).appsdata();
    // 载荷: 01 66 | 00 00 | 22 C3(8899) | MAC(6)
    assert_eq!(&blob[0..2], b"\x01\x66");
    assert_eq!(&blob[2..6], b"\x00\x00\x22\xc3");
    assert_eq!(&blob[6..12], REAL_MAC);
    assert_eq!(
        &blob[12..29],
        &[0x00, 0x00, 0x01, 0x9f, 0x47, 0x04, 0x9b, 0xa4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]
    );
    assert_eq!(blob[29], 0x7B); // JSON 起始
}

#[test]
fn lyra_appdata_structural_parity() {
    let ident = identity(REAL_IDHASH);
    let mine = ident.lyra_appdata();
    let real = real_lyra();
    assert_eq!(mine.len(), 196);
    assert_eq!(real.len(), 196);
    // 头部: 00 40 05 | device_id(4B) —— device_id 派生策略与真机不同，归一化比对
    assert_eq!(&mine[0..3], b"\x00\x40\x05");
    assert_eq!(&mine[3..7], &decode_hex(&ident.device_id()));
    // 常量块 [7:20] + 名称长度字段[20] + 名称字节完全一致
    assert_eq!(&mine[7..20], &real[7..20]);
    let name_len = mine[20] as usize;
    assert_eq!(name_len, real[20] as usize);
    assert_eq!(name_len, 0x21);
    assert_eq!(&mine[21..21 + name_len], &real[21..21 + name_len]);
    // wlanMac JSON 段逐字节一致
    let wm = mine.iter().position(|&b| b == 0x24).unwrap();
    let wr = real.iter().position(|&b| b == 0x24).unwrap();
    let m_seg = &mine[wm..wm + 2 + mine[wm + 1] as usize];
    let r_seg = &real[wr..wr + 2 + real[wr + 1] as usize];
    assert_eq!(m_seg, r_seg);
}

#[test]
fn mi_connect_txt_matches_real_values() {
    let ident = identity(REAL_IDHASH);
    let txt: std::collections::BTreeMap<String, String> = ident
        .mi_connect_txt()
        .iter()
        .map(|item| {
            let s = String::from_utf8(item.clone()).unwrap();
            let (k, v) = s.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect();
    assert_eq!(txt["version"], "196608");
    assert_eq!(txt["apps"], "[5]");
    assert_eq!(txt["flags"], "AA==");
    assert_eq!(txt["dev"], "4");
    assert_eq!(txt["sec"], "0");
    assert_eq!(txt["idHash"], REAL_IDHASH);
    assert_eq!(txt["mac"], REAL_MAC_TXT);
    assert_eq!(txt["MediumType"], "256");
    assert_eq!(txt["name"], REAL_NAME);
    assert_eq!(B64.decode(&txt["appsData"]).unwrap(), ident.appsdata());
}

#[test]
fn lyra_appdata_split_when_over_255() {
    let ident = identity(REAL_IDHASH);
    let txts = ident.lyra_txt();
    let appdata_parts: Vec<&str> = txts
        .iter()
        .filter_map(|item| {
            let s = std::str::from_utf8(item).unwrap();
            s.strip_prefix("AppData=")
        })
        .collect();
    assert_eq!(appdata_parts.len(), 2);
    let raw: String = appdata_parts.concat();
    assert_eq!(B64.decode(&raw).unwrap(), ident.lyra_appdata());
}

#[test]
fn lan_5355_txt_json() {
    let ident = identity(REAL_IDHASH);
    let txt = String::from_utf8(ident.lan_5355_txt()).unwrap();
    assert!(txt.starts_with("appdata="));
    assert!(txt.contains("\"supportLyra\":true"));
    assert!(txt.contains("\"mac\":\"D4:53:2A:2F:C8:B7\""));
    assert!(txt.contains("\"type\":3"));
    assert!(txt.contains("\"idhash\":\"V3l6\""));
    assert!(txt.contains("\"extraAbility\":0"));
    // ID = MAC[2:6] 大端 & 0x7FFFFFFF
    let stable_id = (u32::from_be_bytes([REAL_MAC[2], REAL_MAC[3], REAL_MAC[4], REAL_MAC[5]])
        & 0x7FFF_FFFF) as u64;
    assert!(txt.contains(&format!("\"ID\":{stable_id}")));
}

#[test]
fn device_id_rule() {
    // ESP32 硬件验证规则: device_id = MAC[2:6] 大写 hex
    assert_eq!(make_device_id(REAL_MAC), "2A2FC8B7");
}

#[test]
fn id_hash_is_consistent_4char_base64() {
    let ident = SpeakerIdentity::new(REAL_MAC.to_vec(), "x", "1.2.3.4");
    assert_eq!(ident.id_hash.len(), 4);
    assert!(B64.decode(&ident.id_hash).is_ok());
}
