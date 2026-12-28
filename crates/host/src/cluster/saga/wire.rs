//! Only this port sees the egress secret. The write transaction never
//! crosses this boundary. One request per consumed permit, no redirects.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::signature::{decode_public_key, ed25519_verify};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn signer(encoded: &Value) -> Outcome<[u8; 32]> {
    decode_public_key(encoded.as_str().unwrap_or("")).map_err(|_| "invalid_signer".into())
}

/// The statement of `envelope`, if one of `keys` signed it for the target of `route`.
fn verify(route: &Value, keys: &[[u8; 32]], envelope: &Value) -> Outcome<Value> {
    let raw = |name: &str| {
        STANDARD
            .decode(envelope[name].as_str().unwrap_or(""))
            .map_err(|_| "invalid_envelope")
    };
    let sig: [u8; 64] = raw("signature")?
        .try_into()
        .map_err(|_| "invalid_signature")?;
    let bytes = raw("proof")?;
    checked(
        bytes.len() <= 131072 && keys.iter().any(|key| ed25519_verify(key, &bytes, &sig)),
        "invalid_signature",
    )?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_envelope")?;
    checked(
        value["version"] == 2 && value["target"] == route["target"],
        "wrong_target",
    )?;
    Ok(value)
}

/// Every signing key the target has had. Each one is named by a statement of the key before
/// it, so the first key is what identifies the target. `revoked` marks a key whose receipts
/// are no longer believed.
fn lineage(route: &Value) -> Outcome<Vec<([u8; 32], bool)>> {
    let mut keys = Vec::new();
    let mut expected: Option<Value> = None;
    for link in route["lineage"].as_array().into_iter().flatten() {
        checked(
            expected
                .as_ref()
                .is_none_or(|key| *key == link["public_key"]),
            "invalid_lineage",
        )?;
        let key = signer(&link["public_key"])?;
        let handover = verify(route, &[key], link).map_err(|_| "invalid_lineage")?;
        expected = Some(handover["next"].clone());
        keys.push((key, link["revoked"] != true));
    }
    checked(
        expected.is_none_or(|key| key == route["public_key"]),
        "invalid_lineage",
    )?;
    keys.push((signer(&route["public_key"])?, true));
    Ok(keys)
}

/// What stays the same for the life of a target: whom it settles for, and the first key of its
/// lineage. Its address, abilities and the validity of its certificate may change.
pub(in crate::cluster) fn identity(route: &Value) -> Outcome<Value> {
    let root = lineage(route)?[0].0;
    let mut fields = [
        "target",
        "scope",
        "merchant",
        "account",
        "recipient",
        "binding",
        "generation",
    ]
    .map(|name| route[name].clone())
    .to_vec();
    fields.push(json!(STANDARD.encode(root)));
    Ok(json!(fields))
}

pub(super) fn receipt(route: &Value, envelope: &Value) -> Outcome<Value> {
    let trusted: Vec<_> = lineage(route)?
        .into_iter()
        .filter_map(|(key, trusted)| trusted.then_some(key))
        .collect();
    verify(route, &trusted, envelope)
}

/// The statement of the target about itself, signed by its current key.
pub(super) fn certificate(route: &Value) -> Outcome<Value> {
    let cert = verify(route, &[signer(&route["public_key"])?], route)?;
    checked(
        [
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
            && cert["generation"].as_u64().unwrap_or(0) > 0,
        "unproven_target",
    )?;
    Ok(cert)
}

/// The certified address. Only a test on this machine may use plain HTTP.
fn endpoint(cfg: &Value, route: &Value) -> Outcome<String> {
    let cert = certificate(route)?;
    let address = text(&cert, "url")?;
    let url = url::Url::parse(address).map_err(|_| "invalid_target")?;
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
    Ok(address.to_owned())
}

/// When to ask about an operation whose answer did not arrive. The target knows how long it
/// takes; one that declares nothing is asked by the default below.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Probes {
    pub(super) after_ms: u64,
    pub(super) pauses_ms: Vec<u64>,
    pub(super) idle_ms: u64,
}

pub(super) fn probes(cert: &Value) -> Outcome<Probes> {
    let declared = &cert["capabilities"]["probe"];
    if declared.is_null() {
        return Ok(Probes {
            after_ms: 5_500,
            pauses_ms: vec![500, 1_000, 2_000, 5_000, 10_000, 30_000],
            idle_ms: 60_000,
        });
    }
    let schedule: Probes =
        serde_json::from_value(declared.clone()).map_err(|_| "invalid_probe_schedule")?;
    checked(
        schedule.after_ms > 0
            && schedule.idle_ms > 0
            && !schedule.pauses_ms.is_empty()
            && !schedule.pauses_ms.contains(&0),
        "invalid_probe_schedule",
    )?;
    Ok(schedule)
}

/// How long to wait for one answer: as long as the target says it takes, at least five seconds.
pub(super) fn patience(cert: &Value) -> Outcome<Duration> {
    Ok(Duration::from_millis(probes(cert)?.after_ms.max(5_000)))
}

