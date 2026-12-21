//! Adopting the implementing side's acceptance receipt instead of running the
//! delegation's public cases a second time.
//!
//! The Host ran those cases during the implementer's candidate check, against
//! the same criteria this side stored when it delegated. The receipt is adopted
//! only when it is bound to exactly what this side received: the stored
//! criteria, the delivered archive, the delivered source tree and the platform
//! (SDK, trial runner, Host) this side would run the trial on. Anything else
//! means a full trial here, with the reason recorded. Hold-out cases are never
//! in a receipt; this side always runs them itself.
//!
//! Through an `internal` entry (both sides belong to one operator) a receipt
//! is trusted across a platform upgrade: the toolchain it names is recorded,
//! not re-verified. An `external` entry keeps the full binding.
use super::*;
use crate::domains::protocol::Trust;
use std::path::Path;

const VERSION: u64 = 1;

/// Replace every occurrence of the trial archive's digest with the delivered
/// archive's. The two are built from the same source tree; the delivered one
/// additionally carries the merge commit and the signature.
fn rebind(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(s) if s == from => *s = to.to_owned(),
        Value::Array(items) => items.iter_mut().for_each(|v| rebind(v, from, to)),
        Value::Object(map) => map.values_mut().for_each(|v| rebind(v, from, to)),
        _ => {}
    }
}

/// Why the receipt does not bind to what this side received, if it does not.
fn mismatch(
    receipt: &Value,
    package: &Value,
    criteria: &Value,
    delivered: &str,
    toolchain: &Value,
    trust: Trust,
) -> Option<&'static str> {
    if receipt["version"] != VERSION {
        Some("验收回执版本不受支持")
    } else if receipt["criteria_sha256"] != configuration_hash(criteria) {
        Some("验收回执的验收标准与委托所存不同")
    } else if receipt["delivered_archive_sha256"] != delivered
        || package["archive_sha256"] != delivered
    {
        Some("验收回执与收到的交付包不符")
    } else if receipt["source_manifest_digest"] != package["source_manifest_digest"]
        || !receipt["source_manifest_digest"]
            .as_str()
            .is_some_and(is_digest)
    {
        Some("验收回执的源码树与交付证明不符")
    } else if receipt["toolchain"] != *toolchain && trust == Trust::External {
        Some("SDK、试装器或 Host 已与出具回执时不同")
    } else {
        None
    }
}

/// The trial result the receipt in `package` vouches for, bound to the
/// delivered archive, or why it cannot be adopted.
pub(in crate::domains) fn adopt(
    package: &Value,
    criteria: &Value,
    delivered: &str,
    toolchain: &Value,
    trust: Trust,
) -> std::result::Result<Value, String> {
    let receipt = &package["acceptance_receipt"];
    if receipt["status"] != "issued" {
        return Err(receipt["reason"]
            .as_str()
            .unwrap_or("交付未附验收回执")
            .to_owned());
    }
    if let Some(reason) = mismatch(receipt, package, criteria, delivered, toolchain, trust) {
        return Err(reason.to_owned());
    }
    let result = &receipt["result"];
    let trial = &result["trial"];
    let cases = trial["cases"].as_array().map(Vec::len);
    let signed = criteria["verification"]["cases"].as_array().map(Vec::len);
    let Some(candidate) = receipt["candidate_archive_sha256"]
        .as_str()
        .filter(|d| is_digest(d) && result["archive_sha256"] == *d)
    else {
        return Err("验收回执未写明被试归档".to_owned());
    };
    if trial["passed"] != true || cases.is_none() || cases != signed {
        return Err("验收回执的用例结论与委托所存用例不符".to_owned());
    }
    let mut build = result.clone();
    rebind(&mut build, candidate, delivered);
    Ok(build)
}

