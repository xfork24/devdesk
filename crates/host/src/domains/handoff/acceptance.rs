//! The acceptance criteria of a package delegation. They are part of the
//! request: the Host states them from the signed contract, once, in the frozen
//! inputs the developer receives with the requirement description, and the
//! implementing side checks the candidate against exactly that statement.
//! The delegating side checks the built package against the same signed
//! contract in `release/service_trial.rs` (rules in
//! `docs/design/service-package-acceptance.md`); neither adds a rule the
//! document does not state, and the two do not share code.
use super::*;

fn same_set(actual: &Value, expected: &Value) -> bool {
    let values = |v: &Value| {
        v.as_array()
            .into_iter()
            .flatten()
            .map(configuration_hash)
            .collect::<std::collections::BTreeSet<_>>()
    };
    values(actual) == values(expected)
}

/// Descriptions, titles, comments, examples and the order of `required` do not
/// change what a schema accepts, so they are not compared.
fn normalize(value: &Value, schema_node: bool) -> Value {
    let Value::Object(map) = value else {
        return value.clone();
    };
    let mut out = serde_json::Map::new();
    for (key, item) in map {
        if !schema_node {
            out.insert(key.clone(), normalize(item, true));
            continue;
        }
        if matches!(
            key.as_str(),
            "description" | "title" | "$comment" | "examples"
        ) {
            continue;
        }
        let normalized = match key.as_str() {
            "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas" => {
                normalize(item, false)
            }
            "items"
            | "additionalProperties"
            | "contains"
            | "not"
            | "if"
            | "then"
            | "else"
            | "propertyNames"
            | "unevaluatedProperties"
            | "unevaluatedItems" => normalize(item, true),
            "allOf" | "anyOf" | "oneOf" | "prefixItems" => match item {
                Value::Array(items) => {
                    Value::Array(items.iter().map(|i| normalize(i, true)).collect())
                }
                other => other.clone(),
            },
            "required" => match item {
                Value::Array(names) if names.iter().all(Value::is_string) => {
                    let mut sorted: Vec<_> = names.iter().filter_map(Value::as_str).collect();
                    sorted.sort_unstable();
                    json!(sorted)
                }
                other => other.clone(),
            },
            _ => item.clone(),
        };
        out.insert(key.clone(), normalized);
    }
    Value::Object(out)
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// The criteria stored with the request when it was made. The Host wrote them
/// once from the signed contract; nothing here recomputes or changes them.
pub(super) fn criteria(ticket: &Value) -> Result<&Value> {
    let stored = &ticket["source_basis"]["acceptance_criteria"];
    require(stored.is_object(), "委托缺少验收标准，请重新发起委托")?;
    Ok(stored)
}

/// The criteria as the developer reads them: a case's files are named by
/// `name` and `sha256`; their content stays with the contract for the trial.
pub(super) fn stated(ticket: &Value) -> Result<Value> {
    let mut stated = criteria(ticket)?.clone();
    let strip = |files: &mut Value| {
        for file in files.as_array_mut().into_iter().flatten() {
            if let Some(object) = file.as_object_mut() {
                object.remove("content_base64");
            }
        }
    };
    if let Some(cases) = stated["verification"]["cases"].as_array_mut() {
        for case in cases {
            strip(&mut case["files"]);
        }
    }
    strip(&mut stated["verification"]["first"]["files"]);
    Ok(stated)
}

/// The registered delivery rule a differing field belongs to.
fn rule_of(field: &str) -> &'static str {
    match field.split_once(':').map_or(field, |(name, _)| name) {
        "domain_id" => "R1",
        "service_version" | "handler" | "internal" => "R2",
        "service.modes" => "R3",
        "businesses" => "R4",
        "service.input_schema" | "service.output_schema" => "R5",
        "requires_rpc" => "R7",
        "has_ui" | "business_count" | "unauthorized_services" => "R8",
        "unchanged_services" => "R10",
        "package_title" | "service.title" => "R11",
        _ => "R6",
    }
}

