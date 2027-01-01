//! The H1 plan describes observable operations. H2 checks evidence generated
//! by the isolated Host, never assertions supplied in the candidate archive.
use super::rules::Rule;
use super::*;
use devdesk_adapters::local_ocr::chosen_engines;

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

/// The service block against the service the acceptance criteria state.
fn schema_mismatch(
    spec: &Value,
    want: &Value,
    manifest: &Value,
    criteria: &Value,
) -> Option<&'static str> {
    if !same_set(&spec["modes"], &want["modes"]) {
        return Some("modes");
    }
    for field in ["input_schema", "output_schema"] {
        if want[field].is_object()
            && normalize_schema(&want[field], true) != normalize_schema(&spec[field], true)
        {
            return Some(field);
        }
    }
    if !same_set(&want["materials"], &spec["materials"]) {
        return Some("materials");
    }
    if chosen_engines(want) != chosen_engines(spec) {
        return Some("ocr");
    }
    if !same_set(&want["dependencies"], &spec["dependencies"]) {
        return Some("dependencies");
    }
    if !super::acceptance_criteria::operations_match(manifest, criteria, spec) {
        return Some("operations");
    }
    if want["resources"] != spec["resources"] {
        return Some("resources");
    }
    if !super::acceptance_criteria::hints_match(&want["ui"], &spec["ui"]) {
        return Some("ui");
    }
    if want["min_files"].as_u64().unwrap_or(0) != spec["min_files"].as_u64().unwrap_or(0) {
        return Some("min_files");
    }
    if want["max_files"].as_u64().unwrap_or(0) != spec["max_files"].as_u64().unwrap_or(0) {
        return Some("max_files");
    }
    None
}

/// The candidate's archive is still signed by a trusted key and grants what was
/// reviewed. A comparison: the review itself is cached per trust store.
pub(super) fn trusted_now(workspace: &Workspace, engine: &Engine, candidate: &Value) -> Result<()> {
    let reference: MaterialRef =
        serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
    require(
        reference.purpose == "package"
            && engine.store.project_id().as_ref() == Some(&reference.project_id),
        "候选制品或项目归属已变化",
    )?;
    let review = super::review_cache::review(workspace, &reference.sha256, || {
        engine.read_material(&reference)
    })?;
    require(
        review["review_digest"] == candidate["review_digest"]
            && review["signature"]["status"] == "trusted"
            && candidate["signature"] == "trusted"
            && review["package"]["id"] == candidate["domain"]
            && review["package"]["version"] == candidate["manifest"]["domain"]["version"],
        "受管候选的审批、签名信任或版本发生变化",
    )
}

pub(super) fn current(workspace: &Workspace, engine: &Engine, candidate: &Value) -> Result<()> {
    trusted_now(workspace, engine, candidate)?;
    let reference: MaterialRef =
        serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
    let bytes = engine.read_material(&reference)?;
    reference.verify(&bytes)?;
    let packages = workspace.domain_packages()?;
    if let Some(previous) = candidate["baseline"]["active"]["digest"].as_str() {
        packages.check_release_successor(text(candidate, "domain")?, previous, &bytes)?;
    }
    pilot_idle(workspace, candidate)
}

/// A pilot project kept from a rolled-back release is taken over only while
/// nobody uses it, which can change until the release starts.
pub(super) fn pilot_idle(workspace: &Workspace, candidate: &Value) -> Result<()> {
    let baseline = &candidate["baseline"];
    if baseline["active"]["digest"].is_string() || !baseline["pilot"].is_string() {
        return Ok(());
    }
    crate::services::release::require_inactive_pilot(workspace, baseline, &candidate["plan"])
}

