//! The files a signed test case submits. A service that takes files (signed
//! `service_schema.min_files`/`max_files`) can only be tested by cases that
//! submit them: each case names its files as sealed materials of the
//! onboarding project, the H1 checks hold the count to the signed range, and
//! the Host resolves them into content for the isolated trial on both sides.
use super::rules::Rule;
use super::*;

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

/// A malformed or contradictory upload list cannot identify a public case.
pub(super) fn uploads(case: &Value) -> Option<Vec<(&Value, &Value, &Value)>> {
    let files = match case.get("files") {
        None => &[][..],
        Some(v) => v.as_array()?.as_slice(),
    };
    let mut result = Vec::with_capacity(files.len());
    for file in files {
        if !file["sha256"].as_str().is_some_and(is_digest)
            || !file["name"].as_str().is_some_and(|s| !s.is_empty())
        {
            return None;
        }
        result.push((&file["material_id"], &file["name"], &file["sha256"]));
    }
    if let Some(old) = case.get("file_sha256")
        && !old.as_array().is_some_and(|old| {
            old.len() == result.len() && old.iter().zip(&result).all(|(sha, f)| sha == f.2)
        })
    {
        return None;
    }
    Some(result)
}

pub(super) fn same_first(first: &Value, sample: &Value) -> bool {
    sample["kind"] == "positive"
        && sample.get("entry").is_none()
        && first["input"].is_object()
        && sample["input"] == first["input"]
        && uploads(first).is_some_and(|files| uploads(sample).as_ref() == Some(&files))
}

pub(super) fn mode<'a>(case: &'a Value, modes: &'a Value) -> &'a str {
    case["interaction_mode"].as_str().unwrap_or_else(|| {
        let supports = |mode| {
            modes
                .as_array()
                .is_some_and(|m| m.iter().any(|v| v == mode))
        };
        if supports("interactive") && case["responses"].as_array().is_some_and(|r| !r.is_empty()) {
            "interactive"
        } else if supports("none") {
            "none"
        } else {
            modes[0].as_str().unwrap_or("none")
        }
    })
}

fn cases(verification: &Value) -> impl Iterator<Item = (String, &Value)> {
    verification["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, case)| {
            (
                format!("cases[{i}]（{}）", case["kind"].as_str().unwrap_or("?")),
                case,
            )
        })
        .chain(
            verification
                .get("first")
                .filter(|f| f.is_object())
                .map(|f| ("first".to_owned(), f)),
        )
}

