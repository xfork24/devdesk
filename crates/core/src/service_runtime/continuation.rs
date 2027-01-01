//! One invocation at the boundary between an untrusted handler and a host.
//! The host owns durable storage and validates its lease while holding its
//! commit lock. This reducer never receives either host's workspace or tokens.
use super::*;

#[derive(Debug)]
pub struct ExecutionScope {
    pub request_id: String,
    pub project_id: String,
    pin: String,
}

fn pinned(r: &Value) -> String {
    hash(&(
        &r["id"],
        &r["project_id"],
        &r["service"],
        &r["version"],
        &r["owner"],
        &r["organization"],
        &r["scope"],
        &r["root_request_id"],
        &r["parent_request_id"],
        &r["digest"],
        &r["release_id"],
        &r["epoch"],
        &r["contract"],
        (&r["step"], &r["input"], &r["interaction_mode"], &r["node"]),
    ))
}

impl ExecutionScope {
    pub fn bind(r: &Value) -> Result<Self> {
        // Legacy suspended rows may predate step ordinals. They may renew a
        // question or finish cancellation. Executing an effect always calls
        // prepare(), which still requires a valid ordinal.
        let request_id = r["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(invalid)?
            .to_owned();
        let project_id = r["project_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?
            .to_owned();
        Ok(Self {
            request_id,
            project_id,
            pin: pinned(r),
        })
    }

    /// Compare the immutable binding again after any out-of-lock work.
    pub fn check(&self, r: &Value) -> Result<()> {
        if self.request_id != r["id"] || self.project_id != r["project_id"] || self.pin != pinned(r)
        {
            return Err(err("stale_lease", "服务调用的执行范围已失效"));
        }
        Ok(())
    }
}

/// Resources produced outside the ledger (or an empty set for an in-ledger
/// action). No output reference from a handler is accepted as a receipt.
#[derive(Default)]
pub struct Facts {
    pub receipt: Value,
    pub file: Option<Value>,
}
impl Facts {
    /// The receipt of a cluster, with the file it names.
    pub fn of(receipt: Value) -> Self {
        let file = receipt.get("output").map(
            |output| json!({"file_id":output["file_id"],"kind":"intermediate","reference":output}),
        );
        Self { receipt, file }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Progress,
    File,
    Wake(u64),
    Suspended(&'static str, Option<u64>),
}

/// Leaves the request of a cluster in the state that a step leads to, and names the event. What a
/// port answered says both itself.
pub fn stands(r: &mut Value, next: &Next) -> &'static str {
    let (event, status) = match next {
        Next::Progress => ("request.progress", "running"),
        Next::File => ("file.available", "running"),
        Next::Wake(_) => ("request.progress", "queued"),
        Next::Suspended(event, _) => return event,
    };
    r["status"] = json!(status);
    event
}

/// The port is called synchronously under the host's commit lock. Any writes it
/// performs must join the same transaction. Slow external work precedes reduce.
/// On error the caller must roll back the surrounding transaction as well.
pub fn reduce(
    scope: &ExecutionScope,
    r: &mut Value,
    next: &Value,
    facts: Facts,
    clock: u64,
    mut port: impl FnMut(&mut Value, ServiceOperation, &Value) -> Result<Next>,
) -> Result<Next> {
    scope.check(r)?;
    require(r["status"] == "running", "服务调用已停止")?;
    let effect = &next["effect"];
    let plan = prepare(r, effect)?;
    awaiting::check(&next["progress"])?;
    let mut candidate = r.clone();
    let row = &mut candidate;
    settle(row, next);
    if next["progress"].is_object() {
        row["progress"] = next["progress"].clone();
    }
    use ServiceOperation as Op;
    let result = match plan.operation {
        Op::Material | Op::File => {
            require(facts.receipt.is_object(), "缺少可信操作回执")?;
            let delivered = if let Some(file) = facts.file {
                attach(
                    row,
                    ServiceFileReceipt {
                        identity: plan.identity.clone(),
                        reference: file,
                    },
                )?;
                Next::File
            } else {
                require(plan.operation != Op::File, "缺少封存文件引用")?;
                Next::Progress
            };
            row["receipt"] = facts.receipt;
            delivered
        }
        Op::Continue => {
            row["receipt"] = Value::Null;
            Next::Progress
        }
        Op::Wait => Next::Wake(schedule(row, &plan, clock)?),
        Op::Fail => {
            return Err(err(
                "domain_service_rejected",
                effect["message"].as_str().unwrap_or("领域服务拒绝请求"),
            ));
        }
        Op::Interaction => {
            let prompt = question(&row["contract"], &row["interaction_mode"], effect)?;
            port(row, plan.operation, &prompt)?
        }
        op => port(row, op, effect)?,
    };
    #[cfg(feature = "planted-rules")]
    planted::write_again(r, row, effect);
    scope.check(row)?;
    require(identity(row)? == plan.identity, "服务步骤已变化")?;
    row["step"] = json!(plan.identity.ordinal + 1);
    row["continuation"] = decision::checkpoint(r, row, &plan, next, clock)?;
    *r = candidate;
    Ok(result)
}

pub fn clear_wait(r: &mut Value) -> Value {
    let pending = r["interaction"].take();
    for key in ["route", "watch", "wake_at", "person_wait"] {
        r[key] = Value::Null;
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(id: &str) -> Value {
        json!({"id":id,"project_id":"alpha","service":"s","digest":"package","step":0,
               "epoch":1,"status":"running","owner":"caller","files":[],"contract":{},"interaction_mode":"interactive"})
    }
    #[test]
    fn stale_binding_and_failed_port_neither_advance_nor_clear_intent() {
        let mut original = request("one");
        original["intent"] = json!({"key":"tool"});
        let scope = ExecutionScope::bind(&original).unwrap();
        let effect = json!({"effect":{"kind":"workflow"},"state":{"next":true}});
        for field in [
            "id",
            "digest",
            "project_id",
            "contract",
            "owner",
            "epoch",
            "parent_request_id",
            "input",
            "node",
            "interaction_mode",
            "step",
        ] {
            let mut row = original.clone();
            row[field] = json!("another");
            assert!(
                reduce(
                    &scope,
                    &mut row,
                    &effect,
                    Facts::default(),
                    1,
                    |_, _, _| panic!()
                )
                .is_err()
            );
        }
        let mut row = original.clone();
        assert!(
            reduce(&scope, &mut row, &effect, Facts::default(), 1, |r, _, _| {
                r["round"] = json!("foreign");
                Err(invalid())
            })
            .is_err()
        );
        assert_eq!(row, original);
        assert!(
            reduce(&scope, &mut row, &effect, Facts::default(), 1, |r, _, _| {
                r["owner"] = json!("other");
                Ok(Next::Progress)
            })
            .is_err()
        );
        assert_eq!(row, original);
    }
    #[test]
    fn a_question_without_a_place_to_answer_it_is_not_progress() {
        let original = request("one");
        let scope = ExecutionScope::bind(&original).unwrap();
        let step = |awaiting: Value| {
            let mut row = original.clone();
            let next = json!({"effect":{"kind":"workflow"},
                "progress":{"stage":"等待申请人答复","awaiting":awaiting}});
            let made = reduce(&scope, &mut row, &next, Facts::default(), 1, |_, _, _| {
                Ok(Next::Progress)
            });
            (made.is_ok(), row)
        };
        let unclear = json!({"from":"requester","question":"以哪张表为准？","answer_at":"team"});
        assert_eq!(step(unclear.clone()), (false, original.clone()));
        let mut clear = unclear;
        clear["where"] = json!("领域接入团队的主管页");
        let (accepted, row) = step(clear.clone());
        assert!(accepted);
        assert_eq!(row["progress"]["awaiting"], clear);
    }
    #[test]
    fn independent_timer_recovery_cancellation_and_session_scope() {
        let mut a = request("a");
        let scope = ExecutionScope::bind(&a).unwrap();
        let work = json!({"effect":{"kind":"workflow"}});
        reduce(&scope, &mut a, &work, Facts::default(), 1, |r, op, _| {
            assert_eq!(op, ServiceOperation::Workflow);
            r["round"] = json!({"session":"s","pending":["tool"]});
            Ok(Next::Progress)
        })
        .unwrap();
        assert!(
            reduce(
                &scope,
                &mut a,
                &work,
                Facts::default(),
                1,
                |_, _, _| panic!()
            )
            .is_err()
        );
        let scope = ExecutionScope::bind(&a).unwrap();
        let until = reduce(
            &scope,
            &mut a,
            &json!({"effect":{"kind":"wait","seconds":2}}),
            Facts::default(),
            1,
            |_, _, _| panic!(),
        )
        .unwrap();
        assert_eq!(until, Next::Wake(2001));
        let frozen = serde_json::to_vec(&a).unwrap();
        let mut b = request("b");
        transition::cancel(&mut b, "operator").unwrap();
        assert_eq!(frozen, serde_json::to_vec(&a).unwrap());
        let mut resumed: Value = serde_json::from_slice(&frozen).unwrap();
        let fresh = ExecutionScope::bind(&resumed).unwrap();
        assert_eq!(resumed["round"]["session"], "s");
        transition::cancel(&mut resumed, "operator").unwrap();
        assert!(resumed["wake_at"].is_null());
        assert!(
            reduce(
                &fresh,
                &mut resumed,
                &work,
                Facts::default(),
                2,
                |_, _, _| panic!()
            )
            .is_err()
        );
        assert_eq!(resumed["round"]["pending"], json!(["tool"]));
    }
}
