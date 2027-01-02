//! S19. A signed workbook states its sheets, headers and rows, so the trial
//! compares the downloaded file cell by cell. The first order cannot carry one:
//! the hand-over compares its files with the digest taken from the public trial.
use super::*;
use crate::domains::release::rules::Rule;

fn workbooks(expected: &Value) -> impl Iterator<Item = (&String, &Value)> {
    expected
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(field, value)| Some((field, value.get("$workbook")?)))
}

fn text_cell(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

fn shaped(book: &Value) -> bool {
    book["sheets"].as_array().is_some_and(|sheets| {
        !sheets.is_empty()
            && sheets.iter().all(|sheet| {
                let Some(columns) = sheet["columns"].as_array().filter(|c| !c.is_empty()) else {
                    return false;
                };
                text_cell(&sheet["name"])
                    && columns.iter().all(text_cell)
                    && sheet["rows"].as_array().is_some_and(|rows| {
                        rows.iter()
                            .all(|row| row.as_array().is_some_and(|r| r.len() == columns.len()))
                    })
            })
    })
}

pub(super) fn issues(definition: &Value, bound_sources: bool, trial_source: bool) -> Vec<String> {
    let plan = &definition["verification"];
    let first = &plan["first"];
    let mut found: Vec<String> = workbooks(&first["expected"])
        .map(|(field, _)| {
            Rule::S19.issue(format!(
                "first.expected.{field} 不能写 $workbook。首单的文件由平台按公开正例的取件摘要核对，请从 first 删去该字段的工作簿，写在带文件的正例或回归用例里"
            ))
        })
        .collect();
    for (index, case) in plan["cases"].as_array().into_iter().flatten().enumerate() {
        for (field, book) in workbooks(&case["expected"]) {
            let place = format!("cases[{index}].expected.{field}.$workbook");
            if !shaped(book) {
                found.push(Rule::S19.issue(format!(
                    "{place} 须写成 {{\"sheets\":[{{\"name\",\"columns\",\"rows\"}}]}}，name 和表头为非空文本，每行的格数与 columns 相同"
                )));
            }
            if super::super::case_files::same_first(first, case)
                && definition["contract"]["service_schema"]["min_files"]
                    .as_u64()
                    .unwrap_or(0)
                    == 0
                && super::super::case_files::uploads(first).is_some_and(|files| files.is_empty())
            {
                found.push(Rule::S19.issue(format!(
                    "{place} 所在的正例与首单同输入且不带附件，它的文件摘要要留给首单核对。请把工作簿写在另一条正例或回归用例里"
                )));
            }
        }
    }
    if bound_sources {
        found.extend(source_issues(definition, trial_source));
    }
    found
}

fn source_issues(definition: &Value, trial_source: bool) -> Vec<String> {
    use crate::domains::release::case_files::{mode, same_first, uploads};
    let plan = &definition["verification"];
    let first = &plan["first"];
    let Some(uploads) = uploads(first) else {
        return vec![Rule::S19.issue("首单原件列表错误，请按位置补齐并重新绑定")];
    };
    let cases = plan["cases"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let sources = &first["workbook_sources"];
    let mut found = Vec::new();
    for (i, case) in cases.iter().enumerate() {
        if !uploads.is_empty() && case["kind"] == "positive" && case.get("entry").is_none() {
            for (field, _) in workbooks(&case["expected"]) {
                if sources.get(field).is_none()
                    && (same_first(first, case)
                        || first["expected"][field].get("$sha256").is_some())
                {
                    found.push(Rule::S19.issue(format!(
                        "cases[{i}].expected.{field} 缺少签前工作簿来源，请交接封存凭据"
                    )));
                }
            }
        }
    }
    for (field, source) in sources.as_object().into_iter().flatten() {
        let failure = |why: &str| Rule::S19.issue(format!("first.workbook_sources.{field} {why}"));
        let Some(index) = source["case_index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
        else {
            found.push(failure("缺少公开正例位置，请重新绑定"));
            continue;
        };
        let Some(case) = cases.get(index) else {
            found.push(failure("公开正例位置不存在，请重新绑定"));
            continue;
        };
        let expected = &case["expected"][field]["$workbook"];
        let modes = &definition["contract"]["delivery_modes"];
        let responses = |value: &Value| value["responses"].as_array().cloned().unwrap_or_default();
        let schema = &definition["contract"]["service_schema"]["output_schema"];
        if source["case_sha256"] != configuration_hash(case) {
            found.push(failure(&format!(
                "公开正例内容摘要不符，请重新绑定 cases[{index}]（case_sha256={}）",
                configuration_hash(case)
            )));
            continue;
        }
        if uploads.is_empty()
            || !same_first(first, case)
            || mode(first, modes) != mode(case, modes)
            || responses(first) != responses(case)
            || source["service"] != plan["service"]
            || source["version"] != plan["version"]
            || !shaped(expected)
            || schema["properties"].get(field).is_none()
            || !schema["required"]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|f| f == field))
        {
            found.push(failure(
                "与公开正例的服务、输入、原件位置或内容、作答或目标字段不符，请重新绑定",
            ));
            continue;
        }
        if source["kind"] == "trial" {
            if !trial_source || first["expected"].get(field).is_some() {
                found.push(failure(
                    "当前计划无带件动态绑定能力或字段已签摘要，请交主管核对来源",
                ));
            }
            continue;
        }
        let sha = &source["sha256"];
        let basis = &source["basis"];
        let sheets_match = basis["workbook"]["sheets"]
            .as_array()
            .zip(expected["sheets"].as_array())
            .is_some_and(|(sheets, signed)| {
                sheets.len() == signed.len()
                    && sheets.iter().zip(signed).all(|(sheet, expected)| {
                        ["name", "columns", "rows"]
                            .iter()
                            .all(|k| sheet[*k] == expected[*k])
                            && expected["start"].as_str().is_none_or(|start| start == "A1")
                    })
            });
        if source["kind"] != "generated"
            || !sha.as_str().is_some_and(is_digest)
            || first["expected"][field]["$sha256"] != *sha
            || uploads
                .iter()
                .any(|f| f.0 == &source["material_id"] || f.2 == sha)
            || !sheets_match
            || !basis["service_source"].as_str().is_some_and(is_digest)
            || ![
                "service_material_id",
                "output_path",
                "generator",
                "filename",
            ]
            .iter()
            .all(|key| text_cell(&basis[*key]))
            || !["generation_command", "replay_command", "material_id"]
                .iter()
                .all(|key| text_cell(&source[*key]))
            || source["generation_command"] == source["replay_command"]
        {
            found.push(failure(
                "签前生成摘要、计划参数或重放依据无效，请重新生成并补取回执",
            ));
        }
    }
    found
}

pub(super) fn sealed_sources(
    workspace: &Workspace,
    engine: &Engine,
    project: &str,
    instance: &str,
    definition: &Value,
) -> Vec<String> {
    let plan = &definition["verification"];
    let first = &plan["first"];
    let mut found = Vec::new();
    if first["workbook_sources"].is_object() {
        for (index, file) in first["files"].as_array().into_iter().flatten().enumerate() {
            let valid = file["material_id"]
                .as_str()
                .and_then(|id| engine.describe_material(project, id).ok())
                .is_some_and(|reference| {
                    !reference.purpose.starts_with("holdout:") && file["sha256"] == reference.sha256
                });
            if !valid {
                found.push(Rule::S19.issue(format!(
                    "first.files[{index}] 与项目封存原件不符，请补齐或重新绑定"
                )));
            }
        }
    }
    found.extend(
        first["workbook_sources"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, source)| source["kind"] == "generated")
            .filter_map(|(field, source)| {
                let check = || -> Result<()> {
                    let basis = &source["basis"];
                    // Resolve operations independently per field, even when another
                    // field already failed contract checks.
                    let read = |key| {
                        crate::material_processor::workbook_receipt(
                            engine,
                            project,
                            instance,
                            text(source, key)?,
                            &basis["filename"],
                            &basis["workbook"],
                        )
                    };
                    let (generated, generation_step) = read("generation_command")?;
                    let (replay, replay_step) = read("replay_command")?;
                    let code =
                        engine.describe_material(project, text(basis, "service_material_id")?)?;
                    require(
                        !code.purpose.starts_with("holdout:")
                            && code.sha256 == text(basis, "service_source")?,
                        "无法核对已冻结服务生成路径，请补取同版服务构建来源",
                    )?;
                    code.verify(&engine.read_material(&code)?)?;
                    require(
                        generated.material_id == text(source, "material_id")?
                            && generated.sha256 == text(source, "sha256")?
                            && replay.sha256 == generated.sha256
                            && replay_step == generation_step
                            && source["generation_command"] != source["replay_command"],
                        "封存工作簿与生成或重放回执不符，请重新生成",
                    )?;
                    service_output(workspace, engine, project, definition, field, source)
                };
                check().err().map(|e| {
                    Rule::S19.issue(format!("first.workbook_sources.{field} {}", e.message))
                })
            }),
    );
    found
}

