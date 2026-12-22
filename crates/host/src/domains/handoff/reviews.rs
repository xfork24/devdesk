//! The implementing side's independent review as the Host reads it before a
//! candidate leaves the project: every id the delegation asked for has a
//! verdict, and none failed.
use super::*;
use crate::domains::release::{addenda, rules::Rule, verdicts};
use devdesk_core::extension_runtime::{WorkflowHeaderFacts, one, restored};
use devdesk_domain::StepExecutionStatus;

/// What the acceptance report states about the delegation beside its verdict:
/// the ids a review answers and the numbered addenda as they stand now. The
/// implementer and the reviewer read this one text.
pub(super) fn notes(ticket: &Value) -> Value {
    json!({
        "review_ids": ticket["source_basis"]["acceptance_criteria"]["review_ids"],
        "addenda": addenda::current(ticket),
    })
}

/// Reviews of exactly `revision` in the delegated workflow.
fn of_revision(engine: &Engine, ticket: &Value, revision: &str) -> Result<Vec<Value>> {
    let Some(root) = ticket["target_root"].as_str() else {
        return Ok(Vec::new());
    };
    let facts = WorkflowHeaderFacts::read(engine, root)?;
    let mut found = Vec::new();
    for step in &facts.instance.steps {
        if step.status != StepExecutionStatus::Completed
            || step
                .inputs
                .get("workspace")
                .is_none_or(|w| w["revision"] != revision)
        {
            continue;
        }
        for output in step.outputs.values() {
            let row = one(engine.store.as_ref(), "governance", output)?;
            found.push(restored(engine, &row)?.data["value"].clone());
        }
    }
    Ok(found)
}

/// Before the review exists (at the implementation checkpoint) there is nothing
/// to check, and the operation that publishes requires an approving review of
/// this source. Reviews without `criteria` come from an older review delivery,
/// and tickets without `review_ids` from an older request: both keep the rule
/// they were made under.
pub(super) fn check(engine: &Engine, ticket: &Value, revision: &str) -> Result<()> {
    let wanted: Vec<String> = ticket["source_basis"]["acceptance_criteria"]["review_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }
    covered(&wanted, &of_revision(engine, ticket, revision)?)
}

fn covered(wanted: &[String], outputs: &[Value]) -> Result<()> {
    let reviews: Vec<&Value> = outputs
        .iter()
        .filter(|v| v["approve"].is_boolean() && v["criteria"].is_array())
        .collect();
    let failed: Vec<&str> = reviews
        .iter()
        .flat_map(|review| review["criteria"].as_array().into_iter().flatten())
        .filter(|row| row["verdict"] == "failed")
        .filter_map(|row| row["id"].as_str())
        .collect();
    Rule::E6.require(
        failed.is_empty(),
        format!("独立评审判定 {} 不通过，候选不能发布", failed.join("、")),
    )?;
    // Several reviews of one revision may split the ids between them.
    let missing = reviews.iter().fold(wanted.to_vec(), |left, review| {
        verdicts::uncovered(&left, review)
    });
    Rule::E6.require(
        reviews.is_empty() || missing.is_empty(),
        format!(
            "独立评审没有对 {} 给出结论，请补齐 criteria 后重新评审",
            missing.join("、")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(rows: &[(&str, &str)]) -> Value {
        let criteria: Vec<Value> = rows
            .iter()
            .map(|(id, verdict)| json!({"id":id,"verdict":verdict,"evidence":"e"}))
            .collect();
        json!({"approve":rows.iter().all(|r| r.1 != "failed"),"criteria":criteria})
    }

    #[test]
    fn a_review_answers_every_requested_id_and_fails_none() {
        let wanted = ["R1", "A1", "C1"].map(str::to_owned);
        let full = [("R1", "passed"), ("A1", "passed"), ("C1", "not_reviewed")];
        covered(&wanted, &[review(&full)]).unwrap();
        covered(&wanted, &[review(&full[..1]), review(&full[1..])]).unwrap();
        let missing = covered(&wanted, &[review(&full[..1])]).unwrap_err().message;
        assert!(missing.starts_with("[E6]"));
        assert!(missing.contains("A1、C1") && !missing.contains("R1"));
        let failed = covered(
            &wanted,
            &[review(&[
                ("R1", "failed"),
                ("A1", "passed"),
                ("C1", "passed"),
            ])],
        )
        .unwrap_err()
        .message;
        assert!(failed.contains("R1 不通过"));
    }

    #[test]
    fn older_reviews_and_other_outputs_keep_the_rule_they_were_made_under() {
        let wanted = ["R1".to_owned()];
        covered(&wanted, &[]).unwrap();
        covered(
            &wanted,
            &[
                json!({"approve":true,"checks":[]}),
                json!("plain"),
                json!({"criteria":[]}),
            ],
        )
        .unwrap();
    }

    #[test]
    fn a_clarification_given_while_the_delegation_runs_is_numbered_after_the_stored_ones() {
        let ticket = json!({"request":{"revision":1},"source_basis":{"acceptance_criteria":{
                "review_ids":["R1","A1"],"addenda":[{"version":1,"kind":"clarification","question":"q","answer":"a"}]}},
            "thread":{"messages":[{"from":"target","question_id":"q2","body":{"text":"空结果怎么写？"},"at":1},
                {"from":"source","question_id":"q2","intent":"supplement","body":{"text":"写空列表"},"at":2}]}});
        let notes = notes(&ticket);
        assert_eq!(notes["addenda"][1]["version"], 2);
        assert_eq!(notes["addenda"][1]["answer"], "写空列表");
        assert_eq!(notes["review_ids"], json!(["R1", "A1"]));
    }
}
