//! An analyst can reuse the exact reviewed service design in spec.lint.
//! Only the current execution's draft is eligible. The signed output still
//! passes the normal schema, digest, domain, review and confirmation gates.
use super::*;

const REUSE: &str = "$reviewed_draft";
const HINT: &str = r#"签署时可用 spec.lint 检查本步骤输出，value 传 {"$reviewed_draft":true,"coverage":…,"resolutions":…,"complete":…,"open":…}。只填写这四项新增内容，平台从当前冻结 draft 逐字复制原字段，检查成功后用 output_reference 提交。发现原稿有问题应交主管返工。"#;

pub(super) fn prepare(
    draft: Option<&Value>,
    output: bool,
    value: &Value,
) -> Result<(Option<Value>, Vec<String>)> {
    let draft = draft
        .filter(|d| d["verification"]["kind"] == "service" && d["blueprint"]["items"].is_array());
    let mut notes = Vec::new();
    let mut expanded = None;
    if let Some(draft) = draft {
        if value.get(REUSE).is_some() {
            require(
                output && value[REUSE] == true,
                "只能在本步骤签署稿输出中显式引用已复核的 draft",
            )?;
            let mut full = draft.clone();
            for (k, v) in value.as_object().unwrap() {
                if k == REUSE {
                    continue;
                }
                require(
                    matches!(k.as_str(), "coverage" | "resolutions" | "complete" | "open")
                        && draft.get(k).is_none(),
                    format!("不允许覆盖已复核设计或添加未知字段 {k}。{HINT}"),
                )?;
                full[k] = v.clone();
            }
            expanded = Some(full);
        } else if output || value["verification"]["kind"] == "service" {
            notes.push(HINT.to_owned());
        }
    } else if value.get(REUSE).is_some() {
        return Err(err(
            "invalid_params",
            "本步骤没有可引用的已复核服务设计 draft",
        ));
    }
    Ok((expanded, notes))
}

