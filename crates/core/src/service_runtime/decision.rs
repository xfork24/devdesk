//! Portable, replayable decisions. Epoch, node and lease are checked at the
//! commit boundary, never used as a business identity during recovery.
use super::*;
use serde::{Deserialize, Serialize};

pub const FORMAT: u64 = 1;
pub const SEMANTICS: &str = "devdesk.service/1";
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Continue,
    Wait,
    Defer,
    Reconcile,
    Stop,
    Compensate,
    Close,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Verdict {
    pub action: Action,
    pub event: String,
    pub reason: String,
    pub required: Vec<String>,
    pub wake_at: Option<u64>,
    pub retry_delta: u64,
}
pub fn decide(r: &Value, code: &str, now: u64, limit: u64) -> Verdict {
    use Action::*;
    let prior = r["deferrals"].as_u64().unwrap_or(0);
    let verdict = |action, event: &str, required: &[&str], wake_at, retry_delta| Verdict {
        action,
        event: event.into(),
        reason: code.into(),
        required: required.iter().map(|s| s.to_string()).collect(),
        wake_at,
        retry_delta,
    };
    match code {
        "runtime_storage" | "storage" | "storage_busy" | "stale" | "stale_lease" => verdict(
            Defer,
            "storage.retry",
            &["authoritative_revision"],
            Some(now.saturating_add(1000)),
            0,
        ),
        "object_unavailable" | "ocr_busy" | "capability_busy" | "domain_busy" => {
            if prior >= limit {
                verdict(Stop, "request.blocked", &["retry_approval"], None, 0)
            } else {
                verdict(
                    Defer,
                    "effect.deferred",
                    &["capacity"],
                    Some(
                        now.saturating_add(
                            (750_u64 << (prior.saturating_add(1)).min(5)).min(15000),
                        ),
                    ),
                    1,
                )
            }
        }
        "receipt_unknown"
        | "ocr_needs_reconciliation"
        | "needs_reconciliation"
        | "external_fact_stale" => verdict(
            Reconcile,
            "request.blocked",
            &["authoritative_receipt"],
            None,
            0,
        ),
        "capability_denied"
        | "execution_denied"
        | "incompatible_checkpoint"
        | "service_revision_unavailable"
        | "missing_package" => verdict(
            Stop,
            "request.blocked",
            &["compatible_authorized_executor"],
            None,
            0,
        ),
        "delivery_rejected" => verdict(Stop, "delivery.rejected", &["qualified_delivery"], None, 0),
        "" if r["status"] == "completed" => verdict(Close, "request.completed", &[], None, 0),
        "" if r["wake_at"].is_u64()
            || r["status"]
                .as_str()
                .is_some_and(|v| v.starts_with("waiting_")) =>
        {
            verdict(
                Wait,
                "request.waiting",
                &["wake_fact"],
                r["wake_at"].as_u64(),
                0,
            )
        }
        "" => verdict(Continue, "request.progress", &[], None, 0),
        _ if r["local_group"].is_object()
            || r["undo"].is_object()
            || r["has_transactions"] == true =>
        {
            verdict(Compensate, "request.cancelling", &["settlement"], None, 0)
        }
        _ => verdict(Stop, "request.failed", &[], None, 0),
    }
}

pub fn record_failure(r: &mut Value, code: &str, now: u64, limit: u64) -> Verdict {
    let v = decide(r, code, now, limit);
    if v.retry_delta != 0 {
        r["deferrals"] = json!(
            r["deferrals"]
                .as_u64()
                .unwrap_or(0)
                .saturating_add(v.retry_delta)
        )
    }
    r["decision"] = json!({"verdict":v,"at":now,"revision":r["revision"],"step":r["step"],"intent_digest":hash(&r["intent"])});
    v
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
pub fn revalidate(
    original: &Value,
    live: &Value,
    plan: &ServiceStepPlan,
    e: &Value,
    at: u64,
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
        || live["deadline"].as_u64().is_some_and(|t| t <= at)
    {
        return Err(err("external_fact_stale", "返还事实已不属于当前执行权"));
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
    let verdict = decide(after, "", clock, u64::MAX);
    let mut cp = json!({"operation":stamp(before,plan,&next["effect"],clock),"version":FORMAT,"interpreter":SEMANTICS,
        "step":after["step"],"dependencies":after["dependencies_digest"],"package":after["digest"],
        "contract":hash(&after["contract"]),"state_digest":hash(&after["state"]),"receipt_digest":hash(&after["receipt"]),
        "frozen":frozen(after),
        "facts":hash(&(&after["receipt"],&after["interaction"],&after["round"]["id"],&after["files"])),
        "generated":{"question":after["interaction"]["interaction_id"],"round":after["round"]["id"]},
        "verdict":verdict,"kind":next["effect"]["kind"],"status":after["status"],"wake_at":after["wake_at"]});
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

/// No port is accepted here. Replay checks the recorded decision and facts
/// rather than invoking a handler, generator, model or tool.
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
    if verdict
        != decide(
            &projected,
            "",
            cp["operation"]["at"].as_u64().ok_or_else(invalid)?,
            u64::MAX,
        )
    {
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
pub fn adoptable(child: &Value, edge: &Value) -> Result<()> {
    require(
        child["status"] == "completed" && edge["withdrawn"] != true,
        "调用没有可采纳的结果",
    )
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
        revalidate(&r, &r, &plan, &e, 9).unwrap();
        assert!(revalidate(&r, &r, &plan, &e, 10).is_err());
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
                revalidate(&r, &live, &plan, &e, 9).unwrap_err().code,
                "external_fact_stale",
                "{key}"
            );
        }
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
    fn distinct_retries_and_settlement() {
        use Action::*;
        for (code, action, delta) in [
            ("storage", Defer, 0),
            ("domain_busy", Defer, 1),
            ("receipt_unknown", Reconcile, 0),
            ("delivery_rejected", Stop, 0),
            ("domain_service_rejected", Stop, 0),
            ("", Continue, 0),
        ] {
            let v = decide(&row(), code, 1, 2);
            assert_eq!((v.action, v.retry_delta), (action, delta));
        }
        assert_eq!(
            decide(&json!({"deferrals":2}), "ocr_busy", 1, 2).action,
            Stop
        );
        assert_eq!(
            decide(&json!({"undo":{}}), "domain_service_rejected", 1, 2).action,
            Compensate
        );
        assert_eq!(
            decide(&json!({"status":"waiting_agent"}), "", 1, 2).action,
            Wait
        );
        assert_eq!(
            decide(&json!({"status":"completed"}), "", 1, 2).action,
            Close
        );
    }
}
