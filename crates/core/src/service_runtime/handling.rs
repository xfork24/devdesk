//! What a person can do about a request that does not go on by itself: why it stands still, who
//! has to act, and the actions the platform accepts. Both hosts show this and check against it.
use super::*;
use failure::{Class, registered};
mod business;
mod turn;
pub use turn::{TURNS, turn};

/// Who has to act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    /// Runs the deployment: credentials, grants, containers, storage.
    Operator,
    /// Publishes the service package.
    Developer,
    /// Decides about, or confirms, a business transaction.
    Counterparty,
}

impl Party {
    pub fn name(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Developer => "developer",
            Self::Counterparty => "counterparty",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Run the same step again under the same identity, now that its cause is gone.
    Resume,
    Cancel,
    /// Prove what a paid recognition cost before anything else may happen.
    ReconcileCharge,
    /// Approve, settle or compensate through the transaction interface.
    Transaction,
    Approve,
    /// Refuse the operation that waits for approval.
    Reject,
    /// Authorise another inverse in place of a refused or expired one. It needs its own approval.
    ReplaceUndo,
    /// End the request although a named amount stays with the target.
    AcceptResidual,
    /// Let the business of an ended request be attempted again, under a new identity.
    AllowAttempt,
    /// Bring the target's signed receipt instead of waiting for the next question.
    SubmitEvidence,
    /// Ask quickly again for a while.
    ExtendProbes,
    /// Name who clears a discrepancy outside the platform.
    Correction,
}

const MOVES: &[(Move, &str, &str, &str)] = &[
    (Move::Resume, "resume", "service.resolve", "admin"),
    (Move::Cancel, "cancel", "service.resolve", "admin"),
    (
        Move::ReconcileCharge,
        "reconcile_charge",
        "service.providers.reconcile",
        "admin",
    ),
    (
        Move::Transaction,
        "transaction",
        "service.transaction",
        "approver",
    ),
    (Move::Approve, "approve", "service.transaction", "approver"),
    (Move::Reject, "reject", "service.transaction", "approver"),
    (
        Move::ReplaceUndo,
        "replace_undo",
        "service.resolve",
        "admin",
    ),
    (
        Move::AcceptResidual,
        "accept_residual",
        "service.resolve",
        "admin",
    ),
    (
        Move::AllowAttempt,
        "allow_attempt",
        "service.resolve",
        "admin",
    ),
    (
        Move::SubmitEvidence,
        "submit_evidence",
        "service.transaction",
        "observer",
    ),
    (
        Move::ExtendProbes,
        "extend_probes",
        "service.transaction",
        "admin",
    ),
    (
        Move::Correction,
        "correction",
        "service.transaction",
        "admin",
    ),
];

impl Move {
    fn row(self) -> (&'static str, &'static str, &'static str) {
        let found = MOVES.iter().find(|(step, ..)| *step == self);
        found.map_or(("", "", ""), |(_, name, method, role)| {
            (*name, *method, *role)
        })
    }
    pub fn name(self) -> &'static str {
        self.row().0
    }
    pub fn parse(name: &str) -> Option<Self> {
        let found = MOVES.iter().find(|(_, known, ..)| *known == name);
        found.map(|(step, ..)| *step)
    }
}

/// The open question of a request.
#[derive(Debug, PartialEq)]
pub struct Handling {
    pub code: String,
    pub party: Party,
    pub moves: &'static [Move],
    /// The platform keeps trying meanwhile.
    pub retrying: bool,
    message: Option<&'static str>,
    /// The business operation in question, with the team its contract names.
    operation: Value,
}

fn code(detail: &Value) -> Option<&str> {
    detail["code"].as_str().filter(|code| !code.is_empty())
}

/// Requests in a business transaction. Its ledger decides what may follow.
fn transaction(r: &Value) -> Option<Handling> {
    let name = if r["posting_conflict"].is_string() {
        "posting_disputed"
    } else if r["has_transactions"] == true && code(&r["error"]) == Some("needs_reconciliation") {
        "needs_reconciliation"
    } else if r["pending_transactions"]
        .as_array()
        .is_some_and(|open| !open.is_empty())
        || matches!(
            r["pending"].as_str(),
            Some("transaction_authorization_required" | "atomic_approval_required")
        )
    {
        "transaction_pending"
    } else {
        return None;
    };
    Some(Handling {
        code: name.into(),
        party: Party::Counterparty,
        moves: &[Move::Transaction, Move::Cancel],
        retrying: false,
        message: None,
        operation: Value::Null,
    })
}