/// Whether something may be sent to this target now, whatever it is.
pub(in crate::cluster) fn usable(cfg: &Value, route: &Value, now: u64) -> Outcome<()> {
    identity(route)?;
    endpoint(cfg, route)?;
    let cert = certificate(route)?;
    probes(&cert)?;
    lane::traffic(&cert)?;
    let lasts = cert["valid_until"].as_u64().is_some_and(|end| end > now);
    checked(lasts, "unproven_target: the certificate has run out")
}

pub(super) fn validate(
    cfg: &Value,
    rule: &binding::TransactionDeclaration,
    now: u64,
) -> Outcome<Value> {
    let route = &cfg["saga_targets"][&rule.target];
    endpoint(cfg, route)?;
    let cert = certificate(route)?;
    let caps = &cert["capabilities"];
    probes(&cert)?;
    lane::traffic(&cert)?;
    checked(
        cert["target"] == rule.target && cert["valid_until"].as_u64().is_some_and(|d| d > now),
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
            && (saga.action != "refund" || (caps["compensate"] == true && caps["partial"] == true))
            && (saga.hold.is_none() && saga.action != "reserve" || caps["reservation"] == true)
            && caps["retention_ms"].as_u64().unwrap_or(0) > 0,
        "uncertified_capability",
    )?;
    Ok(cert)
}
pub(super) fn exchange(c: &Cluster, request: &Value) -> Outcome<Value> {
    let name = text(request, "target")?;
    let route = &c.cfg["saga_targets"][name];
    let address = endpoint(&c.cfg, route)?;
    let patience = patience(&certificate(route)?)?.as_secs_f64().to_string();
    let token = c.cfg["adapter_keys"][name]
        .as_str()
        .filter(|t| t.len() >= 32 && t.len() <= 512 && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("missing_adapter_key")?;
    let mut headers = tempfile::NamedTempFile::new().map_err(|_| "header_io")?;
    writeln!(headers, "Authorization: Bearer {token}").map_err(|_| "header_io")?;
    let mut command = Command::new("curl");
    // Targets inside a company often have a certificate of its own authority.
    if let Some(authority) = c.cfg["adapter_ca"].as_str() {
        command.args(["--cacert", authority]);
    }
    let mut child = command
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
            &patience,
            "--max-filesize",
            "200000",
            "--header",
            "Content-Type: application/json",
            "--header",
            &format!("@{}", headers.path().display()),
            "--data-binary",
            "@-",
            "--url",
            &address,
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

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn key(seed: u8) -> (SigningKey, String) {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let public = STANDARD.encode(key.verifying_key().to_bytes());
        (key, public)
    }
    fn signed(key: &SigningKey, statement: &Value) -> Value {
        let bytes = statement.to_string();
        json!({"proof":STANDARD.encode(&bytes),"signature":STANDARD.encode(key.sign(bytes.as_bytes()).to_bytes())})
    }
    fn route(public: &str) -> Value {
        json!({"target":"bank","scope":"orders","merchant":"acme","account":"main","recipient":"till",
            "binding":"device","generation":1,"public_key":public})
    }
    fn handover(from: u8, to: u8) -> Value {
        let (old, public) = key(from);
        let mut link = signed(&old, &json!({"version":2,"target":"bank","next":key(to).1}));
        link["public_key"] = json!(public);
        link
    }

    #[test]
    fn a_renewed_target_is_the_same_target_only_through_its_own_keys() {
        let first = route(&key(1).1);
        let mut renewed = route(&key(3).1);
        renewed["url"] = json!("https://bank.example/v3");
        renewed["lineage"] = json!([handover(1, 2), handover(2, 3)]);
        assert_eq!(identity(&renewed).unwrap(), identity(&first).unwrap());
        // Another key without a handover, or another account, is another target.
        assert_ne!(
            identity(&route(&key(3).1)).unwrap(),
            identity(&first).unwrap()
        );
        let mut moved = renewed.clone();
        moved["account"] = json!("other");
        assert_ne!(identity(&moved).unwrap(), identity(&first).unwrap());
        // A gap, or a handover signed by somebody else, proves nothing.
        for broken in [
            json!([handover(1, 2)]),
            json!([handover(1, 2), handover(4, 3)]),
        ] {
            let mut forged = renewed.clone();
            forged["lineage"] = broken;
            assert_eq!(identity(&forged).unwrap_err(), "invalid_lineage");
        }
        let mut forged = renewed.clone();
        forged["lineage"][0]["signature"] = handover(9, 2)["signature"].clone();
        assert_eq!(identity(&forged).unwrap_err(), "invalid_lineage");
    }

    #[test]
    fn a_receipt_of_an_earlier_key_counts_unless_that_key_was_withdrawn() {
        let late = signed(&key(1).0, &json!({"version":2,"target":"bank","key":"one"}));
        let mut renewed = route(&key(2).1);
        assert_eq!(receipt(&renewed, &late).unwrap_err(), "invalid_signature");
        renewed["lineage"] = json!([handover(1, 2)]);
        assert_eq!(receipt(&renewed, &late).unwrap()["key"], "one");
        renewed["lineage"][0]["revoked"] = json!(true);
        assert_eq!(receipt(&renewed, &late).unwrap_err(), "invalid_signature");
    }
}
