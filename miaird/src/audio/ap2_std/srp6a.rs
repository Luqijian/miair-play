//! 标准 SRP-6a（RFC 5054 + srptools 语义）—— P12 S2 真机门禁修复。
//!
//! # 为什么要自己实现
//!
//! 之前直接用 vendored `srp` crate 的 `SrpClient`，但它与 HAP 接收端（shairport-sync /
//! Apple TV）实际使用的 srptools 语义**有三处不符**，mock 测试两端都用同一 crate 所以
//! 自洽全过，真机必然被拒（M4 返回 `code=0x02` Authentication failed）：
//!
//! | 项 | `srp` crate | srptools / 本模块 |
//! |---|---|---|
//! | `u` | `H(A ‖ B)` 无 padding | `H(PAD384(A) ‖ PAD384(B))` |
//! | `K`（会话密钥） | 直接用 S 的大端字节 | `H(S)`，64B 摘要 |
//! | `M1`（client proof） | `H(A ‖ B ‖ K)`，源码注释自承不符合规范 | `H(H(N)⊕H(g) ‖ H(I) ‖ salt ‖ A ‖ B ‖ K)` |
//!
//! 本模块只保留 `srp::groups::G_3072` 作为参数来源（N、g），数学全部自实现，
//! 并用 `docs/plan/_gen_srp_golden.py` 由 srptools 生成的 golden vector 逐字节锁定。
//!
//! # 数值表示（关键）
//!
//! srptools 的 `int_to_bytes` 是**最小大端表示**（无前导零、无 padding），
//! 只有 `pad()` 在 `u` 与 `k` 两处补齐到模数长度（G_3072 → 384B）。
//! `A`、`B`、`S`、`H(I)`、`H(N)⊕H(g)` 全部按最小表示参与哈希。

use num_bigint::BigUint;
use sha2::{Digest, Sha512};
use srp::groups::G_3072;

/// HAP pair-setup 固定用户名（HAP §5.6）。
pub const HAP_USERNAME: &[u8] = b"Pair-Setup";

/// SHA-512 摘要长度。
pub const HASH_LEN: usize = 64;

/// G_3072 模数字节长度（384B），`pad()` 的补齐目标。
pub const MOD_LEN: usize = 384;

fn sha512(parts: &[&[u8]]) -> [u8; HASH_LEN] {
    let mut h = Sha512::new();
    for p in parts {
        h.update(p);
    }
    let out = h.finalize();
    let mut r = [0u8; HASH_LEN];
    r.copy_from_slice(&out);
    r
}

/// 最小大端表示（srptools `int_to_bytes`）；0 → `[0]`。
fn minimal(v: &BigUint) -> Vec<u8> {
    v.to_bytes_be()
}

fn digest_to_uint(d: &[u8]) -> BigUint {
    BigUint::from_bytes_be(d)
}

/// 左补零到 `len`（srptools `pad()`）；已超长则原样返回（不应发生）。
fn padded(v: &BigUint, len: usize) -> Vec<u8> {
    let raw = minimal(v);
    if raw.len() >= len {
        return raw;
    }
    let mut out = vec![0u8; len];
    out[len - raw.len()..].copy_from_slice(&raw);
    out
}

/// 恒定时间比较（避免 proof 校验的时序侧信道）。
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// SRP-6a 客户端一次会话的全部中间量。
pub struct Srp6aClientSession {
    /// public A（最小大端），M3 里发给接收端。
    pub a_pub: Vec<u8>,
    /// premaster S（最小大端，G_3072 通常 384B）。
    pub premaster: Vec<u8>,
    /// 会话密钥 K = H(S)，64B —— HAP 的 `SessionKey`，控制通道 HKDF 的 IKM。
    pub key: [u8; HASH_LEN],
    /// client proof M1（= HAP 的 M3 proof），64B。
    pub m1: [u8; HASH_LEN],
    /// server proof M2（= HAP 的 M4 proof），64B。
    pub m2: [u8; HASH_LEN],
}

/// SRP-6a 服务端一次会话（仅测试用：模拟接收端验证 M3 并生成 M4）。
pub struct Srp6aServerSession {
    pub b_pub: Vec<u8>,
    pub premaster: Vec<u8>,
    pub key: [u8; HASH_LEN],
    pub m1: [u8; HASH_LEN],
    pub m2: [u8; HASH_LEN],
}

/// SRP-6a 参数集（HAP 固定 G_3072 + SHA-512）。
#[derive(Clone)]
pub struct Srp6a {
    n: BigUint,
    g: BigUint,
}

