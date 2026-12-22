//! The state binding rule has a second implementation in the SDK
//! (`checkStateBindings` in sdk/domain/lib/package.mjs). Both judge the same table;
//! see sdk/domain/tests/state-bindings.test.mjs.
use devdesk_adapters::domain_packages::manifest_part_issues;
use serde_json::{Value, json};

#[test]
fn the_shared_state_binding_cases_get_the_same_verdict_as_the_sdk() {
    let table: Value = serde_json::from_str(include_str!(
        "../../../sdk/domain/tests/fixtures/state-bindings.json"
    ))
    .unwrap();
    for case in table["cases"].as_array().unwrap() {
        let mut op = json!({"effect": case["effect"], "kind": case["kind"], "target": case["target"], "fixed": {}});
        if let Some(reference) = case.get("type_ref") {
            op["fixed"]["type_ref"] = reference.clone();
        }
        let part = json!({"id": table["package"],
            "requires": {"rpc": ["query.domain.entity", "domain.entity.put"]},
            "services": [{"operations": {"op": op}}]});
        let issues = manifest_part_issues(&part);
        let refused = issues.iter().any(|issue| issue.contains("fixed.type_ref="));
        assert_eq!(
            !refused,
            case["design"] == true,
            "{}: {issues:?}",
            case["name"]
        );
    }
}
