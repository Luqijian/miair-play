//! classic RAOP（AirPlay 1）`et=1` 加密所需的密码学原语。
//!
//! 协议来源 `docs/02-airplay-protocol.md`（AP1 SDP 的 `a=rsaaeskey` / `a=aesiv`
//! 与 RTP 载荷加密），实现对照 libraop `raop_client.c`：
//!
//! - `a=rsaaeskey`：把 16 字节 AES-128 密钥用接收端的 RSA 公钥做
//!   RSA-OAEP(SHA-1) 加密，再 base64 **去掉 `=` 填充**。
//! - `a=aesiv`：16 字节 IV 的 base64，同样去掉 `=` 填充。
//! - 音频包：12 字节 RTP 头保持明文，只加密载荷；每个包都从同一个
//!   `a=aesiv` 重新开始（即**每包 reset CBC**）；载荷尾部不足 16 字节的
//!   部分保持明文（libraop `raopcl_encrypt` 的 `#if 0` 尾块分支）。
//!
//! 公钥说明：`AIRPORT_MODULUS_HEX` 是 AirPort Express / AirTunes 的公开
//! 标准 RSA-2048 公钥。它与 libraop `raop_client.c` 的 `char n[]`、以及
//! Shairport4w 内置私钥的 modulus 逐字节相同——RAOP `et=1` 的事实标准
//! 密钥，不是针对某个接收端的特例 hack。
//!
//! 依赖约束：本仓库强制离线 vendored（`.cargo/config.toml`），vendor 里
//! 没有 `rsa`/`cbc` crate，所以 OAEP 用 `num_bigint` + `sha1` 手写，CBC
//! 用 `aes` 直接按块实现（与 `ap2.rs` 的 `aes_cbc_encrypt` 同款写法）。

use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use num_bigint::BigUint;
use rand::Rng;
use sha1::{Digest, Sha1};

/// RSA-2048 模数长度（字节），也等于 `a=rsaaeskey` 密文长度。
pub const RSA_KEY_BYTES: usize = 256;

/// OAEP 的哈希长度（SHA-1 = 20 字节）。
pub const OAEP_HASH_BYTES: usize = 20;

/// AES-128 密钥 / IV 长度。
pub const AES_BLOCK_BYTES: usize = 16;

/// AirPort Express / AirTunes 公开标准 RSA-2048 公钥 modulus（大端十六进制）。
const AIRPORT_MODULUS_HEX: &str = concat!(
    "e7d744f2a2e2788b6c1f55a08eb70544a8fa7945aa8be6c62ce5f51cbdd4dc68",
    "42fe3d1083dd2edec1bfd4252dc02e6f398bdf0e6148ea84855e2e442da6d626",
    "64f674a1f304929ade4f6893ef2df6e711a8c77a0d91c9d980822e50d12922af",
    "ea40ea9f0e14c0f76938c5f3882fc0323dd9fe55155f51bb5921c201629fd733",
    "52d5e2efaabf9ba048d7b813a2b6767f6c3ccf1eb4ce673d037b0d2ea30c5fff",
    "eb06f8d08adde409571a9c689fef10728855dd8cfb9a8bef5c8943ef3b5faa15",
    "dde698beddf3599603eb3e6f61372bb628f6559f599a78bf500687aa7f4976c0",
    "562d412956f8989e18a6355bd81597825e0fc875343ec782117625cdbf98447b",
);

/// RSA 公开指数（65537）。
const AIRPORT_EXPONENT: u32 = 65_537;

/// 把十六进制字符串解码成字节（仅支持小写/大写十六进制，长度必须为偶数）。
fn decode_hex(hex: &str) -> Vec<u8> {
    let bytes = hex.as_bytes();
    assert!(bytes.len() % 2 == 0, "十六进制字符串长度必须为偶数");
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index < bytes.len() {
        let hi = (bytes[index] as char)
            .to_digit(16)
            .expect("十六进制字符串含非法字符");
        let lo = (bytes[index + 1] as char)
            .to_digit(16)
            .expect("十六进制字符串含非法字符");
        out.push(((hi << 4) | lo) as u8);
        index += 2;
    }
    out
}

/// MGF1（RFC 8017 B.2.1），哈希固定 SHA-1。
fn mgf1_sha1(seed: &[u8], length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length + OAEP_HASH_BYTES);
    let mut counter: u32 = 0;
    while out.len() < length {
        let mut hasher = Sha1::new();
        hasher.update(seed);
        hasher.update(counter.to_be_bytes());
        out.extend_from_slice(&hasher.finalize());
        counter += 1;
    }
    out.truncate(length);
    out
}

