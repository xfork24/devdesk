//! What people signed in a run, for every step that comes after.
//!
//! An answer used to reach only the execution that had asked. A reviewer, or the same step in
//! its next round, judged by the frozen documents alone and sent the settled point back.
use crate::{
    platform_facts::one, workflow_commits::WorkflowCommit, workflow_resources::version, *,
};

const READING: &str = "What people signed in this run, oldest first, with their own words. An answer settles the point it was asked about: how a frozen document is to be read there, and which evidence counts. Where a document and a later answer differ on that point, follow the answer and cite its decision_ref. Do not return work, ask again or wait for something an answer has settled. An answer reaches no further than its words: it approves no output, is not itself the evidence it asks for, and authorizes no action outside your step.";

pub(crate) fn facts(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    root: &str,
) -> Result<Option<Value>> {
    let selected = one(engine.store.as_ref(), "workflow_signed_decisions", root)?;
    commit.witness([version(&selected)])?;
    let decisions: Vec<_> = selected
        .value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(said)
        .collect();
    Ok((!decisions.is_empty()).then(|| json!({"decisions":decisions,"instructions":READING})))
}

/// One decision as a step reads it. Without words of its own it tells nobody anything that the
/// state of the step does not already show.
fn said(row: &Value) -> Option<Value> {
    let data = &row["data"];
    let words = data["reason"].as_str().unwrap_or_default().trim();
    let request = &data["request"];
    let arguments = &request["arguments"];
    let asked = arguments["input"].as_str().map(str::trim);
    let answer = request["operation"] == "workflow.step.input";
    if data["actor"]["kind"] != "human"
        || (words.is_empty() && !(answer && data["approved"] == true))
    {
        return None;
    }
    Some(json!({
        "decision_ref": row["id"],
        "step": arguments["step"],
        "kind": match (answer, data["approved"] == true) {
            (true, true) => "answer",
            (_, true) => "approved",
            (_, false) => "returned",
        },
        "asked": asked.or_else(|| request["interaction"]["requested_action"].as_str()),
        "words": words,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(operation: &str, approved: bool, words: &str) -> Value {
        json!({"id":"d","data":{"actor":{"kind":"human"},"approved":approved,"reason":words,
            "request":{"operation":operation,
                "arguments":{"step":"design","input":"which evidence counts?"}}}})
    }

    #[test]
    fn an_answer_carries_the_question_and_the_words_of_the_person() {
        let read = said(&row("workflow.step.input", true, " the report counts ")).unwrap();
        assert_eq!(
            read,
            json!({"decision_ref":"d","step":"design","kind":"answer",
                "asked":"which evidence counts?","words":"the report counts"})
        );
        // The manager proposed the answer itself and the person only agreed.
        assert!(said(&row("workflow.step.input", true, "")).is_some());
    }

    #[test]
    fn only_people_who_said_something_are_quoted() {
        let returned = said(&row("workflow.step.confirm", false, "too wide")).unwrap();
        assert_eq!(returned["kind"], "returned");
        let approved = said(&row("workflow.step.confirm", true, "keep it small")).unwrap();
        assert_eq!(approved["kind"], "approved");
        assert!(said(&row("workflow.step.confirm", true, " ")).is_none());
        let mut other = row("workflow.step.input", true, "x");
        other["data"]["actor"]["kind"] = json!("delegate");
        assert!(said(&other).is_none());
    }
}