/// Where the candidate differs from the criteria: the rule and the field.
/// Empty means it meets them.
pub(super) fn refusals(ticket: &Value, manifest: &Value) -> Result<Vec<String>> {
    Ok(differences(criteria(ticket)?, manifest)
        .into_iter()
        .map(|field| format!("[{}] {field}", rule_of(&field)))
        .collect())
}

/// What a receipt states for a candidate that was compared with `ticket` and
/// passed its public cases: every delivery rule, and whether these criteria use
/// it. The quality policy judges the hold-out run of the delegating side and is
/// no delivery rule, so it is not listed.
pub(super) fn passed_rules(ticket: &Value, manifest: &Value) -> Result<Value> {
    let want = criteria(ticket)?;
    require(
        differences(want, manifest).is_empty(),
        "候选没有通过全部交付规则，不能出具验收回执",
    )?;
    let applies = |rule: &str| match rule {
        "R8" => want["first_package"].is_object(),
        "R9" => want["verification"].is_object(),
        "R10" => want["unchanged_services"].is_object(),
        "R11" => want["naming"].is_object(),
        _ => true,
    };
    Ok(json!(
        RULES
            .iter()
            .map(|rule| json!({"rule": rule,
                "result": if applies(rule) { "passed" } else { "not_applicable" }}))
            .collect::<Vec<_>>()
    ))
}

/// The delivery rules a receipt answers, in order.
pub(in crate::domains) const RULES: [&str; 11] = [
    "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10", "R11",
];

fn differences(want: &Value, manifest: &Value) -> Vec<String> {
    let service_want = &want["service"];
    let declared =
        |s: &Value| s["id"] == service_want["id"] && s["version"] == service_want["version"];
    let mut found: Vec<String> = Vec::new();
    if manifest["id"] != want["package_id"] {
        found.push("domain_id".into());
    }
    if !same_set(&manifest["requires"]["rpc"], &want["requires_rpc"]) {
        found.push("requires_rpc".into());
    }
    let entry_required = want["business"]["entry"] == "required";
    if !manifest["businesses"].as_array().is_some_and(|items| {
        items.iter().any(|b| {
            b["id"] == want["business"]["id"]
                && b["entry"].is_string() == entry_required
                && b["services"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(declared))
        })
    }) {
        found.push("businesses".into());
    }
    if let Some(first) = want.get("first_package") {
        if manifest["has_ui"] != first["has_ui"] {
            found.push("has_ui".into());
        }
        if manifest["businesses"].as_array().map(Vec::len)
            != first["businesses"].as_u64().map(|n| n as usize)
        {
            found.push("business_count".into());
        }
        if manifest["services"]
            .as_array()
            .is_none_or(|items| !items.iter().all(declared))
        {
            found.push("unauthorized_services".into());
        }
    }
    found.extend(crate::domains::release::acceptance_criteria::naming_mismatches(manifest, want));
    let Some(service) = manifest["services"]
        .as_array()
        .and_then(|items| items.iter().find(|s| declared(s)))
    else {
        found.push("service_version".into());
        return found;
    };
    if !service["handler"].is_string() {
        found.push("handler".into());
    }
    if service["internal"] == true {
        found.push("internal".into());
    }
    let mut differ = |field: &str, different: bool| {
        if different {
            found.push(format!("service.{field}"));
        }
    };
    differ(
        "modes",
        !same_set(&service["modes"], &service_want["modes"]),
    );
    for field in ["input_schema", "output_schema"] {
        let signed_schema = &service_want[field];
        differ(
            field,
            signed_schema.is_object()
                && normalize(signed_schema, true) != normalize(&service[field], true),
        );
    }
    differ(
        "materials",
        !same_set(&service_want["materials"], &service["materials"]),
    );
    differ(
        "dependencies",
        !same_set(&service_want["dependencies"], &service["dependencies"]),
    );
    differ(
        "operations",
        !crate::domains::release::acceptance_criteria::operations_match(manifest, want, service),
    );
    differ(
        "resources",
        service_want["resources"] != service["resources"],
    );
    differ(
        "min_files",
        count(&service_want["min_files"]) != count(&service["min_files"]),
    );
    differ(
        "max_files",
        count(&service_want["max_files"]) != count(&service["max_files"]),
    );
    found.extend(unchanged_services(want, manifest));
    found
}