impl Srp6a {
    /// HAP 参数：RFC 5054 3072-bit group，g = 5，SHA-512。
    pub fn hap() -> Self {
        Self {
            n: G_3072.n.clone(),
            g: G_3072.g.clone(),
        }
    }

    /// 模数 N。
    pub fn n(&self) -> &BigUint {
        &self.n
    }

    /// 生成元 g。
    pub fn g(&self) -> &BigUint {
        &self.g
    }

    /// `k = H(N ‖ PAD(g))`（srptools `_mult`）。
    pub fn k(&self) -> BigUint {
        let nb = minimal(&self.n);
        let gb = padded(&self.g, nb.len());
        digest_to_uint(&sha512(&[&nb, &gb]))
    }

    /// `H(I)`，I = `username ‖ ":" ‖ password`。
    pub fn identity_hash(&self, username: &[u8], password: &[u8]) -> BigUint {
        let inner = sha512(&[username, b":", password]);
        digest_to_uint(&inner)
    }

    /// `x = H(salt ‖ H(I))`。
    pub fn x(&self, salt: &[u8], identity_hash: &BigUint) -> BigUint {
        digest_to_uint(&sha512(&[salt, &minimal(identity_hash)]))
    }

    /// `v = g^x mod N`。
    pub fn v(&self, x: &BigUint) -> BigUint {
        self.g.modpow(x, &self.n)
    }

    /// `A = g^a mod N`。
    pub fn a_pub(&self, a: &BigUint) -> BigUint {
        self.g.modpow(a, &self.n)
    }

    /// `B = (k·v + g^b) mod N`。
    pub fn b_pub(&self, b: &BigUint, v: &BigUint) -> BigUint {
        let k = self.k();
        ((k * v) + self.g.modpow(b, &self.n)) % &self.n
    }

    /// `u = H(PAD(A) ‖ PAD(B))`，两者都补齐到模数长度。
    pub fn u(&self, a_pub: &BigUint, b_pub: &BigUint) -> BigUint {
        let len = minimal(&self.n).len();
        let ab = padded(a_pub, len);
        let bb = padded(b_pub, len);
        digest_to_uint(&sha512(&[&ab, &bb]))
    }

    /// `S = (B - k·v)^(a + u·x) mod N`（客户端）。
    pub fn client_premaster(
        &self,
        b_pub: &BigUint,
        v: &BigUint,
        a: &BigUint,
        u: &BigUint,
        x: &BigUint,
    ) -> BigUint {
        let k = self.k();
        let base = ((b_pub + &self.n) - ((k * v) % &self.n)) % &self.n;
        let exp = a + (u * x);
        base.modpow(&exp, &self.n)
    }

    /// `S = (A · v^u)^b mod N`（服务端）。
    pub fn server_premaster(&self, a_pub: &BigUint, v: &BigUint, b: &BigUint, u: &BigUint) -> BigUint {
        let base = (a_pub * v.modpow(u, &self.n)) % &self.n;
        base.modpow(b, &self.n)
    }

    /// `K = H(S)`，S 用最小大端表示。
    pub fn session_key(&self, premaster: &BigUint) -> [u8; HASH_LEN] {
        sha512(&[&minimal(premaster)])
    }

    /// client proof M1 = `H( H(N)⊕H(g) ‖ H(user) ‖ salt ‖ A ‖ B ‖ K )`。
    ///
    /// 注意：srptools（pyatv 用的实现）在 M1 里放的是 `H(username)`，**不是**
    /// 标准 SRP 的 `H(username ":" password)`。真机 HAP 接收端按 srptools 行为校验，
    /// 所以这里必须只哈希用户名（`b"Pair-Setup"`）。
    pub fn m1(
        &self,
        username: &[u8],
        salt: &[u8],
        a_pub: &BigUint,
        b_pub: &BigUint,
        key: &[u8; HASH_LEN],
    ) -> [u8; HASH_LEN] {
        let hn = digest_to_uint(&sha512(&[&minimal(&self.n)]));
        let hg = digest_to_uint(&sha512(&[&minimal(&self.g)]));
        let nxor = hn ^ hg;
        let h_user = digest_to_uint(&sha512(&[username]));
        sha512(&[
            &minimal(&nxor),
            &minimal(&h_user),
            salt,
            &minimal(a_pub),
            &minimal(b_pub),
            key,
        ])
    }

    /// server proof M2 = `H( A ‖ M1 ‖ K )`。
    pub fn m2(&self, a_pub: &BigUint, m1: &[u8; HASH_LEN], key: &[u8; HASH_LEN]) -> [u8; HASH_LEN] {
        sha512(&[&minimal(a_pub), m1, key])
    }

