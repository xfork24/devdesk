//! The delegating side writes the acceptance criteria of a package delivery
//! into the delegation contract, once, from the signed H1 definition (with the
//! public re-test examples already returned), when the delivery is requested.
//! They are stored with the request and never recomputed or changed. The
//! implementing side only reads the delegation contract
//! (`schemas/delegation-acceptance-criteria.schema.json`); it never sees H1.
//! Rules: `docs/design/service-package-acceptance.md`.
use super::case_files;
use super::rules::{Rule, platform_operation};
use crate::services::page_data;
use devdesk_core::ports::ToolExecutor;
use devdesk_domain::Result;
use serde_json::{Value, json};
use std::sync::LazyLock;

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// The service fields the package must carry. Only what the contract signs is
/// stated: an empty list or an absent object is left out, so the developer has
/// nothing to copy that the SDK manifest would refuse (it refuses `[]`).
fn service_block(id: Value, version: Value, modes: &Value, schema: &Value) -> Value {
    let mut block = json!({"id": id, "version": version, "handler": "string", "internal": false,
        "modes": modes, "input_schema": schema["input_schema"], "output_schema": schema["output_schema"]});
    for list in ["materials", "dependencies"] {
        if schema[list]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        {
            block[list] = schema[list].clone();
        }
    }
    // The engines `recognize` may use, in order. Unsigned, the Host's default reads.
    if schema["ocr"]
        .as_array()
        .is_some_and(|names| !names.is_empty())
    {
        block["ocr"] = schema["ocr"].clone();
    }
    // The interaction protocol: who is asked, with which actions, and what an
    // answer looks like. Test cases answer through it, so it is signed too.
    if schema["interactions"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        block["interactions"] = schema["interactions"].clone();
    }
    for object in ["operations", "resources", "ui"] {
        if schema[object]
            .as_object()
            .is_some_and(|fields| !fields.is_empty())
        {
            block[object] = schema[object].clone();
        }
    }
    for limit in ["min_files", "max_files"] {
        if count(&schema[limit]) > 0 {
            block[limit] = json!(count(&schema[limit]));
        }
    }
    block
}

/// The criteria for the signed definition, or `None` when it signs no service.
pub(in crate::domains) fn state(h1: &Value) -> Option<Value> {
    let signed = h1.get("contract")?;
    let plan = &h1["verification"];
    let field = |name: &str| {
        if signed[name].is_null() {
            plan[name].clone()
        } else {
            signed[name].clone()
        }
    };
    let schema = &signed["service_schema"];
    let page = matches!(signed["frontend"].as_str(), Some("internal" | "workbench"));
    let mut out = json!({
        "package_id": h1["blueprint"]["domain"],
        "business": {"id": field("business_id"), "entry": "none"},
        "service": service_block(field("service"), field("version"), &signed["delivery_modes"], schema),
        "requires_rpc": signed["requires_rpc"].as_array().cloned().unwrap_or_default(),
    });
    if signed["requires_extensions"]
        .as_array()
        .is_some_and(|names| !names.is_empty())
    {
        out["requires_extensions"] = signed["requires_extensions"].clone();
    }
    match h1.get("extension") {
        None => out["first_package"] = json!({"businesses": 1, "has_ui": false}),
        // R10: a change to an existing package leaves every other service of the
        // baseline exactly as it was. Both sides read the baseline's per-service
        // digests from the archive with this digest when they check.
        Some(extension) => {
            out["unchanged_services"] = json!({
                "baseline_digest": extension["digest"],
                "changed": [field("service")],
            });
        }
    }
    // The acceptance tests: every signed case except the hold-out ones, which
    // stay with the delegating side and never decide whether a delivery is
    // accepted. The pilot audience is not part of a test.
    // The quality policy judges the hold-out run only, so it is stated beside
    // the public tests, never among them.
    let mut tests = h1["verification"].clone();
    if tests["kind"] == "service" {
        if let Some(object) = tests.as_object_mut() {
            object.remove("pilot");
            if let Some(policy) = object.remove("quality_policy") {
                out["quality_policy"] = policy;
            }
        }
        if tests["first"]["files"].is_array() {
            tests["first"]["files"] = case_files::first_files(plan).cloned().collect();
        }
        if let Some(cases) = tests["cases"].as_array() {
            let public_positions = cases
                .iter()
                .scan(0_u64, |position, case| {
                    Some(if case["kind"] == "holdout" {
                        None
                    } else {
                        let current = *position;
                        *position += 1;
                        Some(current)
                    })
                })
                .collect::<Vec<_>>();
            if let Some(sources) = tests
                .get_mut("first")
                .and_then(|first| first.get_mut("workbook_sources"))
                .and_then(Value::as_object_mut)
            {
                for source in sources.values_mut() {
                    if let Some(index) = source["case_index"].as_u64()
                        && let Some(Some(position)) = public_positions.get(index as usize)
                    {
                        source["case_index"] = json!(position);
                    }
                    // The isolated runner needs the field, public case and kind.
                    // Platform generation receipts and source review stay in the intake project.
                    if let Some(fields) = source.as_object_mut() {
                        fields.retain(|key, _| {
                            matches!(key.as_str(), "case_index" | "kind" | "service" | "version")
                        });
                    }
                }
            }
            tests["cases"]
                .as_array_mut()?
                .retain(|case| case["kind"] != "holdout");
        }
        // Platform navigation is verified through the active service directory.
        // Only old, already frozen tickets can carry the package-page marker.
        tests.as_object_mut()?.remove("page");
        if page {
            tests["page"] = json!("platform");
        }
        out["verification"] = tests;
    }
    Some(out)
}