fn blocked(r: &Value) -> Handling {
    if let Some(open) = transaction(r) {
        return open;
    }
    let code = code(&r["error"]).unwrap_or("internal");
    let (party, moves): (_, &[_]) = match (code, registered(code)) {
        ("ocr_needs_reconciliation", _) => (Party::Operator, &[Move::ReconcileCharge]),
        // The recorded result belongs to another state of the request, which does not return.
        ("external_fact_stale", _) => (Party::Operator, &[Move::Cancel]),
        (_, Some(Class::Refused | Class::Invalid | Class::Delivery)) => {
            (Party::Developer, &[Move::Resume, Move::Cancel])
        }
        _ => (Party::Operator, &[Move::Resume, Move::Cancel]),
    };
    Handling {
        code: code.into(),
        party,
        moves,
        retrying: false,
        message: None,
        operation: Value::Null,
    }
}

/// `None` while a request works, waits for an answer it asked for, or has ended.
pub fn open(r: &Value) -> Option<Handling> {
    if let Some(open) = business::open(r) {
        return open;
    }
    if let Some(open) = business::outside(r) {
        return Some(open);
    }
    if r["status"] == "blocked" {
        return Some(blocked(r));
    }
    let code = code(&r["last_step_error"])?;
    let party = match registered(code) {
        Some(Class::Refused | Class::Invalid | Class::Interrupted) => Party::Developer,
        _ => Party::Operator,
    };
    let moves: &[_] = match r["status"].as_str()? {
        "queued" => &[Move::Resume, Move::Cancel],
        "running" | "waiting_child" => &[Move::Cancel],
        _ => return None,
    };
    Some(Handling {
        code: code.into(),
        party,
        moves,
        retrying: true,
        message: None,
        operation: Value::Null,
    })
}

/// What `handling` found, as every reader of the request sees it. `local`: a development Host.
pub fn shown(r: &Value, local: bool) -> Value {
    let Some(open) = self::open(r) else {
        return Value::Null;
    };
    let told = ["error", "last_step_error"]
        .iter()
        .find_map(|key| r[*key]["message"].as_str().filter(|m| !m.is_empty()));
    let message = match (open.code.as_str(), told) {
        ("transaction_pending", _) => "业务操作等待批准、派发或回执",
        ("posting_disputed", _) => "同一笔入账回执对应了两项业务操作，等待核对",
        ("lease_losses_exhausted", _) => "执行节点多次在执行中失联，已停止自动接管",
        _ if open.message.is_some() => open.message.unwrap_or_default(),
        (_, Some(message)) => message,
        (code, None) => failure::statement(registered(code).unwrap_or(Class::Fault)),
    };
    let actions: Vec<_> = open
        .moves
        .iter()
        .map(|step| {
            let (action, method, role) = step.row();
            // The transaction interface differs between the hosts.
            let method = if *step == Move::Transaction && local {
                "service.transaction.local"
            } else {
                method
            };
            json!({"action":action,"method":method,"role":role})
        })
        .collect();
    let mut seen = json!({"code":open.code,"message":message,"responsible":open.party.name(),
        "retrying":open.retrying,"actions":actions});
    if open.operation.is_object() {
        seen["operation"] = open.operation;
    }
    seen
}

/// Notes who decided what and why. The note stays with the request and its archive.
/// `detail`: what a decision about money names, otherwise null.
pub fn note(
    r: &mut Value,
    step: Move,
    actor: &str,
    reason: &str,
    detail: Value,
    now: u64,
) -> Result<()> {
    require(!actor.trim().is_empty(), "处置需要操作人")?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(err("invalid_params", "处置需要说明原因"));
    }
    let open = self::open(r);
    let mut entry = json!({"action":step.row().0,"by":actor,"reason":reason,"at":now,
        "code":open.map(|o| o.code),"revision":r["revision"],"step":r["step"]});
    if !detail.is_null() {
        entry["detail"] = detail;
    }
    match r["resolutions"].as_array_mut() {
        Some(notes) => notes.push(entry),
        None => r["resolutions"] = json!([entry]),
    }
    Ok(())
}

