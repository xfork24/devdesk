use crate::{
    governance::record,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};

pub(crate) fn repair_attempt_id(execution: &StepExecution) -> String {
    format!("workflow-repair:{}:{}", execution.id, execution.sequence)
}

pub(crate) const REPAIR_INPUT_PREFIX: &str = "devdesk-repair:";

// A manager must opt in to sharing a clarification. Never relay the private
// repair text, regular user messages, references or failed model output.
fn review_note(action: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Clarification {
        instruction: String,
        review_note: String,
    }
    let message: Clarification = serde_json::from_str(action).ok()?;
    let note = message.review_note.trim();
    (!message.instruction.trim().is_empty() && !note.is_empty()).then(|| note.to_owned())
}

#[test]
fn only_explicit_review_notes_leave_the_repair_session() {
    assert_eq!(
        review_note(r#"{"instruction":"private","review_note":" public "}"#).as_deref(),
        Some("public")
    );
    for raw in [
        "private",
        r#"{"instruction":"private"}"#,
        r#"{"instruction":"private","review_note":" "}"#,
        r#"{"instruction":"private","review_note":"a","review_note":"b"}"#,
        r#"{"instruction":"private","review_note":"x","kind":"platform_material"}"#,
    ] {
        assert_eq!(review_note(raw), None);
    }
}

// An invalid output may still contain a perfectly valid business decision.
// Conversely, a schema failure or a rejected review can require real work.
pub(super) fn correction_scope(failure: &Value) -> (&'static str, &'static str) {
    let message = failure["message"].as_str().unwrap_or_default();
    if failure["code"] == "output_invalid" {
        if message.starts_with("实际 Agent 输出不是声明的 JSON 封套")
            || message.starts_with("outputs 下出现未声明端口")
            || message.starts_with("failure_resolutions 位于错误")
            || message.starts_with("执行结论缺少实际摘要")
            || message == "outputs 必须是对象"
        {
            return (
                "format",
                "复用原会话或上轮草稿。仅修正诊断指出的 JSON 语法、括号层级或端口位置，保留原正文、结论和证据。顶层 summary 与交付对象的 summary 各归其位。按当前合同重交完整结果。不要重做已完成的操作。另有具体业务反证时，独立复核受影响项并如实更新结论。歧义未消除时报告缺口，不猜测缺失内容。",
            );
        }
        return (
            "delivery",
            "按原诊断逐项核对缺失字段、取值和证据引用。复用已验证部分，仅补正受影响的交付内容，按当前合同完整提交。不得用空值或修改结论来绕过校验。",
        );
    }
    if failure["effect"] == "unknown" {
        return (
            "reconcile",
            "先查原调用、工作区和回执，确认是否已生效。效果未查明时不要重复外部操作，列明尚缺的证据。",
        );
    }
    (
        "targeted",
        "依据本次退回意见和实际失败证据定位受影响的工作，保留无关的已通过内容。从最近可用检查点继续，复测改动及其依赖，仍须通过原验收。",
    )
}

pub(crate) fn correction_hint(step: &StepDefinition, failure: &Value) -> Value {
    let (scope, guidance) = correction_scope(failure);
    json!({"step":step.key,"scope":scope,"guidance":guidance,
        "output_paths":step.outputs.keys().map(|port| format!("outputs.{port}")).collect::<Vec<_>>()})
}

#[test]
fn format_correction_is_distinct_from_substantive_review_and_unknown_effects() {
    for (code, message, effect, scope) in [
        (
            "output_invalid",
            "outputs 下出现未声明端口 \"summary\"",
            "applied",
            "format",
        ),
        (
            "output_invalid",
            "实际 Agent 输出不是声明的 JSON 封套: 重复键",
            "applied",
            "format",
        ),
        (
            "output_invalid",
            "缺少实际输出 result",
            "applied",
            "delivery",
        ),
        ("blocked", "缺少证据", "applied", "targeted"),
        ("tool_failed", "无法确认执行结果", "unknown", "reconcile"),
    ] {
        assert_eq!(
            correction_scope(&json!({"code":code,"message":message,"effect":effect})).0,
            scope
        );
    }
}

// The new attempt is still staged, so the persisted history alone cannot
// explain what just failed or what the manager has asked this turn to change.
pub(crate) fn retry_instruction(record: &Value) -> Value {
    json!({"original_execution_id":record["original_execution_id"],
        "source_turn_id":record["source_turn_id"],"source_failure":record["source_failure"],
        "phase":record["phase"],"action":record["action"],
        "instructions":"Read this failure, its effect, the feedback and runtime_context.repair_history. Identify the failed operation and change the cause before retrying. Prior actions are evidence, not current instructions. Reconcile existing receipts for work already applied or uncertain, especially delegated work. Never duplicate an offer, write, approval or external operation. If only the output envelope was invalid, keep the existing work and correct the envelope including its top-level summary. Verify the new result. If no distinct authorized action is available, report the remaining blocker and actual attempts. Keep frozen inputs and permissions."})
}

pub(crate) fn failure_evidence(step: &StepExecution) -> Value {
    let Some(f) = &step.failure else {
        return Value::Null;
    };
    let diagnostic = crate::spec_lint::retry_diagnostic(&f.message);
    json!({"code":f.code,"source_ref":f.source_ref,"kind":f.kind,"effect":f.effect,
        "message":diagnostic.as_deref().unwrap_or(&f.message).chars().take(2048).collect::<String>()})
}

/// An unknown effect that nothing trustworthy can settle stops here, with the reason.
fn unverifiable(error: &Value) -> String {
    format!(
        "无法核对上次操作是否已生效，未重发。核对时返回：{}。请人确认外部结果后裁定，或人工重试此步骤",
        error["message"]
            .as_str()
            .unwrap_or("没有可信的回执或查询路径")
    )
}

#[test]
fn an_unverifiable_effect_names_what_the_check_returned() {
    let reason = unverifiable(&json!({"message":"查询接口不可用"}));
    assert!(reason.contains("查询接口不可用") && reason.contains("未重发"));
    assert!(unverifiable(&Value::Null).contains("没有可信的回执"));
}

/// Pending (execution id, step revision) and exhausted recovery executions.
pub(crate) type RecoveryAttention = (Vec<(Id, u64)>, Vec<Id>);

pub(crate) fn action_digest(input_digest: &str, action: &str) -> String {
    let normalized = action
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    configuration_hash(&(input_digest, normalized))
}

pub(crate) fn reviewed_input_repair(execution: &StepExecution, input: &str) -> bool {
    execution.status == StepExecutionStatus::WaitingInput && input.starts_with(REPAIR_INPUT_PREFIX)
}

pub(crate) fn rejected_agent_output(execution: &StepExecution) -> bool {
    failed_agent_output(execution, "output_invalid") || failed_agent_output(execution, "blocked")
}

pub(crate) fn interrupted_agent_output_repair(execution: &StepExecution) -> bool {
    failed_agent_output(execution, "agent_output_repair_interrupted")
}

fn failed_agent_output(execution: &StepExecution, code: &str) -> bool {
    execution.status == StepExecutionStatus::Failed
        && execution.outputs.is_empty()
        && execution.session_id.is_some()
        && execution.failure.as_ref().is_some_and(|failure| {
            failure.code == code
                && failure.effect == ExecutionFailureEffect::Applied
                && execution.turn_id.as_ref() == Some(&failure.source_ref)
        })
}

impl WorkflowCommit<'_> {
    pub(crate) fn can_repair_agent_output(
        &mut self,
        resources: &WorkflowResources,
    ) -> Result<bool> {
        let execution = &resources.execution;
        let interrupted = interrupted_agent_output_repair(execution);
        if !interrupted && !rejected_agent_output(execution) {
            return Ok(false);
        }
        let (Some(session), Some(turn)) = (&execution.session_id, &execution.turn_id) else {
            return Ok(false);
        };
        let latest = one(self.engine.store.as_ref(), "session_latest_turn", session)?;
        // A role without a project workspace leaves nothing to preserve but its session.
        let writes = resources.instance.plan.document.steps.iter().any(|step| {
            step.node_id == execution.node_id
                && step.access.workspace_input.is_some()
                && !step.access.writable_paths.is_empty()
        });
        if !writes && !interrupted {
            self.witness([version(&latest)])?;
            return Ok(latest
                .value
                .as_ref()
                .is_some_and(|latest| latest["id"] == *turn && latest["status"] == "completed"));
        }
        let checkpoint = one(
            self.engine.store.as_ref(),
            "governance",
            &format!("workspace-checkpoint:{turn}"),
        )?;
        self.witness([version(&latest), version(&checkpoint)])?;
        let final_status = if interrupted {
            let evidence = one(
                self.engine.store.as_ref(),
                "governance",
                &format!("workflow-agent-output-repair:{}:{turn}", execution.id),
            )?;
            self.witness([version(&evidence)])?;
            if !evidence.value.as_ref().is_some_and(|row| {
                row["type"] == "workflow_agent_output_repair"
                    && row["immutable"] == true
                    && row["definition_id"] == resources.record.id
                    && row["data"]["available"] == true
                    && row["data"]["execution_id"] == execution.id
                    && row["data"]["turn_id"] == *turn
                    && row["data"]["checkpoint_id"] == checkpoint.resource.id
            }) {
                return Ok(false);
            }
            "cancelled"
        } else {
            "completed"
        };
        Ok(latest
            .value
            .as_ref()
            .is_some_and(|latest| latest["id"] == *turn && latest["status"] == final_status)
            && checkpoint.value.as_ref().is_some_and(|row| {
                let data = &row["data"];
                let authority = &data["authority"];
                row["type"] == "workspace_continuation_checkpoint"
                    && row["immutable"] == true
                    && row["definition_id"] == *session
                    && data["issuer"] == "kernel_workspace_checkpoint"
                    && data["session_id"] == *session
                    && data["turn_id"] == *turn
                    && data["agent_revision_id"] == json!(execution.agent_revision_id)
                    && authority["execution_id"] == execution.id
                    && authority["session_id"] == *session
                    && authority["plan_revision_id"] == execution.plan_revision_id
                    && authority["node_id"] == execution.node_id
                    && authority["input_digest"] == execution.input_digest
                    && authority["contract_digest"] == execution.contract_digest
                    && data["state"]["files"]
                        .as_array()
                        .is_some_and(|files| !files.is_empty())
            }))
    }
}

