//! An analyst can reuse the exact reviewed service design in spec.lint.
//! Only the current execution's draft is eligible. The signed output still
//! passes the normal schema, digest, domain, review and confirmation gates.
use super::*;
use crate::domains::release::rules::{Rule, returns_uncertain_values, service_operation_effects};
use std::collections::BTreeSet;

const REUSE: &str = "$reviewed_draft";
const HINT: &str = r#"签署时可用 spec.lint 检查本步骤输出，value 传 {"$reviewed_draft":true,"coverage":…,"resolutions":…,"complete":…,"open":…}。只填写这四项新增内容，平台从当前冻结 draft 逐字复制原字段，检查成功后用 output_reference 提交。发现原稿有问题应交主管返工。"#;

pub(super) fn prepare(
    draft: Option<&Value>,
    output: bool,
    ports: &[&str],
    value: &Value,
) -> Result<(Option<Value>, Vec<String>)> {
    let draft = draft
        .filter(|d| d["verification"]["kind"] == "service" && d["blueprint"]["items"].is_array());
    let mut notes = Vec::new();
    let mut expanded = None;
    if let Some(draft) = draft {
        if value.get(REUSE).is_some() {
            require(
                value[REUSE] == true,
                format!(
                    "{REUSE} 只接受布尔 true，\"true\"、false、数字等取值会被拒绝。{HINT} 若要提交完整全文，请去掉 {REUSE} 键，不带标记按完整全文照常校验。"
                ),
            )?;
            require(
                output,
                format!(
                    "{REUSE} 简写引用只适用于本步骤签署稿输出端口，本步骤签署稿输出的 delivery_ref 列表：{}。{HINT}",
                    ports.join("、")
                ),
            )?;
            let mut full = draft.clone();
            for (k, v) in value.as_object().unwrap() {
                if k == REUSE {
                    continue;
                }
                require(
                    matches!(k.as_str(), "coverage" | "resolutions" | "complete" | "open"),
                    format!(
                        "value 不能同时传 {REUSE} 与原稿字段或未知字段 {k}。两种可行修正：一是去掉 {REUSE} 键，按完整全文（不带标记）照常校验；二是改用只含布尔 {REUSE} 与准许追加字段的简写。{HINT}"
                    ),
                )?;
                require(
                    draft.get(k).is_none(),
                    format!(
                        "字段 {k} 属于已复核 draft，不允许覆盖：已复核字段逐字保留，只允许追加 draft 尚不存在的准许追加字段（coverage、resolutions、complete、open）。{HINT}"
                    ),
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
            format!(
                "本步骤没有可引用的已复核服务设计 draft，无法使用 {REUSE} 简写引用（如 {{\"$reviewed_draft\":true}}）。请先以完整全文（不带标记）建立草稿并正常校验，检查成功后用 output_reference 提交。"
            ),
        ));
    }
    Ok((expanded, notes))
}

/// S13, S14 and S16. A result the case itself supplies is not independent
/// evidence of what the service can do.
pub(super) fn issues(d: &Value) -> Vec<String> {
    let mut found = state_issues(d);
    let verification = &d["verification"];
    let cases = verification["cases"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let schema = &d["contract"]["service_schema"];
    for (i, case) in cases.iter().enumerate() {
        if case["kind"] == "holdout" {
            found.extend(holdout_issue(i, case, cases, verification, schema));
        }
    }
    // A person may enter any value the service does not read itself.
    if returns_uncertain_values(schema) {
        for (label, case) in cases
            .iter()
            .enumerate()
            .filter(|(_, c)| c["kind"] == "positive")
            .map(|(i, c)| (format!("cases[{i}]"), c))
            .chain(verification.get("first").map(|c| ("first".to_owned(), c)))
        {
            if answer_supplies_expected_cell(case) {
                found.push(Rule::S14.issue(format!("{label} 把应由平台识别的预期格值写进了确认答复。待确认格按原值确认时提交空的更正，真值只写在 expected，实际更正另用独立回归用例。")));
            }
        }
    }
    found
}

/// A platform RPC the service declares but no named operation calls, and reads
/// and writes of cross-request state that name different entity types.
fn state_issues(d: &Value) -> Vec<String> {
    let operations = d["contract"]["service_schema"]["operations"].as_object();
    let all = || operations.into_iter().flat_map(|ops| ops.values());
    let mut found: Vec<String> = d["contract"]["requires_rpc"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|target| {
            let effects = service_operation_effects(target);
            (!effects.is_empty()
                && !all().any(|op| {
                    op["target"] == target
                        && op["effect"].as_str().is_some_and(|e| effects.contains(&e))
                }))
            .then(|| Rule::S16.issue(format!(
                "requires_rpc 声明了 {target}，service_schema.operations 却没有调用它的命名操作（effect 可用 {}）。检查实际持久化路径，读取与写入要各自声明一个命名操作。仅声明 RPC 无法授予服务该操作。",
                effects.join("、")
            )))
        })
        .collect();
    let types = |effect: &str| -> BTreeSet<&str> {
        all()
            .filter(|op| op["effect"] == effect)
            .filter_map(|op| op["fixed"]["type_ref"].as_str())
            .collect()
    };
    let (read, written) = (types("state_get"), types("state_put"));
    if !read.is_empty() && !written.is_empty() && read != written {
        let list = |only: Vec<&&str>| only.into_iter().copied().collect::<Vec<_>>().join("、");
        found.push(Rule::S16.issue(format!(
            "读取和写入跨请求状态指向不同的实体类型（只读：{}；只写：{}）。成对的 state_get 与 state_put 的 fixed.type_ref 须取同一个值",
            list(read.difference(&written).collect()),
            list(written.difference(&read).collect())
        )));
    }
    found
}

/// The same way of using the service: the same input fields, with the same
/// value wherever the signed schema lists the choices.
fn same_use(a: &Value, b: &Value, schema: &Value) -> bool {
    let keys = |case: &Value| -> BTreeSet<String> {
        case["input"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.keys().cloned())
            .collect()
    };
    keys(a) == keys(b)
        && keys(a).iter().all(|key| {
            schema["input_schema"]["properties"][key]["enum"].is_null()
                || a["input"][key] == b["input"][key]
        })
}

fn holdout_issue(
    index: usize,
    case: &Value,
    cases: &[Value],
    verification: &Value,
    schema: &Value,
) -> Option<String> {
    let files = |c: &Value| c["files"].as_array().is_some_and(|a| !a.is_empty());
    if !files(case) {
        // What the public cases of the same use submit shows whether the
        // hold-out can be a real submission without files.
        let mut peers = cases
            .iter()
            .filter(|c| c["kind"] == "positive" || c["kind"] == "regression")
            .filter(|c| c.get("entry").is_none())
            .filter(|c| same_use(c, case, schema))
            .peekable();
        let needs_files = peers.peek().is_some() && peers.all(files);
        return needs_files.then(|| Rule::S13.issue(format!("cases[{index}] 留验与带文件的公开用例是同一种提交，却没有自己的文件。独立环境只会提交这条留验的 files 中封存的真实材料，Host 委派时自动剔除留验。请向申请人索取另一份材料并写入封存引用，不能调低 min_files 代替上传。")));
    }
    let public: BTreeSet<&str> = cases
        .iter()
        .filter(|c| c["kind"] != "holdout")
        .chain(verification.get("first"))
        .flat_map(|c| c["files"].as_array().into_iter().flatten())
        .filter_map(|f| f["sha256"].as_str())
        .collect();
    case["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["sha256"].as_str())
        .any(|sha| public.contains(sha))
        .then(|| {
            Rule::S13.issue(format!(
                "cases[{index}] 留验文件与已交付样本摘要相同，需另选独立材料。"
            ))
        })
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

    /// The delivery refs of the signing step's own output ports (synthetic).
    fn ports() -> Vec<&'static str> {
        vec!["d.signed:1"]
    }

    #[test]
    fn rejections_name_the_key_an_example_and_a_way_out() {
        let draft = design();
        let p = ports();
        // 标记取值非布尔 true：报错含确切键名、简写调用示例与「去掉该键按完整全文校验」。
        for bad in [json!("true"), json!(false), json!(1)] {
            let e = prepare(Some(&draft), true, &p, &json!({"$reviewed_draft":bad}))
                .unwrap_err()
                .to_string();
            assert!(e.contains("$reviewed_draft"), "{e}");
            assert!(e.contains("\"$reviewed_draft\":true"), "{e}");
            assert!(e.contains("去掉") && e.contains("完整全文"), "{e}");
        }
        // 端口不符：报错列出本步骤签署稿输出端口列表。
        let e = prepare(Some(&draft), false, &p, &json!({"$reviewed_draft":true}))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("$reviewed_draft") && e.contains("d.signed:1"),
            "{e}"
        );
        // 标记与原稿字段同传/未知字段：报错给出两种可行修正。
        let e = prepare(
            Some(&draft),
            true,
            &p,
            &json!({"$reviewed_draft":true,"verification":{}}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("去掉")
                && e.contains("完整全文")
                && e.contains("简写")
                && e.contains("coverage"),
            "{e}"
        );
        // 覆盖已复核字段：报错写明保护规则与准许追加字段清单。
        let mut reviewed = design();
        reviewed["open"] = json!([]);
        let e = prepare(
            Some(&reviewed),
            true,
            &p,
            &json!({"$reviewed_draft":true,"open":{}}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("不允许覆盖")
                && e.contains("逐字保留")
                && e.contains("coverage")
                && e.contains("resolutions")
                && e.contains("complete")
                && e.contains("open"),
            "{e}"
        );
        // 无稿可引：报错给出「先以完整全文（不带标记）建立草稿并正常校验」指引。
        let e = prepare(None, true, &p, &json!({"$reviewed_draft":true}))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("$reviewed_draft")
                && e.contains("完整全文")
                && e.contains("不带标记")
                && e.contains("草稿")
                && e.contains("校验"),
            "{e}"
        );
    }

    #[test]
    fn full_text_without_marker_still_validates_normally() {
        let draft = design();
        // 完整全文（不带标记）：照常按原规则校验，签署稿步骤只附 notes 提示。
        let (full, notes) = prepare(Some(&draft), true, &ports(), &draft).unwrap();
        assert!(full.is_none());
        assert_eq!(notes.len(), 1);
        // 非签署稿步骤且非服务设计全文：无 notes、无展开。
        let plain = json!({"verification":{"kind":"report"}});
        let (full, notes) = prepare(Some(&draft), false, &ports(), &plain).unwrap();
        assert!(full.is_none() && notes.is_empty());
    }

    #[test]
    fn expansion_keeps_the_frozen_design_and_requires_normal_validation() {
        let draft = design();
        let (full, notes) = prepare(
            Some(&draft),
            true,
            &ports(),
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
                    &ports(),
                    &json!({"$reviewed_draft":true,(key):{}})
                )
                .is_err()
            );
        }
        let marker = json!({"$reviewed_draft":true});
        assert!(prepare(None, true, &ports(), &marker).is_err());
        assert!(prepare(Some(&draft), false, &ports(), &marker).is_err());
    }

    #[test]
    fn review_uses_actual_operations_files_and_answers() {
        let mut draft = design();
        let (full, notes) = prepare(None, false, &ports(), &draft).unwrap();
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
    fn a_holdout_of_a_file_submission_needs_its_own_files_in_any_service() {
        // No recognition: the rule is about how the service is used.
        let mut d = json!({"contract":{"service_schema":{"max_files":3,"input_schema":{"properties":{
                "action":{"enum":["submit","lookup"]},"note":{"type":"string"}}}}},
            "verification":{"cases":[
                {"kind":"positive","input":{"action":"submit","note":"a"},"files":[{"sha256":"a"}],"expected":{"total":1}},
                {"kind":"positive","input":{"action":"lookup","note":"a"},"expected":{"total":1}},
                {"kind":"holdout","input":{"action":"submit","note":"b"},"expected":{"total":9}}]}});
        let found = issues(&d);
        assert!(
            found.len() == 1 && found[0].starts_with("[S13] cases[2]"),
            "{found:?}"
        );
        d["verification"]["cases"][2]["input"]["action"] = json!("lookup");
        assert!(issues(&d).is_empty());
        d["verification"]["cases"][2]["files"] = json!([{"sha256":"a"}]);
        assert!(issues(&d)[0].contains("摘要相同"));
        d["verification"]["cases"][2]["files"] = json!([{"sha256":"b"}]);
        assert!(issues(&d).is_empty());
    }

    #[test]
    fn a_read_and_its_paired_write_name_the_same_entity() {
        let op = |effect: &str, target: &str, kind: &str| {
            json!({"effect":effect,"target":target,
            "fixed":{"type_ref":format!("demo.{kind}:1")}})
        };
        let mut d = json!({"contract":{"requires_rpc":["query.domain.entity","domain.entity.put"],
            "service_schema":{"operations":{"load":op("state_get","query.domain.entity","ledger"),
                "save":op("state_put","domain.entity.put","ledger")}}}});
        assert!(issues(&d).is_empty());
        d["contract"]["service_schema"]["operations"]["save"] =
            op("state_put", "domain.entity.put", "ledgers");
        let found = issues(&d);
        assert!(
            found.len() == 1
                && found[0].starts_with("[S16]")
                && found[0].contains("demo.ledger:1")
                && found[0].contains("demo.ledgers:1"),
            "{found:?}"
        );
        // A declared RPC no operation calls; page queries are not service operations.
        d["contract"] = json!({"requires_rpc":["query.workspace","domain.workflow.start"]});
        let found = issues(&d);
        assert!(
            found.len() == 1 && found[0].contains("domain.workflow.start"),
            "{found:?}"
        );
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
