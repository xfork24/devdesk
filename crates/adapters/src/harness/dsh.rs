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
    provider_code: Option<&'static str>,
    /// The provider's words. They decide the limit and never leave this module.
    said: String,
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
            let error = &data["reason"]["error"];
            self.reported = data["reason"]["kind"] == "error" && error["code"] == "RATE_LIMIT";
            if data["reason"]["kind"] == "error" {
                for part in ["code", "message"] {
                    self.said.push(' ');
                    self.said.push_str(error[part].as_str().unwrap_or_default());
                }
            }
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
            (Input, "permission/preset") if d["preset"] == "devdesk" && fields(d, &["preset"]) => {
                Input
            }
            (Input, "sandbox/mode") if d["mode"] == "read-only" && fields(d, &["mode"]) => Input,
            (Input, "approval/policy") if d["policy"] == "never" && fields(d, &["policy"]) => Input,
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
            // Newer DSH titles the session and supplies context snapshots
            // before the first attempt. These are not additional user turns.
            (Header, "user/message")
                if d["role"] == "user"
                    && d["source"]["form"] == "snapshot"
                    && matches!(
                        d["source"]["kind"].as_str(),
                        Some("runtime-context" | "time-context")
                    )
                    && fields(d, &["id", "role", "source", "content"]) =>
            {
                Header
            }
            (Header, "request/header")
                if d["startsSeries"] == true
                    || (d["reason"] == "initial"
                        && fields(d, &["reason", "header"])
                        && fields(&d["header"], &["config", "tools"])) =>
            {
                Attempt
            }
            (Attempt, "request/context")
                if self.attempts == 0 && fields(d, &["contextWindow", "model", "provider"]) =>
            {
                Attempt
            }
            (Attempt, "session/title")
                if self.attempts == 0
                    && d["source"]["kind"] == "fallback"
                    && fields(d, &["messageSeqs", "source", "title"]) =>
            {
                Attempt
            }
            (Attempt, "assistant/attempt") if first => {
                let code = rejected_attempt(d)?;
                if *self.provider_code.get_or_insert(code) != code {
                    return None;
                }
                self.attempts += 1;
                if self.said.is_empty() {
                    self.said = d["stream"][1]["chunk"]["reason"]["failure"]["message"]
                        .as_str()?
                        .to_owned();
                }
                RetryOrEnd
            }
            (RetryOrEnd, "llm/retry")
                if first && retry && rejection_code(&d["failure"]) == self.provider_code =>
            {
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

    pub(super) fn failure(
        &self,
        quiescent: bool,
        watch: &provider_limit::ProviderWatch,
    ) -> Option<Error> {
        let refused_first = matches!(self.phase, Phase::Rejected) && quiescent;
        let effect = if refused_first {
            ProviderLimitEffect::None
        } else {
            ProviderLimitEffect::Unknown
        };
        let mut limit = watch.limit(&Value::Null, &self.said, effect).or_else(|| {
            self.reported.then(|| ProviderLimit {
                kind: ProviderLimitKind::Throttled,
                scope: watch.scope.clone(),
                effect,
                code: None,
                resets_at: None,
                retry_after_ms: None,
            })
        })?;
        if !limit.waitable() && quiescent {
            // Nothing is resent on its own here; this only spares the reconciliation
            // of a turn that never got past the login or the account balance.
            limit.effect = watch.effect();
        }
        let detail = if refused_first {
            format!(
                "HTTP 429，{}，DSH 首步 {} 次请求均被拒绝，未生成内容或调用工具，用量为零",
                self.provider_code.unwrap_or_default(),
                self.attempts
            )
        } else {
            "DSH 报告".into()
        };
        let message = provider_limit::explain(&limit, &detail);
        Some(limit.error(message))
    }
}

fn fields(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
}

fn rejection_code(failure: &Value) -> Option<&'static str> {
    if failure["code"] != "RATE_LIMIT" || !fields(failure, &["code", "message"]) {
        return None;
    }
    let body: Value =
        serde_json::from_str(failure["message"].as_str()?.strip_prefix("429:")?).ok()?;
    if !fields(&body, &["code", "message"]) {
        return None;
    }
    [
        "1302", "1303", "1304", "1305", "1308", "1309", "1310", "1311", "1113",
    ]
    .into_iter()
    .find(|code| body["code"] == *code)
}

fn rejected_attempt(data: &Value) -> Option<&'static str> {
    let [usage, finish] = data["stream"].as_array()?.as_slice() else {
        return None;
    };
    let counts = &usage["chunk"]["usage"];
    let reason = &finish["chunk"]["reason"];
    let empty = fields(data, &["turn", "step", "stream"])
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
        && fields(reason, &["kind", "failure"]);
    empty.then_some(())?;
    rejection_code(&reason["failure"])
}
