//! Execute proposal, verification, adoption, use and feedback from a sealed request.
use super::*;
#[path = "diagnosis.rs"]
pub(super) mod diagnosis;
#[path = "evaluation.rs"]
mod evaluation;
use crate::handler_registry::EvaluationOutcome;
use ImprovementEvent as Event;
use ImprovementReason as Reason;
use ImprovementRun as Run;
use std::collections::BTreeSet;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    baseline_ref: Id,
    diagnosis: String,
    expected_behavior: String,
    replacements: Vec<Replacement>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    path: String,
    value: Value,
}

/// Inputs of `Iteration::verify_skill_runtime`.
struct SkillRun<'a> {
    skill: &'a SkillTarget,
    agent: &'a str,
    run: &'a WorkflowHeaderFacts,
    workflow: &'a str,
    candidate: &'a str,
    baseline: bool,
    ordinary_use: bool,
    reads: ReadSet,
    passed: bool,
}

struct SkillChecked {
    runtime: Value,
    test_evidence: Value,
    passed: bool,
    reads: ReadSet,
}

enum SkillVerdict {
    /// The request already advanced (ordinary use accepted).
    Settled,
    Checked(SkillChecked),
}

/// Result of judging a verification case's checks (see `Iteration::check_outputs`).
struct CheckedOutputs<'a> {
    passed: bool,
    reads: ReadSet,
    observations: Vec<Value>,
    invalid_source: Option<&'a str>,
}

impl Candidate {
    fn apply(&self, policy: &ImprovementPolicy, base: &ConfigurationRecord) -> Result<Value> {
        require(
            self.baseline_ref == policy.baseline_ref
                && base.id == self.baseline_ref
                && !self.replacements.is_empty()
                && self.replacements.len() <= 8,
            "提案缺少确切基线或改动超限",
        )?;
        let mut data = base.data.clone();
        let mut paths = BTreeSet::new();
        for replacement in &self.replacements {
            require(
                paths.insert(&replacement.path)
                    && policy
                        .editable_fields
                        .get(&replacement.path)
                        .is_some_and(|choices| choices.contains(&replacement.value)),
                "改动不在项目委托范围或重复",
            )?;
            let target = data
                .pointer_mut(&replacement.path)
                .ok_or_else(|| err("invalid_params", "候选改动的参数不存在"))?;
            require(*target != replacement.value, "候选必须改变现有参数")?;
            *target = replacement.value.clone();
        }
        Ok(data)
    }
}

struct Iteration<'a> {
    engine: &'a Engine,
    row: ResourceSnapshot,
    request: ConfigurationRecord,
    policy_row: ResourceSnapshot,
    policy: ImprovementPolicy,
}

fn recheck_pending(data: &Value) -> bool {
    data["adoption"]["recheck_original"] == true && data["recheck_receipt"]["passed"] != true
}

fn recheck_matches(data: &Value, receipt: &Value, rule: &EvaluationPlan) -> bool {
    let prior = &data["verification"][0]["measurement"];
    let observed = &receipt["measurement"];
    let totals = &data["evaluation_report"];
    let within = |field: &str, limit: u64| {
        totals[field]
            .as_u64()
            .and_then(|used| used.checked_add(observed[field].as_u64()?))
            .is_some_and(|sum| sum <= limit)
    };
    observed["passed"] == true
        && observed["interventions"] == 0
        && observed["subject"]
            == *if data["adoption"]["skill_ref"].is_string() {
                &data["adoption"]["skill_ref"]
            } else {
                &data["adoption"]["workflow_ref"]
            }
        && observed["run_id"] == data["recheck_execution_id"]
        && observed["run_id"] != prior["run_id"]
        && [
            "task_digest",
            "inputs_digest",
            "environment_digest",
            "subject",
            "case",
        ]
        .iter()
        .all(|field| prior[*field].is_string() && prior[*field] == observed[*field])
        && within("tokens", rule.max_tokens)
        && within("elapsed_ms", rule.max_elapsed_ms)
        && rule
            .cost_limit
            .as_ref()
            .is_none_or(|limit| within("cost_micros", limit.max_micros))
}

pub(super) fn project_state(data: &mut Value, state: &ImprovementRequest) {
    let fields = data.as_object_mut().expect("request facts");
    fields.extend(json!(state).as_object().expect("request header").clone());
    data["lifecycle"] = json!(state.status.lifecycle(data));
}

pub(super) fn command_id(request: &ConfigurationRecord, event: Event) -> String {
    let id = &request.id;
    let attempt = &request.data["attempt"];
    match event {
        Event::Launch(Run::Proposal) => format!("improvement-propose:{id}:{attempt}"),
        Event::Launch(Run::Delivery) => format!("improvement-delivery:{id}"),
        Event::Launch(slot) => {
            let index = match slot {
                Run::Baseline => request.data["baseline_verification"].as_array(),
                Run::Verification => request.data["verification"].as_array(),
                _ => None,
            }
            .map_or(0, Vec::len);
            format!("improvement:{id}:{}:{attempt}:{index}", slot.field())
        }
        _ => format!("improvement-state:{id}:{}", request.revision),
    }
}

// Starts and observations share this gate. Their callers commit the witnesses, effects
// and returned record together, using the same id for replay and the stored receipt.
pub(super) fn transition(
    request: &ConfigurationRecord,
    row: &ResourceSnapshot,
    policy: &ResourceSnapshot,
    event: Event,
    mut data: Value,
    command: &str,
) -> Result<ConfigurationRecord> {
    let current = ImprovementRequest::deserialize(&request.data)
        .map_err(|e| err("storage", e.to_string()))?;
    let project = request
        .scope
        .project_id()
        .ok_or_else(|| err("storage", "改进请求缺少项目"))?;
    require(
        request.r#type == REQUEST
            && request.id == row.resource.id
            && request.revision == row.revision
            && policy.resource.id == policy_key(project, &current.policy_id)
            && request.data["policy_ref"] == policy.resource.id
            && command == command_id(request, event)
            && request.data["last_command_id"] != command,
        "改进请求版本、策略标识或命令不匹配",
    )?;
    let observing = current
        .status
        .lifecycle(&request.data)
        .observed_execution_id;
    require(
        match event {
            Event::Launch(slot) => {
                observing.is_none()
                    && (slot != Run::Recheck || recheck_pending(&request.data))
                    && (slot != Run::Use || !recheck_pending(&request.data))
                    && request.data[slot.field()].is_null()
                    && data[slot.field()]
                        .as_str()
                        .is_some_and(|run| !run.is_empty())
            }
            Event::Rechecked => {
                recheck_pending(&request.data)
                    && observing.is_some()
                    && request.data[Run::Recheck.field()] == data["recheck_receipt"]["run_id"]
                    && data["recheck_receipt"]["passed"] == true
            }
            Event::AdoptionPrepared | Event::DecisionRequested => {
                observing.is_none()
                    && request.data["adoption_preview"] != data["adoption_preview"]
                    && data["adoption"].is_null()
                    && data["adoption_preview"]["preview_digest"].is_string()
            }
            Event::Adopted => {
                observing.is_none()
                    && request.data["adoption_preview"]["preview_digest"].is_string()
                    && request.data["adoption_preview"] == data["adoption_preview"]
            }
            Event::DiagnosisRecorded | Event::Transferred => {
                request.data["policy"]["diagnosis"].is_object()
                    && (observing.is_some() || event == Event::DiagnosisRecorded)
            }
            Event::EvaluationClosed | Event::Stop(_) => true,
            Event::ReleaseProgress
            | Event::GapConfirmed
            | Event::EvidenceReady
            | Event::ReleaseApproved
            | Event::RerunConfirmed => observing.is_none(),
            _ => observing.is_some(),
        },
        "改进回执缺少对应执行或已有执行仍在进行",
    )?;
    let limit = request.data["policy"]["max_attempts"]
        .as_u64()
        .ok_or_else(|| err("storage", "改进请求缺少预算"))?;
    // A long evaluation may finish after its grant expires. Re-observe under the same policy.
    if !matches!(event, Event::Stop(_))
        && request.data["policy"]["matching"]["expires_at"]
            .as_u64()
            .is_some_and(|until| now() >= until)
    {
        return Err(err("revision_conflict", "改进委托已到期"));
    }
    let next = current.transition(
        event,
        effective_policy_revision(&request.data, policy),
        limit,
    )?;
    if matches!(event, Event::Rejected | Event::Transferred) {
        if next.status == ImprovementStatus::Pending {
            // A retry cannot consume a receipt belonging to the previous attempt.
            for field in [
                "proposal_execution_id",
                "proposal_output",
                "candidate",
                "candidate_ref",
                "candidate_digest",
                "candidate_agent_ref",
                "candidate_workflow_ref",
                "baseline_verification",
                "verification",
            ] {
                data.as_object_mut().expect("request").remove(field);
            }
        } else {
            data["outcome"] = json!("rejected");
        }
    }
    project_state(&mut data, &next);
    data["last_command_id"] = json!(command);
    let mut updated = request.clone();
    update_record(&mut updated, data);
    Ok(updated)
}

/// Whoever reported the trouble hears what became of it, otherwise whoever proposed the change.
fn feedback_recipient(request: &Value) -> Option<&str> {
    request["origin"]["manager"]["agent_ref"]
        .as_str()
        .or_else(|| request["policy"]["proposer_ref"].as_str())
}

