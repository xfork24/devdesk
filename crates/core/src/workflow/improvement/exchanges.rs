//! What was asked, answered and passed on before a run stopped.
//!
//! The words themselves may be customer content and are left out. Their length is told, and
//! whether the step was given the question or the answer, so a lost reply can be seen.
use super::*;

fn length(text: &str) -> Value {
    json!(format!("文本（{} 字）", text.chars().count()))
}

/// Which of the two texts the step was given, once it went on.
fn given(task: &ConfigurationRecord, question: &str, answer: &str) -> Value {
    let input = &task.data["task"]["supplemental_input"];
    let input = input
        .as_str()
        .map_or_else(|| input.to_string(), str::to_owned);
    json!({"at":task.created_at,"input":length(&input),
        "contains_question":input.contains(question.trim()),
        "contains_answer":!answer.trim().is_empty() && input.contains(answer.trim())})
}

impl Engine {
    fn kept(&self, id: &str) -> Result<Option<ConfigurationRecord>> {
        let row = one(self.store.as_ref(), "governance", id)?;
        row.value
            .is_some()
            .then(|| restored(self, &row))
            .transpose()
    }

    /// The requests for a human decision in this run up to a moment, oldest first.
    pub(super) fn exchanges(&self, root: &str, until: u64) -> Result<Value> {
        let listed = one(self.store.as_ref(), "workflow_root_decisions", root)?;
        let mut shown = vec![];
        for id in listed
            .value
            .iter()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(|row| row["id"].as_str())
        {
            let Some(asked) = self.kept(id)?.filter(|row| row.created_at <= until) else {
                continue;
            };
            let request = &asked.data["request"];
            let question = request["arguments"]["input"].as_str().unwrap_or_default();
            let mut item = json!({"at":asked.created_at,"operation":request["operation"],
                "step":request["arguments"]["step"],"asked_by":asked.data["actor"]["kind"],
                "status":asked.data["status"],"question":length(question)});
            if let Some(decision) = asked.data["decision_ref"].as_str()
                && let Some(signed) = self.kept(decision)?
            {
                let answer = signed.data["reason"].as_str().unwrap_or_default();
                item["answered"] = json!({"at":signed.created_at,"approved":signed.data["approved"],
                    "answer":length(answer)});
                if request["operation"] == "workflow.step.input"
                    && let Some(execution) = request["arguments"]["execution_id"].as_str()
                {
                    let key = json!([execution, signed.created_at]).to_string();
                    let next = one(self.store.as_ref(), "execution_task_after", &key)?;
                    let task = next.value.as_ref().and_then(|row| row["id"].as_str());
                    item["step_was_given"] = match task.map(|id| self.kept(id)).transpose()? {
                        Some(Some(task)) => given(&task, question, answer),
                        _ => Value::Null,
                    };
                }
            }
            shown.push(item);
        }
        shown.reverse();
        Ok(json!(shown))
    }

    /// The last calls of the manager up to a moment, oldest first.
    pub(super) fn manager_calls(&self, controller: &str, until: u64) -> Result<Value> {
        let key = json!([controller, until]).to_string();
        let mut calls = one(self.store.as_ref(), "controller_calls_before", &key)?
            .value
            .and_then(|rows| rows.as_array().cloned())
            .unwrap_or_default();
        calls.reverse();
        Ok(json!(calls))
    }
}
