//! The message thread of a delegation: every question the recipient asked and every
//! answer the requester gave, in order, derived from the ticket's own fields.
use super::{configuration_hash, now};
use crate::ExtensionRecord;
use serde_json::{Value, json};

/// A delegation allows this many question rounds; a further question needs a new ticket
/// (or the requester changing the signed requirements).
pub const MAX_THREAD_ROUNDS: u64 = 16;
/// Messages kept in a ticket's thread. Beyond it the ticket still works, the thread is
/// marked `truncated` and stops recording.
pub(super) const MAX_THREAD_MESSAGES: usize = 64;
/// Kinds of question a recipient can ask. `clarify_fact` is the default for a plain one.
pub const QUESTION_KINDS: [&str; 5] = [
    "clarify_fact",
    "confirm_decision",
    "choose_option",
    "request_material",
    "challenge_model",
];
/// What a message may point at.
pub const REFERENCE_TYPES: [&str; 4] = ["clause", "model_revision", "material", "delivery"];

/// Append the question and the answer a ticket now carries to its thread. The thread
/// is derived from the ticket's own fields on every write, so it cannot disagree with
/// them, and recording the same question or answer twice is a no-op. The fields
/// `question`, `answer` and `last_answer` stay the current-state projection older
/// readers use.
pub(super) fn record(next: &mut Value) {
    let mut thread = match next["thread"].take() {
        thread if thread.is_object() => thread,
        _ => json!({"last_seq":0,"rounds":0,"open_question_seq":null,"messages":[]}),
    };
    let at = now();
    let push = |thread: &mut Value, message: Value| {
        let messages = thread["messages"].as_array().map_or(0, Vec::len);
        if messages >= MAX_THREAD_MESSAGES {
            thread["truncated"] = json!(true);
            return None;
        }
        let seq = thread["last_seq"].as_u64().unwrap_or(0) + 1;
        let mut message = message;
        message["seq"] = json!(seq);
        message["at"] = json!(at);
        thread["last_seq"] = json!(seq);
        thread["messages"]
            .as_array_mut()
            .expect("messages is an array")
            .push(message);
        Some(seq)
    };
    let question = next["question"].clone();
    if let Some(id) = question["id"].as_str()
        && thread["last_question"] != json!(id)
    {
        thread["last_question"] = json!(id);
        thread["rounds"] = json!(thread["rounds"].as_u64().unwrap_or(0) + 1);
        let kind = question["kind"].as_str().unwrap_or("clarify_fact");
        let text = question["prompt"].as_str().or(question["text"].as_str());
        let seq = push(
            &mut thread,
            json!({"from":"target","kind":kind,"question_id":id,
                "body":{"text":text,"options":question["options"],"refs":question["refs"],
                    "model_revision":question["model_revision"]}}),
        );
        thread["open_question_seq"] = json!(seq);
    }
    let answer = next["answer"].clone();
    if answer.is_object() {
        let digest = configuration_hash(&answer);
        if thread["last_answer"] != json!(digest) {
            thread["last_answer"] = json!(digest);
            let reply_to = thread["open_question_seq"].clone();
            push(
                &mut thread,
                json!({"from":"source","kind":"answer","reply_to":reply_to,
                    "question_id":answer["question_id"],"by":answer["subject"],
                    "intent":answer["intent"],
                    "body":{"text":answer["input"],"choice":answer["choice"],"refs":answer["refs"]},
                    "materials":answer["materials"]}),
            );
        }
    }
    if next["question"].is_null() {
        thread["open_question_seq"] = Value::Null;
    }
    next["thread"] = thread;
}

