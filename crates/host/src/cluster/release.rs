//! One release registry per trusted project/service deployment. The functions here decide on one
//! state. `registry.rs` reads it from its rows and says which lock keeps each decision whole.
use devdesk_domain::configuration_hash as hash;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) mod distribution;
mod feedback;
pub(super) mod improvement;
pub(crate) use feedback::import;
pub(super) use feedback::{observe, settle};
pub(super) mod migration;
mod registry;
mod rollout;
pub(super) use registry::{Standing, bind, command, inventory, offered, staged_now};
use rollout::{decision, drain, remove_node, retire, status};

type Result<T> = std::result::Result<T, String>;
/// A node reports this often even if nothing changed. It is the only thing it then writes.
pub(super) const REPORT_MS: u64 = 10_000;
/// Without a report for this long a node counts as gone.
pub(super) const SILENT_MS: u64 = 3 * REPORT_MS;

/// The public keys of a configuration, each with a name of its own.
pub(super) fn keys(
    cfg: &Value,
) -> Result<Vec<devdesk_adapters::domain_packages::signature::TrustedKey>> {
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
    Ok(keys)
}

/// The public keys come from the protected deployment configuration. Never
/// authorize a key supplied with the candidate or its management request.
/// Both Control and Runtime check the same bytes as ServiceBundle::open.
pub(super) fn verify(
    cfg: &Value,
    bundle: &devdesk_adapters::domain_packages::ServiceBundle,
) -> Result<()> {
    if !bundle.trusted(&keys(cfg)?) {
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

/// Which of the releases a node of this protocol can run counts for the ready set.
fn prepared<'a>(s: &Value, protocol: u64, able: impl Iterator<Item = &'a Value>) -> Value {
    let permitted = protocol >= s["minimum_protocol"].as_u64().unwrap_or(1);
    let packages = able
        .filter(|m| {
            permitted
                && m["protocol"]
                    .as_u64()
                    .is_some_and(|target| target == protocol || target == protocol - 1)
        })
        .filter_map(|m| {
            Some((
                m["release_id"].as_str()?.to_owned(),
                m["package_digest"].clone(),
            ))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut node =
        json!({"protocol":protocol,"supports":[protocol.saturating_sub(1).max(1),protocol]});
    if s["storage_protocol"] != 2 {
        node["prepared"] = json!(packages.keys().collect::<Vec<_>>());
    }
    node["packages"] = json!(packages);
    node
}

fn manage(s: &mut Value, c: &Value, now_ms: u64) -> Result<Value> {
    match text(c, "op")? {
        "stage" => stage(s, c),
        "promote" | "rollback" | "reject" => decision(s, c, now_ms),
        "drain" | "resume" => drain(s, c, now_ms),
        "remove_node" => remove_node(s, c, now_ms),
        "retire" => retire(s, c),
        "contract_storage" => rollout::contract_storage(s, c, now_ms),
        "raise_minimum" => rollout::raise_minimum(s, c, now_ms),
        _ => Err("unknown_release_operation".into()),
    }
}

/// The release for a new request. The key is an immutable business key, not a worker ID.
fn choose<'a>(s: &'a Value, routing_key: &str) -> Result<&'a str> {
    if routing_key.is_empty() {
        return Err("missing_release_scope".into());
    }
    let choice = &s["canary"];
    let candidate = choice["release_id"].as_str();
    let bucket =
        u32::from_str_radix(&hash(&(&s["source"], routing_key))[..8], 16).expect("digest") % 100;
    candidate
        .filter(|_| u64::from(bucket) < choice["percent"].as_u64().unwrap_or(0))
        .or(s["active"].as_str())
        .ok_or_else(|| "no_active_release".into())
}

/// The manifest as a request keeps it: with the revision at which it was bound.
fn bound(mut manifest: Value, revision: u64) -> Value {
    manifest["release_revision"] = json!(revision);
    manifest
}

#[cfg(test)]
mod tests;
