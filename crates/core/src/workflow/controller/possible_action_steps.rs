//! One step's entries in the manager's list: the readiness the kernel already computes,
//! turned into exact calls, or into a named wait.
use crate::{
    platform_facts::one, possible_action_delegations::Delegations, possible_actions::Allowance,
    workflow_commits::WorkflowHeaderFacts, workflow_resources::WorkflowResources,
    workflow_rework::RejectionEntry, *,
};
use std::collections::{BTreeMap, BTreeSet};

const REPAIR_REASON: &str =
    "写明反例、预期、实际、可以保留的内容和修复后的核验方法。与以往处理不同";

pub(crate) enum StepOutlook {
    /// Nothing left to do.
    Settled,
    /// Queued behind steps that have not finished.
    Later(Value),
    /// Someone or something else moves it.
    Held(Value),
    /// The manager can act. `held` replaces the entries when policy allows none of them.
    Open { entries: Vec<Value>, held: Value },
}

pub(crate) struct StepScene<'a> {
    pub engine: &'a Engine,
    pub member: &'a WorkflowHeaderFacts,
    /// Nodes an active segment of this manager already dispatches.
    pub covered: &'a BTreeSet<Id>,
    pub approvals: &'a BTreeMap<String, Value>,
    pub delegations: &'a Delegations,
    /// An agent drives the root. Otherwise a person signs the gate directly.
    pub agent_driven: bool,
    pub allowance: &'a Allowance<'a>,
}

// The offer describes the entire phase, including later review operations.
// This permits dispatch only. Acceptance still requires the exact human signature.
fn phase_arguments(document: &WorkflowDefinition, phase: &str, mut arguments: Value) -> Value {
    arguments["steps"] = json!([phase]);
    if document
        .steps
        .iter()
        .any(|step| step.stage == phase && step.confirmation == ConfirmationPolicy::Human)
    {
        arguments["include_human"] = json!(true);
    }
    arguments
}