/// Checks the built package against the acceptance criteria stored with the
/// delivery, and against nothing else.
pub(super) fn contract(manifest: &Value, want: &Value) -> Result<()> {
    let service_want = &want["service"];
    let identity =
        |s: &Value| s["id"] == service_want["id"] && s["version"] == service_want["version"];
    let entry_required = want["business"]["entry"] == "required";
    let mut mismatches: Vec<String> = Vec::new();
    let mut differ = |rule: Rule, part: &str| mismatches.push(rule.issue(part));
    if manifest["id"] != want["package_id"] {
        differ(Rule::R1, "domain_id");
    }
    if !same_set(&manifest["requires"]["rpc"], &want["requires_rpc"]) {
        differ(Rule::R7, "requires_rpc");
    }
    if !same_set(
        &manifest["requires"]["extensions"],
        &want["requires_extensions"],
    ) {
        differ(Rule::R7, "requires_extensions");
    }
    if !manifest["businesses"].as_array().is_some_and(|items| {
        items.iter().any(|b| {
            b["id"] == want["business"]["id"]
                && b["entry"].is_string() == entry_required
                && b["services"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(identity))
        })
    }) {
        differ(Rule::R4, "businesses");
    }
    if let Some(first) = want.get("first_package") {
        if manifest["has_ui"] != first["has_ui"] {
            differ(Rule::R8, "has_ui");
        }
        if manifest["businesses"]
            .as_array()
            .map(|items| items.len() as u64)
            != first["businesses"].as_u64()
        {
            differ(Rule::R8, "business_count");
        }
        if manifest["services"]
            .as_array()
            .is_none_or(|items| !items.iter().all(identity))
        {
            differ(Rule::R8, "unauthorized_services");
        }
    }
    match manifest["services"]
        .as_array()
        .and_then(|items| items.iter().find(|s| identity(s)))
    {
        None => differ(Rule::R2, "service_version"),
        Some(s) => {
            if !s["handler"].is_string() {
                differ(Rule::R2, "handler");
            }
            if s["internal"] == true {
                differ(Rule::R2, "internal");
            }
            if let Some(field) = schema_mismatch(s, service_want, manifest, want) {
                let rule = match field {
                    "modes" => Rule::R3,
                    "input_schema" | "output_schema" => Rule::R5,
                    _ => Rule::R6,
                };
                differ(rule, &format!("service.{field}"));
            }
        }
    }
    mismatches.extend(
        changed_untouched(manifest, want)
            .iter()
            .map(|part| Rule::R10.issue(part)),
    );
    mismatches.extend(
        super::acceptance_criteria::naming_mismatches(manifest, want)
            .iter()
            .map(|part| Rule::R11.issue(part)),
    );
    // Nothing was assembled and the refusal is deterministic: the delivered
    // package contradicts its acceptance criteria, so the producing step must change.
    if !mismatches.is_empty() {
        return Err(err(
            devdesk_core::UPSTREAM_DEFECT_CODE,
            format!("交付包与验收标准不符（差异项：{}）", mismatches.join("、")),
        )
        .technical_not_applied());
    }
    Ok(())
}

/// R10, checked on this side: each baseline service the delegation did not
/// change must be delivered with its contract unchanged and, if it had a module
/// of its own (`services/...`), the same module bytes. The caller puts the
/// baseline's digests, read from the archive the criteria name, into
/// `manifest.baseline_service_digests`.
fn changed_untouched(manifest: &Value, want: &Value) -> Vec<String> {
    let Some(rule) = want.get("unchanged_services") else {
        return Vec::new();
    };
    let changed: Vec<&str> = rule["changed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let baseline = manifest["baseline_service_digests"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    baseline
        .iter()
        .filter(|(key, _)| {
            let id = key.split(':').next().unwrap_or_default();
            !changed.contains(&id)
        })
        .filter(|(key, before)| {
            let after = &manifest["service_digests"][key.as_str()];
            let separate = before["entry"]
                .as_str()
                .is_some_and(|path| path.starts_with("services/"));
            after.is_null()
                || after["contract_sha256"] != before["contract_sha256"]
                || (separate
                    && (after["code_sha256"] != before["code_sha256"]
                        || after["entry"] != before["entry"]))
        })
        .map(|(key, _)| format!("unchanged_services:{key}"))
        .collect()
}

fn first_sample(plan: &Value, sample: &Value) -> bool {
    let first = &plan["first"];
    super::case_files::same_first(first, sample)
        && super::case_files::uploads(first).is_some_and(|files| files.is_empty())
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

/// A bound workbook keeps its signed cell expectation and its separately
/// downloaded file fact. Use the latter when sealing bytes or comparing hashes.
pub(super) fn workbook_product<'a>(row: &'a Value, field: &str) -> &'a Value {
    &row["workbook_products"][field]
}

