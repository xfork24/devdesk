//! One request owns every reservation. The request revision arbitrates simultaneous
//! admissions. Recovery reuses the original root and Turn, never a fresh allowance.
use super::*;
use crate::workflow_resources::WorkflowResources;

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Budget {
    NonBillableTrial { max_runs: usize, max_turns: u64 },
    HardCost { currency: String, max_micros: u64 },
}

impl Budget {
    pub fn validate(&self) -> Result<()> {
        require(
            match self {
                Self::NonBillableTrial {
                    max_runs,
                    max_turns,
                } => (1..=1024).contains(max_runs) && (1..=4096).contains(max_turns),
                Self::HardCost {
                    currency,
                    max_micros,
                } => {
                    *max_micros > 0
                        && currency.len() == 3
                        && currency.bytes().all(|c| c.is_ascii_uppercase())
                }
            },
            "非计费试验须限制根流程和模型轮次，硬费用须指定币种和正数上限",
        )
    }
}

fn exhausted(message: &str) -> Error {
    err("improvement_budget_exhausted", message)
}

pub(super) fn reserve(data: &mut Value, root: &str, slot: ImprovementRun) -> Result<()> {
    let budget: Option<Budget> = serde_json::from_value(data["policy"]["budget"].clone())
        .map_err(|e| err("storage", e.to_string()))?;
    let used = data["allocations"].as_array().map_or(0, Vec::len);
    match budget {
        // A rate card prices observations. No current Harness grants a verifiable
        // upper bound on the number and size of its provider calls.
        Some(Budget::HardCost { .. }) => {
            return Err(exhausted("执行器不能保证本次委托的费用上界，未发起新消费"));
        }
        Some(Budget::NonBillableTrial {
            max_runs,
            max_turns,
        }) if used >= max_runs || data["reserved_turns"].as_u64().unwrap_or(0) >= max_turns => {
            return Err(exhausted("非计费试验次数已用尽，不能继续委托"));
        }
        _ => {}
    }
    if data["allocations"].is_null() {
        data["allocations"] = json!([]);
    }
    let entry = json!({"root_instance_id":root,"phase":slot.field(),"attempt":data["attempt"],
        "reserved_at":now(),"state":"reserved","turns":[]});
    let entries = data["allocations"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "额度记录无效"))?;
    require(
        entries.last().is_none_or(|r| r["state"] == "settled")
            && entries.iter().all(|r| r["root_instance_id"] != root),
        "上次执行尚未核销或重复预留",
    )?;
    entries.push(entry);
    Ok(())
}

fn planning(data: &Value, root: &str) -> bool {
    data["status"] == "delivering"
        && data["delivery_execution_id"].is_null()
        && data["delivery_planning"]["instance_id"] == root
}

/// The run develops what was already proposed. Nothing compares it with another run.
fn delivers(data: &Value, root: &str) -> bool {
    data["delivery_execution_id"] == root || planning(data, root)
}

pub(super) fn admit(data: &mut Value, root: &str, slot: ImprovementRun) -> Result<()> {
    if slot == ImprovementRun::Delivery && planning(data, root) {
        let entry = data["allocations"]
            .as_array()
            .and_then(|v| v.last())
            .ok_or_else(|| err("storage", "缺少交付规划预留"))?;
        if entry["phase"] == slot.field() {
            return require(
                entry["state"] == "reserved"
                    && entry["root_instance_id"] == root
                    && entry["attempt"] == data["attempt"],
                "交付规划与预留不符",
            );
        }
        // An older Host might have written the plan before reserving the root.
    }
    reserve(data, root, slot)
}

