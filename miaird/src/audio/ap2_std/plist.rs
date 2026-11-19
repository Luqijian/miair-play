//! bplist00 最小编解码（P12 S4，feature `ap2_std` 门控）。
//!
//! 用途：`GET /info` 请求体 `{qualifier:["txtAirPlay"]}`、两次 `SETUP` 的 plist body，
//! 以及解析接收端 200 响应（`initialVolume` / `features` / `statusFlags` / `pi` …）。
//! 协议事实来源：报告 02 §6.2/§6.3、实现 01 §5.2、设计稿 §4.1，置信度 B。
//!
//! 设计取舍（对应设计稿 R5）：
//! - **手写最小子集**，不 vendor `plist 1.x`（其闭包含 serde/quick-xml/time，MSRV 未知，D）。
//! - `Dict` 用 `Vec<(String, PlistValue)>` 而非 `BTreeMap`，**保持插入顺序**：
//!   与 Python `plistlib.dumps(sort_keys=False)` 生成的 golden vector 逐字段对齐，
//!   便于离线交叉验证；bplist 语义本身不要求 key 有序。
//! - 未知 dict key **原样保留**（解析方按 `dict_get` 按需取用，不认识的键自然忽略），
//!   不因未知字段而崩溃（审计 S2-3 教训）。
//! - 不支持 Date/Set/OrderedSet（marker 0x3/0xC/0xF），遇到即返回明确错误，绝不静默降级。

/// bplist 值的最小子集。
#[derive(Debug, Clone, PartialEq)]
pub enum PlistValue {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Data(Vec<u8>),
    Str(String),
    Array(Vec<PlistValue>),
    /// 保持插入顺序（见模块注释）。
    Dict(Vec<(String, PlistValue)>),
    /// HomeKit 配对里偶见的 UID（0x8n）。
    Uid(u64),
}

