//! One turn of an agent, from the claim to the delivery or the handover. The model runs in a
//! container and talks to nobody but this process. This process asks Control before every call.
use super::{
    brief::{Brief, DELIVER, Transcript, written},
    control::Refusal,
    gateway::{Outcome as Fate, admit, exchange},
    *,
};
use devdesk_adapters::harness::turn::{AgentTurn, TurnEvent, TurnSetup};
use std::time::Instant;

/// Between the last call and the end of the grant there has to be time to record its answer.
const MARGIN: Duration = Duration::from_secs(8);

/// Whether a further call still fits into this turn. The next turn has more time for it, unless the
/// whole grant is shorter than a call may take. Then waiting for a better one would pay for a single
/// call in every turn and never get anywhere. `first`: the time the first call of this turn had.
fn fits(first: Duration, call: Duration, left: Duration) -> bool {
    let wanted = if first < call { first / 2 } else { call };
    left >= wanted + MARGIN
}

/// Recheck after admission: the round trip to Control also used the grant.
fn remaining_call(authorized: Duration, left: Duration) -> Duration {
    authorized.min(left.saturating_sub(MARGIN))
}

/// Why a turn ended without a delivery.
enum End {
    /// Something else goes on from here, now or later.
    Pause {
        code: &'static str,
        message: String,
        after_ms: u64,
    },
    /// A person has to decide about a write.
    Asked,
    /// The turn is not ours any more, or nobody can say what a call has cost.
    Leave { during: String, code: String },
}
type Step<T> = Result<T, End>;

fn pause(code: &'static str, message: impl Into<String>) -> End {
    End::Pause {
        code,
        message: message.into().chars().take(160).collect(),
        after_ms: 0,
    }
}
/// What Control refused. Its explanation may repeat what a model has said.
fn leave(during: &str, code: &str) -> End {
    End::Leave {
        during: during.into(),
        code: code.into(),
    }
}
fn stopping() -> End {
    pause("executor_stopping", "执行端正在停止")
}

struct Turn<'a> {
    desk: &'a Desk,
    /// What identifies the round and proves that it is ours.
    keys: Value,
    grant: Value,
    /// By our own clock, and never later than the end of the grant at Control.
    until: Instant,
    talk: Transcript,
    /// Whether a model has answered in this turn. From then on it is not given back but passed on.
    paid: bool,
    /// How long the first call of this turn was allowed to take.
    first: Option<Duration>,
    /// The last ring of the feed after which the turn was found alive.
    heard: u64,
    looked: Instant,
}

