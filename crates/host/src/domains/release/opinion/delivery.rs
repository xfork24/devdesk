//! The implementing side: independent reviews a person confirms, and the
//! approval to merge a candidate. Both are recognised by what they deliver, so
//! a plan the manager composed itself is judged like the default one.
use super::super::case_kinds;
use super::*;
use devdesk_core::workflow_delegation as ledger;

/// A review states `approve`; a merge packet carries the candidate, its review,
/// both regressions and the product opinion.
fn review(value: &Value) -> bool {
    value["approve"].is_boolean() && (value["checks"].is_array() || value["criteria"].is_array())
}

fn packet(value: &Value) -> Option<&Value> {
    let inputs = &value["inputs"];
    (inputs["publication"].is_object() && inputs.get("product_acceptance").is_some())
        .then_some(inputs)
}

pub(super) fn judge(
    workspace: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
    h: &WorkflowHeaderFacts,
    def: &StepDefinition,
    value: &Value,
) -> Result<Option<Findings>> {
    let shape = serde_json::to_value(def).map_err(storage)?;
    let mut found = Findings::default();
    if review(value) {
        let author = author(&shape["completion"], &def.key).unwrap_or_default();
        reviewed(&mut found, value, &author);
        found.reviewers.extend(reviewer(h, &def.key));
        if def.tags.iter().any(|t| t == "delivery:verified-inputs") {
            let held = super::super::super::handoff::plan::preconfirm(workspace, engine, resources);
            gate(&mut found, held, &author)?;
        }
        return Ok(Some(found));
    }
    let Some(inputs) = packet(value) else {
        return Ok(None);
    };
    let source = |port: &str| {
        shape["executor"]["arguments"][port]["source"]["step"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    // Whoever delegated this work accepts the delivery and can settle what the
    // product role left open. Without them only a person here can.
    let delegated = ledger::get(engine, &format!("parent:{}", h.instance.owner_id))?.is_some();
    merge(&mut found, inputs, &source, delegated);
    for port in ["review", "product_acceptance"] {
        found.reviewers.extend(reviewer(h, &source(port)));
    }
    Ok(Some(found))
}

fn author(rule: &Value, reviewer: &str) -> Option<String> {
    if rule["op"] == "independent" && rule["reviewer"] == reviewer {
        return rule["author"].as_str().map(str::to_owned);
    }
    rule["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|inner| author(inner, reviewer))
}

pub(super) fn reviewed(found: &mut Findings, value: &Value, author: &str) {
    let text = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
    for row in value["criteria"].as_array().into_iter().flatten() {
        let (id, evidence) = (text(row, "id"), text(row, "evidence"));
        match row["verdict"].as_str() {
            Some("passed") => found.pass(&id, "", evidence),
            // The reviewer names the later check that settles it.
            Some("not_reviewed") => {
                found.row(&id, "", "not_reviewed", vec![evidence.clone()]);
                found
                    .deferred
                    .push(json!({"item":format!("{id}：{evidence}"),"owner_step":"acceptance"}));
            }
            _ => found.block(&id, "", "failed", &format!("{id}：{evidence}"), author),
        }
    }
    for row in value["checks"].as_array().into_iter().flatten() {
        let (key, evidence) = (text(row, "key"), text(row, "evidence"));
        if row["passed"] == true {
            found.pass(&key, "", evidence);
        } else {
            found.block(&key, "", "failed", &format!("{key}：{evidence}"), author);
        }
    }
    let summary = text(value, "summary");
    if value["approve"] != true && found.blocking.is_empty() {
        found.block("approve", "独立评审结论", "failed", &summary, author);
    }
    if found.criteria.is_empty() {
        found.block(
            "approve",
            "独立评审结论",
            "not_reviewed",
            "独立评审没有列出任何检查依据",
            author,
        );
    }
    found.reasons.push(if summary.is_empty() {
        "独立评审通过".into()
    } else {
        summary
    });
}

fn regression(receipt: &Value, revision: &Value) -> Result<()> {
    let skipped = receipt["skipped"] == true && receipt["reason"] == "no_regression_configured";
    require(
        receipt["status"] == "succeeded"
            && receipt["candidate"].is_string()
            && receipt["candidate"] == *revision
            && receipt["operation_id"].is_string()
            && receipt["waived"] != true
            && receipt["assertion_failed"] != true
            && receipt["failure_type"].is_null()
            && (skipped || receipt["exit_code"] == 0 || receipt["reuse"].is_object()),
        "缺少本版本完整通过的回归回执",
    )
}

pub(super) fn merge(
    found: &mut Findings,
    inputs: &Value,
    source: &dyn Fn(&str) -> String,
    delegated: bool,
) {
    let publication = &inputs["publication"];
    let approved = inputs["review"]["approve"] == true;
    found.check(
        "review",
        "独立代码评审",
        require(approved, "合入候选没有通过独立代码评审"),
        inputs["review"]["summary"].as_str().unwrap_or("评审通过"),
        &source("review"),
    );
    for (port, title, revision) in [
        (
            "source_regression",
            "源版本回归",
            &publication["source_revision"],
        ),
        ("merge_regression", "合入候选回归", &publication["revision"]),
    ] {
        found.check(
            port,
            title,
            regression(&inputs[port], revision),
            &format!("版本 {} 的回归回执通过", revision.as_str().unwrap_or("")),
            &source(port),
        );
    }
    let opinion = &inputs["product_acceptance"];
    let step = source("product_acceptance");
    let issues: Vec<&str> = opinion["open_issues"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect();
    let summary = opinion["summary"].as_str().unwrap_or_default();
    let title = "产品验收意见";
    match opinion["recommendation"].as_str() {
        Some("ready") if issues.is_empty() => found.pass("product_acceptance", title, summary),
        Some("ready" | "needs_attention") if !issues.is_empty() => {
            found.pass("product_acceptance", title, summary);
            if delegated {
                let owner = "acceptance";
                found.deferred.extend(
                    issues
                        .iter()
                        .map(|issue| json!({"item":issue,"owner_step":owner})),
                );
                found.reasons.push(format!(
                    "产品意见有 {} 项待关注，列为委托方验收（H2）的必查事项",
                    issues.len()
                ));
            } else {
                found.questions.extend(
                    issues.iter().map(|issue| {
                        format!("产品意见待关注，后续没有步骤核对，是否接受：{issue}")
                    }),
                );
            }
        }
        Some("hold") => {
            let reason = format!("产品意见要求暂停：{summary}");
            found.block("product_acceptance", title, "failed", &reason, &step);
        }
        _ => found.block(
            "product_acceptance",
            title,
            "not_reviewed",
            "缺少产品验收意见，或意见没有写明待关注事项",
            &step,
        ),
    }
    if found.blocking.is_empty() {
        found.reasons.push("代码评审和两份回归均通过".into());
    }
}

/// What the implementing side's product role left for this side's acceptance.
/// Each item becomes one the examiner must answer.
pub(in crate::domains::release) fn deferred(
    workspace: &Workspace,
    engine: &Engine,
    implementation: &Value,
) -> Result<Vec<Value>> {
    if implementation["route"] != "delegated" {
        return Ok(Vec::new());
    }
    let id = text(implementation, "delegation_id")?;
    let ticket = ledger::item(engine, &format!("out:{id}"))?.value;
    let Some(root) = ticket["target_root"].as_str() else {
        return Ok(Vec::new());
    };
    let target = workspace.project_engine(Some(text(&ticket["request"], "destination")?))?;
    let facts = match WorkflowHeaderFacts::read(&target, root) {
        Err(error) if error.code == "not_found" => return Ok(unreadable_items()),
        other => other?,
    };
    let mut issues = Vec::new();
    let mut opinion = Value::Null;
    let mut tests = Vec::new();
    for step in &facts.instance.steps {
        if step.status != StepExecutionStatus::Completed {
            continue;
        }
        for output in step.outputs.values() {
            let value = restored(&target, &one(target.store.as_ref(), "governance", output)?)?;
            let delivered = &value.data["value"];
            if let Some(inputs) = packet(delivered) {
                opinion = inputs["product_acceptance"].clone();
                issues.extend(texts(&opinion["open_issues"]).map(advice));
            } else if value.data["provenance"]["kind"] == "platform" && tested(delivered) {
                tests.push((step.step.clone(), delivered.clone()));
            }
        }
    }
    // A repair was sent to settle one defect, and the acceptance has to see how. The defect
    // may ask for receipts that only this side's record holds.
    if let Some(defect) = ticket["request"]["data"]["repair_of"]["defect"].as_str() {
        issues.push(repaired(defect, &opinion, &tests));
    }
    Ok(numbered(issues))
}

/// The implementing side's verdict on every kind of test the contract implies, with the
/// regressions the platform ran over the same package. The delegating side cites it: tests
/// that ran once are not asked for again. `Null` where the statement asks for none.
pub(in crate::domains::release) fn required_cases(
    workspace: &Workspace,
    engine: &Engine,
    implementation: &Value,
) -> Result<Value> {
    if implementation["route"] != "delegated" {
        return Ok(Value::Null);
    }
    let id = text(implementation, "delegation_id")?;
    let ticket = ledger::item(engine, &format!("out:{id}"))?.value;
    let criteria = &ticket["source_basis"]["acceptance_criteria"];
    let (Some(root), true) = (
        ticket["target_root"].as_str(),
        case_kinds::ids(criteria).next().is_some(),
    ) else {
        return Ok(Value::Null);
    };
    let target = workspace.project_engine(Some(text(&ticket["request"], "destination")?))?;
    let facts = match WorkflowHeaderFacts::read(&target, root) {
        // The candidate could not have been published without these verdicts (E13).
        Err(error) if error.code == "not_found" => return Ok(json!({"archived":root})),
        other => other?,
    };
    let mut outputs = Vec::new();
    for step in &facts.instance.steps {
        if step.status != StepExecutionStatus::Completed {
            continue;
        }
        for output in step.outputs.values() {
            let value = restored(&target, &one(target.store.as_ref(), "governance", output)?)?;
            outputs.push((step.id.clone(), value.data["value"].clone()));
        }
    }
    Ok(cited(criteria, &outputs))
}

/// The passing verdict of each kind and the regressions of the published package.
pub(super) fn cited(criteria: &Value, outputs: &[(String, Value)]) -> Value {
    let rows = |id: &str| {
        outputs.iter().rev().find_map(|(execution, review)| {
            review["criteria"]
                .as_array()
                .filter(|_| review["approve"] == true)?
                .iter()
                .find(|row| row["id"] == id && row["verdict"] == "passed")
                .map(|row| json!({"id":id,"review":execution,"evidence":row["evidence"]}))
        })
    };
    let regressions: Vec<Value> = outputs
        .iter()
        .rev()
        .find_map(|(_, value)| packet(value))
        .into_iter()
        .flat_map(|inputs| {
            ["source_regression", "merge_regression"].map(|port| {
                let receipt = &inputs[port];
                json!({"kind":port,"operation_id":receipt["operation_id"],
                    "candidate":receipt["candidate"],"status":receipt["status"],
                    "counts":receipt["counts"],"reuse":receipt["reuse"]})
            })
        })
        .collect();
    // The signed statement asks for tests in its own words too. The approving review says
    // which test shows each of them; a count of passed tests does not.
    let criteria_met: Vec<Value> = outputs
        .iter()
        .rev()
        .find(|(_, review)| review["approve"] == true && review["criteria"].is_array())
        .into_iter()
        .flat_map(|(execution, review)| {
            review["criteria"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| {
                    row["verdict"] == "passed"
                        && row["id"].as_str().is_some_and(|id| !case_kinds::is_kind(id))
                })
                .map(move |row| json!({"id":row["id"],"review":execution,"evidence":row["evidence"]}))
        })
        .collect();
    json!({"wanted":case_kinds::ids(criteria).collect::<Vec<_>>(),
        "cases":case_kinds::ids(criteria).filter_map(rows).collect::<Vec<_>>(),
        "criteria":criteria_met,"regressions":regressions})
}

/// The receipt of tests the platform itself ran in an isolated copy of one commit.
fn tested(value: &Value) -> bool {
    value["operation_id"].is_string()
        && value["candidate"].is_string()
        && value["status"].is_string()
        && value["recipe"]["files"].is_array()
}

pub(super) fn repaired(defect: &str, opinion: &Value, tests: &[(String, Value)]) -> String {
    let ran: Vec<String> = tests
        .iter()
        .map(|(step, receipt)| {
            let counts = &receipt["counts"];
            let result = match (counts["passed"].as_u64(), counts["failed"].as_u64()) {
                (Some(passed), Some(failed)) => format!("通过 {passed} 项，失败 {failed} 项"),
                _ => "没有逐项计数".into(),
            };
            let files: Vec<&str> = receipt["recipe"]["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!(
                "{step}（{}，{result}，文件 {}，提交 {}，执行 {}）",
                receipt["status"].as_str().unwrap_or_default(),
                files.join("、"),
                receipt["candidate"].as_str().unwrap_or_default(),
                receipt["operation_id"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let receipts = if ran.is_empty() {
        "平台没有在受托流程中执行过独立测试".into()
    } else {
        format!(
            "平台在受托流程中执行并封存的独立测试回执 {} 份：{}",
            ran.len(),
            ran.join("；")
        )
    };
    let verdict = match opinion["recommendation"].as_str() {
        Some(stated) => format!(
            "研发产品验收意见 {stated}：{}",
            opinion["summary"].as_str().unwrap_or_default()
        ),
        None => "没有研发产品验收意见".into(),
    };
    format!("返修事项核对，按下列平台回执判断缺陷是否已解决。缺陷：{defect}\n{receipts}。{verdict}")
}

/// Whether an open item is one of `items`: advice of the implementing side.
pub(in crate::domains::release) fn is_advice(id: &str) -> bool {
    id.strip_prefix('D')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn texts(issues: &Value) -> impl Iterator<Item = &str> {
    issues
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn advice(issue: &str) -> String {
    format!("研发产品意见待关注：{issue}")
}

fn numbered(texts: Vec<String>) -> Vec<Value> {
    texts
        .into_iter()
        .enumerate()
        .map(|(i, text)| json!({"id":format!("D{}", i + 1),"text":text}))
        .collect()
}

#[cfg(test)]
pub(super) fn items(issues: &Value) -> Vec<Value> {
    numbered(texts(issues).map(advice).collect())
}

fn unreadable_items() -> Vec<Value> {
    vec![
        json!({"id":"D1","text":"受托研发的过程记录已归档，平台无法读取其产品意见。请按委托回报核对是否有待关注事项"}),
    ]
}
