//! The implementing side: independent reviews a person confirms, and the
//! approval to merge a candidate. Both are recognised by what they deliver, so
//! a plan the manager composed itself is judged like the default one.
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
    let mut found = Vec::new();
    for step in &facts.instance.steps {
        if step.status != StepExecutionStatus::Completed {
            continue;
        }
        for output in step.outputs.values() {
            let value = restored(&target, &one(target.store.as_ref(), "governance", output)?)?;
            if let Some(inputs) = packet(&value.data["value"]) {
                found.extend(items(&inputs["product_acceptance"]["open_issues"]));
            }
        }
    }
    Ok(found)
}

/// Whether an open item is one of `items`: advice of the implementing side.
pub(in crate::domains::release) fn is_advice(id: &str) -> bool {
    id.strip_prefix('D')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn items(issues: &Value) -> Vec<Value> {
    issues
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .enumerate()
        .map(|(i, text)| json!({"id":format!("D{}", i + 1),"text":format!("研发产品意见待关注：{text}")}))
        .collect()
}

fn unreadable_items() -> Vec<Value> {
    vec![
        json!({"id":"D1","text":"受托研发的过程记录已归档，平台无法读取其产品意见。请按委托回报核对是否有待关注事项"}),
    ]
}