/// 按 EME-OAEP（SHA-1，label 为空）把明文编码成 256 字节的 EM 块。
///
/// 抽出独立函数是为了用固定 seed 复现参考向量做单元测试。
pub fn oaep_sha1_encode(message: &[u8], seed: &[u8; OAEP_HASH_BYTES]) -> [u8; RSA_KEY_BYTES] {
    let h_len = OAEP_HASH_BYTES;
    let k = RSA_KEY_BYTES;
    assert!(
        message.len() <= k - 2 * h_len - 2,
        "OAEP 明文过长：{} 字节超过上限 {}",
        message.len(),
        k - 2 * h_len - 2
    );

    // DB = lHash || PS(0x00…) || 0x01 || M
    let l_hash = Sha1::digest([]);
    let ps_len = k - message.len() - 2 * h_len - 2;
    let mut db = Vec::with_capacity(k - h_len - 1);
    db.extend_from_slice(&l_hash);
    db.extend(core::iter::repeat(0u8).take(ps_len));
    db.push(0x01);
    db.extend_from_slice(message);

    // maskedDB = DB xor MGF1(seed)；maskedSeed = seed xor MGF1(maskedDB)
    let db_mask = mgf1_sha1(seed, k - h_len - 1);
    let masked_db: Vec<u8> = db.iter().zip(db_mask).map(|(a, b)| a ^ b).collect();
    let seed_mask = mgf1_sha1(&masked_db, h_len);
    let masked_seed: Vec<u8> = seed.iter().zip(seed_mask).map(|(a, b)| a ^ b).collect();

    let mut em = [0u8; RSA_KEY_BYTES];
    em[0] = 0x00;
    em[1..1 + h_len].copy_from_slice(&masked_seed);
    em[1 + h_len..].copy_from_slice(&masked_db);
    em
}

/// RSA-OAEP(SHA-1) 加密，seed 由调用方给定（便于复现参考向量）。
pub fn rsa_oaep_sha1_encrypt_with_seed(
    message: &[u8],
    seed: &[u8; OAEP_HASH_BYTES],
) -> [u8; RSA_KEY_BYTES] {
    let em = oaep_sha1_encode(message, seed);
    let modulus = BigUint::from_bytes_be(&decode_hex(AIRPORT_MODULUS_HEX));
    let exponent = BigUint::from(AIRPORT_EXPONENT);
    let cipher = BigUint::from_bytes_be(&em).modpow(&exponent, &modulus);

    let bytes = cipher.to_bytes_be();
    let mut out = [0u8; RSA_KEY_BYTES];
    // BigUint 不保留前导零，必须右对齐补齐到 256 字节。
    out[RSA_KEY_BYTES - bytes.len()..].copy_from_slice(&bytes);
    out
}

/// RSA-OAEP(SHA-1) 加密，seed 随机（生产路径用）。
pub fn rsa_oaep_sha1_encrypt(message: &[u8]) -> [u8; RSA_KEY_BYTES] {
    let mut seed = [0u8; OAEP_HASH_BYTES];
    rand::thread_rng().fill(&mut seed[..]);
    rsa_oaep_sha1_encrypt_with_seed(message, &seed)
}

/// base64 编码并去掉 `=` 填充（RAOP SDP 的 `rsaaeskey`/`aesiv` 都这么写）。
pub fn base64_no_pad(bytes: &[u8]) -> String {
    BASE64.encode(bytes).trim_end_matches('=').to_string()
}

/// AES-128-CBC 加密（无 padding），`data` 必须是 16 的整数倍长度。
///
/// 每包都从同一个 `iv` 重新开始（RAOP 的「每包 reset CBC」语义）。
pub fn aes128_cbc_encrypt(key: &[u8; AES_BLOCK_BYTES], iv: &[u8; AES_BLOCK_BYTES], data: &mut [u8]) {
    assert!(
        data.len() % AES_BLOCK_BYTES == 0,
        "AES-CBC 输入长度必须是 16 的整数倍"
    );
    let cipher = Aes128::new_from_slice(key).expect("AES-128 key 长度固定 16 字节");
    let mut prev = *iv;
    for chunk in data.chunks_exact_mut(AES_BLOCK_BYTES) {
        let mut block = *aes::Block::from_slice(chunk);
        for i in 0..AES_BLOCK_BYTES {
            block[i] ^= prev[i];
        }
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
        prev = block.into();
    }
}