/// Only the missing request link is repairable. Freeze the complete submitted
/// decision, including a rejection, without inserting an ID on the Agent's behalf.
fn unlinked_review(result: &Value, feedback: &Value) -> Option<String> {
    let receipt = &result["outputs"]["receipt"];
    let fields = receipt.as_object()?;
    (result["status"] == "completed"
        && result["summary"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && result["outputs"].as_object()?.len() == 1
        && fields.len() == 4 + usize::from(fields.contains_key("portable"))
        && !fields.contains_key("request_id")
        && fields.get("portable").is_none_or(Value::is_boolean)
        && receipt["approve"].is_boolean()
        && receipt["reason"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 4000)
        && ["candidate_digest", "evidence_digest"]
            .iter()
            .all(|key| feedback[*key].is_string() && receipt[*key] == feedback[*key]))
    .then(|| configuration_hash(receipt))
}

fn check_linked_review(result: &Value, key: &str, expected: &Value) -> Result<()> {
    let mut receipt = result["outputs"]["receipt"].clone();
    let id = receipt.as_object_mut().and_then(|r| r.remove("request_id"));
    require(
        result["status"] == "completed"
            && id.as_ref().and_then(Value::as_str) == Some(key)
            && expected == &configuration_hash(&receipt),
        "评审补交只能补齐原请求标识，不可更改决定、依据或证据摘要",
    )
}

impl Engine {
    /// Asking a person for more facts would invalidate a paired measurement.
    /// Diagnosis, delivery and real use retain their normal human decisions.
    pub(crate) fn check_improvement_input(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        result: &Value,
    ) -> Result<()> {
        let Some(key) = root
            .record
            .refs
            .get("improvement_evaluation")
            .and_then(Value::as_str)
            .filter(|_| result["status"] == "needs_input")
        else {
            return Ok(());
        };
        let row = one(self.store.as_ref(), "governance", key)?;
        let request = restored(self, &row)?;
        commit.witness([version(&row)])?;
        if request.data["policy"]["evaluation"].is_object()
            && [
                ImprovementRun::Baseline,
                ImprovementRun::Verification,
                ImprovementRun::Recheck,
            ]
            .iter()
            .any(|phase| request.data[phase.field()] == root.record.id)
        {
            return Err(err(
                "improvement_input_requested",
                "配对评价仅允许冻结输入，Agent 要求补充信息，本次测量中止",
            ));
        }
        Ok(())
    }

    /// Only the original read-only one-step author or reviewer may resubmit.
    /// Never repeat a measured case or request another independent judgment.
    pub(crate) fn can_resubmit_improvement(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        step: &StepExecution,
    ) -> Result<bool> {
        let Some(key) = root
            .record
            .refs
            .get("improvement_evaluation")
            .and_then(Value::as_str)
        else {
            return Ok(false);
        };
        let workflow = &root.instance.workflow_ref;
        let review = step.step == "review";
        if step.sequence != 1
            || !(review || step.step == "propose")
            || !step.outputs.is_empty()
            || !workflow.starts_with("rsi-")
            || !workflow.ends_with(&format!(".{}:1", step.step))
            || root.instance.plan.document.steps.len() != 1
            || !root
                .instance
                .plan
                .permission_locks
                .get(&format!("{workflow}:{}", step.step))
                .is_some_and(|lock| require_read_only_review(lock).is_ok())
        {
            return Ok(false);
        }
        let row = one(self.store.as_ref(), "governance", key)?;
        let request = restored(self, &row)?;
        let data = &request.data;
        let policy = one(
            self.store.as_ref(),
            "governance",
            &text(data, "policy_ref")?,
        )?;
        commit.witness([version(&row), version(&policy)])?;
        let current = if review {
            data["status"] == "verifying"
                && data["review_execution_id"] == root.record.id
                && data["policy"]["evaluation"]["review_workflow_ref"] == *workflow
                && step
                    .agent_revision_id
                    .as_deref()
                    .is_some_and(|id| data["policy"]["evaluation"]["reviewer_ref"] == id)
                && step
                    .inputs
                    .get("feedback")
                    .is_some_and(|f| f["request_id"] == key)
        } else {
            data["status"] == "proposing"
                && data["proposal_execution_id"] == root.record.id
                && data["policy"]["proposal_workflow_ref"] == *workflow
        };
        Ok(current
            && request.r#type == REQUEST
            && request.scope == root.record.scope
            && data["lifecycle"]["observed_execution_id"] == root.record.id
            && data["policy_revision"] == policy.revision
            && data["policy"]["matching"]["expires_at"]
                .as_u64()
                .is_none_or(|until| now() < until)
            && data["policy"]["budget"]["max_turns"]
                .as_u64()
                .is_none_or(|limit| {
                    data["reserved_turns"]
                        .as_u64()
                        .is_some_and(|used| used < limit)
                }))
    }

    pub(crate) fn repair_unlinked_review(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        step: &mut StepExecution,
        result: &Value,
    ) -> Result<bool> {
        let Some(key) = root
            .record
            .refs
            .get("improvement_evaluation")
            .and_then(Value::as_str)
            .filter(|_| step.step == "review")
        else {
            return Ok(false);
        };
        if let Some(digest) = step.runtime_context.get("unlinked_review_digest") {
            check_linked_review(result, key, digest)?;
            return Ok(false);
        }
        let Some(digest) = step
            .inputs
            .get("feedback")
            .and_then(|f| unlinked_review(result, f))
        else {
            return Ok(false);
        };
        if !self.can_resubmit_improvement(commit, root, step)? {
            return Ok(false);
        }
        // Render the retry against the same context that the intent will replay.
        let mut linked = step.clone();
        linked.runtime_context["unlinked_review_digest"] = json!(digest);
        if self.schedule_workflow_self_repair(
                commit, resources, &mut linked,
                "独立评审回执缺少 request_id，未接纳原交付。",
                &format!("请在原 outputs.receipt 中仅补齐 request_id，值为 {key}。其他字段原样保留，不重新评审，重交完整 JSON。"),
            )?.is_none()
        {
            *step = linked;
            return Ok(true);
        }
        Ok(false)
    }

    // Commit the exact Turn reservation together with its existing open intent.
    /// Proposals and paired trials run without what the Agents learned, or the comparison would
    /// measure that too. Delivering an improvement is ordinary development.
    pub(crate) fn uses_experience(&self, improvement: Option<&(Id, Id)>) -> Result<bool> {
        let Some((root, request)) = improvement else {
            return Ok(true);
        };
        let row = one(self.store.as_ref(), "governance", request)?;
        Ok(delivers(&restored(self, &row)?.data, root))
    }

    pub(crate) fn reserve_improvement_turn(
        &self,
        request: &str,
        root: &str,
        turn: &ConversationTurn,
        guards: &mut Vec<ResourceVersion>,
    ) -> Result<ResourceChange> {
        let row = one(self.store.as_ref(), "governance", request)?;
        let mut record = restored(self, &row)?;
        let mut data = record.data.clone();
        let policy = one(
            self.store.as_ref(),
            "governance",
            &text(&data, "policy_ref")?,
        )?;
        let used = data["reserved_turns"].as_u64().unwrap_or(0);
        if record.scope != Scope::project(&turn.project_id)
            || record.r#type != REQUEST
            || (data["lifecycle"]["observed_execution_id"] != root && !planning(&data, root))
            || data["policy_revision"] != effective_policy_revision(&data, &policy)
            || data["policy"]["matching"]["expires_at"]
                .as_u64()
                .is_some_and(|v| now() >= v)
            || data["policy"]["budget"]["max_turns"]
                .as_u64()
                .is_some_and(|limit| used >= limit)
        {
            return Err(exhausted("改进委托失效或模型轮次已用尽"));
        }
        if planning(&data, root) {
            admit(&mut data, root, ImprovementRun::Delivery)?;
        }
        let last = data["allocations"]
            .as_array_mut()
            .and_then(|r| r.last_mut())
            .filter(|a| a["state"] == "reserved" && a["root_instance_id"] == root)
            .ok_or_else(|| err("storage", "改进流程没有对应预留"))?;
        last["turns"]
            .as_array_mut()
            .ok_or_else(|| err("storage", "模型轮次预留无效"))?
            .push(json!(turn.id));
        data["reserved_turns"] = json!(used + 1);
        update_record(&mut record, data);
        guards.extend([version(&row), version(&policy)]);
        Ok(ResourceChange {
            resource: row.resource,
            value: self.store.encode_runtime_record(&record)?,
        })
    }

    pub(super) fn settle_improvement_run(
        &self,
        data: &mut Value,
        observed: Option<&str>,
    ) -> Result<()> {
        let unadmitted = data["delivery_planning"]["instance_id"]
            .as_str()
            .filter(|root| planning(data, root))
            .map(str::to_owned);
        let Some(entry) = data["allocations"]
            .as_array_mut()
            .and_then(|r| r.last_mut())
        else {
            return Ok(());
        };
        if entry["state"] != "reserved" {
            return Ok(());
        }
        let root = text(entry, "root_instance_id")?;
        if observed.is_none() && unadmitted.as_deref() == Some(&root) {
            // Stopped before admission. There is no workflow header to settle.
            entry["state"] = json!("needs_reconciliation");
            return Ok(());
        }
        require(observed == Some(root.as_str()), "结算对象与预留根流程不符")?;
        let run = WorkflowHeaderFacts::read(self, &root)?;
        if !matches!(
            run.instance.status,
            StepExecutionStatus::Completed
                | StepExecutionStatus::Failed
                | StepExecutionStatus::Cancelled
        ) {
            // Revocations can precede a terminal receipt. Never recycle that allowance.
            entry["state"] = json!("needs_reconciliation");
            return Ok(());
        }
        let mut params = json!({"view":"usage","project_id":run.instance.project_id,"root_instance_id":root,"limit":100});
        let mut timings = vec![];
        let mut bounds = Vec::new();
        loop {
            let usage = self.store.conversation_query("query.sessions", &params)?;
            entry["usage"] = usage["scope_totals"].clone();
            entry["cost_micros_by_currency"] = usage["cost_micros_by_currency"].clone();
            for turn in usage["turns"]
                .as_array()
                .ok_or_else(|| err("storage", "缺少模型用量明细"))?
            {
                if let Some((start, end)) = turn["started"]
                    .as_u64()
                    .zip(turn["finished"].as_u64())
                    .filter(|(a, b)| a <= b)
                {
                    bounds.extend([(start, 1_i64), (end.max(start.saturating_add(1)), -1)]);
                }
                timings.push(json!({"turn_id":turn["turn_id"],"role_ref":turn["role_ref"],"status":turn["status"],
                    "started_at":turn["started"],"finished_at":turn["finished"],
                    "pricing_revision":turn["pricing"]["revision"],"model_revision_id":turn["model_revision_id"],
                    "timing":turn["timing"]}));
            }
            if usage["next_cursor"].is_null() {
                break;
            }
            params["cursor"] = usage["next_cursor"].clone();
        }
        let complete = entry["turns"].as_array().is_some_and(|reserved| {
            reserved.len() == timings.len()
                && reserved
                    .iter()
                    .all(|id| timings.iter().any(|t| t["turn_id"] == *id))
        });
        // Half-open Host millisecond intervals, not provider-side concurrency.
        if bounds.len() == timings.len() * 2 {
            bounds.sort_unstable();
            let mut active = 0;
            entry["peak_turns"] = json!(
                bounds
                    .iter()
                    .map(|(_, change)| {
                        active += change;
                        active
                    })
                    .max()
                    .unwrap_or(0)
            );
        }
        entry["observations"] = json!(timings);
        entry["workflow_tool_calls"] = json!(
            run.instance
                .steps
                .iter()
                .filter(|s| s.tool_call_id.is_some())
                .count()
        );
        entry["step_retries"] = json!(
            run.instance
                .steps
                .iter()
                .filter(|s| s.retry_of.is_some())
                .count()
        );
        entry["settled_at"] = json!(now());
        entry["outcome"] = json!(run.instance.status);
        entry["state"] = json!(if complete {
            "settled"
        } else {
            "needs_reconciliation"
        });
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn t08_retry_and_interruption_never_regrant_a_cancelled_or_unknown_attempt() {
    let mut data = json!({"attempt":1,"policy":{"budget":{"kind":"non_billable_trial","max_runs":2,"max_turns":3}}});
    reserve(&mut data, "one", ImprovementRun::Proposal).unwrap();
    data["allocations"][0]["state"] = json!("needs_reconciliation");
    data["attempt"] = json!(2);
    let mut reopened: Value = serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(reserve(&mut reopened, "two", ImprovementRun::Proposal).is_err());
    assert_eq!(reopened, data);
    reopened["allocations"][0]["outcome"] = json!("cancelled");
    reopened["allocations"][0]["state"] = json!("settled");
    assert!(reserve(&mut reopened, "one", ImprovementRun::Proposal).is_err());
    reserve(&mut reopened, "two", ImprovementRun::Proposal).unwrap();
    reopened["allocations"][1]["state"] = json!("settled");
    assert_eq!(
        reserve(&mut reopened, "three", ImprovementRun::Feedback)
            .unwrap_err()
            .code,
        "improvement_budget_exhausted"
    );
    assert_eq!(reopened["allocations"].as_array().unwrap().len(), 2);
}

#[cfg(test)]
#[test]
fn unlinked_review_resubmission_accepts_only_the_missing_identity() {
    let source = json!({"request_id":"review-id","candidate_digest":"C","evidence_digest":"E"});
    for approve in [false, true] {
        let original = json!({"status":"completed","summary":"checked","outputs":{"receipt":{
            "candidate_digest":"C","evidence_digest":"E","approve":approve,"portable":false,"reason":"reviewed"}}});
        let digest = json!(unlinked_review(&original, &source).unwrap());
        assert!(check_linked_review(&original, "review-id", &digest).is_err());
        let mut fixed = original.clone();
        fixed["outputs"]["receipt"]["request_id"] = json!("review-id");
        assert!(unlinked_review(&fixed, &source).is_none());
        check_linked_review(&fixed, "review-id", &digest).unwrap();
        for (field, value) in [
            ("approve", json!(!approve)),
            ("reason", json!("changed")),
            ("portable", json!(true)),
            ("candidate_digest", json!("other")),
            ("evidence_digest", json!("other")),
            ("request_id", json!("other")),
        ] {
            let mut changed = fixed.clone();
            changed["outputs"]["receipt"][field] = value;
            assert!(check_linked_review(&changed, "review-id", &digest).is_err());
        }
        for (field, value) in [
            ("request_id", Value::Null),
            ("approve", Value::Null),
            ("reason", json!(" ")),
            ("portable", json!("true")),
            ("other", json!(true)),
            ("candidate_digest", json!("wrong")),
            ("evidence_digest", json!("wrong")),
        ] {
            let mut malformed = original.clone();
            malformed["outputs"]["receipt"][field] = value;
            assert!(unlinked_review(&malformed, &source).is_none());
        }
    }
}

#[cfg(test)]
#[test]
fn dynamic_delivery_reuses_only_the_exact_planning_reservation() {
    let mut d = json!({"attempt":1,"status":"delivering","policy":{"budget":{
        "kind":"non_billable_trial","max_runs":1,"max_turns":2}},
        "delivery_planning":{"instance_id":"planned"}});
    reserve(&mut d, "planned", ImprovementRun::Delivery).unwrap();
    d["allocations"][0]["turns"] = json!(["planner"]);
    d["reserved_turns"] = json!(1);
    // Only the delivery itself works with what the Agents learned.
    assert!(delivers(&d, "planned") && !delivers(&d, "proposal"));
    let started = json!({"status":"delivering","delivery_execution_id":"root","proposal_execution_id":"proposal"});
    assert!(delivers(&started, "root") && !delivers(&started, "proposal"));
    let mut after: Value = serde_json::from_str(&d.to_string()).unwrap();
    admit(&mut after, "planned", ImprovementRun::Delivery).unwrap();
    assert_eq!(after, d);
    assert!(admit(&mut after, "other", ImprovementRun::Delivery).is_err());
    assert!(admit(&mut after, "planned", ImprovementRun::Feedback).is_err());
    after["allocations"][0]["state"] = json!("needs_reconciliation");
    assert!(admit(&mut after, "planned", ImprovementRun::Delivery).is_err());
    after["allocations"][0]["state"] = json!("reserved");
    after["attempt"] = json!(2);
    assert!(admit(&mut after, "planned", ImprovementRun::Delivery).is_err());
}
