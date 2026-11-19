//! HomeKit TLV8 编解码（P12 S2 基础）。
//!
//! 格式（HAP §5.2 / 报告 02 §5.2，A）：每项 = `type(u8) ‖ length(u8) ‖ value`，
//! length ≤ 255；value 超过 255B 时拆成多个**连续同 type** 的项，接收端按 type 拼接。
//! 配对 M1–M6 与 pair-verify 的所有消息都是 TLV8 编码。
//!
//! 已知 TLV type（HAP Pairing TLV，报告 02 §5.2）：
//! 0x00 Method / 0x01 Identifier / 0x02 Salt / 0x03 PublicKey / 0x04 Proof /
//! 0x05 EncryptedData / 0x06 Signature / 0x07 Flags / 0x08 State / 0x09 Error /
//! 0x0A RetryDelay / 0x0B Certificate / 0x0C Permissions / 0x11 SplitFlag。

/// 一个已解析的 TLV 项（type + 原始 value 片段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tlv {
    pub tag: u8,
    pub value: Vec<u8>,
}

/// 解析 TLV8 字节流。连续同 tag 的项会被拼接为一个 `Tlv`（对应 >255B 的分片）。
pub fn decode(data: &[u8]) -> Result<Vec<Tlv>, String> {
    let mut out: Vec<Tlv> = Vec::new();
    let mut i = 0usize;
    while i < data.len() {
        if i + 2 > data.len() {
            return Err(format!("offset {i}: TLV 头不完整（需 2B，剩 {}B）", data.len() - i));
        }
        let tag = data[i];
        let len = data[i + 1] as usize;
        i += 2;
        if i + len > data.len() {
            return Err(format!("offset {}: TLV value 越界（声明 {len}B，剩 {}B）", i - 2, data.len() - i));
        }
        let value = data[i..i + len].to_vec();
        i += len;
        // 连续同 tag 拼接（>255B 分片规则）
        if let Some(last) = out.last_mut() {
            if last.tag == tag {
                last.value.extend_from_slice(&value);
                continue;
            }
        }
        out.push(Tlv { tag, value });
    }
    Ok(out)
}

/// 编码 TLV8 字节流。value >255B 自动拆成多个连续同 tag 项。
pub fn encode(items: &[Tlv]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        if item.value.is_empty() {
            // 零长值：仍需一个 type+0 的项
            out.push(item.tag);
            out.push(0);
            continue;
        }
        for chunk in item.value.chunks(255) {
            out.push(item.tag);
            out.push(chunk.len() as u8);
            out.extend_from_slice(chunk);
        }
    }
    out
}

/// 取指定 tag 的 value（第一个匹配项）。
pub fn get<'a>(items: &'a [Tlv], tag: u8) -> Option<&'a [u8]> {
    items.iter().find(|t| t.tag == tag).map(|t| t.value.as_slice())
}

/// 构造单项 TLV。
pub fn one(tag: u8, value: impl Into<Vec<u8>>) -> Tlv {
    Tlv { tag, value: value.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_basic() {
        let items = vec![
            one(0x00, vec![0x00]),       // Method = Pair-Setup
            one(0x01, b"Pair-Setup".to_vec()),
            one(0x02, vec![1, 2, 3, 4]),
        ];
        let enc = encode(&items);
        assert_eq!(enc[0], 0x00);
        assert_eq!(enc[1], 1);
        assert_eq!(enc[2], 0x00);
        assert_eq!(decode(&enc).unwrap(), items);
    }

    #[test]
    fn split_over_255_reassembled() {
        let big: Vec<u8> = (0..600).map(|i| (i % 256) as u8).collect();
        let items = vec![one(0x03, big.clone())];
        let enc = encode(&items);
        // 600B → 3 个分片（255 + 255 + 90），每个 2B 头
        assert_eq!(enc.len(), 600 + 6);
        let dec = decode(&enc).unwrap();
        assert_eq!(dec.len(), 1); // 连续同 tag 被拼回一个
        assert_eq!(dec[0].value, big);
    }

    #[test]
    fn two_same_tag_separated_not_merged() {
        // tag 1, tag 2, tag 1 —— 不相邻，不应合并
        let raw = [0x01, 1, 0xAA, 0x02, 1, 0xBB, 0x01, 1, 0xCC];
        let dec = decode(&raw).unwrap();
        assert_eq!(dec.len(), 3);
        assert_eq!(dec[0].value, vec![0xAA]);
        assert_eq!(dec[2].value, vec![0xCC]);
    }

    #[test]
    fn empty_value() {
        let items = vec![one(0x06, vec![])];
        let enc = encode(&items);
        assert_eq!(enc, vec![0x06, 0x00]);
        assert_eq!(decode(&enc).unwrap()[0].value, Vec::<u8>::new());
    }

    #[test]
    fn truncated_header_rejected() {
        assert!(decode(&[0x01]).is_err()); // 只有 tag 没 length
    }

    #[test]
    fn truncated_value_rejected() {
        assert!(decode(&[0x01, 5, 0xAA, 0xBB]).is_err()); // 声明 5B 只有 2B
    }

    #[test]
    fn get_helper() {
        let items = vec![one(0x01, b"abc".to_vec()), one(0x06, vec![9])];
        assert_eq!(get(&items, 0x01), Some(b"abc".as_slice()));
        assert_eq!(get(&items, 0x06), Some([9].as_slice()));
        assert_eq!(get(&items, 0x07), None);
    }
}
