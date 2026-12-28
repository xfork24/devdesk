//! Portable, replayable decisions. Epoch, node and lease are checked at the
//! commit boundary, never used as a business identity during recovery.
use super::*;
use devdesk_domain::Error;
use failure::Class;
use serde::{Deserialize, Serialize};

pub const FORMAT: u64 = 1;
pub const SEMANTICS: &str = "devdesk.service/1";
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Continue,
    Wait,
    /// The same step runs again at `wake_at`.
    Defer,
    /// The request stands still until somebody acts.
    #[serde(alias = "reconcile")]
    Stop,
    /// The host stops what the request owns outside. The request ends when that is settled.
    Compensate,
    Close,
}
/// The states that only the core writes, see `transition`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Blocked,
    Cancelling,
    Cancelled,
    Failed,
}
/// Stored in checkpoints. Older ones carry two more fields, which nobody read.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Verdict {
    pub action: Action,
    pub event: String,
    pub reason: String,
    pub wake_at: Option<u64>,
    /// The state the request is in from now on, where the verdict changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
}
pub(super) fn verdict(action: Action, event: &str, reason: &str) -> Verdict {
    Verdict {
        action,
        event: event.into(),
        reason: reason.into(),
        wake_at: None,
        status: None,
    }
}
impl Verdict {
    pub(super) fn after(mut self, wake_at: u64) -> Self {
        self.wake_at = Some(wake_at);
        self
    }
    pub(super) fn to(mut self, status: Status) -> Self {
        self.status = Some(status);
        self
    }
}

/// What the persisted view alone asks for next. A checkpoint records this and replay repeats it.
fn onward(r: &Value) -> Verdict {
    use Action::*;
    let status = r["status"].as_str().unwrap_or_default();
    if status == "completed" {
        return verdict(Close, "request.completed", "");
    }
    if r["wake_at"].is_u64() || status.starts_with("waiting_") {
        let mut waiting = verdict(Wait, "request.waiting", "");
        waiting.wake_at = r["wake_at"].as_u64();
        return waiting;
    }
    verdict(Continue, "request.progress", "")
}

/// What an error means for the request it happened to. No attempt count ends a technical
/// failure or a wait for capacity.
pub fn decide(r: &Value, error: &Error, now: u64) -> Verdict {
    use Action::*;
    let class = failure::class(error);
    let count = |key: &str| r[key].as_u64().unwrap_or(0);
    let deferred = |event: &str| {
        let pause = failure::pause(class, count("deferrals"));
        verdict(Defer, event, &error.code).after(now.saturating_add(pause))
    };
    let failed = |event: &str| verdict(Close, event, &error.code).to(Status::Failed);
    match class {
        Class::Store => deferred("storage.retry"),
        Class::Busy | Class::Unavailable | Class::Interrupted => deferred("effect.deferred"),
        Class::Delivery => failed("delivery.rejected"),
        Class::Refused | Class::Invalid | Class::Fault
            if error.code != "undeclared_operation" && failure::outstanding(r, class) =>
        {
            match failure::step_pause(class, count("step_errors")) {
                Some(pause) => {
                    verdict(Defer, "effect.deferred", &error.code).after(now.saturating_add(pause))
                }
                None => compensated(error),
            }
        }
        Class::Refused | Class::Invalid
            if r["local_group"].is_object()
                || r["undo"].is_object()
                || r["has_transactions"] == true =>
        {
            compensated(error)
        }
        Class::Refused | Class::Invalid => failed("request.failed"),
        Class::Unsettled | Class::Unauthorized | Class::Fault => {
            verdict(Stop, "request.blocked", &error.code).to(Status::Blocked)
        }
    }
}

fn compensated(error: &Error) -> Verdict {
    verdict(Action::Compensate, "request.cancelling", &error.code).to(Status::Cancelling)
}

/// Carries the verdict into the request, with why the step did not go through. A deferred step
/// keeps its state, and its reason where the caller reads it until the step goes through; any
/// other verdict puts the reason in `error`.
pub fn record_failure(r: &mut Value, error: &Error, now: u64, trial: bool) -> Verdict {
    let v = decide(r, error, now);
    let detail = failure::describe(error, &r["step"], trial);
    if v.action == Action::Defer {
        let counter = if failure::class(error).retried() {
            "deferrals"
        } else {
            "step_errors"
        };
        if v.event != "storage.retry" {
            r[counter] = json!(r[counter].as_u64().unwrap_or(0).saturating_add(1));
        }
        r["last_step_error"] = detail;
    } else {
        r["error"] = detail;
    }
    remember(r, &v, now, STEP);
    #[cfg(feature = "planted-rules")]
    planted::other_reason(r);
    transition::apply(r, &v);
    v
}