impl StepScene<'_> {
    fn document(&self) -> &WorkflowDefinition {
        &self.member.instance.plan.document
    }

    fn arguments(&self, execution: &StepExecution, revision: u64) -> Value {
        let instance = &self.member.instance;
        json!({"instance_id":self.member.record.id,"plan_revision_id":instance.active_plan_revision_id,
            "expected_revision":self.member.record.revision,"control_version":instance.control_version,
            "step":execution.step,"execution_id":execution.id,"expected_step_revision":revision})
    }

    fn entry(&self, kind: &str, operation: &str, execution: &StepExecution, why: &str) -> Value {
        json!({"kind":kind,"operation":operation,"instance_id":self.member.record.id,
            "step":execution.step,"step_name":self.name(&execution.step),"execution_id":execution.id,"why":why})
    }

    fn name(&self, step: &str) -> String {
        self.document()
            .steps
            .iter()
            .find(|definition| definition.key == step)
            .map_or_else(|| step.to_owned(), |definition| definition.name.clone())
    }

    fn held(
        &self,
        execution: &StepExecution,
        missing: &str,
        source: &str,
        unblocked_by: &str,
    ) -> Value {
        json!({"instance_id":self.member.record.id,"step":execution.step,
            "step_name":self.name(&execution.step),"execution_id":execution.id,"status":execution.status,
            "missing":missing,"source":source,"unblocked_by":unblocked_by})
    }

    pub(crate) fn outlook(&self, execution: &StepExecution) -> Result<StepOutlook> {
        use StepExecutionStatus as Status;
        if matches!(execution.status, Status::Completed | Status::Skipped) {
            return Ok(StepOutlook::Settled);
        }
        if execution.status == Status::Queued {
            let open = self.open_dependencies(&execution.step);
            if !open.is_empty() {
                return Ok(StepOutlook::Later(
                    json!({"instance_id":self.member.record.id,"step":execution.step,"waits_for":open}),
                ));
            }
        }
        if execution.status == Status::Running {
            let held = self.running(execution);
            let entries = self.plan_rework(execution)?;
            return Ok(if entries.is_empty() {
                StepOutlook::Held(held)
            } else {
                StepOutlook::Open { entries, held }
            });
        }
        let resources = self.member.step(self.engine, &execution.id)?;
        let ready = self.engine.native_step_readiness(self.member, &resources)?;
        if ready["recovery"].is_object() || ready["contradicts_review"].is_object() {
            return self.recovery(&resources, &ready);
        }
        match execution.status {
            Status::Queued => self.queued(&resources, &ready),
            Status::AwaitingAcceptance | Status::WaitingConfirmation => {
                self.accepting(&resources, &ready)
            }
            Status::WaitingInput => {
                let mut held = self.only_a_person(self.held(
                    execution,
                    &execution.reason,
                    "人",
                    "人答复本步骤，或签署已提交的补充请求",
                ))?;
                if held["stops_silent_run"] == true {
                    held["missing"] = json!(format!("需申请人答复：{}", execution.reason));
                }
                Ok(StepOutlook::Held(Self::moved_by(held, "person")))
            }
            _ if ready["actions"]["retry"]["allowed"] == true => self.open(
                &resources,
                vec![self.call(
                    "retry",
                    "workflow.step.retry",
                    &resources,
                    match execution.failure.as_ref().map(|failure| failure.kind) {
                        Some(ExecutionFailureKind::Business) => {
                            "上次的结果没有被接受，原因见步骤的 failure。重试会带上这个原因重新产生结果"
                        }
                        _ => "技术失败，未产生业务结果",
                    },
                    json!({"reason":REPAIR_REASON}),
                )],
                &ready,
            ),
            _ => Ok(StepOutlook::Held(self.blocked(execution, &ready, "retry"))),
        }
    }

    fn open_dependencies(&self, step: &str) -> Vec<&str> {
        let Some(definition) = self.document().steps.iter().find(|s| s.key == step) else {
            return vec![];
        };
        definition
            .dependencies
            .iter()
            .filter(|key| {
                !self.member.instance.steps.iter().any(|execution| {
                    &execution.step == *key
                        && matches!(
                            execution.status,
                            StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                        )
                })
            })
            .map(String::as_str)
            .collect()
    }

    /// Names who is known to end this hold: a live worker or driver, a watch the platform
    /// keeps, or a person who was asked. A hold without a mover is checked again after a
    /// while and ends in a notice, because nothing may ever change it.
    fn moved_by(mut held: Value, mover: &str) -> Value {
        held["mover"] = json!(mover);
        held
    }

    fn running(&self, execution: &StepExecution) -> Value {
        if let Some(wait) = step_provider_wait(execution) {
            let mut held = self.held(
                execution,
                "模型供应商额度恢复",
                "模型供应商",
                "到恢复时刻由平台续跑，不消耗重试次数",
            );
            held["provider_wait"] = provider_wait_view(wait);
            return Self::moved_by(held, "provider");
        }
        let child = self.document().steps.iter().any(|step| {
            step.key == execution.step && matches!(step.executor, StepExecutor::Workflow { .. })
        });
        if child {
            self.held(
                execution,
                "子流程完成",
                "子流程各步骤",
                "子流程步骤的事件。可做的动作列在子流程名下",
            )
        } else {
            Self::moved_by(
                self.held(
                    execution,
                    "本轮执行结果",
                    "执行中的岗位或平台工具",
                    "步骤结束时的状态事件",
                ),
                "executor",
            )
        }
    }

    fn call(
        &self,
        kind: &str,
        operation: &str,
        resources: &WorkflowResources,
        why: &str,
        fill: Value,
    ) -> Value {
        let mut entry = self.entry(kind, operation, &resources.execution, why);
        entry["arguments"] = self.arguments(&resources.execution, resources.step.revision);
        entry["fill"] = fill;
        entry
    }

    fn blocked(&self, execution: &StepExecution, ready: &Value, action: &str) -> Value {
        let state = &ready["actions"][action];
        let missing = ready["input_gap"]
            .as_str()
            .or_else(|| state["reason"].as_str())
            .filter(|text| !text.is_empty())
            .unwrap_or(&execution.reason);
        let held = self.held(
            execution,
            missing,
            "平台核对的前置条件",
            "该条件变化时的流程事件",
        );
        match state["code"].as_str() {
            Some("change_pending" | "retry_in_progress") => Self::moved_by(held, "platform"),
            _ => held,
        }
    }

    fn open(
        &self,
        resources: &WorkflowResources,
        entries: Vec<Value>,
        ready: &Value,
    ) -> Result<StepOutlook> {
        const NOT_HELD: &str = "当前主管没有处理本步骤的工具或策略权限";
        let missing = [
            ready["recovery"]["reason"].as_str().unwrap_or_default(),
            &resources.execution.reason,
            NOT_HELD,
        ]
        .into_iter()
        .find(|reason| !reason.is_empty())
        .unwrap_or(NOT_HELD);
        let mut held = self.held(
            &resources.execution,
            missing,
            "拥有该操作权限的人",
            "人处理本步骤，或操作员消息",
        );
        held["policy"] = json!(NOT_HELD);
        let held = self.only_a_person(held)?;
        Ok(StepOutlook::Open { entries, held })
    }

    /// A hold that ends only when a person acts. Nobody does in a silent run, so it stops.
    fn only_a_person(&self, mut held: Value) -> Result<Value> {
        if self.unattended()? {
            held["stops_silent_run"] = json!(true);
        }
        Ok(held)
    }

    fn queued(&self, resources: &WorkflowResources, ready: &Value) -> Result<StepOutlook> {
        let execution = &resources.execution;
        if self.covered.contains(&execution.node_id) {
            return Ok(StepOutlook::Held(Self::moved_by(
                self.held(
                    execution,
                    "已授权的委托片段推进到本步骤",
                    "平台调度",
                    "平台按片段派发，不需要再次派发",
                ),
                "segment",
            )));
        }
        if ready["dispatchable"] != true {
            return Ok(StepOutlook::Held(
                self.blocked(execution, ready, "dispatch"),
            ));
        }
        let document = self.document();
        // A manager without the segment tool dispatches the steps of a phase one by one.
        let by_phase = document.has_phases() && self.allowance.usable("workflow.segment.dispatch");
        let mut entry = self.call(
            "dispatch",
            "workflow.step.dispatch",
            resources,
            "依赖与输入齐备，尚未派发",
            Value::Null,
        );
        if by_phase
            && let Some(stage) = document
                .steps
                .iter()
                .find(|step| step.key == execution.step)
                .map(|step| step.stage.clone())
        {
            let instance = &self.member.instance;
            entry["operation"] = json!("workflow.segment.dispatch");
            entry["phase"] = json!(stage);
            entry["arguments"] = phase_arguments(
                document,
                &stage,
                json!({
                    "instance_id":self.member.record.id,
                    "plan_revision_id":instance.active_plan_revision_id,
                    "expected_revision":self.member.record.revision,
                    "control_version":instance.control_version
                }),
            );
            entry["fill"] = json!({"reason":"委托本阶段的依据"});
        }
        if entry["fill"].is_null() {
            entry.as_object_mut().unwrap().remove("fill");
        }
        self.open(resources, vec![entry], ready)
    }

    /// The result of a step that sent a request is the receipt of sending. The step after it
    /// waits for the delivery, so a manager who waits for it here stops the run.
    fn sent_request(&self, execution: &StepExecution) -> Option<String> {
        let next = self.document().steps.iter().find(|step| {
            step.dependencies.contains(&execution.step)
                && step.tags.iter().any(|tag| tag == "delegation-join")
        })?;
        self.delegations.sent_by(&execution.id).then(|| {
            format!(
                "本产物是委托的发出回执，不是对方的交付。它已通过完成条件，核对委托编号后现在就接纳。对方的交付由下一步「{}」等待，平台在委托签收后才启动它。不要等对方交付后再接纳",
                self.name(&next.key)
            )
        })
    }

    fn accepting(&self, resources: &WorkflowResources, ready: &Value) -> Result<StepOutlook> {
        let execution = &resources.execution;
        let state = &ready["actions"]["accept"];
        if state["allowed"] == true && self.covered.contains(&execution.node_id) {
            return Ok(StepOutlook::Held(Self::moved_by(
                self.held(
                    execution,
                    "已由片段负责接纳",
                    "平台",
                    "片段接纳或委托状态变化",
                ),
                "segment",
            )));
        }
        if state["allowed"] == true {
            let why = self
                .sent_request(execution)
                .unwrap_or_else(|| "结果已通过完成条件，等待接纳。先读产物再接纳".to_owned());
            let mut entry = self.call(
                "accept",
                "workflow.step.accept",
                resources,
                &why,
                Value::Null,
            );
            entry["arguments"]["input_digest"] = json!(execution.input_digest);
            entry["arguments"]["outputs"] = json!(execution.outputs);
            entry["fill"] = json!({"reason":"可选。核对结论，以及不影响接纳的意见"});
            if let Some(reader) = &self.engine.domain_reader
                && let Some(facts) = reader.result_facts(self.engine, resources)?
            {
                entry["platform_facts"] = facts;
            }
            let mut entries = vec![entry];
            if crate::workflow_recovery::returnable(self.document(), execution) {
                let mut back = self.call(
                    "return_result",
                    "workflow.step.rework",
                    resources,
                    "与接纳二选一。核对发现产物不能交给下游时，退回原步骤重做，不需要评审驳回，也不填 decision_ref。业务对错交给独立评审判断，措辞和核验建议不是退回的理由",
                    json!({"reason":REPAIR_REASON}),
                );
                back["optional"] = json!(true);
                entries.push(back);
            }
            return self.open(resources, entries, ready);
        }
        if state["code"] == "human_confirmation"
            && let Some(outlook) = self.silent(resources, ready)?
        {
            return Ok(outlook);
        }
        let asked = one(
            self.engine.store.as_ref(),
            "workflow_step_decisions",
            &execution.id,
        )?;
        let asked = asked
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|row| row["data"]["request"]["arguments"]["outputs"] == json!(execution.outputs))
            .cloned();
        if let Some(request) = asked {
            let mut held = self.held(
                execution,
                "已提交决定请求的签署",
                "人",
                "签署后的 decision.changed 事件。不要重复请求",
            );
            held["request_ref"] = request["id"].clone();
            return Ok(StepOutlook::Held(Self::moved_by(
                self.only_a_person(held)?,
                "person",
            )));
        }
        if state["code"] == "completion" && self.unattended()? {
            // Only a person may pass a result that misses its rule, and nobody is asked here.
            let mut held = self.held(
                execution,
                &format!(
                    "「{}」的结果没有满足完成条件，静默授权不能放行",
                    self.name(&execution.step)
                ),
                "人",
                "人核对结果后批准本步骤，或流程发布新计划。没有其他事项时以此停下",
            );
            held["stops_silent_run"] = json!(true);
            return Ok(StepOutlook::Held(held));
        }
        match self.approvals.get(&execution.id) {
            Some(gate) => {
                let mut entry = decision_request(
                    gate,
                    self.entry(
                        "decision",
                        "workflow.decision.request",
                        execution,
                        "本步骤由人签核。材料与执行依据已由平台备齐",
                    ),
                );
                if self.agent_driven {
                    return self.open(resources, vec![entry], ready);
                }
                entry["optional"] = json!(true);
                let held = self.held(
                    execution,
                    "人工签核",
                    "人",
                    "人在审批处直接签署，签署后有 human.confirmed 事件",
                );
                Ok(StepOutlook::Open {
                    entries: vec![entry],
                    held: Self::moved_by(held, "person"),
                })
            }
            None => Ok(StepOutlook::Held(self.blocked(execution, ready, "accept"))),
        }
    }

    fn unattended(&self) -> Result<bool> {
        self.engine
            .silent_run(&self.member.instance.root_instance_id)
    }

    /// Under a silent grant nobody is asked: the manager decides, or the run says why not.
    fn silent(&self, resources: &WorkflowResources, ready: &Value) -> Result<Option<StepOutlook>> {
        use crate::approval::SilentOutlook as Silent;
        let execution = &resources.execution;
        Ok(Some(
            match self.engine.silent_outlook(self.member, resources, false)? {
                Silent::Interactive => return Ok(None),
                Silent::Ready { opinion } => {
                    let mut entry = self.call(
                        "decision",
                        "workflow.decision.accept",
                        resources,
                        "静默授权有效，验收意见为接纳。先读产物和意见，再代授权人作出决定。它不是人的签署",
                        json!({"reason":"接纳的依据，引用意见中的判据编号"}),
                    );
                    entry["arguments"]["input_digest"] = json!(execution.input_digest);
                    entry["arguments"]["outputs"] = json!(execution.outputs);
                    entry["arguments"]["opinion_digest"] =
                        json!(configuration_hash(&opinion_basis(&opinion)));
                    entry["acceptance_opinion"] = opinion;
                    self.open(resources, vec![entry], ready)?
                }
                Silent::Pending(reason) => StepOutlook::Held(self.held(
                    execution,
                    &reason,
                    "平台",
                    "条件变化时的流程事件，或重新读取",
                )),
                Silent::Person(reason) => {
                    let mut held = self.held(
                        execution,
                        &reason,
                        "人",
                        "人答复，或撤销静默授权后由人决定。没有其他事项时以此停下",
                    );
                    held["stops_silent_run"] = json!(true);
                    StepOutlook::Held(held)
                }
            },
        ))
    }

    fn recovery(&self, resources: &WorkflowResources, ready: &Value) -> Result<StepOutlook> {
        let execution = &resources.execution;
        let recovery = &ready["recovery"];
        let reason = recovery["reason"]
            .as_str()
            .unwrap_or(&execution.reason)
            .to_owned();
        let guidance = recovery["guidance"].as_str();
        let mut entries = vec![];
        if let Some("workflow.step.input") = recovery["continue_operation"].as_str()
            && !matches!(
                recovery["kind"].as_str(),
                Some("platform_material" | "input_review")
            )
        {
            entries.push(self.call(
                "continue",
                "workflow.step.input",
                resources,
                "原会话仍在，保留已完成的工作继续",
                json!({"input":if recovery["kind"] == "agent_output_repair" {
                    "指出哪个字段或端口有缺陷、应当怎样改。只要求重交有缺陷的部分"
                } else { REPAIR_REASON }}),
            ));
        }
        let limits = self.engine.same_cause_limits(resources)?;
        if limits.words
            && let Some(entry) = entries.first_mut()
        {
            entry["kind"] = json!("new_fact");
            entry["optional"] = json!(true);
            entry["why"] = json!("只在取得新材料后使用，说明文字不算新依据");
            entry["fill"] = json!({"input":"workflow.outputs.read 对新材料返回的 input_ref，原样填入，多份材料每行一个"});
        }
        if recovery["status"] == "external_blocked"
            && let Some(entry) = entries.first_mut()
            && self.unattended()?
        {
            entry["why"] = json!(
                "静默流程没有人答复提问。依据已签契约、已交材料和平台凭据作出判断，在原会话写明结论和出处。不得自拟业务取值"
            );
        }
        entries.extend(self.contradicted_review(resources, &ready["contradicts_review"])?);
        let status = recovery["status"].as_str().unwrap_or_default();
        if status != "needs_manager" {
            let held = match status {
                "in_flight" => Self::moved_by(
                    self.held(
                        execution,
                        "原执行的核对结果",
                        "平台",
                        "核对结束时的 execution.reconciled 事件",
                    ),
                    "platform",
                ),
                "external_blocked" => {
                    let person = recovery["human_required"] == true;
                    let held = self.held(
                        execution,
                        &reason,
                        if person {
                            "人"
                        } else {
                            "流程外的前置条件"
                        },
                        guidance.unwrap_or("前置条件满足后由平台唤醒"),
                    );
                    // The platform watches a queued step for what it lacks. A failed one that
                    // lacks nothing named moves only when somebody acts on it.
                    let named = recovery["delegation"]["missing"]
                        .as_array()
                        .is_some_and(|missing| !missing.is_empty());
                    // A queued step is watched. Every other one is reported to the person in
                    // charge when the wait is registered, as is a used-up recovery.
                    if execution.status == StepExecutionStatus::Queued {
                        Self::moved_by(held, "platform")
                    } else if person || (execution.status == StepExecutionStatus::Failed && !named)
                    {
                        Self::moved_by(self.only_a_person(held)?, "person")
                    } else {
                        Self::moved_by(held, "person")
                    }
                }
                "exhausted" => Self::moved_by(
                    self.only_a_person(self.held(
                        execution,
                        &reason,
                        "自动恢复额度已用完，需要人决定",
                        "操作员消息，或人工重试本步骤。平台已通知负责人",
                    ))?,
                    "person",
                ),
                _ => self.blocked(execution, ready, "retry"),
            };
            return Ok(if entries.is_empty() {
                StepOutlook::Held(held)
            } else {
                StepOutlook::Open { entries, held }
            });
        }
        match recovery["kind"].as_str().unwrap_or_default() {
            "completion_supplement" => {
                let mut entry = self.call("completion_supplement","workflow.step.rework",resources,
                    "操作员已提交本轮报告的补件。仅向原评估岗位申请复核，按原完成条件重新判断。原样使用 reason，无须预演或 decision_ref。", Value::Null);
                entry["arguments"]["reason"] = json!(reason);
                entries.push(entry);
            }
            "review_rework" => {
                let repair = self.appended_repair(resources, recovery)?;
                if let Some(entry) = self.review_rework(resources, recovery)? {
                    if resources.execution.round == 1
                        && self.member.instance.parent_execution_id.is_none()
                        && recovery["human_decision_ref"].is_null()
                        && recovery["status"] == "needs_manager"
                        && let Some(supplement) = supplement_offer(&entry)
                    {
                        // A prior refusal of the producer must not hide a different,
                        // evidence-backed action. Never offer a blind second review.
                        let mut args = supplement["arguments"].clone();
                        args["rework"]["assessment"] = json!("核对报告后的操作员补件");
                        args["rework"]["acceptance_requirements"] = json!("仅复核原报告与补件");
                        match self.engine.preview_native_rework(&args) {
                            Ok(preview) if preview["supplement_digest"].is_string() => {
                                entries.push(supplement);
                            }
                            Ok(_) => (),
                            Err(error) if error.code == "storage" => return Err(error),
                            Err(_) => (),
                        }
                    }
                    // 被评审的工作已合入时，退回任何一步都会重复合入，只剩追加修复。
                    if repair.is_none() {
                        entries.push(entry);
                    }
                }
                entries.extend(repair);
            }
            "confirmation_blocked" | "upstream_defect" => {
                entries.extend(self.producer_rework(resources, recovery, guidance)?);
            }
            "platform_material" => {
                entries.push(self.call(
                    "material",
                    "workflow.step.input",
                    resources,
                    "岗位需要一份平台已有的材料",
                    json!({"input":"先用 workflow.outputs.read 读到岗位点名的材料，同一根流程内其他子任务的产物也可以。再把返回的 input_ref 原样填入，多份材料一次交齐，每行一个。没有这份材料时改用 workflow.decision.request 请人补充"}),
                ));
            }
            "input_review" => {
                let mut offers = self.input_review(resources);
                if self.unattended()? {
                    offers[0]["why"] =
                        json!("申请、已交材料或已签契约里有答案时，代申请人作答。不得自拟业务取值");
                    offers[0]["fill"]["reason"] = json!(crate::approval::SOURCE_FORM);
                    offers[1]["why"] =
                        json!("这些来源里没有答案时使用。提交后流程以“需申请人答复”停下");
                }
                // The step asked in its last turn: only a person's answer continues it.
                let out_of_turns = self.document().steps.iter().any(|step| {
                    step.key == execution.step && execution.sequence >= step.budget.max_turns
                });
                entries.extend(offers.into_iter().skip(usize::from(out_of_turns)));
            }
            kind => {
                let operation = recovery["operation"]
                    .as_str()
                    .unwrap_or("workflow.step.retry");
                if recovery["repeat_on_start"] == "workflow.step.retry" {
                    entries.push(self.call(
                        "red_on_start",
                        "workflow.step.retry",
                        resources,
                        "上一版候选已经满足这些用例。评审只要求补用例、没有指出实现缺陷时使用。平台改用任务起点重跑同一份封存用例，证明它们能发现缺陷，用例不重写",
                        json!({"reason":"以 repeat_on_start: 开头，后面引用评审原文，说明本轮只补用例、实现没有待修的缺陷"}),
                    ));
                }
                if operation != "workflow.step.input"
                    && !(limits.retry
                        && operation == "workflow.step.retry"
                        && kind != "closed_rework")
                {
                    let why = if kind == "reconciliation" {
                        "执行结果未知。平台先核对原调用和外部回执：已生效就收回结果，确证未生效才重发"
                    } else {
                        guidance.unwrap_or("在原授权内恢复本步骤")
                    };
                    entries.push(self.call(
                        kind,
                        operation,
                        resources,
                        why,
                        json!({"reason":REPAIR_REASON}),
                    ));
                }
                if recovery["fixture_repair"] == "workflow.step.rework"
                    && operation != "workflow.step.rework"
                {
                    entries.push(self.call(
                        "fixture_repair",
                        "workflow.step.rework",
                        resources,
                        "失败来自测试夹具时使用。平台选定独立测试作者并保留基线",
                        json!({"reason":REPAIR_REASON}),
                    ));
                }
            }
        }
        let attempt = self.delegations.previous_attempt(&execution.id);
        let tried = recovery["history"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["started"].is_number())
            .map(|item| &item["record"]["action"])
            .collect::<Vec<_>>();
        let facts = match &self.engine.domain_reader {
            Some(reader) => reader.input_facts(self.engine, resources)?,
            None => None,
        };
        for entry in &mut entries {
            entry["diagnosis"] = json!(reason);
            if let Some(facts) = &facts {
                entry["platform_facts"] = facts.clone();
            }
            if !tried.is_empty() {
                entry["already_tried"] = json!(tried);
            }
            if let Some(attempt) = &attempt {
                entry["corrected_request"] = attempt.clone();
            }
        }
        self.open(resources, entries, ready)
    }

    /// A rejected review: the preview call with the selection already filled in.
    fn review_rework(
        &self,
        resources: &WorkflowResources,
        recovery: &Value,
    ) -> Result<Option<Value>> {
        let document = self.document();
        let Some(policy) = document
            .review_policies
            .values()
            .find(|policy| policy.review_step == resources.execution.step)
        else {
            return Ok(None);
        };
        // A person who sends the work back says what to change. The report does not.
        let entry = if recovery["human_decision_ref"].is_null() {
            self.engine.rejection_entry(resources, policy)?
        } else {
            None
        };
        Ok(self.review_rework_from(resources, recovery, policy, entry))
    }

    fn review_rework_from(
        &self,
        resources: &WorkflowResources,
        recovery: &Value,
        policy: &ReviewPolicy,
        reported: Option<RejectionEntry>,
    ) -> Option<Value> {
        let execution = &resources.execution;
        let document = self.document();
        let rework = document.rework_policies.get(&policy.rework_policy)?;
        let review = document
            .steps
            .iter()
            .find(|step| step.key == execution.step)?;
        let ancestors = document.ancestors(review);
        let authors = document
            .steps
            .iter()
            .filter(|step| step.is_authored() && ancestors.contains(step.key.as_str()))
            .map(|step| step.key.as_str())
            .collect::<BTreeSet<_>>();
        // A tool only repeats what it did with the same inputs.
        let producers = if authors.is_empty() {
            ancestors
        } else {
            authors
        }
        .into_iter()
        .filter(|key| {
            reported
                .as_ref()
                .is_none_or(|entry| !entry.others.contains(*key))
        })
        .filter_map(|key| {
            let producer = self.member.instance.steps.iter().find(|e| e.step == key)?;
            let output = producer.outputs.values().next()?;
            Some(json!({"step":producer.step,"producer_output_id":output}))
        })
        .collect::<Vec<_>>();
        let first = reported
            .as_ref()
            .map_or(&rework.entry_step, |entry| &entry.step);
        let entry_step = producers
            .iter()
            .find(|item| {
                document
                    .authoring_step(first)
                    .is_some_and(|step| item["step"] == step.key)
            })
            .or_else(|| producers.first());
        let target = if rework.allowed_targets.contains(&ReworkTarget::ProducerStep) {
            ReworkTarget::ProducerStep
        } else {
            *rework.allowed_targets.iter().next()?
        };
        let mut selection = json!({"policy":policy.rework_policy,"target":target,
            "review_instance_id":self.member.record.id,"review_execution_id":execution.id,
            "report_output_id":execution.outputs.values().next()});
        if target == ReworkTarget::ProducerStep {
            selection["producer_output_id"] = entry_step?["producer_output_id"].clone();
        }
        let mut entry = self.entry(
            "review_rework",
            "workflow.rework.preview",
            execution,
            "评审未通过。先预演返工范围，预演成功后照抄回复中 next 的调用提交，只补 reason，不填 decision_ref",
        );
        entry["arguments"] = json!({"instance_id":self.member.record.id,
            "plan_revision_id":self.member.instance.active_plan_revision_id,"rework":selection});
        entry["fill"] = json!({"rework.assessment":"根因、影响范围和选择该步骤的理由，引用报告原文",
            "rework.acceptance_requirements":"怎样算修好，逐条可核对"});
        entry["choices"] = json!({"producer_output_id":producers,"target":rework.allowed_targets});
        entry["remaining"] = recovery["remaining"].clone();
        Some(entry)
    }

    /// 重做该步骤会重复已合入的交付：它就是可追加修复的最后一步，或在其上游。
    fn precedes_delivery(&self, step: &str) -> bool {
        let document = self.document();
        document.rework_policies.keys().any(|policy| {
            document.latest_repair_sink(policy).is_some_and(|sink| {
                sink == step
                    || document
                        .steps
                        .iter()
                        .find(|candidate| candidate.key == sink)
                        .is_some_and(|last| document.ancestors(last).contains(step))
            })
        })
    }

    /// 指出缺陷的执行针对的工作已合入，不能重做：预演追加一轮修复的完整调用。
    fn appended_repair(
        &self,
        resources: &WorkflowResources,
        recovery: &Value,
    ) -> Result<Option<Value>> {
        let execution = &resources.execution;
        for policy in self.document().rework_policies.keys() {
            if self.document().latest_repair_sink(policy).is_none() {
                continue;
            }
            match self
                .engine
                .require_appendable_repair(self.member, policy, Some(&execution.id))
            {
                Ok(()) => {}
                Err(error) if error.code == "storage" => return Err(error),
                Err(_) => continue,
            }
            let mut entry = self.entry(
                "append_repair",
                "workflow.change.preview",
                execution,
                "被指出缺陷的工作已合入，不能重做。追加一轮修复：平台照原流程复制规划、评审和实施步骤，从当前已合入的状态开始，原回执和全部门禁保留。预演成功后照抄回复中 next 的调用提交",
            );
            entry["arguments"] = json!({"instance_id":self.member.record.id,
                "changeset":{"plan_revision_id":self.member.instance.active_plan_revision_id,
                    "operations":[{"type":"append_repair","policy":policy,"execution_id":execution.id}]}});
            entry["fill"] = json!({"changeset.reason":"一句话说明缺陷和要补的工作",
                "changeset.operations[0].assessment":"根因和影响范围，引用报告原文。原报告全文由平台附给新一轮规划和评审，不必转抄",
                "changeset.operations[0].acceptance_requirements":"怎样算修好，逐条可核对"});
            entry["remaining"] = recovery["remaining"].clone();
            return Ok(Some(entry));
        }
        Ok(None)
    }

    /// The delivered work is wrong upstream: one exact call per step that could have made it.
    fn producer_rework(
        &self,
        resources: &WorkflowResources,
        recovery: &Value,
        guidance: Option<&str>,
    ) -> Result<Vec<Value>> {
        let named = recovery["upstream_writers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|writer| writer["execution_id"].as_str())
            .collect::<BTreeSet<_>>();
        let document = self.document();
        let ancestors = document
            .steps
            .iter()
            .find(|step| step.key == resources.execution.step)
            .map(|step| document.ancestors(step))
            .unwrap_or_default();
        let repair = self.appended_repair(resources, recovery)?;
        let mut entries = vec![];
        for producer in &self.member.instance.steps {
            let agent = document.steps.iter().any(|step| {
                step.key == producer.step && matches!(step.executor, StepExecutor::Agent { .. })
            });
            let candidate = if named.is_empty() {
                agent
                    && ancestors.contains(producer.step.as_str())
                    && producer.status == StepExecutionStatus::Completed
            } else {
                named.contains(producer.id.as_str())
            };
            if !candidate || repair.is_some() && self.precedes_delivery(&producer.step) {
                continue;
            }
            let source = self.member.step(self.engine, &producer.id)?;
            if let Some(reader) = &self.engine.domain_reader
                && reader.rework_block_reason(self.engine, &source)?.is_some()
            {
                continue;
            }
            let mut entry = self.call(
                "producer_rework",
                "workflow.step.rework",
                &source,
                guidance.unwrap_or("缺陷由本步骤的产物引起。不需要评审驳回，也不填 decision_ref"),
                json!({"reason":REPAIR_REASON}),
            );
            entry["blocked_step"] = json!(resources.execution.step);
            entry["blocked_execution_id"] = json!(resources.execution.id);
            entries.push(entry);
        }
        entries.extend(repair);
        if entries.len() > 1 {
            for entry in &mut entries {
                entry["choose_one"] = json!("只退回产生该缺陷的一个步骤");
            }
        }
        Ok(entries)
    }

    /// A role of a child workflow stopped and says what its task lacks. When the plan is at
    /// fault no action on the child helps, so the step that wrote the plan is offered too.
    fn plan_rework(&self, execution: &StepExecution) -> Result<Vec<Value>> {
        let workflow = self.document().steps.iter().any(|step| {
            step.key == execution.step && matches!(step.executor, StepExecutor::Workflow { .. })
        });
        if !workflow {
            return Ok(vec![]);
        }
        let resources = self.member.step(self.engine, &execution.id)?;
        let Some(found) = self.engine.child_contradiction(self.member, &resources)? else {
            return Ok(vec![]);
        };
        let mut entries = self.contradicted_review(
            &resources,
            &json!({"evidence":found.evidence,"producers":found.producers,
                "cite":found.cited_as.first()}),
        )?;
        for entry in &mut entries {
            entry["optional"] = json!(true);
            entry["why"] = json!(
                "子流程的岗位停下并说明了缺什么。只在缺口出自本步骤的产物时使用，例如任务拆分使各任务互相缺对方的产物。子流程自己能补的不要退回，退回后正在运行的子流程会停止"
            );
        }
        Ok(entries)
    }

    /// The review had passed; what was found since is enough to send its producer back.
    fn contradicted_review(
        &self,
        resources: &WorkflowResources,
        found: &Value,
    ) -> Result<Vec<Value>> {
        if !found.is_object() {
            return Ok(vec![]);
        }
        let recovery = json!({"upstream_writers":found["producers"]});
        let mut entries = self.producer_rework(
            resources,
            &recovery,
            Some("本步骤的反证推翻了已通过的评审。只在缺陷出自该产物时使用，不改写评审结论，不填 decision_ref"),
        )?;
        for entry in &mut entries {
            entry["kind"] = json!("contradicted_review");
            entry["evidence"] = found["evidence"].clone();
            if let Some(cite) = found["cite"].as_str() {
                entry["fill"]["reason"] = json!(format!("引用反证编号 {cite}。{REPAIR_REASON}"));
            }
        }
        Ok(entries)
    }

    fn input_review(&self, resources: &WorkflowResources) -> Vec<Value> {
        let execution = &resources.execution;
        let base = self.arguments(execution, resources.step.revision);
        let mut ask = self.entry(
            "human_input",
            "workflow.decision.request",
            execution,
            "先用 workflow.execution.inspect 读取本执行和已有材料。确实只有人能回答时使用",
        );
        ask["arguments"] = json!({"instance_id":base["instance_id"],"plan_revision_id":base["plan_revision_id"],
            "expected_revision":base["expected_revision"],"control_version":base["control_version"],
            "operation":"workflow.step.input","arguments":base,
            "interaction":{"title":format!("补充{}所需信息", self.name(&execution.step)),
                "background":execution.reason,"materials":[],
                "evidence":[{"instance_id":self.member.record.id,"execution_id":execution.id,
                    "label":self.name(&execution.step),"purpose":"提出问题的执行"}]}});
        ask["fill"] = json!({"reason":"为什么只有人能决定","arguments.input":"请人授权转交的确切内容",
            "interaction.requested_action":"请人做什么","interaction.completed_work":"已核对过哪些材料",
            "interaction.review_summary":"核对结论"});
        vec![
            self.call(
                "input_answer",
                "workflow.step.input",
                resources,
                "已签条款或已有材料已经回答了这个问题时使用",
                json!({"input":"以 devdesk-repair: 开头，写明依据和岗位应采取的做法"}),
            ),
            ask,
        ]
    }
}

