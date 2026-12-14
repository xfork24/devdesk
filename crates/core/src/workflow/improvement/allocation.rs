//! One request owns every reservation. The request revision arbitrates simultaneous
//! admissions. Recovery reuses the original root and Turn, never a fresh allowance.
use super::*;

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

impl Engine {
    /// Allow the original author to resubmit a malformed JSON envelope once.
    /// This never selects between duplicate fields, repeats a measured case,
    /// or asks an independent reviewer to reconsider a decision.
    pub(crate) fn can_resubmit_proposal(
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
        if step.sequence != 1
            || step.step != "propose"
            || !step.outputs.is_empty()
            || !workflow.starts_with("rsi-")
            || !workflow.ends_with(".propose:1")
            || root.instance.plan.document.steps.len() != 1
            || !root
                .instance
                .plan
                .permission_locks
                .get(&format!("{workflow}:propose"))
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
        Ok(request.r#type == REQUEST
            && request.scope == root.record.scope
            && data["status"] == "proposing"
            && data["proposal_execution_id"] == root.record.id
            && data["lifecycle"]["observed_execution_id"] == root.record.id
            && data["policy"]["proposal_workflow_ref"] == *workflow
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

    // Commit the exact Turn reservation together with its existing open intent.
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
            || data["lifecycle"]["observed_execution_id"] != root
            || data["policy_revision"] != policy.revision
            || data["policy"]["matching"]["expires_at"]
                .as_u64()
                .is_some_and(|v| now() >= v)
            || data["policy"]["budget"]["max_turns"]
                .as_u64()
                .is_some_and(|limit| used >= limit)
        {
            return Err(exhausted("改进委托失效或模型轮次已用尽"));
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
