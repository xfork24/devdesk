//! One release registry per trusted project/service deployment. The caller
//! authorizes admin requests, verifies the ZIP allowlist and serializes changes
//! together with the corresponding request, under the same database lock.
use devdesk_domain::configuration_hash as hash;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) mod distribution;
mod feedback;
pub(super) mod improvement;
pub(crate) use feedback::import;
pub(super) use feedback::{observe, position_page};
pub(super) mod migration;
mod rollout;
use rollout::{decision, drain, ready_node, retire};

type Result<T> = std::result::Result<T, String>;
const HEARTBEAT_TTL_MS: u64 = 20_000;

/// The public keys come from the protected deployment configuration. Never
/// authorize a key supplied with the candidate or its management request.
/// Both Control and Runtime check the same bytes as ServiceBundle::open.
pub(super) fn verify(
    cfg: &Value,
    bundle: &devdesk_adapters::domain_packages::ServiceBundle,
) -> Result<()> {
    use devdesk_adapters::domain_packages::signature::{TrustedKey, decode_public_key};
    let keys: Vec<TrustedKey> =
        serde_json::from_value(cfg["trusted_keys"].clone()).map_err(|_| "invalid_release_trust")?;
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for k in &keys {
        let public = decode_public_key(&k.public_key).map_err(|_| "invalid_release_trust")?;
        if k.key_id.trim().is_empty()
            || k.publisher.trim().is_empty()
            || !names.insert(&k.key_id)
            || !seen.insert(public)
        {
            return Err("invalid_release_trust".into());
        }
    }
    if !bundle.trusted(&keys) {
        return Err("untrusted_release".into());
    }
    Ok(())
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("missing or invalid {key}"))
}

fn digest(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn revision(s: &Value) -> u64 {
    s["revision"].as_u64().unwrap_or(0)
}

fn check_revision(s: &Value, c: &Value) -> Result<()> {
    if c["expected_revision"].as_u64() != Some(revision(s)) {
        return Err("release_revision_changed".into());
    }
    Ok(())
}

fn scope(m: &Value) -> String {
    hash(&(
        "runtime-source/v1",
        &m["environment"],
        &m["organization"],
        &m["project_id"],
        &m["service"],
    ))
}

fn stage(s: &mut Value, c: &Value) -> Result<Value> {
    let mut m = c["manifest"].clone();
    let fields = m.as_object().ok_or("manifest required")?;
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "environment"
                | "organization"
                | "project_id"
                | "service"
                | "version"
                | "protocol"
                | "bindings"
                | "verified"
                | "improvement"
                | "package_digest"
        )
    }) || !digest(&m["package_digest"])
        || m["version"].as_u64().unwrap_or(0) == 0
    {
        return Err("invalid_release_manifest".into());
    }
    for key in ["project_id", "service", "environment", "organization"] {
        if matches!(key, "project_id" | "service") || fields.contains_key(key) {
            text(&m, key)?;
        }
    }
    if let Some(b) = m.get("bindings") {
        let b = b.as_object().ok_or("invalid_bindings")?;
        if b.len() > 128
            || b.iter()
                .any(|(k, v)| k.is_empty() || k.len() > 128 || !digest(v))
        {
            return Err("invalid_bindings".into());
        }
    }
    if m.get("protocol").is_none() {
        m["protocol"] = json!(1);
    }
    if m["protocol"].as_u64().unwrap_or(0) == 0 {
        return Err("invalid_protocol".into());
    }
    let source = scope(&m);
    if !s["source"].is_null() && s["source"] != source {
        return Err("release_scope_mismatch".into());
    }
    let id = hash(&m);
    if s["rejected"].get(&id).is_some() {
        return Err("release_rejected".into());
    }
    improvement::track(s, &m, &id)?;
    m["release_id"] = json!(id);
    s["source"] = json!(source);
    s["manifests"][&id] = m;
    Ok(json!({"release_id":id,"revision":revision(s)}))
}

pub(super) fn staged(s: &Value) -> Vec<Value> {
    s["manifests"]
        .as_object()
        .into_iter()
        .flat_map(|all| all.values().cloned())
        .collect()
}