/// The recovery of a result that was produced but is not yet recorded as delivered.
fn publication(ready: &Value) -> &Value {
    &ready["source_publication_recovery"]
}

/// What a manager does with an execution that can still be recovered, in place of asking a
/// person. `ready` is the readiness of that execution.
pub(crate) fn recovery_next_step(execution: &StepExecution, ready: &Value) -> String {
    let recovery = &ready["recovery"];
    let publication = publication(ready);
    let about = format!("步骤「{}」的执行 {}", execution.step, execution.id);
    if recovery["status"] == "in_flight" || publication["pending"] == true {
        return format!(
            "{about} 正在由平台恢复。请用 workflow.controller.wait 等待，waiting_for 填 {}，恢复结束后重新读取 workflow.inspect",
            execution.id
        );
    }
    let operation = recovery["operation"]
        .as_str()
        .or(recovery["continue_operation"].as_str())
        .unwrap_or("workflow.step.retry");
    let reason = recovery["reason"]
        .as_str()
        .filter(|reason| !reason.trim().is_empty())
        .map(|reason| format!("，原因：{reason}"))
        .unwrap_or_default();
    format!(
        "{about} 还可以恢复{reason}。请直接调用 {operation}，参数照抄 workflow.inspect 的 possible_actions 中这一项，不填 decision_ref。处理后 recovery.status 变为 exhausted 或 external_blocked 时才需要人"
    )
}