/// The entry of a verdict about a step. The others are in `transition`.
pub(super) const STEP: &str = "step";
/// `entry`: which rule was asked, so that replay asks the same one.
pub(super) fn remember(r: &mut Value, v: &Verdict, now: u64, entry: &str) {
    r["decision"] = json!({"verdict":v,"at":now,"entry":entry,"revision":r["revision"],"step":r["step"],"intent_digest":hash(&r["intent"])});
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectBoundary {
    Pure,
    Atomic,
    External,
}
pub fn boundary(op: ServiceOperation) -> EffectBoundary {
    use ServiceOperation::*;
    match op {
        Wait | Continue | Fail => EffectBoundary::Pure,
        Business | Workflow | File | Material => EffectBoundary::External,
        _ => EffectBoundary::Atomic,
    }
}

pub fn stamp(r: &Value, plan: &ServiceStepPlan, e: &Value, clock: u64) -> Value {
    json!({"format":FORMAT,"interpreter":SEMANTICS,"package":r["digest"],"step":plan.identity.ordinal,
        "request":plan.identity.request_id,"command":plan.command_id,"effect":hash(e),"revision":r["revision"],
        "read_set":hash(&(&r["contract"],&r["files"],&r["dependencies_digest"],&r["state"],&r["input"])),
        "authority":hash(&(&r["owner"],&r["project_id"],&r["scope"],&r["release_id"])),
        "epoch":r["epoch"],"node":r["node"],"at":clock,"intent":hash(&r["intent"])})
}
/// What an external result was made from, without who asked for it. The result answers the same
/// step for any later owner as long as this has not changed.
pub fn basis(r: &Value, plan: &ServiceStepPlan, e: &Value) -> String {
    let mut stamp = stamp(r, plan, e, 0);
    if let Some(row) = stamp.as_object_mut() {
        for key in ["epoch", "node", "revision", "at"] {
            row.remove(key);
        }
    }
    hash(&stamp)
}
/// Checks a recorded external result against the step that wants to use it. A result recorded
/// by an owner that had lost its right is accepted when it was made from the same facts.
pub fn reverify(fact: &Value, r: &Value, plan: &ServiceStepPlan, e: &Value) -> Result<()> {
    require(
        fact["effect"] == hash(e) && fact["request"] == r["id"],
        "外部操作指纹冲突",
    )?;
    if fact["stale"] == true && fact["basis"] != basis(r, plan, e) {
        return Err(err(
            "external_fact_stale",
            "旧执行者的回执与当前步骤不符，仅供核对",
        ));
    }
    Ok(())
}
/// Whether the owner that started the external work may still commit with its result.
/// `waiting`: this request, or work it called, waits for a person, whose time never counts.
pub fn revalidate(
    original: &Value,
    live: &Value,
    plan: &ServiceStepPlan,
    e: &Value,
    at: u64,
    waiting: bool,
) -> Result<()> {
    let before = stamp(original, plan, e, at);
    let after = stamp(live, plan, e, at);
    if ExecutionScope::bind(original)?.check(live).is_err()
        || original["id"] != live["id"]
        || live["id"] != plan.identity.request_id
        || before != after
        || live["status"] != "running"
        || live["step"] != plan.identity.ordinal
        || live["progress_deadline"].as_u64().is_some_and(|t| t <= at)
        || (live.get("until").is_some() && live["until"].as_u64().is_none_or(|t| t <= at))
        || (!waiting && live["deadline"].as_u64().is_some_and(|t| t <= at))
    {
        return Err(err("stale", "返还事实已不属于当前执行权"));
    }
    Ok(())
}

pub fn safe_fact(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().all(safe_fact),
        Value::Object(items) => items.iter().all(|(key, v)| {
            !matches!(
                key.to_ascii_lowercase().as_str(),
                "authorization"
                    | "access_token"
                    | "token"
                    | "api_key"
                    | "secret"
                    | "password"
                    | "process_handle"
                    | "pid"
                    | "tmpdir"
                    | "grant"
            ) && safe_fact(v)
        }),
        Value::String(s) => ![
            "/tmp/",
            "/private/tmp/",
            "/var/folders/",
            "/private/var/folders/",
            "file://",
            "Bearer ",
        ]
        .iter()
        .any(|p| s.starts_with(*p)),
        _ => true,
    }
}

