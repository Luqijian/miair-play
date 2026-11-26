//! HAP pair-setup 的 SRP-6a 控制器核心（P12 S2）。
//!
//! HAP（HomeKit）pair-setup 使用 SRP-6a，参数固定：
//! - group = 3072-bit MODP（g=5，RFC5054 G_3072）
//! - hash  = SHA-512
//! - username = `Pair-Setup`（HAP §5.6）
//! - password = 4~8 位 setup code（AirPlay 2 transient 固定 `3939`）
//!
//! # 2026-11 真机门禁修复（重要）
//!
//! 早期版本直接调用 vendored `srp` crate 的 `SrpClient`，它与接收端实际使用的
//! srptools 语义有三处不符（`u` 无 PAD、`K` 直接用 S、`M1` 用简化式），导致
//! mock 测试自洽全过但真机 M4 一律返回 `code=0x02`（Authentication failed）。
//! 现改为 [`super::srp6a::Srp6a`] 的标准实现，并用 srptools 生成的 golden
//! vector 逐字节锁定（`docs/plan/_gen_srp_golden.py`）。
//!
//! 本模块只做 SRP 数学（M1→M3→M4 三步），不碰 TLV8 组包（tlv8.rs）与 HTTP 传输（S5）。

use num_bigint::BigUint;
use rand::RngCore;
use sha2::Sha512;

use super::srp6a::{Srp6a, HASH_LEN};

/// HAP pair-setup 固定用户名（HAP §5.6），转发自 srp6a。
pub use super::srp6a::HAP_USERNAME;

/// SRP 控制器会话（pair-setup M1→M3）。
pub struct HapPairSetup {
    srp: Srp6a,
    a: BigUint,
}

impl HapPairSetup {
    /// 开始一次 pair-setup，生成随机 private `a`，返回会话对象。
    ///
    /// `a` 建议 32B 随机；调用方通过 `a_pub()` 取 M1 的 public A（最小大端）。
    pub fn start(rng: &mut impl RngCore) -> Self {
        let mut a = vec![0u8; 32];
        rng.fill_bytes(&mut a);
        if a.iter().all(|&b| b == 0) {
            a[31] = 1;
        }
        Self {
            srp: Srp6a::hap(),
            a: BigUint::from_bytes_be(&a),
        }
    }

    /// 用固定 private `a` 构造（golden vector / 复现测试用）。
    pub fn with_private_a(a: &[u8]) -> Self {
        Self {
            srp: Srp6a::hap(),
            a: BigUint::from_bytes_be(a),
        }
    }

    /// M1 的 public A = g^a mod N，最小大端字节（HAP TLV type 0x03）。
    pub fn a_pub(&self) -> Vec<u8> {
        self.srp.a_pub(&self.a).to_bytes_be()
    }

    /// M1 → M3：用收到的 salt + B public 计算 client proof（M3）与 384B premaster S。
    ///
    /// 返回 `(proof_m3, premaster_be)`；注意 `proof_m3` 是标准 SRP M1（64B），
    /// `premaster_be` 是 S（通常 384B），二者都不是会话密钥。
    pub fn process_challenge(
        &self,
        salt: &[u8],
        b_pub: &[u8],
        pin: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let session = self.session(salt, b_pub, pin);
        Ok((session.m1.to_vec(), session.premaster))
    }

    /// M1 → M3 + 预期 M4：一次性算出 client proof（M3）、预期 server proof（M4）、
    /// premaster S 与 HAP 会话密钥 K = H(S)。
    pub fn process_challenge_with_m2(
        &self,
        salt: &[u8],
        b_pub: &[u8],
        pin: &[u8],
    ) -> Result<HapSetupResult, String> {
        let session = self.session(salt, b_pub, pin);
        Ok(HapSetupResult {
            proof_m3: session.m1.to_vec(),
            shared_secret: session.premaster,
            session_key: session.key,
            expected_m4: session.m2,
            srp: self.srp.clone(),
        })
    }