/// 按 RAOP 语义加密一个 RTP 音频载荷：只加密 16 字节整块部分，尾部明文。
///
/// 返回实际被加密的字节数（不足 16 字节的尾块不加密）。
pub fn encrypt_audio_payload(
    key: &[u8; AES_BLOCK_BYTES],
    iv: &[u8; AES_BLOCK_BYTES],
    payload: &mut [u8],
) -> usize {
    let blocks = payload.len() / AES_BLOCK_BYTES * AES_BLOCK_BYTES;
    if blocks > 0 {
        aes128_cbc_encrypt(key, iv, &mut payload[..blocks]);
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn from_hex(hex: &str) -> Vec<u8> {
        decode_hex(hex)
    }

    /// modulus 必须是 2048 bit（256 字节），否则参考向量全部失效。
    #[test]
    fn modulus_is_2048_bit() {
        let modulus = decode_hex(AIRPORT_MODULUS_HEX);
        assert_eq!(modulus.len(), RSA_KEY_BYTES);
        assert_eq!(modulus[0], 0xe7);
        assert_eq!(modulus[RSA_KEY_BYTES - 1], 0x7b);
    }

    /// OAEP 参考向量（独立实现：无依赖 Python 手写 MGF1 + modpow 生成）。
    #[test]
    fn rsa_oaep_matches_reference_vector() {
        let aes_key = from_hex("000102030405060708090a0b0c0d0e0f");
        let seed = from_hex("101112131415161718191a1b1c1d1e1f20212223");
        let seed: [u8; OAEP_HASH_BYTES] = seed.try_into().expect("seed 长度 20");
        let cipher = rsa_oaep_sha1_encrypt_with_seed(&aes_key, &seed);
        assert_eq!(
            to_hex(&cipher),
            "c7ed42ee141d9bc943bb04913cf5a70be1903a31b7a98fae65736f41f971e4c1\
             e5a2d13955537f0b843de9e4b845fe260d2f1b2a3771aba4fb92610db387e2cf\
             6c5dfba7cda6ba3490f25f0e3e18679403f261d081ef42fa4f09d85492bb6f93\
             71a0c1c770f4347e6fefb8b72602b39510910c4ab4f3e0b16120640cf22e57d2\
             4bf177fcc17c0d7555d9cbc56f2ae6f3b98810d21c43c567691d707639caeac5\
             89549d4b6e5b144f3d801cd86f9a22b3faea630d3d2d16b22bce41f166ab374c\
             3b0ad5094df1b6ca2c01a7c2ae9c718b1d1535a98b5ab40b0cc02a7bb3badf8a\
             bbff8bd8b33de3bd74b4e95b0f9e2a9285cf9de2c79d37d08c9244ede8406541"
        );
    }

    /// 随机 seed 路径也必须产出 256 字节，且两次调用密文不同（seed 随机）。
    #[test]
    fn random_seed_produces_varying_ciphertext() {
        let aes_key = from_hex("000102030405060708090a0b0c0d0e0f");
        let first = rsa_oaep_sha1_encrypt(&aes_key);
        let second = rsa_oaep_sha1_encrypt(&aes_key);
        assert_eq!(first.len(), RSA_KEY_BYTES);
        assert_ne!(first, second);
    }

    /// CBC 参考向量（pycryptodome 实算）。
    #[test]
    fn aes_cbc_matches_pycryptodome() {
        let key: [u8; 16] = from_hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let iv: [u8; 16] = from_hex("0f0e0d0c0b0a09080706050403020100")
            .try_into()
            .unwrap();
        let mut data: Vec<u8> = (0..32u8).collect();
        aes128_cbc_encrypt(&key, &iv, &mut data);
        assert_eq!(
            to_hex(&data),
            "03a9c8fe778fb8a8668359542ad4d584bce873fe4bc2ba36d6d8742b27cdd457"
        );
    }

    /// 1412 字节的 ALAC 载荷：前 1408 字节加密，尾部 4 字节保持明文。
    #[test]
    fn audio_payload_leaves_tail_in_clear() {
        let key = [0x11u8; 16];
        let iv = [0x22u8; 16];
        let mut payload: Vec<u8> = (0..1412u32).map(|i| (i & 0xff) as u8).collect();
        let original = payload.clone();
        let encrypted = encrypt_audio_payload(&key, &iv, &mut payload);
        assert_eq!(encrypted, 1408);
        assert_eq!(&payload[1408..], &original[1408..]);
        assert_ne!(&payload[..16], &original[..16]);
    }

    /// 每包 reset：同一份明文、同一个 IV，两次加密结果必须完全一致。
    #[test]
    fn cbc_resets_per_packet() {
        let key = [0x33u8; 16];
        let iv = [0x44u8; 16];
        let mut first: Vec<u8> = (0..64u8).collect();
        let mut second = first.clone();
        aes128_cbc_encrypt(&key, &iv, &mut first);
        aes128_cbc_encrypt(&key, &iv, &mut second);
        assert_eq!(first, second);
    }

    /// base64 必须去掉 `=` 填充（libraop `strremovechar(key,'=')`）。
    #[test]
    fn base64_drops_padding() {
        assert_eq!(base64_no_pad(&[0u8; 16]), "AAAAAAAAAAAAAAAAAAAAAA");
        assert_eq!(base64_no_pad(&[0u8; 256]).contains('='), false);
        assert_eq!(base64_no_pad(b"a"), "YQ");
    }
}