/// Pin both completed executions to the same signed case and output digest.
/// Either execution can come from an authorized workbench or a managed build.
fn service_output(
    workspace: &Workspace,
    engine: &Engine,
    project: &str,
    definition: &Value,
    field: &str,
    source: &Value,
) -> Result<()> {
    let basis = &source["basis"];
    let missing = "缺少可追溯的同版服务实际输出凭据，请交主管补齐签前服务字节复现依据";
    let replay = &basis["service_replay"];
    require(replay.is_object(), missing)?;
    let original = service_execution(
        workspace,
        engine,
        project,
        definition,
        field,
        source,
        &basis["service_trial"],
    )?;
    let repeated = service_execution(
        workspace, engine, project, definition, field, source, replay,
    )
    .map_err(|mut error| {
        error.message = format!(
            "签前服务重放未通过：{}，请交主管核对服务字节复现依据",
            error.message
        );
        error
    })?;
    require(
        original != repeated,
        "签前服务重放须使用独立请求，请交主管补齐同参重放凭据",
    )
}

fn service_execution(
    workspace: &Workspace,
    engine: &Engine,
    project: &str,
    definition: &Value,
    field: &str,
    source: &Value,
    witness: &Value,
) -> Result<String> {
    let basis = &source["basis"];
    let plan = &definition["verification"];
    let missing = "缺少可追溯的同版服务实际输出凭据，请交主管补齐签前服务字节复现依据";
    if witness.get("request_id").is_some() {
        let archive = engine.describe_material(project, text(witness, "archive_material_id")?)?;
        let sample = source["case_index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| plan["cases"].get(i))
            .filter(|case| case["kind"] == "positive")
            .ok_or_else(|| err("invalid_params", missing))?;
        check_handler(engine, project, &archive, source)?;
        let output = crate::services::release::workbook_request(
            workspace,
            engine,
            source,
            witness,
            sample,
            super::super::case_files::mode(sample, &definition["contract"]["delivery_modes"]),
            field,
        )?;
        output.verify(&engine.read_material(&output)?)?;
        return Ok(text(witness, "request_id")?.to_owned());
    }
    let candidate = stored_service_build(engine, witness, missing)?;
    let archive: MaterialRef =
        serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
    let trial = &candidate["trial"];
    let sample: MaterialRef =
        serde_json::from_value(candidate["sample"].clone()).map_err(storage)?;
    require(
        archive.project_id == project
            && sample.project_id == project
            && sample.purpose == "trial"
            && candidate["build_id"] == witness["build_id"]
            && trial["archive_sha256"] == archive.sha256
            && basis["generator"] == archive.sha256,
        "服务输出凭据与项目或冻结构建不符，请重新绑定",
    )?;
    let report = engine.read_material(&sample)?;
    sample.verify(&report)?;
    require(
        serde_json::from_slice::<Value>(&report).ok().as_ref() == Some(trial),
        missing,
    )?;
    check_handler(engine, project, &archive, source)?;
    let index = |value: &Value| {
        value
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| err("invalid_params", missing))
    };
    let sample = &plan["cases"][index(&source["case_index"])?];
    let prior = index(&witness["case_index"])?;
    let row = &trial["cases"][prior];
    let product = super::super::service_trial::workbook_product(row, field);
    let uploads =
        super::super::case_files::uploads(sample).ok_or_else(|| err("invalid_params", missing))?;
    require(
        sample["kind"] == "positive"
            && candidate["plan"]["cases"][prior] == *sample
            && candidate["plan"]["service"] == source["service"]
            && candidate["plan"]["version"] == source["version"]
            && row["passed"] == true
            && row["status"] == "completed"
            && row["kind"] == "positive"
            && row["service"] == source["service"]
            && row["version"] == source["version"]
            && row["input"] == sample["input"]
            && row["interaction_mode"]
                == super::super::case_files::mode(
                    sample,
                    &definition["contract"]["delivery_modes"],
                )
            && row["digest"] == archive.sha256
            && row["input_sha256"] == json!(uploads.iter().map(|file| file.2).collect::<Vec<_>>())
            && row["project"] == trial["project"]
            && text(row, "request_id").is_ok()
            && row["operations"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(|op| op == "service.file"))
            && shaped(&sample["expected"][field]["$workbook"])
            && row["actual"][field] == sample["expected"][field]
            && product["kind"] == "final"
            && product["name"] == basis["filename"]
            && text(product, "file_id").is_ok()
            && product["revision"].as_u64().is_some_and(|rev| rev > 0)
            && product["sha256"] == source["sha256"],
        "服务实际输出的正例、目标工作簿或字节摘要不符，请重新绑定",
    )?;
    let file: MaterialRef =
        serde_json::from_value(row["products"][field].clone()).map_err(storage)?;
    require(
        file.project_id == project && file.purpose == "trial" && product["sha256"] == file.sha256,
        missing,
    )?;
    file.verify(&engine.read_material(&file)?)?;
    Ok(text(row, "request_id")?.to_owned())
}