    fn session(&self, salt: &[u8], b_pub: &[u8], pin: &[u8]) -> super::srp6a::Srp6aClientSession {
        let b = BigUint::from_bytes_be(b_pub);
        self.srp
            .client_session(&self.a, salt, HAP_USERNAME, pin, &b)
    }
}

/// pair-setup 阶段结果。
pub struct HapSetupResult {
    /// 发给 accessory 的 M3（client proof M1，TLV type 0x04），64B。
    pub proof_m3: Vec<u8>,
    /// premaster S = g^(ab) mod N，最小大端，G_3072 通常 384B。
    pub shared_secret: Vec<u8>,
    /// HAP `SessionKey` K = SHA-512(S)，64B —— 控制通道 HKDF 的 **IKM**。
    pub session_key: [u8; HASH_LEN],
    /// 预期 accessory 回的 M4（server proof M2），64B。
    expected_m4: [u8; HASH_LEN],
    srp: Srp6a,
}

impl HapSetupResult {
    /// 校验 accessory 回的 M4（server proof，HAP TLV type 0x04 in M4）。
    pub fn verify_m4(&self, m4: &[u8]) -> Result<(), String> {
        self.srp
            .verify_m2(&self.expected_m4, m4)
            .map_err(|e| format!("HAP M4 server proof 校验失败: {e}"))
    }

    /// 预期 M4 的字节（调试/日志用）。
    pub fn expected_m4(&self) -> &[u8] {
        &self.expected_m4
    }
}

/// HAP 会话密钥派生（HAP §5.6.5）：`HKDF-SHA512(IKM = K, "Pair-Setup-Encrypt-Salt",
/// "Pair-Setup-Encrypt-Info")`。
///
/// 注意 IKM 是 **K = H(S)**（64B），不是 S（384B）—— pyatv
/// `auth/hap_srp.py:171-181` 用 `self._session.key` 即 K。这是真机门禁踩过的坑之一。
///
/// 该 key 只用于 pair-setup 的 M5/M6 加密消息；transient 路径没有 M5/M6，
/// 控制通道用的是 [`super::rtsp_crypto::derive_control_keys`]（salt = `Control-Salt`）。
pub fn derive_session_key(session_key: &[u8]) -> Result<[u8; 32], String> {
    use hkdf::Hkdf;
    let hk = Hkdf::<Sha512>::new(Some(b"Pair-Setup-Encrypt-Salt"), session_key);
    let mut key = [0u8; 32];
    hk.expand(b"Pair-Setup-Encrypt-Info", &mut key)
        .map_err(|e| format!("HKDF session key 失败: {e:?}"))?;
    Ok(key)
}

