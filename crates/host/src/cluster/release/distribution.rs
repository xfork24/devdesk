//! Content-addressed hot distribution for an existing service contract.
//! Publishing bytes grants no traffic. Staging, readiness and a separate
//! approval still have to succeed before any new request can select them.
use super::{digest, text};
use crate::cluster::{Cluster, checked};
use crate::cluster::{admission, offer};
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::{domain_packages::ServiceBundle, service_cluster::Outcome};
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_ARCHIVE: usize = 16 * 1024 * 1024;

/// `new`: nobody runs these bytes yet, so everything they need has to be there.
fn validate(c: &Cluster, id: &str, bytes: &[u8], new: bool) -> Outcome<Arc<ServiceBundle>> {
    checked(
        !bytes.is_empty() && bytes.len() <= MAX_ARCHIVE,
        "invalid_package_size",
    )?;
    checked(
        devdesk_domain::MaterialRef::digest(bytes) == id,
        "package_digest_mismatch",
    )?;
    let baseline = c
        .bundles
        .get(text(&c.cfg, "digest")?)
        .ok_or("unknown_package")?;
    let version = c.cfg["version"].as_u64().ok_or("missing_version")?;
    if new {
        offer::complete(&c.rules(), bytes)?;
    }
    let bundle =
        ServiceBundle::open(bytes, id, text(&c.cfg, "service")?, version).map_err(|e| e.code)?;
    admission::validate(&c.rules(), &bundle, admission::clock())?;
    checked(
        baseline.contract() == bundle.contract(),
        "incompatible_contract",
    )?;
    Ok(Arc::new(bundle))
}

fn cache(c: &Cluster, id: &str, bundle: Arc<ServiceBundle>) -> Outcome<()> {
    // Never hold a cache lock during network access or signature verification.
    c.dynamic
        .write()
        .map_err(|_| "release_cache")?
        .entry(id.to_owned())
        .or_insert(bundle);
    Ok(())
}

/// The caller authenticates the admin. Store only a digest and deployment
/// receipt, never the submitted ZIP in the control-plane database or logs.
pub(in crate::cluster) fn publish(c: &Cluster, actor: &Value, cmd: &Value) -> Outcome<Value> {
    checked(digest(&cmd["package_digest"]), "invalid_digest")?;
    let id = text(cmd, "package_digest")?;
    let encoded = cmd["content_base64"].as_str().ok_or("missing_package")?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "invalid_package_encoding")?;
    let bundle = validate(c, id, &bytes, true)?;
    let stage = c.stage(&bytes)?;
    checked(stage.digest == id, "package_digest_mismatch")?;
    let receipt = c.authorized(actor,|t| {
        let saved = t.get("release_package", id)?;
        if !saved.is_null() {
            return Ok(saved);
        }
        let rules=c.rules();
        let signed=rules["managed_release"]==true || rules["trusted_keys"].is_array();
        let receipt = json!({"package_digest":id,"package":bundle.package_identity(),
            "source":"distribution","signature":if signed{"trusted"}else{"not_required"},
            "compatibility":{"baseline":c.cfg["digest"],"contract_digest":crate::cluster::hash(&bundle.contract())},
            "bytes":bytes.len(),"principal":actor["principal"],"at_ms":t.now,
            "project_id":c.cfg["project_id"],"service":c.cfg["service"],"version":c.cfg["version"]});
        stage.pin(t)?;
        t.put("release_package",id,&receipt,None)?;
        Ok(receipt)
    })?;
    cache(c, id, bundle)?;
    Ok(receipt)
}

/// Run outside the scheduler transaction. A blob in the attachment bucket
/// cannot become executable just because its hash is known. Each node checks
/// both the deployment's distribution receipt and the original trust policy.
pub(in crate::cluster) fn ensure(c: &Cluster, id: &str) -> Outcome<()> {
    if let Some(bundle) = c.bundle(id) {
        admission::validate(&c.rules(), &bundle, admission::clock())?;
        return Ok(());
    }
    checked(digest(&json!(id)), "invalid_digest")?;
    let receipt = c.db.read(|t| t.get("release_package", id))?;
    checked(
        receipt["package_digest"] == id
            && ["project_id", "service", "version"]
                .iter()
                .all(|key| receipt[*key] == c.cfg[*key]),
        "package_not_distributed",
    )?;
    let bytes = c.read_object(id)?;
    checked(
        receipt["bytes"].as_u64() == Some(bytes.len() as u64),
        "invalid_package_size",
    )?;
    cache(c, id, validate(c, id, &bytes, false)?)
}