    /// 客户端一步算完 A / S / K / M1 / M2。
    pub fn client_session(
        &self,
        a: &BigUint,
        salt: &[u8],
        username: &[u8],
        password: &[u8],
        b_pub: &BigUint,
    ) -> Srp6aClientSession {
        let identity = self.identity_hash(username, password);
        let x = self.x(salt, &identity);
        let v = self.v(&x);
        let a_pub = self.a_pub(a);
        let u = self.u(&a_pub, b_pub);
        let premaster = self.client_premaster(b_pub, &v, a, &u, &x);
        let key = self.session_key(&premaster);
        let m1 = self.m1(username, salt, &a_pub, b_pub, &key);
        let m2 = self.m2(&a_pub, &m1, &key);
        Srp6aClientSession {
            a_pub: minimal(&a_pub),
            premaster: minimal(&premaster),
            key,
            m1,
            m2,
        }
    }

    /// 服务端一步算完 B / S / K / M1 / M2（测试与 mock 接收端用）。
    pub fn server_session(
        &self,
        b: &BigUint,
        salt: &[u8],
        username: &[u8],
        password: &[u8],
        a_pub_bytes: &[u8],
    ) -> Srp6aServerSession {
        let identity = self.identity_hash(username, password);
        let x = self.x(salt, &identity);
        let v = self.v(&x);
        let b_pub = self.b_pub(b, &v);
        let a_pub = BigUint::from_bytes_be(a_pub_bytes);
        let u = self.u(&a_pub, &b_pub);
        let premaster = self.server_premaster(&a_pub, &v, b, &u);
        let key = self.session_key(&premaster);
        let m1 = self.m1(username, salt, &a_pub, &b_pub, &key);
        let m2 = self.m2(&a_pub, &m1, &key);
        Srp6aServerSession {
            b_pub: minimal(&b_pub),
            premaster: minimal(&premaster),
            key,
            m1,
            m2,
        }
    }

    /// 校验对端给的 M1（服务端视角）。
    pub fn verify_m1(&self, expected: &[u8; HASH_LEN], got: &[u8]) -> Result<(), String> {
        if ct_eq(expected, got) {
            Ok(())
        } else {
            Err("SRP M1（client proof）不匹配".to_string())
        }
    }