/// An execution `e` of `step`, for tests of what is said about it.
#[cfg(test)]
pub(crate) fn example_step(step: &str, status: &str) -> StepExecution {
    serde_json::from_value(
        json!({"id":"e","workflow_instance_id":"run","workflow_revision_id":"v",
        "path":step,"step":step,"node_id":step,"round":1,"sequence":1,"status":status,
        "input_digest":"i","inputs":{},"outputs":{},"reason":""}),
    )
    .unwrap()
}

#[test]
fn a_recoverable_execution_names_the_call_that_recovers_it() {
    let execution = example_step("build", "failed");
    let said = recovery_next_step(
        &execution,
        &json!({"recovery":{"status":"needs_manager","operation":"workflow.step.retry","reason":"夹具缺失"}}),
    );
    for part in [
        "步骤「build」的执行 e",
        "夹具缺失",
        "直接调用 workflow.step.retry",
        "possible_actions",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let said = recovery_next_step(&execution, &json!({"recovery":{"status":"in_flight"}}));
    assert!(said.contains("workflow.controller.wait") && said.contains("waiting_for 填 e"));
}

impl Engine {
    /// The recovery that comes before asking a person about this execution.
    pub(crate) fn pending_recovery(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<String> {
        let ready = self.native_step_readiness(root, resources)?;
        Ok(recovery_next_step(&resources.execution, &ready))
    }

    pub(crate) fn workflow_has_recovery_manager(
        &self,
        commit: &mut WorkflowCommit<'_>,
        member: &WorkflowHeaderFacts,
        execution_id: &str,
    ) -> Result<bool> {
        let driver = one(
            self.store.as_ref(),
            "workflow_driver_root",
            &member.instance.root_instance_id,
        )?;
        commit.witness([version(&driver)])?;
        let Some(row) = driver.value else {
            return Ok(false);
        };
        if agent_driver(&row["data"]["mode"]) {
            return Ok(true);
        }
        if row["data"]["mode"] != "rust" || row["data"]["recovery_execution_id"] == execution_id {
            return Ok(false);
        }
        let root = WorkflowHeaderFacts::read(self, &member.instance.root_instance_id)?;
        commit.witness([version(&root.header)])?;
        Ok(root
            .instance
            .plan
            .document
            .orchestrator_role_ref
            .as_ref()
            .is_some_and(|role| root.instance.role_agent_bindings.contains_key(role)))
    }

    pub(crate) fn workflow_reconciliation_recovery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<Value> {
        let execution = &resources.execution;
        let request = one(
            self.store.as_ref(),
            "workflow_reconciliation_latest",
            &execution.id,
        )?;
        commit.witness([version(&request)])?;
        let data = request
            .value
            .as_ref()
            .filter(|row| {
                let data = &row["data"];
                row["type"] == "workflow_reconciliation"
                    && data["instance_id"] == resources.record.id
                    && data["execution_id"] == execution.id
                    && data["plan_revision_id"] == execution.plan_revision_id
                    && data["input_digest"] == execution.input_digest
                    && data["contract_digest"] == execution.contract_digest
                    && execution.runtime_context["reconciliation_request_id"] == row["id"]
            })
            .map(|row| &row["data"])
            .unwrap_or(&Value::Null);
        let attempts = data["inspection_attempts"]
            .as_u64()
            .unwrap_or(u64::from(data["status"] == "unresolved"));
        let retry_limit = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.node_id == execution.node_id)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?
            .budget
            .retry_limit;
        let transient = matches!(
            data["error"]["code"].as_str(),
            Some(
                "provider_unavailable"
                    | "storage_busy"
                    | "timeout"
                    | "rate_limited"
                    | "needs_reconciliation"
                    | "revision_conflict"
            )
        );
        let remaining = retry_limit.saturating_add(1).saturating_sub(attempts);
        if data["status"] == "unresolved" && data["resolution"] == "inspect" {
            let proof = if execution.turn_id.is_some() {
                self.unapplied_workflow_agent_start(resources)?
                    .map(|(error, _, reads)| (error, reads))
            } else {
                self.unadmitted_workflow_input(resources)?
                    .map(|(error, _, reads)| (error, reads))
            };
            if let Some((error, reads)) = proof {
                commit.witness(reads.versions().iter().cloned())?;
                return Ok(json!({
                    "status":"needs_manager","kind":"reconciliation","human_required":false,
                    "operation":"workflow.step.retry","attempts":attempts,
                    "reason":error.message
                }));
            }
            // The check that found no answer ran in another build. This one may read what
            // that one could not, and checking again only reads. The new attempt names this
            // build, so each build gets one.
            if crate::controller_updates::host_build()
                .is_some_and(|build| data["host_build"] != build)
            {
                return Ok(json!({
                    "status":"needs_manager","kind":"reconciliation","human_required":false,
                    "operation":"workflow.step.retry","attempts":attempts,"error":data["error"],
                    "reason":"平台已更新，可以按原执行重新核对一次"
                }));
            }
            // A check that broke down says nothing about the Agent. What the Agent really
            // called still shows whether it may start over, and checking again only reads.
            if !transient
                && attempts <= retry_limit.max(1)
                && self.unresolved_agent_may_start_over(commit, resources)?
            {
                return Ok(json!({
                    "status":"needs_manager","kind":"reconciliation","human_required":false,
                    "operation":"workflow.step.retry","attempts":attempts,"error":data["error"],
                    "reason":"上次核对没有完成，原执行没有外部影响，可以重试此步骤"
                }));
            }
        }
        Ok(match data["status"].as_str() {
            Some("prepared" | "inspecting" | "retry_ready") => json!({
                "status":"in_flight","kind":"reconciliation","human_required":false,
                "attempts":attempts,
                "reason":"正在恢复此步骤"
            }),
            Some("unresolved") if data["resolution"] == "inspect" && transient => json!({
                "status":if remaining > 0 {"needs_manager"} else {"exhausted"},
                "kind":"reconciliation","human_required":remaining == 0,
                "operation":(remaining > 0).then_some("workflow.step.retry"),
                "attempts":attempts,"remaining":remaining,"error":data["error"],
                "reason":"恢复原执行时遇到暂时性故障"
            }),
            Some("unresolved") if data["resolution"] == "inspect" => json!({
                "status":"external_blocked","kind":"reconciliation","human_required":true,
                "attempts":attempts,
                "reconciliation_id":execution.runtime_context["reconciliation_request_id"],
                "error":data["error"],"reason":unverifiable(&data["error"])
            }),
            _ => json!({
                "status":"needs_manager","kind":"reconciliation","human_required":false,
                "operation":"workflow.step.retry",
                "attempts":if data["status"] == "conflicted" {attempts.saturating_sub(1)} else {attempts},
                "reason":"可以重试此步骤"
            }),
        })
    }

    pub(crate) fn workflow_notice_escalation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        target: &WorkflowHeaderFacts,
        interaction: &Value,
    ) -> Result<Option<Id>> {
        let referenced = ["evidence", "materials"]
            .into_iter()
            .filter_map(|field| interaction[field].as_array())
            .flatten()
            .filter_map(|reference| reference["execution_id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let (pending, mut exhausted) = self.workflow_recovery_attention(commit, target, true)?;
        if pending
            .iter()
            .any(|(id, _)| referenced.contains(id.as_str()))
            || (!pending.is_empty() && !exhausted.iter().any(|id| referenced.contains(id.as_str())))
        {
            let mut recoverable = Vec::new();
            for (id, _) in &pending {
                let owner = one(self.store.as_ref(), "workflow_execution_owner", id)?;
                let instance = text(owner.value.as_ref().unwrap_or(&Value::Null), "instance_id")?;
                let member = WorkflowHeaderFacts::read(self, &instance)?;
                recoverable.push(self.pending_recovery(&member, &member.step(self, id)?)?);
            }
            return Err(err(
                "technical_recovery_pending",
                format!(
                    "当前可恢复故障仍由经理处理，恢复次数用尽或确认为外部阻塞后才能通知操作员。{}。需要业务决定时改用 workflow.decision.request",
                    recoverable.join("；")
                ),
            ));
        }
        let selected: Vec<_> = exhausted
            .iter()
            .filter(|id| referenced.contains(id.as_str()))
            .collect();
        if exhausted.len() > 1 {
            require(
                selected.len() == 1,
                format!(
                    "请指定耗尽额度的一个执行：interaction.evidence 只引用其中一个 execution_id，可选 {}",
                    exhausted.join("、")
                ),
            )?;
        }
        Ok(selected
            .first()
            .map(|id| (**id).clone())
            .or_else(|| exhausted.pop()))
    }

    pub(crate) fn workflow_recovery_attention(
        &self,
        commit: &mut WorkflowCommit<'_>,
        target: &WorkflowHeaderFacts,
        include_in_flight: bool,
    ) -> Result<RecoveryAttention> {
        let root_id = &target.instance.root_instance_id;
        let event = one(self.store.as_ref(), "workflow_root_event", root_id)?;
        commit.witness([version(&event)])?;
        let mut ids = vec![target.record.id.clone()];
        if target.record.id == *root_id {
            let mut cursor = String::new();
            loop {
                let page = self.native_workflow_members(root_id, &cursor)?;
                let Some(last) = page.last() else { break };
                cursor = last.clone();
                ids.extend(page.into_iter().filter(|id| id != root_id));
            }
        }
        let mut exhausted = Vec::new();
        let mut pending = Vec::new();
        for id in ids {
            let root = WorkflowHeaderFacts::read(self, &id)?;
            if matches!(
                root.instance.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            ) {
                continue;
            }
            commit.witness([version(&root.header)])?;
            if !include_in_flight && root.instance.paused {
                continue;
            }
            for current in &root.instance.steps {
                if !matches!(
                    current.status,
                    StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::Failed
                        | StepExecutionStatus::Cancelled
                        | StepExecutionStatus::WaitingInput
                        | StepExecutionStatus::WaitingConfirmation
                        | StepExecutionStatus::NeedsReconciliation
                ) {
                    continue;
                }
                let step = root.step(self, &current.id)?;
                let ready = self.native_step_readiness(&root, &step)?;
                let technical = &ready["recovery"];
                // Whoever stopped a step knows that it waits for them.
                if technical["kind"] == crate::workflow_readiness::STOPPED_BY_PERSON {
                    continue;
                }
                let publication = publication(&ready);
                let refresh = &ready["delivery_refresh"];
                if technical["status"] == "needs_manager"
                    || publication["retry_allowed"] == true
                    || (include_in_flight
                        && (publication["pending"] == true || technical["status"] == "in_flight"))
                    || refresh["remaining"]
                        .as_u64()
                        .is_some_and(|remaining| remaining > 0)
                {
                    commit.witness([version(&step.step)])?;
                    pending.push((current.id.clone(), step.step.revision));
                }
                if matches!(
                    technical["status"].as_str(),
                    Some("exhausted" | "external_blocked")
                ) || publication["human_required"] == true
                    || refresh["remaining"].as_u64() == Some(0)
                {
                    commit.witness([version(&step.step)])?;
                    exhausted.push(current.id.clone());
                }
            }
        }
        Ok((pending, exhausted))
    }

    pub(crate) fn notify_exhausted_recovery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &str,
        executions: &[Id],
    ) -> Result<()> {
        for id in executions {
            let notice_id = format!("workflow-recovery-escalation:{id}");
            let existing = one(self.store.as_ref(), "governance", &notice_id)?;
            if existing.value.is_some() {
                continue;
            }
            commit.witness([version(&existing)])?;
            let decisions = one(self.store.as_ref(), "workflow_step_decisions", id)?;
            commit.witness([version(&decisions)])?;
            if decisions
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|rows| !rows.is_empty())
            {
                continue;
            }
            let owner = one(self.store.as_ref(), "workflow_execution_owner", id)?;
            commit.witness([version(&owner)])?;
            let instance = text(owner.value.as_ref().unwrap_or(&Value::Null), "instance_id")?;
            let root = WorkflowHeaderFacts::read(self, &instance)?;
            let step = root.step(self, id)?;
            commit.witness(step.reads.versions().iter().cloned())?;
            let label = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == step.execution.step)
                .map_or(step.execution.step.as_str(), |s| s.name.as_str());
            let readiness = self.native_step_readiness(&root, &step)?;
            let external = readiness["recovery"]["status"] == "external_blocked";
            let title = if external {
                format!("{label}需要外部协助")
            } else {
                format!("{label}恢复额度已用完")
            };
            let completed_work = if external {
                readiness["recovery"]["reason"]
                    .as_str()
                    .unwrap_or("已尝试恢复原执行")
            } else {
                "适用的自动恢复额度已用完"
            };
            let requested_action = if external
                && step
                    .execution
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "authentication_required")
            {
                "按失败详情完成外部授权后重试此步骤"
            } else {
                readiness["recovery"]["guidance"]
                    .as_str()
                    .filter(|_| readiness["recovery"]["kind"] == "ended_step")
                    .unwrap_or("查看失败原因并重试此步骤")
            };
            let mut notice = record(
                "controller_interaction",
                controller.into(),
                root.record.scope.clone(),
                title.clone(),
                1,
                None,
                json!({"instance_id":instance,"plan_revision_id":root.instance.active_plan_revision_id,"recovery_execution_id":id,
                    "interaction":{"title":title,"background":"原执行仍未满足完成条件","requested_action":requested_action,
                        "completed_work":completed_work,"review_summary":step.execution.reason.chars().take(512).collect::<String>(),
                        "materials":[],"evidence":[{"instance_id":instance,"execution_id":id,"label":label,"purpose":"原执行、产物和恢复记录"}]}}),
                true,
            );
            notice.id = notice_id;
            commit.insert_record(&notice)?;
        }
        Ok(())
    }

    pub(crate) fn schedule_workflow_self_repair(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        diagnosis: &str,
        action: &str,
    ) -> Result<Option<String>> {
        let request = json!({"origin":"agent_self_repair","diagnosis":diagnosis,"action":action,
            "instructions":"Read prior attempts and execute this distinct repair in the original authorized scope. Verify a new result before declaring completion."});
        self.schedule_session_repair(commit, resources, next, diagnosis, action, "agent", request)
    }

    /// Continues the same session with one more turn. Returns why it could not.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn schedule_session_repair(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        diagnosis: &str,
        action: &str,
        phase: &str,
        request: Value,
    ) -> Result<Option<String>> {
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.node_id == next.node_id)
            .ok_or_else(|| err("storage", "缺少自修步骤合同"))?;
        if next.sequence >= step.budget.max_turns {
            return Ok(Some("原会话轮次额度已用完，可重试此步骤".into()));
        }
        if let Err(error) = self.require_logical_retry_budget(commit, resources, step) {
            if error.code == "retry_budget_exhausted" {
                return Ok(Some(error.message));
            }
            return Err(error);
        }
        let mut resumed = next.clone();
        resumed.sequence += 1;
        resumed.turn_id = None;
        let (history, instruction) = match self.prepare_workflow_repair_attempt(
            commit,
            resources,
            &resumed,
            action,
            phase,
            Some(diagnosis),
        ) {
            Ok(history) => history,
            Err(error) if error.code == "duplicate_repair_action" => {
                return Ok(Some(error.message));
            }
            Err(error) => return Err(error),
        };
        let sid = resumed
            .session_id
            .as_deref()
            .ok_or_else(|| err("storage", "自修缺少原会话"))?;
        let session = one(self.store.as_ref(), "session", sid)?;
        commit.witness([version(&session)])?;
        resumed.runtime_context["repair_history"] = json!(history);
        resumed.runtime_context["retry_instruction"] = instruction;
        crate::workflow_delegation::record_latest(
            commit,
            resources,
            step,
            &mut resumed.runtime_context["retry_instruction"],
        )?;
        crate::step_sessions::refresh(commit, resources, step, &mut resumed.runtime_context)?;
        let supplemental = request.to_string();
        let input = render_source_task(&resources.instance, step, &resumed, Some(&supplemental))?;
        commit.runtime_intent(
            resources,
            &resumed,
            "conversation.send",
            sid,
            Some(session.revision),
            json!({"client_message_id":format!("{}:{}",resumed.id,resumed.sequence),"input":input}),
        )?;
        resumed.reason = if phase == super::output_repair::PHASE {
            "原岗位正在补正交付格式"
        } else {
            "Agent 正在按原权限自修"
        }
        .into();
        *next = resumed;
        Ok(None)
    }

    pub(crate) fn workflow_repair_history(
        &self,
        resources: &WorkflowResources,
    ) -> Result<crate::concurrency::ResourceSnapshot> {
        one(
            self.store.as_ref(),
            "workflow_repair_history",
            &json!([
                resources.instance.project_id,
                format!("{}:{}", resources.record.id, resources.execution.node_id)
            ])
            .to_string(),
        )
    }

    pub(crate) fn prepare_workflow_repair_attempt(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &StepExecution,
        action: &str,
        phase: &str,
        diagnosis: Option<&str>,
    ) -> Result<(Vec<Value>, Value)> {
        let action = action.trim();
        require(
            !action.is_empty(),
            "恢复动作不能为空，请写明具体错误、纠正动作和核验方法",
        )?;
        let previous = self.workflow_repair_history(resources)?;
        commit.witness([version(&previous)])?;
        let mut history = previous
            .value
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let digest = action_digest(&resources.execution.input_digest, action);
        // An interrupted turn did not judge the action. Doing the same again is the repair, and
        // the retry budget ends it when the step itself keeps breaking off.
        let interrupted = resources
            .execution
            .failure
            .as_ref()
            .is_some_and(|failure| super::reconciliation::cut_off(&failure.code));
        if phase != "human"
            && !interrupted
            && history.iter().any(|item| {
                item["started"].is_number() && item["record"]["action_digest"] == digest
            })
        {
            return Err(err(
                "duplicate_repair_action",
                "当前冻结输入已实际执行过相同修复动作",
            ));
        }
        let same_execution = next.id == resources.execution.id;
        if phase == "manager" {
            self.require_new_basis(commit, resources, same_execution)?;
        }
        let source_failure = if let Some(report) = diagnosis {
            json!({"code":"self_repair","source_ref":resources.execution.turn_id,"kind":"agent_report","effect":"unknown","message":report.chars().take(4096).collect::<String>()})
        } else {
            failure_evidence(&resources.execution)
        };
        let mut data = json!({"phase":phase,"original_execution_id":resources.execution.id,
                "source_turn_id":resources.execution.turn_id,"execution_id":next.id,
                "source_failure":source_failure,
                "session_id":if same_execution {next.session_id.clone()} else {None},
                "client_message_id":format!("{}:{}",next.id,next.sequence),
                "action":action,"action_digest":digest,"charge_turn":same_execution});
        if phase == "manager"
            && same_execution
            && commit.method == "workflow.step.input"
            && matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && resources.execution.status == StepExecutionStatus::Failed
            && resources
                .execution
                .failure
                .as_ref()
                .is_some_and(|f| f.code == "needs_manager")
            && let Some(note) = review_note(action)
        {
            data["review_note"] = json!(note);
        }
        if commit.is_human_driven_in_root(&resources.instance.root_instance_id)? {
            data["by_person"] = json!(true);
        }
        let mut attempt = record(
            "workflow_repair_attempt",
            format!("{}:{}", resources.record.id, resources.execution.node_id),
            resources.record.scope.clone(),
            "步骤修复尝试".into(),
            1,
            None,
            data,
            true,
        );
        attempt.id = repair_attempt_id(next);
        commit.insert_record(&attempt)?;
        history.truncate(16);
        Ok((history, retry_instruction(&attempt.data)))
    }

    pub(crate) fn observe_workflow_repair_result(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &StepExecution,
        result: &Value,
    ) -> Result<()> {
        let attempt = one(self.store.as_ref(), "governance", &repair_attempt_id(next))?;
        let Some(raw) = &attempt.value else {
            return Ok(());
        };
        require(
            raw["type"] == "workflow_repair_attempt"
                && raw["immutable"] == true
                && raw["data"]["execution_id"] == next.id,
            "修复结果与原尝试不符",
        )?;
        commit.witness([version(&attempt)])?;
        let mut receipt = record(
            "workflow_repair_result",
            attempt.resource.id.clone(),
            resources.record.scope.clone(),
            "修复轮次结论".into(),
            1,
            None,
            json!({"status":result["status"],"origin":"agent_report","turn_id":next.turn_id,"failure_resolutions":result["failure_resolutions"],
                "summary":result["summary"].as_str().unwrap_or("").chars().take(512).collect::<String>(),
                "diagnosis":result["recovery"]["diagnosis"].as_str().unwrap_or("").chars().take(512).collect::<String>()}),
            true,
        );
        receipt.id = format!("workflow-repair-result:{}", attempt.resource.id);
        commit.insert_record(&receipt)
    }
}
