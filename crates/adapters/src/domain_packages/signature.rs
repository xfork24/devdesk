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