/// Change only the challenged output. The preview still checks policy and evidence.
fn supplement_offer(original: &Value) -> Option<Value> {
    let selection = &original["arguments"]["rework"];
    if selection["target"] != "producer_step" || !selection["report_output_id"].is_string() {
        return None;
    }
    let mut entry = original.clone();
    entry["arguments"]["rework"]["producer_output_id"] = selection["report_output_id"].clone();
    entry["kind"] = json!("review_supplement");
    entry["why"] = json!(
        "操作员已向此报告提交新证据。争议仅涉及遗漏证据时可预演一次独立复审，核对 supplement_digest、返工额度及上游保留范围后按 next 提交。不能指定结论。"
    );
    entry.as_object_mut()?.remove("choices");
    Some(entry)
}

/// The platform's own approval card as a call the manager can copy: only the fields the
/// tool declares, with the interaction complete.
fn decision_request(gate: &Value, mut entry: Value) -> Value {
    let reference = |row: &Value| {
        let mut kept = json!({});
        for key in [
            "label",
            "purpose",
            "instance_id",
            "execution_id",
            "output_id",
        ] {
            if !row[key].is_null() {
                kept[key] = row[key].clone();
            }
        }
        kept
    };
    let mut interaction = json!({});
    for key in [
        "title",
        "background",
        "requested_action",
        "completed_work",
        "review_summary",
    ] {
        interaction[key] = gate["interaction"][key].clone();
    }
    for key in ["materials", "evidence"] {
        interaction[key] = gate["interaction"][key]
            .as_array()
            .into_iter()
            .flatten()
            .map(reference)
            .collect();
    }
    let mut arguments = gate["arguments"].clone();
    arguments["instance_id"] = gate["instance_id"].clone();
    arguments["expected_revision"] = gate["revision"].clone();
    entry["arguments"] = json!({"instance_id":gate["instance_id"],
        "plan_revision_id":arguments["plan_revision_id"],"expected_revision":gate["revision"],
        "control_version":arguments["control_version"],"operation":gate["operation"],
        "arguments":arguments,"interaction":interaction});
    entry["fill"] = json!({"reason":"请求决定的依据"});
    if gate["operation"] == "workflow.step.approve" {
        entry["fill"]["interaction.issues"] = json!("评审提出的问题");
        entry["fill"]["interaction.recommendation"] = json!("你的建议和风险");
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_supplement_is_distinct_from_an_upstream_rework() {
        let mut upstream = json!({"arguments":{"rework":{"target":"producer_step",
            "producer_output_id":"author","report_output_id":"report"}},"choices":{}});
        let offer = supplement_offer(&upstream).unwrap();
        assert_eq!(offer["arguments"]["rework"]["producer_output_id"], "report");
        assert_ne!(offer["arguments"], upstream["arguments"]);
        assert!(offer.get("choices").is_none());
        upstream["arguments"]["rework"]["target"] = json!("child_workflow");
        assert!(supplement_offer(&upstream).is_none());
    }

    #[test]
    fn a_decision_request_carries_a_complete_interaction_and_only_declared_fields() {
        let gate = json!({"instance_id":"root","revision":9,"operation":"workflow.step.confirm",
            "arguments":{"plan_revision_id":"plan","control_version":2,"execution_id":"run","outputs":{}},
            "interaction":{"source_label":"内部展示","title":"确认设计","background":"b","requested_action":"r",
                "completed_work":"c","review_summary":"s",
                "materials":[{"label":"稿","purpose":"p","instance_id":"root","execution_id":"run","output_id":"out","owner_id":"o","session_id":null}],
                "evidence":[{"label":"设计","purpose":"p","instance_id":"root","execution_id":"run","turn_id":"t"}]}});
        let entry = decision_request(&gate, json!({"operation":"workflow.decision.request"}));
        let arguments = &entry["arguments"];
        for key in [
            "title",
            "background",
            "requested_action",
            "completed_work",
            "review_summary",
            "materials",
            "evidence",
        ] {
            assert!(!arguments["interaction"][key].is_null(), "{key}");
        }
        assert!(arguments["interaction"].get("source_label").is_none());
        assert_eq!(
            arguments["interaction"]["materials"][0],
            json!({"label":"稿","purpose":"p","instance_id":"root","execution_id":"run","output_id":"out"})
        );
        assert_eq!(arguments["arguments"]["plan_revision_id"], "plan");
        assert_eq!(arguments["expected_revision"], 9);
    }
}

#[cfg(test)]
mod phase_tests {
    use super::*;

    #[test]
    fn phase_offer_includes_later_human_review_without_signing_or_completing() {
        let document: WorkflowDefinition = serde_json::from_value(json!({
            "schema_version":6, "stages":[
                {"key":"work","name":"Work","dispatch":{"primary":"draft","reviews":["review"]}},
                {"key":"deliver","name":"Delivery","dispatch":{"primary":"send","reviews":[]}}
            ],
            "steps":[
                {"key":"draft","stage":"work","name":"Draft","executor":{"type":"agent","role_ref":"author:1"}},
                {"key":"review","stage":"work","name":"Review","dependencies":["draft"],
                 "executor":{"type":"agent","role_ref":"reviewer:1"},"confirmation":"human"},
                {"key":"send","stage":"deliver","name":"Send","executor":{"type":"tool","tool_ref":"send:1"}}
            ]
        })).unwrap();
        assert_eq!(
            phase_arguments(&document, "work", json!({"control_version":7})),
            json!({"control_version":7,"steps":["work"],"include_human":true})
        );
        assert_eq!(
            phase_arguments(&document, "deliver", json!({})),
            json!({"steps":["deliver"]})
        );
    }
}