/// The names the requester gave the package and its service, as the
/// workbench shows them (package name, service tab). Both the implementer's
/// candidate check and the delegator's build check use this one rule.
pub(in crate::domains) fn naming_mismatches(manifest: &Value, want: &Value) -> Vec<String> {
    let naming = &want["naming"];
    let mut found = Vec::new();
    if let Some(title) = naming["package_title"].as_str()
        && manifest["title"].as_str() != Some(title)
    {
        found.push("package_title".into());
    }
    if let Some(title) = naming["service_title"].as_str() {
        let service = &want["service"];
        let named = manifest["services"].as_array().is_some_and(|items| {
            items.iter().any(|s| {
                s["id"] == service["id"]
                    && s["version"] == service["version"]
                    && s["title"].as_str() == Some(title)
            })
        });
        if !named {
            found.push("service.title".into());
        }
    }
    found
}

/// The requester's names from the onboarding request (`naming`), trimmed;
/// `None` when the request names neither.
pub(in crate::domains) fn requested_naming(request: Option<&Value>) -> Option<Value> {
    let naming = request?.get("naming")?;
    let mut out = serde_json::Map::new();
    for key in ["package_title", "service_title"] {
        if let Some(title) = naming[key]
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty() && t.chars().count() <= 64)
        {
            out.insert(key.into(), json!(title));
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The signed `service_schema.materials` names platform material operations
/// (for example `recognize` for OCR); a file type or an unknown name there
/// signs a service that can never call the platform's material processing.
pub(in crate::domains) fn material_issues(h1: &Value) -> Vec<String> {
    let unknown: Vec<&str> = h1["contract"]["service_schema"]["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !platform_operation(name).is_object())
        .collect();
    if unknown.is_empty() {
        return Vec::new();
    }
    vec![Rule::P1.issue(format!(
        "service_schema.materials 只能写平台材料处理操作（{}），用于授权服务调用平台能力；\
         接收的文件类型不写在这里，写在服务页面提示 ui.files.accept。不认识：{}",
        super::rules::platform_operations().join("、"),
        unknown.join("、")
    ))]
}

fn allows_null(schema: &Value) -> bool {
    let kind = &schema["type"];
    kind == "null"
        || kind
            .as_array()
            .is_some_and(|k| k.iter().any(|t| t == "null"))
        || ["anyOf", "oneOf"].iter().any(|k| {
            schema[*k]
                .as_array()
                .is_some_and(|options| options.iter().any(allows_null))
        })
}

/// What the platform's unified service page needs to draw each value on its
/// image and let the submitter confirm it in place (service-page.md: 记录看板,
/// 记录复核). Checked when the contract signs the platform page and returns a
/// confidence list; the same rules are in the onboarding skills.
pub(in crate::domains) fn page_issues(h1: &Value) -> Vec<String> {
    let contract = &h1["contract"];
    if !matches!(
        contract["frontend"].as_str(),
        Some("workbench" | "internal")
    ) {
        return Vec::new();
    }
    let schema = &contract["service_schema"];
    let lists = page_data::value_lists(&schema["output_schema"]);
    let mut issues = Vec::new();
    for (name, items) in &lists {
        if !allows_null(&items["confidence"]) {
            issues.push(format!(
                "output_schema.{name}[].confidence 须允许 null（类型写 [\"number\",\"null\"]）：识别不出的值置信度为 null"
            ));
        }
        if let Some(file) = items.get("file")
            && file["minimum"] != 0
        {
            issues.push(format!(
                "output_schema.{name}[].file 是输入图片的序号，从 0 起（第 1 张为 0），须写 minimum: 0；平台页面按此取图"
            ));
        }
        if let Some(region) = items.get("box")
            && !page_data::drawable(region)
        {
            issues.push(format!(
                "output_schema.{name}[].box 须为对象 {{x, y, w, h}}，四项都写 {{type: number, minimum: 0, maximum: 1}}：相对图片宽高的比例，不是像素，平台页面按比例画框；平台 recognize 回执的 rect 数组须转换"
            ));
        }
    }
    let interactions = schema["interactions"].as_array();
    if !lists.is_empty()
        && interactions.is_some_and(|list| !list.is_empty())
        && !interactions.into_iter().flatten().any(|interaction| {
            interaction["answer_schema"]["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, property)| {
                    property["type"] == "object"
                        && property["additionalProperties"]["type"] == "string"
                })
        })
    {
        issues.push(
            "识别结果的人工确认须用文本映射答复，平台页面才显示原图画框、逐格原地确认的复核网格：answer_schema 含 \
             {values: {type: object, additionalProperties: {type: string}}}，键为「行号:字段」，只填需更正的格，空字符串表示留空待核"
                .to_owned(),
        );
    }
    issues.into_iter().map(|i| Rule::P3.issue(i)).collect()
}

/// Why the manifest a delivery must carry could not exist: the parts the
/// criteria fix (package id, business, service block, RPC) checked against
/// the manifest schema itself, with the SDK-required fields the criteria
/// leave to the developer filled in. Empty when the contract can be delivered.
pub(in crate::domains) fn manifest_issues(h1: &Value) -> Vec<String> {
    let Some(criteria) = state(h1) else {
        return Vec::new();
    };
    let mut service = criteria["service"].clone();
    service["title"] = json!("title");
    service["handler"] = json!("handler");
    let part = json!({
        "id": criteria["package_id"],
        "businesses": [{"id": criteria["business"]["id"], "title": "title",
            "services": [{"id": service["id"], "version": service["version"]}]}],
        "services": [service],
        "requires": {"rpc": criteria["requires_rpc"],
            "extensions": criteria["requires_extensions"].as_array().cloned().unwrap_or_default()},
    });
    devdesk_adapters::domain_packages::manifest_part_issues(&part)
        .into_iter()
        .map(|issue| {
            Rule::S15.issue(format!(
                "已签契约写不成合法的领域包清单（{issue}）：请按领域包清单规则修正 \
                 blueprint.domain、business_id、service、requires_rpc 或 service_schema"
            ))
        })
        .chain(schema_error(&criteria).ok().flatten().map(|issue| {
            Rule::S15.issue(format!(
                "已签契约写不成合法的验收标准（{issue}）：请修正所指的契约或用例字段"
            ))
        }))
        .collect()
}

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../schemas/delegation-acceptance-criteria.schema.json"
    ))
    .expect("the acceptance criteria schema is valid JSON")
});

