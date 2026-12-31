//! The implementing side's independent review as the Host reads it before a
//! candidate leaves the project: every id the delegation asked for has a
//! verdict, and none failed.
use super::*;
use crate::domains::release::{addenda, case_kinds, rules::Rule, verdicts};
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

/// The same notes for a step of the delegated work, as they stand when the step
/// starts or resumes. Work nobody delegated has none.
pub(in crate::domains) fn step_context(engine: &Engine, root: &str) -> Result<Option<Value>> {
    let facts = WorkflowHeaderFacts::read(engine, root)?;
    for_owner(engine, &facts.instance.owner_id)
}

fn for_owner(engine: &Engine, owner: &str) -> Result<Option<Value>> {
    let Some(parent) = ledger::get(engine, &format!("parent:{owner}"))? else {
        return Ok(None);
    };
    let id = parent.value["id"]
        .as_str()
        .ok_or_else(|| err("storage", "委托登记缺少编号"))?;
    let ticket = ledger::item(engine, &format!("in:{id}"))?.value;
    let mut notes = notes(&ticket);
    let samples = super::samples::placed(engine, &ticket)?;
    if notes["review_ids"].is_null()
        && notes["addenda"].as_array().is_none_or(Vec::is_empty)
        && samples.is_empty()
    {
        return Ok(None);
    }
    if !samples.is_empty() {
        notes["samples"] = json!({"materials":samples,"instructions":super::samples::USE});
    }
    notes["instructions"] = json!(
        "委托方在受理后给出的澄清与补测，按 version 编号，是对已签判据的解释。与更早的输入说法不一致时以这里的最新编号为准。实施与评审读同一份；评审结论逐条引用 review_ids。"
    );
    Ok(Some(notes))
}

/// 受托流程内针对某个源版本的一份已接纳产物。
pub(super) struct Reviewed {
    pub(super) step: String,
    pub(super) execution_id: String,
    pub(super) output_id: String,
    pub(super) revision: String,
    pub(super) value: Value,
}

/// Reviews of exactly `revision` in the delegated workflow.
pub(super) fn of_revision(
    engine: &Engine,
    ticket: &Value,
    revision: &str,
) -> Result<Vec<Reviewed>> {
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
            found.push(Reviewed {
                step: step.step.clone(),
                execution_id: step.id.clone(),
                output_id: output.clone(),
                revision: revision.to_owned(),
                value: restored(engine, &row)?.data["value"].clone(),
            });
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
    let outputs: Vec<Value> = of_revision(engine, ticket, revision)?
        .into_iter()
        .map(|review| review.value)
        .collect();
    covered(&wanted, &outputs)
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
    )?;
    // A later step cannot make up for a test nobody wrote: the delegating side cites this verdict.
    let untested: Vec<&str> = wanted
        .iter()
        .map(String::as_str)
        .filter(|id| case_kinds::is_kind(id) && !passed(&reviews, id))
        .collect();
    Rule::E13.require(
        reviews.is_empty() || untested.is_empty(),
        format!(
            "独立评审没有判定必测类别 {} 通过。缺少测试就补上并重新评审，不能留给委托方核对",
            untested.join("、")
        ),
    )
}

fn passed(reviews: &[&Value], id: &str) -> bool {
    reviews
        .iter()
        .flat_map(|review| review["criteria"].as_array().into_iter().flatten())
        .any(|row| row["id"] == id && row["verdict"] == "passed")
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

    /// The signed kinds of tests are settled where the tests are written. Left as "not reviewed",
    /// they came back from the delegating side as a failed acceptance and a second delivery.
    #[test]
    fn a_kind_of_test_without_a_passing_verdict_never_leaves_the_implementing_side() {
        let wanted = ["R1", "T1", "T2"].map(str::to_owned);
        let open = [("R1", "passed"), ("T1", "passed"), ("T2", "not_reviewed")];
        let refused = covered(&wanted, &[review(&open)]).unwrap_err().message;
        assert!(refused.starts_with("[E13]"), "{refused}");
        assert!(refused.contains("T2") && !refused.contains("T1"));
        covered(&wanted, &[]).unwrap();
        let split = [("T2", "passed")];
        covered(&wanted, &[review(&open), review(&split)]).unwrap();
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

    #[test]
    fn a_step_that_resumes_later_reads_the_answers_given_since_it_started() {
        let root = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::Workspace::open_with_adapters(
            root.path(),
            crate::test_runtime::adapters(),
        )
        .unwrap();
        let project = workspace
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"notes"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = workspace.project_engine(Some(&project)).unwrap();
        let put = |key: &str, revision: u64, value: Value| {
            engine
                .store
                .extension_state_put(ledger::NAMESPACE, key, Some(revision), &value)
                .unwrap();
        };
        assert!(for_owner(&engine, "work").unwrap().is_none());
        put("parent:work", 0, json!({"id":"ticket"}));
        let mut ticket = json!({"request":{"revision":1},"source_basis":{"acceptance_criteria":{"review_ids":["R1"]}},
            "thread":{"messages":[]}});
        put("in:ticket", 0, ticket.clone());
        let started = for_owner(&engine, "work").unwrap().unwrap();
        assert_eq!(started["review_ids"], json!(["R1"]));
        assert_eq!(started["addenda"], json!([]));
        ticket["thread"]["messages"] = json!([
            {"from":"target","question_id":"q","body":{"text":"空结果怎么写？"},"at":1},
            {"from":"source","question_id":"q","intent":"supplement","body":{"text":"写空列表"},"at":2}]);
        put("in:ticket", 1, ticket);
        let resumed = for_owner(&engine, "work").unwrap().unwrap();
        assert_eq!(resumed["addenda"][0]["answer"], "写空列表");
        assert_eq!(resumed["addenda"][0]["version"], 1);
        // Delegated work with neither ids nor answers adds nothing.
        put("parent:plain", 0, json!({"id":"bare"}));
        put("in:bare", 0, json!({"request":{"revision":1}}));
        assert!(for_owner(&engine, "plain").unwrap().is_none());
    }
}
