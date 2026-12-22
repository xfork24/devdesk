//! The acceptance receipt: the Host's record that a candidate passed every case
//! in its delegation's acceptance criteria. The Host runs that trial itself
//! during the candidate check, so the developer cannot write or alter it.
//!
//! The receipt goes back with the delivery only when the delivered package was
//! built from the same source tree, under the same criteria and on the same
//! platform (SDK, trial runner, Host). Otherwise it is left out and the
//! delegating side runs the trial itself; the reason travels with the delivery.
use super::*;
use build::{storage, value};
use devdesk_domain::MaterialRef;
use std::{fs, path::Path};

pub(super) const VERSION: u64 = 1;

fn key(id: &str, source_tree: &str, criteria: &Value, toolchain: &Value) -> String {
    format!(
        "receipt:{id}:{source_tree}:{}",
        configuration_hash(&(criteria, toolchain))
    )
}

/// The receipt of a trial that passed every case of `criteria`.
pub(super) fn issue(
    criteria: &Value,
    source_tree: &Value,
    toolchain: Value,
    result: Value,
    products: Value,
) -> Value {
    json!({
        "status": "issued",
        "version": VERSION,
        "criteria_sha256": configuration_hash(criteria),
        "source_manifest_digest": source_tree,
        "toolchain": toolchain,
        "candidate_archive_sha256": result["archive_sha256"],
        "result": result,
        "products": products,
    })
}

/// The stored receipt applies to this delivery only when the same criteria,
/// source tree and platform produced it.
pub(super) fn forward(
    stored: &Value,
    criteria: &Value,
    source_tree: &Value,
    toolchain: &Value,
    delivered: &str,
) -> std::result::Result<Value, &'static str> {
    if stored["version"] != VERSION || stored["status"] != "issued" {
        return Err("候选核验没有出具可用的验收回执");
    }
    if stored["criteria_sha256"] != configuration_hash(criteria) {
        return Err("验收标准与候选核验时不同");
    }
    if stored["source_manifest_digest"] != *source_tree {
        return Err("交付源码树与通过核验的候选不同");
    }
    if stored["toolchain"] != *toolchain {
        return Err("SDK、试装器或 Host 与候选核验时不同");
    }
    let mut receipt = stored.clone();
    receipt["delivered_archive_sha256"] = json!(delivered);
    Ok(receipt)
}

fn absent(reason: &str) -> Value {
    json!({"status": "absent", "reason": reason})
}

/// Seal what the trial captured as project materials, by content digest.
fn seal_products(engine: &Engine, project: &str, captured: &Path) -> Result<Value> {
    let mut products = serde_json::Map::new();
    if !captured.is_dir() {
        return Ok(json!(products));
    }
    for entry in fs::read_dir(captured).map_err(storage)? {
        let path = entry.map_err(storage)?.path();
        let data = fs::read(&path).map_err(storage)?;
        let sha = MaterialRef::digest(&data);
        require(
            path.file_name().and_then(|n| n.to_str()) == Some(sha.as_str()),
            "试装成品文件名与内容摘要不符",
        )?;
        let reference = engine.seal_material(project, &sha, "trial", &data)?;
        products.insert(sha, json!(reference));
    }
    Ok(json!(products))
}

/// Keep the receipt of a candidate whose trial passed. The first receipt for a
/// tree, criteria and toolchain stands. A new toolchain gets a distinct receipt.
pub(in crate::domains) fn keep(
    engine: &Engine,
    ticket: &Value,
    source_tree: &Value,
    result: &Value,
    captured: &Path,
    toolchain: &Value,
) -> Result<()> {
    let id = value(ticket, "id")?;
    let tree = source_tree
        .as_str()
        .filter(|t| is_digest(t))
        .ok_or_else(|| err("storage", "候选缺少源码树摘要"))?;
    let key = key(id, tree, acceptance::criteria(ticket)?, toolchain);
    if ledger::get(engine, &key)?.is_some() {
        return Ok(());
    }
    let project = value(&ticket["request"], "destination")?;
    let receipt = issue(
        acceptance::criteria(ticket)?,
        source_tree,
        toolchain.clone(),
        result.clone(),
        seal_products(engine, project, captured)?,
    );
    engine
        .store
        .extension_state_put(ledger::NAMESPACE, &key, Some(0), &receipt)?;
    Ok(())
}