/// The thread as the source side may see it: materials only from the source project and
/// never hold-out ones, the same filter the single answer has always had.
pub(super) fn view(row: &ExtensionRecord) -> Value {
    let thread = &row.value["thread"];
    if !thread.is_object() {
        return json!({"last_seq":0,"rounds":0,"open_question_seq":null,"messages":[]});
    }
    let mut view = thread.clone();
    for message in view["messages"].as_array_mut().into_iter().flatten() {
        let kept: Vec<Value> = message["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                row.value["source"].is_string()
                    && r["project_id"] == row.value["source"]
                    && r["purpose"]
                        .as_str()
                        .is_some_and(|p| !p.starts_with("holdout:"))
            })
            .cloned()
            .collect();
        if message["materials"].is_array() {
            message["materials"] = json!(kept);
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(id: &str) -> Value {
        json!({"id":id,"text":"plain","kind":"choose_option","prompt":"which?",
            "options":[{"id":"a","label":"A"}],"refs":[]})
    }

    #[test]
    fn a_question_and_its_answer_become_two_ordered_messages() {
        let mut ticket = json!({"question":question("q1")});
        record(&mut ticket);
        assert_eq!(ticket["thread"]["rounds"], 1);
        assert_eq!(ticket["thread"]["open_question_seq"], 1);
        assert_eq!(ticket["thread"]["messages"][0]["from"], "target");
        assert_eq!(ticket["thread"]["messages"][0]["kind"], "choose_option");
        assert_eq!(ticket["thread"]["messages"][0]["body"]["text"], "which?");

        ticket["answer"] = json!({"question_id":"q1","subject":"u","input":"A","choice":"a","intent":"supplement","materials":[]});
        record(&mut ticket);
        let messages = ticket["thread"]["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["from"], "source");
        assert_eq!(messages[1]["reply_to"], 1);
        assert_eq!(messages[1]["body"]["choice"], "a");

        ticket["question"] = Value::Null;
        record(&mut ticket);
        assert!(ticket["thread"]["open_question_seq"].is_null());
    }

    #[test]
    fn recording_the_same_state_again_adds_nothing() {
        let mut ticket = json!({"question":question("q1")});
        record(&mut ticket);
        let once = ticket["thread"].clone();
        record(&mut ticket);
        assert_eq!(ticket["thread"], once);
    }

    #[test]
    fn a_new_question_id_is_a_new_round() {
        let mut ticket = json!({"question":question("q1")});
        record(&mut ticket);
        ticket["question"] = question("q2");
        record(&mut ticket);
        assert_eq!(ticket["thread"]["rounds"], 2);
        assert_eq!(ticket["thread"]["messages"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_thread_past_its_size_stops_recording_and_says_so() {
        let mut ticket = json!({});
        for n in 0..(MAX_THREAD_MESSAGES + 3) {
            ticket["question"] = question(&format!("q{n}"));
            record(&mut ticket);
        }
        assert_eq!(
            ticket["thread"]["messages"].as_array().unwrap().len(),
            MAX_THREAD_MESSAGES
        );
        assert_eq!(ticket["thread"]["truncated"], true);
    }

    #[test]
    fn a_ticket_from_before_threads_reads_as_empty() {
        let row = ExtensionRecord {
            extension_id: "x".into(),
            key: "out:x".into(),
            value: json!({"source":"p","status":"running"}),
            revision: 1,
            updated_at: 0,
        };
        assert_eq!(view(&row)["last_seq"], 0);
        assert_eq!(view(&row)["messages"], json!([]));
    }

    #[test]
    fn the_source_sees_only_its_own_non_holdout_materials() {
        let mut ticket = json!({"source":"src","question":question("q1")});
        record(&mut ticket);
        ticket["answer"] = json!({"question_id":"q1","subject":"u","input":"x","intent":"supplement",
            "materials":[{"project_id":"src","purpose":"upload"},{"project_id":"src","purpose":"holdout:day"},{"project_id":"other","purpose":"upload"}]});
        record(&mut ticket);
        let row = ExtensionRecord {
            extension_id: "x".into(),
            key: "out:x".into(),
            value: ticket,
            revision: 1,
            updated_at: 0,
        };
        let seen = &view(&row)["messages"][1]["materials"];
        assert_eq!(seen.as_array().unwrap().len(), 1);
        assert_eq!(seen[0]["project_id"], "src");
    }
}
