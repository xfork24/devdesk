//! The delegating side writes the acceptance criteria of a package delivery
//! into the delegation contract, once, from the signed H1 definition (with the
//! public re-test examples already returned), when the delivery is requested.
//! They are stored with the request and never recomputed or changed. The
//! implementing side only reads the delegation contract
//! (`schemas/delegation-acceptance-criteria.schema.json`); it never sees H1.
//! Rules: `docs/design/service-package-acceptance.md`.
use serde_json::{Value, json};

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
    // The interaction protocol: who is asked, with which actions, and what an
    // answer looks like. Test cases answer through it, so it is signed too.
    if schema["interactions"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        block["interactions"] = schema["interactions"].clone();
    }
    for object in ["operations", "resources"] {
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
        "business": {"id": field("business_id"), "entry": if page { "required" } else { "none" }},
        "service": service_block(field("service"), field("version"), &signed["delivery_modes"], schema),
        "requires_rpc": signed["requires_rpc"].as_array().cloned().unwrap_or_default(),
    });
    match h1.get("extension") {
        None => out["first_package"] = json!({"businesses": 1, "has_ui": page}),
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
    let mut tests = h1["verification"].clone();
    if tests["kind"] == "service" {
        if let Some(object) = tests.as_object_mut() {
            object.remove("pilot");
        }
        if let Some(cases) = tests["cases"].as_array_mut() {
            cases.retain(|case| case["kind"] != "holdout");
        }
        // A signed page is the platform's standard service page for the
        // signed service; the trial runner checks it on both sides.
        if page {
            tests["page"] = json!("standard");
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
    let catalog = crate::material_processor::catalog(false);
    let known: std::collections::BTreeSet<&str> = catalog["services"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|service| service["operations"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    let unknown: Vec<&str> = h1["contract"]["service_schema"]["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !known.contains(name))
        .collect();
    if unknown.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "service_schema.materials 只能写平台材料处理操作（{}），用于授权服务调用平台能力（例如 OCR 用 recognize）；\
         接收的文件类型不写在这里，写在服务页面提示 ui.files.accept。不认识：{}",
        known.into_iter().collect::<Vec<_>>().join("、"),
        unknown.join("、")
    )]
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
        "requires": {"rpc": criteria["requires_rpc"]},
    });
    devdesk_adapters::domain_packages::manifest_part_issues(&part)
        .into_iter()
        .map(|issue| {
            format!(
                "已签契约写不成合法的领域包清单（{issue}）：请按领域包清单规则修正 \
                 blueprint.domain、business_id、service、requires_rpc 或 service_schema"
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        json!({"blueprint":{"domain":"piling.report"},"contract":contract,
            "verification":{"kind":"service","cases":[]}})
    }

    #[test]
    fn a_signed_page_is_the_standard_service_page() {
        let workbench = signed(json!({"service":"demo.s","version":1,"business_id":"demo",
            "frontend":"workbench","delivery_modes":["none"]}));
        assert_eq!(
            state(&workbench).unwrap()["verification"]["page"],
            "standard"
        );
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
}