/// Write the products the receipt vouches for where a local trial would have
/// captured them, after checking each against its digest.
pub(in crate::domains) fn materialize(
    engine: &Engine,
    project: &str,
    package: &Value,
    products: &Path,
) -> Result<()> {
    fs::create_dir(products).map_err(storage)?;
    for (sha, reference) in package["acceptance_receipt"]["products"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let grant: MaterialRef = serde_json::from_value(reference.clone()).map_err(storage)?;
        require(
            grant.project_id == project && grant.sha256 == *sha && is_digest(sha),
            "验收回执的成品不属于本项目或摘要不符",
        )?;
        let bytes = engine.read_material(&grant)?;
        grant.verify(&bytes)?;
        fs::write(products.join(sha), bytes).map_err(storage)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANDIDATE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const DELIVERED: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const TREE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    fn toolchain() -> Value {
        json!({"sdk_version":"1","catalog_sha256":"c","runner_sha256":"r","host_sha256":"h"})
    }

    fn criteria() -> Value {
        json!({"package_id":"report",
            "verification":{"kind":"service","cases":[{"kind":"positive"}]}})
    }

    fn package() -> Value {
        let result = json!({"archive_sha256":CANDIDATE,"domain":{"id":"report","version":"1.0.0"},
            "trial":{"kind":"service","archive_sha256":CANDIDATE,"digest":CANDIDATE,"passed":true,
                "cases":[{"digest":CANDIDATE,"status":"completed"}]}});
        json!({"archive_sha256":DELIVERED,"source_manifest_digest":TREE,
            "acceptance_receipt":{"status":"issued","version":1,
                "criteria_sha256":configuration_hash(&criteria()),"source_manifest_digest":TREE,
                "toolchain":toolchain(),"candidate_archive_sha256":CANDIDATE,
                "delivered_archive_sha256":DELIVERED,"result":result,"products":{}}})
    }

    fn reason(package: Value, criteria: Value, delivered: &str, toolchain: Value) -> String {
        adopt(&package, &criteria, delivered, &toolchain, Trust::External).unwrap_err()
    }

    #[test]
    fn a_bound_receipt_is_adopted_and_speaks_for_the_delivered_archive() {
        let build = adopt(
            &package(),
            &criteria(),
            DELIVERED,
            &toolchain(),
            Trust::External,
        )
        .unwrap();
        assert_eq!(build["archive_sha256"], DELIVERED);
        assert_eq!(build["trial"]["archive_sha256"], DELIVERED);
        assert_eq!(build["trial"]["digest"], DELIVERED);
        assert_eq!(build["trial"]["cases"][0]["digest"], DELIVERED);
        assert!(!build.to_string().contains(CANDIDATE));
    }

    #[test]
    fn a_missing_receipt_falls_back_with_the_implementer_side_reason() {
        let mut none = package();
        none["acceptance_receipt"] =
            json!({"status":"absent","reason":"交付源码树与通过核验的候选不同"});
        assert_eq!(
            reason(none, criteria(), DELIVERED, toolchain()),
            "交付源码树与通过核验的候选不同"
        );
        let mut old = package();
        old.as_object_mut().unwrap().remove("acceptance_receipt");
        assert_eq!(
            reason(old, criteria(), DELIVERED, toolchain()),
            "交付未附验收回执"
        );
    }

    #[test]
    fn any_binding_mismatch_falls_back_to_a_local_trial() {
        let mut changed = criteria();
        changed["verification"]["cases"] = json!([{"kind":"positive"},{"kind":"negative"}]);
        assert!(reason(package(), changed, DELIVERED, toolchain()).contains("验收标准"));
        assert!(reason(package(), criteria(), CANDIDATE, toolchain()).contains("交付包"));
        let mut tree = package();
        tree["source_manifest_digest"] = json!(DELIVERED);
        assert!(reason(tree, criteria(), DELIVERED, toolchain()).contains("源码树"));
        let mut host = toolchain();
        host["host_sha256"] = json!("rebuilt");
        assert!(reason(package(), criteria(), DELIVERED, host).contains("Host"));
    }

    #[test]
    fn an_internal_entry_trusts_a_receipt_across_a_platform_upgrade_but_not_another_subject() {
        let mut host = toolchain();
        host["host_sha256"] = json!("rebuilt");
        let build = adopt(&package(), &criteria(), DELIVERED, &host, Trust::Internal).unwrap();
        assert_eq!(build["archive_sha256"], DELIVERED);
        // Trust covers who produced the evidence, not what it is about.
        assert!(adopt(&package(), &criteria(), CANDIDATE, &host, Trust::Internal).is_err());
        let mut tree = package();
        tree["source_manifest_digest"] = json!(DELIVERED);
        assert!(adopt(&tree, &criteria(), DELIVERED, &host, Trust::Internal).is_err());
    }

    #[test]
    fn a_receipt_whose_cases_do_not_match_the_stored_ones_is_not_adopted() {
        let mut short = package();
        short["acceptance_receipt"]["result"]["trial"]["cases"] = json!([]);
        assert!(reason(short, criteria(), DELIVERED, toolchain()).contains("用例"));
        let mut failed = package();
        failed["acceptance_receipt"]["result"]["trial"]["passed"] = json!(false);
        assert!(reason(failed, criteria(), DELIVERED, toolchain()).contains("用例"));
    }
}
