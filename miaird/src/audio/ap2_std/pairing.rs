//! P12 S5：HAP pair-setup（M1–M4，transient）的 TLV8/HTTP 编排。
//!
//! 这是 AP2 7 步流程的**第 1 步**（加密 RTSP 之前，明文 HTTP）：
//! `POST /pair-setup`，TLV8 body，SRP-6a-3072/SHA-512/PIN 3939。
//! transient 只做 M1→M4 四步（不做 M5/M6 长期身份签名），
//! 完成后 `EncryptionKey = SRP shared secret S`（384B，D1=B，设计稿 §3.2）。
//!
//! 本模块只做明文 HTTP/TLV8 字节交互 + 调用 hap.rs 的 SRP 数学，
//! 用 mock TcpListener 离线验证完整 M1→M4，不依赖 S0 真机门。

use super::hap::{self, HapPairSetup};
use super::tlv8::{self, Tlv};
use rand::rngs::StdRng;
use rand::SeedableRng;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{timeout, Duration};

/// HAP TLV8 tag（报告 02 §5.2，A）。
const TAG_METHOD: u8 = 0x00;
const TAG_SALT: u8 = 0x02;
const TAG_PUBLIC_KEY: u8 = 0x03;
const TAG_PROOF: u8 = 0x04;
const TAG_STATE: u8 = 0x06;
const TAG_ERROR: u8 = 0x07;
/// HAP `Flags`（0x13）；transient 配对要求 `Flags=0x10`。
const TAG_FLAGS: u8 = 0x13;
/// `Flags.TransientPairing`
const FLAGS_TRANSIENT: u8 = 0x10;

/// transient pair-setup 方法值（HAP Method=0）。
const METHOD_TRANSIENT: u8 = 0x00;

const IO_TIMEOUT: Duration = Duration::from_secs(15);

/// 配对结果：RTSP 用 EncryptionKey + 音频 shk。
#[derive(Debug, Clone)]
pub struct Pairing {
    /// 加密 RTSP 用的 EncryptionKey（transient = SRP shared secret S，384B）。
    pub encryption_key: Vec<u8>,
    /// 音频流 key（SHA-512(S)[0..32]，报告 02 §5.2 A/B）。
    pub shk: [u8; 32],
}

/// HAP pair-setup M1 请求体：Method=Transient, State=1。
pub fn m1_body() -> Vec<u8> {
    tlv8::encode(&[
        tlv8::one(TAG_METHOD, vec![METHOD_TRANSIENT]),
        tlv8::one(TAG_STATE, vec![0x01]),
        tlv8::one(TAG_FLAGS, vec![FLAGS_TRANSIENT]),
    ])
}

/// 解析 M2 响应中的 salt(0x02) + B public(0x03) + state(0x08=2)。
pub fn parse_m2(body: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let items = tlv8::decode(body)?;
    if let Some(err) = tlv8::get(&items, TAG_ERROR) {
        return Err(format!("pair-setup M2 返回错误 code=0x{:02x}", err.first().copied().unwrap_or(0)));
    }
    let state = tlv8::get(&items, TAG_STATE)
        .and_then(|s| s.first())
        .copied()
        .unwrap_or(0);
    if state != 0x02 {
        return Err(format!("M2 state 期望 0x02，实际 0x{state:02x}"));
    }
    let salt = tlv8::get(&items, TAG_SALT)
        .ok_or("M2 缺 salt(0x02)")?
        .to_vec();
    let b_pub = tlv8::get(&items, TAG_PUBLIC_KEY)
        .ok_or("M2 缺 B public(0x03)")?
        .to_vec();
    Ok((salt, b_pub))
}

/// 构造 M3 请求体：A public(0x03) + client proof M3(0x04) + State=3。
pub fn m3_body(a_pub: &[u8], proof_m3: &[u8]) -> Vec<u8> {
    tlv8::encode(&[
        tlv8::one(TAG_PUBLIC_KEY, a_pub.to_vec()),
        tlv8::one(TAG_PROOF, proof_m3.to_vec()),
        tlv8::one(TAG_STATE, vec![0x03]),
    ])
}

/// 解析 transient M4 响应：Proof(0x04)=server proof M2 + State=4。
pub fn parse_m4(body: &[u8]) -> Result<Vec<u8>, String> {
    let items = tlv8::decode(body)?;
    if let Some(err) = tlv8::get(&items, TAG_ERROR) {
        return Err(format!("pair-setup M4 返回错误 code=0x{:02x}", err.first().copied().unwrap_or(0)));
    }
    let state = tlv8::get(&items, TAG_STATE)
        .and_then(|s| s.first())
        .copied()
        .unwrap_or(0);
    if state != 0x04 {
        return Err(format!("M4 state 期望 0x04，实际 0x{state:02x}"));
    }
    let proof = tlv8::get(&items, TAG_PROOF)
        .ok_or("M4 缺 server proof(0x04)")?
        .to_vec();
    Ok(proof)
}