// Shared by design lint and the pre-signature check. A result the case
// itself supplies is not independent evidence of recognition.
pub(super) fn issues(d: &Value) -> Vec<String> {
    let mut notes = Vec::new();
    let schema = &d["contract"]["service_schema"];
    let rpc = d["contract"]["requires_rpc"].as_array();
    let operations = schema["operations"].as_object();
    for (name, target) in [
        ("state_get", "query.domain.entity"),
        ("state_put", "domain.entity.put"),
    ] {
        if rpc.is_some_and(|list| list.iter().any(|item| item == target))
            && !operations.is_some_and(|ops| {
                ops.values()
                    .any(|op| op["target"] == target && op["effect"] == name)
            })
        {
            notes.push(format!("requires_rpc 声明了 {target}，service_schema.operations 却缺少 {name}。检查实际持久化路径，读取与写入要各自声明一个命名操作。仅声明 RPC 无法授予服务该操作。"));
        }
    }
    let verification = &d["verification"];
    let cases = verification["cases"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let files = |c: &Value| c["files"].as_array().is_some_and(|a| !a.is_empty());

    let ocr = schema["materials"]
        .as_array()
        .is_some_and(|m| m.iter().any(|v| v == "recognize"));
    if !ocr {
        return notes;
    }
    for (i, c) in cases.iter().enumerate() {
        if c["kind"] != "holdout" {
            continue;
        }
        let same_submission = cases.iter().any(|p| {
            p["kind"] == "positive"
                && files(p)
                && p["input"] == c["input"]
                && p["expected"]["rows"].is_array()
                && p["expected"]["rows"] == c["expected"]["rows"]
        });
        if same_submission && !files(c) {
            notes.push(format!("cases[{i}] 留验与带图正例输入及预期行相同，却没有图。独立环境只会提交 holdout.files 中封存的真实材料，Host 委派时自动剔除留验。请索取封存引用，不能调低 min_files 代替上传。"));
        }
        if c["files"].as_array().is_some_and(|hidden| {
            hidden.iter().any(|f| {
                f["sha256"].is_string()
                    && cases
                        .iter()
                        .filter(|x| x["kind"] != "holdout")
                        .chain(verification.get("first"))
                        .any(|x| {
                            x["files"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|seen| seen["sha256"] == f["sha256"]))
                        })
            })
        }) {
            notes.push(format!(
                "cases[{i}] 留验文件与已交付样本摘要相同，需另选独立材料。"
            ));
        }
    }
    for (label, c) in cases
        .iter()
        .enumerate()
        .filter(|(_, c)| c["kind"] == "positive")
        .map(|(i, c)| (format!("cases[{i}]"), c))
        .chain(verification.get("first").map(|c| ("first".to_owned(), c)))
    {
        if answer_supplies_expected_cell(c) {
            notes.push(format!(r#"{label} 把应由 OCR 识别的预期格值写进了确认答复。待确认格按原值确认时提交空的更正，真值只写在 expected，实际更正另用独立回归用例。"#));
        }
    }
    notes
}

/// Whether a signed answer already carries a value the trial expects the service
/// to read. Cell answers are text maps keyed `row:field` (service-page.md); the
/// names of the map and of the result table are the service's own.
fn answer_supplies_expected_cell(case: &Value) -> bool {
    let tables: Vec<&Vec<Value>> = case["expected"]
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.values())
        .filter_map(Value::as_array)
        .collect();
    let expects = |index: u64, field: &str, value: &Value| {
        tables.iter().any(|rows| {
            rows.iter().enumerate().any(|(at, row)| {
                row["row"].as_u64().unwrap_or(at as u64 + 1) == index
                    && [&row["values"][field], &row[field]].contains(&value)
            })
        })
    };
    case["responses"].as_array().into_iter().flatten().any(|r| {
        r["answer"]
            .as_object()
            .into_iter()
            .flat_map(|answer| answer.values())
            .filter_map(Value::as_object)
            .flatten()
            .any(|(key, value)| {
                key.split_once(':').is_some_and(|(index, field)| {
                    value.as_str().is_some_and(|s| !s.is_empty())
                        && index
                            .parse()
                            .is_ok_and(|index| expects(index, field, value))
                })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design() -> Value {
        json!({"blueprint":{"items":[]},"verification":{"kind":"service","cases":[
            {"kind":"positive","expected":{"rows":[{}]},"files":[{}]}, {"kind":"holdout","expected":{"rows":[{}]},"files":[]}],
            "first":{"expected":{"rows":[{"values":{"a":"X"}}]},"responses":[{"role":"requester","action":"confirm","answer":{"values":{"1:a":"X"}}}]}},
            "contract":{"requires_rpc":["domain.entity.put"],"service_schema":{"materials":["recognize"]}}})
    }

    #[test]
    fn expansion_keeps_the_frozen_design_and_requires_normal_validation() {
        let draft = design();
        let (full, notes) = prepare(
            Some(&draft),
            true,
            &json!({"$reviewed_draft":true, "coverage":[]}),
        )
        .unwrap();
        let mut want = draft.clone();
        want["coverage"] = json!([]);
        assert_eq!(full.unwrap(), want);
        assert!(notes.is_empty());
        assert_eq!(issues(&draft).len(), 3);
        assert!(draft.get("coverage").is_none());
    }

    #[test]
    fn cannot_replace_design_or_expand_from_another_source() {
        let draft = design();
        for key in ["contract", "verification", "other"] {
            assert!(
                prepare(
                    Some(&draft),
                    true,
                    &json!({"$reviewed_draft":true,(key):{}})
                )
                .is_err()
            );
        }
        let marker = json!({"$reviewed_draft":true});
        assert!(prepare(None, true, &marker).is_err());
        assert!(prepare(Some(&draft), false, &marker).is_err());
    }

    #[test]
    fn review_uses_actual_operations_files_and_answers() {
        let mut draft = design();
        let (full, notes) = prepare(None, false, &draft).unwrap();
        assert!(full.is_none());
        assert!(notes.is_empty());
        assert_eq!(issues(&draft).len(), 3);
        draft["contract"]["service_schema"]["operations"] =
            json!({"put":{"effect":"state_put","target":"domain.entity.put"}});
        draft["verification"]["cases"][1]["files"] = json!([{}]);
        draft["verification"]["first"]["responses"][0]["answer"]["values"] = json!({});
        assert!(issues(&draft).is_empty());
        draft["verification"]["cases"][0]["files"][0]["sha256"] = json!("a");
        draft["verification"]["cases"][1]["files"][0]["sha256"] = json!("a");
        assert_eq!(issues(&draft).len(), 1);
        draft["verification"]["cases"][1]["files"] = json!([]);
        draft["verification"]["cases"][1]["input"] = json!({"action":"lookup"});
        assert!(issues(&draft).is_empty());
    }

    #[test]
    fn ocr_answers_are_checked_by_case_row_and_field() {
        let mut c = design()["verification"]["first"].clone();
        assert!(answer_supplies_expected_cell(&c));
        for corrections in [
            json!({}),
            json!({"2:a":"X"}),
            json!({"1:b":"X"}),
            json!({"1:a":""}),
        ] {
            c["responses"][0]["answer"]["values"] = corrections;
            assert!(!answer_supplies_expected_cell(&c));
        }
        // The names of the result table, the answer map, the role and the
        // action belong to each service. Rows may be flat or number themselves.
        let mut other = json!({"expected":{"items":[{"vendor":"Acme"}]},"responses":[
            {"role":"reviewer","action":"accept","answer":{"fixes":{"1:vendor":"Acme"}}}]});
        assert!(answer_supplies_expected_cell(&other));
        other["expected"]["items"][0]["row"] = json!(0);
        assert!(!answer_supplies_expected_cell(&other));
        other["responses"][0]["answer"] = json!({"decision":"approve","note":"1:vendor"});
        assert!(!answer_supplies_expected_cell(&other));
    }
}