/// 按 key 取 dict 字段（未知 key 返回 None，调用方据此按需降级）。
pub fn dict_get<'a>(v: &'a PlistValue, key: &str) -> Option<&'a PlistValue> {
    match v {
        PlistValue::Dict(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// 取字符串字段（便于 `initialVolume` 之外的 `pi`/`name` 等读取）。
pub fn get_str<'a>(v: &'a PlistValue, key: &str) -> Option<&'a str> {
    match dict_get(v, key) {
        Some(PlistValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// 取整数字段。
pub fn get_int(v: &PlistValue, key: &str) -> Option<i64> {
    match dict_get(v, key) {
        Some(PlistValue::Int(i)) => Some(*i),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 编码
// ---------------------------------------------------------------------------

/// 编码阶段的内部对象（引用以索引表示）。
#[derive(Clone)]
enum Obj {
    Simple(u8),
    Int(i64),
    Real(f64),
    Data(Vec<u8>),
    Ascii(Vec<u8>),
    Utf16(Vec<u16>),
    Uid(u64),
    Array(Vec<usize>),
    Dict(Vec<usize>, Vec<usize>),
}

fn log2_of(n: usize) -> u8 {
    match n {
        1 => 0,
        2 => 1,
        4 => 2,
        _ => 3,
    }
}

/// 最小字节数的无符号整数编码：返回 (字节数, 大端字节)。
fn uint_min(v: u64) -> (usize, Vec<u8>) {
    if v <= 0xFF {
        (1, vec![v as u8])
    } else if v <= 0xFFFF {
        (2, v.to_be_bytes()[6..].to_vec())
    } else if v <= 0xFFFF_FFFF {
        (4, v.to_be_bytes()[4..].to_vec())
    } else {
        (8, v.to_be_bytes().to_vec())
    }
}

/// 一个内联 int 对象的完整字节（marker + 载荷），用于长度前缀。
fn encode_int_obj(v: i64) -> Vec<u8> {
    if v >= 0 {
        let (n, bytes) = uint_min(v as u64);
        let mut out = vec![0x10 | log2_of(n)];
        out.extend(bytes);
        out
    } else {
        // 负数用 8 字节补码（plistlib 同款）。
        let mut out = vec![0x13];
        out.extend((v as i64).to_be_bytes());
        out
    }
}

/// 带长度前缀的 marker：`n < 15` 直接放低位，否则 `0xF` + 内联 int 长度对象。
fn size_marker(base: u8, n: usize) -> Vec<u8> {
    if n < 15 {
        vec![base | n as u8]
    } else {
        let mut out = vec![base | 0x0F];
        out.extend(encode_int_obj(n as i64));
        out
    }
}

/// 把 PlistValue 递归装入对象表，返回根对象的索引（恒为 0）。
///
/// 用 **pre-order**（先占位分配自身索引，再递归 intern 子节点），与 Python
/// `plistlib` 一致：golden vector 的 obj0=dict、obj1=key、obj2=array、obj3=value。
/// 若用 post-order（先子后父），根会落在最后一位，`top=0` 指向错误对象。
fn intern(v: &PlistValue, objs: &mut Vec<Obj>) -> usize {
    let idx = objs.len();
    objs.push(Obj::Simple(0x00)); // 占位：保证自身索引稳定
    let obj = match v {
        PlistValue::Null => Obj::Simple(0x00),
        PlistValue::Bool(false) => Obj::Simple(0x08),
        PlistValue::Bool(true) => Obj::Simple(0x09),
        PlistValue::Int(i) => Obj::Int(*i),
        PlistValue::Real(f) => Obj::Real(*f),
        PlistValue::Uid(u) => Obj::Uid(*u),
        PlistValue::Data(d) => Obj::Data(d.clone()),
        PlistValue::Str(s) => {
            if s.chars().all(|c| (c as u32) <= 0x7F) {
                Obj::Ascii(s.as_bytes().to_vec())
            } else {
                Obj::Utf16(s.encode_utf16().collect())
            }
        }
        PlistValue::Array(items) => {
            let refs = items.iter().map(|x| intern(x, objs)).collect();
            Obj::Array(refs)
        }
        PlistValue::Dict(entries) => {
            let mut keys = Vec::with_capacity(entries.len());
            let mut vals = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                keys.push(intern(&PlistValue::Str(k.clone()), objs));
                vals.push(intern(val, objs));
            }
            Obj::Dict(keys, vals)
        }
    };
    objs[idx] = obj;
    idx
}

/// 按指定字节宽写出一个引用/偏移（大端）。
fn write_uint(v: usize, size: usize) -> Vec<u8> {
    let n = v as u64;
    match size {
        1 => vec![n as u8],
        2 => n.to_be_bytes()[6..].to_vec(),
        4 => n.to_be_bytes()[4..].to_vec(),
        _ => n.to_be_bytes().to_vec(),
    }
}

fn encode_obj(obj: &Obj, ref_size: usize) -> Vec<u8> {
    match obj {
        Obj::Simple(s) => vec![*s],
        Obj::Int(i) => encode_int_obj(*i),
        Obj::Real(f) => {
            let mut out = vec![0x23]; // 8-byte IEEE754
            out.extend(f.to_be_bytes());
            out
        }
        Obj::Uid(u) => {
            let mut out = vec![0x83]; // 8-byte UID
            out.extend(u.to_be_bytes());
            out
        }
        Obj::Data(d) => {
            let mut out = size_marker(0x40, d.len());
            out.extend_from_slice(d);
            out
        }
        Obj::Ascii(s) => {
            let mut out = size_marker(0x50, s.len());
            out.extend_from_slice(s);
            out
        }
        Obj::Utf16(u) => {
            let mut out = size_marker(0x60, u.len());
            for &unit in u {
                out.extend(unit.to_be_bytes());
            }
            out
        }
        Obj::Array(refs) => {
            let mut out = size_marker(0xA0, refs.len());
            for &r in refs {
                out.extend(write_uint(r, ref_size));
            }
            out
        }
        Obj::Dict(keys, vals) => {
            let mut out = size_marker(0xD0, keys.len());
            for &r in keys.iter().chain(vals.iter()) {
                out.extend(write_uint(r, ref_size));
            }
            out
        }
    }
}

/// 把值编码为 bplist00 字节流。
pub fn to_bplist(v: &PlistValue) -> Vec<u8> {
    let mut objs: Vec<Obj> = Vec::new();
    intern(v, &mut objs);
    let num = objs.len();
    let ref_size = if num <= 0x100 {
        1
    } else if num <= 0x10000 {
        2
    } else if num <= 0x1_0000_0000 {
        4
    } else {
        8
    };

    let mut body = Vec::new();
    let mut offsets = Vec::with_capacity(num);
    for obj in &objs {
        // 偏移相对**文件开头**（含 8B "bplist00" 头）——与 Python plistlib 一致。
        offsets.push(body.len() + 8);
        body.extend(encode_obj(obj, ref_size));
    }
    let max_off = offsets.last().copied().unwrap_or(8).saturating_sub(8);
    let off_size = if max_off <= 0xFF {
        1
    } else if max_off <= 0xFFFF {
        2
    } else if max_off <= 0xFFFF_FFFF {
        4
    } else {
        8
    };

    let mut out = b"bplist00".to_vec();
    out.extend_from_slice(&body);
    let table_off = out.len();
    for &off in &offsets {
        out.extend(write_uint(off, off_size));
    }
    // trailer: 6B unused | off_size | ref_size | num_objects | top | table_off
    out.extend_from_slice(&[0u8; 6]);
    out.push(off_size as u8);
    out.push(ref_size as u8);
    out.extend((num as u64).to_be_bytes());
    out.extend(0u64.to_be_bytes()); // 根对象索引恒为 0
    out.extend((table_off as u64).to_be_bytes());
    out
}

// ---------------------------------------------------------------------------
// 解码
// ---------------------------------------------------------------------------

fn read_uint(bytes: &[u8]) -> u64 {
    match bytes.len() {
        1 => bytes[0] as u64,
        2 => u16::from_be_bytes([bytes[0], bytes[1]]) as u64,
        4 => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64,
        8 => u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]),
        _ => 0,
    }
}

struct Decoder<'a> {
    buf: &'a [u8],
    offsets: Vec<usize>,
    ref_size: usize,
    depth: usize,
}

impl<'a> Decoder<'a> {
    /// 读 `count/len`：info<15 直接取值；info==15 时紧随一个内联 int 对象。
    fn read_len(&self, p: usize, info: usize) -> Result<(usize, usize), String> {
        if info < 15 {
            return Ok((info, p));
        }
        let marker = *self.buf.get(p).ok_or("长度 int 对象缺失")?;
        if marker >> 4 != 0x1 {
            return Err(format!("长度前缀不是 int 对象: 0x{marker:02X}"));
        }
        let n = 1usize << (marker & 0x0F);
        let bytes = self
            .buf
            .get(p + 1..p + 1 + n)
            .ok_or("长度 int 载荷越界")?;
        Ok((read_uint(bytes) as usize, p + 1 + n))
    }

    fn read_ref(&self, p: usize) -> Result<usize, String> {
        let bytes = self
            .buf
            .get(p..p + self.ref_size)
            .ok_or("对象引用越界")?;
        Ok(read_uint(bytes) as usize)
    }

    fn parse(&mut self, idx: usize) -> Result<PlistValue, String> {
        if self.depth > 64 {
            return Err("bplist 嵌套过深（>64）".into());
        }
        let p = *self
            .offsets
            .get(idx)
            .ok_or_else(|| format!("对象索引 {idx} 越界（共 {} 个）", self.offsets.len()))?;
        if p >= self.buf.len() {
            return Err(format!("对象 {idx} 偏移 {p} 越界"));
        }
        let marker = self.buf[p];
        let kind = marker >> 4;
        let info = (marker & 0x0F) as usize;
        self.depth += 1;
        let result = match kind {
            0x0 => match info {
                0 => Ok(PlistValue::Null),
                8 => Ok(PlistValue::Bool(false)),
                9 => Ok(PlistValue::Bool(true)),
                _ => Err(format!("未知 simple 对象 0x{marker:02X}")),
            },
            0x1 => {
                let n = 1usize << info;
                let bytes = self
                    .buf
                    .get(p + 1..p + 1 + n)
                    .ok_or("int 载荷越界")?;
                let val = if n == 8 {
                    i64::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ])
                } else {
                    read_uint(bytes) as i64
                };
                Ok(PlistValue::Int(val))
            }
            0x2 => {
                let n = 1usize << info;
                let bytes = self
                    .buf
                    .get(p + 1..p + 1 + n)
                    .ok_or("real 载荷越界")?;
                let val = if n == 4 {
                    f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64
                } else if n == 8 {
                    f64::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ])
                } else {
                    return Err(format!("不支持的 real 宽度 {n}B"));
                };
                Ok(PlistValue::Real(val))
            }
            0x3 => Err("不支持 Date 对象（bplist marker 0x3）".into()),
            0x4 => {
                let (len, q) = self.read_len(p + 1, info)?;
                let bytes = self.buf.get(q..q + len).ok_or("data 载荷越界")?;
                Ok(PlistValue::Data(bytes.to_vec()))
            }
            0x5 => {
                let (len, q) = self.read_len(p + 1, info)?;
                let bytes = self.buf.get(q..q + len).ok_or("ASCII 载荷越界")?;
                let s = std::str::from_utf8(bytes).map_err(|e| format!("ASCII 非 UTF-8: {e}"))?;
                Ok(PlistValue::Str(s.to_string()))
            }
            0x6 => {
                let (len, q) = self.read_len(p + 1, info)?;
                let bytes = self
                    .buf
                    .get(q..q + len * 2)
                    .ok_or("UTF-16 载荷越界")?;
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                let s = String::from_utf16(&units).map_err(|e| format!("UTF-16 非法: {e}"))?;
                Ok(PlistValue::Str(s))
            }
            0x8 => {
                let n = 1usize << info;
                let bytes = self.buf.get(p + 1..p + 1 + n).ok_or("UID 载荷越界")?;
                Ok(PlistValue::Uid(read_uint(bytes)))
            }
            0xA => {
                let (count, mut q) = self.read_len(p + 1, info)?;
                let mut items = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    let r = self.read_ref(q)?;
                    q += self.ref_size;
                    items.push(self.parse(r)?);
                }
                Ok(PlistValue::Array(items))
            }
            0xB => Err("不支持 OrderedSet 对象（bplist marker 0xB）".into()),
            0xC => Err("不支持 Set 对象（bplist marker 0xC）".into()),
            0xD => {
                let (count, mut q) = self.read_len(p + 1, info)?;
                let mut key_refs = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    key_refs.push(self.read_ref(q)?);
                    q += self.ref_size;
                }
                let mut entries = Vec::with_capacity(count.min(4096));
                for kr in key_refs {
                    let key = match self.parse(kr)? {
                        PlistValue::Str(s) => s,
                        other => return Err(format!("dict key 非字符串: {other:?}")),
                    };
                    let vr = self.read_ref(q)?;
                    q += self.ref_size;
                    entries.push((key, self.parse(vr)?));
                }
                Ok(PlistValue::Dict(entries))
            }
            _ => Err(format!("未知 bplist 对象类型 0x{kind:X}")),
        };
        self.depth -= 1;
        result
    }
}

