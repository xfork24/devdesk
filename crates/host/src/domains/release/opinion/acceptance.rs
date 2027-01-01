//! H2: the Host's receipts, the examiner's opinions on what they leave open and
//! the independent review of the delivery, for the candidate under decision.
use super::super::evidence::Assessment;
use super::*;
use std::collections::BTreeSet;

pub(super) fn judge(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
    step: &StepExecution,
    report: &Value,
) -> Result<Findings> {
    let steps = &h.instance.plan.document.steps;
    let mut found = Findings::default();
    let candidate = match candidates::bound(engine, h, step) {
        Ok(row) => row.value,
        Err(error) if unreadable(&error) => return Err(error),
        Err(error) => {
            found.block(
                "E5",
                "验收对应当前候选",
                "failed",
                &error.message,
                &step.step,
            );
            return Ok(found);
        }
    };
    let tag = lifecycle::decision_tag(true);
    let definition = match approved(engine, &h.record.id, tag) {
        Ok((proof, value)) if candidate["requirements"] == proof => value,
        Ok(_) => {
            let reason = "候选依据的是另一次 H1 签署，请按当前签署重新构建";
            found.block(
                "E2",
                "候选对应当前 H1",
                "failed",
                reason,
                &build_step(steps, step),
            );
            return Ok(found);
        }
        Err(error) if unreadable(&error) => return Err(error),
        Err(error) => {
            let signing = tagged(steps, tag, &step.step);
            found.block("E2", "H1 签署有效", "failed", &error.message, &signing);
            return Ok(found);
        }
    };
    let judged = lifecycle::assess(engine, &candidate, &definition)?;
    let implement = tagged(steps, "decision-source:current-definition", &step.step);
    receipts(&mut found, &judged, &build_step(steps, step), &implement);
    opinions(
        &mut found,
        &candidate["evidence"]["open"],
        report,
        &step.step,
        steps
            .iter()
            .find(|s| s.tags.iter().any(|t| t == super::super::handover::TAG))
            .map(|s| s.key.as_str()),
    );
    let verify = steps
        .iter()
        .find(|s| s.tags.iter().any(|t| t == "review-verdicts:criteria"));
    if let Some(verify) = verify {
        let review = delivered_review(engine, h, &verify.key)?;
        let covered = judged
            .receipts
            .iter()
            .any(|r| r["id"] == "acceptance.delivery_rules");
        let retested = if judged
            .receipts
            .iter()
            .any(|r| r["id"] == "acceptance.holdout")
        {
            holdout_scenarios(&addenda::collected(
                engine,
                &h.record.id,
                candidate["requirements"].as_str().unwrap_or_default(),
            )?)
        } else {
            BTreeSet::new()
        };
        verdicts(
            &mut found,
            &review["criteria"],
            covered,
            &retested,
            &implement,
        );
        found.reviewers.extend(reviewer(h, &verify.key));
    }
    found.reviewers.extend(reviewer(h, &step.step));
    Ok(found)
}

/// The step that built the candidate this one depends on.
fn build_step(steps: &[StepDefinition], step: &StepExecution) -> String {
    let feeds = steps
        .iter()
        .find(|s| s.key == step.step)
        .map(|s| s.dependencies.clone())
        .unwrap_or_default();
    steps
        .iter()
        .filter(|s| feeds.contains(&s.key))
        .find(|s| matches!(s.executor, StepExecutor::Tool { .. }))
        .map_or(step.step.as_str(), |s| s.key.as_str())
        .to_owned()
}

fn delivered_review(engine: &Engine, h: &WorkflowHeaderFacts, key: &str) -> Result<Value> {
    let Some(output) = h
        .instance
        .steps
        .iter()
        .find(|s| s.step == key && s.status == StepExecutionStatus::Completed)
        .and_then(|s| s.outputs.get("result"))
    else {
        return Ok(Value::Null);
    };
    let row = one(engine.store.as_ref(), "governance", output)?;
    Ok(restored(engine, &row)?.data["value"].clone())
}

pub(super) fn receipts(found: &mut Findings, judged: &Assessment, build: &str, implement: &str) {
    for receipt in &judged.receipts {
        let cell = |name: &str| receipt[name].as_str().unwrap_or_default();
        found.pass(
            cell("id"),
            cell("title"),
            format!("平台回执 {}", receipt["reference"]),
        );
    }
    for gap in &judged.gaps {
        // A hold-out miss is a defect of the accepted delivery; the rest is
        // answered by a new build, after configuration where that was the cause.
        let step = if gap.id == "acceptance.holdout" {
            implement
        } else {
            build
        };
        found.block(gap.id, gap.title, "failed", &gap.line, step);
    }
    if judged.gaps.is_empty() {
        found
            .reasons
            .push(format!("平台凭据 {} 项全部通过", judged.receipts.len()));
    }
}