pub(super) fn bound_workbooks(
    plan: &Value,
    trial: &Value,
    sealed: bool,
) -> Result<serde_json::Map<String, Value>> {
    let first = &plan["first"];
    let check = |field: &str, source: &Value| -> Result<Option<Value>> {
        let error = |why: &str| Rule::E4.issue(format!("H2 工作簿 {field} {why}"));
        let index = source["case_index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| err("invalid_params", error("正例引用无效，请重新绑定")))?;
        let row = &trial["cases"][index];
        let sample = &plan["cases"][index];
        let product = workbook_product(row, field);
        let sha = &product["sha256"];
        let uploads = super::case_files::uploads(first).unwrap_or_default();
        Rule::E4.require(
            !uploads.is_empty()
                && super::case_files::same_first(first, sample)
                && source["service"] == plan["service"]
                && source["version"] == plan["version"]
                && row["service"] == source["service"]
                && row["version"] == source["version"]
                && row["input"] == first["input"]
                && row["digest"] == trial["archive_sha256"]
                && row["project"] == trial["project"]
                && row["kind"] == "positive"
                && row["status"] == "completed"
                && row["passed"] == true
                && row["request_id"].as_str().is_some_and(|id| !id.is_empty())
                && row["input_sha256"] == json!(uploads.iter().map(|f| f.2).collect::<Vec<_>>())
                && row["operations"]
                    .as_array()
                    .is_some_and(|ops| ops.iter().any(|op| op == "service.file"))
                && sample["expected"][field]["$workbook"].is_object()
                && row["actual"][field] == sample["expected"][field]
                && product["kind"] == "final"
                && product["file_id"].as_str().is_some_and(|id| !id.is_empty())
                && product["revision"]
                    .as_u64()
                    .is_some_and(|revision| revision > 0)
                && sha.as_str().is_some_and(is_digest)
                && (!sealed || row["products"][field]["sha256"] == *sha)
                && row["workbooks"].as_array().is_some_and(|workbooks| {
                    workbooks.iter().any(|book| {
                        book["field"] == field
                            && book["basis"] == "signed"
                            && book["sha256"] == *sha
                            && book["verified_cells"]
                                .as_u64()
                                .is_some_and(|count| count > 0)
                    })
                }),
            format!(
                "工作簿 {field} 缺少相符的 H2 正例、上传原件、逐格核对或下载封存凭据，请重新绑定或补取"
            ),
        )?;
        match source["kind"].as_str() {
            Some("generated") => Rule::E4.require(
                first["expected"][field]["$sha256"] == *sha
                    && row["first_files"].get(field).is_none(),
                format!("H2 工作簿 {field} 下载件摘要与签署不同，请核对实际文件和生成来源"),
            )?,
            Some("trial") => {
                Rule::E4.require(
                    first["expected"].get(field).is_none() && row["first_files"][field] == *sha,
                    format!("H2 工作簿 {field} 缺少同字段动态摘要，请补取"),
                )?;
                return Ok(Some(sha.clone()));
            }
            _ => return Err(err("invalid_params", error("来源类型无效"))),
        }
        Ok(None)
    };
    let mut dynamic = serde_json::Map::new();
    let mut errors = Vec::new();
    for (field, source) in first["workbook_sources"].as_object().into_iter().flatten() {
        match check(field, source) {
            Ok(Some(sha)) => {
                dynamic.insert(field.clone(), sha);
            }
            Ok(None) => {}
            Err(error) => errors.push(error.message),
        }
    }
    require(errors.is_empty(), errors.join("；"))?;
    Ok(dynamic)
}

/// Bind dynamic file references to downloaded bytes from the exact public
/// first-use example. A holdout, another service or an arbitrary output
/// field must never choose a file for an approval.
pub(super) fn first_files(definition: &Value, trial: &Value) -> Result<Value> {
    let plan = &definition["verification"];
    let first = &plan["first"];
    let schema = &definition["contract"]["service_schema"]["output_schema"];
    let mut dynamic = bound_workbooks(plan, trial, true)?;
    let mut files = Value::Null;
    for (i, row) in trial["cases"].as_array().into_iter().flatten().enumerate() {
        let Some(extra) = row.get("first_files") else {
            continue;
        };
        let sample = &plan["cases"][i];
        let extra = extra
            .as_object()
            .ok_or_else(|| err("invalid_params", "首单动态成品须按字段记录"))?;
        let legacy: serde_json::Map<_, _> = extra
            .iter()
            .filter(|(field, _)| {
                let source = &first["workbook_sources"][*field];
                source["kind"] != "trial" || source["case_index"].as_u64() != Some(i as u64)
            })
            .map(|(field, sha)| (field.clone(), sha.clone()))
            .collect();
        if legacy.is_empty() && !extra.is_empty() {
            continue;
        }
        Rule::E4.require(
            files.is_null()
                && !legacy.is_empty()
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
        for (key, sha) in &legacy {
            Rule::E4.require(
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
        files = json!(legacy);
    }
    if dynamic.is_empty() {
        return Ok(files);
    }
    if let Some(legacy) = files.as_object() {
        dynamic.extend(legacy.clone());
    }
    Ok(json!(dynamic))
}

/// Whether a refusal says what was signed. A service may add a row number or a
/// value to the signed words, unless the requester asked for these words and
/// nothing else.
fn refused_as_signed(message: &str, case: &Value) -> bool {
    case["reason"].as_str().is_some_and(|signed| {
        if case["reason_exact"] == true {
            message == signed
        } else {
            message.contains(signed)
        }
    })
}

pub(super) fn check(candidate: &Value, plan: &Value, trial: &Value) -> Result<()> {
    Rule::E2.require(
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
        Rule::E2.require(
            row["service"] == entry["service"]
                && row["version"] == entry["version"]
                && row["project"] == trial["project"]
                && row["input"] == case["input"]
                && case
                    .get("interaction_mode")
                    .is_none_or(|mode| mode == &row["interaction_mode"])
                && row["expected"] == case["expected"]
                && row["digest"] == trial["digest"]
                && ids.insert(text(row, "request_id")?)
                && operations.iter().any(|op| op == "service.submit")
                && operations.iter().any(|op| op == "service.get"),
            "隔离试装请求未绑定本次输入、候选或服务",
        )?;
        if case["kind"] == "negative" {
            Rule::E2.require(
                row["status"] == "failed"
                    && refused_as_signed(text(row, "reason")?, case)
                    && row["actual"].is_null()
                    && row["products"].is_null(),
                "反例未按预期拒绝",
            )?;
        } else if super::quality::judged_by_policy(plan, case) {
            // The signed policy judged the values of this case.
            Rule::E2.require(row["status"] == "completed", "留验没有实际办结")?;
        } else {
            let fields = case_fields(plan, case, row)?;
            Rule::E2.require(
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
    fn attached_first_workbook_uses_only_its_public_download() -> Result<()> {
        let sha = "a".repeat(64);
        let case = json!({
            "kind":"positive","input":{"bin":"B7"},
            "files":[{"material_id":"sealed","name":"stock.csv","sha256":"b".repeat(64)}],
            "expected":{"report":{"$workbook":{"sheets":[]}}}
        });
        let mut plan = json!({
            "service":"synthetic.stock","version":1,"cases":[case],
            "first":{"input":case["input"],"files":case["files"],"expected":{},
                "workbook_sources":{"report":{"kind":"trial","case_index":0,
                    "service":"synthetic.stock","version":1}}}
        });
        let mut trial = json!({"archive_sha256":"candidate","project":"isolated",
            "cases":[{"request_id":"request","project":"isolated","kind":"positive",
                "service":"synthetic.stock","version":1,"digest":"candidate","status":"completed",
                "input":case["input"],"input_sha256":["b".repeat(64)],
                "operations":["service.file"],"passed":true,"actual":case["expected"],
                "workbook_products":{"report":{"kind":"final","file_id":"output","revision":1,"sha256":sha}},
                "products":{"report":{"sha256":sha}},
                "workbooks":[{"field":"report","basis":"signed","sha256":sha,"verified_cells":4}],
                "first_files":{"report":sha}}]});
        assert_eq!(bound_workbooks(&plan, &trial, true)?["report"], sha);
        for pointer in [
            "/cases/0/digest",
            "/cases/0/request_id",
            "/cases/0/input_sha256",
            "/cases/0/input",
            "/cases/0/version",
            "/cases/0/workbook_products/report/revision",
            "/cases/0/products/report",
            "/cases/0/first_files/report",
        ] {
            let mut changed = trial.clone();
            *changed.pointer_mut(pointer).unwrap() = Value::Null;
            assert!(bound_workbooks(&plan, &changed, true).is_err(), "{pointer}");
        }
        plan["first"]["workbook_sources"]["report"]["kind"] = json!("generated");
        plan["first"]["expected"]["report"] = json!({"$sha256":sha});
        trial["cases"][0]
            .as_object_mut()
            .unwrap()
            .remove("first_files");
        assert!(bound_workbooks(&plan, &trial, true)?.is_empty());
        plan["first"]["expected"]["report"]["$sha256"] = json!("c".repeat(64));
        let error = bound_workbooks(&plan, &trial, true).unwrap_err();
        assert!(error.message.contains("H2") && error.message.contains("report"));
        Ok(())
    }

    #[test]
    fn workbook_h2_reports_both_fields_in_order() -> Result<()> {
        let sha = "a".repeat(64);
        let other = "c".repeat(64);
        let input_sha = "b".repeat(64);
        let files = json!([{"material_id":"input","name":"stock.csv","sha256":input_sha}]);
        let book =
            json!({"$workbook":{"sheets":[{"name":"Stock","columns":["Count"],"rows":[[7]]}]}});
        let case = json!({"kind":"positive","input":{"bin":"B7"},"files":files,
            "expected":{"report":book,"summary":book}});
        let source =
            json!({"kind":"generated","case_index":0,"service":"synthetic.stock","version":1});
        let plan = json!({"service":"synthetic.stock","version":1,"cases":[case],
            "first":{"input":case["input"],"files":files,
                "workbook_sources":{"report":source,"summary":source},
                "expected":{"report":{"$sha256":sha},"summary":{"$sha256":sha}}}});
        let mut trial = json!({"archive_sha256":"candidate","project":"isolated",
            "cases":[{"request_id":"request","project":"isolated","kind":"positive",
                "service":"synthetic.stock","version":1,"digest":"candidate","status":"completed",
                "input":case["input"],"input_sha256":[input_sha],"operations":["service.file"],
                "passed":true,"actual":case["expected"],
                "workbook_products":{"summary":{"kind":"final","file_id":"output","revision":1,"sha256":other}},
                "products":{"summary":{"sha256":other}},
                "workbooks":[{"field":"summary","basis":"signed","sha256":other,"verified_cells":2}]}]});
        let definition = json!({"verification":plan});
        let error = first_files(&definition, &trial).unwrap_err();
        let messages: Vec<_> = error.message.split('；').collect();
        assert_eq!(messages.len(), 2);
        assert!(messages[0].contains("report") && messages[0].contains("补取"));
        assert!(messages[1].contains("summary") && messages[1].contains("摘要与签署不同"));
        assert_eq!(
            bound_workbooks(&plan, &trial, false).unwrap_err().message,
            error.message
        );

        trial["cases"][0]["workbook_products"]["report"] =
            json!({"kind":"final","file_id":"report","revision":2,"sha256":sha});
        trial["cases"][0]["products"]["report"] = json!({"sha256":sha});
        trial["cases"][0]["workbooks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"field":"report","basis":"signed","sha256":sha,"verified_cells":2}));
        let error = first_files(&definition, &trial).unwrap_err();
        assert!(error.message.contains("summary") && !error.message.contains("report"));
        Ok(())
    }

    /// What the Host states from the signed definition when the delivery is requested.
    fn stated(definition: &Value) -> Value {
        super::super::acceptance_criteria::state(definition).expect("signed contract")
    }

    /// The implementing side runs the same table in `handoff/acceptance.rs`.
    #[test]
    fn the_shared_acceptance_cases_get_the_same_verdict() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../package_acceptance_cases.json")).unwrap();
        for case in cases {
            let verdict = contract(&case["manifest"], &case["criteria"]);
            assert_eq!(
                verdict.is_ok(),
                case["accept"] == true,
                "{}: {verdict:?}",
                case["name"]
            );
        }
    }

    /// The trial of the SDK reads the same table in `test_trial_delivery.py`.
    #[test]
    fn a_reason_asked_for_word_by_word_admits_no_addition() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../refusal_wording_cases.json")).unwrap();
        for row in cases {
            assert_eq!(
                refused_as_signed(row["message"].as_str().unwrap(), &row["case"]),
                row["accept"] == true,
                "{row}"
            );
        }
    }

    /// What the delegating side stores is exactly the criteria in the table.
    #[test]
    fn the_criteria_written_from_the_signed_contract_are_the_stored_ones() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../package_acceptance_cases.json")).unwrap();
        for case in cases {
            let mut h1 =
                json!({"contract": case["signed_contract"], "blueprint": {"domain": "demo"}});
            if let Some(extension) = case.get("signed_extension") {
                h1["extension"] = extension.clone();
            }
            assert_eq!(stated(&h1), case["criteria"], "{}", case["name"]);
        }
    }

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
        contract(&approved, &stated(&definition))?;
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
        contract(&annotated, &stated(&annotated_def))?;
        let mut extra_title_prop = annotated.clone();
        extra_title_prop["services"][0]["output_schema"]["properties"]["title"] =
            json!({ "type": "string" });
        assert!(contract(&extra_title_prop, &stated(&annotated_def)).is_err());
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
                contract(&candidate, &stated(&definition)).is_err(),
                "{pointer}"
            );
        }
        for (key, extra) in [
            ("max_files", json!(20)),
            ("materials", json!(["recognize"])),
            ("resources", json!({"private":{}})),
            (
                "dependencies",
                json!([{"service":"other.call","version":1}]),
            ),
        ] {
            let mut candidate = approved.clone();
            candidate["services"][0][key] = extra;
            assert!(contract(&candidate, &stated(&definition)).is_err(), "{key}");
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