impl Engine {
    /// Why the stage a request on the platform's source has reached cannot start yet: the
    /// proposal, or the feedback on a delivered repair.
    pub(super) fn stage_wait(&self, request: &Value) -> Result<Option<Value>> {
        let policy = &request["policy"];
        if !policy["platform"].is_object() || policy["diagnosis"].is_object() {
            return Ok(None);
        }
        let workflow = match request["status"].as_str() {
            Some("pending") => "proposal_workflow_ref",
            Some("notifying") if request[Run::Feedback.field()].is_null() => {
                "feedback_workflow_ref"
            }
            _ => return Ok(None),
        };
        let agent = if workflow == "feedback_workflow_ref" {
            feedback_recipient(request)
        } else {
            policy["proposer_ref"].as_str()
        }
        .ok_or_else(|| err("storage", "改进请求缺少执行 Agent"))?;
        let snapshot = self.store.configuration_snapshot()?;
        match self.agent_wait(&snapshot.state, agent, &text(policy, workflow)?) {
            // A configuration that is gone is no wait: starting the stage reports it.
            Err(error) if !error.retryable_conflict() => Ok(None),
            result => result,
        }
    }

    fn grant_ended(&self, project: &str, request: &Value) -> Result<bool> {
        let key = policy_key(project, &text(request, "policy_id")?);
        let policy = one(self.store.as_ref(), "governance", &key)?;
        let frozen = ImprovementPolicy::deserialize(&request["policy"])
            .map_err(|error| err("storage", error.to_string()))?;
        Ok(
            request["policy_revision"] != effective_policy_revision(request, &policy)
                || frozen.matching.expired(now()),
        )
    }

    pub(crate) fn drive_workflow_improvements(&self) -> Result<()> {
        let Some(project) = self.store.project_id() else {
            return Ok(());
        };
        for phase in ImprovementStatus::ACTIVE {
            let tag = json!(phase);
            let mut next = None;
            for row in self.pending_runtime_records(REQUEST, tag.as_str().expect("status"))? {
                // One that waits for a login must not hold up those behind it. A grant that
                // ended meanwhile ends the request, login or not.
                if !matches!(
                    phase,
                    ImprovementStatus::Pending | ImprovementStatus::Notifying
                ) || {
                    let data = restored(self, &row)?.data;
                    self.grant_ended(&project, &data)? || self.stage_wait(&data)?.is_none()
                } {
                    next = Some(row);
                    break;
                }
            }
            let Some(row) = next else { continue };
            let request = restored(self, &row)?;
            require(
                request.scope == Scope::project(&project),
                "改进请求不属于当前项目",
            )?;
            let key = policy_key(&project, &text(&request.data, "policy_id")?);
            let policy_row = one(self.store.as_ref(), "governance", &key)?;
            let policy = ImprovementPolicy::deserialize(&request.data["policy"])
                .map_err(|error| err("storage", error.to_string()))?;
            let iteration = Iteration {
                engine: self,
                row,
                request,
                policy_row,
                policy,
            };
            if let Err(error) = iteration.advance(phase)
                && !error.retryable_conflict()
                && !matches!(
                    error.code.as_str(),
                    "storage_busy"
                        | "resource_pending"
                        | "material_seal_unresolved"
                        | "session_busy"
                )
            {
                iteration.finish_blocked(
                    if error.code == "improvement_budget_exhausted" {
                        Reason::BudgetExhausted
                    } else {
                        Reason::InvalidEvidence
                    },
                    &format!("{} · {}", error.code, error.message),
                    ReadSet::default(),
                )?;
            }
        }
        Ok(())
    }
}