/// `later` is the step that still sees the service at work. What no record of
/// this candidate can show goes to it, and the one who decides reads it here.
pub(super) fn opinions(
    found: &mut Findings,
    open: &Value,
    report: &Value,
    step: &str,
    later: Option<&str>,
) {
    let empty = Vec::new();
    let mut unseen = Vec::new();
    let answers = report["opinions"].as_array().unwrap_or(&empty);
    let open = open.as_array().unwrap_or(&empty);
    for item in open {
        let id = item["id"].as_str().unwrap_or_default();
        let title = item["text"].as_str().unwrap_or_default();
        let answer = answers.iter().find(|a| a["id"] == id);
        match answer.map(|a| (a["verdict"].as_str(), a["evidence"].as_str())) {
            Some((Some("passed"), Some(evidence))) if !evidence.trim().is_empty() => {
                found.pass(id, title, evidence);
            }
            Some((Some("failed"), evidence)) => found.block(
                id,
                title,
                "failed",
                &format!("{title} 未通过：{}", evidence.unwrap_or_default()),
                step,
            ),
            Some((Some("not_reviewed"), Some(evidence)))
                if !evidence.trim().is_empty() && later.is_some() =>
            {
                found.row(id, title, "not_reviewed", vec![evidence.to_owned()]);
                let check = answer
                    .and_then(|a| a["defer"]["first_order_check"].as_str())
                    .map_or_else(String::new, |check| format!("。首单核对：{check}"));
                found
                    .deferred
                    .push(json!({"item":format!("{id}：{evidence}{check}"),
                    "owner_step":later.unwrap_or_default()}));
                unseen.push(id);
            }
            _ => found.block(
                id,
                title,
                "not_reviewed",
                &format!("{title} 没有独立验收结论"),
                step,
            ),
        }
    }
    if open.is_empty() && report["passed"] != true {
        found.block("report", "独立验收", "failed", "独立验收没有通过", step);
    } else if !open.is_empty() && unseen.len() == open.len() {
        found.block(
            "report",
            "独立验收",
            "failed",
            "独立验收没有确认任何一项业务事项",
            step,
        );
    } else if !open.is_empty() && found.blocking.is_empty() {
        found.reasons.push(format!(
            "独立验收岗确认 {} 项业务事项",
            open.len() - unseen.len()
        ));
        if !unseen.is_empty() {
            found.reasons.push(format!(
                "{} 没有观察记录，签署即接受以首单交接继续核对",
                unseen.join("、")
            ));
        }
    }
}

/// The criteria that say what an earlier hold-out run missed. Only the next run can show
/// that it is mended, and that run comes after the delivery review.
pub(super) fn holdout_scenarios(entries: &[Value]) -> BTreeSet<String> {
    entries
        .iter()
        .filter(|entry| entry["kind"] == "holdout_scenario")
        .filter_map(|entry| Some(format!("A{}", entry["version"].as_u64()?)))
        .collect()
}

/// The delivery review's verdict per criterion. The Host's receipts answer what a reviewer
/// left to them: the delivery rules, and the scenarios `retested` by this candidate's
/// hold-out run.
pub(super) fn verdicts(
    found: &mut Findings,
    rows: &Value,
    covered: bool,
    retested: &BTreeSet<String>,
    implement: &str,
) {
    let mut passed = 0;
    for row in rows.as_array().into_iter().flatten() {
        let id = row["id"].as_str().unwrap_or_default();
        let title = super::super::rules::rule_row(id)["title"]
            .as_str()
            .unwrap_or("判据附录");
        let evidence = row["evidence"].as_str().unwrap_or_default();
        match row["verdict"].as_str() {
            Some("passed") => {
                passed += 1;
                found.pass(id, title, evidence);
            }
            Some("not_reviewed") if covered && id.starts_with('R') => {
                passed += 1;
                found.pass(id, title, "平台交付规则回执已核对");
            }
            Some("not_reviewed") if retested.contains(id) => {
                passed += 1;
                found.pass(id, title, "本候选的留验回执已达标");
            }
            verdict => {
                let reason = format!("{id} {title}：{evidence}");
                let verdict = if verdict == Some("failed") {
                    "failed"
                } else {
                    "not_reviewed"
                };
                found.block(id, title, verdict, &reason, implement);
            }
        }
    }
    if passed > 0 && found.blocking.is_empty() {
        found
            .reasons
            .push(format!("交付评审 {passed} 条验收标准全部通过"));
    }
}
