//! DSH retries inside a single Turn. A final RATE_LIMIT alone says nothing
//! about earlier attempts, tool effects, or whether the provider billed a call.
use super::*;

#[derive(Default)]
pub(super) struct RateLimit {
    phase: Phase,
    seq: Option<u64>,
    turn: u64,
    attempts: u64,
    reported: bool,
}

#[derive(Default)]
enum Phase {
    #[default]
    Input,
    Turn,
    Remove,
    Step,
    System,
    User,
    Header,
    Attempt,
    RetryOrEnd,
    RetryStarted(String),
    TurnEnd,
    Rejected,
    Unknown,
}

impl RateLimit {
    pub(super) fn invalidate(&mut self) {
        self.phase = Phase::Unknown;
    }

    pub(super) fn observe(&mut self, event: &Value, message: &str) {
        let data = &event["data"];
        let kind = event["type"].as_str().unwrap_or_default();
        if kind == "turn/end" {
            self.reported = data["reason"]["kind"] == "error"
                && data["reason"]["error"]["code"] == "RATE_LIMIT";
        }
        if !matches!(self.phase, Phase::Unknown) {
            self.phase = self
                .advance(event, kind, data, message)
                .unwrap_or(Phase::Unknown);
        }
    }

    // Accept only the contiguous first-step trace of this admitted message.
    // An unknown or missing event permanently rules out NotApplied for this Turn.
    fn advance(&mut self, event: &Value, kind: &str, d: &Value, message: &str) -> Option<Phase> {
        use Phase::*;
        let seq = event["seq"].as_u64()?;
        if self
            .seq
            .is_some_and(|last| last.checked_add(1) != Some(seq))
        {
            return None;
        }
        self.seq = Some(seq);
        let first = d["turn"] == self.turn && d["step"] == 1;
        let retry = d["retry"] == self.attempts;
        Some(match (&self.phase, kind) {
            (Input, "agent/inbox/spliced")
                if d["target"] == "next-turn"
                    && d["inserted"].as_array()?.len() == 1
                    && d["inserted"][0]["role"] == "user"
                    && d["inserted"][0]["id"] == message =>
            {
                Turn
            }
            (Turn, "turn/start") => {
                self.turn = d["turn"].as_u64()?;
                Remove
            }
            (Remove, "agent/inbox/spliced")
                if d["target"] == "next-turn"
                    && d["inserted"].as_array()?.is_empty()
                    && d["removedCount"] == 1 =>
            {
                Step
            }
            (Step, "step/start") if first && fields(d, &["step", "turn"]) => System,
            (System, "system/message") if first => User,
            (User, "user/message") if d["id"] == message && d["role"] == "user" => Header,
            (Header, "request/header") if d["startsSeries"] == true => Attempt,
            (Attempt, "assistant/attempt") if first && rejected_attempt(d) => {
                self.attempts += 1;
                RetryOrEnd
            }
            (RetryOrEnd, "llm/retry") if first && retry && rejected(&d["failure"]) => {
                RetryStarted(d["retryId"].as_str()?.to_owned())
            }
            (RetryStarted(id), "llm/retry-started") if first && retry && d["retryId"] == *id => {
                Attempt
            }
            (RetryOrEnd, "step/end") if first && fields(d, &["step", "turn"]) => TurnEnd,
            (TurnEnd, "turn/end")
                if d["turn"] == self.turn
                    && self.reported
                    && fields(d, &["turn", "reason"])
                    && fields(&d["reason"], &["kind", "error"])
                    && fields(&d["reason"]["error"], &["code", "message"]) =>
            {
                Rejected
            }
            _ => return None,
        })
    }

    pub(super) fn failure(&self, quiescent: bool) -> Option<Error> {
        self.reported.then(|| {
            if matches!(self.phase, Phase::Rejected) && quiescent {
                let message = format!(
                    "DSH 首步 {} 次请求均被供应商限流拒绝（HTTP 429，1302），未生成内容或调用工具，用量为零。",
                    self.attempts
                );
                err("rate_limited", message).technical_not_applied()
            } else {
                err(
                    "rate_limited",
                    "DSH 报告供应商限流（RATE_LIMIT），无法排除本轮已有调用或副作用，请核对原执行。",
                ).technical_unknown()
            }
        })
    }
}

fn fields(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
}

fn rejected(failure: &Value) -> bool {
    failure["code"] == "RATE_LIMIT"
        && fields(failure, &["code", "message"])
        && failure["message"]
            .as_str()
            .and_then(|text| text.strip_prefix("429:"))
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .is_some_and(|body| body["code"] == "1302" && fields(&body, &["code", "message"]))
}

fn rejected_attempt(data: &Value) -> bool {
    let Some([usage, finish]) = data["stream"].as_array().map(Vec::as_slice) else {
        return false;
    };
    let counts = &usage["chunk"]["usage"];
    let reason = &finish["chunk"]["reason"];
    fields(data, &["turn", "step", "stream"])
        && [usage, finish]
            .into_iter()
            .all(|item| item["type"] == "chunk" && fields(item, &["type", "chunk", "time"]))
        && usage["chunk"]["type"] == "usage"
        && fields(&usage["chunk"], &["type", "usage"])
        && ["inputTokens", "outputTokens", "totalTokens"]
            .iter()
            .all(|key| counts[*key].as_u64() == Some(0))
        && counts
            .as_object()
            .is_some_and(|fields| fields.values().all(|n| n.as_u64() == Some(0)))
        && finish["chunk"]["type"] == "finish"
        && fields(&finish["chunk"], &["type", "reason"])
        && reason["kind"] == "error"
        && fields(reason, &["kind", "failure"])
        && rejected(&reason["failure"])
}
