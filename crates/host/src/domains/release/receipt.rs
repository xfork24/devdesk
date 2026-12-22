//! Adopting the implementing side's acceptance receipt instead of comparing the
//! contract and running the delegation's public cases a second time.
//!
//! The Host did both during the implementer's candidate check, against the same
//! criteria this side stored when it delegated. The receipt is adopted only when
//! it is bound to exactly what this side holds: the ticket and its signature
//! basis, the stored criteria, the delivered archive and its content, the
//! delivered source tree, and the trial runner and case rules in use here.
//! Anything else means a full trial here, with the reason recorded. Hold-out
//! cases and the quality policy are never in a receipt; this side always judges
//! them itself.
//!
//! The runner and rule version changes only when a verdict could change, so it
//! is compared for every entry. A version 1 receipt names the Host binary
//! instead, which any redeploy changes: through an `internal` entry (both sides
//! belong to one operator) that identity is recorded, not re-verified.
use super::*;
use crate::domains::{handoff, protocol::Trust};
use std::path::Path;

const VERSION_WITH_HOST: u64 = 1;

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
    let host_bound = receipt["version"] == VERSION_WITH_HOST;
    if !host_bound && receipt["version"] != handoff::receipt::VERSION {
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
    } else if receipt["toolchain"] != *toolchain && !(host_bound && trust == Trust::Internal) {
        Some("试装器或用例规则已与出具回执时不同")
    } else {
        None
    }
}