    /// 校验对端给的 M2（客户端视角，即 HAP 的 M4）。
    pub fn verify_m2(&self, expected: &[u8; HASH_LEN], got: &[u8]) -> Result<(), String> {
        if ct_eq(expected, got) {
            Ok(())
        } else {
            Err("SRP M2（server proof）不匹配".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// golden vector 由 srptools 1.0.0 生成，见 `docs/plan/_gen_srp_golden.py`。
    /// 固定：salt、a、b、PIN=3939、USERNAME="Pair-Setup"、PRIME_3072、SHA-512。
    const GV_SALT: &[u8] = &[
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];
    const GV_A: [u8; 32] = [0x11; 32];
    const GV_B: [u8; 32] = [0x22; 32];
    const GV_X: &str = "eda93fd9fc920fd843a3e5aeba83becdfd79ce2910dcf5998a91bf080e0f624d\
1bc2b10fed2f8afb55e1b1ca0256606583d10c95deb25c1c9617a3ec60128d2c";
    const GV_A_PUB: &str = "c9534137";
    const GV_B_PUB: &str = "311b9a6d";
    const GV_K: &str = "aaefc2612a5e2c412233babf49db84ab4e1b6830749da3a301b1de768b5cd06c\
3271c049850b5e7d3e53d38792a715a95d450033ac7f5a26f222074a912eaa4b";
    const GV_M1: &str = "645bf3b3685a05ecac013dd8a840451c77f52ac3ae78d3264c377a42b4fbad78\
266b1075d107dbb1f387720282489224fd50cb22a4156d6a772a26f3cd46c8a6";
    const GV_M2: &str = "0d88c9ba5c7574e84edeff28b2515381fc4c8021b86f84fedc753290c5feafb6\
220f6755685ff2df598f91ef59f77ccde954b42c70fb6fc0475a2403a29d68da";

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    fn to_hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn golden_vector_x_matches_srptools() {
        let srp = Srp6a::hap();
        let identity = srp.identity_hash(HAP_USERNAME, b"3939");
        let x = srp.x(GV_SALT, &identity);
        assert_eq!(to_hex(&minimal(&x)), GV_X, "x 与 srptools 不一致");
    }

    #[test]
    fn golden_vector_full_session_matches_srptools() {
        let srp = Srp6a::hap();
        let a = BigUint::from_bytes_be(&GV_A);
        let b = BigUint::from_bytes_be(&GV_B);

        // 服务端先出 B（等价于接收端 M2 响应）
        let identity = srp.identity_hash(HAP_USERNAME, b"3939");
        let x = srp.x(GV_SALT, &identity);
        let v = srp.v(&x);
        let b_pub = srp.b_pub(&b, &v);
        let b_pub_bytes = minimal(&b_pub);
        assert!(
            to_hex(&b_pub_bytes).starts_with(GV_B_PUB),
            "B 前缀不符: {}",
            &to_hex(&b_pub_bytes)[..16]
        );
        assert_eq!(b_pub_bytes.len(), MOD_LEN);

        // 客户端 M3
        let client = srp.client_session(&a, GV_SALT, HAP_USERNAME, b"3939", &b_pub);
        assert!(
            to_hex(&client.a_pub).starts_with(GV_A_PUB),
            "A 前缀不符: {}",
            &to_hex(&client.a_pub)[..16]
        );
        assert_eq!(client.a_pub.len(), MOD_LEN);
        assert_eq!(to_hex(&client.key), GV_K, "K = H(S) 与 srptools 不一致");
        assert_eq!(to_hex(&client.m1), GV_M1, "M1 与 srptools 不一致");
        assert_eq!(to_hex(&client.m2), GV_M2, "M2 与 srptools 不一致");

        // 服务端独立算一遍，S/K/M1/M2 必须一致
        let server = srp.server_session(&b, GV_SALT, HAP_USERNAME, b"3939", &client.a_pub);
        assert_eq!(server.premaster, client.premaster, "双向 S 必须一致");
        assert_eq!(server.key, client.key, "双向 K 必须一致");
        assert_eq!(server.m1, client.m1, "双向 M1 必须一致");
        assert_eq!(server.m2, client.m2, "双向 M2 必须一致");
        srp.verify_m1(&server.m1, &client.m1).unwrap();
        srp.verify_m2(&client.m2, &server.m2).unwrap();
    }

    #[test]
    fn premaster_is_384_bytes_for_g3072() {
        let srp = Srp6a::hap();
        let a = BigUint::from_bytes_be(&GV_A);
        let b = BigUint::from_bytes_be(&GV_B);
        let identity = srp.identity_hash(HAP_USERNAME, b"3939");
        let x = srp.x(GV_SALT, &identity);
        let v = srp.v(&x);
        let b_pub = srp.b_pub(&b, &v);
        let client = srp.client_session(&a, GV_SALT, HAP_USERNAME, b"3939", &b_pub);
        assert_eq!(client.premaster.len(), MOD_LEN, "G_3072 premaster 应 384B");
        assert_eq!(client.key.len(), HASH_LEN, "K = H(S) 应 64B");
    }

    #[test]
    fn wrong_pin_produces_different_proof() {
        let srp = Srp6a::hap();
        let a = BigUint::from_bytes_be(&GV_A);
        let b = BigUint::from_bytes_be(&GV_B);
        let identity = srp.identity_hash(HAP_USERNAME, b"3939");
        let x = srp.x(GV_SALT, &identity);
        let v = srp.v(&x);
        let b_pub = srp.b_pub(&b, &v);

        let good = srp.client_session(&a, GV_SALT, HAP_USERNAME, b"3939", &b_pub);
        let bad = srp.client_session(&a, GV_SALT, HAP_USERNAME, b"1234", &b_pub);
        assert_ne!(good.m1, bad.m1, "不同 PIN 必须得到不同 M1");
        assert_ne!(good.key, bad.key);
        // 服务端用正确 PIN 验证错误 PIN 的 proof 必须失败
        let server = srp.server_session(&b, GV_SALT, HAP_USERNAME, b"3939", &bad.a_pub);
        assert!(srp.verify_m1(&server.m1, &bad.m1).is_err());
    }

    #[test]
    fn pad_and_minimal_follow_srptools() {
        let srp = Srp6a::hap();
        // g = 5 → minimal [0x05]，padded 到 384B
        assert_eq!(minimal(srp.g()), vec![0x05]);
        assert_eq!(padded(srp.g(), MOD_LEN).len(), MOD_LEN);
        assert_eq!(padded(srp.g(), MOD_LEN)[MOD_LEN - 1], 0x05);
        // 最小表示不补前导零
        assert_eq!(minimal(&BigUint::from(0x0102u32)), vec![0x01, 0x02]);
        // k = H(N ‖ PAD(g)) 长度 64B
        assert_eq!(minimal(&srp.k()).len(), HASH_LEN);
    }
}