/// Where the criteria differ from their published schema.
fn schema_error(criteria: &Value) -> Result<Option<String>> {
    let checker = devdesk_adapters::integrations::NativeTools::new(std::env::temp_dir())?;
    Ok(checker
        .validate_arguments(&SCHEMA, criteria)
        .err()
        .map(|e| format!("delegation-acceptance-criteria.schema.json：{}", e.message)))
}

/// E7: checked when the criteria are written into a delegation and whenever a
/// stored statement is read.
pub(in crate::domains) fn validate(criteria: &Value) -> Result<()> {
    match schema_error(criteria)? {
        None => Ok(()),
        Some(issue) => Rule::E7.require(
            false,
            format!("委托的验收标准不符合 {issue}。请委托方重新发起委托"),
        ),
    }
}

/// The criteria a delegation carries: the signed statement with the names the
/// requester chose, the kinds of tests the contract implies and the
/// clarifications and scenarios collected so far. Both sides and their
/// reviewers read this one document.
pub(super) fn written(mut criteria: Value, naming: Option<Value>, addenda: Vec<Value>) -> Value {
    if let Some(naming) = naming {
        criteria["naming"] = naming;
    }
    let kinds = super::case_kinds::required(&criteria);
    if !kinds.is_empty() {
        criteria["required_cases"] = json!(kinds);
    }
    criteria["review_ids"] = json!(super::verdicts::implementer_ids(&criteria, &addenda));
    if !addenda.is_empty() {
        criteria["addenda"] = json!(addenda);
    }
    criteria
}