/// Every case submits a number of files the signed service accepts, each named
/// as a sealed material. A negative case must also stay inside the range: the
/// platform refuses a wrong count before the handler runs, so the signed
/// refusal phrase could never appear.
pub(super) fn check(definition: &Value, bound_sources: bool) -> Result<()> {
    let verification = &definition["verification"];
    if verification["kind"] != "service" {
        return Ok(());
    }
    let schema = &definition["contract"]["service_schema"];
    let (min, max) = (count(&schema["min_files"]), count(&schema["max_files"]));
    let protocol = schema["interactions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let interactive = definition["contract"]["delivery_modes"]
        .as_array()
        .is_some_and(|modes| modes.iter().any(|m| m == "interactive"));
    Rule::S9.require(
        !interactive || !protocol.is_empty(),
        "签署了交互模式的服务必须在 service_schema.interactions 写出交互协议：\
         [{\"role\":\"reviewer\",\"actions\":[\"confirm\",…],\"answer_schema\":{…}}]，验收用例按它作答",
    )?;
    for item in &protocol {
        Rule::S9.require(
            item["role"]
                .as_str()
                .is_some_and(|r| matches!(r, "requester" | "reviewer" | "approver"))
                && item["actions"].as_array().is_some_and(|a| {
                    !a.is_empty()
                        && a.iter()
                            .all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty()))
                })
                && (item.get("answer_schema").is_none() || item["answer_schema"].is_object()),
            "service_schema.interactions 每项须有 role（requester、reviewer 或 approver）、非空 actions，answer_schema 为对象",
        )?;
    }
    for (label, case) in cases(verification) {
        if let Some(mode) = case.get("interaction_mode") {
            Rule::S9.require(
                (case.get("entry").is_some()
                    || definition["contract"]["delivery_modes"]
                        .as_array()
                        .is_some_and(|modes| modes.contains(mode)))
                    && (mode != "none" || case["responses"].as_array().is_none_or(Vec::is_empty)),
                format!("验收用例 {label} 须选用服务已声明的模式，静默模式不能附带答复"),
            )?;
        }
        let files = match case.get("files") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(files)) => files.iter().collect(),
            Some(_) => {
                return Rule::S10.require(false, format!("验收用例 {label} 的 files 必须是数组"));
            }
        };
        if bound_sources && case.get("file_sha256").is_some() && case.get("files").is_some() {
            Rule::S10.require(
                uploads(case).is_some(),
                format!(
                    "验收用例 {label} 的 file_sha256 须与 files 的有序摘要一致，请重新绑定原件"
                ),
            )?;
        }
        let n = files.len() as u64;
        Rule::S10.require(
            n >= min && n <= max,
            format!(
                "验收用例 {label} 提交 {n} 个文件，不在已签 service_schema 的 {min}..={max} 范围内。\
                 每条用例（含反例和 first）都要像真实提交一样在 files 里列出所传文件 \
                 [{{\"material_id\",\"name\",\"sha256\"}}]（取自申请已上传的材料）；反例的拒绝必须由处理器给出，文件数也要在范围内"
            ),
        )?;
        for response in case["responses"].as_array().into_iter().flatten() {
            let allowed = protocol.iter().any(|item| {
                item["role"] == response["role"]
                    && item["actions"]
                        .as_array()
                        .is_some_and(|a| a.contains(&response["action"]))
            });
            Rule::S9.require(
                allowed && response["answer"].is_object(),
                format!(
                    "验收用例 {label} 的答复须为 {{\"role\",\"action\",\"answer\"}}，role 和 action 取自已签 service_schema.interactions，answer 为对象"
                ),
            )?;
            if let Some(required) = protocol
                .iter()
                .find(|item| item["role"] == response["role"])
                .and_then(|item| item["answer_schema"]["required"].as_array())
            {
                for key in required.iter().filter_map(Value::as_str) {
                    Rule::S9.require(
                        response["answer"].get(key).is_some(),
                        format!("验收用例 {label} 的答复缺少 answer_schema 要求的字段 {key}"),
                    )?;
                }
            }
        }
        for file in files {
            Rule::S10.require(
                file["material_id"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                    && file["name"].as_str().is_some_and(|s| !s.trim().is_empty())
                    && file["sha256"]
                        .as_str()
                        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
                format!("验收用例 {label} 的文件须写成 {{\"material_id\",\"name\",\"sha256\"}}"),
            )?;
        }
    }
    Ok(())
}