impl Turn<'_> {
    fn call(&self, method: &str, more: Value) -> Result<Value, Refusal> {
        let mut params = self.keys.clone();
        params["command_id"] = json!(id());
        for (key, value) in more.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        self.desk.control.call(method, &params, self.until)
    }

    /// The same, where any refusal means that nothing may follow.
    fn need(&self, method: &str, more: Value) -> Step<Value> {
        self.call(method, more)
            .map_err(|refusal| leave(method, &refusal.code))
    }

    /// Whether the turn was cancelled, revoked or overtaken.
    fn gone(&mut self) -> bool {
        if Instant::now() >= self.until {
            return true;
        }
        let heard = self.desk.bell.count();
        // Taking away the access of a principal rings no bell.
        let pause = if heard == self.heard { 5000 } else { 500 };
        if self.looked.elapsed() < Duration::from_millis(pause) {
            return false;
        }
        self.looked = Instant::now();
        let short = Instant::now() + Duration::from_secs(5);
        let params = self.keys.clone();
        match self
            .desk
            .control
            .call("status", &params, short.min(self.until))
        {
            Ok(answer) if answer["live"] == true => {
                self.heard = heard;
                false
            }
            Ok(_) => true,
            // Without a Control nobody can say. The grant ends by itself.
            Err(refusal) => refusal.over(),
        }
    }

    /// Writes that were asked for in an earlier turn and have been approved since.
    fn finish_approved(&mut self) -> Step<Vec<Value>> {
        let calls = self.grant["tool_calls"].clone();
        let mut done = vec![];
        for call in calls.as_array().into_iter().flatten() {
            if call["status"] == "approved" {
                let more = json!({"tool":call["tool"],"parameters":call["parameters"]});
                let result = match self.call("tool", more) {
                    Ok(result) => result,
                    Err(refusal) if refusal.over() || refusal.code == control::UNREACHED => {
                        return Err(leave("tool", &refusal.code));
                    }
                    Err(refusal) => told(&refusal),
                };
                // The stock has changed since, and the approver has to look again.
                if result["status"] == "awaiting_approval" {
                    return Err(End::Asked);
                }
                done.push(json!({"tool":call["tool"],"parameters":call["parameters"],
                    "result":result}));
            }
        }
        for result in &done {
            self.talk
                .returned(result["tool"].as_str().unwrap_or_default(), result);
        }
        Ok(done)
    }

    fn deliver(&self, delivery: &Value, note: Option<&str>) -> Step<()> {
        let more = json!({"delivery":delivery,"note":note});
        match self.call("deliver", more) {
            Ok(ack) => {
                // Why it was rejected may quote it. The request keeps that, the log does not.
                let accepted = json!({"accepted":ack["accepted"] == true});
                journal::write(Info, "agent.delivered", accepted);
                Ok(())
            }
            Err(refusal) => Err(leave("deliver", &refusal.code)),
        }
    }

    /// Asks Control, sends one call, and records its end before the agent sees the answer.
    fn model(&mut self, model: &Model, agent: &mut AgentTurn, event: &TurnEvent) -> Step<()> {
        let TurnEvent::Model {
            id: frame,
            method,
            path,
            body,
        } = event
        else {
            return Ok(());
        };
        let body = admit(model, method, path, body)
            .map_err(|why| pause("executor_failed", format!("网关拒绝了模型请求：{why}")))?;
        if lease::leaving() {
            return Err(stopping());
        }
        let left = self.until.saturating_duration_since(Instant::now());
        let whole = Duration::from_millis(model.call_ms);
        let patience = whole.min(left.saturating_sub(MARGIN));
        // A call that ends after the grant has an unknown outcome. The next turn has time for it.
        let first = *self.first.get_or_insert(patience);
        if self.paid && !fits(first, whole, left) {
            return Err(pause("executor_stopping", "本轮剩余时间不够再调用一次模型"));
        }
        if patience < Duration::from_secs(1) {
            return Err(pause("executor_failed", "启动用完了本轮时间"));
        }
        let call = id();
        match self.call("send", json!({"call":call})) {
            Ok(_) => (),
            Err(refusal) if refusal.code == "budget_exceeded" => {
                return Err(pause("budget_exceeded", ""));
            }
            Err(refusal) => return Err(leave("send", &refusal.code)),
        }
        let since = Instant::now();
        let remaining = self.until.saturating_duration_since(since);
        let patience = remaining_call(patience, remaining);
        let reply = exchange(model, &body, patience, || self.gone());
        let elapsed = since.elapsed();
        let names = ("devdesk_model_calls_total", "devdesk_model_call_seconds");
        metrics::attempt(names, &[], reply.outcome.name(), since);
        let mut end = json!({"call":call,"outcome":reply.outcome.name(),
            "code":format!("http_{}", reply.status)});
        if let Some(said) = &reply.said {
            self.talk.said(said);
            for (kind, tokens) in [("input", said.input), ("output", said.output)] {
                let given = [("kind", kind)];
                metrics::add(
                    "devdesk_model_tokens_total",
                    &given,
                    tokens.unwrap_or(0) as f64,
                );
            }
            end["usage"] = said.usage(model);
            end["context"] = self.talk.context();
        }
        let settle = Instant::now();
        let result = self.need("settle", end);
        journal::write(
            Info,
            "agent.call_budget",
            json!({
                "outcome":reply.outcome.name(), "available_ms":remaining.as_millis(),
                "allowed_ms":patience.as_millis(), "model_ms":elapsed.as_millis(),
                "settlement_ms":settle.elapsed().as_millis(), "settled":result.is_ok(),
                "remaining_ms":self.until.saturating_duration_since(Instant::now()).as_millis()
            }),
        );
        result?;
        match reply.outcome {
            Fate::Answered => {
                self.paid = true;
                agent
                    .answer_model(frame, reply.status, &reply.kind, &reply.body)
                    .map_err(|error| pause("executor_failed", error.message))
            }
            Fate::Refused | Fate::Unsent => Err(End::Pause {
                code: reply.setback(),
                message: reply.shown(),
                after_ms: reply.retry_after_ms,
            }),
            Fate::Unknown => {
                let during = format!("model {}", reply.shown());
                Err(leave(&during, "model_outcome_unknown"))
            }
        }
    }

    /// `true` once the delivery is made.
    fn tool(
        &mut self,
        brief: &Brief,
        agent: &mut AgentTurn,
        request: &Value,
        name: &str,
        arguments: &Value,
    ) -> Step<bool> {
        if name == DELIVER {
            let delivery = &arguments["delivery"];
            let fits = DomainPackages::validate_service(&self.grant["spec"], delivery);
            if let Err(error) = fits {
                return self
                    .tell(agent, request, name, false, &json!(error.message))
                    .map(|()| false);
            }
            return self.deliver(delivery, None).map(|()| true);
        }
        let Some(tool) = brief.platform_name(name) else {
            return self
                .tell(agent, request, name, false, &json!("没有这个工具"))
                .map(|()| false);
        };
        let answer = self.call("tool", json!({"tool":tool,"parameters":arguments}));
        let (good, result) = match answer {
            Ok(result) if result["status"] == "awaiting_approval" => {
                self.talk.returned(name, &result);
                return Err(End::Asked);
            }
            Ok(result) => (true, result),
            Err(refusal) if refusal.over() || refusal.code == control::UNREACHED => {
                return Err(leave("tool", &refusal.code));
            }
            // The model asked for something that is not possible, and can do better.
            Err(refusal) => (false, told(&refusal)),
        };
        self.tell(agent, request, name, good, &result)
            .map(|()| false)
    }

    fn tell(
        &mut self,
        agent: &mut AgentTurn,
        request: &Value,
        name: &str,
        good: bool,
        result: &Value,
    ) -> Step<()> {
        self.talk.returned(name, result);
        agent
            .answer_tool(request, good, result)
            .map_err(|error| pause("executor_failed", error.message))
    }

    fn work(&mut self, name: &str, model: &Model) -> Step<()> {
        let finished = self.finish_approved()?;
        if let Some(delivery) = self.talk.undelivered()
            && DomainPackages::validate_service(&self.grant["spec"], &delivery).is_ok()
        {
            return self.deliver(&delivery, None);
        }
        let brief =
            Brief::new(&self.grant, &finished).map_err(|code| pause("executor_failed", code))?;
        let start = Instant::now();
        let mut agent = AgentTurn::start(&TurnSetup {
            image: &self.desk.cfg.image,
            model: &model.name,
            protocol: model.protocol.name(),
            context_window: model.context_window,
            max_output_tokens: model.max_output_tokens,
            instructions: &brief.instructions,
            prompt: &brief.prompt,
            tools: brief.tools.clone(),
            lifetime: self.until.saturating_duration_since(Instant::now()),
        })
        .map_err(|error| {
            pause(
                "executor_failed",
                format!("{}: {}", error.code, error.message),
            )
        })?;
        journal::write(
            Info,
            "agent.container_started",
            json!({"model":name,
            "startup_ms":start.elapsed().as_millis(),
            "remaining_ms":self.until.saturating_duration_since(Instant::now()).as_millis()}),
        );
        loop {
            if self.gone() {
                return Err(leave("work", "turn_over"));
            }
            if lease::leaving() {
                return Err(stopping());
            }
            let events = agent
                .poll()
                .map_err(|error| pause("executor_failed", error.message))?;
            if events.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
            }
            for event in &events {
                match event {
                    TurnEvent::Model { .. } => self.model(model, &mut agent, event)?,
                    TurnEvent::Tool {
                        request,
                        name,
                        arguments,
                    } => {
                        if self.tool(&brief, &mut agent, request, name, arguments)? {
                            return Ok(());
                        }
                    }
                    TurnEvent::Ended { reason, text, .. } if self.paid => {
                        let note: String = reason.chars().take(120).collect();
                        return self.deliver(&written(text), Some(&note));
                    }
                    TurnEvent::Ended { reason, .. } => {
                        return Err(pause("executor_failed", reason.clone()));
                    }
                }
            }
        }
    }

    /// Leaves the round in a state in which somebody else can go on.
    fn hand_over(&self, end: &End) -> Result<(), Refusal> {
        let (code, message, after) = match end {
            End::Leave { .. } => return Ok(()),
            End::Asked => (Value::Null, "", 0),
            End::Pause {
                code,
                message,
                after_ms,
            } => (json!(code), message.as_str(), *after_ms),
        };
        let mut more = json!({"turn":self.grant["turn"],"retry_after_ms":after});
        if !code.is_null() {
            more["code"] = code;
            more["message"] = json!(message);
        }
        // Finishing an approved write is progress as well, although no model was asked.
        if !self.paid && !matches!(end, End::Asked) {
            return self.call("release", more).map(drop);
        }
        let saved = self.call(
            "checkpoint",
            json!({"turn":self.grant["turn"],"message":"交接","context":self.talk.context()}),
        )?;
        more["checkpoint"] = saved["checkpoint"].clone();
        more["awaiting"] = json!(matches!(end, End::Asked));
        self.call("yield", more).map(drop)
    }
}