/// Persist only portable state and content-addressed evidence references.
/// The caller stores the corresponding observation alongside the checkpoint.
pub fn checkpoint(
    before: &Value,
    after: &Value,
    plan: &ServiceStepPlan,
    next: &Value,
    clock: u64,
) -> Result<Value> {
    if !capability::declaration(&before["contract"]).is_null()
        && (!safe_fact(&after["state"]) || !safe_fact(&after["receipt"]))
    {
        return Err(err(
            "incompatible_checkpoint",
            "检查点含凭据、临时路径或进程句柄",
        ));
    }
    let verdict = onward(after);
    let mut cp = json!({"operation":stamp(before,plan,&next["effect"],clock),"version":FORMAT,"interpreter":SEMANTICS,
        "step":after["step"],"dependencies":after["dependencies_digest"],"package":after["digest"],
        "contract":hash(&after["contract"]),"state_digest":hash(&after["state"]),"receipt_digest":hash(&after["receipt"]),
        "frozen":frozen(after),
        "facts":hash(&(&after["receipt"],&after["interaction"],&after["round"]["id"],&after["files"])),
        "generated":{"question":after["interaction"]["interaction_id"],"round":after["round"]["id"]},
        "verdict":verdict,"kind":next["effect"]["kind"],"status":after["status"],"wake_at":after["wake_at"]});
    // The effect of a file or a material is in the intent that was recorded before it.
    if !matches!(
        plan.operation,
        ServiceOperation::File | ServiceOperation::Material
    ) {
        cp["asked"] = next["effect"].clone();
    }
    cp["seal"] = json!(hash(&cp));
    Ok(cp)
}
// Fields which may not change between a durable step and its resumption.
// A new lease, user answers, model delivery or a child receipt may change.
fn frozen(r: &Value) -> String {
    hash(&(
        &r["input"],
        &r["files"],
        &r["service"],
        &r["version"],
        &r["organization"],
        &r["root_request_id"],
        &r["parent_request_id"],
        &r["interaction_mode"],
    ))
}

fn authority(r: &Value) -> String {
    hash(&(&r["owner"], &r["project_id"], &r["scope"], &r["release_id"]))
}

/// The release authority has approved a protocol-only migration. Validate
/// the original checkpoint before binding it to the target. Preserve the
/// executed step and its original stamp for replay.
pub fn repin(r: &mut Value, target: &str, approval: &str) -> Result<()> {
    require(
        r["status"] == "waiting_interaction" && !target.is_empty() && !approval.is_empty(),
        "迁移必须经过审批且处于等待状态",
    )?;
    restore(r)?;
    r["release_id"] = json!(target);
    if !r["continuation"].is_null() {
        let binding = authority(r);
        let cp = &mut r["continuation"];
        let prior = cp
            .as_object_mut()
            .ok_or_else(invalid)?
            .remove("seal")
            .ok_or_else(invalid)?;
        cp["repin"] = json!({"authority":binding,"approval":approval,"previous":prior});
        cp["seal"] = json!(hash(&cp));
    }
    Ok(())
}

pub fn restore(r: &Value) -> Result<()> {
    let cp = &r["continuation"];
    if cp.is_null() && (r["step"] == 0 || capability::declaration(&r["contract"]).is_null()) {
        return Ok(());
    }
    let mut unsigned = cp.clone();
    let seal = unsigned
        .as_object_mut()
        .and_then(|m| m.remove("seal"))
        .unwrap_or_default();
    if seal != hash(&unsigned)
        || cp["version"] != FORMAT
        || cp["interpreter"] != SEMANTICS
        || cp["step"] != r["step"]
        || cp["dependencies"] != r["dependencies_digest"]
        || cp["package"] != r["digest"]
        || cp["contract"] != hash(&r["contract"])
        || cp["state_digest"] != hash(&r["state"])
        || cp["operation"]["request"] != r["id"]
        || cp.get("repin").unwrap_or(&cp["operation"])["authority"] != authority(r)
        || cp.get("frozen").is_some_and(|v| *v != frozen(r))
        || !cp["facts"].is_string()
        || (matches!(cp["kind"].as_str(), Some("file" | "material" | "business"))
            && cp["receipt_digest"] != hash(&r["receipt"]))
    {
        return Err(err(
            "incompatible_checkpoint",
            "检查点依赖、版本或必需事实不匹配",
        ));
    }
    Ok(())
}