/// 解析 bplist00 字节流。返回明确错误而非静默降级（审计 S2-3）。
pub fn from_bplist(buf: &[u8]) -> Result<PlistValue, String> {
    if buf.len() < 8 + 32 {
        return Err(format!("bplist 太短（{}B）", buf.len()));
    }
    if &buf[0..8] != b"bplist00" {
        return Err("非 bplist00 头".into());
    }
    let t = &buf[buf.len() - 32..];
    let off_size = t[6] as usize;
    let ref_size = t[7] as usize;
    if ![1usize, 2, 4, 8].contains(&off_size) || ![1usize, 2, 4, 8].contains(&ref_size) {
        return Err(format!("非法整数宽度: off={off_size}, ref={ref_size}"));
    }
    let num = read_uint(&t[8..16]) as usize;
    let top = read_uint(&t[16..24]) as usize;
    let table_off = read_uint(&t[24..32]) as usize;
    let body_end = buf.len() - 32;
    if num == 0 || num > 1_000_000 {
        return Err(format!("对象数异常: {num}"));
    }
    let mut offsets = Vec::with_capacity(num.min(1_000_000));
    for i in 0..num {
        let p = table_off
            .checked_add(i * off_size)
            .ok_or("偏移表溢出")?;
        let bytes = buf.get(p..p + off_size).ok_or("偏移表越界")?;
        let off = read_uint(bytes) as usize;
        if off >= body_end {
            return Err(format!("对象 {i} 偏移 {off} 超出 body"));
        }
        offsets.push(off);
    }
    let mut decoder = Decoder {
        buf,
        offsets,
        ref_size,
        depth: 0,
    };
    decoder.parse(top)
}