/// R10: every baseline service other than the changed one is still there with
/// the same contract, and — when it ran from its own module — the same code.
/// `manifest.baseline_service_digests` is read by the caller from the baseline
/// archive the criteria name.
fn unchanged_services(want: &Value, manifest: &Value) -> Vec<String> {
    let Some(rule) = want.get("unchanged_services") else {
        return Vec::new();
    };
    let changed = rule["changed"].as_array().cloned().unwrap_or_default();
    let candidate = &manifest["service_digests"];
    let mut found = Vec::new();
    for (key, old) in manifest["baseline_service_digests"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let id = key.rsplit_once(':').map_or(key.as_str(), |(id, _)| id);
        if changed.iter().any(|c| c == id) {
            continue;
        }
        let new = &candidate[key];
        let own_module = old["entry"]
            .as_str()
            .is_some_and(|e| e.starts_with("services/"));
        if new.is_null()
            || new["contract_sha256"] != old["contract_sha256"]
            || (own_module
                && (new["entry"] != old["entry"] || new["code_sha256"] != old["code_sha256"]))
        {
            found.push(format!("unchanged_services:{key}"));
        }
    }
    found
}

/// The acceptance tests stored in the delegation contract, as the SDK trial
/// runner takes them. `None` when the contract states no tests.
pub(super) fn tests_request(
    ticket: &Value,
    archive: &std::path::Path,
    host: &std::path::Path,
) -> Result<Option<Value>> {
    let want = criteria(ticket)?;
    let tests = &want["verification"];
    if !tests.is_object() {
        return Ok(None);
    }
    Ok(Some(
        json!({"archive": archive, "capture": true, "host": host,
        "domain": want["package_id"], "verification": tests}),
    ))
}