/// What one checkpoint alone can tell: whether its facts are the recorded ones and what follows
/// from its state. How the request got there is decided again by `replay::history`.
pub fn replay(row: &Value, receipt: &Value, question: &Value, files: &Value) -> Result<Verdict> {
    restore(row)?;
    let cp = &row["continuation"];
    let digest = hash(&(receipt, question, &cp["generated"]["round"], files));
    if cp["receipt_digest"] != hash(receipt) || cp["facts"] != digest {
        return Err(err("missing_fact", "回放事实缺失或已变更"));
    }
    let verdict =
        serde_json::from_value::<Verdict>(cp["verdict"].clone()).map_err(|_| invalid())?;
    let projected = json!({"status":cp["status"],"wake_at":cp["wake_at"]});
    if verdict != onward(&projected) {
        return Err(err("incompatible_checkpoint", "解释器语义不符"));
    }
    Ok(verdict)
}

pub fn remaining(prompt: &Value, prior: &[Value], subject: &str) -> Result<u64> {
    let q = prompt["quorum"].as_u64().unwrap_or(1);
    require(
        (1..=25).contains(&q) && (q == 1 || prompt["role"] == "approver"),
        "会签门槛无效",
    )?;
    let mut seen = std::collections::BTreeSet::new();
    for row in prior
        .iter()
        .filter(|v| v["interaction_id"] == prompt["interaction_id"])
    {
        if let Some(old) = row["subject"].as_str() {
            if old == subject {
                return Err(err("interaction_closed", "已提交此决定"));
            }
            seen.insert(old);
        }
    }
    Ok(q.saturating_sub(seen.len() as u64 + 1))
}
/// Whether the parent may take the result. One that takes a refused child for a completed one
/// ends with the reason of that child.
pub fn adoptable(child: &Value, edge: &Value) -> Result<()> {
    let withdrawn = edge["withdrawn"] == true;
    if child["status"] == "completed" && !withdrawn {
        return Ok(());
    }
    let cause = failure::kept(&child["error"]);
    let refused = matches!(failure::class(&cause), Class::Refused | Class::Invalid);
    if child["status"] == "failed" && !withdrawn && refused {
        return Err(cause);
    }
    Err(err("adoption_denied", "调用没有可采纳的结果"))
}