impl Iteration<'_> {
    fn project(&self) -> Result<&str> {
        self.request
            .scope
            .project_id()
            .ok_or_else(|| err("storage", "迭代缺少项目"))
    }

    fn advance(&self, phase: ImprovementStatus) -> Result<()> {
        use ImprovementStatus::*;
        if self.request.data["policy_revision"]
            != effective_policy_revision(&self.request.data, &self.policy_row)
        {
            return self.finish_blocked(
                Reason::PolicyChanged,
                "项目改进策略已经变化",
                ReadSet::default(),
            );
        }
        if self.policy.matching.expired(now()) {
            return self.finish_blocked(
                Reason::PolicyExpired,
                "改进委托已到期",
                ReadSet::default(),
            );
        }
        if let Some(grant) = &self.policy.diagnosis {
            return self.diagnose(grant, phase);
        }
        match phase {
            Pending => self.engine.start_improvement_proposal(
                self.row.clone(),
                self.request.clone(),
                self.policy_row.clone(),
                self.policy.clone(),
            ),
            Proposing => self.receive_proposal(),
            Delivering => self.drive_platform_delivery(),
            AwaitingDeliveryRecovery => self.observe_platform_delivery_recovery(),
            AwaitingRelease | AwaitingDecision => Ok(()),
            Verifying if self.policy.release().is_some() => self.evaluate_for_adoption(),
            Verifying => self.verify_candidate(false),
            Using => self.verify_candidate(true),
            Notifying => self.receive_feedback(),
            Finished | Blocked => Ok(()),
        }
    }

    /// The request's stored facts as the typed view (see `ImprovementRequestData`).
    fn facts(&self) -> Result<ImprovementRequestData> {
        ImprovementRequestData::read(&self.request.data)
    }

    fn run(&self, slot: Run) -> Result<Option<WorkflowHeaderFacts>> {
        let facts = self.facts()?;
        let Some(id) = facts.execution_of(slot) else {
            return Ok(None);
        };
        WorkflowHeaderFacts::read(self.engine, id).map(Some)
    }

    fn source_output(
        &self,
        run: &WorkflowHeaderFacts,
        step_key: &str,
        port: &str,
        pointer: &str,
    ) -> Result<(Value, ReadSet, Value)> {
        let step = run
            .instance
            .steps
            .iter()
            .find(|step| {
                step.step == step_key
                    && step.status == StepExecutionStatus::Completed
                    && step.outputs.contains_key(port)
            })
            .ok_or_else(|| err("output_missing", format!("缺少正式产物 {step_key}/{port}")))?;
        let output = &step.outputs[port];
        let (row, value, mut reads) = self.engine.workflow_material_source(
            self.project()?,
            &run.instance.root_instance_id,
            output,
            pointer,
        )?;
        require(
            row.data["execution_id"] == step.id && row.r#type == "workflow_output",
            "产物与指定执行不符",
        )?;
        let mut receipt = json!({"output_id":output,"execution_id":step.id,
            "digest":configuration_hash(&value),"session_id":step.session_id,"turn_id":step.turn_id,
            "agent_revision_id":step.agent_revision_id});
        if let Some(id) = &step.session_id
            && step.agent_revision_id.is_some()
        {
            let session_row = one(self.engine.store.as_ref(), "session", id)?;
            let session: Session = serde_json::from_value(
                self.engine.store.restore_runtime_value(
                    session_row
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "提案原会话缺失"))?,
                )?,
            )
            .map_err(|error| err("storage", error.to_string()))?;
            let runtime = session
                .runtime_binding
                .as_ref()
                .and_then(|binding| binding.agent_configuration.as_ref())
                .ok_or_else(|| err("storage", "提案原会话缺少冻结运行参数"))?;
            require(
                step.agent_revision_id.as_deref() == Some(&runtime.agent_revision_id),
                "提案产物与模型会话不一致",
            )?;
            let binding = session.runtime_binding.as_ref().expect("bound agent");
            let catalog = self.engine.store.configuration_snapshot()?;
            let identity = evaluation::identity(
                &catalog.state,
                &runtime.model_revision_id,
                &runtime.harness_revision_id,
            )?;
            require(
                identity["model"] == binding.model
                    && identity["provider"] == runtime.model_provider
                    && session.agent == runtime.agent_revision_id
                    && session.project_id.as_deref() == Some(self.project()?),
                "实际运行模型或服务来源与冻结修订不符",
            )?;
            receipt["model_identity"] = identity;
            receipt["read_only"] = json!(
                binding.tool_policy == ToolPolicy::ReadOnly && binding.writable_paths.is_empty()
            );
            receipt["environment_digest"] = json!(configuration_hash(&(
                &binding.installation,
                &binding.permissions,
                &binding.adapter_version,
                &runtime.model_parameters
            )));
            receipt["model_ref"] = json!(runtime.model_revision_id);
            receipt["harness_ref"] = json!(runtime.harness_revision_id);
            receipt["tool_refs"] = json!(runtime.tool_revisions);
            receipt["native_session"] = json!(session.external_session);
            reads = reads.merge([version(&session_row)])?;
        }
        Ok((value, reads, receipt))
    }

    fn structural_preview(
        &self,
        grant: &StructuralGrant,
        base: &ConfigurationRecord,
        content: &Value,
    ) -> Result<(WorkflowDefinition, Value)> {
        let proposal: StructuralProposal = serde_json::from_value(content.clone())
            .map_err(|e| err("invalid_output", e.to_string()))?;
        let mut before: WorkflowDefinition = base.decode()?;
        let (after, summary) = grant.preview(
            &before,
            &base.id,
            &configuration_hash(&self.request.data["origin"]),
            &proposal,
        )?;
        if self.policy.handoff_sampling() {
            // The domain preview canonicalizes stage and step identities on
            // import. Compare both sides in that same representation.
            before.assign_node_ids(&base.id);
            let (old, _, _) = self.policy.consumer(&before)?;
            let (new, _, _) = self.policy.consumer(&after)?;
            let allowed = &self.request.data["origin"]["contract"]["schema"]["properties"];
            require(
                devdesk_domain::appended_arguments(&old.executor, &new.executor).is_some_and(
                    |extra| {
                        !extra.is_empty() && extra.iter().all(|(k, _)| allowed.get(*k).is_some())
                    },
                ),
                "交接改进仅可补充现有工具声明的引用参数",
            )?;
            before
                .steps
                .iter_mut()
                .find(|s| s.key == self.policy.failure_step)
                .expect("validated consumer")
                .executor = new.executor.clone();
            require(before == after, "交接改进不得修改其他步骤、依赖或权限")?;
        }
        Ok((after, summary))
    }

    fn verify_proposer(&self, output: &Value) -> Result<()> {
        let snapshot = self.engine.store.configuration_snapshot()?;
        let expected = self.policy.proposal_binding(&snapshot.state)?;
        require(
            output["model_ref"] == expected.model_ref
                && output["harness_ref"] == expected.harness_ref,
            "改进实际运行组合与冻结 Model、Harness 不匹配",
        )?;
        if self.policy.personal().is_some() {
            require(output["read_only"] == true, "个人提案及签收仅允许只读运行")?;
        }
        Ok(())
    }

    fn receive_proposal(&self) -> Result<()> {
        let run = self
            .run(Run::Proposal)?
            .ok_or_else(|| err("storage", "提案缺少运行引用"))?;
        if run.instance.status != StepExecutionStatus::Completed {
            return self.await_run(&run, "提案流程中止");
        }
        require(
            run.instance.workflow_ref == self.policy.proposal_workflow_ref,
            "提案流程修订不符",
        )?;
        let (content, reads, output) = self.source_output(&run, "propose", "candidate", "")?;
        require(
            output["agent_revision_id"] == self.policy.proposer_ref,
            "提案并非原授权 Agent 的产物",
        )?;
        self.verify_proposer(&output)?;
        if let Some(settled) = content["no_change"].as_str() {
            let mut next = self.request.data.clone();
            next["reason"] = json!(settled);
            next["candidate"] = content.clone();
            next["proposal_output"] = output;
            return self.save(
                Event::Stop(Reason::ExistingCapability),
                next,
                reads.merge(run_guards(&run))?,
            );
        }
        if let Some(target) = &self.policy.platform {
            let (registration, registration_reads, registration_output) =
                self.source_output(&run, "register", "result", "")?;
            let registered = target.registered_work(&registration)?;
            require(
                registered["project"] == self.project()?,
                "改进立项不属于当前项目",
            )?;
            let mut next = self.request.data.clone();
            next["candidate"] = content;
            next["proposal_output"] = output;
            next["delivery_work"] = registered;
            next["registration_receipt"] = registration_output;
            return self.save(
                Event::Registered,
                next,
                reads
                    .merge(run_guards(&run))?
                    .merge(registration_reads.versions().iter().cloned())?,
            );
        }
        let before = self.engine.store.configuration_snapshot()?;
        let scope = self.request.scope.clone();
        let identity = format!(
            "workflow-improvement-{}",
            &configuration_hash(&(&self.request.id, self.request.data["attempt"].as_u64()))[..32]
        );
        let mut impact = None;
        let sources = (|| {
            if let Some(target) = &self.policy.skill {
                if let Some(method) =
                    self.engine
                        .imported_method(&before.state, self.project()?, &self.policy)?
                {
                    require(
                        content["body"] == method["body"]
                            && content["applies_when"] == method["applies_when"],
                        "共享候选与发布的确切版本不同",
                    )?;
                }
                let sources = target.candidate(
                    &before.state,
                    &scope,
                    self.policy.skill_agent(),
                    content.clone(),
                    &identity,
                )?;
                return Ok((
                    sources.operations,
                    sources.skill_ref,
                    Some(sources.agent_ref),
                    sources.digest,
                ));
            }
            let current = adoption::current(&before.state, self.project()?)?;
            let effective = adoption::effective(&before.state, current, &self.policy.baseline_ref)?;
            let base = reference(&effective, &self.policy.baseline_ref, "workflow", &scope)?;
            let mut revised: WorkflowDefinition = if let Some(grant) = &self.policy.structure {
                let (doc, summary) = self.structural_preview(grant, base, &content)?;
                impact = Some(summary);
                doc
            } else {
                let candidate: Candidate = serde_json::from_value(content.clone())
                    .map_err(|e| err("invalid_output", e.to_string()))?;
                serde_json::from_value(candidate.apply(&self.policy, base)?)
                    .map_err(|e| err("invalid_output", e.to_string()))?
            };
            revised.assign_node_ids(&base.id);
            let data = json!(revised);
            let digest = configuration_hash(&data);
            let source = SourceDefinition {
                r#type: "workflow".into(),
                identity,
                revision: 1,
                name: base.name.clone(),
                scope,
                refs: base.refs.clone(),
                data,
            };
            let reference = source_reference(&source.identity, source.revision)?;
            Ok::<_, Error>((
                vec![ConfigurationOperation::Create { source }],
                reference,
                None,
                digest,
            ))
        })();
        let (mut operations, candidate_ref, candidate_agent_ref, digest) = match sources {
            Ok(sources) => sources,
            Err(error) => {
                return self.reject(
                    json!({"reason":error.message,"proposal":output}),
                    reads.merge(run_guards(&run))?,
                );
            }
        };
        if self.request.data["rounds"]
            .as_array()
            .is_some_and(|rounds| {
                rounds
                    .iter()
                    .any(|round| round["candidate_digest"] == digest)
            })
        {
            return self.reject(
                json!({"reason":"候选重复了已经拒绝的修订","proposal":output}),
                reads.merge(run_guards(&run))?,
            );
        }
        let mut next = self.request.data.clone();
        next["candidate"] = content;
        next["candidate_ref"] = json!(candidate_ref);
        if let Some(summary) = impact {
            next["structural_impact"] = summary;
        }
        if let Some(agent) = candidate_agent_ref {
            next["candidate_agent_ref"] = json!(agent);
            if let Some(workflow) = self.skill_workflow(&before.state, &candidate_ref)? {
                next["candidate_workflow_ref"] =
                    json!(source_reference(&workflow.identity, workflow.revision)?);
                operations.push(ConfigurationOperation::Create { source: workflow });
            }
        }
        next["baseline_verification"] = json!([]);
        next["candidate_digest"] = json!(digest);
        next["proposal_output"] = output;
        next["verification"] = json!([]);
        self.publish_configuration(
            &before,
            next,
            operations,
            reads.merge(run_guards(&run))?,
            None,
        )
    }

    fn drive_platform_delivery(&self) -> Result<()> {
        let target = self
            .policy
            .platform
            .as_ref()
            .ok_or_else(|| err("storage", "改进请求缺少平台交付目标"))?;
        let project = self.project()?;
        let work = text(&self.request.data["delivery_work"], "id")?;
        let Some(run) = self.run(Run::Delivery)? else {
            let catalog = self.engine.store.configuration_snapshot()?;
            let selected = crate::standards::project_configuration(&catalog.state, project)
                .ok_or_else(|| err("configuration_required", "缺少冻结的项目配置"))?;
            require(
                self.policy.selection_ref.as_deref() == Some(selected.id.as_str()),
                "项目选择已改变，请重新授权平台交付",
            )?;
            if let Some(link) = self.request.data.get("delivery_planning") {
                let controller = one(
                    self.engine.store.as_ref(),
                    "governance",
                    &text(link, "controller_id")?,
                )?;
                let row = restored(self.engine, &controller)?;
                // A plan that stopped for a person waits as long as that person needs. Its own
                // deadline keeps it from starting and is renewed when it is resumed.
                if row.data["planning"]["request_id"] != link["request_id"]
                    || matches!(
                        row.data["status"].as_str(),
                        Some("cancelled" | "stopped" | "completed" | "closed")
                    )
                {
                    return self.finish_blocked(
                        Reason::ExecutionFailed,
                        "交付规划已取消或结束，请核对原工作项",
                        ReadSet::new(vec![version(&controller)])?,
                    );
                }
                return Ok(());
            }
            let binding = target.binding(self.engine, project)?;
            let owner =
                crate::work_owners::WorkOwnerFacts::read(self.engine.store.as_ref(), &work)?;
            let command = Command {
                command_id: command_id(&self.request, Event::Launch(Run::Delivery)),
                target: Some(work),
                expected_revision: Some(owner.owner.revision),
                payload: json!({
                    "workflow_ref":target.delivery_workflow_ref,
                    "orchestration":selected.data["orchestration"],
                    "role_runtime_bindings":selected.data["role_runtime_bindings"],
                    "role_agent_bindings":selected.data["role_agent_bindings"],
                }),
            };
            self.engine.start_platform_improvement_delivery(
                &command,
                ImprovementLaunch {
                    selected: self.row.clone(),
                    policy: self.policy_row.clone(),
                    request: self.request.clone(),
                    workflow_ref: target.delivery_workflow_ref.clone(),
                    run: Run::Delivery,
                },
                &binding,
            )?;
            return Ok(());
        };
        if run.instance.status == StepExecutionStatus::Failed {
            let mut next = self.request.data.clone();
            next["reason"] = json!("等待原交付流程按正常机制恢复");
            return self.save(
                Event::Interrupted,
                next,
                ReadSet::new(run_guards(&run).to_vec())?,
            );
        }
        if run.instance.status != StepExecutionStatus::Completed {
            return self.await_run(&run, "平台交付流程已取消");
        }
        let planning = &self.request.data["delivery_planning"];
        let mut guards = run_guards(&run).to_vec();
        if planning.is_object() {
            let proof = one(
                self.engine.store.as_ref(),
                "governance",
                &format!("workflow-plan-admission:{}", run.record.id),
            )?;
            let admission = restored(self.engine, &proof)?;
            require(
                admission.immutable
                    && admission.r#type == "workflow_plan_admission"
                    && admission.definition_id == run.record.id
                    && admission.scope == self.request.scope
                    && admission.data["request"]["request_digest"] == planning["request_digest"]
                    && admission.data["request"]["instance_id"] == run.record.id
                    && admission.data["request"]["workflow_ref"] == run.instance.workflow_ref
                    && planning["instance_id"] == run.record.id
                    && planning["baseline_ref"] == target.delivery_workflow_ref
                    && run.record.refs["improvement_request"] == self.request.id,
                "动态交付缺少原始规划接纳凭据",
            )?;
            guards.push(version(&proof));
            // The merge can finish while the manager is still using its last
            // turn. Freeze usage only after the original controller closes.
            let controller = one(
                self.engine.store.as_ref(),
                "governance",
                &text(planning, "controller_id")?,
            )?;
            let manager = restored(self.engine, &controller)?;
            require(
                manager.r#type == "workflow_controller"
                    && manager.scope == self.request.scope
                    && manager.data["root_instance_id"] == run.record.id,
                "交付主管与原规划不符",
            )?;
            if manager.data["status"] != "closed" {
                return Ok(());
            }
            guards.push(version(&controller));
        }
        require(
            (planning.is_object() || run.instance.workflow_ref == target.delivery_workflow_ref)
                && run.instance.owner_id == work,
            "交付回执与冻结工作不一致",
        )?;
        let source = run
            .instance
            .plan
            .document
            .outputs
            .get("result")
            .ok_or_else(|| err("output_missing", "平台交付缺少正式结果"))?;
        let (result, reads, output) =
            self.source_output(&run, &source.step, &source.port, &source.pointer)?;
        let mut next = self.request.data.clone();
        next["delivery_receipt"] = json!({
            "work":next["delivery_work"],"workflow_ref":target.delivery_workflow_ref,
            "registration":next["registration_receipt"],"delivery":output,"result":result,
        });
        if planning.is_object() {
            next["delivery_receipt"]["planning"] = planning.clone();
            next["delivery_receipt"]["actual_workflow_ref"] = json!(run.instance.workflow_ref);
            next["delivery_receipt"]["plan_revision_id"] =
                json!(run.instance.active_plan_revision_id);
        }
        next["outcome"] = json!("delivered");
        let reads = reads.merge(guards)?;
        if self.policy.release().is_some() {
            next["release"]["delivery_digest"] =
                json!(configuration_hash(&next["delivery_receipt"]));
            release::arm(&mut next, &self.request.id, "build");
            return self.save(Event::ReleaseRequired, next, reads);
        }
        self.save(Event::Delivered, next, reads)
    }

    fn observe_platform_delivery_recovery(&self) -> Result<()> {
        let run = self
            .run(Run::Delivery)?
            .ok_or_else(|| err("storage", "缺少待恢复的平台交付流程"))?;
        if run.instance.status == StepExecutionStatus::Cancelled {
            return self.await_run(&run, "平台交付流程已取消");
        }
        if run.instance.status == StepExecutionStatus::Failed {
            return Ok(());
        }
        let mut next = self.request.data.clone();
        next["reason"] = Value::Null;
        self.save(
            Event::Recovered,
            next,
            ReadSet::new(run_guards(&run).to_vec())?,
        )
    }

    fn skill_workflow(
        &self,
        state: &ProjectState,
        candidate: &str,
    ) -> Result<Option<SourceDefinition>> {
        let target = self.policy.skill.as_ref().expect("Skill candidate");
        let selection =
            state.configuration(self.policy.selection_ref.as_deref().unwrap_or_default())?;
        let catalog = adoption::effective(state, selection, &self.policy.baseline_ref)?;
        let base = catalog.configuration(&self.policy.baseline_ref)?;
        let role = catalog
            .resolve_agent(self.policy.skill_agent())?
            .role_ref
            .ok_or_else(|| err("configuration_required", "待改进 Agent 缺少 Role"))?;
        target.workflow(base, &role, candidate, &self.request.scope)
    }

    fn handoff_trial(
        &self,
        case: &ImprovementVerificationCase,
        subject: &str,
        ordinal: usize,
        slot: Run,
    ) -> Result<()> {
        let field = slot.field();
        let mut next = self.request.data.clone();
        let rule = self
            .policy
            .evaluation
            .as_ref()
            .ok_or_else(|| err("configuration_required", "交接验证缺少配对评价"))?;
        if next[field].is_null() {
            let (receipt, mut reads) = handoff::replay(
                self.engine,
                &self.request,
                &self.policy,
                case,
                subject,
                ordinal,
            )?;
            let mut changes = vec![];
            if slot != Run::Recheck && ordinal.is_multiple_of(2 * rule.repetitions) {
                let key = exposure_key(&self.request.scope, case);
                let stored = one(self.engine.store.as_ref(), "governance", &key)?;
                reads = reads.merge([version(&stored)])?;
                if stored.revision == 0 && stored.value.is_none() {
                    let mut marker = record(
                        "improvement_exposed",
                        self.request.id.clone(),
                        self.request.scope.clone(),
                        "已评价交接输入".into(),
                        1,
                        None,
                        json!({"input_digest":configuration_hash(&case.inputs),"case_digest":configuration_hash(case),"run_id":receipt["run_id"]}),
                        true,
                    );
                    marker.id = key;
                    changes.push(ResourceChange {
                        resource: stored.resource,
                        value: self.engine.store.encode_runtime_record(&marker)?,
                    });
                } else {
                    require(
                        case.class != Some(EvaluationClass::Holdout),
                        "交接留出输入已暴露",
                    )?;
                }
            }
            next[field] = receipt["run_id"].clone();
            next["handoff_trial"] = receipt;
            return self.commit(Event::Launch(slot), next, reads, changes);
        }
        let mut receipt = next["handoff_trial"].take();
        require(
            receipt["run_id"] == next[field]
                && receipt["workflow_ref"] == subject
                && receipt["measurement"]["ordinal"] == ordinal
                && receipt["measurement"]["task_digest"] == configuration_hash(case),
            "交接评价缺少本次隔离验证记录",
        )?;
        if slot == Run::Recheck {
            let passed = recheck_matches(&next, &receipt, rule);
            receipt["passed"] = json!(passed);
            receipt["selection_id"] = next["adoption"]["selection_id"].clone();
            next["recheck_receipt"] = receipt;
            if !passed {
                next["outcome"] = json!("adopted_use_failed");
                return self.save(Event::Used, next, ReadSet::default());
            }
            return self.save(Event::Rechecked, next, ReadSet::default());
        }
        next[if slot == Run::Baseline {
            "baseline_verification"
        } else {
            "verification"
        }]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少交接评价记录"))?
        .push(receipt);
        next[field] = Value::Null;
        self.save(Event::CaseChecked, next, ReadSet::default())
    }

    fn verify_candidate(&self, adopted_use: bool) -> Result<()> {
        let candidate = text(&self.request.data, "candidate_ref")?;
        let skill = self.policy.skill.as_ref();
        let count = |name: &str| self.request.data[name].as_array().map_or(0, Vec::len);
        let ordinal = count("verification") + count("baseline_verification");
        let recheck = adopted_use && recheck_pending(&self.request.data);
        let (index, baseline) = if adopted_use {
            (0, false)
        } else if let Some(plan) = &self.policy.evaluation {
            plan.slot(ordinal)
        } else if skill.is_some()
            && count("baseline_verification") < self.policy.verification_cases.len()
        {
            (count("baseline_verification"), true)
        } else {
            (count("verification"), false)
        };
        let probe = skill.and_then(|target| target.evaluation_workflow_ref.as_deref());
        let ordinary_use = adopted_use
            && !recheck
            && (probe.is_some() || self.request.data["adoption"]["observe_work"] == true);
        let (workflow, agent): (&str, _) = if skill.is_some() {
            (
                probe
                    .filter(|_| !adopted_use || recheck)
                    .or_else(|| {
                        self.request.data["candidate_workflow_ref"]
                            .as_str()
                            .filter(|_| !baseline)
                    })
                    .unwrap_or(&self.policy.baseline_ref),
                Some(if baseline {
                    self.policy.skill_agent().to_owned()
                } else {
                    text(&self.request.data, "candidate_agent_ref")?
                }),
            )
        } else if baseline {
            (&self.policy.baseline_ref, None)
        } else {
            (&candidate, None)
        };
        let Some(case) = self.policy.verification_cases.get(index) else {
            return self.evaluate_for_adoption();
        };
        let slot = if recheck {
            require(
                (probe.is_some() || self.policy.handoff_sampling())
                    && self.policy.evaluation.is_some(),
                "原例复验缺少隔离流程或评价计划",
            )?;
            Run::Recheck
        } else if adopted_use {
            Run::Use
        } else if baseline {
            Run::Baseline
        } else {
            Run::Verification
        };
        if self.policy.handoff_sampling() && slot != Run::Use {
            return self.handoff_trial(case, workflow, ordinal, slot);
        }
        let field = slot.field();
        let Some(run) = self.run(slot)? else {
            if ordinary_use {
                return Ok(());
            }
            return self.launch(workflow, case.inputs.clone(), None, slot, agent.as_deref());
        };
        let rejection = if baseline {
            self.baseline_rejection(&run, case)
        } else {
            None
        };
        if run.instance.status != StepExecutionStatus::Completed && rejection.is_none() {
            return self.await_run(&run, "验收或采用后的执行中止");
        }
        require(
            run.instance.workflow_ref == workflow
                || (ordinary_use && sampling::sampled_workflow(&run) == workflow),
            "验收并未实际执行确切候选",
        )?;
        let mut reads = ReadSet::new(run_guards(&run).to_vec())?;
        let mut passed = true;
        if ordinary_use && skill.is_none() {
            let mut next = self.request.data.clone();
            let decision = text(&next, "use_decision_id")?;
            next["outcome"] = json!("accepted");
            next["use_receipt"] = json!({"run_id":run.record.id,"owner_id":run.instance.owner_id,
                "workflow_ref":workflow,"actual_workflow_ref":run.instance.workflow_ref,"plan_revision_id":run.instance.active_plan_revision_id,
                "work_configuration_ref":run.instance.plan.work_configuration_ref,
                "decision_id":decision});
            return self.save(Event::Used, next, reads);
        }
        let (mut runtime, mut test_evidence) = (Value::Null, Value::Null);
        if let (Some(skill), Some(agent)) = (skill, &agent) {
            match self.verify_skill_runtime(SkillRun {
                skill,
                agent,
                run: &run,
                workflow,
                candidate: &candidate,
                baseline,
                ordinary_use,
                reads,
                passed,
            })? {
                SkillVerdict::Settled => return Ok(()),
                SkillVerdict::Checked(checked) => {
                    reads = checked.reads;
                    passed = checked.passed;
                    runtime = checked.runtime;
                    test_evidence = checked.test_evidence;
                }
            }
        }
        let sources = rejection
            .and_then(|step| {
                run.instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|s| s.key == step.step)
            })
            .map(handoff_sources);
        let CheckedOutputs {
            passed,
            reads,
            observations,
            invalid_source,
        } = self.check_outputs(&run, case, sources.as_ref(), reads, passed)?;
        let mut receipt = json!({"case":case.key,"passed":passed,"workflow_ref":workflow,
            "run_id":run.record.id,"plan_revision_id":run.instance.active_plan_revision_id,
            "evaluator":"devdesk.workflow_outputs/v1","observations":observations});
        if let Some(step) = rejection {
            let Some(name) = invalid_source else {
                return self.await_run(&run, "原流程拒绝缺少可归因的上游失败回执");
            };
            receipt["rejection"] = json!({"execution_id":step.id,"step":step.step,"failure":step.failure,"argument":name});
        }
        if let Some(skill) = skill {
            receipt["skill_ref"] = json!(if baseline {
                &skill.skill_ref
            } else {
                &candidate
            });
            receipt["agent_output"] = runtime;
            if !test_evidence.is_null() {
                receipt["test_evidence"] = test_evidence;
            }
        }
        if recheck {
            let rule = self.policy.evaluation.as_ref().expect("paired recheck");
            self.sample(&run, case, &mut receipt, ordinal, rule)?;
            let passed = recheck_matches(&self.request.data, &receipt, rule);
            receipt["passed"] = json!(passed);
            receipt["selection_id"] = self.request.data["adoption"]["selection_id"].clone();
            let mut next = self.request.data.clone();
            next["recheck_receipt"] = receipt;
            if passed {
                return self.save(Event::Rechecked, next, reads);
            }
            next["outcome"] = json!("adopted_use_failed");
            if self.policy.adoption_mode_is_canary() {
                let rollback = self
                    .engine
                    .canary_rollback(self.project()?, &self.request.id)?;
                let reads = reads.merge(rollback.reads.versions().iter().cloned())?;
                return self.commit(Event::UseRolledBack, next, reads, rollback.changes);
            }
            return self.save(Event::Used, next, reads);
        }
        if adopted_use {
            let mut next = self.request.data.clone();
            next["outcome"] = json!(if passed {
                "accepted"
            } else {
                "adopted_use_failed"
            });
            next["use_receipt"] = receipt;
            if !passed && self.policy.adoption_mode_is_canary() {
                // The canary regressed in real use: return to the previous selection in the same
                // commit as the failure, so neither is ever saved without the other.
                let rollback = self
                    .engine
                    .canary_rollback(self.project()?, &self.request.id)?;
                let reads = reads.merge(rollback.reads.versions().iter().cloned())?;
                return self.commit(Event::UseRolledBack, next, reads, rollback.changes);
            }
            return self.save(Event::Used, next, reads);
        }
        if let Some(plan) = &self.policy.evaluation {
            self.sample(&run, case, &mut receipt, ordinal, plan)?;
        } else if baseline && Some(passed) != case.baseline_passes {
            let mut next = self.request.data.clone();
            next["outcome"] = json!("rejected");
            next["last_feedback"] =
                json!({"reason":"原方法未重现冻结的对照预期", "receipt":receipt});
            return self.save(Event::BaselineMismatch, next, reads);
        } else if !baseline && !passed {
            return self.reject(receipt, reads);
        }
        let mut next = self.request.data.clone();
        next[if baseline {
            "baseline_verification"
        } else {
            "verification"
        }]
        .as_array_mut()
        .expect("validated receipt array")
        .push(receipt);
        next[field] = Value::Null;
        if rejection.is_some() {
            // A failed root normally remains available for retry. This private
            // comparison is over: persist its negative observation and request
            // normal cancellation atomically. Never touch the original job.
            let mut value = run
                .header
                .value
                .clone()
                .ok_or_else(|| err("storage", "对照流程头缺失"))?;
            value["control_version"] = json!(run.instance.control_version + 1);
            value["cancel_requested"] = json!(true);
            return self.commit(
                Event::CaseChecked,
                next,
                reads,
                vec![ResourceChange {
                    resource: run.header.resource,
                    value,
                }],
            );
        }
        self.save(Event::CaseChecked, next, reads)
    }

    /// Skill-asset verification: the frozen agent, model/harness parity, exact skill
    /// pinning, ordinary-use acceptance and the formal failure-evidence receipt.
    fn verify_skill_runtime(&self, input: SkillRun<'_>) -> Result<SkillVerdict> {
        let SkillRun {
            skill,
            agent,
            run,
            workflow,
            candidate,
            baseline,
            ordinary_use,
            mut reads,
            mut passed,
        } = input;
        let mut test_evidence = Value::Null;
        let (_, guards, output) =
            self.source_output(run, &skill.evaluation_step, &skill.evaluation_port, "")?;
        require(
            output["agent_revision_id"] == *agent,
            "岗位验收使用了错误的 Agent 修订",
        )?;
        let catalog = self.engine.store.configuration_snapshot()?;
        let selected = catalog
            .state
            .configuration(self.policy.selection_ref.as_deref().unwrap_or_default())?;
        let role = catalog
            .state
            .resolve_agent(self.policy.skill_agent())?
            .role_ref
            .ok_or_else(|| err("configuration_required", "缺少改进角色"))?;
        let binding: Option<AgentRuntimeBinding> =
            serde_json::from_value(selected.data["role_runtime_bindings"][&role].clone())
                .map_err(|e| err("invalid_configuration", e.to_string()))?;
        let baseline_agent = catalog
            .state
            .resolve_agent_with_runtime(self.policy.skill_agent(), binding.as_ref())?;
        require(
            output["model_ref"] == baseline_agent.model_ref
                && output["harness_ref"] == baseline_agent.harness_ref,
            "新旧岗位方法须使用相同的 Model 和 Harness",
        )?;
        let runtime = output;
        reads = reads.merge(guards.versions().iter().cloned())?;
        let skill_ref: &str = if baseline {
            &skill.skill_ref
        } else {
            candidate
        };
        let definitions = &run.instance.plan.definitions;
        let frozen_capability = definitions
            .get(agent)
            .and_then(|row| row.refs.get("capability_ref"))
            .and_then(Value::as_str)
            .and_then(|reference| definitions.get(reference));
        require(
            frozen_capability
                .and_then(|row| row.refs.get("skills"))
                .and_then(Value::as_array)
                .is_some_and(|skills| {
                    if baseline && skill_ref == personal::EMPTY {
                        json!(skills) == json!(baseline_agent.skills)
                    } else {
                        skills.iter().any(|value| value == skill_ref)
                            && definitions.contains_key(skill_ref)
                    }
                }),
            "验收冻结的 Agent 未装载确切 Skill 修订",
        )?;
        if ordinary_use {
            require(
                self.request.data["use_decision_id"].is_string(),
                "实际岗位使用缺少接纳决定",
            )?;
            let tested = &self.request.data["verification"][0]["agent_output"];
            require(
                [
                    "model_ref",
                    "harness_ref",
                    "tool_refs",
                    "environment_digest",
                ]
                .iter()
                .all(|key| !tested[*key].is_null() && tested[*key] == runtime[*key]),
                "实际工作采用的运行环境与岗位验收不一致",
            )?;
            let mut next = self.request.data.clone();
            next["outcome"] = json!("accepted");
            next["use_receipt"] = json!({"run_id":run.record.id,"owner_id":run.instance.owner_id,
                "workflow_ref":workflow,"actual_workflow_ref":run.instance.workflow_ref,"plan_revision_id":run.instance.active_plan_revision_id,
                "work_configuration_ref":run.instance.plan.work_configuration_ref,"skill_ref":skill_ref,
                "decision_id":next["use_decision_id"], "agent_output":runtime});
            return self
                .save(Event::Used, next, reads)
                .map(|()| SkillVerdict::Settled);
        }
        if !skill.failure_evidence_step.is_empty() {
            let (output, guards, decision) = skill
                .observation(self.engine, run)?
                .ok_or_else(|| err("invalid_evidence", "方法验收缺少正式验证回执"))?;
            require(
                matches!(
                    decision.outcome,
                    EvaluationOutcome::Passed | EvaluationOutcome::Failed
                ),
                "方法验收环境异常或缺少可归因证据",
            )?;
            passed &= decision.outcome == EvaluationOutcome::Passed;
            reads = reads.merge(guards.versions().iter().cloned())?;
            test_evidence = json!(decision);
            test_evidence["output"] = output;
        }
        Ok(SkillVerdict::Checked(SkillChecked {
            runtime,
            test_evidence,
            passed,
            reads,
        }))
    }

    /// Judge every check of one verification case against the run's outputs. Returns the
    /// sealed observations and, for a rejection comparison, the handoff argument whose
    /// source check failed (so the failure can be attributed upstream).
    fn check_outputs<'a>(
        &self,
        run: &WorkflowHeaderFacts,
        case: &ImprovementVerificationCase,
        sources: Option<&BTreeMap<&'a str, &'a PortSource>>,
        mut reads: ReadSet,
        mut passed: bool,
    ) -> Result<CheckedOutputs<'a>> {
        let mut invalid_source = None;
        let mut observations = Vec::new();
        for check in &case.checks {
            check.validate()?;
            if check.op == CheckOp::StepCompletesWithout {
                // Judges the step itself: it must have completed, without the named failure.
                let code = check.equals.as_str().unwrap_or_default();
                let matched = run
                    .instance
                    .steps
                    .iter()
                    .filter(|s| s.step == check.step)
                    .all(|s| {
                        s.status == StepExecutionStatus::Completed
                            && s.failure.as_ref().is_none_or(|f| f.code != code)
                    })
                    && run.instance.steps.iter().any(|s| s.step == check.step);
                passed &= matched;
                observations.push(json!({"step":check.step,"op":"step_completes_without",
                    "matched":matched}));
                continue;
            }
            match self.source_output(run, &check.step, &check.port, &check.pointer) {
                Ok((value, guards, output)) => {
                    let matched = match check.judge_value(&value) {
                        Some(matched) => matched,
                        None => self
                            .engine
                            .tool_executor
                            .as_ref()
                            .ok_or_else(|| err("configuration_required", "缺少 Schema 校验器"))?
                            .validate_arguments(&check.equals, &value)
                            .is_ok(),
                    };
                    if !matched
                        && let Some(sources) = &sources
                        && let Some((name, _)) = sources.iter().find(|(_, source)| {
                            source.step == check.step
                                && source.port == check.port
                                && source.pointer == check.pointer
                        })
                    {
                        invalid_source = Some(*name);
                    }
                    reads = reads.merge(guards.versions().iter().cloned())?;
                    passed &= matched;
                    // Independent review needs the tested field, not only a port-level
                    // pass flag. Keep the case inputs and expected values sealed.
                    observations.push(json!({"output":output,"step":check.step,"port":check.port,
                        "pointer":check.pointer,"matched":matched}));
                }
                Err(error)
                    if error.code == "output_missing" && self.policy.evaluation.is_none() =>
                {
                    passed = false;
                    observations.push(json!({"step":check.step,"port":check.port,
                        "pointer":check.pointer,"matched":false,"reason":error.message}));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(CheckedOutputs {
            passed,
            reads,
            observations,
            invalid_source,
        })
    }

    fn adopt(&self) -> Result<()> {
        let project = self.project()?;
        let before = self.engine.store.configuration_snapshot()?;
        let current = crate::standards::project_configuration(&before.state, project)
            .ok_or_else(|| err("configuration_required", "项目没有采用基线"))?;
        if !adoption::unchanged_inputs(&before.state, &self.policy, current)? {
            return self.finish_blocked(
                Reason::SelectionChanged,
                "项目选择已改变，候选需要重新评价",
                ReadSet::new(vec![ResourceVersion {
                    resource: ResourceKey::new("catalog_clock", "configuration"),
                    revision: before.revision,
                }])?,
            );
        }
        self.verify_delegation()?;
        self.engine
            .imported_method(&before.state, project, &self.policy)?;
        let candidate = text(&self.request.data, "candidate_ref")?;
        if self.policy.skill.is_some() {
            self.engine
                .check_method_imports(std::slice::from_ref(&candidate))?;
        }
        let skill = self.policy.skill.as_ref();
        let source = reference(
            &before.state,
            &candidate,
            if skill.is_some() { "skill" } else { "workflow" },
            &self.request.scope,
        )?;
        require(
            self.facts()?.candidate_digest.as_deref()
                == Some(configuration_hash(&source.data).as_str()),
            "候选已变化",
        )?;
        let owner = crate::work_owners::WorkOwnerFacts::read(self.engine.store.as_ref(), project)?;
        let mut next = self.request.data.clone();
        let mut policy = self.policy.clone();

        if self.policy.skill.is_some() {
            self.plan_skill_adoption(&before.state, current, candidate, &mut next, &mut policy)?;
        } else {
            self.plan_workflow_adoption(
                &before.state,
                current,
                source,
                candidate,
                &mut next,
                &mut policy,
            )?;
        }
        if self.policy.structure.is_some() {
            next["adoption"]["impact_digest"] =
                json!(configuration_hash(&next["structural_impact"]));
        }
        if self.request.data["policy"]["delegation"]["recheck_original"] == true {
            next["adoption"]["recheck_original"] = json!(true);
        }
        next["adoption"]["verification_digest"] = json!(configuration_hash(&next["verification"]));
        next["adoption"]["approval_digest"] =
            json!(configuration_hash(&next["independent_review"]));
        let plan = adoption::prepare(
            &before,
            &self.request.id,
            &restored(self.engine, &self.policy_row)?,
            &next["adoption"],
            false,
        )?;
        if self.request.data["adoption_preview"] != plan.preview {
            let mut next = self.request.data.clone();
            next["adoption_preview"] = plan.preview;
            if let Some(previous) = next
                .as_object_mut()
                .expect("request")
                .remove("adoption_decision")
            {
                next["superseded_decision"] = previous;
            }
            return self.save(
                if policy.requires_human_decision() {
                    Event::DecisionRequested
                } else {
                    Event::AdoptionPrepared
                },
                next,
                owner.read_set.merge([ResourceVersion {
                    resource: ResourceKey::new("catalog_clock", "configuration"),
                    revision: before.revision,
                }])?,
            );
        }
        if policy.requires_human_decision() {
            let decision = &next["adoption_decision"];
            require(
                decision["decision"] == "accept"
                    && decision["preview_digest"] == plan.preview["preview_digest"]
                    && decision["candidate_digest"] == next["candidate_digest"]
                    && decision["policy_revision"] == self.policy_row.revision,
                "个人方法缺少匹配当前预演及候选的采用决定",
            )?;
            next["adoption"]["decision"] = decision.clone();
        }
        let selection = plan.selection;
        self.publish_configuration(
            &before,
            next,
            vec![ConfigurationOperation::SelectProject {
                project_id: project.into(),
                expected_revision: owner.owner.revision,
                selection,
            }],
            owner.read_set,
            Some(policy),
        )
    }

    /// Asset-specific adoption planning: a Skill swap on one role's agent (and, when the
    /// role workflow pins the Skill, the revised workflow). Fills `next["adoption"]`.
    fn plan_skill_adoption(
        &self,
        state: &ProjectState,
        current: &ConfigurationRecord,
        candidate: Id,
        next: &mut Value,
        policy: &mut ImprovementPolicy,
    ) -> Result<()> {
        self.policy
            .require_skill_binding(state, current, self.policy.skill_agent())?;
        let agent = text(&self.request.data, "candidate_agent_ref")?;
        let composition = state.resolve_agent(&agent)?;
        let role = composition
            .role_ref
            .ok_or_else(|| err("configuration_required", "Skill 候选未绑定 Role"))?;
        require(
            composition.skills.contains(&candidate),
            "采用的 Agent 未固定候选 Skill",
        )?;
        next["adoption"] = json!({"previous_skill_ref":self.policy.skill.as_ref().expect("Skill candidate").skill_ref,"skill_ref":candidate,
            "previous_agent_ref":self.policy.skill_agent(),"proposer_ref":self.policy.proposer_ref,"agent_ref":agent,"role_ref":role,
            "workflow_ref":self.policy.baseline_ref,"policy_revision":self.policy_row.revision,"candidate_digest":next["candidate_digest"]});

        if let Some(workflow) = self.skill_workflow(state, &candidate)? {
            let revised = text(&self.request.data, "candidate_workflow_ref")?;
            let frozen = reference(state, &revised, "workflow", &self.request.scope)?;
            require(
                frozen.id == source_reference(&workflow.identity, workflow.revision)?
                    && frozen.data == workflow.data
                    && frozen.refs == workflow.refs,
                "岗位流程只允许更新目标角色的必需 Skill 引用",
            )?;
            next["adoption"]["previous_workflow_ref"] = json!(policy.baseline_ref);
            next["adoption"]["workflow_ref"] = json!(revised);
            policy.baseline_ref = revised;
        }
        policy.switch_skill(agent, candidate);
        Ok(())
    }

    /// Asset-specific adoption planning: a workflow definition replacement bounded by the
    /// policy's editable fields or its reviewed structural grant.
    fn plan_workflow_adoption(
        &self,
        state: &ProjectState,
        current: &ConfigurationRecord,
        source: &ConfigurationRecord,
        candidate: Id,
        next: &mut Value,
        policy: &mut ImprovementPolicy,
    ) -> Result<()> {
        let effective = adoption::effective(state, current, &self.policy.baseline_ref)?;
        let baseline = effective.configuration(&self.policy.baseline_ref)?;
        let mut original: WorkflowDefinition = baseline.decode()?;
        original.assign_node_ids(&baseline.id);
        let mut revised: WorkflowDefinition = source.decode()?;
        revised.assign_node_ids(&source.id);
        let mut allowed = json!(original);
        let revised = json!(revised);
        require(
            allowed != revised && baseline.refs == source.refs,
            "候选未变更或改变了授权范围外的引用",
        )?;
        if let Some(grant) = &self.policy.structure {
            let (expected, summary) =
                self.structural_preview(grant, baseline, &next["candidate"])?;
            require(
                summary == next["structural_impact"]
                    && self.policy.evaluation.is_some()
                    && next["independent_review"]["receipt"]["approve"] == true,
                "结构预演已变化或未获得独立批准",
            )?;
            allowed = json!(expected);
        } else {
            for (path, choices) in &self.policy.editable_fields {
                if let Some(value) = revised.pointer(path)
                    && choices.contains(value)
                    && let Some(node) = allowed.pointer_mut(path)
                {
                    *node = value.clone();
                }
            }
        }
        require(
            allowed == revised,
            "候选包含授权范围外的步骤、引用或审核变更",
        )?;
        next["adoption"] = json!({"previous_workflow_ref":self.policy.baseline_ref,"workflow_ref":candidate,
            "policy_revision":self.policy_row.revision,"candidate_digest":next["candidate_digest"]});

        policy.baseline_ref = candidate;
        Ok(())
    }

    fn receive_feedback(&self) -> Result<()> {
        let recipient = feedback_recipient(&self.request.data).unwrap_or(&self.policy.proposer_ref);
        let Some(run) = self.run(Run::Feedback)? else {
            let data = &self.request.data;
            let mut delivery = data["delivery_receipt"].clone();
            if self.policy.release().is_some() {
                let facts = &data["release"];
                delivery["release"] = json!({"outcome":data["outcome"],"candidate":facts["candidate"],
                    "adoption":facts["adoption"],"rerun":facts["rerun"],"review":data["independent_review"],
                    "evaluation":data["evaluation_report"],"verification_digest":facts["verification_digest"]});
            }
            return self.launch(&self.policy.feedback_workflow_ref, BTreeMap::new(), Some(json!({
                "request_id":self.request.id, "outcome":if self.policy.release().is_some(){json!("delivered")}else{self.request.data["outcome"].clone()},
                "adoption":self.request.data["adoption"], "use_receipt":self.request.data["use_receipt"],
                "verification":if self.policy.evaluation.is_some(){self.request.data["evaluation_report"]["cases"].clone()}else{self.request.data["verification"].clone()}, "last_feedback":self.request.data["last_feedback"],
                "delivery_receipt":delivery,
            })), Run::Feedback, Some(recipient));
        };
        if run.instance.status != StepExecutionStatus::Completed {
            return self.await_run(&run, "反馈会话中止");
        }
        let (acknowledgement, reads, output) =
            self.source_output(&run, "acknowledge", "receipt", "")?;
        require(
            run.instance.workflow_ref == self.policy.feedback_workflow_ref
                && output["agent_revision_id"] == recipient,
            "反馈必须由本次请求指定的 Agent 接收",
        )?;
        require(
            acknowledgement["request_id"] == self.request.id,
            "反馈回执未绑定原改进请求",
        )?;
        if recipient == self.policy.proposer_ref && self.policy.skill.is_some() {
            self.verify_proposer(&output)?;
        }
        let mut next = self.request.data.clone();
        next["feedback_output"] = output;
        self.save(Event::Acknowledged, next, reads.merge(run_guards(&run))?)
    }

    fn launch(
        &self,
        workflow: &str,
        mut inputs: BTreeMap<String, Value>,
        feedback: Option<Value>,
        slot: Run,
        agent: Option<&str>,
    ) -> Result<()> {
        let project = self.project()?;
        let owner = crate::work_owners::WorkOwnerFacts::read(self.engine.store.as_ref(), project)?;
        let use_selection = slot == Run::Use;
        if use_selection
            && one(self.engine.store.as_ref(), "workflow_active_owner", project)?.revision != 0
        {
            return Ok(());
        }
        let mut payload = json!({});
        if !use_selection {
            if slot == Run::Recheck {
                payload["work_configuration_ref"] =
                    self.request.data["adoption"]["selection_id"].clone();
            } else if matches!(slot, Run::Baseline | Run::Verification) {
                payload["work_configuration_ref"] = json!(self.policy.selection_ref);
            }
            payload["workflow_ref"] = json!(workflow);
            payload["orchestration"] = json!({"mode":"rust"});
        } else {
            payload["work_configuration_ref"] =
                self.request.data["adoption"]["selection_id"].clone();
            payload["workflow_ref"] = json!(workflow);
            payload["standard_ref"] = self.request.data["adoption_preview"]["standard_ref"].clone();
        }
        if let Some(selected_agent) = agent {
            let catalog = self.engine.store.configuration_snapshot()?;
            let proposer = catalog.state.resolve_agent(selected_agent)?;
            let role = proposer
                .role_ref
                .ok_or_else(|| err("configuration_required", "反馈 Agent 缺少 Role"))?;
            if !use_selection {
                let selected = catalog.state.configuration(if slot == Run::Recheck {
                    self.request.data["adoption"]["selection_id"]
                        .as_str()
                        .ok_or_else(|| err("invalid_evidence", "复验缺少已采用的项目选择"))?
                } else {
                    self.policy.selection_ref.as_deref().unwrap_or_default()
                })?;
                if slot == Run::Recheck {
                    require(
                        selected.data["role_agent_bindings"][&role] == selected_agent
                            && adoption::current(&catalog.state, project)?.id == selected.id,
                        "复验必须使用当前采用的真实岗位",
                    )?;
                }
                let mut bindings = selected.data["role_agent_bindings"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                if slot == Run::Feedback && self.request.data["origin"]["manager"].is_object() {
                    let manager = &self.request.data["origin"]["manager"];
                    require(
                        manager["role_ref"] == role && self.policy.manager()["role_ref"] == role,
                        "反馈岗位与原主管不一致",
                    )?;
                    if !manager["runtime"].is_null() {
                        payload["role_runtime_bindings"] =
                            json!({role.clone(): manager["runtime"]});
                    }
                }
                bindings.insert(role, json!(selected_agent));
                payload["role_agent_bindings"] = json!(bindings);
                if feedback.is_some() && payload["role_runtime_bindings"].is_null() {
                    payload["role_runtime_bindings"] =
                        if slot == Run::Feedback && selected_agent == self.policy.proposer_ref {
                            self.policy.proposal_runtime(&catalog.state)?
                        } else {
                            json!({})
                        };
                }
            }
            if let Some(feedback) = feedback {
                inputs.insert("feedback".into(), feedback);
            }
        }
        payload["inputs"] = json!(inputs);
        let command = Command {
            command_id: command_id(&self.request, Event::Launch(slot)),
            target: Some(project.into()),
            expected_revision: Some(owner.owner.revision),
            payload,
        };
        self.engine.start_improvement_run(
            &command,
            ImprovementLaunch {
                selected: self.row.clone(),
                policy: self.policy_row.clone(),
                request: self.request.clone(),
                workflow_ref: workflow.into(),
                run: slot,
            },
        )?;
        Ok(())
    }

    /// Whether the Host itself still resumes a step of this run that was cut off.
    pub(super) fn restarting(&self, run: &WorkflowHeaderFacts) -> Result<bool> {
        if run.instance.plan.document.orchestrator_role_ref.is_some() {
            return Ok(false);
        }
        for step in &run.instance.steps {
            if matches!(
                step.status,
                StepExecutionStatus::Failed | StepExecutionStatus::NeedsReconciliation
            ) {
                let resources = run.step(self.engine, &step.id)?;
                let ready = self.engine.native_step_readiness(run, &resources)?;
                if ready["recovery"]["status"] == "in_flight"
                    || self.engine.rust_restart_ready(&resources, &ready)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn await_run(&self, run: &WorkflowHeaderFacts, reason: &str) -> Result<()> {
        if run.instance.status == StepExecutionStatus::Failed && self.restarting(run)? {
            return Ok(());
        }
        if matches!(
            run.instance.status,
            StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
        ) {
            let cause = if run.instance.status == StepExecutionStatus::Cancelled {
                Reason::Cancelled
            } else {
                Reason::ExecutionFailed
            };
            return self.finish_blocked(cause, reason, ReadSet::new(run_guards(run).to_vec())?);
        }
        Ok(())
    }

    fn reject(&self, receipt: Value, reads: ReadSet) -> Result<()> {
        let mut next = self.request.data.clone();
        let attempt = next["attempt"]
            .as_u64()
            .ok_or_else(|| err("storage", "缺少迭代轮次"))?;
        let history = json!({"attempt":attempt,"candidate_ref":next["candidate_ref"],"candidate_digest":next["candidate_digest"],
            "proposal_execution_id":next["proposal_execution_id"],"proposal_output":next["proposal_output"],
            "baseline_verification":next["baseline_verification"],"candidate_agent_ref":next["candidate_agent_ref"],
            "verification":next["verification"],"rejection":receipt});
        next["rounds"]
            .as_array_mut()
            .ok_or_else(|| err("storage", "缺少轮次历史"))?
            .push(history);
        next["last_feedback"] = receipt;
        next["verification_execution_id"] = Value::Null;
        self.save(Event::Rejected, next, reads)
    }

    fn finish_blocked(&self, cause: Reason, reason: &str, reads: ReadSet) -> Result<()> {
        let mut next = self.request.data.clone();
        next["reason"] = json!(reason);
        self.save(Event::Stop(cause), next, reads)
    }

    fn publish_configuration(
        &self,
        before: &ConfigurationCatalogSnapshot,
        mut next: Value,
        operations: Vec<ConfigurationOperation>,
        reads: ReadSet,
        updated_policy: Option<ImprovementPolicy>,
    ) -> Result<()> {
        let actor = WorkflowActor::Coordinator {
            source_id: self.request.id.clone(),
        };
        let (publication, outputs) =
            adoption::publication(self.engine, before, operations, &actor)?;
        let mut changes = publication.changes;
        let mut reads = reads;
        if updated_policy.is_none()
            && self.policy.personal().is_some()
            && let Some(classification) = self.engine.proposed_observations(
                &before.state,
                &self.request,
                &next["candidate"],
            )?
        {
            reads = reads.merge([ResourceVersion {
                resource: classification.resource.clone(),
                revision: 0,
            }])?;
            changes.push(classification);
        }
        if updated_policy.is_none()
            && let Some(target) = &self.policy.skill
        {
            let project = self.project()?;
            let origin = if let Some(digest) = self
                .policy
                .personal()
                .and_then(|m| m.import_digest.as_ref())
            {
                let subject = experience::subject(
                    self.engine,
                    &before.state,
                    project,
                    self.policy.skill_agent(),
                )?
                .ok_or_else(|| err("permission_denied", "共享方法身份已失效"))?;
                Some(json!({"digest":digest,"subject":subject,"request_id":self.request.id}))
            } else {
                // A later local rewrite remains dependent on the original grant.
                self.engine.import_origin(&target.skill_ref)?
            };
            if let Some(origin) = origin {
                let link =
                    adoption::fact(project, &text(&next, "candidate_ref")?, "import", origin);
                reads = reads.merge([ResourceVersion {
                    resource: link.resource.clone(),
                    revision: 0,
                }])?;
                changes.push(link);
            }
        }
        let event = if updated_policy.is_some() {
            Event::Adopted
        } else {
            Event::Published
        };
        if let Some(mut policy) = updated_policy {
            let output = outputs
                .first()
                .ok_or_else(|| err("storage", "项目采用缺少回执"))?;
            let selection_id = text(output, "id")?;
            let project = self.project()?;
            let current = crate::standards::project_configuration(&before.state, project)
                .ok_or_else(|| err("configuration_required", "项目没有采用基线"))?;
            require(
                configuration_hash(&crate::runtime_decisions::selected(&output["data"]))
                    == next["adoption_preview"]["selection_digest"],
                "自动采用超出了预演确认的项目范围",
            )?;
            next["adoption"]["previous_selection_id"] = json!(current.id);
            next["adoption"]["preview_digest"] = next["adoption_preview"]["preview_digest"].clone();
            let mut policy_record = restored(self.engine, &self.policy_row)?;
            let delegation = self
                .policy
                .delegation
                .as_ref()
                .ok_or_else(|| err("permission_denied", "自动采用缺少冻结委托"))?;
            require(
                delegation["project_id"] == project
                    && delegation["delegator"]["subject_id"].is_string()
                    && policy_record.definition_id == self.policy.policy_id
                    && next["adoption_preview"]["policy_id"] == self.policy.policy_id
                    && policy_record.data["delegation"] == *delegation,
                "自动采用的委托与当前策略不符",
            )?;
            if let Some(frozen) = delegation.get("peer_suggestion") {
                let (current, guards) = self.engine.peer_suggestion(project, &frozen["link"])?;
                require(current == *frozen, "建议已变化，须重新评价")?;
                reads = reads.merge(guards)?;
                next["adoption"]["peer_suggestion"] = frozen.clone();
                // A one-time recommendation cannot commandeer future grants.
                policy
                    .delegation
                    .as_mut()
                    .and_then(Value::as_object_mut)
                    .expect("local grant")
                    .remove("peer_suggestion");
            }
            // A dynamic plan belongs to its real owner. Never launch a new owner or
            // silently change schedulers in order to pass a first-use check.
            if policy.personal().is_some()
                || output["data"]["orchestration"]["mode"] == "agent-auto"
            {
                next["adoption"]["observe_work"] = json!(true);
            }
            next["adoption"]["selection_id"] = json!(selection_id);
            next["adoption"]["request_id"] = json!(self.request.id);
            next["adoption"]["policy_id"] = json!(policy_record.definition_id);
            next["adoption"]["delegation"] = json!(policy.delegation);
            next["adoption"]["actor"] = json!(actor);
            next["adoption"]["source_ref"] = next["adoption_preview"]["source_ref"].clone();
            next["adoption"]["previous_override"] =
                next["adoption_preview"]["previous_override"].clone();
            let fact = adoption::fact(
                project,
                &self.request.id,
                "adoption",
                next["adoption"].clone(),
            );
            reads = reads.merge([ResourceVersion {
                resource: fact.resource.clone(),
                revision: 0,
            }])?;
            changes.push(fact);
            if self.policy.personal().is_some()
                && let Some(lineage) = experience::lineage(
                    self.engine,
                    &before.state,
                    project,
                    self.policy.skill_agent(),
                    policy.skill_agent(),
                    &self.request.id,
                )?
            {
                reads = reads.merge([ResourceVersion {
                    resource: lineage.resource.clone(),
                    revision: 0,
                }])?;
                changes.push(lineage);
            }
            if let Some(method) = policy.skill.as_mut().and_then(|s| s.personal.as_mut()) {
                method.import_digest = None;
            }
            if policy_record.data["delegation"]["business_sampling"] == true {
                // The sealed examples belong only to the original request.
                policy.verification_cases.clear();
            }
            policy.selection_ref = Some(selection_id);
            update_record(&mut policy_record, json!(policy));
            changes.push(ResourceChange {
                resource: self.policy_row.resource.clone(),
                value: policy_record.to_storage(),
            });
        }
        self.commit(
            event,
            next,
            publication
                .read_set
                .merge(reads.versions().iter().cloned())?,
            changes,
        )
    }

    fn save(&self, event: Event, data: Value, reads: ReadSet) -> Result<()> {
        self.commit(event, data, reads, vec![])
    }

    fn commit(
        &self,
        event: Event,
        mut data: Value,
        mut reads: ReadSet,
        mut changes: Vec<ResourceChange>,
    ) -> Result<()> {
        if !matches!(event, Event::Interrupted | Event::Recovered) {
            self.engine.settle_improvement_run(
                &mut data,
                self.request.data["lifecycle"]["observed_execution_id"].as_str(),
            )?;
        }
        let command_id = command_id(&self.request, event);
        let next = transition(
            &self.request,
            &self.row,
            &self.policy_row,
            event,
            data,
            &command_id,
        )?;
        if event == Event::Acknowledged
            && self.policy.release().is_some()
            && next.data["release"]["rerun"].is_object()
        {
            let restore = release::restore_record(&next)?;
            let resource = ResourceKey::new("governance", &restore.id);
            reads = reads.merge([ResourceVersion {
                resource: resource.clone(),
                revision: 0,
            }])?;
            changes.push(ResourceChange {
                resource,
                value: restore.to_storage(),
            });
        }
        let fingerprint = configuration_hash(&(&command_id, &next.data));
        changes.push(ResourceChange {
            resource: self.row.resource.clone(),
            value: self.engine.store.encode_runtime_record(&next)?,
        });
        self.engine.store.commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: reads.merge([version(&self.row), version(&self.policy_row)])?,
            changes,
            result: json!({"id":next.id,"status":next.data["status"]}),
            time: now() as i64,
        })?;
        Ok(())
    }
}

fn run_guards(run: &WorkflowHeaderFacts) -> [ResourceVersion; 2] {
    [
        version(&run.header),
        ResourceVersion {
            resource: ResourceKey::new("governance", &run.record.id),
            revision: run.record.revision,
        },
    ]
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
