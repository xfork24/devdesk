//! Signed assertions: a person's identity vouched for by an identity provider the operator
//! registered, relayed by the site that owns the request. It is the second way to sign
//! H1/H2/H3 besides a Host session, and the decision records which one was used.
//!
//! The assertion is bound to one interaction: request, interaction, revision, document digest
//! and action are all inside the signed message, it expires within minutes, and its nonce is
//! single use. A site that only holds a bearer token cannot mint one.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::signature::ed25519_verify;

/// Longest an assertion may live (`exp - iat`), and how far in the future `iat` may be.
const MAX_LIFETIME_MS: u64 = 5 * 60_000;
const CLOCK_SKEW_MS: u64 = 30_000;
const FIELDS: [&str; 10] = [
    "issuer",
    "subject",
    "request_id",
    "interaction_id",
    "revision",
    "sha256",
    "action",
    "iat",
    "exp",
    "nonce",
];

pub(super) struct Verified {
    pub(super) subject: String,
    pub(super) issuer: String,
}

fn key(scope: &str, issuer: &str) -> String {
    hash(&("idp", scope, issuer))
}

/// `service.idp_register`: trust `issuer`'s Ed25519 key for some signing roles in this scope.
pub(super) fn register(tx: &Tx<'_>, scope: &str, p: &Value) -> Result<Value> {
    let issuer = text(p, "issuer")?;
    require(
        !issuer
            .chars()
            .any(|c| c.is_control() || c == '\n' || c == ':'),
        "issuer 不能含控制字符或冒号",
    )?;
    if p["enabled"] == false {
        tx.put("idp", &key(scope, issuer), &Value::Null)?;
        return Ok(json!({"issuer":issuer,"enabled":false}));
    }
    let public_key = STANDARD
        .decode(text(p, "public_key")?)
        .ok()
        .filter(|k| k.len() == 32)
        .ok_or_else(|| {
            err(
                "invalid_params",
                "public_key 必须是 32 字节 Ed25519 公钥的 base64",
            )
        })?;
    let roles = p["roles"]
        .as_array()
        .filter(|r| !r.is_empty())
        .ok_or_else(invalid)?
        .iter()
        .map(|r| {
            r.as_str()
                .filter(|r| requests::signer(r))
                .map(str::to_owned)
                .ok_or_else(|| err("invalid_params", "roles 只能是签署角色"))
        })
        .collect::<Result<Vec<_>>>()?;
    tx.put(
        "idp",
        &key(scope, issuer),
        &json!({"scope":scope,"issuer":issuer,"public_key":STANDARD.encode(&public_key),
            "roles":roles,"registered_at":now()}),
    )?;
    Ok(json!({"issuer":issuer,"enabled":true,"roles":roles}))
}

/// The exact bytes the issuer signs. One field per line, so nothing can be shifted between
/// fields; control characters are refused when the fields are read.
pub fn signed_message(a: &Value) -> Result<String> {
    let mut lines = vec!["devdesk-assertion-v1".to_owned()];
    for field in FIELDS {
        let value = match &a[field] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err(err("invalid_params", format!("断言缺少 {field}"))),
        };
        require(
            !value.is_empty() && !value.chars().any(char::is_control),
            "断言字段含非法字符",
        )?;
        lines.push(value);
    }
    Ok(lines.join("\n"))
}

/// Verify the assertion in `p` for the open interaction of `r`. Consumes the nonce.
pub(super) fn verify(tx: &Tx<'_>, scope: &str, r: &Value, p: &Value) -> Result<Verified> {
    let denied = || err("permission_denied", "身份断言无效");
    let a = &p["assertion"];
    let signature: [u8; 64] = STANDARD
        .decode(p["signature"].as_str().ok_or_else(denied)?)
        .ok()
        .and_then(|s| s.try_into().ok())
        .ok_or_else(denied)?;
    let issuer = text(a, "issuer")?;
    let trusted = tx
        .get("idp", &key(scope, issuer))?
        .filter(|v| !v.is_null())
        .ok_or_else(denied)?;
    let public_key: [u8; 32] = STANDARD
        .decode(trusted["public_key"].as_str().ok_or_else(denied)?)
        .ok()
        .and_then(|k| k.try_into().ok())
        .ok_or_else(denied)?;
    let message = signed_message(a)?;
    if !ed25519_verify(&public_key, message.as_bytes(), &signature) {
        return Err(denied());
    }
    // Signed correctly; now it must be about exactly this interaction and still be fresh.
    let i = &r["interaction"];
    let (iat, exp) = (
        a["iat"].as_u64().ok_or_else(denied)?,
        a["exp"].as_u64().ok_or_else(denied)?,
    );
    let at = now();
    require(
        exp > at && iat <= at + CLOCK_SKEW_MS && exp > iat && exp - iat <= MAX_LIFETIME_MS,
        "身份断言已过期或有效期过长",
    )?;
    let role = text(i, "role")?;
    require(
        trusted["roles"]
            .as_array()
            .is_some_and(|roles| roles.contains(&json!(role))),
        "该身份提供方未获授权签署此角色",
    )?;
    require(
        a["request_id"] == r["id"]
            && a["interaction_id"] == i["interaction_id"]
            && a["revision"] == i["revision"]
            && a["sha256"] == i["data"]["sha256"]
            && a["action"] == p["action"],
        "身份断言与待签内容不一致",
    )?;
    let nonce = key(scope, &format!("{issuer}\n{}", text(a, "nonce")?));
    if tx.get("nonce", &nonce)?.is_some() {
        return Err(err("permission_denied", "身份断言已被使用"));
    }
    tx.put("nonce", &nonce, &json!({"exp":exp}))?;
    Ok(Verified {
        subject: text(a, "subject")?.to_owned(),
        issuer: issuer.to_owned(),
    })
}