/// The receipt for a delivery built from `proof`, or why there is none.
pub(in crate::domains) fn find(engine: &Engine, ticket: &Value, proof: &Value) -> Result<Value> {
    let id = value(ticket, "id")?;
    let Some(tree) = proof["source_manifest_digest"].as_str() else {
        return Ok(absent("交付缺少源码树摘要"));
    };
    let toolchain = super::super::trial_toolchain::current()?;
    let stored = ledger::get(
        engine,
        &key(id, tree, acceptance::criteria(ticket)?, &toolchain),
    )?;
    let Some(stored) = (match stored {
        Some(record) => Some(record),
        None => ledger::get(engine, &format!("receipt:{id}:{tree}"))?,
    }) else {
        return Ok(absent("交付源码树没有通过候选核验的验收回执"));
    };
    let delivered = value(proof, "archive_sha256")?;
    Ok(
        match forward(
            &stored.value,
            acceptance::criteria(ticket)?,
            &proof["source_manifest_digest"],
            &toolchain,
            delivered,
        ) {
            Ok(receipt) => receipt,
            Err(reason) => absent(reason),
        },
    )
}

/// Give the delegating project read access to the captured products, so it
/// can keep them as its own trial evidence without running the trial again.
pub(in crate::domains) fn share(
    implementer: &Engine,
    delegator: &Engine,
    id: &str,
    package: &mut Value,
) -> Result<()> {
    let receipt = &mut package["acceptance_receipt"];
    if receipt["status"] != "issued" {
        return Ok(());
    }
    let mut granted = serde_json::Map::new();
    for (sha, reference) in receipt["products"].as_object().into_iter().flatten() {
        let own: MaterialRef = serde_json::from_value(reference.clone()).map_err(storage)?;
        require(own.sha256 == *sha, "验收回执的成品摘要不符")?;
        let grant = implementer.share_material(
            delegator,
            &own,
            &format!("receipt:{id}:{sha}"),
            "workflow.delegation",
        )?;
        granted.insert(sha.clone(), json!(grant));
    }
    receipt["products"] = json!(granted);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toolchain() -> Value {
        json!({"sdk_version":"1","catalog_sha256":"c","runner_sha256":"r","host_sha256":"h"})
    }

    fn stored(criteria: &Value) -> Value {
        issue(
            criteria,
            &json!("tree"),
            toolchain(),
            json!({"archive_sha256":"candidate","trial":{"passed":true,"cases":[]}}),
            json!({}),
        )
    }

    #[test]
    fn a_receipt_follows_a_delivery_of_the_same_tree_criteria_and_platform() {
        let criteria = json!({"package_id":"report","verification":{"cases":[]}});
        let receipt = forward(
            &stored(&criteria),
            &criteria,
            &json!("tree"),
            &toolchain(),
            "delivered",
        )
        .unwrap();
        assert_eq!(receipt["delivered_archive_sha256"], "delivered");
        assert_eq!(receipt["candidate_archive_sha256"], "candidate");
        assert_eq!(receipt["criteria_sha256"], configuration_hash(&criteria));
    }

    #[test]
    fn a_receipt_is_withheld_when_anything_it_was_bound_to_changed() {
        let criteria = json!({"package_id":"report","verification":{"cases":[]}});
        let receipt = stored(&criteria);
        let changed = json!({"package_id":"report","verification":{"cases":[{"kind":"positive"}]}});
        assert!(forward(&receipt, &changed, &json!("tree"), &toolchain(), "d").is_err());
        assert!(forward(&receipt, &criteria, &json!("merged"), &toolchain(), "d").is_err());
        let mut host = toolchain();
        host["host_sha256"] = json!("rebuilt");
        assert!(forward(&receipt, &criteria, &json!("tree"), &host, "d").is_err());
        let mut old = receipt.clone();
        old["version"] = json!(0);
        assert!(forward(&old, &criteria, &json!("tree"), &toolchain(), "d").is_err());
    }
}