fn stored_service_build(engine: &Engine, witness: &Value, missing: &str) -> Result<Value> {
    let build_id = witness["build_id"]
        .as_str()
        .filter(|id| id.starts_with("build:"))
        .ok_or_else(|| err("invalid_params", missing))?;
    engine
        .store
        .extension_state_get(NS, build_id)?
        .map(|record| record.value)
        .ok_or_else(|| err("invalid_params", missing))
}

fn check_handler(
    engine: &Engine,
    project: &str,
    archive: &MaterialRef,
    source: &Value,
) -> Result<()> {
    let basis = &source["basis"];
    require(
        archive.project_id == project
            && !archive.purpose.starts_with("holdout:")
            && basis["generator"] == archive.sha256,
        "封存构建归属或生成版本不符，请重新绑定",
    )?;
    let bytes = engine.read_material(archive)?;
    archive.verify(&bytes)?;
    let manifest = devdesk_adapters::domain_packages::ServiceBundle::manifest(&bytes)?;
    let service = manifest["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|service| {
            service["id"] == source["service"] && service["version"] == source["version"]
        })
        .ok_or_else(|| err("invalid_params", "封存构建不含同版服务，请重新绑定"))?;
    let runtime = &manifest["runtime"];
    let handler = text(service, "handler")?;
    let entry = runtime["handlers"][&handler]
        .get("entry")
        .unwrap_or(&runtime["entry"]);
    require(
        entry == &basis["output_path"]
            && entry
                .as_str()
                .is_some_and(|path| manifest["files"][path] == basis["service_source"]),
        "封存构建的服务处理器路径或摘要不符，请重新绑定",
    )
}