/// Lets the same step run again at once. What it already did outside is found by its identity.
pub fn resume(r: &mut Value, actor: &str, reason: &str, now: u64) -> Result<()> {
    if !open(r).is_some_and(|open| open.moves.contains(&Move::Resume)) {
        return Err(err("not_resumable", "这个请求当前不能恢复执行"));
    }
    note(r, Move::Resume, actor, reason, Value::Null, now)?;
    if business::open(r).is_some() {
        // Its step already waits outside. Only the reason not to go on is taken away.
        r["saga_blocker"] = Value::Null;
        return Ok(());
    }
    failure::resolved(r);
    r["error"] = Value::Null;
    r["pending"] = Value::Null;
    r["lease_losses"] = json!(0);
    r["wake_at"] = json!(now);
    r["status"] = json!("queued");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(code: &str) -> Value {
        json!({"status":"blocked","revision":4,"step":2,"error":{"code":code}})
    }

    #[test]
    fn every_reason_to_stop_has_an_action_and_a_responsible_party() {
        let codes = failure::codes().chain(["lease_losses_exhausted", "a_code_nobody_listed"]);
        for code in codes {
            let shown = shown(&blocked(code), false);
            assert!(shown["responsible"].is_string(), "{code}");
            assert!(shown["message"].as_str().is_some_and(|m| !m.is_empty()));
            let actions = shown["actions"].as_array().unwrap();
            assert!(!actions.is_empty(), "{code}");
            assert!(actions.iter().all(|a| a["method"].is_string()));
        }
        for extra in [
            json!({"pending_transactions":[{}]}),
            json!({"posting_conflict":"entry"}),
            json!({"pending":"atomic_approval_required"}),
        ] {
            let mut r = json!({"status":"blocked","error":null});
            for (key, value) in extra.as_object().unwrap() {
                r[key] = value.clone();
            }
            let open = open(&r).unwrap();
            assert_eq!(open.party, Party::Counterparty, "{r}");
            assert!(resume(&mut r, "admin", "再试", 1).is_err(), "{r}");
        }
    }

    #[test]
    fn a_resumed_request_runs_the_same_step_and_keeps_who_decided() {
        let mut r = blocked("execution_denied");
        r["lease_losses"] = json!(9);
        assert_eq!(
            resume(&mut r, "ops", " ", 7).unwrap_err().code,
            "invalid_params"
        );
        resume(&mut r, "ops", "授权已恢复", 7).unwrap();
        assert_eq!((&r["status"], &r["step"]), (&json!("queued"), &json!(2)));
        assert!(r["error"].is_null() && r["lease_losses"] == 0);
        let note = &r["resolutions"][0];
        assert_eq!(note["code"], "execution_denied");
        assert_eq!((&note["by"], &note["at"]), (&json!("ops"), &json!(7)));
        assert!(open(&r).is_none());
    }

    #[test]
    fn a_charge_nobody_proved_is_not_sent_again() {
        let mut r = blocked("ocr_needs_reconciliation");
        assert_eq!(open(&r).unwrap().moves, [Move::ReconcileCharge]);
        assert_eq!(
            resume(&mut r, "ops", "再试", 1).unwrap_err().code,
            "not_resumable"
        );
    }

    #[test]
    fn a_step_that_keeps_waiting_can_be_ended_or_tried_at_once() {
        let mut r = json!({"status":"queued","revision":4,"step":2,"deferrals":40,
            "last_step_error":{"code":"docker_daemon_unavailable","message":"检查 Docker"}});
        let open = open(&r).unwrap();
        assert!(open.retrying && open.moves == [Move::Resume, Move::Cancel]);
        resume(&mut r, "ops", "Docker 已启动", 9).unwrap();
        assert!(r.get("deferrals").is_none() && r["wake_at"] == 9);
        assert!(super::open(&json!({"status":"queued"})).is_none());
        assert!(super::open(&json!({"status":"completed"})).is_none());
    }
}
