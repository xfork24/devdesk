//! The acceptance receipt: the Host's record that a candidate meets every
//! delivery rule of its delegation (R1–R11). The Host compares the package and
//! runs the public cases itself during the candidate check, so the developer
//! cannot write or alter it.
//!
//! A receipt is bound to the delegation and its signature basis, the acceptance
//! criteria, the source tree, the package content and the trial runner with its
//! case rules (`trial_toolchain.rs`). It goes back with the delivery only when
//! all of them still hold. Otherwise it is left out and the delegating side runs
//! the trial itself; the reason travels with the delivery.
//!
//! The shape is `schemas/delegation-acceptance-receipt.schema.json`, checked
//! whenever a receipt is written or read. Version 1 receipts (public cases only,
//! bound to the Host binary) stay readable but are not issued any more.
use super::*;
use build::{storage, value};
use devdesk_core::ports::ToolExecutor;
use devdesk_domain::MaterialRef;
use std::{fs, path::Path, sync::LazyLock};

pub(in crate::domains) const VERSION: u64 = 2;

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../schemas/delegation-acceptance-receipt.schema.json"
    ))
    .expect("the acceptance receipt schema is valid JSON")
});

/// The published contract of `report.package.acceptance_receipt`.
pub(in crate::domains) fn validate(receipt: &Value) -> Result<()> {
    devdesk_adapters::integrations::NativeTools::new(std::env::temp_dir())?
        .validate_arguments(&SCHEMA, receipt)
        .map_err(|error| {
            err(
                "invalid_params",
                format!("验收回执不符合格式：{}", error.message),
            )
        })
}

/// What a candidate check established about one package.
pub(in crate::domains) struct Checked<'a> {
    pub source_tree: &'a Value,
    pub content: &'a str,
    pub rules: Value,
    pub result: &'a Value,
    pub captured: &'a Path,
    pub toolchain: &'a Value,
}

/// The signature and request a verdict was reached under.
pub(in crate::domains) fn basis(ticket: &Value) -> Value {
    let signed = &ticket["source_basis"];
    json!({
        "delegation_id": ticket["id"],
        "request_revision": ticket["request"]["revision"],
        "confirmation_id": signed["confirmation_id"],
        "definition_digest": signed["digest"],
        "contract_sha256": configuration_hash(&signed["contract"]),
    })
}

fn key(ticket: &Value, source_tree: &str, toolchain: &Value) -> Result<String> {
    Ok(format!(
        "receipt:{}:{source_tree}:{}",
        value(ticket, "id")?,
        configuration_hash(&(basis(ticket), acceptance::criteria(ticket)?, toolchain))
    ))
}

fn issue(ticket: &Value, checked: &Checked, products: Value) -> Result<Value> {
    Ok(json!({
        "status": "issued",
        "version": VERSION,
        "basis": basis(ticket),
        "criteria_sha256": configuration_hash(acceptance::criteria(ticket)?),
        "source_manifest_digest": checked.source_tree,
        "content_sha256": checked.content,
        "toolchain": checked.toolchain,
        "rules": checked.rules,
        "candidate_archive_sha256": checked.result["archive_sha256"],
        "result": checked.result,
        "products": products,
    }))
}

/// The stored receipt applies to this delivery only when everything it was
/// bound to is unchanged.
fn forward(
    stored: &Value,
    ticket: &Value,
    source_tree: &Value,
    content: &str,
    toolchain: &Value,
    delivered: &str,
) -> std::result::Result<Value, &'static str> {
    if stored["version"] != VERSION || stored["status"] != "issued" {
        return Err("候选核验没有出具可用的验收回执");
    }
    if stored["basis"] != basis(ticket) {
        return Err("委托或签署依据与候选核验时不同");
    }
    if acceptance::criteria(ticket)
        .map(configuration_hash)
        .ok()
        .is_none_or(|sha| stored["criteria_sha256"] != sha)
    {
        return Err("验收标准与候选核验时不同");
    }
    if stored["source_manifest_digest"] != *source_tree {
        return Err("交付源码树与通过核验的候选不同");
    }
    if stored["content_sha256"] != content {
        return Err("交付包的内容或权限与通过核验的候选不同");
    }
    if stored["toolchain"] != *toolchain {
        return Err("试装器或用例规则与候选核验时不同");
    }
    let mut receipt = stored.clone();
    receipt["delivered_archive_sha256"] = json!(delivered);
    Ok(receipt)
}

/// Read by the requesting side's roles: a missing receipt is no defect to report.
const WITHOUT_RECEIPT: &str = "交付照常有效，不需要重新研发或补交记录。接入侧的构建步骤会按同一份验收标准自己试装一次，由它给出结论。";

