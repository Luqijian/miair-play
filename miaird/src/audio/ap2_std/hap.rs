//! HAP pair-setup 的 SRP-6a 控制器核心（P12 S2）。
//!
//! HAP（HomeKit）pair-setup 使用 SRP-6a，参数固定：
//! - group = 3072-bit MODP（g=5，RFC5054 G_3072）
//! - hash  = SHA-512
//! - username = `Pair-Setup`（HAP §5.6）
//! - password = 8 位 setup code（AirPlay 2 transient 常用默认 `3939`，报告 02 §5.2，B）
//! - `x = H(salt ‖ H(username ‖ ":" ‖ code))` —— 与 `srp` crate 的 `compute_x` 完全一致
//! - shared secret S = g^(ab) mod N，长度 = 群模数 = 384B（3072 bit）；会话密钥由 HKDF-SHA512 从 S 派生
//!
//! 本模块只做 SRP 数学（M1→M3→M4 三步），不碰 TLV8 组包（tlv8.rs）与 HTTP 传输（S5）。
//! 用 `srp::server::SrpServer` 在本地成对的单测验证完整握手，因此**不依赖任何真机接收端**。

use num_bigint::BigUint;
use rand::RngCore;
use srp::client::SrpClient;
use srp::groups::G_3072;
use sha2::Sha512;

/// HAP 固定用户名。
pub const HAP_USERNAME: &[u8] = b"Pair-Setup";

/// SRP 控制器会话（pair-setup M1→M3）。
pub struct HapPairSetup {
    client: SrpClient<'static, Sha512>,
    a: Vec<u8>,
}

impl HapPairSetup {
    /// 开始一次 pair-setup，生成随机 private `a`，返回会话对象。
    ///
    /// `a` 建议 32B 随机；调用方通过 `a_pub()` 取 M1 的 public A（大端）。
    pub fn start(rng: &mut impl RngCore) -> Self {
        let mut a = vec![0u8; 32];
        rng.fill_bytes(&mut a);
        if a.iter().all(|&b| b == 0) {
            a[31] = 1;
        }
        Self {
            client: SrpClient::new(&G_3072),
            a,
        }
    }

    /// M1 的 public A = g^a mod N，大端字节（HAP TLV type 0x03）。
    pub fn a_pub(&self) -> Vec<u8> {
        let a = BigUint::from_bytes_be(&self.a);
        self.client.compute_a_pub(&a).to_bytes_be()
    }

    /// M1 → M3：用收到的 salt + B public 计算 client proof（M3）与 384B shared secret S。
    ///
    /// 返回 `(proof_m3, shared_secret_be)`；shared_secret 384B，需再经 HKDF 派生实际会话密钥。
    pub fn process_challenge(
        &self,
        salt: &[u8],
        b_pub: &[u8],
        pin: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let verifier = self
            .client
            .process_reply(&self.a, HAP_USERNAME, pin, salt, b_pub)
            .map_err(|e| format!("SRP process_reply 失败: {e:?}"))?;
        Ok((verifier.proof().to_vec(), verifier.key().to_vec()))
    }

    /// M1 → M3 + 预期 M4：用收到的 salt + B public 计算 client proof（M3）、
    /// 预期 server proof（M2）与 384B shared secret S。
    ///
    /// `srp::SrpClientVerifier::proof()` 返回的是 M1(=HAP M3)，M2 需由
    /// `srp::utils::compute_m2(a_pub, m1, key)` 显式重算——之前版本误把
    /// client proof 当 expected_m2 占位，已修正。调用方用
    /// [`HapSetupResult::verify_m4`] 校验接收端回的 M4。
    pub fn process_challenge_with_m2(
        &self,
        salt: &[u8],
        b_pub: &[u8],
        pin: &[u8],
    ) -> Result<HapSetupResult, String> {
        let verifier = self
            .client
            .process_reply(&self.a, HAP_USERNAME, pin, salt, b_pub)
            .map_err(|e| format!("SRP process_reply 失败: {e:?}"))?;
        let proof_m3 = verifier.proof().to_vec();
        let shared_secret = verifier.key().to_vec();
        Ok(HapSetupResult {
            proof_m3,
            shared_secret,
            verifier,
        })
    }
}