/// Exercise the same declaration and binding that the H1 and H2 gates use.
/// The caller feeds the result into the formal first-use ledger test.
#[cfg(test)]
pub(crate) fn synthetic_trial_binding(mut plan: Value) -> Result<(Value, Value)> {
    // Captured from SDK run_services using a synthetic service transport.
    let mut row: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/synthetic-signed-workbook-sdk-row.json"
    )))
    .unwrap();
    let attachment = &row["input_sha256"][0];
    let files = json!([{"material_id":"synthetic-source","name":"stock.csv","sha256":attachment}]);
    plan["first"]["files"] = files.clone();
    plan["first"]["expected"] = json!({"name":"trial"});
    let positive = json!({"kind":"positive","input":plan["first"]["input"],"files":files,
        "expected":{"name":"trial","detail":{"$workbook":{"sheets":[
            {"name":"Stock","columns":["Count"],"rows":[[7]]}]}}}});
    plan["first"]["workbook_sources"]["detail"] = json!({"kind":"trial","case_index":0,
        "case_sha256":configuration_hash(&positive),"service":plan["service"],"version":plan["version"]});
    plan["cases"] = json!([positive]);
    let definition = json!({"verification":plan,
        "contract":{"delivery_modes":["none"],"service_schema":{"min_files":1,"max_files":1,
            "output_schema":{"properties":{"detail":{"type":"string"}},"required":["detail"]}}}});
    assert!(issues(&definition, true, true).is_empty());
    assert!(!issues(&definition, true, false).is_empty());
    row["products"]["detail"]["sha256"] = row["workbook_products"]["detail"]["sha256"].clone();
    let mut trial = json!({"archive_sha256":row["digest"],"project":row["project"],"cases":[row]});
    let bound = |trial| super::super::service_trial::first_files(&definition, trial);
    let mut missing = trial.clone();
    missing["cases"][0]["products"] = Value::Null;
    assert!(bound(&missing).is_err());
    trial["first_files"] = bound(&trial)?;
    Ok((plan, trial))
}

