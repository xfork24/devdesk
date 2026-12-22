//! The workflow instances of one runtime switch: what each step allows, and the next plan
//! revision of the root and of every child workflow that still runs under it.
use crate::{
    concurrency::*,
    governance::record,
    material_commands::stable_object_id,
    platform_facts::one,
    runtime_adoption::role_refusal,
    runtime_targets::{
        RoleRuntime, SavedRuntime, compare, orchestrator_problem, plan_state, switched_plan,
    },
    workflow_change_preview::NativePreview,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::{BTreeMap, BTreeSet};

/// One workflow instance of the switch with its next plan.
pub(crate) struct Member {
    pub facts: WorkflowHeaderFacts,
    pub changed: bool,
    pub plan: ConfiguredWorkflowPlan,
    /// Steps that wait for the model being replaced.
    pub waits: Vec<Id>,
}
#[derive(Default)]
pub(crate) struct Assessment {
    pub members: Vec<Member>,
    pub roles: Vec<RoleRuntime>,
    pub refusals: Vec<Value>,
    pub waiting: Vec<Value>,
}
impl Assessment {
    pub fn changed(&self) -> bool {
        self.roles.iter().any(RoleRuntime::changed)
    }
    fn refuse(&mut self, refusal: Value) {
        if !self.refusals.contains(&refusal) {
            self.refusals.push(refusal);
        }
    }
    fn note(&mut self, role: RoleRuntime) {
        match self
            .roles
            .iter_mut()
            .find(|known| known.role_ref == role.role_ref)
        {
            None => self.roles.push(role),
            Some(known) if !known.changed() && role.changed() => *known = role,
            Some(_) => {}
        }
    }
}

/// The Agent of every role, including a manager that was opened by hand.
pub(crate) fn agents(
    instance: &ConfiguredWorkflowInstance,
    manager: Option<&WorkflowController>,
) -> BTreeMap<Id, Id> {
    let mut agents = instance.role_agent_bindings.clone();
    if let Some(manager) = manager {
        agents.insert(manager.role_ref.clone(), manager.agent_revision_id.clone());
    }
    agents
}

/// Whether a session still has a turn or a worker to stop.
pub(crate) fn session_busy(
    commit: &mut WorkflowCommit<'_>,
    session: Option<&str>,
) -> Result<bool> {
    let Some(session) = session else {
        return Ok(false);
    };
    let store = commit.engine.store.as_ref();
    let workers = one(store, "session_live_workers", session)?;
    let inputs = one(store, "session_input_state", session)?;
    commit.witness([version(&workers), version(&inputs)])?;
    let stopped = workers
        .value
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    let idle = inputs
        .value
        .as_ref()
        .is_some_and(|value| value["active"] == false);
    Ok(!stopped || !idle)
}

impl Engine {
    /// The root and every child workflow that is still running under it.
    pub(crate) fn live_members(
        &self,
        root: WorkflowHeaderFacts,
    ) -> Result<Vec<WorkflowHeaderFacts>> {
        let mut members = vec![];
        let mut todo = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(member) = todo.pop() {
            require(seen.insert(member.record.id.clone()), "实际子树存在环")?;
            for step in &member.instance.steps {
                let group = one(self.store.as_ref(), "workflow_children_source", &step.id)?;
                for id in group
                    .value
                    .as_ref()
                    .and_then(|row| row["data"]["children"].as_array())
                    .into_iter()
                    .flatten()
                {
                    let id = id
                        .as_str()
                        .ok_or_else(|| err("storage", "子流程 ID 无效"))?;
                    let child = WorkflowHeaderFacts::read(self, id)?;
                    if child.active().is_ok() {
                        todo.push(child);
                    }
                }
            }
            members.push(member);
        }
        Ok(members)
    }

    pub(crate) fn assess_runtime_switch(
        &self,
        commit: &mut WorkflowCommit<'_>,
        catalog: &ProjectState,
        root: WorkflowHeaderFacts,
        manager: Option<&WorkflowController>,
        saved: &SavedRuntime,
    ) -> Result<Assessment> {
        let root_id = root.record.id.clone();
        let mut result = Assessment::default();
        if let Some(manager) = manager
            && session_busy(commit, manager.session_id.as_deref())?
        {
            result.waiting.push(manager_wait());
        }
        for facts in self.live_members(root)? {
            commit.witness([version(&facts.header)])?;
            let manager = manager.filter(|_| facts.record.id == root_id);
            let plan = &facts.instance.plan;
            let state = plan_state(catalog, plan)?;
            let agents = agents(&facts.instance, manager);
            let roles = compare(&state, &agents, &plan.role_runtime_bindings, saved);
            let (next, refused) = switched_plan(&state, &facts.record.scope, plan, &roles)?;
            for (role, reason) in refused {
                result.refuse(role_refusal(catalog, &role, &reason));
            }
            if let Some(manager) = manager
                && let Some(problem) = roles
                    .iter()
                    .find(|role| role.role_ref == manager.role_ref && role.changed())
                    .and_then(|role| role.to.as_ref())
                    .and_then(|choice| orchestrator_problem(catalog, choice))
            {
                result.refuse(role_refusal(catalog, &manager.role_ref, &problem));
            }
            let waits = self.assess_steps(commit, &facts, &roles, &mut result)?;
            let changed = roles.iter().any(RoleRuntime::changed);
            for role in roles {
                result.note(role);
            }
            result.members.push(Member {
                facts,
                changed,
                plan: next,
                waits,
            });
        }
        Ok(result)
    }

    /// Finds the steps that hold the switch back. A running agent whose role keeps its
    /// runtime, a running tool and a child workflow go on as they are.
    fn assess_steps(
        &self,
        commit: &mut WorkflowCommit<'_>,
        facts: &WorkflowHeaderFacts,
        roles: &[RoleRuntime],
        result: &mut Assessment,
    ) -> Result<Vec<Id>> {
        use StepExecutionStatus as S;
        let changed = roles
            .iter()
            .filter(|role| role.changed())
            .map(|role| role.role_ref.as_str())
            .collect::<BTreeSet<_>>();
        let document = &facts.instance.plan.document;
        let mut waits = vec![];
        for execution in &facts.instance.steps {
            let step = document
                .steps
                .iter()
                .find(|step| step.node_id == execution.node_id)
                .ok_or_else(|| err("storage", "原步骤合同缺失"))?;
            let switched = document
                .role(step)
                .is_some_and(|role| changed.contains(role));
            let entry = |reason: &str| {
                json!({"kind":"step","instance_id":facts.record.id,"execution_id":execution.id,
                    "step":execution.step,"name":step.name,"status":execution.status,
                    "reason":reason})
            };
            match execution.status {
                S::Running | S::WaitingInput if !switched => {}
                S::Running if step_provider_wait(execution).is_some() => {
                    waits.push(execution.id.clone());
                }
                S::Running => result
                    .waiting
                    .push(entry("步骤正在执行，等它结束，或先停止它")),
                S::WaitingInput => result
                    .waiting
                    .push(entry("步骤正在等待补充输入，先答复，或先停止它")),
                S::Failed | S::NeedsReconciliation => {
                    if self.reconciling(commit, &execution.id)? {
                        result.waiting.push(entry("正在核对步骤的实际结果"));
                    } else if execution
                        .failure
                        .as_ref()
                        .map_or(execution.status == S::NeedsReconciliation, |failure| {
                            failure.effect == ExecutionFailureEffect::Unknown
                        })
                    {
                        result.refuse(entry("外部操作的结果未知，请先核对或重试这个步骤"));
                    } else if switched
                        && commit.execution_active(&facts.step(self, &execution.id)?)?
                    {
                        result.waiting.push(entry("正在停止原执行"));
                    }
                }
                S::Queued
                | S::WaitingConfirmation
                | S::AwaitingAcceptance
                | S::Completed
                | S::Skipped
                | S::Cancelled => {}
            }
        }
        Ok(waits)
    }

    fn reconciling(&self, commit: &mut WorkflowCommit<'_>, execution: &str) -> Result<bool> {
        let job = one(
            self.store.as_ref(),
            "workflow_reconciliation_latest",
            execution,
        )?;
        commit.witness([version(&job)])?;
        Ok(job.value.as_ref().is_some_and(|row| {
            matches!(
                row["data"]["status"].as_str(),
                Some("prepared" | "inspecting" | "retry_ready")
            )
        }))
    }

    /// Gives one instance its next plan revision. Queued steps move to it; everything that
    /// already ran keeps the revision it really used.
    pub(crate) fn switch_member(
        &self,
        commit: &mut WorkflowCommit<'_>,
        member: &Member,
        change: &ConfigurationRecord,
        saved: &SavedRuntime,
        catalog: &ConfigurationCatalogSnapshot,
    ) -> Result<ConfiguredWorkflowInstance> {
        let facts = &member.facts;
        let mut next = facts.instance.as_ref().clone();
        next.plan = member.plan.clone();
        next.control_version += 1;
        for execution in &mut next.steps {
            if execution.status == StepExecutionStatus::Queued {
                execution.plan_revision_id.clear();
            }
        }
        let scope = &facts.record.scope;
        let mut frozen =
            crate::orchestration::freeze_plan_record(&mut next, scope, &change.name)?;
        let assigned = std::mem::replace(
            &mut frozen.id,
            stable_object_id(
                self.store.as_ref(),
                &change.id,
                &format!("plan-revision:{}", facts.record.id),
            )?,
        );
        next.active_plan_revision_id = frozen.id.clone();
        for execution in &mut next.steps {
            if execution.plan_revision_id == assigned {
                execution.plan_revision_id = frozen.id.clone();
            }
        }
        frozen.data["plan"] = json!(next.plan);
        frozen.data["runtime_switch"] = json!(change.id);
        frozen.data["runtime_configuration"] =
            json!({"configuration_ref":saved.configuration_ref,"change_id":change.id});
        frozen.content_hash = content_digest(&frozen.refs, &frozen.data);
        let key = ResourceKey::new("governance", &frozen.id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: self.store.encode_configuration_record(catalog, &frozen)?,
        })?;
        self.carry_steps(commit, member, &mut next)?;
        let mut header = json!(next);
        header
            .as_object_mut()
            .ok_or_else(|| err("storage", "流程头结构无效"))?
            .remove("steps");
        commit.witness([version(&facts.header)])?;
        commit.change(ResourceChange {
            resource: facts.header.resource.clone(),
            value: self.store.encode_configuration_value(catalog, &header)?,
        })?;
        Ok(next)
    }

    fn carry_steps(
        &self,
        commit: &mut WorkflowCommit<'_>,
        member: &Member,
        next: &mut ConfiguredWorkflowInstance,
    ) -> Result<()> {
        let facts = &member.facts;
        let plan = next.active_plan_revision_id.clone();
        let control = next.control_version;
        for original in &facts.instance.steps {
            let resources = facts.step(self, &original.id)?;
            let execution = next
                .steps
                .iter_mut()
                .find(|execution| execution.id == original.id)
                .ok_or_else(|| err("storage", "切换缺少原执行"))?;
            if original.status == StepExecutionStatus::Queued {
                commit.step(&resources, execution)?;
                continue;
            }
            if member.waits.contains(&original.id) {
                let reason = "已改用项目当前配置的模型，请重试此步骤";
                commit.cancel_provider_wait(&resources, execution, reason)?;
                commit.step(&resources, execution)?;
            } else {
                commit.witness(resources.reads.versions().iter().cloned())?;
            }
            commit.rebind_step_requests(&resources, &plan, control)?;
            let data = json!({"from_plan":facts.instance.active_plan_revision_id,"to_plan":plan,
                "source_plan":original.plan_revision_id,"execution_id":original.id,
                "contract_digest":original.contract_digest,"input_digest":original.input_digest,
                "outputs":original.outputs});
            commit.new_record(
                record(
                    "workflow_carry_forward",
                    original.id.clone(),
                    facts.record.scope.clone(),
                    original.step.clone(),
                    1,
                    None,
                    data,
                    true,
                ),
                &format!("carry-forward:{}", original.id),
            )?;
        }
        Ok(())
    }

    /// The readable record of the switch in the history of plan changes.
    pub(crate) fn runtime_preview(
        &self,
        root: &WorkflowHeaderFacts,
        changes: &WorkflowChangeSet,
        saved: &SavedRuntime,
        plan: &ConfiguredWorkflowPlan,
    ) -> Result<NativePreview> {
        let mut footprint = json!({"runtime_change":saved,"executions":[],"reset_tasks":[],
            "children":[],"tasks":[],"invalidation_causes":{}});
        if let Some(trace) = self.operator_change_trace(root, changes)? {
            footprint["replanning"] = trace;
        }
        let preview_hash = configuration_hash(&(changes, plan, &footprint));
        Ok(NativePreview {
            plan: plan.clone(),
            bindings: root.instance.role_agent_bindings.clone(),
            inputs: root.instance.inputs.clone(),
            affected: BTreeSet::new(),
            budget_updates: BTreeSet::new(),
            aggregation_updates: BTreeSet::new(),
            bypassed: BTreeSet::new(),
            waivers: vec![],
            footprint,
            preview_hash,
            standard_diff: Value::Null,
            restored_executions: vec![],
            reverted_change_id: None,
        })
    }

    /// Whether `to` follows `from` only through runtime switches, so that work kept under
    /// the older plan may go on under the newer one.
    pub(crate) fn runtime_successor(&self, instance: &str, from: &str, to: &str) -> Result<bool> {
        let mut plan = to.to_owned();
        let mut seen = BTreeSet::new();
        while plan != from {
            let row = one(self.store.as_ref(), "governance", &plan)?;
            let parent = row
                .value
                .as_ref()
                .filter(|row| {
                    row["type"] == "workflow_plan_revision"
                        && row["data"]["instance_id"] == instance
                        && row["data"]["runtime_switch"].is_string()
                })
                .and_then(|row| row["data"]["parent_revision_id"].as_str());
            let Some(parent) = parent.map(str::to_owned) else {
                return Ok(false);
            };
            if !seen.insert(std::mem::replace(&mut plan, parent)) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Which saved configuration the active plan runs on, and whether a person replaced
    /// the selection for this run only.
    pub(crate) fn plan_runtime_source(&self, root: &WorkflowHeaderFacts) -> Result<Value> {
        self.runtime_source(root, &root.instance.active_plan_revision_id)
    }

    /// The same for an older plan revision of the instance.
    fn runtime_source(&self, root: &WorkflowHeaderFacts, plan: &str) -> Result<Value> {
        let row = one(self.store.as_ref(), "governance", plan)?;
        let recorded = row
            .value
            .as_ref()
            .map_or(Value::Null, |row| row["data"]["runtime_configuration"].clone());
        let configuration = if recorded["configuration_ref"].is_string() {
            recorded["configuration_ref"].clone()
        } else {
            root.instance
                .plan
                .work_configuration_ref
                .as_deref()
                .map(|id| one(self.store.as_ref(), "governance", id))
                .transpose()?
                .and_then(|row| row.value)
                .map_or(Value::Null, |row| {
                    row["data"]["source_configuration_ref"].clone()
                })
        };
        let temporary = if recorded.is_object() {
            recorded["temporary"] == true
        } else {
            // Written before plan revisions recorded where their runtime comes from.
            let key = json!([root.record.id, plan]).to_string();
            one(self.store.as_ref(), "workflow_change_for_plan", &key)?
                .value
                .is_some_and(|row| {
                    row["data"]["changeset"]["operations"][0]["type"] == "set_runtime"
                })
        };
        Ok(json!({"plan_revision_id":plan,"configuration_ref":configuration,
            "change_id":recorded["change_id"],"temporary":temporary}))
    }
}

impl Engine {
    /// What the manager and every step that has a session really run or ran on, with the
    /// plan revision and the saved configuration that selected it.
    pub(crate) fn used_runtimes(
        &self,
        state: &ProjectState,
        root: WorkflowHeaderFacts,
        manager: &WorkflowController,
    ) -> Result<Vec<Value>> {
        let mut used = vec![];
        if let Some(session) = &manager.session_id
            && let Some(mut row) = self.session_runtime(state, session)?
        {
            row["kind"] = json!("manager");
            row["name"] = json!("团队主管");
            row["source"] = self.plan_runtime_source(&root)?;
            used.push(row);
        }
        for member in self.live_members(root)? {
            let mut sources = BTreeMap::new();
            for execution in &member.instance.steps {
                let Some(session) = &execution.session_id else {
                    continue;
                };
                let Some(mut row) = self.session_runtime(state, session)? else {
                    continue;
                };
                let plan = &execution.plan_revision_id;
                if !sources.contains_key(plan) {
                    sources.insert(plan.clone(), self.runtime_source(&member, plan)?);
                }
                let step = member
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|step| step.node_id == execution.node_id);
                row["kind"] = json!("step");
                row["name"] = json!(step.map_or(&execution.step, |step| &step.name));
                row["instance_id"] = json!(member.record.id);
                row["execution_id"] = json!(execution.id);
                row["status"] = json!(execution.status);
                row["source"] = sources[plan].clone();
                used.push(row);
            }
        }
        Ok(used)
    }

    fn session_runtime(&self, state: &ProjectState, session: &str) -> Result<Option<Value>> {
        let row = one(self.store.as_ref(), "session", session)?;
        let Some(raw) = &row.value else {
            return Ok(None);
        };
        let restored = self.store.restore_runtime_value(raw)?;
        let agent = &restored["runtime_binding"]["agent_configuration"];
        let (Some(harness), Some(model)) = (
            agent["harness_revision_id"].as_str(),
            agent["model_revision_id"].as_str(),
        ) else {
            return Ok(None);
        };
        let choice = crate::runtime_targets::RuntimeChoice {
            harness_ref: harness.into(),
            model_ref: model.into(),
        };
        let mut view = choice.view(state);
        view["session_id"] = json!(session);
        Ok(Some(view))
    }
}

pub(crate) fn manager_wait() -> Value {
    json!({"kind":"manager","name":"团队主管","reason":"正在停止主管的当前轮次"})
}

impl WorkflowCommit<'_> {
    /// A request a person has not answered yet names the plan it was made under. A runtime
    /// switch changes nothing of what is signed, so the same request moves along with it.
    fn rebind_step_requests(
        &mut self,
        resources: &WorkflowResources,
        plan: &str,
        control_version: u64,
    ) -> Result<()> {
        let store = self.engine.store.as_ref();
        let waiting = one(store, "workflow_step_decisions", &resources.execution.id)?;
        self.witness([version(&waiting)])?;
        for raw in waiting
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let pending = ConfigurationRecord::from_storage(raw.clone())?;
            if pending.definition_id != resources.record.id
                || pending.data["status"] != "pending"
                || pending.data["plan_revision_id"] != resources.instance.active_plan_revision_id
            {
                continue;
            }
            let original = ResourceSnapshot {
                resource: ResourceKey::new("governance", &pending.id),
                revision: pending.revision,
                value: Some(raw.clone()),
            };
            let mut data = pending.data.clone();
            data["plan_revision_id"] = json!(plan);
            for path in ["/request/arguments/", "/request/", "/"] {
                if let Some(value) = data.pointer_mut(&format!("{path}plan_revision_id")) {
                    *value = json!(plan);
                }
                if let Some(value) = data.pointer_mut(&format!("{path}control_version")) {
                    *value = json!(control_version);
                }
            }
            self.replace_record(&original, pending, data)?;
        }
        Ok(())
    }
}