/// pair-setup 阶段结果。
pub struct HapSetupResult {
    /// 发给 accessory 的 M3（client proof，TLV type 0x04）。
    pub proof_m3: Vec<u8>,
    /// 384B shared secret S = g^(ab) mod N（HKDF 输入）。
    pub shared_secret: Vec<u8>,
    /// 保留 SRP verifier 以校验 accessory 的 M4（server proof）。
    verifier: srp::client::SrpClientVerifier<Sha512>,
}

impl HapSetupResult {
    /// 校验 accessory 回的 M4（server proof，HAP TLV type 0x04 in M4）。
    pub fn verify_m4(&self, m4: &[u8]) -> Result<(), String> {
        self.verifier
            .verify_server(m4)
            .map_err(|e| format!("HAP M4 server proof 校验失败: {e:?}"))
    }
}

/// HAP 会话密钥派生（HAP §5.6.5）：K = HKDF-SHA512(S, "Pair-Setup-Encrypt-Salt", "Pair-Setup-Encrypt-Info")。
///
/// 注意：这是 **pair-setup 消息加密 key**，不是音频 shk！两者派生链不同。
pub fn derive_session_key(shared_secret: &[u8]) -> Result<[u8; 32], String> {
    use hkdf::Hkdf;
    let hk = Hkdf::<Sha512>::new(Some(b"Pair-Setup-Encrypt-Salt"), shared_secret);
    let mut key = [0u8; 32];
    hk.expand(b"Pair-Setup-Encrypt-Info", &mut key)
        .map_err(|e| format!("HKDF session key 失败: {e:?}"))?;
    Ok(key)
}