/// The page hints the contract signed are in the delivered service. The
/// developer may add others, such as labels: only a signed one is compared.
pub(in crate::domains) fn hints_match(want: &Value, have: &Value) -> bool {
    match want {
        Value::Null => true,
        Value::Object(signed) => signed
            .iter()
            .all(|(key, value)| hints_match(value, &have[key])),
        _ => want == have,
    }
}

/// Preserve the signed document. For an existing first-package contract
/// only, a bare local state name can denote the single declared v1 of that
/// exact name. No change of package, RPC, operation, version or other fixed
/// arguments is inferred. New contracts must pass manifest_part_issues.
pub(in crate::domains) fn operations_match(
    manifest: &Value,
    want: &Value,
    service: &Value,
) -> bool {
    let mut expected = want["service"]["operations"].clone();
    if service["operations"] == expected {
        return true;
    }
    let Some(domain) = want["package_id"].as_str() else {
        return false;
    };
    if !want["first_package"].is_object() || manifest["id"] != domain {
        return false;
    }
    let Some(types) = manifest["declared_types"].as_array() else {
        return false;
    };
    for op in expected
        .as_object_mut()
        .into_iter()
        .flat_map(|ops| ops.values_mut())
    {
        if !matches!(op["effect"].as_str(), Some("state_get" | "state_put")) {
            continue;
        }
        let Some(local) = op["fixed"]["type_ref"].as_str() else {
            return false;
        };
        if local.is_empty()
            || !local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        let prefix = format!("{domain}.{local}:");
        let mut bindings = types
            .iter()
            .filter_map(Value::as_str)
            .filter(|r| r.starts_with(&prefix));
        let Some(binding) = bindings.next() else {
            return false;
        };
        if bindings.next().is_some() || binding != format!("{prefix}1") {
            return false;
        }
        op["fixed"]["type_ref"] = json!(binding);
    }
    service["operations"] == expected
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_first_order_never_names_a_file_of_the_hold_out() {
        let file =
            |digest: &str| json!({"material_id":digest,"name":digest,"sha256":digest.repeat(64)});
        let h1 = json!({"blueprint":{"domain":"pkg"},"contract":{"service_schema":{}},
            "verification":{"kind":"service","first":{"files":[file("a"),file("b"),file("c")]},
                "cases":[{"kind":"positive","files":[file("a")]},
                         {"kind":"holdout","files":[file("a"),file("b")]}]}});
        let criteria = state(&h1).unwrap();
        assert_eq!(
            criteria["verification"]["first"]["files"],
            json!([file("a"), file("c")])
        );
        assert!(!criteria.to_string().contains(&"b".repeat(64)));
    }

    #[test]
    fn legacy_state_name_only_resolves_to_an_unambiguous_first_package_type() {
        let manifest = json!({"id":"pkg","declared_types":["pkg.batch:1"]});
        let want = json!({"package_id":"pkg","first_package":{},"service":{"operations":{"get":{"kind":"query","effect":"state_get","target":"query.domain.entity","fixed":{"type_ref":"batch"}}}}});
        let mut service = want["service"].clone();
        service["operations"]["get"]["fixed"]["type_ref"] = json!("pkg.batch:1");
        assert!(operations_match(&manifest, &want, &service));
        for types in [
            json!([]),
            json!(["pkg.batch:1", "pkg.batch:2"]),
            json!(["pkg.batch:2"]),
        ] {
            let mut invalid = manifest.clone();
            invalid["declared_types"] = types;
            assert!(!operations_match(&invalid, &want, &service));
        }
        let mut extension = want.clone();
        extension.as_object_mut().unwrap().remove("first_package");
        assert!(!operations_match(&manifest, &extension, &service));
        for other in ["another.batch:1", "pkg.other:1", "pkg.batch:2"] {
            let mut wrong = service.clone();
            wrong["operations"]["get"]["fixed"]["type_ref"] = json!(other);
            assert!(!operations_match(&manifest, &want, &wrong));
        }
        service["operations"]["get"]["target"] = json!("domain.entity.put");
        assert!(!operations_match(&manifest, &want, &service));
    }

    use super::*;

    #[test]
    fn a_signed_page_hint_reaches_the_criteria_and_must_be_delivered() {
        let ui = json!({"result":{"table":"readings"}});
        let schema = json!({"input_schema":{},"output_schema":{},"ui":ui});
        let block = service_block(json!("p.s"), json!(1), &json!(["none"]), &schema);
        assert_eq!(block["ui"], ui);
        for (delivered, same) in [
            (
                json!({"result":{"table":"readings","labels":{"a":"甲"}}}),
                true,
            ),
            (json!({"result":{"table":"attachments"}}), false),
            (json!({"files":{}}), false),
            (Value::Null, false),
        ] {
            assert_eq!(hints_match(&ui, &delivered), same, "{delivered}");
        }
        assert!(
            hints_match(&Value::Null, &ui),
            "nothing signed, nothing asked"
        );
    }

    #[test]
    fn the_requested_names_are_the_package_title_and_the_service_title() {
        let request =
            json!({"naming":{"package_title":" 打桩日报 ","service_title":"打桩记录日报"}});
        let naming = requested_naming(Some(&request)).unwrap();
        assert_eq!(
            naming,
            json!({"package_title":"打桩日报","service_title":"打桩记录日报"})
        );
        assert!(requested_naming(Some(&json!({"naming":{"package_title":" "}}))).is_none());
        assert!(requested_naming(Some(&json!({}))).is_none());
        let want = json!({"naming":naming,"service":{"id":"p.s","version":1}});
        let named = json!({"title":"打桩日报","services":[{"id":"p.s","version":1,"title":"打桩记录日报"}]});
        assert!(naming_mismatches(&named, &want).is_empty());
        let unnamed = json!({"services":[{"id":"p.s","version":1,"title":"其他"}]});
        assert_eq!(
            naming_mismatches(&unnamed, &want),
            vec!["package_title", "service.title"]
        );
        assert!(
            naming_mismatches(&unnamed, &json!({"service":{"id":"p.s","version":1}})).is_empty()
        );
    }

    #[test]
    fn written_criteria_carry_policy_kinds_and_addenda_and_fit_the_published_schema() {
        let policy = json!({"min_samples":1,"min_field_accuracy":0.5,"max_unflagged_errors":0});
        let h1 = json!({"blueprint":{"domain":"demo"},
            "contract":{"service":"demo.s","version":1,"business_id":"b","frontend":"headless","delivery_modes":["none"],
                "service_schema":{"input_schema":{"required":["n"]},"output_schema":{},"materials":["recognize"],"max_files":2}},
            "verification":{"kind":"service","service":"demo.s","version":1,"business_id":"b","quality_policy":policy,
                "cases":[{"kind":"negative","input":{},"expected":{},"reason":"BAD"},{"kind":"holdout","input":{},"expected":{}}]}});
        let stated = state(&h1).unwrap();
        // The public runs never see the policy: it judges the hold-out only.
        assert!(stated["verification"].get("quality_policy").is_none());
        let addenda = vec![
            json!({"version":1,"kind":"clarification","question":"n 可否为零？","answer":"可以","at":1}),
            json!({"version":2,"kind":"holdout_scenario","clause":"outputs","cases":[],"at":2}),
        ];
        let written = written(
            stated.clone(),
            Some(json!({"service_title":"称重"})),
            addenda,
        );
        validate(&written).unwrap();
        assert_eq!(written["quality_policy"], policy);
        assert_eq!(
            written["review_ids"].as_array().unwrap().last(),
            Some(&json!("T4"))
        );
        assert_eq!(written["addenda"][1]["version"], 2);
        assert_eq!(written["naming"]["service_title"], "称重");
        let kinds: Vec<&str> = written["required_cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|k| k["kind"].as_str())
            .collect();
        assert_eq!(
            kinds,
            ["negative", "boundary", "multiple_inputs", "empty_result"]
        );

        for (key, bad) in [
            ("unsigned_rule", json!(true)),
            ("addenda", json!([{"version":1,"kind":"clarification"}])),
            ("quality_policy", json!({"min_samples":1})),
        ] {
            let mut wrong = written.clone();
            wrong[key] = bad;
            let refused = validate(&wrong).unwrap_err();
            assert!(
                refused.message.starts_with("[E7]"),
                "{key}: {}",
                refused.message
            );
        }
        // A design whose tests could not be written is refused before signature.
        assert!(manifest_issues(&h1).is_empty());
        let mut unfit = h1;
        unfit["verification"]["cases"][0]["files"] = json!("a.pdf");
        assert!(manifest_issues(&unfit)[0].contains("[S15]"));
    }

    #[test]
    fn the_tests_are_every_signed_case_but_the_hold_out_and_carry_no_pilot_audience() {
        let h1 = json!({"blueprint":{"domain":"demo"},
            "contract":{"service":"demo.s","version":1,"business_id":"b","frontend":"headless","delivery_modes":["none"]},
            "verification":{"kind":"service","service":"demo.s","version":1,"business_id":"b",
                "pilot":{"source":"customer","subject":"someone"},
                "cases":[{"kind":"positive","input":{},"expected":{}},{"kind":"negative","input":{},"expected":{},"reason":"拒绝"},
                    {"kind":"holdout","input":{"secret":1},"expected":{"answer":2}}]}});
        let stated = state(&h1).unwrap();
        let kinds: Vec<_> = stated["verification"]["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["kind"].clone())
            .collect();
        assert_eq!(kinds, vec![json!("positive"), json!("negative")]);
        assert!(stated["verification"].get("pilot").is_none());
        assert!(!stated.to_string().contains("secret"));
        // Nothing signed is stated as an empty list the SDK manifest would refuse.
        assert!(stated["service"].get("dependencies").is_none());
        assert!(stated["service"].get("materials").is_none());
    }

    fn signed(contract: Value) -> Value {
        let plan = json!({"kind":"service","cases":[],"service":contract["service"],
            "version":contract["version"],"business_id":contract["business_id"]});
        json!({"blueprint":{"domain":"piling.report"},"contract":contract,"verification":plan})
    }

    #[test]
    fn a_platform_page_needs_only_the_public_business_binding() {
        for frontend in ["workbench", "internal"] {
            let workbench = signed(json!({"service":"demo.s","version":1,"business_id":"demo",
                "frontend":frontend,"delivery_modes":["none"]}));
            let criteria = state(&workbench).unwrap();
            assert_eq!(criteria["verification"]["page"], "platform");
            assert_eq!(criteria["business"]["entry"], "none");
            assert_eq!(criteria["first_package"]["has_ui"], false);
            assert_eq!(criteria["requires_rpc"], json!([]));
        }
        let headless = signed(json!({"service":"demo.s","version":1,"business_id":"demo",
            "frontend":"headless","delivery_modes":["none"]}));
        assert!(
            state(&headless).unwrap()["verification"]
                .get("page")
                .is_none()
        );
    }

    #[test]
    fn a_contract_the_manifest_can_carry_has_no_issues() {
        // Round 7: a dotted business id, a file limit above 256 and an
        // interaction protocol, all copied as signed into domain.json.
        let h1 = signed(json!({"service":"piling.report.daily","version":1,
            "business_id":"piling.report.daily","frontend":"workbench",
            "delivery_modes":["interactive"],"requires_rpc":["query.workspace"],
            "service_schema":{"input_schema":{"type":"object"},"output_schema":{"type":"object"},
                "materials":["image/png"],"min_files":1,"max_files":999,"operations":{},"resources":{},
                "interactions":[{"role":"reviewer","actions":["confirm"],"answer_schema":{"type":"object"}}]}}));
        assert_eq!(manifest_issues(&h1), Vec::<String>::new());
        // An empty object signs nothing, as an empty list does.
        let stated = state(&h1).unwrap();
        assert!(stated["service"].get("operations").is_none());
        assert!(stated["service"].get("resources").is_none());
    }

    #[test]
    fn a_contract_no_manifest_can_carry_is_named() {
        let mut h1 = signed(json!({"service":"demo.s","version":1,"business_id":"demo",
            "frontend":"headless","delivery_modes":["none"],"requires_rpc":["not an rpc"],
            "service_schema":{"input_schema":{"type":"object"},
                "dependencies":[{"name":"other"}]}}));
        h1["blueprint"]["domain"] = json!("Bad Domain");
        let issues = manifest_issues(&h1).join("\n");
        assert!(issues.contains("/id"), "{issues}");
        assert!(issues.contains("/requires/rpc/0"), "{issues}");
        assert!(issues.contains("/services/0/dependencies/0"), "{issues}");
    }

    #[test]
    fn grouped_state_operations_explain_the_named_operation_shape() {
        let h1 = signed(json!({"service":"demo.s","version":1,"business_id":"demo",
            "frontend":"headless","delivery_modes":["none"],"requires_rpc":["query.domain.entity"],
            "service_schema":{"input_schema":{"type":"object"},
                "operations":{"entities":[{"kind":"query","target":"query.domain.entity"}]}}}));
        let issues = manifest_issues(&h1).join("\n");
        assert!(
            issues.contains("/operations/entities") && issues.contains("不能放数组"),
            "{issues}"
        );
    }

    #[test]
    fn materials_name_platform_operations_not_file_types() {
        // Round 7 signed materials: ["image/png"], so the service could never
        // call the platform's OCR and every value came back empty.
        let with = |materials: Value| {
            signed(json!({"service":"demo.s","version":1,"business_id":"demo",
                "frontend":"headless","delivery_modes":["none"],
                "service_schema":{"materials":materials}}))
        };
        let issues = material_issues(&with(json!(["image/png"])));
        assert!(
            issues[0].contains("image/png") && issues[0].contains("recognize"),
            "{issues:?}"
        );
        assert!(material_issues(&with(json!(["recognize"]))).is_empty());
        assert!(material_issues(&with(json!([]))).is_empty());
    }

    /// Round 10's H1 signed a recognition service the unified page could not
    /// show: corrections as an array (no review grid), file from 1, confidence
    /// that could not be null.
    #[test]
    fn a_recognition_service_signs_what_the_unified_page_can_show_and_confirm() {
        let with = |confidence: Value, answer: Value| {
            signed(json!({"service":"demo.s","version":1,"business_id":"demo",
                "frontend":"workbench","delivery_modes":["interactive"],
                "service_schema":{"materials":["recognize"],
                    "output_schema":{"type":"object","properties":{"confidences":{"type":"array",
                        "items":{"type":"object","properties":confidence}}}},
                    "interactions":[{"role":"reviewer","actions":["confirm"],"answer_schema":answer}]}}))
        };
        let side = json!({"type":"number","minimum":0,"maximum":1});
        let good_items = json!({"row":{"type":"integer","minimum":1},"field":{"type":"string"},
            "confidence":{"type":["number","null"]},"file":{"type":"integer","minimum":0},
            "box":{"type":"object","properties":{"x":side,"y":side,"w":side,"h":side}}});
        let grid = json!({"type":"object","properties":{"values":{"type":"object",
            "additionalProperties":{"type":"string"}}}});
        assert!(page_issues(&with(good_items.clone(), grid.clone())).is_empty());

        let list = json!({"type":"object","properties":{"corrections":{"type":"array"}}});
        let issues = page_issues(&with(good_items.clone(), list)).join("\n");
        assert!(issues.contains("additionalProperties"), "{issues}");

        let mut strict = good_items.clone();
        strict["confidence"] = json!({"type":"number"});
        assert!(
            page_issues(&with(strict, grid.clone()))
                .join("\n")
                .contains("null")
        );

        let mut one_based = good_items.clone();
        one_based["file"] = json!({"type":"integer","minimum":1});
        assert!(
            page_issues(&with(one_based, grid.clone()))
                .join("\n")
                .contains("0")
        );

        // Pixels, or a range nobody signed, cannot be drawn on the page.
        for wrong in [
            json!({"type":"integer","minimum":0}),
            json!({"type":"number"}),
            json!({"type":"number","minimum":0}),
        ] {
            let mut pixels = good_items.clone();
            pixels["box"]["properties"]["w"] = wrong.clone();
            let issues = page_issues(&with(pixels, grid.clone())).join("\n");
            assert!(
                issues.contains("box") && issues.contains("比例"),
                "{wrong}: {issues}"
            );
        }

        let mut array_box = good_items;
        array_box["box"] = json!({"type":"array"});
        assert!(
            page_issues(&with(array_box, grid))
                .join("\n")
                .contains("box")
        );
    }
}
