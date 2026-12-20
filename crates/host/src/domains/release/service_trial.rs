//! The H1 plan describes observable operations. H2 checks evidence generated
//! by the isolated Host, never assertions supplied in the candidate archive.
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

fn normalize_schema(value: &Value, schema_node: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if !schema_node {
                    out.insert(k.clone(), normalize_schema(v, true));
                    continue;
                }
                if matches!(
                    k.as_str(),
                    "description" | "title" | "$comment" | "examples"
                ) {
                    continue;
                }
                let normalized = match k.as_str() {
                    "properties" | "patternProperties" | "$defs" | "definitions"
                    | "dependentSchemas" => normalize_schema(v, false),
                    "items"
                    | "additionalProperties"
                    | "contains"
                    | "not"
                    | "if"
                    | "then"
                    | "else"
                    | "propertyNames"
                    | "unevaluatedProperties"
                    | "unevaluatedItems" => normalize_schema(v, true),
                    "allOf" | "anyOf" | "oneOf" | "prefixItems" => match v {
                        Value::Array(items) => Value::Array(
                            items
                                .iter()
                                .map(|item| normalize_schema(item, true))
                                .collect(),
                        ),
                        other => other.clone(),
                    },
                    "required" => match v {
                        Value::Array(items) if items.iter().all(Value::is_string) => {
                            let mut names: Vec<_> = items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect();
                            names.sort();
                            Value::Array(names.into_iter().map(Value::String).collect())
                        }
                        other => other.clone(),
                    },
                    _ => v.clone(),
                };
                out.insert(k.clone(), normalized);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn schema_mismatch(spec: &Value, approved: &Value) -> Option<&'static str> {
    let fields = &approved["service_schema"];
    if spec["catalog"] == true {
        return Some("catalog");
    }
    if !spec["delegation_entry"].is_null() {
        return Some("delegation_entry");
    }
    if !same_set(&spec["modes"], &approved["delivery_modes"]) {
        return Some("modes");
    }
    if !spec["input_schema"].is_object() {
        return Some("input_schema");
    }
    if !spec["output_schema"].is_object() {
        return Some("output_schema");
    }
    if fields.is_object() {
        if normalize_schema(&fields["input_schema"], true)
            != normalize_schema(&spec["input_schema"], true)
        {
            return Some("input_schema");
        }
        if normalize_schema(&fields["output_schema"], true)
            != normalize_schema(&spec["output_schema"], true)
        {
            return Some("output_schema");
        }
    }
    if !same_set(&fields["materials"], &spec["materials"]) {
        return Some("materials");
    }
    if !same_set(&fields["dependencies"], &spec["dependencies"]) {
        return Some("dependencies");
    }
    if fields["operations"] != spec["operations"] {
        return Some("operations");
    }
    if fields["resources"] != spec["resources"] {
        return Some("resources");
    }
    if fields["min_files"].as_u64().unwrap_or(0) != spec["min_files"].as_u64().unwrap_or(0) {
        return Some("min_files");
    }
    if fields["max_files"].as_u64().unwrap_or(0) != spec["max_files"].as_u64().unwrap_or(0) {
        return Some("max_files");
    }
    None
}

pub(super) fn current(workspace: &Workspace, engine: &Engine, candidate: &Value) -> Result<()> {
    let reference: MaterialRef =
        serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
    require(
        reference.purpose == "package"
            && engine.store.project_id().as_ref() == Some(&reference.project_id),
        "候选制品或项目归属已变化",
    )?;
    let bytes = engine.read_material(&reference)?;
    reference.verify(&bytes)?;
    let packages = workspace.domain_packages()?;
    let review = packages.review(&bytes)?;
    require(
        review["review_digest"] == candidate["review_digest"]
            && review["signature"]["status"] == "trusted"
            && candidate["signature"] == "trusted"
            && review["package"]["id"] == candidate["domain"]
            && review["package"]["version"] == candidate["manifest"]["domain"]["version"],
        "受管候选的审批、签名信任或版本发生变化",
    )?;
    if let Some(previous) = candidate["baseline"]["active"]["digest"].as_str() {
        packages.check_release_successor(text(candidate, "domain")?, previous, &bytes)?;
    } else if candidate["baseline"]["pilot"].is_string() {
        crate::services::release::require_inactive_pilot(
            workspace,
            &candidate["baseline"],
            &candidate["plan"],
        )?;
    }
    Ok(())
}

