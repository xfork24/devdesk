//! Whom a request waits for, what was asked and where it is answered. A handler says it in
//! `progress.awaiting`. Both hosts hold it to one shape and show it only while it is true.
use super::*;

/// Who owes the answer, and the place that takes it: this request, through `service.respond`,
/// or a page of the team that works on it.
const FROM: [&str; 3] = ["requester", "reviewer", "team"];
const ANSWER_AT: [&str; 2] = ["request", "team"];

pub(super) fn check(progress: &Value) -> Result<()> {
    let Some(awaiting) = progress.get("awaiting").filter(|value| !value.is_null()) else {
        return Ok(());
    };
    let said = |name: &str| {
        let text = awaiting[name].as_str()?;
        (!text.trim().is_empty()).then_some(text)
    };
    let known = awaiting.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|name| ["from", "question", "answer_at", "where"].contains(&name.as_str()))
    });
    let place = said("answer_at");
    if known
        && said("from").is_some_and(|who| FROM.contains(&who))
        && said("question").is_some()
        && place.is_some_and(|place| ANSWER_AT.contains(&place))
        // The client already holds the request. Any other place has to be named.
        && (said("where").is_some()
            || place == Some("request") && awaiting.get("where").is_none())
    {
        return Ok(());
    }
    Err(err(
        "invalid_params",
        "progress.awaiting 要写明 from（requester、reviewer、team）、question 和 answer_at（request、team）；在 team 答复时还要用 where 写明位置",
    ))
}

/// The progress of a request as a client sees it. An ended request waits for nobody, and a
/// question that the request itself takes the answer to is over once that question is closed:
/// the service says so only with its next step.
pub fn progress(r: &Value) -> Value {
    let mut progress = r["progress"].clone();
    let ended = matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled" | "cancelling")
    );
    let awaiting = &progress["awaiting"];
    let answered = awaiting["answer_at"] == "request" && !r["interaction"].is_object();
    if (ended || answered || awaiting.is_null())
        && let Some(progress) = progress.as_object_mut()
    {
        progress.remove("awaiting");
    }
    progress
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Value {
        json!({"stage":"等待申请人答复","awaiting":{"from":"requester","question":"以哪张表为准？",
            "answer_at":"team","where":"领域接入团队的主管页"}})
    }

    #[test]
    fn a_handler_names_the_person_the_question_and_the_place() {
        check(&asked()).unwrap();
        check(&json!({"stage":"处理中"})).unwrap();
        check(&json!({"awaiting":{"from":"reviewer","question":"范围？","answer_at":"request"}}))
            .unwrap();
        for (name, value) in [
            ("from", json!("somebody")),
            ("question", json!(" ")),
            ("answer_at", json!("chat")),
            ("where", Value::Null),
            ("where", json!(" ")),
            ("session_id", json!("internal")),
        ] {
            let mut wrong = asked();
            wrong["awaiting"][name] = value;
            assert_eq!(check(&wrong).unwrap_err().code, "invalid_params", "{name}");
        }
        // The published shape allows no empty place either, even where none is needed.
        for place in [Value::Null, json!("")] {
            let asked = json!({"awaiting":{"from":"reviewer","question":"范围？",
                "answer_at":"request","where":place}});
            assert_eq!(check(&asked).unwrap_err().code, "invalid_params");
        }
    }

    #[test]
    fn an_answered_question_of_the_request_is_no_longer_shown() {
        let progress_of = |interaction: Value| {
            progress(&json!({"status":"queued","interaction":interaction,
                "progress":{"stage":"等待确认","awaiting":{"from":"reviewer",
                    "question":"范围？","answer_at":"request"}}}))
        };
        let open = progress_of(json!({"interaction_id":"i"}));
        assert_eq!(open["awaiting"]["question"], "范围？");
        assert_eq!(progress_of(Value::Null), json!({"stage":"等待确认"}));
        let nobody = json!({"status":"running","progress":{"stage":"处理中","awaiting":null}});
        assert_eq!(progress(&nobody), json!({"stage":"处理中"}));
    }

    #[test]
    fn a_request_that_ended_waits_for_nobody() {
        let row = |status: &str| json!({"status":status,"progress":asked()});
        for status in ["queued", "running", "waiting_input"] {
            assert_eq!(progress(&row(status)), asked(), "{status}");
        }
        for status in ["completed", "failed", "cancelled", "cancelling"] {
            assert_eq!(progress(&row(status)), json!({"stage":"等待申请人答复"}));
        }
        assert_eq!(progress(&json!({"status":"queued"})), Value::Null);
    }
}