/// The verdict of a trial run: every stored case passed, or the reason it did not.
pub(super) fn tests_verdict(reply: &Value) -> Result<Value> {
    if reply["ok"] != true {
        // Keep the trial's own words and the field it names, so the rework that
        // follows sees exactly what failed.
        return Err(err(
            "invalid_params",
            format!(
                "候选未通过委托契约中的验收用例：{}。按 facts.acceptance_criteria.verification 逐条修正后重新提交",
                reply["error"]["message"]
                    .as_str()
                    .or_else(|| reply["error"].as_str())
                    .unwrap_or("试装失败")
            ),
        )
        .with_context(
            "acceptance_case",
            json!({"location":reply["error"]["location"],"code":reply["error"]["code"]}),
        ));
    }
    let trial = &reply["result"]["trial"];
    let cases = trial["cases"].as_array().map(Vec::len).unwrap_or(0);
    require(
        trial["passed"] == true
            && trial["cases"]
                .as_array()
                .is_some_and(|rows| rows.iter().all(|row| row["passed"] == true)),
        "候选未通过委托契约中的验收用例",
    )?;
    let mut verdict = json!({"passed": true, "cases": cases, "archive_sha256": reply["result"]["archive_sha256"]});
    let receipts: Vec<_> = trial["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            c.get("recognition").is_some()
                || c.get("workbooks").is_some()
                || c.get("interactions").is_some()
        })
        .map(|c| {
            json!({"request_id":c["request_id"],"kind":c["kind"],"recognition":c["recognition"],
        "interactions":c["interactions"],"workbooks":c["workbooks"],"restart_verified":c["restart_verified"]})
        })
        .collect();
    if !receipts.is_empty() {
        verdict["receipts"] = json!(receipts);
    }
    Ok(verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The delegating side runs the same table in `release/service_trial.rs`.
    /// Each case is a delegation contract (stored criteria) and a candidate.
    #[test]
    fn the_shared_acceptance_cases_get_the_same_verdict() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../package_acceptance_cases.json")).unwrap();
        for case in cases {
            let ticket = json!({"source_basis":{"acceptance_criteria":case["criteria"]}});
            let refused = refusals(&ticket, &case["manifest"]).unwrap();
            assert_eq!(
                refused.is_empty(),
                case["accept"] == true,
                "{}: {refused:?}",
                case["name"]
            );
        }
    }

    #[test]
    fn a_refusal_names_its_rule_and_a_receipt_answers_every_rule() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../package_acceptance_cases.json")).unwrap();
        let accepted = cases.iter().find(|c| c["accept"] == true).unwrap();
        let ticket = json!({"source_basis":{"acceptance_criteria":accepted["criteria"]}});
        let rules = passed_rules(&ticket, &accepted["manifest"]).unwrap();
        assert_eq!(rules.as_array().unwrap().len(), RULES.len());
        for (row, rule) in rules.as_array().unwrap().iter().zip(RULES) {
            assert_eq!(row["rule"], rule);
        }
        assert_eq!(rules[0]["result"], "passed");
        let mut policed = ticket.clone();
        policed["source_basis"]["acceptance_criteria"]["quality_policy"] = json!({"min_samples":3});
        assert_eq!(
            passed_rules(&policed, &accepted["manifest"]).unwrap(),
            rules
        );
        let mut manifest = accepted["manifest"].clone();
        manifest["id"] = json!("another");
        assert!(
            refusals(&ticket, &manifest)
                .unwrap()
                .contains(&"[R1] domain_id".to_owned())
        );
        assert!(passed_rules(&ticket, &manifest).is_err());
        for (field, rule) in [
            ("service.modes", "R3"),
            ("service.output_schema", "R5"),
            ("service.max_files", "R6"),
            ("unchanged_services:demo.other:1", "R10"),
        ] {
            assert_eq!(rule_of(field), rule);
        }
    }

    #[test]
    fn a_request_without_stored_criteria_is_refused_not_guessed() {
        let ticket = json!({"request":{"request_key":"demo"},"source_basis":{"contract":{}}});
        assert!(refusals(&ticket, &json!({})).is_err());
    }

    #[test]
    fn the_stored_tests_are_run_and_any_failure_refuses_the_candidate() {
        let ticket = json!({"source_basis":{"acceptance_criteria":{"package_id":"demo",
            "verification":{"kind":"service","service":"demo.s","version":1,"business_id":"b",
                "cases":[{"kind":"negative","input":{},"expected":{},"reason":"请至少上传一张"}]}}}});
        let request = tests_request(
            &ticket,
            std::path::Path::new("/tmp/p.zip"),
            std::path::Path::new("/bin/host"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            request["verification"]["cases"][0]["reason"],
            "请至少上传一张"
        );
        assert_eq!(request["domain"], "demo");
        let failed =
            tests_verdict(&json!({"ok":false,"error":{"message":"反例未按约定拒绝"}})).unwrap_err();
        assert!(failed.message.contains("反例未按约定拒绝"));
        let passed = json!({"ok":true,"result":{"archive_sha256":"z","trial":{"passed":true,"cases":[{"passed":true}]}}});
        assert_eq!(tests_verdict(&passed).unwrap()["cases"], 1);
        let mut evidenced = passed.clone();
        evidenced["result"]["trial"]["cases"][0] = json!({
            "passed":true,"request_id":"trial","recognition":[{"engines":[{"model":"local"}]}],
            "actual":{"rows":["private"]},"restart_verified":true,
            "workbooks":[{"stage":"final","verified_header_cells":3}]
        });
        let summary = tests_verdict(&evidenced).unwrap();
        assert_eq!(summary["receipts"][0]["restart_verified"], true);
        assert_eq!(
            summary["receipts"][0]["workbooks"][0]["verified_header_cells"],
            3
        );
        assert!(!summary.to_string().contains("private"));
        let without = json!({"source_basis":{"acceptance_criteria":{"package_id":"demo"}}});
        assert!(
            tests_request(
                &without,
                std::path::Path::new("/tmp/p.zip"),
                std::path::Path::new("/h")
            )
            .unwrap()
            .is_none()
        );
    }
}