#[cfg(test)]
pub(crate) fn synthetic_generated_binding(plan: Value) -> Result<(Value, Value)> {
    let (mut plan, mut trial) = synthetic_trial_binding(plan)?;
    let sha = trial["first_files"]["detail"].clone();
    plan["first"]["workbook_sources"]["detail"]["kind"] = json!("generated");
    plan["first"]["expected"]["detail"] = json!({"$sha256":sha});
    trial["cases"][0]
        .as_object_mut()
        .unwrap()
        .remove("first_files");
    let definition = json!({"verification":plan});
    let first_files = |trial| super::super::service_trial::first_files(&definition, trial);
    let mut changed = trial.clone();
    let wrong_sha = json!("f".repeat(64));
    for pointer in [
        "/cases/0/workbook_products/detail/sha256",
        "/cases/0/workbooks/0/sha256",
        "/cases/0/products/detail/sha256",
    ] {
        *changed.pointer_mut(pointer).unwrap() = wrong_sha.clone();
    }
    assert!(
        first_files(&changed)
            .unwrap_err()
            .message
            .contains("摘要与签署不同")
    );
    trial["first_files"] = first_files(&trial)?;
    Ok((plan, trial))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn design(first: Value, case: Value) -> Value {
        json!({"verification":{"kind":"service","first":{"input":{"n":1},"expected":first},
            "cases":[{"kind":"regression","input":{"n":1},"expected":{"sheet":case}}]}})
    }

    fn book() -> Value {
        json!({"$workbook":{"sheets":[{"name":"清单","columns":["名称","数量"],"rows":[["a",1],["b",null]]}]}})
    }

    #[test]
    fn workbook_source_requires_a_sealed_execution_of_the_declared_handler() -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            crate::Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters())?;
        let project = workspace.dispatch(
            "project.create",
            json!({"command_id":devdesk_core::id(),"payload":{"title":"Workbook source evidence"}}),
        )?;
        let project = project["id"].as_str().unwrap();
        let engine = workspace.project_engine(Some(project))?;
        let build_id = "build:synthetic:prior";
        let path = "services/stock/handler.mjs";
        let code = MaterialRef::digest(b"synthetic service handler");
        let manifest = json!({"services":[{"id":"demo.record","version":1,"handler":"stock"}],
            "runtime":{"handlers":{"stock":{"entry":path}}},"files":{(path):code}});
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        let archive = engine.seal_material(
            project,
            "candidate.zip",
            "package",
            &zip.finish().unwrap().into_inner(),
        )?;
        // A synthetic Host observation at the stored build boundary. XLSX
        // encoding and comparison run in the maintained Python specialist test.
        let bytes = br#"{"format": "0.0", "sheets": [{"columns": ["Count"], "name": "Stock", "rows": [[7]]}]}"#;
        let product = engine.seal_material(project, "stock.txt", "trial", bytes)?;
        let (plan, mut trial) = synthetic_trial_binding(
            json!({"service":"demo.record","version":1,"first":{"input":{"name":"trial"}}}),
        )?;
        assert_eq!(trial["first_files"]["detail"], product.sha256);
        trial["archive_sha256"] = json!(archive.sha256);
        trial["cases"][0]["digest"] = json!(archive.sha256);
        trial["cases"][0]["products"]["detail"] = json!(product);
        trial["cases"][0]["workbook_products"]["detail"]["name"] = json!(product.name);
        let sample = engine.seal_material(
            project,
            "trial.json",
            "trial",
            &serde_json::to_vec(&trial).unwrap(),
        )?;
        let candidate = json!({"build_id":build_id,"sample":sample,"archive":archive,"trial":trial,"plan":plan});
        engine
            .store
            .extension_state_put(NS, build_id, Some(0), &candidate)?;
        let mut source = plan["first"]["workbook_sources"]["detail"].clone();
        source["sha256"] = json!(product.sha256);
        source["basis"] = json!({"generator":archive.sha256,"output_path":path,
            "service_source":code,"filename":product.name});
        let fail = |source: &Value| {
            service_execution(
                &workspace,
                &engine,
                project,
                &json!({"verification":plan,"contract":{"delivery_modes":["none"]}}),
                "detail",
                source,
                &source["basis"]["service_trial"],
            )
            .unwrap_err()
            .message
        };
        assert!(fail(&source).contains("缺少可追溯"));
        source["basis"]["service_trial"] = json!({"build_id":build_id,"case_index":0});
        service_execution(
            &workspace,
            &engine,
            project,
            &json!({"verification":plan,"contract":{"delivery_modes":["none"]}}),
            "detail",
            &source,
            &source["basis"]["service_trial"],
        )?;
        source["basis"]["output_path"] = json!("other.mjs");
        assert!(fail(&source).contains("处理器路径"));
        source["basis"]["output_path"] = json!(path);
        source["sha256"] = json!("c".repeat(64));
        assert!(fail(&source).contains("字节摘要"));
        Ok(())
    }

    #[test]
    fn signing_reads_workbench_output_before_any_managed_candidate_exists() -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            crate::Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters())?;
        let project = workspace.dispatch(
            "project.create",
            json!({"command_id":devdesk_core::id(),"payload":{"title":"Workbook pre-sign handoff"}}),
        )?;
        let project = project["id"].as_str().unwrap();
        let engine = workspace.project_engine(Some(project))?;
        let testing = workspace.dispatch(
            "project.create",
            json!({"command_id":devdesk_core::id(),"payload":{"title":"Authorized test project"}}),
        )?;
        let testing = testing["id"].as_str().unwrap();
        let test_engine = workspace.project_engine(Some(testing))?;
        let path = "runtime/worker.wasm";
        let handler = include_bytes!("../../../../../../tests/fixtures/workbook-replay-worker.wat");
        let code = engine.seal_material(project, "worker.wasm", "source", handler)?;
        let manifest = json!({"format":2,"id":"demo","version":"1.0.0","domain_protocol":3,
            "requires":{"handlers":[],"extensions":[]},
            "services":[{"id":"demo.record","version":1,"title":"Stock","handler":"demo.stock",
                "modes":["interactive"],"min_files":1,"max_files":1,
                "input_schema":{"type":"object"},"output_schema":{"type":"object"}}],
            "runtime":{"entry":path,"handlers":{"demo.stock":{}}},"files":{(path):code.sha256}});
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [
            ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
            (path, handler.to_vec()),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let archive = engine.seal_material(project, "stock.zip", "package", &bytes)?;
        let packages = workspace.domain_packages()?;
        let installed = packages.install(&bytes)?;
        assert_eq!(installed["digest"], archive.sha256);
        packages.activate(&archive.sha256, packages.epoch()?, |_| Ok(()), |_| Ok(()))?;
        packages.bind_project(testing, &archive.sha256)?;

        let input = engine.seal_material(project, "stock.csv", "input", b"Count\n7\n")?;
        let test_input = engine.share_material(&test_engine, &input, "grant-input", "operator")?;
        let files =
            json!([{"material_id":input.material_id,"name":input.name,"sha256":input.sha256}]);
        let mut sample = json!({"kind":"positive","input":{"name":"trial"},"files":files,
            "responses":[{"role":"requester","action":"confirm","answer":{"values":{}}}],
            "expected":{"detail":{"$workbook":{"sheets":[{"name":"Stock","columns":["Count"],"rows":[[7]]}]}}}});
        let definition = |sample: &Value| json!({"verification":{"cases":[sample]},"contract":{"delivery_modes":["interactive"]}});
        let complete = |input: &Value| {
            crate::services::release::complete_workbench_workbook(&workspace, &test_input, input)
        };
        let (request, output) = complete(&sample["input"])?;
        let witness = |request, material: &MaterialRef| {
            json!({"archive_material_id":archive.material_id,
                "output_material_id":material.material_id,"request_id":request})
        };
        let mut source = json!({"service":"demo.record","version":1,"case_index":0,"sha256":output.sha256,
            "basis":{"generator":archive.sha256,"output_path":path,"service_source":code.sha256,
                "filename":output.name,"service_trial":witness(request.clone(), &output)}});
        let check = |sample: &Value, source: &Value| {
            service_output(
                &workspace,
                &engine,
                project,
                &definition(sample),
                "detail",
                source,
            )
        };
        assert!(
            check(&sample, &source)
                .unwrap_err()
                .message
                .contains("交主管")
        );

        let (replay, repeated) = complete(&sample["input"])?;
        assert_eq!(output.sha256, repeated.sha256);
        let shared_replay =
            test_engine.share_material(&engine, &repeated, "grant-replay", "operator")?;
        source["basis"]["service_replay"] = witness(replay, &shared_replay);
        assert!(
            check(&sample, &source)
                .unwrap_err()
                .message
                .contains("成品授权")
        );
        let grant = test_engine.share_material(&engine, &output, "grant-output", "operator")?;
        source["basis"]["service_trial"] = witness(request, &grant);
        check(&sample, &source)?;

        let mut duplicate = source.clone();
        duplicate["basis"]["service_replay"] = duplicate["basis"]["service_trial"].clone();
        assert!(
            check(&sample, &duplicate)
                .unwrap_err()
                .message
                .contains("独立请求")
        );
        let mut correction = sample.clone();
        correction["responses"][0]["answer"]["values"]["1:count"] = json!(8);
        assert!(
            check(&correction, &source)
                .unwrap_err()
                .message
                .contains("作答")
        );
        for (pointer, replacement) in [
            ("/input/name", json!("other")),
            ("/files/0/material_id", json!("other")),
            ("/files/0/sha256", json!("e".repeat(64))),
        ] {
            let mut changed = sample.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            assert!(
                check(&changed, &source)
                    .unwrap_err()
                    .message
                    .contains("重新绑定")
            );
        }
        source["sha256"] = json!("c".repeat(64));
        assert!(
            check(&sample, &source)
                .unwrap_err()
                .message
                .contains("摘要不符")
        );
        sample["input"]["unstable"] = json!(true);
        let (first, first_output) = complete(&sample["input"])?;
        let (second, second_output) = complete(&sample["input"])?;
        assert_ne!(first_output.sha256, second_output.sha256);
        let first_grant =
            test_engine.share_material(&engine, &first_output, "unstable-first", "operator")?;
        let second_grant =
            test_engine.share_material(&engine, &second_output, "unstable-replay", "operator")?;
        source["sha256"] = json!(first_output.sha256);
        source["basis"]["service_trial"] = witness(first, &first_grant);
        source["basis"]["service_replay"] = witness(second, &second_grant);
        assert!(
            check(&sample, &source)
                .unwrap_err()
                .message
                .contains("摘要不符")
        );
        Ok(())
    }

    #[test]
    fn a_whole_workbook_is_signed_in_a_case_and_never_in_the_first_order() {
        assert!(issues(&design(json!({}), book()), false, false).is_empty());
        assert!(issues(&design(json!({}), json!({"$sha256":"a"})), false, false).is_empty());
        let refused = issues(&design(json!({"sheet":book()}), book()), false, false);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].starts_with("[S19] first.expected.sheet"));
    }

    #[test]
    fn a_workbook_the_runner_cannot_compare_is_refused_at_design() {
        for (pointer, bad) in [
            ("/$workbook/sheets", json!([])),
            ("/$workbook/sheets/0/name", json!("")),
            ("/$workbook/sheets/0/columns", json!([])),
            ("/$workbook/sheets/0/rows", json!([["a"]])),
            ("/$workbook/sheets/0/rows", Value::Null),
        ] {
            let mut wrong = book();
            *wrong.pointer_mut(pointer).unwrap() = bad;
            assert_eq!(
                issues(&design(json!({}), wrong), false, false).len(),
                1,
                "{pointer}"
            );
        }
    }

    #[test]
    fn the_case_that_proves_the_first_order_keeps_its_file_digest() {
        let mut design = design(json!({}), book());
        design["verification"]["cases"][0]["kind"] = json!("positive");
        assert_eq!(issues(&design, false, false).len(), 1);
        design["verification"]["cases"][0]["files"] = json!([{"sha256":"b"}]);
        assert!(issues(&design, false, false).is_empty());
    }
    #[test]
    fn attached_source_is_resolved_at_signing_and_trial_evidence_is_deferred() {
        let source_file =
            json!({"material_id":"source","name":"readings.csv","sha256":"b".repeat(64)});
        let mut design = design(json!({}), book());
        design["contract"] = json!({"service_schema":{"min_files":1,"max_files":1,
            "output_schema":{"properties":{"sheet":{}},"required":["sheet"]}}});
        let plan = &mut design["verification"];
        plan["service"] = json!("synthetic.test");
        plan["version"] = json!(1);
        plan["cases"][0]["kind"] = json!("positive");
        plan["cases"][0]["files"] = json!([source_file]);
        plan["first"]["files"] = json!([source_file]);
        assert!(issues(&design, true, false)[0].contains("签前工作簿来源"));
        let plan = &mut design["verification"];
        plan["first"]["workbook_sources"]["sheet"] = json!({
            "kind":"trial","case_index":0,"case_sha256":configuration_hash(&plan["cases"][0]),
            "service":"synthetic.test","version":1
        });
        assert!(issues(&design, true, false)[0].contains("无带件动态绑定能力"));
        assert!(issues(&design, true, true).is_empty());
        for (pointer, replacement) in [
            ("/verification/first/input/n", json!(2)),
            ("/verification/first/files/0/sha256", json!("c".repeat(64))),
            (
                "/verification/first/workbook_sources/sheet/case_index",
                json!(1),
            ),
            (
                "/verification/first/workbook_sources/sheet/version",
                json!(2),
            ),
        ] {
            let mut changed = design.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            assert!(
                issues(&changed, true, true)[0].contains("重新绑定"),
                "{pointer}"
            );
        }

        let plan = &mut design["verification"];
        let sha = "a".repeat(64);
        plan["first"]["expected"]["sheet"] = json!({"$sha256":sha});
        let source = &mut plan["first"]["workbook_sources"]["sheet"];
        source["kind"] = json!("generated");
        source["sha256"] = json!(sha);
        source["material_id"] = json!("generated");
        source["generation_command"] = json!("workbook-generate");
        source["replay_command"] = json!("workbook-replay");
        source["basis"] = json!({
            "service_material_id":"handler","service_source":"d".repeat(64),
            "output_path":"render", "generator":"pinned-sdk", "filename":"stock.xlsx",
            "workbook": book()["$workbook"],
        });
        assert!(issues(&design, true, false).is_empty());
        design["verification"]["first"]["workbook_sources"]["sheet"]["basis"]["workbook"]["sheets"]
            [0]["rows"][0][1] = json!(2);
        assert!(issues(&design, true, false)[0].contains("重新生成"));
    }
}