/// 音频流 key（shk）派生。
///
/// shk 是**发送端自选**的 32B 值，明文放在 SETUP plist 的 `streams[].shk`，
/// 接收端直接拿它解密 RTP —— 值本身没有"对不对"（pyatv
/// `protocols/raop/protocols/airplayv2.py:112-125` 注释：*"It doesn't really
/// matter what the key is (could be hardcoded) as it's merely a security
/// feature"*）。
///
/// 本实现镜像 pyatv 的做法：`HKDF-SHA512(IKM = K, "Events-Salt",
/// "Events-Write-Encryption-Key")[0..32]`，与真实 Apple 发送端同源。
pub fn derive_audio_shk(session_key: &[u8]) -> [u8; 32] {
    use hkdf::Hkdf;
    let hk = Hkdf::<Sha512>::new(Some(b"Events-Salt"), session_key);
    let mut out = [0u8; 32];
    // 32B 输出远小于 HKDF-SHA512 上限，expand 不会失败。
    hk.expand(b"Events-Write-Encryption-Key", &mut out)
        .expect("HKDF expand 32B 不应失败");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    /// 完整 SRP 握手：client(HapPairSetup) ↔ server(srp6a::server_session)。
    fn full_handshake(pin: &[u8]) -> (Vec<u8>, Vec<u8>, [u8; HASH_LEN]) {
        let srp = Srp6a::hap();
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = BigUint::from_bytes_be(&[0x42u8; 32]);

        let mut rng = StdRng::seed_from_u64(12345);
        let controller = HapPairSetup::start(&mut rng);
        let a_pub = controller.a_pub();

        // 服务端先出 B（模拟 M2 响应）
        let server = srp.server_session(&b_priv, salt, HAP_USERNAME, pin, &a_pub);
        let client = srp.client_session(
            &controller.a,
            salt,
            HAP_USERNAME,
            pin,
            &BigUint::from_bytes_be(&server.b_pub),
        );

        assert_eq!(client.premaster.len(), 384, "G_3072 premaster 应 384B");
        assert_eq!(server.premaster, client.premaster, "双向 S 必须一致");
        assert_eq!(server.key, client.key, "双向 K 必须一致");
        assert_eq!(server.m1, client.m1, "双向 M1 必须一致");
        (client.m2.to_vec(), client.premaster, client.key)
    }

    #[test]
    fn handshake_default_pin_3939() {
        let (m4, secret, key) = full_handshake(b"3939");
        assert_eq!(m4.len(), 64);
        assert_eq!(secret.len(), 384);
        assert_eq!(key.len(), 64);
    }

    #[test]
    fn m4_server_proof_verification() {
        let srp = Srp6a::hap();
        let salt = b"0123456789abcdef0123456789abcdef";
        let pin = b"3939";
        let b_priv = BigUint::from_bytes_be(&[0x42u8; 32]);

        let mut rng = StdRng::seed_from_u64(99);
        let controller = HapPairSetup::start(&mut rng);
        let a_pub = controller.a_pub();
        let server = srp.server_session(&b_priv, salt, HAP_USERNAME, pin, &a_pub);

        let result = controller
            .process_challenge_with_m2(salt, &server.b_pub, pin)
            .unwrap();

        assert!(result.verify_m4(&server.m2).is_ok(), "真 M4 应通过校验");
        assert!(result.verify_m4(b"wrong proof").is_err(), "错误 M4 应拒绝");
        assert_eq!(result.proof_m3, server.m1.to_vec(), "M3 应等于服务端算出的 M1");
        assert_eq!(result.session_key, server.key);
    }

    #[test]
    fn handshake_other_pin() {
        let (_, secret, _) = full_handshake(b"12345678");
        assert_eq!(secret.len(), 384);
    }

    #[test]
    fn wrong_pin_m3_rejected() {
        let srp = Srp6a::hap();
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = BigUint::from_bytes_be(&[0x42u8; 32]);

        let mut rng = StdRng::seed_from_u64(7);
        let controller = HapPairSetup::start(&mut rng);
        let a_pub = controller.a_pub();
        // 服务端用正确 PIN 生成 B
        let server = srp.server_session(&b_priv, salt, HAP_USERNAME, b"3939", &a_pub);
        // client 用错误 PIN → M3 必须被拒
        let (m3, _) = controller
            .process_challenge(salt, &server.b_pub, b"0000")
            .unwrap();
        assert!(srp.verify_m1(&server.m1, &m3).is_err());
    }

    #[test]
    fn audio_shk_differs_from_session_key() {
        // shk 由 K 经 Events-Salt HKDF 派生，与控制/配对 key 都不同。
        let k = [0xABu8; 64];
        let shk = derive_audio_shk(&k);
        assert_eq!(shk.len(), 32);
        assert_ne!(shk, derive_session_key(&k).unwrap());
    }

    #[test]
    fn session_key_is_32_bytes() {
        let (_, _, key) = full_handshake(b"3939");
        let derived = derive_session_key(&key).unwrap();
        assert_eq!(derived.len(), 32);
    }
}
