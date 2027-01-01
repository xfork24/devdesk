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
            || uploads.iter().any(|f| f.0 == &source["material_id"])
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

pub(super) fn sealed_sources(engine: &Engine, project: &str, definition: &Value) -> Vec<String> {
    let first = &definition["verification"]["first"];
    if first["workbook_sources"].is_object() {
        for (index, file) in first["files"].as_array().into_iter().flatten().enumerate() {
            let valid = file["material_id"]
                .as_str()
                .and_then(|id| engine.describe_material(project, id).ok())
                .is_some_and(|reference| {
                    !reference.purpose.starts_with("holdout:") && file["sha256"] == reference.sha256
                });
            if !valid {
                return vec![Rule::S19.issue(format!(
                    "first.files[{index}] 与项目封存原件不符，请补齐或重新绑定"
                ))];
            }
        }
    }
    first["workbook_sources"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, source)| source["kind"] == "generated")
        .filter_map(|(field, source)| {
            let check = || -> Result<()> {
                let basis = &source["basis"];
                let code =
                    engine.describe_material(project, text(basis, "service_material_id")?)?;
                require(
                    !code.purpose.starts_with("holdout:")
                        && code.sha256 == text(basis, "service_source")?,
                    "无法核对已冻结服务生成路径，请补取同版服务构建来源",
                )?;
                code.verify(&engine.read_material(&code)?)?;
                let read = |key| {
                    crate::material_processor::workbook_receipt(
                        engine,
                        project,
                        text(source, key)?,
                        &basis["filename"],
                        &basis["workbook"],
                    )
                };
                let generated = read("generation_command")?;
                let replay = read("replay_command")?;
                require(
                    generated.material_id == text(source, "material_id")?
                        && generated.sha256 == text(source, "sha256")?
                        && replay.sha256 == generated.sha256,
                    "封存工作簿与生成或重放回执不符，请重新生成",
                )?;
                Ok(())
            };
            check()
                .err()
                .map(|e| Rule::S19.issue(format!("first.workbook_sources.{field} {}", e.message)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design(first: Value, case: Value) -> Value {
        json!({"verification":{"kind":"service","first":{"input":{"n":1},"expected":first},
            "cases":[{"kind":"regression","input":{"n":1},"expected":{"sheet":case}}]}})
    }

    fn book() -> Value {
        json!({"$workbook":{"sheets":[{"name":"清单","columns":["名称","数量"],"rows":[["a",1],["b",null]]}]}})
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
