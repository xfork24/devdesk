//! Content-addressed hot distribution for an existing service contract.
//! Publishing bytes grants no traffic. Staging, readiness and a separate
//! approval still have to succeed before any new request can select them.
use super::{digest, text, verify};
use crate::cluster::{Cluster, checked};
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::{domain_packages::ServiceBundle, service_cluster::Outcome};
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_ARCHIVE: usize = 16 * 1024 * 1024;

fn validate(c: &Cluster, id: &str, bytes: &[u8]) -> Outcome<Arc<ServiceBundle>> {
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
    let bundle =
        ServiceBundle::open(bytes, id, text(&c.cfg, "service")?, version).map_err(|e| e.code)?;
    verify(&c.cfg, &bundle)?;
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
    let bundle = validate(c, id, &bytes)?;
    // Objects::put reads back the exact digest before returning.
    checked(c.objects.put(&bytes)? == id, "package_digest_mismatch")?;
    let receipt = c.authorized(actor,|t| {
        let saved = t.get("release_package", id)?;
        if !saved.is_null() {
            return Ok(saved);
        }
        let receipt = json!({"package_digest":id,"bytes":bytes.len(),"principal":actor["principal"],"at_ms":t.now,
            "project_id":c.cfg["project_id"],"service":c.cfg["service"],"version":c.cfg["version"]});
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
    if c.bundles.contains_key(id)
        || c.dynamic
            .read()
            .map_err(|_| "release_cache")?
            .contains_key(id)
    {
        return Ok(());
    }
    checked(digest(&json!(id)), "invalid_digest")?;
    let receipt = c.db.write(|t| t.get("release_package", id))?;
    checked(
        receipt["package_digest"] == id
            && ["project_id", "service", "version"]
                .iter()
                .all(|key| receipt[*key] == c.cfg[*key]),
        "package_not_distributed",
    )?;
    let bytes = c.objects.get(id)?;
    checked(
        receipt["bytes"].as_u64() == Some(bytes.len() as u64),
        "invalid_package_size",
    )?;
    cache(c, id, validate(c, id, &bytes)?)
}