// ---------------------------------------------------------------------------
// 单测：golden vector 来自 Python plistlib.dumps(fmt=FMT_BINARY, sort_keys=False)
// 见 docs/plan/p12-bplist-golden.txt
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        s.as_bytes()
            .chunks_exact(2)
            .map(|c| {
                let h = |b: u8| match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    _ => panic!("非 hex 字符"),
                };
                (h(c[0]) << 4) | h(c[1])
            })
            .collect()
    }

    const GET_INFO: &str = "62706c6973743030d10102597175616c6966696572a1035a747874416972506c6179080b15170000000000000101000000000000000400000000000000000000000000000022";
    const SETUP_STREAM: &str = "62706c6973743030d2010203115773747265616d73596576656e74506f7274a104d605060708090a0b0c0d0e0f1054747970655263745b617564696f466f726d6174537370665373686b5769734d656469611060100212000400001101604f1020000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f09113039080d151f212e333642464a5254565b5e81820000000000000101000000000000001200000000000000000000000000000085";
    const SET_VOLUME: &str = "62706c6973743030d1010256766f6c756d65233fe0000000000000080b12000000000000010100000000000000030000000000000000000000000000001b";

    #[test]
    fn parse_get_info_golden() {
        let v = from_bplist(&unhex(GET_INFO)).unwrap();
        assert_eq!(
            v,
            PlistValue::Dict(vec![(
                "qualifier".into(),
                PlistValue::Array(vec![PlistValue::Str("txtAirPlay".into())])
            )])
        );
        assert_eq!(dict_get(&v, "missing"), None);
    }

    #[test]
    fn parse_setup_stream_golden() {
        let v = from_bplist(&unhex(SETUP_STREAM)).unwrap();
        assert_eq!(get_int(&v, "eventPort"), Some(12345));
        let streams = match dict_get(&v, "streams") {
            Some(PlistValue::Array(s)) => s,
            _ => panic!("streams 不是数组"),
        };
        assert_eq!(streams.len(), 1);
        let s = &streams[0];
        assert_eq!(get_int(s, "type"), Some(96));
        assert_eq!(get_int(s, "ct"), Some(2));
        assert_eq!(get_int(s, "audioFormat"), Some(262144));
        assert_eq!(get_int(s, "spf"), Some(352));
        assert_eq!(
            dict_get(s, "shk"),
            Some(&PlistValue::Data((0u8..32).collect()))
        );
        assert_eq!(dict_get(s, "isMedia"), Some(&PlistValue::Bool(true)));
    }

    #[test]
    fn parse_set_volume_golden() {
        let v = from_bplist(&unhex(SET_VOLUME)).unwrap();
        match dict_get(&v, "volume") {
            Some(PlistValue::Real(r)) => assert!((r - 0.5).abs() < 1e-9),
            _ => panic!("volume 不是 real"),
        }
    }

    #[test]
    fn roundtrip_all_types() {
        let v = PlistValue::Dict(vec![
            ("null".into(), PlistValue::Null),
            ("yes".into(), PlistValue::Bool(true)),
            ("no".into(), PlistValue::Bool(false)),
            ("i".into(), PlistValue::Int(-42)),
            ("big".into(), PlistValue::Int(262_144)),
            ("f".into(), PlistValue::Real(0.25)),
            ("data".into(), PlistValue::Data((0..20).collect())),
            ("s".into(), PlistValue::Str("txtAirPlay".into())),
            ("中文".into(), PlistValue::Str("中文😀".into())), // UTF-16 + 代理对
            (
                "arr".into(),
                PlistValue::Array(vec![PlistValue::Int(1), PlistValue::Str("x".into())]),
            ),
            ("uid".into(), PlistValue::Uid(7)),
        ]);
        let bytes = to_bplist(&v);
        assert_eq!(&bytes[0..8], b"bplist00");
        let back = from_bplist(&bytes).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn encoded_get_info_matches_golden_bytes() {
        // 逐字节一致：证明与 Python plistlib(sort_keys=False) 的编码约定相同。
        let v = PlistValue::Dict(vec![(
            "qualifier".into(),
            PlistValue::Array(vec![PlistValue::Str("txtAirPlay".into())]),
        )]);
        assert_eq!(to_bplist(&v), unhex(GET_INFO));
    }

    #[test]
    fn long_data_and_array_roundtrip() {
        // 覆盖 len>=15 的 0x4F/0x5F/0xAF 分支。
        let v = PlistValue::Array(vec![
            PlistValue::Str("a".repeat(300)),
            PlistValue::Data(vec![0xAB; 40]),
            PlistValue::Array((0..20).map(PlistValue::Int).collect()),
        ]);
        assert_eq!(from_bplist(&to_bplist(&v)).unwrap(), v);
    }

    #[test]
    fn malformed_inputs_rejected() {
        assert!(from_bplist(b"not a plist at all!!!!!").is_err());
        let mut b = unhex(GET_INFO);
        b[0] = b'X';
        assert!(from_bplist(&b).is_err());
        assert!(from_bplist(&[]).is_err());
    }
}
