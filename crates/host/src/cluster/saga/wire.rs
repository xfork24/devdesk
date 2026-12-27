//! Only this port sees the egress secret. The write transaction never
//! crosses this boundary. One request per consumed permit, no redirects.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::signature::{decode_public_key, ed25519_verify};
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub(super) fn verify(route: &Value, envelope: &Value) -> Outcome<Value> {
    let raw = |name: &str| {
        STANDARD
            .decode(envelope[name].as_str().unwrap_or(""))
            .map_err(|_| "invalid_envelope")
    };
    let key = decode_public_key(text(route, "public_key")?).map_err(|_| "invalid_signer")?;
    let sig: [u8; 64] = raw("signature")?
        .try_into()
        .map_err(|_| "invalid_signature")?;
    let bytes = raw("proof")?;
    checked(
        bytes.len() <= 131072 && ed25519_verify(&key, &bytes, &sig),
        "invalid_signature",
    )?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_envelope")?;
    checked(
        value["version"] == 2 && value["target"] == route["target"],
        "wrong_target",
    )?;
    Ok(value)
}
pub(super) fn validate(
    cfg: &Value,
    rule: &binding::TransactionDeclaration,
    now: u64,
) -> Outcome<Value> {
    let route = &cfg["saga_targets"][&rule.target];
    let cert = verify(route, route)?;
    let caps = &cert["capabilities"];
    let url = url::Url::parse(text(route, "url")?).map_err(|_| "invalid_target")?;
    let test = cfg["saga_fixture"] == true
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1");
    checked(
        (test || url.scheme() == "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "invalid_target",
    )?;
    checked(
        cert["target"] == rule.target
            && [
                "binding",
                "url",
                "merchant",
                "scope",
                "recipient",
                "account",
            ]
            .iter()
            .all(|k| text(route, k).is_ok() && route[*k] == cert[*k])
            && cert["generation"] == route["generation"]
            && cert["generation"].as_u64().unwrap_or(0) > 0
            && cert["valid_until"].as_u64().is_some_and(|d| d > now),
        "unproven_target",
    )?;
    let saga = rule.saga.as_ref().ok_or("missing_saga")?;
    checked(
        ["strong_lookup", "close_attempt", "idempotent"]
            .iter()
            .all(|k| caps[*k] == true)
            && caps["conflict"] == "reject"
            && (rule.mode == binding::EffectMode::Irreversible
                || (caps["compensate"] == true && caps["reversible_ms"].as_u64().unwrap_or(0) > 0))
            && (rule.batch != binding::Batch::Atomic || caps["atomic"] == true)
            && (!rule.result_required || caps["result_lookup"] == true)
            && (saga.undo_parts.is_empty() || caps["partial"] == true)
            && (saga.hold.is_none() && saga.action != "reserve" || caps["reservation"] == true)
            && caps["retention_ms"].as_u64().unwrap_or(0) > 0,
        "uncertified_capability",
    )?;
    Ok(cert)
}
pub(super) fn exchange(c: &Cluster, request: &Value) -> Outcome<Value> {
    let name = text(request, "target")?;
    let route = &c.cfg["saga_targets"][name];
    let token = c.cfg["adapter_keys"][name]
        .as_str()
        .filter(|t| t.len() >= 32 && t.len() <= 512 && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("missing_adapter_key")?;
    let mut headers = tempfile::NamedTempFile::new().map_err(|_| "header_io")?;
    writeln!(headers, "Authorization: Bearer {token}").map_err(|_| "header_io")?;
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--fail",
            "--retry",
            "0",
            "--max-redirs",
            "0",
            "--noproxy",
            "*",
            "--connect-timeout",
            "2",
            "--max-time",
            "5",
            "--max-filesize",
            "200000",
            "--header",
            "Content-Type: application/json",
            "--header",
            &format!("@{}", headers.path().display()),
            "--data-binary",
            "@-",
            "--url",
            text(route, "url")?,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "target_io")?;
    let sent = child
        .stdin
        .take()
        .ok_or("target_io")?
        .write_all(request.to_string().as_bytes());
    let reply = child.wait_with_output().map_err(|_| "target_io")?;
    checked(sent.is_ok() && reply.status.success(), "target_io")?;
    serde_json::from_slice(&reply.stdout).map_err(|_| "invalid_envelope".into())
}