/// Every stored public case has its own passed row, in the stored order.
fn answers_every_case(trial: &Value, criteria: &Value) -> bool {
    let rows = trial["cases"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let Some(cases) = criteria["verification"]["cases"].as_array() else {
        return false;
    };
    trial["passed"] == true
        && rows.len() == cases.len()
        && rows
            .iter()
            .zip(cases)
            .all(|(row, case)| row["passed"] == true && row["kind"] == case["kind"])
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
    handoff::receipt::validate(receipt).map_err(|error| error.message)?;
    if let Some(reason) = mismatch(receipt, package, criteria, delivered, toolchain, trust) {
        return Err(reason.to_owned());
    }
    let result = &receipt["result"];
    let Some(candidate) = receipt["candidate_archive_sha256"]
        .as_str()
        .filter(|d| is_digest(d) && result["archive_sha256"] == *d)
    else {
        return Err("验收回执未写明被试归档".to_owned());
    };
    if !answers_every_case(&result["trial"], criteria) {
        return Err("验收回执的用例结论与委托所存用例不符".to_owned());
    }
    let mut build = result.clone();
    rebind(&mut build, candidate, delivered);
    Ok(build)
}

/// What an adopted receipt settles for the delegating side.
#[derive(Debug)]
#[cfg_attr(not(test), allow(dead_code))] // read by the build step once it adopts R1–R11
pub(in crate::domains) struct Adopted {
    /// The trial result, bound to the delivered archive (what [`adopt`] returns).
    pub build: Value,
    /// `[{"rule":"R1","result":"passed"|"not_applicable"}, …]`, R1–R11 in order.
    pub rules: Value,
    /// `configuration_hash` of the receipt, for the build's trial record.
    pub receipt_sha256: String,
}

/// Adopts the whole verdict of a delivery: the contract comparison (R1–R8, R10,
/// R11) as well as the public cases (R9).
///
/// `ticket` is this side's own record of the delegation (`out:<id>`), `archive`
/// the delivered bytes. `Err` carries the reason to record; the caller then
/// compares the contract and runs the public cases itself. A version 1 receipt
/// answers R9 only and is refused here; [`adopt`] still takes it.
#[cfg_attr(not(test), allow(dead_code))] // called by the build step once it adopts R1–R11
pub(in crate::domains) fn adopt_delivery(
    package: &Value,
    ticket: &Value,
    archive: &[u8],
    toolchain: &Value,
    trust: Trust,
) -> std::result::Result<Adopted, String> {
    let receipt = &package["acceptance_receipt"];
    if receipt["version"] == VERSION_WITH_HOST {
        return Err("旧版验收回执没有交付规则 R1–R8、R10、R11 的结论".to_owned());
    }
    let criteria = &ticket["source_basis"]["acceptance_criteria"];
    let build = adopt(
        package,
        criteria,
        &MaterialRef::digest(archive),
        toolchain,
        trust,
    )?;
    if receipt["basis"] != handoff::receipt::basis(ticket) {
        return Err("验收回执的委托或签署依据与本次委托不同".to_owned());
    }
    let content = handoff::content::digest(archive).map_err(|error| error.message)?;
    if receipt["content_sha256"] != content {
        return Err("验收回执的包内容或权限与收到的交付包不同".to_owned());
    }
    // The criteria say which rules had to be answered.
    let uses = |rule: &Value| match rule.as_str() {
        Some("R8") => criteria["first_package"].is_object(),
        Some("R10") => criteria["unchanged_services"].is_object(),
        Some("R11") => criteria["naming"].is_object(),
        _ => true,
    };
    if receipt["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| (row["result"] == "passed") != uses(&row["rule"]))
    {
        return Err("验收回执的规则结论与委托所存标准不符".to_owned());
    }
    Ok(Adopted {
        build,
        rules: receipt["rules"].clone(),
        receipt_sha256: configuration_hash(receipt),
    })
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
        json!({"rules_version":"1.0.0","runner_sha256":TREE})
    }

    fn criteria() -> Value {
        json!({"package_id":"demo","first_package":{"businesses":1,"has_ui":false},
            "quality_policy":{"min_samples":3},
            "verification":{"kind":"service","cases":[{"kind":"positive"},{"kind":"negative"}]}})
    }

    fn ticket() -> Value {
        json!({"id":"f".repeat(64),"request":{"revision":1},"source_basis":{"confirmation_id":"signed",
            "digest":"d","contract":{"goal":"g"},"acceptance_criteria":criteria()}})
    }

    fn archive() -> Vec<u8> {
        handoff::content::package(&[
            (
                "domain.json",
                r#"{"id":"demo","requires":{"rpc":[]},"source":{"commit":"merged"}}"#,
            ),
            ("services/demo/handler.mjs", "export {}"),
        ])
    }

    fn package_for(delivered: &str) -> Value {
        let result = json!({"archive_sha256":CANDIDATE,"domain":{"id":"demo","version":"1.0.0"},
            "trial":{"kind":"service","archive_sha256":CANDIDATE,"digest":CANDIDATE,"passed":true,
                "cases":[{"digest":CANDIDATE,"kind":"positive","passed":true,"status":"completed"},
                    {"digest":CANDIDATE,"kind":"negative","passed":true,"status":"failed"}]}});
        let rules: Vec<Value> = handoff::acceptance::RULES
            .iter()
            .map(|rule| json!({"rule":rule,"result":if matches!(*rule, "R10" | "R11") { "not_applicable" } else { "passed" }}))
            .collect();
        json!({"archive_sha256":delivered,"source_manifest_digest":TREE,
            "acceptance_receipt":{"status":"issued","version":2,"basis":handoff::receipt::basis(&ticket()),
                "criteria_sha256":configuration_hash(&criteria()),"source_manifest_digest":TREE,
                "content_sha256":handoff::content::digest(&archive()).unwrap(),"rules":rules,
                "toolchain":toolchain(),"candidate_archive_sha256":CANDIDATE,
                "delivered_archive_sha256":delivered,"result":result,"products":{}}})
    }

    fn package() -> Value {
        package_for(DELIVERED)
    }

    /// The receipt an earlier Host issued for the same delivery.
    fn version_one() -> Value {
        let mut package = package();
        let receipt = package["acceptance_receipt"].as_object_mut().unwrap();
        for key in ["basis", "content_sha256", "rules"] {
            receipt.remove(key);
        }
        receipt.insert("version".into(), json!(1));
        receipt.insert(
            "toolchain".into(),
            json!({"sdk_version":"1","catalog_sha256":TREE,"runner_sha256":"r","host_sha256":TREE}),
        );
        package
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
    fn the_whole_verdict_is_adopted_for_the_delivered_bytes_of_the_same_ticket() {
        let bytes = archive();
        let delivered = MaterialRef::digest(&bytes);
        let good = package_for(&delivered);
        let adopt = |package: &Value, ticket: &Value, bytes: &[u8]| {
            adopt_delivery(package, ticket, bytes, &toolchain(), Trust::Internal)
        };
        let adopted = adopt(&good, &ticket(), &bytes).unwrap();
        assert_eq!(adopted.build["archive_sha256"], delivered);
        assert_eq!(adopted.rules.as_array().unwrap().len(), 11);
        assert_eq!(
            adopted.receipt_sha256,
            configuration_hash(&good["acceptance_receipt"])
        );
        for (pointer, change) in [
            ("/id", json!("another")),
            ("/request/revision", json!(2)),
            ("/source_basis/confirmation_id", json!("withdrawn")),
            ("/source_basis/digest", json!("other")),
            ("/source_basis/contract/goal", json!("other")),
            (
                "/source_basis/acceptance_criteria/verification/cases/0/kind",
                json!("regression"),
            ),
        ] {
            let mut other = ticket();
            *other.pointer_mut(pointer).unwrap() = change;
            assert!(adopt(&good, &other, &bytes).is_err(), "{pointer}");
        }
        // Another package under the same claims, here one asking for more permissions.
        let wider = handoff::content::package(&[
            (
                "domain.json",
                r#"{"id":"demo","requires":{"rpc":["entity.create"]}}"#,
            ),
            ("services/demo/handler.mjs", "export {}"),
        ]);
        assert!(adopt(&good, &ticket(), &wider).is_err());
        let forged = package_for(&MaterialRef::digest(&wider));
        assert!(
            adopt(&forged, &ticket(), &wider)
                .unwrap_err()
                .contains("权限")
        );
        // A receipt that leaves a used rule open, or answers an unused one.
        for (rule, result) in [(7, "not_applicable"), (9, "passed")] {
            let mut open = good.clone();
            open["acceptance_receipt"]["rules"][rule]["result"] = json!(result);
            assert!(adopt(&open, &ticket(), &bytes).is_err(), "{rule}");
        }
        let mut partial = good.clone();
        partial["acceptance_receipt"]["rules"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(adopt(&partial, &ticket(), &bytes).is_err());
        assert!(
            adopt(&version_one(), &ticket(), &bytes)
                .unwrap_err()
                .contains("旧版")
        );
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
        changed["verification"]["cases"] = json!([{"kind":"positive"}]);
        assert!(reason(package(), changed, DELIVERED, toolchain()).contains("验收标准"));
        assert!(reason(package(), criteria(), CANDIDATE, toolchain()).contains("交付包"));
        let mut tree = package();
        tree["source_manifest_digest"] = json!(DELIVERED);
        assert!(reason(tree, criteria(), DELIVERED, toolchain()).contains("源码树"));
        let mut version = package();
        version["acceptance_receipt"]["version"] = json!(3);
        assert!(!reason(version, criteria(), DELIVERED, toolchain()).is_empty());
    }

    #[test]
    fn changed_verdict_logic_invalidates_a_receipt_for_every_entry() {
        for key in ["rules_version", "runner_sha256"] {
            let mut newer = toolchain();
            newer[key] = json!("changed");
            for trust in [Trust::External, Trust::Internal] {
                assert!(
                    adopt(&package(), &criteria(), DELIVERED, &newer, trust)
                        .unwrap_err()
                        .contains("用例规则"),
                    "{key}"
                );
            }
        }
    }

    #[test]
    fn a_version_one_receipt_is_trusted_across_a_redeploy_only_internally() {
        let old = version_one();
        let build = adopt(&old, &criteria(), DELIVERED, &toolchain(), Trust::Internal).unwrap();
        assert_eq!(build["archive_sha256"], DELIVERED);
        assert!(adopt(&old, &criteria(), DELIVERED, &toolchain(), Trust::External).is_err());
        // Trust covers who produced the evidence, not what it is about.
        assert!(adopt(&old, &criteria(), CANDIDATE, &toolchain(), Trust::Internal).is_err());
        let mut tree = old;
        tree["source_manifest_digest"] = json!(DELIVERED);
        assert!(adopt(&tree, &criteria(), DELIVERED, &toolchain(), Trust::Internal).is_err());
    }

    #[test]
    fn a_receipt_whose_cases_do_not_match_the_stored_ones_is_not_adopted() {
        for (pointer, change) in [
            ("cases", json!([])),
            ("cases", json!([{"kind":"positive","passed":true}])),
            (
                "cases",
                json!([{"kind":"positive","passed":true},{"kind":"positive","passed":true}]),
            ),
            (
                "cases",
                json!([{"kind":"positive","passed":true},{"kind":"negative","passed":false}]),
            ),
            ("passed", json!(false)),
        ] {
            let mut other = package();
            other["acceptance_receipt"]["result"]["trial"][pointer] = change;
            reason(other, criteria(), DELIVERED, toolchain());
        }
    }
}