/// A refusal in the words the model gets.
fn told(refusal: &Refusal) -> Value {
    json!({"error":refusal.code,"message":refusal.message})
}

pub(super) fn run(desk: &Desk, item: &Value) {
    let request = item["request_id"].as_str().unwrap_or_default();
    let began = Instant::now();
    let claim = desk.control.call(
        "claim",
        &json!({"request_id":request,"command_id":id(),"recorded":true}),
        began + Duration::from_secs(20),
    );
    let grant = match claim {
        Ok(grant) if grant["claimed"] == false => return,
        Ok(grant) => grant,
        Err(refusal) => {
            desk.not_now(request, &refusal);
            return;
        }
    };
    let span = grant["until"]
        .as_u64()
        .zip(grant["at"].as_u64())
        .map_or(0, |(until, at)| until.saturating_sub(at));
    let mut turn = Turn {
        desk,
        keys: json!({"request_id":request,"round_id":grant["round_id"],"grant":grant["grant"]}),
        until: began + Duration::from_millis(span),
        talk: Transcript::resumed(&grant["context"]),
        paid: false,
        first: None,
        // Something may have happened between the claim and now.
        heard: desk.bell.count().wrapping_sub(1),
        looked: began,
        grant,
    };
    journal::write(
        Info,
        "agent.turn_claimed",
        json!({"turn":turn.grant["turn"]}),
    );
    metrics::add("devdesk_claims_total", &[("outcome", "taken")], 1.0);
    let name = turn.grant["model"].as_str().unwrap_or_default().to_owned();
    let result = match desk.cfg.models.get(&name) {
        Some(model) => turn.work(&name, model),
        None => Err(pause("model_missing", format!("缺少模型 {name}"))),
    };
    // The container is gone by now. Only then may anybody else take the round.
    let Err(end) = result else {
        return ended("delivered");
    };
    let (how, why) = match &end {
        End::Asked => ("asked", json!({})),
        End::Pause { code, message, .. } => ("handed_over", json!({"code":code,"message":message})),
        End::Leave { during, code } => ("left", json!({"code":code,"during":during})),
    };
    let level = if how == "asked" { Info } else { Warn };
    let mut what = why;
    what["how"] = json!(how);
    journal::write(level, "agent.turn_ended", what);
    ended(how);
    if let Err(refusal) = turn.hand_over(&end) {
        let why = json!({"code":refusal.code});
        journal::write(Warn, "agent.not_handed_over", why);
    }
}

/// Counts a turn by how it ended.
pub(super) fn ended(how: &str) {
    metrics::add("devdesk_agent_turns_total", &[("outcome", how)], 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_ends_before_a_call_it_has_no_time_for_but_a_short_grant_is_used() {
        let s = Duration::from_secs;
        // A grant of two minutes, and calls of up to ninety seconds.
        assert!(fits(s(90), s(90), s(100)));
        assert!(!fits(s(90), s(90), s(90)));
        // A grant of forty seconds never has ninety.
        assert!(fits(s(30), s(90), s(35)));
        assert!(!fits(s(30), s(90), s(20)));
        assert_eq!(remaining_call(s(90), s(120)), s(90));
        assert_eq!(remaining_call(s(90), s(28)), s(20));
        assert_eq!(remaining_call(s(90), s(7)), Duration::ZERO);
    }
}