/// Derive these bindings from the actual verified ZIP and the protected
/// deployment. Candidate-supplied workflow metadata never proves compatibility.
fn compatibility(c: &Cluster, m: &Value) -> Outcome<Value> {
    use super::hash;
    let bundle = c
        .bundle(text(m, "package_digest")?)
        .ok_or("missing_package")?;
    admission::validate(&c.rules(), &bundle, admission::clock())?;
    let contract = bundle.contract();
    crate::cluster::binding::preflight(contract, &c.cfg)?;
    let route = &c.cfg["release_routing"];
    if !route.is_null() || contract["transactions"].is_object() {
        checked(
            route
                .as_str()
                .is_some_and(|s| s.starts_with('/') && s.len() > 1 && s.len() <= 256),
            "business_routing_required",
        )?;
    }
    // Never store endpoints, tokens or raw deployment policies in a release.
    Ok(json!({
        "contract":hash(contract),
        "effects":hash(&(&contract["transactions"],&c.cfg["transaction_targets"])),
        "routing":hash(route),
        "dependencies":hash(&(&contract["materials"],&contract["capabilities"],&contract["dependencies"])),
        "trust":c.trust
    }))
}

pub(in crate::cluster) fn compatible(c: &Cluster, m: &Value) -> bool {
    compatibility(c, m).is_ok_and(|proof| m.get("verified").is_none_or(|v| *v == proof))
}

pub(in crate::cluster) fn routing(c: &Cluster, p: &Value, fallback: &str) -> Outcome<String> {
    match c.cfg.get("release_routing") {
        None => Ok(fallback.to_owned()),
        Some(v) => {
            let pointer = v.as_str().ok_or("business_routing_required")?;
            let key = p["input"]
                .pointer(pointer)
                .filter(|k| {
                    k.is_u64()
                        || k.as_str()
                            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512)
                })
                .ok_or("business_routing_required")?;
            Ok(super::hash(&(
                "business-cohort/v1",
                &c.cfg["tenant"],
                &c.cfg["project_id"],
                &c.cfg["service"],
                key,
            )))
        }
    }
}

/// Whether this administrator is one of those who decide on this operation.
pub(in crate::cluster) fn entitled(c: &Cluster, principal: &Value, op: &str) -> Outcome<()> {
    let rules = c.rules();
    let allowed = rules
        .get("release_approvers")
        .is_none_or(|roles| roles[op].as_array().is_some_and(|v| v.contains(principal)));
    checked(allowed, "approval_scope_denied")
}

/// Caller authenticates the administrator, then rechecks its live authorization
/// under the same database lock as manage(). No command may spoof the signer.
pub(in crate::cluster) fn prepare(c: &Cluster, actor: &Value, command: &Value) -> Outcome<Value> {
    let mut cmd = command.clone();
    let op = text(command, "op")?;
    if op == "stage" {
        let m = &mut cmd["manifest"];
        checked(m.get("verified").is_none(), "invalid_release_manifest")?;
        m["verified"] = compatibility(c, m)?;
    }
    if matches!(
        op,
        "promote" | "rollback" | "reject" | "raise_minimum" | "migrate" | "contract_storage"
    ) {
        let principal = text(actor, "principal")?;
        entitled(c, &actor["principal"], op)?;
        if op == "raise_minimum" {
            // A deployment may restrict the floor change to a tested list
            // of actual executable digests. Never trust a client override.
            cmd["allowed_builds"] = Value::Null;
            if let Some(builds) = c.cfg.get("release_builds") {
                let list = &builds[command["protocol"].to_string()];
                checked(
                    list.as_array()
                        .is_some_and(|all| !all.is_empty() && all.iter().all(digest)),
                    "missing_build_allowlist",
                )?;
                cmd["allowed_builds"] = list.clone();
            }
        }
        cmd["approved_by"] = json!(principal);
        cmd["scope"] = json!({"environment":c.cfg["namespace"],"organization":c.cfg["tenant"],
            "project_id":c.cfg["project_id"],"service":c.cfg["service"]});
    }
    Ok(cmd)
}

/// Compute this once outside the PostgreSQL lock. A copied config file cannot
/// turn an unsupported binary into an eligible executor.
pub(in crate::cluster) fn build() -> Outcome<&'static str> {
    use sha2::{Digest, Sha256};
    use std::sync::OnceLock;
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    BUILD
        .get_or_init(|| {
            let mut binary = std::fs::File::open(std::env::current_exe().ok()?).ok()?;
            let mut state = Sha256::new();
            std::io::copy(&mut binary, &mut state).ok()?;
            Some(format!("{:x}", state.finalize()))
        })
        .as_deref()
        .ok_or_else(|| "binary_identity".into())
}

/// Legacy releases have immutable IDs without a verified section. Certify
/// those bytes on this Control without editing historic IDs or checkpoints.
pub(in crate::cluster) fn legacy_bindings(c: &Cluster, s: &mut Value, cmd: &Value) -> Outcome<()> {
    if !matches!(cmd["op"].as_str(), Some("promote" | "rollback")) {
        return Ok(());
    }
    for id in [s["active"].clone(), cmd["release_id"].clone()] {
        let Some(key) = id.as_str() else { continue };
        let Some(m) = s["manifests"].get(key) else {
            continue;
        };
        if m.get("verified").is_none() && s["legacy_bindings"].get(key).is_none() {
            checked(c.matches_manifest(m), "legacy_package_not_loaded")?;
            let proof = compatibility(c, m)?;
            s["legacy_bindings"][key] = proof;
        }
    }
    Ok(())
}