#[cfg(test)]
mod checks {
    use super::*;
    fn row() -> Value {
        json!({"id":"request","step":1,"digest":"artifact","project_id":"project","epoch":1,"revision":2,"node":"a",
        "until":10,"deadline":30,"files":[],"intent":{"kind":"material"},"contract":{},"status":"running","state":{"n":1}})
    }
    #[test]
    fn stale_external_receipts_never_advance() {
        let r = row();
        let e = json!({"kind":"material"});
        let plan = prepare(&r, &e).unwrap();
        revalidate(&r, &r, &plan, &e, 9, false).unwrap();
        assert!(revalidate(&r, &r, &plan, &e, 10, false).is_err());
        for key in [
            "node",
            "epoch",
            "id",
            "status",
            "organization",
            "service",
            "version",
            "parent_request_id",
            "root_request_id",
            "interaction_mode",
            "until",
            "owner",
            "revision",
            "step",
            "intent",
            "dependencies_digest",
            "files",
            "contract",
            "state",
            "project_id",
            "scope",
        ] {
            let mut live = r.clone();
            live[key] = json!("changed");
            assert_eq!(
                revalidate(&r, &live, &plan, &e, 9, false).unwrap_err().code,
                "stale",
                "{key}"
            );
        }
    }
    #[test]
    fn a_late_receipt_answers_the_same_step_for_its_next_owner() {
        let r = row();
        let e = json!({"kind":"material"});
        let plan = prepare(&r, &e).unwrap();
        let fact =
            json!({"request":r["id"],"effect":hash(&e),"basis":basis(&r,&plan,&e),"stale":true});
        let mut next = r.clone();
        for (key, value) in [
            ("epoch", json!(7)),
            ("node", json!("b")),
            ("revision", json!(9)),
        ] {
            next[key] = value;
        }
        reverify(&fact, &next, &plan, &e).unwrap();
        for key in ["input", "files", "contract", "state", "digest", "owner"] {
            let mut other = next.clone();
            other[key] = json!("changed");
            assert_eq!(
                reverify(&fact, &other, &plan, &e).unwrap_err().code,
                "external_fact_stale",
                "{key}"
            );
        }
        assert!(reverify(&fact, &next, &plan, &json!({"kind":"file"})).is_err());
    }
    #[test]
    fn replay_requires_frozen_semantics_identity_and_observation() {
        let mut r = row();
        let scope = ExecutionScope::bind(&r).unwrap();
        let next = json!({"state":{"n":2},"effect":{"kind":"material"}});
        let receipt = json!({"text":"frozen answer"});
        reduce(
            &scope,
            &mut r,
            &next,
            Facts {
                receipt: receipt.clone(),
                file: None,
            },
            23,
            |_, _, _| unreachable!(),
        )
        .unwrap();
        for key in [
            "input",
            "files",
            "owner",
            "project_id",
            "release_id",
            "scope",
            "parent_request_id",
            "service",
            "version",
        ] {
            let mut changed = r.clone();
            changed[key] = json!("other");
            assert_eq!(
                restore(&changed).unwrap_err().code,
                "incompatible_checkpoint",
                "{key}"
            );
        }
        let mut waiting = r.clone();
        waiting["status"] = json!("waiting_interaction");
        repin(&mut waiting, "approved", "decision-1").unwrap();
        restore(&waiting).unwrap();
        waiting["release_id"] = json!("unapproved");
        assert!(repin(&mut waiting, "other", "decision-2").is_err());
        r["node"] = json!("new-node");
        r["epoch"] = json!(2);
        assert_eq!(
            replay(&r, &receipt, &Value::Null, &r["files"])
                .unwrap()
                .action,
            Action::Continue
        );
        assert_eq!(
            replay(&r, &Value::Null, &Value::Null, &r["files"])
                .unwrap_err()
                .code,
            "missing_fact"
        );
        for key in [
            "step",
            "version",
            "interpreter",
            "contract",
            "state_digest",
            "package",
            "dependencies",
            "operation",
            "verdict",
            "facts",
            "seal",
        ] {
            let mut bad = r.clone();
            bad["continuation"][key] = json!("migrated");
            assert_eq!(
                restore(&bad).unwrap_err().code,
                "incompatible_checkpoint",
                "{key}"
            );
        }
        for key in [
            "receipt",
            "digest",
            "state",
            "contract",
            "dependencies_digest",
        ] {
            let mut bad = r.clone();
            bad[key] = Value::String("corrupt".into());
            assert!(restore(&bad).is_err(), "{key}");
        }
        for x in [
            json!({"a":[{"token":"secret"}]}),
            json!("/tmp/path"),
            json!({"pid":1}),
        ] {
            assert!(!safe_fact(&x))
        }
    }
    #[test]
    fn every_class_has_one_verdict() {
        use Action::*;
        let blocked = Some(Status::Blocked);
        let failed = Some(Status::Failed);
        for (code, action, event, status) in [
            ("commit_unknown", Defer, "storage.retry", None),
            ("writer_unavailable", Defer, "storage.retry", None),
            ("transaction_rolled_back", Defer, "storage.retry", None),
            ("ocr_busy", Defer, "effect.deferred", None),
            ("docker_daemon_unavailable", Defer, "effect.deferred", None),
            ("domain_worker_timeout", Defer, "effect.deferred", None),
            ("domain_worker_failed", Defer, "effect.deferred", None),
            ("receipt_unknown", Stop, "request.blocked", blocked),
            ("missing_package", Stop, "request.blocked", blocked),
            ("a_code_nobody_listed", Stop, "request.blocked", blocked),
            ("delivery_rejected", Close, "delivery.rejected", failed),
            ("domain_service_rejected", Close, "request.failed", failed),
        ] {
            let mut r = row();
            let v = record_failure(&mut r, &failure::coded(code), 1, false);
            assert_eq!(
                (v.action, v.event.as_str(), v.status),
                (action, event, status),
                "{code}"
            );
            assert_eq!(v.wake_at.is_some(), action == Defer, "{code}");
            let now = status.map_or(json!("running"), |status| json!(status));
            assert_eq!(r["status"], now, "{code}");
            assert_eq!(r["decision"]["verdict"], json!(v), "{code}");
        }
    }
    #[test]
    fn a_verdict_of_an_older_checkpoint_is_still_read() {
        let old = json!({"action":"wait","event":"request.waiting","reason":"",
            "required":["wake_fact"],"wake_at":7,"retry_delta":0});
        let read: Verdict = serde_json::from_value(old).unwrap();
        assert_eq!(read, onward(&json!({"status":"queued","wake_at":7})));
        let old = json!({"action":"reconcile","event":"request.blocked","reason":"receipt_unknown",
            "required":["authoritative_receipt"],"wake_at":null,"retry_delta":0});
        let read: Verdict = serde_json::from_value(old).unwrap();
        assert_eq!((read.action, read.status), (Action::Stop, None));
    }
    #[test]
    fn waiting_for_capacity_or_a_dependency_never_runs_out() {
        for (code, cap) in [
            ("ocr_busy", 15_000),
            ("docker_daemon_unavailable", 60_000),
            ("domain_worker_timeout", 300_000),
        ] {
            let mut r = row();
            let mut last = 0;
            for attempt in 1..=100 {
                let v = record_failure(&mut r, &failure::coded(code), 0, false);
                assert_eq!(v.action, Action::Defer, "{code} {attempt}");
                assert!(v.wake_at.unwrap() >= last && v.wake_at.unwrap() <= cap);
                last = v.wake_at.unwrap();
                assert_eq!(r["last_step_error"]["code"], code);
                assert!(r["error"].is_null());
            }
            assert_eq!(last, cap, "{code}");
            assert!(failure::resolved(&mut r));
            assert!(r.get("deferrals").is_none() && r.get("last_step_error").is_none());
            assert!(!failure::resolved(&mut r));
        }
    }
    #[test]
    fn only_a_completed_child_is_adopted_and_a_refused_one_says_why() {
        let code = |child: Value| adoptable(&child, &child).unwrap_err().code;
        let done = json!({"status":"completed"});
        adoptable(&done, &done).unwrap();
        let error = json!({"code":"domain_handler_rejected","message":"m","handler_code":"h"});
        let failed = json!({"status":"failed","error":error});
        let told = failure::describe(&adoptable(&failed, &failed).unwrap_err(), &json!(1), false);
        assert_eq!(
            (&told["message"], &told["handler_code"]),
            (&json!("m"), &json!("h"))
        );
        for child in [
            json!({"status":"completed","withdrawn":true}),
            json!({"status":"failed","withdrawn":true,"error":error}),
            json!({"status":"cancelled","error":error}),
            json!({"status":"running"}),
            json!({"status":"failed","error":{"code":"receipt_unknown"}}),
        ] {
            assert_eq!(code(child), "adoption_denied");
        }
    }
    #[test]
    fn a_failure_settles_what_the_request_owns() {
        use Action::*;
        let refused = failure::coded("domain_service_rejected");
        for (r, action) in [
            (json!({"undo":{}}), Compensate),
            (json!({"has_transactions":true}), Compensate),
            (json!({"calls":[{}],"step_errors":4}), Defer),
            (json!({"calls":[{}],"step_errors":5}), Compensate),
            (json!({"calls":[]}), Close),
            (
                json!({"calls":[{"status":"completed"},{"status":"running"}]}),
                Defer,
            ),
            (
                json!({"calls":[{"status":"completed"},{"status":"failed"}]}),
                Close,
            ),
        ] {
            assert_eq!(decide(&r, &refused, 1).action, action, "{r}");
        }
        // The platform's own error never stops work that is still running elsewhere.
        for code in ["blocked", "a_code_nobody_listed"] {
            for r in [
                json!({"ticket":{},"step_errors":900}),
                json!({"calls":[{"status":"completed"}]}),
            ] {
                assert_eq!(decide(&r, &failure::coded(code), 1).action, Defer);
            }
        }
        assert_eq!(onward(&json!({"status":"waiting_agent"})).action, Wait);
        assert_eq!(onward(&json!({"status":"completed"})).action, Close);
        assert_eq!(onward(&row()).action, Continue);
    }
}
