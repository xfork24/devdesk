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
        && (place == Some("request") || said("where").is_some())
    {
        return Ok(());
    }
    Err(err(
        "invalid_params",
        "progress.awaiting 要写明 from（requester、reviewer、team）、question 和 answer_at（request、team）；在 team 答复时还要用 where 写明位置",
    ))
}

/// The progress of a request as a client sees it. An ended request waits for nobody.
pub fn progress(r: &Value) -> Value {
    let mut progress = r["progress"].clone();
    if matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled" | "cancelling")
    ) && let Some(progress) = progress.as_object_mut()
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
            ("session_id", json!("internal")),
        ] {
            let mut wrong = asked();
            wrong["awaiting"][name] = value;
            assert_eq!(check(&wrong).unwrap_err().code, "invalid_params", "{name}");
        }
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