/// 音频流 key（shk）派生 —— **与配对消息 key 不同的另一条链**。
///
/// 报告 02 §5.2/§6.3（A/B 级）明确：
/// - pair-verify 路径：shk = SessionKey 前 32B（本身就是 32B）；
/// - HAP transient 路径：`S = g^(ab) mod N`（384B），
///   `shk = SHA-512(S)[0..32]`，**不经过 HKDF**（owntone `airplay.c`
///   `AIRPLAY_AUDIO_KEY_LEN = 32` 注释；airplay2-sender-cpp 7 步配方第 4 步）。
///
/// 同一个 shk 既作音频 RTP AEAD key，又明文放在 SETUP#2 的 `streams[].shk`，
/// 接收端直接用它解密——这是 AP2 相对 AP1（FairPlay 取 key）的最大简化。
///
/// # S0 校准点
/// 本函数按 A/B 级证据实现；真机门（openairplay/airplay2-receiver）打通后
/// 需用抓包验证 transient 路径的 shk 是否确为 `SHA-512(S)[0..32]`（而非 HKDF 输出）。
pub fn derive_audio_shk(shared_secret: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha512};
    let digest = Sha512::digest(shared_secret);
    let mut shk = [0u8; 32];
    shk.copy_from_slice(&digest[..32]);
    shk
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use srp::server::SrpServer;

    /// 完整 SRP 握手：client(HapPairSetup) ↔ server(srp::SrpServer)，G_3072 + SHA-512。
    fn full_handshake(pin: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = [0x42u8; 32];

        // server 预生成 verifier v 和 B public
        let client = SrpClient::<Sha512>::new(&G_3072);
        let identity = SrpClient::<Sha512>::compute_identity_hash(HAP_USERNAME, pin);
        let x = SrpClient::<Sha512>::compute_x(&identity, salt);
        let v = client.compute_v(&x);
        let server = SrpServer::<Sha512>::new(&G_3072);
        let b_pub = server.compute_public_ephemeral(&b_priv, &v.to_bytes_be());

        // client M1 → M3
        let mut rng = StdRng::seed_from_u64(12345);
        let controller = HapPairSetup::start(&mut rng);
        let (m3, secret_client) = controller.process_challenge(salt, &b_pub, pin).unwrap();

        // server 验证 M3 → M2
        let server_verifier = server
            .process_reply(&b_priv, &v.to_bytes_be(), &controller.a_pub())
            .unwrap();
        server_verifier.verify_client(&m3).unwrap();
        let m2 = server_verifier.proof().to_vec();
        let secret_server = server_verifier.key().to_vec();

        assert_eq!(secret_client.len(), 384, "G_3072 shared secret 应 384B");
        assert_eq!(secret_client, secret_server, "双向 shared secret 必须一致");
        (m2, secret_client)
    }

    #[test]
    fn handshake_default_pin_3939() {
        let (m2, secret) = full_handshake(b"3939");
        assert_eq!(m2.len(), 64); // SHA-512 proof
        assert_eq!(secret.len(), 384);
    }

    #[test]
    fn m4_server_proof_verification() {
        // 用 process_challenge_with_m2 + verify_m4 完整走一遍 M1→M4，
        // 确认之前「expected_m2=client proof」的占位 bug 已修。
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = [0x42u8; 32];
        let pin = b"3939";
        let client = SrpClient::<Sha512>::new(&G_3072);
        let identity = SrpClient::<Sha512>::compute_identity_hash(HAP_USERNAME, pin);
        let x = SrpClient::<Sha512>::compute_x(&identity, salt);
        let v = client.compute_v(&x);
        let server = SrpServer::<Sha512>::new(&G_3072);
        let b_pub = server.compute_public_ephemeral(&b_priv, &v.to_bytes_be());

        let mut rng = StdRng::seed_from_u64(99);
        let controller = HapPairSetup::start(&mut rng);
        let result = controller
            .process_challenge_with_m2(salt, &b_pub, pin)
            .unwrap();

        let server_verifier = server
            .process_reply(&b_priv, &v.to_bytes_be(), &controller.a_pub())
            .unwrap();
        server_verifier.verify_client(&result.proof_m3).unwrap();
        let m2 = server_verifier.proof().to_vec();

        assert!(result.verify_m4(&m2).is_ok(), "真 M4 应通过校验");
        assert!(result.verify_m4(b"wrong proof").is_err(), "错误 M4 应拒绝");
    }

    #[test]
    fn handshake_other_pin() {
        let (_, secret) = full_handshake(b"12345678");
        assert_eq!(secret.len(), 384);
    }

    #[test]
    fn wrong_pin_m3_rejected() {
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = [0x42u8; 32];
        let client = SrpClient::<Sha512>::new(&G_3072);
        let identity = SrpClient::<Sha512>::compute_identity_hash(HAP_USERNAME, b"3939");
        let x = SrpClient::<Sha512>::compute_x(&identity, salt);
        let v = client.compute_v(&x);
        let server = SrpServer::<Sha512>::new(&G_3072);
        let b_pub = server.compute_public_ephemeral(&b_priv, &v.to_bytes_be());

        let mut rng = StdRng::seed_from_u64(7);
        let controller = HapPairSetup::start(&mut rng);
        // client 用错误 PIN
        let (m3, _) = controller.process_challenge(salt, &b_pub, b"0000").unwrap();
        // server 用正确 PIN 的 verifier → M3 校验失败
        let server_verifier = server
            .process_reply(&b_priv, &v.to_bytes_be(), &controller.a_pub())
            .unwrap();
        assert!(server_verifier.verify_client(&m3).is_err());
    }

    #[test]
    fn audio_shk_is_sha512_prefix_not_hkdf() {
        // 报告 02 §5.2 A/B：shk = SHA-512(S)[0..32]，与 HKDF session key 不同。
        let s = vec![0xABu8; 384];
        let shk = derive_audio_shk(&s);
        let expected = <sha2::Sha512 as sha2::Digest>::digest(&s);
        assert_eq!(&shk[..], &expected[..32]);
        assert_ne!(shk, derive_session_key(&s).unwrap());
    }

    #[test]
    fn session_key_is_32_bytes() {
        let (_, secret) = full_handshake(b"3939");
        let key = derive_session_key(&secret).unwrap();
        assert_eq!(key.len(), 32);
    }
}