pub(super) fn contract(manifest: &Value, definition: &Value, baseline: &Value) -> Result<()> {
    let plan = &definition["verification"];
    let id = text(plan, "service")?;
    let identity = |s: &Value| s["id"] == id && s["version"] == plan["version"];
    let signed = &definition["contract"];
    let page = matches!(signed["frontend"].as_str(), Some("internal" | "workbench"));
    let first_package = definition.get("extension").is_none();
    let old = baseline["impacts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|project| project["services"].as_array().into_iter().flatten())
        .collect::<Vec<_>>();
    require(
        same_set(&manifest["requires"]["rpc"], &signed["requires_rpc"])
            && manifest["services"].as_array().is_some_and(|items| {
                items.iter().all(|s| {
                    identity(s)
                        || old.iter().any(|prior| {
                            prior["service"] == s["id"] && prior["version"] == s["version"]
                        })
                })
            })
            && (!first_package
                || (manifest["has_ui"] == page
                    && manifest["businesses"]
                        .as_array()
                        .is_some_and(|items| items.len() == 1))),
        "候选增加了未授权的业务、页面或平台权限",
    )?;
    let mut mismatches: Vec<String> = Vec::new();
    if manifest["id"] != definition["blueprint"]["domain"] {
        mismatches.push("domain_id".into());
    }
    if !manifest["businesses"].as_array().is_some_and(|items| {
        items.iter().any(|b| {
            b["id"] == plan["business_id"]
                && b["entry"].is_string() == page
                && b["services"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(identity))
        })
    }) {
        mismatches.push("businesses".into());
    }
    match manifest["services"]
        .as_array()
        .and_then(|items| items.iter().find(|s| identity(s)))
    {
        None => mismatches.push("service_version".into()),
        Some(s) => {
            if !s["handler"].is_string() {
                mismatches.push("handler".into());
            }
            if s["internal"] == true {
                mismatches.push("internal".into());
            }
            if let Some(field) = schema_mismatch(s, signed) {
                mismatches.push(format!("service.{field}"));
            }
        }
    }
    let upgrade_ok = if definition.get("extension").is_some() {
        manifest["upgrade"]["digest"] == baseline["active"]["digest"]
            && manifest["upgrade"]["intent"] == definition["extension"]["intent"]
            && manifest["upgrade"]["business"] == plan["business_id"]
    } else {
        manifest["upgrade"].is_null()
    };
    if !upgrade_ok {
        mismatches.push("upgrade".into());
    }
    // Nothing was assembled and the refusal is deterministic: the delivered
    // package contradicts the signed plan, so the producing step must change.
    if !mismatches.is_empty() {
        return Err(err(
            devdesk_core::UPSTREAM_DEFECT_CODE,
            format!(
                "业务、服务版本、处理器、权限或输入输出与签署计划不符（差异项：{}）",
                mismatches.join("、")
            ),
        )
        .technical_not_applied());
    }
    for project in baseline["impacts"].as_array().into_iter().flatten() {
        for old in project["services"].as_array().into_iter().flatten() {
            if old["external"] == false {
                continue;
            }
            require(
                plan["cases"].as_array().is_some_and(|cases| {
                    cases.iter().any(|case| {
                        let entry = case.get("entry").unwrap_or(plan);
                        case["kind"] == "regression"
                            && entry["service"] == old["service"]
                            && entry["version"] == old["version"]
                    })
                }),
                "缺少既有服务的真实回归入口",
            )?;
        }
    }
    Ok(())
}

fn first_sample(plan: &Value, sample: &Value) -> bool {
    let first = &plan["first"];
    sample["kind"] == "positive"
        && sample.get("entry").is_none()
        && first["input"].is_object()
        && sample["input"] == first["input"]
        && first["file_sha256"].as_array().is_none_or(Vec::is_empty)
        && sample["files"].as_array().is_none_or(Vec::is_empty)
}

// Seal and verify the same fields, even when a digest was specified only
// on the first order or only on its matching public example.
pub(super) fn case_fields(
    plan: &Value,
    sample: &Value,
    row: &Value,
) -> Result<serde_json::Map<String, Value>> {
    let mut fields = sample["expected"]
        .as_object()
        .ok_or_else(|| err("invalid_params", "试装样例缺少预期"))?
        .clone();
    if first_sample(plan, sample) {
        let first = crate::services::release::first_fields(&plan["first"], &row["first_files"])?;
        for (key, value) in &fields {
            require(
                first.get(key).is_none_or(|expected| expected == value)
                    && (value.get("$sha256").is_none() || first.contains_key(key)),
                "公开正例与首单核验规则冲突或成品缺少首单取件依据",
            )?;
        }
        fields.extend(first);
    }
    Ok(fields)
}

/// Bind dynamic file references to downloaded bytes from the exact public
/// first-use example. A holdout, another service or an arbitrary output
/// field must never choose a file for an approval.
pub(super) fn first_files(definition: &Value, trial: &Value) -> Result<Value> {
    let plan = &definition["verification"];
    let first = &plan["first"];
    let schema = &definition["contract"]["service_schema"]["output_schema"];
    let mut files = Value::Null;
    for (i, row) in trial["cases"].as_array().into_iter().flatten().enumerate() {
        let Some(extra) = row.get("first_files") else {
            continue;
        };
        let sample = &plan["cases"][i];
        require(
            files.is_null()
                && extra.as_object().is_some_and(|m| !m.is_empty())
                && first_sample(plan, sample)
                && row["kind"] == "positive"
                && row["input"] == first["input"]
                && row["service"] == plan["service"]
                && row["version"] == plan["version"]
                && row["digest"] == trial["archive_sha256"]
                && row["status"] == "completed"
                && row["passed"] == true
                && row["operations"]
                    .as_array()
                    .is_some_and(|ops| ops.iter().any(|op| op == "service.file")),
            "动态文件必须由首单同输入的公开正例实际取件",
        )?;
        for (key, sha) in extra.as_object().into_iter().flatten() {
            require(
                sha.as_str().is_some_and(is_digest)
                    && first["expected"].get(key).is_none()
                    && sample["expected"]
                        .get(key)
                        .is_none_or(|v| v == &json!({"$sha256":sha}))
                    && schema["properties"].get(key).is_some()
                    && schema["required"]
                        .as_array()
                        .is_some_and(|fields| fields.iter().any(|f| f == key))
                    && row["actual"][key]["kind"] == "final"
                    && row["actual"][key]["sha256"] == *sha
                    && row["products"][key]["sha256"] == *sha,
                "首单动态文件需由已签输出契约声明为必填字段，并保留同摘要成品",
            )?;
        }
        files = extra.clone();
    }
    Ok(files)
}

pub(super) fn check(candidate: &Value, plan: &Value, trial: &Value) -> Result<()> {
    require(
        trial["kind"] == "service"
            && trial["service"] == plan["service"]
            && trial["version"] == plan["version"]
            && trial["business_id"] == plan["business_id"]
            && trial["project"].is_string()
            && trial["digest"] == candidate["archive"]["sha256"],
        "试装服务或版本不匹配",
    )?;
    let mut ids = std::collections::BTreeSet::new();
    for (row, case) in trial["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(plan["cases"].as_array().into_iter().flatten())
    {
        let entry = case.get("entry").unwrap_or(plan);
        let operations = row["operations"]
            .as_array()
            .ok_or_else(|| err("invalid_params", "缺少试装操作序列"))?;
        require(
            row["service"] == entry["service"]
                && row["version"] == entry["version"]
                && row["project"] == trial["project"]
                && row["input"] == case["input"]
                && row["expected"] == case["expected"]
                && row["digest"] == trial["digest"]
                && ids.insert(text(row, "request_id")?)
                && operations.iter().any(|op| op == "service.submit")
                && operations.iter().any(|op| op == "service.get"),
            "隔离试装请求未绑定本次输入、候选或服务",
        )?;
        if case["kind"] == "negative" {
            require(
                row["status"] == "failed"
                    && text(row, "reason")?.contains(text(case, "reason")?)
                    && row["actual"].is_null()
                    && row["products"].is_null(),
                "反例未按预期拒绝",
            )?;
        } else {
            let fields = case_fields(plan, case, row)?;
            require(
                row["status"] == "completed"
                    && fields.iter().all(|(key, value)| {
                        if let Some(sha) = value.get("$sha256") {
                            row["actual"][key]["sha256"] == *sha
                                && row["products"][key]["sha256"] == *sha
                                && operations.iter().any(|op| op == "service.file")
                        } else {
                            row["actual"].get(key) == Some(value)
                        }
                    }),
                "试装实际结果、下载或独立预期不一致",
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_and_public_sample_share_the_download_contract() -> Result<()> {
        let mut case = json!({"kind":"positive","input":{"batch":7},"expected":{"n":1}});
        let mut plan = json!({"first":{"input":{"batch":7},"expected":{"n":1}}});
        let result = json!({"$sha256":"full"});
        let extra = json!({"first_files":{"file":"full"}});
        let fields = |plan: &Value, case: &Value, row: &Value| case_fields(plan, case, row);
        assert_eq!(fields(&plan, &case, &extra)?["file"], result);
        case["expected"]["file"] = result.clone();
        assert!(fields(&plan, &case, &Value::Null).is_err());
        assert_eq!(fields(&plan, &case, &extra)?["file"], result);
        plan["first"]["expected"]["file"] = result.clone();
        assert!(fields(&plan, &case, &extra).is_err());
        assert_eq!(fields(&plan, &case, &Value::Null)?["file"], result);
        case["expected"] = json!({"n":1});
        assert_eq!(fields(&plan, &case, &Value::Null)?["file"], result);
        case["expected"]["n"] = json!(2);
        assert!(fields(&plan, &case, &Value::Null).is_err());
        case["kind"] = json!("holdout");
        assert!(!fields(&plan, &case, &Value::Null)?.contains_key("file"));
        Ok(())
    }

    #[test]
    fn dynamic_file_proof_requires_an_exact_public_trial_and_declared_field() -> Result<()> {
        let sha = "f".repeat(64);
        let mut def = json!({"contract":{"service_schema":{"output_schema":{"properties":{"result":{"type":"string"}},"required":["result"]}}},
            "verification":{"service":"demo.run","version":1,"first":{"input":{"n":1},"expected":{"n":1}},
            "cases":[{"kind":"positive","input":{"n":1},"expected":{"n":1}}]}});
        let trial = json!({"archive_sha256":"archive","cases":[{"input":{"n":1},"kind":"positive",
            "service":"demo.run","version":1,"digest":"archive","status":"completed","passed":true,
            "first_files":{"result":sha},"actual":{"result":{"kind":"final","sha256":sha}},
            "products":{"result":{"sha256":sha}},"operations":["service.file"]}]});
        assert_eq!(first_files(&def, &trial)?, json!({"result":sha}));
        for (path, bad) in [
            ("/kind", json!("holdout")),
            ("/digest", json!("old")),
            ("/input", json!({"n":2})),
            ("/operations", json!([])),
            ("/products", json!({})),
            ("/actual/result/kind", json!("intermediate")),
            ("/service", json!("demo.other")),
            ("/actual/result/sha256", json!("other")),
        ] {
            let mut changed = trial.clone();
            *changed["cases"][0].pointer_mut(path).unwrap() = bad;
            assert!(first_files(&def, &changed).is_err(), "{path}");
        }
        def["verification"]["first"]["expected"]["result"] = json!({"$sha256":"original"});
        assert!(first_files(&def, &trial).is_err());
        def["verification"]["first"]["expected"] = json!({"n":1});
        def["contract"]["service_schema"]["output_schema"]["required"] = json!([]);
        assert!(first_files(&def, &trial).is_err());
        Ok(())
    }

    #[test]
    fn managed_service_h1_rejects_contract_permission_and_frontend_drift() -> Result<()> {
        let schema = json!({"input_schema":{"type":"object"},"output_schema":{"type":"object"}});
        let definition = json!({"blueprint":{"domain":"records"},"verification":{"kind":"service","business_id":"record",
            "service":"records.register","version":1},"contract":{"frontend":"external","delivery_modes":["none"],
                "service_schema":schema,"requires_rpc":[]}});
        let approved = json!({"id":"records","has_ui":false,"businesses":[{"id":"record","services":[{"id":"records.register","version":1}]}],
            "services":[{"id":"records.register","version":1,"modes":["none"],"handler":"records.run",
                "input_schema":schema["input_schema"],"output_schema":schema["output_schema"]}],"requires":{"rpc":[]}});
        contract(&approved, &definition, &Value::Null)?;
        // Non-behavioral JSON Schema annotations (description/title) must not block semantically identical schemas,
        // while fields literally named "title"/"description" inside properties remain strictly enforced.
        let mut annotated = approved.clone();
        annotated["services"][0]["output_schema"]["properties"]["rows"] = json!({
            "type": "array",
            "description": "补充文档说明不应导致语义一致的 schema 被拒",
            "items": { "type": "string" }
        });
        let mut annotated_def = definition.clone();
        annotated_def["contract"]["service_schema"]["output_schema"]["properties"]["rows"] = json!({
            "type": "array",
            "items": { "type": "string" }
        });
        contract(&annotated, &annotated_def, &Value::Null)?;
        let mut extra_title_prop = annotated.clone();
        extra_title_prop["services"][0]["output_schema"]["properties"]["title"] =
            json!({ "type": "string" });
        assert!(contract(&extra_title_prop, &annotated_def, &Value::Null).is_err());
        for (pointer, patch) in [
            ("/services/0/input_schema", json!({"type":"string"})),
            ("/services/0/modes", json!(["none", "interactive"])),
            ("/services/0/version", json!(2)),
            ("/requires/rpc", json!(["domain.entity.put"])),
            ("/businesses/0/id", json!("other")),
            ("/has_ui", json!(true)),
        ] {
            let mut candidate = approved.clone();
            *candidate.pointer_mut(pointer).unwrap() = patch;
            assert!(
                contract(&candidate, &definition, &Value::Null).is_err(),
                "{pointer}"
            );
        }
        for (key, extra) in [
            ("max_files", json!(20)),
            ("materials", json!(["recognize"])),
            ("catalog", json!(true)),
            ("resources", json!({"private":{}})),
            (
                "dependencies",
                json!([{"service":"other.call","version":1}]),
            ),
        ] {
            let mut candidate = approved.clone();
            candidate["services"][0][key] = extra;
            assert!(
                contract(&candidate, &definition, &Value::Null).is_err(),
                "{key}"
            );
        }
        Ok(())
    }

    #[test]
    fn managed_service_rejects_mismatched_or_replayed_trial_evidence() -> Result<()> {
        let candidate = json!({"archive":{"sha256":"zip"}});
        let plan = json!({"service":"demo.echo","version":1,"business_id":"demo",
            "cases":[{"kind":"positive","input":{"in":1},"expected":{"out":1}},
                {"kind":"holdout","input":{"in":2},"expected":{"out":2}}]});
        let rows=(1..=2).map(|i|json!({"request_id":format!("r{i}"),"digest":"zip","project":"isolated",
            "service":"demo.echo","version":1,"status":"completed","input":{"in":i},"expected":{"out":i},
            "actual":{"out":i},"operations":["service.submit","service.get"]})).collect::<Vec<_>>();
        let trial = json!({"kind":"service","service":"demo.echo","version":1,"business_id":"demo",
            "digest":"zip","project":"isolated","cases":rows});
        check(&candidate, &plan, &trial)?;
        for (path, value) in [
            ("/digest", json!("other")),
            ("/cases/0/project", json!("another")),
            ("/cases/0/operations", json!(["worker.invoke"])),
            ("/cases/1/request_id", json!("r1")),
            ("/cases/1/actual/out", json!(3)),
            ("/cases/1/expected/out", json!(1)),
        ] {
            let mut changed = trial.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(check(&candidate, &plan, &changed).is_err(), "{path}");
        }
        Ok(())
    }
}