fn absent(reason: &str) -> Value {
    json!({"status": "absent", "reason": reason, "consequence": WITHOUT_RECEIPT})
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

/// Keep the receipt of a candidate that met every rule. The caller ran the cases
/// because no kept result was usable, so this one replaces what is stored for
/// the ticket, tree, criteria and toolchain: a receipt of other content, or one
/// that lacks evidence the contract needs.
pub(in crate::domains) fn keep(engine: &Engine, ticket: &Value, checked: &Checked) -> Result<()> {
    let tree = checked
        .source_tree
        .as_str()
        .filter(|t| is_digest(t))
        .ok_or_else(|| err("storage", "候选缺少源码树摘要"))?;
    let key = key(ticket, tree, checked.toolchain)?;
    let previous = ledger::get(engine, &key)?;
    let project = value(&ticket["request"], "destination")?;
    let receipt = issue(
        ticket,
        checked,
        seal_products(engine, project, checked.captured)?,
    )?;
    // Complete except for the delivery, which does not exist yet.
    let mut complete = receipt.clone();
    complete["delivered_archive_sha256"] = receipt["candidate_archive_sha256"].clone();
    validate(&complete)?;
    engine.store.extension_state_put(
        ledger::NAMESPACE,
        &key,
        Some(previous.map_or(0, |old| old.revision)),
        &receipt,
    )?;
    Ok(())
}

/// The receipt kept for exactly this package, if any: the same content under the
/// same basis, criteria and toolchain need not be judged again.
fn kept(
    engine: &Engine,
    ticket: &Value,
    source_tree: &Value,
    content: &str,
    toolchain: &Value,
) -> Result<Option<Value>> {
    let Some(tree) = source_tree.as_str() else {
        return Ok(None);
    };
    Ok(ledger::get(engine, &key(ticket, tree, toolchain)?)?
        .map(|stored| stored.value)
        .filter(|stored| forward(stored, ticket, source_tree, content, toolchain, "").is_ok()))
}

/// The kept result of the public cases of this package.
pub(in crate::domains) fn kept_result(
    engine: &Engine,
    ticket: &Value,
    source_tree: &Value,
    content: &str,
    toolchain: &Value,
) -> Result<Option<Value>> {
    Ok(kept(engine, ticket, source_tree, content, toolchain)?
        .map(|receipt| receipt["result"].clone()))
}

/// The kept verdict on the delivery rules for the archive built from `proof`.
pub(in crate::domains) fn settled_rules(
    engine: &Engine,
    ticket: &Value,
    proof: &Value,
    archive: &[u8],
) -> Result<Option<Value>> {
    let tree = &proof["source_manifest_digest"];
    let toolchain = super::super::trial_toolchain::current()?;
    Ok(
        kept(engine, ticket, tree, &content::digest(archive)?, &toolchain)?
            .map(|receipt| receipt["rules"].clone()),
    )
}

/// The receipt for the delivery `archive` built from `proof`, or why there is none.
pub(in crate::domains) fn find(
    engine: &Engine,
    ticket: &Value,
    proof: &Value,
    archive: &[u8],
) -> Result<Value> {
    let Some(tree) = proof["source_manifest_digest"].as_str() else {
        return Ok(absent("交付缺少源码树摘要"));
    };
    let delivered = value(proof, "archive_sha256")?;
    require(
        MaterialRef::digest(archive) == delivered,
        "交付证明与实际归档不符",
    )?;
    let toolchain = super::super::trial_toolchain::current()?;
    let Some(stored) = ledger::get(engine, &key(ticket, tree, &toolchain)?)? else {
        return Ok(absent(
            "同一签署、判据和试装规则下，交付源码树没有通过候选核验的验收回执",
        ));
    };
    match forward(
        &stored.value,
        ticket,
        &proof["source_manifest_digest"],
        &content::digest(archive)?,
        &toolchain,
        delivered,
    ) {
        Ok(receipt) => {
            validate(&receipt)?;
            Ok(receipt)
        }
        Err(reason) => Ok(absent(reason)),
    }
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

    const ARCHIVE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const DELIVERED: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const TREE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const CONTENT: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

    fn toolchain() -> Value {
        json!({"rules_version":"1.0.0","runner_sha256":"e".repeat(64)})
    }
    fn ticket() -> Value {
        json!({"id":"f".repeat(64),"request":{"revision":2,"destination":"project"},
            "source_basis":{"confirmation_id":"signed","digest":"d","contract":{"goal":"g"},
                "acceptance_criteria":acceptance::example(&["positive"])}})
    }
    fn stored() -> Value {
        let result = json!({"archive_sha256":ARCHIVE,"trial":{"passed":true,"cases":[{"kind":"positive","passed":true}],
            "scenarios":[{"id":"repeat","title":"同一输入再次办理","status":"not_applicable","reason":"没有写入"},
                {"id":"other_subject","title":"他人访问","status":"passed","reason":"都被拒绝","input":{},"files":[],
                    "requests":[{"role":"completed","request_id":"r","status":"completed"}],"state":{},
                    "checks":[{"check":"都被拒绝","passed":true,"observed":{},"owner":"platform"}]}]}});
        let rules: Vec<Value> = acceptance::RULES
            .iter()
            .map(|rule| json!({"rule":rule,"result":"passed"}))
            .collect();
        issue(
            &ticket(),
            &Checked {
                source_tree: &json!(TREE),
                content: CONTENT,
                rules: json!(rules),
                result: &result,
                captured: Path::new("/none"),
                toolchain: &toolchain(),
            },
            json!({}),
        )
        .unwrap()
    }
    fn sent(stored: &Value, ticket: &Value) -> std::result::Result<Value, &'static str> {
        forward(
            stored,
            ticket,
            &json!(TREE),
            CONTENT,
            &toolchain(),
            DELIVERED,
        )
    }

    #[test]
    fn a_receipt_follows_an_unchanged_delivery_and_matches_its_schema() {
        let receipt = sent(&stored(), &ticket()).unwrap();
        assert_eq!(receipt["delivered_archive_sha256"], DELIVERED);
        assert_eq!(receipt["candidate_archive_sha256"], ARCHIVE);
        assert_eq!(receipt["rules"].as_array().unwrap().len(), 11);
        validate(&receipt).unwrap();
        validate(&absent("reason")).unwrap();
    }

    #[test]
    fn a_receipt_is_withheld_when_anything_it_was_bound_to_changed() {
        for (pointer, change) in [
            ("/id", json!("another")),
            ("/request/revision", json!(3)),
            ("/source_basis/confirmation_id", json!("signed-again")),
            ("/source_basis/digest", json!("other")),
            ("/source_basis/contract/goal", json!("other")),
            (
                "/source_basis/acceptance_criteria/verification/cases",
                acceptance::example(&["negative"])["verification"]["cases"].clone(),
            ),
            (
                "/source_basis/acceptance_criteria/verification/cases",
                json!([]),
            ),
        ] {
            let mut other = ticket();
            *other.pointer_mut(pointer).unwrap() = change;
            assert!(sent(&stored(), &other).is_err(), "{pointer}");
        }
        let check = |tree: &str, content: &str, tools: &Value| {
            forward(
                &stored(),
                &ticket(),
                &json!(tree),
                content,
                tools,
                DELIVERED,
            )
        };
        assert!(check(CONTENT, CONTENT, &toolchain()).is_err(), "code");
        assert!(check(TREE, TREE, &toolchain()).is_err(), "permissions");
        for key in ["rules_version", "runner_sha256"] {
            let mut tools = toolchain();
            tools[key] = json!("9.9.9");
            assert!(check(TREE, CONTENT, &tools).is_err(), "{key}");
        }
        let mut old = stored();
        old["version"] = json!(1);
        assert!(sent(&old, &ticket()).is_err());
    }

    #[test]
    fn an_incomplete_or_altered_receipt_does_not_match_its_schema() {
        let good = sent(&stored(), &ticket()).unwrap();
        for key in [
            "basis",
            "criteria_sha256",
            "source_manifest_digest",
            "content_sha256",
            "toolchain",
            "rules",
            "candidate_archive_sha256",
            "delivered_archive_sha256",
            "result",
            "products",
        ] {
            let mut partial = good.clone();
            partial.as_object_mut().unwrap().remove(key);
            assert!(validate(&partial).is_err(), "{key}");
        }
        for (pointer, change) in [
            ("/rules", json!([{"rule":"R1","result":"passed"}])),
            ("/rules/3/result", json!("failed")),
            ("/rules/3/rule", json!("R1")),
            ("/content_sha256", json!("short")),
            ("/result/trial/passed", json!(false)),
            ("/result/trial/scenarios/1/status", json!("failed")),
            ("/result/trial/scenarios/1/checks/0/passed", json!(false)),
        ] {
            let mut altered = good.clone();
            *altered.pointer_mut(pointer).unwrap() = change;
            assert!(validate(&altered).is_err(), "{pointer}");
        }
    }

    #[test]
    fn a_version_one_receipt_stays_readable() {
        validate(&json!({"status":"issued","version":1,"criteria_sha256":"c",
            "source_manifest_digest":TREE,"candidate_archive_sha256":ARCHIVE,"delivered_archive_sha256":DELIVERED,
            "toolchain":{"sdk_version":"0.6.0","catalog_sha256":TREE,"runner_sha256":"r","host_sha256":TREE},
            "result":{"archive_sha256":ARCHIVE,"trial":{}},"products":{}}))
        .unwrap();
    }
}