/// Only called by the runtime process, after opening and verifying the actual
/// bundle. An administrative action cannot populate the ready set.
pub(super) fn report(
    s: &mut Value,
    node: &str,
    protocol: u64,
    ready: &[String],
    now_ms: u64,
) -> Result<()> {
    if node.is_empty() || node.len() > 256 || protocol == 0 {
        return Err("invalid_node".into());
    }
    let permitted = protocol >= s["minimum_protocol"].as_u64().unwrap_or(1);
    let prepared = ready
        .iter()
        .filter(|id| {
            permitted
                && s["manifests"][*id]["protocol"]
                    .as_u64()
                    .is_some_and(|target| target == protocol || target == protocol - 1)
        })
        .collect::<BTreeSet<_>>();
    let packages = prepared
        .iter()
        .map(|id| {
            (
                (*id).to_owned(),
                s["manifests"][*id]["package_digest"].clone(),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    s["nodes"][node] = json!({"protocol":protocol,"supports":[protocol.saturating_sub(1).max(1),protocol],"prepared":prepared,"packages":packages,"at_ms":now_ms});
    if s["storage_protocol"] == 2 {
        s["nodes"][node].as_object_mut().unwrap().remove("prepared");
    }
    Ok(())
}

pub(super) fn manage(s: &mut Value, c: &Value, now_ms: u64) -> Result<Value> {
    match text(c, "op")? {
        "evidence" => feedback::page(s, c),
        "stage" => stage(s, c),
        "promote" | "rollback" | "reject" => decision(s, c, now_ms),
        "drain" | "resume" => drain(s, c, now_ms),
        "retire" => retire(s, c),
        "contract_storage" => rollout::contract_storage(s, c, now_ms),
        "raise_minimum" => rollout::raise_minimum(s, c, now_ms),
        "status" => Ok(rollout::status(s, now_ms)),
        _ => Err("unknown_release_operation".into()),
    }
}

/// A caller checks original submission ownership and fingerprint before replay.
/// Use an immutable business key, not a worker ID, as the cohort seed.
pub(super) fn freeze(s: &mut Value, request_id: &str, routing_key: &str) -> Result<Value> {
    if let Some(saved) = snapshot(s, request_id) {
        return Ok(saved);
    }
    if routing_key.is_empty() || request_id.is_empty() {
        return Err("missing_release_scope".into());
    }
    let choice = &s["canary"];
    let candidate = choice["release_id"].as_str();
    let bucket =
        u32::from_str_radix(&hash(&(&s["source"], routing_key))[..8], 16).expect("digest") % 100;
    let selected = candidate
        .filter(|_| u64::from(bucket) < choice["percent"].as_u64().unwrap_or(0))
        .or(s["active"].as_str())
        .ok_or("no_active_release")?;
    let mut manifest = s["manifests"]
        .get(selected)
        .cloned()
        .ok_or("missing_release")?;
    manifest["release_revision"] = json!(revision(s));
    s["pins"][request_id] = json!({"release_id":selected,"revision":revision(s)});
    Ok(manifest)
}

pub(super) fn snapshot(s: &Value, request_id: &str) -> Option<Value> {
    let pinned = &s["pins"][request_id];
    let mut m = s["manifests"].get(pinned["release_id"].as_str()?)?.clone();
    m["release_revision"] = pinned["revision"].clone();
    Some(m)
}

pub(super) fn eligible(s: &Value, node: &str, request_id: &str, now_ms: u64) -> bool {
    s["pins"][request_id]["release_id"]
        .as_str()
        .is_some_and(|id| ready_node(s, node, id, now_ms))
}

/// Invoked only when outstanding work including child settlements and
/// compensation has been reconciled. The request archive retains its manifest.
pub(super) fn finish(s: &mut Value, request_id: &str) -> Result<()> {
    if request_id.is_empty() {
        return Err("missing_request".into());
    }
    if let Some(pins) = s["pins"].as_object_mut() {
        pins.remove(request_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