/// The files the first order brings that the implementing side may have. One
/// that a hold-out case submits stays with the delegating side, unless a
/// public case submits it as well.
pub(in crate::domains) fn first_files(verification: &Value) -> impl Iterator<Item = &Value> {
    let submitted = |holdout: bool| -> Vec<&Value> {
        verification["cases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|case| (case["kind"] == "holdout") == holdout)
            .flat_map(|case| case["files"].as_array().into_iter().flatten())
            .map(|file| &file["sha256"])
            .collect()
    };
    let (kept, public) = (submitted(true), submitted(false));
    verification["first"]["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |file| !kept.contains(&&file["sha256"]) || public.contains(&&file["sha256"]))
}

/// The cases and the first order as they may leave the source project: nothing
/// sealed for a hold-out is among their files.
pub(super) fn resolve_public(
    engine: &Engine,
    project: &str,
    verification: &Value,
) -> Result<Value> {
    for (label, case) in cases(verification) {
        for file in case["files"].as_array().into_iter().flatten() {
            // `resolve` answers for a file that carries its content or no id.
            let Some(id) = file["material_id"].as_str() else {
                continue;
            };
            require(
                !engine
                    .describe_material(project, id)?
                    .purpose
                    .starts_with("holdout:"),
                format!("验收用例 {label} 不能使用留验材料"),
            )?;
        }
    }
    resolve(engine, project, verification)
}

/// The cases with their files read from the project's sealed materials, in the
/// form the SDK trial runner uploads (`name`, `sha256`, `content_base64`).
pub(super) fn resolve(engine: &Engine, project: &str, verification: &Value) -> Result<Value> {
    let mut out = verification.clone();
    let bound = verification["first"]["workbook_sources"].is_object();
    let read = |files: &Value| -> Result<Value> {
        let mut resolved = Vec::new();
        for file in files.as_array().into_iter().flatten() {
            if file.get("content_base64").is_some() {
                resolved.push(file.clone());
                continue;
            }
            let reference = engine.describe_material(project, text(file, "material_id")?)?;
            require(
                Some(reference.sha256.as_str()) == file["sha256"].as_str(),
                "验收用例文件与已封存材料不符",
            )?;
            let bytes = engine.read_material(&reference)?;
            let mut input = json!({"name": file["name"], "sha256": reference.sha256,
                "content_base64": STANDARD.encode(bytes)});
            if bound {
                input["material_id"] = json!(reference.material_id);
            }
            resolved.push(input);
        }
        Ok(json!(resolved))
    };
    if let Some(cases) = out["cases"].as_array_mut() {
        for case in cases {
            if case.get("files").is_some_and(|f| f.is_array()) {
                case["files"] = read(&case["files"])?;
            }
        }
    }
    if out["first"].get("files").is_some_and(|f| f.is_array()) {
        out["first"]["files"] = read(&out["first"]["files"])?;
    }
    Ok(out)
}

/// The case files named but not carried: a stored record (a candidate, an
/// agent-readable output) keeps each file's name and digest, never its
/// content. The trial reads the content from the sealed materials by digest.
pub(super) fn named(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "content_base64")
                .map(|(key, item)| (key.clone(), named(item)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(named).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(files: Value, negative: Value) -> Value {
        json!({"contract":{"service_schema":{"min_files":1,"max_files":200}},
            "verification":{"kind":"service","first":{"input":{},"expected":{},"files":files.clone()},
                "cases":[{"kind":"positive","input":{},"expected":{},"files":files},
                         {"kind":"negative","input":{},"expected":{},"reason":"x","files":negative}]}})
    }

    #[test]
    fn shared_first_workbook_source_vectors_match() {
        let vectors: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/signed-workbook-sources.json"
        )))
        .unwrap();
        for case in vectors["cases"].as_array().unwrap() {
            let files = |key: &str| {
                case[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|position| &vectors["uploads"][position.as_u64().unwrap() as usize])
                    .collect::<Vec<_>>()
            };
            let mut first = json!({"input":{"n":1}, "files":files("first")});
            let mut positive =
                json!({"kind":"positive", "input":{"n":1}, "files":files("positive")});
            if case["other_input"] == true {
                positive["input"]["n"] = json!(2);
            }
            if case["entry"] == true {
                positive["entry"] = json!({"service":"elsewhere"});
            }
            if case["legacy"] == true {
                first["file_sha256"] = json!([vectors["uploads"][1]["sha256"]]);
            }
            assert_eq!(
                same_first(&first, &positive),
                case["matches"] == true,
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn every_case_submits_a_file_count_the_signed_service_accepts() {
        let one = json!([{"material_id":"m1","name":"a.png","sha256":"a".repeat(64)}]);
        check(&definition(one.clone(), one.clone()), true).unwrap();
        // The round-6 contract: images named only in the input, no files.
        let message = check(&definition(json!([]), one.clone()), true)
            .unwrap_err()
            .message;
        assert!(
            message.contains("0..") || message.contains("提交 0 个文件"),
            "{message}"
        );
        // An empty-batch negative case cannot be refused by the handler.
        assert!(check(&definition(one.clone(), json!([])), true).is_err());
        // Files must name sealed materials.
        assert!(check(&definition(json!([{"name":"a.png"}]), one), true).is_err());
    }

    #[test]
    fn only_new_plans_require_compatible_workbook_upload_lists() {
        let files = json!([{"material_id":"stock","name":"stock.csv","sha256":"a".repeat(64)}]);
        let mut definition = definition(files.clone(), files);
        definition["verification"]["first"]["file_sha256"] = json!(["b".repeat(64)]);
        check(&definition, false).unwrap();
        let error = check(&definition, true).unwrap_err();
        assert!(error.message.contains("first") && error.message.contains("有序摘要"));
    }

    #[test]
    fn an_interactive_service_signs_its_protocol_and_cases_answer_through_it() {
        let one = json!([{"material_id":"m1","name":"a.png","sha256":"a".repeat(64)}]);
        let mut d = definition(one.clone(), one);
        d["contract"]["delivery_modes"] = json!(["interactive"]);
        // Interactive without a protocol cannot be tested.
        assert!(check(&d, true).is_err());
        d["contract"]["service_schema"]["interactions"] = json!([{"role":"reviewer",
            "actions":["confirm","void"],"answer_schema":{"type":"object","required":["values"]}}]);
        check(&d, true).unwrap();
        d["verification"]["cases"][0]["responses"] =
            json!([{"role":"reviewer","action":"confirm","answer":{"values":[]}}]);
        check(&d, true).unwrap();
        d["verification"]["cases"][0]["responses"][0]["action"] = json!("approve");
        assert!(check(&d, true).is_err());
        d["verification"]["cases"][0]["responses"][0]["action"] = json!("confirm");
        d["verification"]["cases"][0]["responses"][0]["answer"] = json!({});
        assert!(check(&d, true).unwrap_err().message.contains("values"));
    }

    #[test]
    fn the_requester_can_confirm_its_own_input_only_when_signed() {
        let mut d = definition(json!([]), json!([]));
        d["contract"]["service_schema"]["min_files"] = json!(0);
        d["contract"]["delivery_modes"] = json!(["none", "interactive"]);
        d["contract"]["service_schema"]["interactions"] =
            json!([{"role":"requester","actions":["confirm"]}]);
        d["verification"]["cases"][0]["responses"] =
            json!([{"role":"requester","action":"confirm","answer":{}}]);
        check(&d, true).unwrap();
        d["verification"]["cases"][0]["interaction_mode"] = json!("none");
        assert!(check(&d, true).is_err());
        d["verification"]["cases"][0]["interaction_mode"] = json!("interactive");
        check(&d, true).unwrap();
        d["verification"]["cases"][0]["responses"][0]["role"] = json!("reviewer");
        assert!(check(&d, true).is_err());
        d["contract"]["service_schema"]["interactions"][0]["role"] = json!("operator");
        assert!(check(&d, true).is_err());
    }

    #[test]
    fn a_service_without_files_needs_no_case_files() {
        let mut d = definition(json!([]), json!([]));
        d["contract"]["service_schema"] = json!({});
        check(&d, true).unwrap();
    }

    #[test]
    fn a_stored_record_names_case_files_without_their_content() {
        let criteria = json!({"verification":{"cases":[{"kind":"positive","files":[
            {"name":"a.png","sha256":"aa","content_base64":"iVBORw0KGgo="}]}]}});
        let stored = named(&criteria);
        assert_eq!(
            stored["verification"]["cases"][0]["files"][0],
            json!({"name":"a.png","sha256":"aa"})
        );
        assert!(!stored.to_string().contains("content_base64"));
    }

    #[test]
    fn a_file_sealed_for_the_hold_out_never_leaves_the_source_project() {
        let root = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::Workspace::open_with_adapters(
            root.path(),
            crate::test_runtime::adapters(),
        )
        .unwrap();
        let project = workspace
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"cases"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = workspace.project_engine(Some(&project)).unwrap();
        let file = |purpose: &str| {
            let sealed = engine
                .seal_material(&project, "a.txt", purpose, purpose.as_bytes())
                .unwrap();
            json!({"material_id":sealed.material_id,"name":"a.txt","sha256":sealed.sha256})
        };
        let (open, kept) = (file("reference"), file("holdout:input"));
        let resolve = |case: &Value, first: &Value| {
            let verification =
                json!({"cases":[{"kind":"positive","files":[case]}],"first":{"files":[first]}});
            resolve_public(&engine, &project, &verification)
        };
        let resolved = resolve(&open, &open).unwrap();
        assert_eq!(
            resolved["first"]["files"][0]["content_base64"],
            STANDARD.encode("reference")
        );
        // What already carries its content is left as it is.
        assert_eq!(
            resolve_public(&engine, &project, &resolved).unwrap(),
            resolved
        );
        for (case, first, label) in [(&open, &kept, "first"), (&kept, &open, "cases[0]")] {
            let message = resolve(case, first).unwrap_err().message;
            assert!(
                message.contains(label) && message.contains("留验"),
                "{message}"
            );
        }
    }
}
