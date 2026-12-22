//! A message from this request to the manager of its own workflow: a person's
//! question about a pending decision, or what only the service knows about a
//! draft. It never decides anything; the pending decision stays as it is.
use super::*;

pub(super) fn execute(app: &App, r: &Value, target: &str, p: &Value) -> Result<Value> {
    let w = app.workspace()?;
    let project = text(r, "project_id")?;
    let manager = authority::controller(&w, r)?;
    let Some(id) = manager["id"].as_str() else {
        return Ok(json!({"sent":false,"reason":"本次办理没有主管"}));
    };
    let asked = question(r);
    if asked.is_none() && r["receipt"]["action"] == "explain" {
        return Ok(json!({"sent":false,"reason":"没有写明要说明什么"}));
    }
    let (subject, input, source) = match &asked {
        Some((subject, text)) => (subject.clone(), text.clone(), json!({"kind":"user"})),
        None => {
            let message = p["message"]
                .as_str()
                .filter(|m| !m.trim().is_empty())
                .ok_or_else(invalid)?;
            let service = text(r, "service")?;
            let name = r["contract"]["title"].as_str().unwrap_or(service);
            (
                format!("service:{service}"),
                message.to_owned(),
                json!({"kind":"agent","name":name}),
            )
        }
    };
    let actor = principal(app, r, &subject)?;
    let (_, epoch) = w
        .domain_packages()?
        .project_binding(project)?
        .ok_or_else(denied)?;
    let sent = w.dispatch_http_rpc(
        target,
        json!({"project_id":project,"domain_epoch":epoch,"target":id,
            "command_id":super::super::super::runner::command(r, target)?,
            "expected_revision":manager["revision"],
            "payload":{"epoch":manager["epoch"],"input":input,"message_source":source}}),
        RequestOrigin::Operator(&actor),
    );
    match sent {
        Ok(_) => Ok(json!({"sent":true})),
        // A paused manager reads nothing now, and the pending decision is still
        // there: nothing failed that a retry of this step would repair.
        Err(error)
            if matches!(
                error.code.as_str(),
                "blocked" | "revision_conflict" | "invalid_params"
            ) =>
        {
            Ok(json!({"sent":false,"reason":error.message}))
        }
        Err(error) => Err(error),
    }
}

/// The person's own words, taken from the recorded answer and never from the
/// handler.
fn question(r: &Value) -> Option<(String, String)> {
    let last = r["decisions"].as_array()?.last()?;
    let answer = &r["receipt"]["answer"];
    (last["action"] == "explain"
        && last["interaction_id"] == r["receipt"]["interaction_id"]
        && last["answer_digest"] == hash(answer))
    .then(|| {
        Some((
            last["subject"].as_str()?.to_owned(),
            format!(
                "审批人就待审批事项要求说明，审批保持待决。请据实回复，不要改动审批稿：{}",
                answer["reason"].as_str()?
            ),
        ))
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_recorded_question_of_a_person_is_sent_in_their_name() {
        let answer = json!({"reason":"为什么不处理空表？"});
        let mut r = json!({"decisions":[{"action":"explain","interaction_id":"i","subject":"p",
            "answer_digest":hash(&answer)}],"receipt":{"interaction_id":"i","answer":answer}});
        let (subject, text) = question(&r).unwrap();
        assert_eq!(subject, "p");
        assert!(text.contains("为什么不处理空表"));
        r["receipt"]["answer"]["reason"] = json!("批准");
        assert!(
            question(&r).is_none(),
            "an altered answer is nobody's question"
        );
        r["decisions"][0]["action"] = json!("approve");
        assert!(question(&r).is_none());
        assert!(question(&json!({})).is_none());
    }
}
