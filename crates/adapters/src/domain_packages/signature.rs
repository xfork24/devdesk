//! Offline RFC 8032 Ed25519 signature verification for domain packages.
//!
//! Signatures cover a canonical sorted manifest digest of every ZIP entry except
//! `domain.sig.json`, making verification immune to ZIP timestamp/compression metadata
//! while detecting any single-byte file tamper, addition, or removal.
use super::*;
use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};

pub const SIGNATURE_FILE: &str = "domain.sig.json";
pub const SIGNING_DOMAIN: &[u8] = b"devdesk-domain-package-v3\n";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSignature {
    pub algorithm: String,
    pub key_id: String,
    pub publisher: String,
    pub public_key: String,
    pub payload_digest: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedKey {
    pub key_id: String,
    pub publisher: String,
    pub public_key: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignatureReport {
    /// `"trusted"` | `"self_signed"` | `"unsigned"`
    pub status: String,
    pub payload_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
}

/// Canonical SHA-256 digest of all non-signature entries sorted by path.
pub fn canonical_payload_digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    for (path, bytes) in files {
        if path == SIGNATURE_FILE {
            continue;
        }
        let file_hash = hex::encode(Sha256::digest(bytes));
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(bytes.len().to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(file_hash.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// Validates a base64-encoded 32-byte Ed25519 public key and returns its decoded bytes.
pub fn decode_public_key(public_key_b64: &str) -> Result<[u8; 32]> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(public_key_b64.trim())
        .map_err(|_| err("invalid_params", "Ed25519 公钥必须是合法 Base64"))?;
    require(raw.len() == 32, "Ed25519 公钥长度必须为 32 字节")?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    let key = VerifyingKey::from_bytes(&out)
        .map_err(|_| err("invalid_params", "Ed25519 公钥不是合法曲线点"))?;
    require(!key.is_weak(), "Ed25519 公钥不能是低阶曲线点")?;
    Ok(out)
}

/// The public key, base64 encoded, of an Ed25519 private key in PKCS#8 PEM.
pub fn public_key_of(private_pem: &str) -> Result<String> {
    // PKCS#8: the algorithm identifier, then the 32-byte seed in two octet strings.
    const SEED: [u8; 9] = [0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
    let invalid = || err("invalid_params", "不是 PKCS#8 PEM 格式的 Ed25519 私钥");
    let body = private_pem
        .trim()
        .strip_prefix("-----BEGIN PRIVATE KEY-----")
        .and_then(|rest| rest.strip_suffix("-----END PRIVATE KEY-----"))
        .ok_or_else(invalid)?;
    let compact: String = body.split_whitespace().collect();
    let engine = &base64::engine::general_purpose::STANDARD;
    let der = engine.decode(compact).map_err(|_| invalid())?;
    let at = der
        .windows(SEED.len())
        .position(|window| window == SEED)
        .ok_or_else(invalid)?
        + SEED.len();
    let seed: [u8; 32] = der
        .get(at..at + 32)
        .and_then(|seed| seed.try_into().ok())
        .ok_or_else(invalid)?;
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    Ok(engine.encode(key.verifying_key().to_bytes()))
}

/// Verifies `domain.sig.json` if present against `files` and `trusted_keys`.
/// Any malformed or cryptographically invalid signature is unconditionally rejected.
pub fn verify_package_signature(
    files: &BTreeMap<String, Vec<u8>>,
    trusted_keys: &[TrustedKey],
) -> Result<SignatureReport> {
    let computed_digest = canonical_payload_digest(files);
    let Some(sig_bytes) = files.get(SIGNATURE_FILE) else {
        return Ok(SignatureReport {
            status: "unsigned".into(),
            payload_digest: computed_digest,
            key_id: None,
            publisher: None,
            public_key: None,
            signed_at: None,
        });
    };
    let sig: PackageSignature = serde_json::from_slice(sig_bytes).map_err(|e| {
        err(
            "domain_signature_invalid",
            format!("领域包签名文件格式无效：{e}"),
        )
    })?;
    if sig.algorithm != "ed25519" {
        return Err(err(
            "domain_signature_invalid",
            format!("不支持的领域包签名算法：{}", sig.algorithm),
        ));
    }
    if sig.payload_digest != computed_digest {
        return Err(err(
            "domain_signature_invalid",
            "领域包内容摘要与签名声明不符（包内容可能被篡改）",
        ));
    }
    let pk_raw = base64::engine::general_purpose::STANDARD
        .decode(sig.public_key.trim())
        .map_err(|_| err("domain_signature_invalid", "签名公钥 Base64 无效"))?;
    let sig_raw = base64::engine::general_purpose::STANDARD
        .decode(sig.signature.trim())
        .map_err(|_| err("domain_signature_invalid", "签名字节 Base64 无效"))?;
    if pk_raw.len() != 32 || sig_raw.len() != 64 {
        return Err(err(
            "domain_signature_invalid",
            "Ed25519 公钥或签名长度无效",
        ));
    }
    let mut pk = [0u8; 32];
    pk.copy_from_slice(&pk_raw);
    let mut signature = [0u8; 64];
    signature.copy_from_slice(&sig_raw);

    let mut message = Vec::with_capacity(SIGNING_DOMAIN.len() + computed_digest.len());
    message.extend_from_slice(SIGNING_DOMAIN);
    message.extend_from_slice(computed_digest.as_bytes());
    if !ed25519_verify(&pk, &message, &signature) {
        return Err(err(
            "domain_signature_invalid",
            "Ed25519 签名校验失败，拒绝加载该领域包",
        ));
    }
    let trusted_match = trusted_keys
        .iter()
        .find(|k| k.public_key.trim() == sig.public_key.trim());
    let (status, publisher, key_id) = match trusted_match {
        Some(trusted) => (
            "trusted".to_owned(),
            trusted.publisher.clone(),
            trusted.key_id.clone(),
        ),
        None => (
            "self_signed".to_owned(),
            sig.publisher.clone(),
            sig.key_id.clone(),
        ),
    };
    Ok(SignatureReport {
        status,
        payload_digest: computed_digest,
        key_id: Some(key_id),
        publisher: Some(publisher),
        public_key: Some(sig.public_key),
        signed_at: sig.signed_at,
    })
}

/// Pure-Rust RFC 8032 Ed25519 verification: verifies `sig` over `message` under `public_key`.
pub fn ed25519_verify(public_key: &[u8; 32], message: &[u8], sig: &[u8; 64]) -> bool {
    VerifyingKey::from_bytes(public_key).is_ok_and(|key| {
        key.verify_strict(message, &Signature::from_bytes(sig))
            .is_ok()
    })
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        let mut out = String::with_capacity(bytes.as_ref().len() * 2);
        for b in bytes.as_ref() {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex<const N: usize>(s: &str) -> [u8; N] {
        assert_eq!(s.len(), N * 2);
        let mut out = [0u8; N];
        for i in 0..N {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc8032_official_test_vectors_1_2_3_pass_and_reject_tamper() {
        // RFC 8032 Section 7.1 TEST 1 (empty message)
        let pk1 =
            decode_hex::<32>("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig1 = decode_hex::<64>(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );
        assert!(ed25519_verify(&pk1, b"", &sig1));
        assert!(!ed25519_verify(&pk1, b"x", &sig1));
        let mut bad_sig1 = sig1;
        bad_sig1[0] ^= 0x01;
        assert!(!ed25519_verify(&pk1, b"", &bad_sig1));

        // RFC 8032 Section 7.1 TEST 2 (1-byte message 0x72)
        let pk2 =
            decode_hex::<32>("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let sig2 = decode_hex::<64>(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        );
        assert!(ed25519_verify(&pk2, &[0x72], &sig2));
        assert!(!ed25519_verify(&pk2, &[0x73], &sig2));

        // RFC 8032 Section 7.1 TEST 3 (2-byte message 0xaf82)
        let pk3 =
            decode_hex::<32>("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025");
        let sig3 = decode_hex::<64>(
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
             18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        );
        assert!(ed25519_verify(&pk3, &[0xaf, 0x82], &sig3));
        assert!(!ed25519_verify(&pk3, &[0xaf, 0x83], &sig3));
    }

    #[test]
    fn low_order_keys_are_rejected() {
        let identity = std::array::from_fn(|index| if index == 0 { 1 } else { 0 });
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(&identity);
        assert!(!ed25519_verify(&identity, b"invalid", &signature));
        assert!(
            decode_public_key(&base64::engine::general_purpose::STANDARD.encode(identity)).is_err()
        );
    }
}