/// 构造一条明文 HTTP POST /pair-setup（HAP 用 application/octet-stream）。
fn http_post(body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "POST /pair-setup HTTP/1.1\r\nHost: airplay\r\nUser-Agent: AirPlay/320.20\r\nX-Apple-HKP: 4\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// 读一条 HTTP 响应（状态行 + 头 + Content-Length body）。
async fn read_http_response(stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut one = [0u8; 1];
    // 读到 \r\n\r\n
    loop {
        timeout(IO_TIMEOUT, stream.read(&mut one))
            .await
            .map_err(|_| "读 pair-setup 响应头超时")?
            .map_err(|e| format!("读响应头失败: {e}"))?;
        buf.push(one[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            return Err("响应头超过 8KiB".into());
        }
    }
    let head = String::from_utf8_lossy(&buf);
    // shairport-sync 5.6.3 对 `/pair-setup` 回的是 **RTSP/1.0** 状态行（同一 TCP 服务
    // 既讲 RTSP 又讲 HTTP），Apple 设备回 HTTP/1.1。两者都接受。
    let is_200 = head.starts_with("HTTP/1.1 200")
        || head.starts_with("HTTP/1.0 200")
        || head.starts_with("RTSP/1.0 200");
    if !is_200 {
        let status = head.lines().next().unwrap_or("");
        return Err(format!("pair-setup 非 200: {status:?}"));
    }
    let content_len = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .ok_or("响应缺 Content-Length")?;
    let head_end = buf.len();
    buf.resize(head_end + content_len, 0);
    timeout(IO_TIMEOUT, stream.read_exact(&mut buf[head_end..]))
        .await
        .map_err(|_| "读 pair-setup 响应体超时")?
        .map_err(|e| format!("读响应体失败: {e}"))?;
    Ok(buf[head_end..].to_vec())
}

/// 完整 transient pair-setup（M1→M4），直接在给定 TCP 流上跑。
///
/// 返回 `Pairing{encryption_key, shk}`；M4 服务端证明校验失败时返回 Err。
pub async fn pair_setup(stream: &mut TcpStream, pin: &[u8]) -> Result<Pairing, String> {
    // 0) `POST /pair-pin-start`：HAP transient 的前置（pyatv hap_transient.py:60 实测顺序）。
    let pin_start = b"POST /pair-pin-start HTTP/1.1\r\nHost: airplay\r\nUser-Agent: AirPlay/320.20\r\nX-Apple-HKP: 4\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n";
    stream
        .write_all(pin_start)
        .await
        .map_err(|e| format!("发 pair-pin-start 失败: {e}"))?;
    // 200 空体响应；失败不致命（部分接收端不实现），继续 M1。
    if let Err(e) = read_http_response(stream).await {
        log::debug!("pair-pin-start 未返回可用响应（继续 M1）: {e}");
    }

    // M1 → M2
    stream
        .write_all(&http_post(&m1_body()))
        .await
        .map_err(|e| format!("发 M1 失败: {e}"))?;
    let m2_body = read_http_response(stream).await?;
    let (salt, b_pub) = parse_m2(&m2_body)?;

    // M3 → M4（本地 SRP）
    let mut rng = StdRng::from_entropy();
    let controller = HapPairSetup::start(&mut rng);
    let a_pub = controller.a_pub();
    let result = controller.process_challenge_with_m2(&salt, &b_pub, pin)?;
    stream
        .write_all(&http_post(&m3_body(&a_pub, &result.proof_m3)))
        .await
        .map_err(|e| format!("发 M3 失败: {e}"))?;
    let m4_body = read_http_response(stream).await?;
    let server_proof = parse_m4(&m4_body)?;
    result.verify_m4(&server_proof)?;

    Ok(Pairing {
        // ⚠️ 控制通道 HKDF 的 IKM 是 HAP `SessionKey` K = SHA-512(S)（64B），
        // 不是 premaster S（384B）—— pyatv auth/hap_srp.py:61-64 `shared_key`
        // 返回的就是 `session.key`。这里曾误传 S，导致控制通道密钥全错。
        encryption_key: result.session_key.to_vec(),
        shk: hap::derive_audio_shk(&result.session_key),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_bigint::BigUint;
    use tokio::net::TcpListener;

    /// 构造一个 HAP transient 接收端 mock：完整回 M2/M4，用真实 SRP 数学。
    async fn mock_accessory(listener: TcpListener, pin: &'static [u8]) {
        let (mut sock, _) = listener.accept().await.unwrap();
        let salt = b"0123456789abcdef0123456789abcdef";
        let b_priv = [0x42u8; 32];

        // 先消费 pair-pin-start 请求（客户端在 M1 之前发），回 200 空体。
        {
            let mut head = Vec::new();
            let mut one = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if sock.read_exact(&mut one).await.is_err() {
                    return;
                }
                head.push(one[0]);
                if head.len() > 8192 {
                    return;
                }
            }
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await;
        }

        // 读 M1
        let mut buf = Vec::new();
        let mut one = [0u8; 1];
        loop {
            sock.read(&mut one).await.unwrap();
            buf.push(one[0]);
            if buf.ends_with(b"\r\n\r\n") { break; }
        }
        let head_len = buf.len();
        let clen = String::from_utf8_lossy(&buf[..head_len])
            .lines().find(|l| l.to_ascii_lowercase().starts_with("content-length"))
            .and_then(|l| l.split_once(':')).unwrap().1.trim().parse::<usize>().unwrap();
        buf.resize(head_len + clen, 0);
        sock.read_exact(&mut buf[head_len..]).await.unwrap();
        let m1 = tlv8::decode(&buf[head_len..]).unwrap();
        assert_eq!(tlv8::get(&m1, TAG_METHOD), Some(&[METHOD_TRANSIENT][..]));
        assert_eq!(tlv8::get(&m1, TAG_STATE), Some(&[0x01][..]));

        // 算 v 与 B（标准 srp6a：B = (k·v + g^b) mod N，与 A 无关）
        let srp = crate::audio::ap2_std::srp6a::Srp6a::hap();
        let b = BigUint::from_bytes_be(&b_priv);
        let identity = srp.identity_hash(hap::HAP_USERNAME, pin);
        let x = srp.x(salt, &identity);
        let v = srp.v(&x);
        let b_pub = srp.b_pub(&b, &v).to_bytes_be();

        // 回 M2
        let m2 = tlv8::encode(&[
            tlv8::one(TAG_SALT, salt.to_vec()),
            tlv8::one(TAG_PUBLIC_KEY, b_pub.clone()),
            tlv8::one(TAG_STATE, vec![0x02]),
        ]);
        sock.write_all(&format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", m2.len()).into_bytes()).await.unwrap();
        sock.write_all(&m2).await.unwrap();

        // 读 M3
        buf.clear();
        loop {
            sock.read(&mut one).await.unwrap();
            buf.push(one[0]);
            if buf.ends_with(b"\r\n\r\n") { break; }
        }
        let head_len = buf.len();
        let clen = String::from_utf8_lossy(&buf[..head_len])
            .lines().find(|l| l.to_ascii_lowercase().starts_with("content-length"))
            .and_then(|l| l.split_once(':')).unwrap().1.trim().parse::<usize>().unwrap();
        buf.resize(head_len + clen, 0);
        sock.read_exact(&mut buf[head_len..]).await.unwrap();
        let m3 = tlv8::decode(&buf[head_len..]).unwrap();
        let a_pub = tlv8::get(&m3, TAG_PUBLIC_KEY).unwrap().to_vec();
        let proof_m3 = tlv8::get(&m3, TAG_PROOF).unwrap().to_vec();

        // 用标准 srp6a 服务端公式验证 M3 并生成 M4（server proof M2）
        let a_pub_big = BigUint::from_bytes_be(&a_pub);
        let u = srp.u(&a_pub_big, &BigUint::from_bytes_be(&b_pub));
        let premaster = srp.server_premaster(&a_pub_big, &v, &b, &u);
        let session_key = srp.session_key(&premaster);
        let m1 = srp.m1(
            hap::HAP_USERNAME,
            salt,
            &a_pub_big,
            &BigUint::from_bytes_be(&b_pub),
            &session_key,
        );
        srp.verify_m1(&m1, &proof_m3).unwrap();
        let m2_proof = srp
            .m2(&a_pub_big, &m1, &session_key)
            .to_vec();

        // 回 M4
        let m4 = tlv8::encode(&[
            tlv8::one(TAG_PROOF, m2_proof),
            tlv8::one(TAG_STATE, vec![0x04]),
        ]);
        sock.write_all(&format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", m4.len()).into_bytes()).await.unwrap();
        sock.write_all(&m4).await.unwrap();
    }

    #[tokio::test]
    async fn transient_pair_setup_m1_to_m4() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(mock_accessory(listener, b"3939"));

        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let pairing = pair_setup(&mut stream, b"3939").await.unwrap();

        assert_eq!(
            pairing.encryption_key.len(),
            64,
            "transient EncryptionKey = HAP SessionKey K = SHA-512(S) (64B)"
        );
        assert_eq!(pairing.shk, hap::derive_audio_shk(&pairing.encryption_key));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn wrong_pin_rejected_by_m4_verification() {
        // 接收端 PIN 用 3939，发送端用 1234 → M4 校验必须失败
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(mock_accessory(listener, b"3939"));

        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let result = pair_setup(&mut stream, b"1234").await;
        assert!(result.is_err(), "错误 PIN 必须在 M4 校验阶段拒绝");
        let _ = server.await;
    }

    #[test]
    fn m1_and_m3_tlv_shapes() {
        let m1 = m1_body();
        let items = tlv8::decode(&m1).unwrap();
        assert_eq!(tlv8::get(&items, TAG_METHOD), Some(&[0x00][..]));
        assert_eq!(tlv8::get(&items, TAG_STATE), Some(&[0x01][..]));
        let m3 = m3_body(&[0xAA; 384], &[0xBB; 64]);
        let items = tlv8::decode(&m3).unwrap();
        assert_eq!(tlv8::get(&items, TAG_PUBLIC_KEY).unwrap().len(), 384);
        assert_eq!(tlv8::get(&items, TAG_PROOF).unwrap().len(), 64);
        assert_eq!(tlv8::get(&items, TAG_STATE), Some(&[0x03][..]));
    }
}
