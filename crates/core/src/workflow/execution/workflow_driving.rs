//! Rust and delegated drivers issue the same public resource-level commands.
//! Native leases and bounded cursors replace aggregate writer transactions.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::{BTreeMap, VecDeque};

/// No permission or command is carried over from the previous decision.
struct ControlHint {
    root: Id,
    plan: Id,
    control: u64,
    epoch: u64,
    predecessor: Id,
    successor: Id,
    actions: usize,
}
type Live<'a> = &'a dyn Fn() -> Result<bool>;
enum Visit<'a> {
    Batch,
    /// Looks at every open run of the root and at every step that could go on. Only then does
    /// "nothing to do" hold until the next commit.
    Root(Live<'a>),
    Follow(&'a ControlHint, Live<'a>),
}
impl ControlHint {
    fn after(
        member: &WorkflowHeaderFacts,
        execution: &StepExecution,
        epoch: u64,
        actions: usize,
    ) -> Option<Self> {
        let state = &member.instance;
        if state.paused || state.cancel_requested || state.parent_execution_id.is_some() {
            return None;
        }
        let source = state
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.node_id == execution.node_id)?;
        if source.confirmation != ConfirmationPolicy::Automatic {
            return None;
        }
        let mut successors = state
            .plan
            .document
            .steps
            .iter()
            .filter(|s| s.dependencies.contains(&execution.step));
        let step = successors.next()?;
        if successors.next().is_some()
            || !matches!(step.executor, StepExecutor::Control)
            || step.confirmation != ConfirmationPolicy::Automatic
            || step.dependencies.len() != 1
        {
            return None;
        }
        let mut queued = state
            .steps
            .iter()
            .filter(|e| e.node_id == step.node_id && e.status == StepExecutionStatus::Queued);
        let next = queued.next()?;
        if queued.next().is_some() {
            return None;
        }
        Some(Self {
            root: member.record.id.clone(),
            plan: state.active_plan_revision_id.clone(),
            control: state.control_version,
            epoch,
            predecessor: execution.id.clone(),
            successor: next.id.clone(),
            actions,
        })
    }
    fn valid(&self, member: &WorkflowHeaderFacts, epoch: u64) -> bool {
        let state = &member.instance;
        member.record.id == self.root
            && state.active_plan_revision_id == self.plan
            && state.control_version == self.control
            && epoch == self.epoch
            && !state.cancel_requested
            && !state.paused
            && state
                .steps
                .iter()
                .find(|s| s.id == self.predecessor && s.status == StepExecutionStatus::Completed)
                .and_then(|s| Self::after(member, s, epoch, self.actions))
                .is_some_and(|next| next.successor == self.successor)
    }
}

impl Engine {
    pub(crate) fn rust_retry_ready(
        &self,
        resources: &WorkflowResources,
        ready: &Value,
    ) -> Result<bool> {
        let plan = &resources.instance.plan.document;
        let scheduling = &plan.scheduling;
        let Some(failure) = resources.execution.failure.as_ref() else {
            return Ok(false);
        };
        Ok(ready["actions"]["retry"]["allowed"] == true
            && failure.automatic_retry_safe()
            && ((failure.code == "stale_target" && crate::publishes_candidate(plan))
                || (scheduling.retry_error_codes.contains(&failure.code)
                    && self.rust_retry_count(resources)?.1 < scheduling.max_retries)))
    }

    /// An Agent step that was cut off, usually because the Host stopped, in a run without a
    /// manager. The Host first checks the old execution, which only reads, and then does the
    /// step again if nothing outside can have happened, within the step's own retry budget.
    pub(crate) fn rust_restart_ready(
        &self,
        resources: &WorkflowResources,
        ready: &Value,
    ) -> Result<bool> {
        let execution = &resources.execution;
        let Some(session) = &execution.session_id else {
            return Ok(false);
        };
        if ready["actions"]["retry"]["allowed"] != true {
            return Ok(false);
        }
        if execution.status != StepExecutionStatus::NeedsReconciliation {
            let latest = one(
                self.store.as_ref(),
                "workflow_reconciliation_latest",
                &execution.id,
            )?;
            // The retry a person asked for is dispatched on its own.
            return Ok(
                crate::workflow_recovery::interrupted_agent_retry_safe(execution)
                    && latest
                        .value
                        .is_none_or(|row| row["data"]["status"] != "retry_ready"),
            );
        }
        let recovery = &ready["recovery"];
        if recovery["kind"] != "reconciliation" || recovery["operation"] != "workflow.step.retry" {
            return Ok(false);
        }
        // The interrupted turn counts as active until the check settles it. What has to be
        // gone before that is whoever could still write.
        for (kind, id) in [
            ("session_live_workers", session),
            ("step_platform_calls", &execution.id),
        ] {
            let live = one(self.store.as_ref(), kind, id)?;
            if live
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|live| !live.is_empty())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn native_driver_select(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        // Manager progress can race an atomic handback. Each attempt revalidates
        // the original plan, driver epoch and human command.
        for attempt in 0..3 {
            match self.native_driver_select_once(c, fingerprint, context) {
                Err(error)
                    if c.payload["mode"] == "rust"
                        && attempt < 2
                        && error.retryable_conflict()
                        && error
                            .context
                            .iter()
                            .any(|fact| fact.operation == "verify_read_set") =>
                {
                    continue;
                }
                result => return result,
            }
        }
        unreachable!()
    }

    fn native_driver_select_once(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "切换根驱动需要真实 Human",
        )?;
        if let Some(result) = self.replay_sealed_command(&c.command_id, fingerprint)? {
            return Ok(result);
        }
        if let Some(r) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(r.result);
        }
        let root = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少原流程"))?,
        )?;
        root.active()?;
        root.guard_request(c, None)?;
        require(
            root.record.id == root.instance.root_instance_id,
            "只能为根实例切换驱动",
        )?;
        let selection: OrchestrationSelection =
            serde_json::from_value(json!({"mode":c.payload["mode"]}))
                .map_err(|e| err("invalid_params", e.to_string()))?;
        selection.validate()?;
        let selected = one(self.store.as_ref(), "workflow_driver_root", &root.record.id)?;
        let previous = selected
            .value
            .as_ref()
            .map(|_| restored(self, &selected))
            .transpose()?;
        let epoch = previous
            .as_ref()
            .and_then(|r| r.data["epoch"].as_u64())
            .unwrap_or(0);
        let expected_epoch = c.payload["expected_driver_epoch"]
            .as_u64()
            .ok_or_else(|| err("precondition_required", "切换驱动需要原驱动代次"))?;
        if expected_epoch != epoch {
            return Err(err("revision_conflict", "原驱动代次已变化"));
        }
        let mut commit = WorkflowCommit::new(self, "workflow.driver.select", c, context)?;
        commit.witness([version(&root.header), version(&selected)])?;
        let catalog = self.store.configuration_snapshot()?;
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        let mut handoff = None;
        require(
            selection.mode != "agent-auto",
            "全自动调度必须在创建运行时由 Agent 生成计划",
        )?;
        let controller = if selection.mode == "agent-workflow" {
            let (id, snapshot) = self.prepare_driver_controller(&mut commit, &root, &catalog)?;
            handoff = snapshot;
            Some(id)
        } else {
            if let Some(id) = previous
                .as_ref()
                .and_then(|r| r.data["controller_id"].as_str())
            {
                self.pause_driver_controller(&mut commit, &root.record.id, id)?;
            }
            None
        };
        let previous_recovery = previous
            .as_ref()
            .map(|driver| &driver.data["recovery_execution_id"])
            .unwrap_or(&Value::Null);
        let retiring_controller = previous
            .as_ref()
            .map(|driver| &driver.data["retiring_controller_id"])
            .unwrap_or(&Value::Null);
        require(
            retiring_controller.is_null() || selection.mode == "rust",
            "正在收回原调度授权，请刷新状态",
        )?;
        let policy = &root.instance.plan.document.scheduling;
        let data = json!({"mode":selection.mode,"policy":policy,"epoch":epoch.checked_add(1).filter(|e|*e<=i64::MAX as u64).ok_or_else(||err("resource_exhausted","驱动代次超出范围"))?,"controller_id":controller,"expires_at":now()+policy.lease_seconds*1000,"reason":"","origin":context.actor(),"recovery_execution_id":previous_recovery,"retiring_controller_id":retiring_controller});
        let id = if let Some(previous) = previous {
            let actual = ResourceSnapshot {
                resource: ResourceKey::new("governance", &previous.id),
                revision: selected.revision,
                value: selected.value,
            };
            commit.replace_record(&actual, previous.clone(), data.clone())?;
            previous.id
        } else {
            let mut row = record(
                "workflow_driver",
                root.record.id.clone(),
                root.record.scope.clone(),
                "工作流驱动".into(),
                1,
                None,
                data.clone(),
                false,
            );
            row.id = format!("workflow-driver:{}", root.record.id);
            commit.insert_record(&row)?;
            row.id
        };
        let result = json!({"id":id,"driver":data});
        if let Some((seal, body)) = handoff {
            let prepared = commit.prepare(fingerprint, result)?;
            self.seal_command_changes(prepared, seal, &body, root.record.scope.clone())
        } else {
            commit.finish(fingerprint, result)
        }
    }
    fn pause_driver_controller(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root_id: &str,
        id: &str,
    ) -> Result<()> {
        let selected = one(self.store.as_ref(), "governance", id)?;
        let row = restored(self, &selected)?;
        let mut actual: WorkflowController = row.decode()?;
        require(
            actual.root_instance_id.as_deref() == Some(root_id),
            "原经理归属不符",
        )?;
        if actual.status == "closed" {
            return Ok(());
        }
        actual.epoch += 1;
        actual.status = "paused".into();
        actual.reason = "根调度控制已切换".into();
        self.prepare_controller_turn_cancellation(commit, &actual)?;
        commit.replace_record(&selected, row, json!(actual))?;
        self.prepare_controller_lease(commit, id, &actual, false)
    }

    pub(crate) fn return_external_recovery_to_rust(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        execution_id: &str,
    ) -> Result<()> {
        let selected = one(self.store.as_ref(), "workflow_driver_root", &root.record.id)?;
        commit.witness([version(&selected)])?;
        let Some(raw) = selected.value.as_ref().filter(|row| {
            agent_driver(&row["data"]["mode"])
                && row["data"]["recovery_execution_id"] == execution_id
        }) else {
            return Ok(());
        };
        let driver = restored(self, &selected)?;
        let mut data = driver.data.clone();
        let id = text(&data, "controller_id")?;
        data["mode"] = json!("rust");
        data["epoch"] = json!(
            data["epoch"]
                .as_u64()
                .and_then(|epoch| epoch.checked_add(1))
                .filter(|epoch| *epoch <= i64::MAX as u64)
                .ok_or_else(|| err("resource_exhausted", "驱动代次超出范围"))?
        );
        data["controller_id"] = Value::Null;
        // Artifact admission must not depend on the former manager's transient
        // session or turn revisions. The driver fences calls immediately and
        // the Rust scheduler closes the former lease before dispatching.
        data["retiring_controller_id"] = json!(id);
        data["origin"] = json!(commit.context.actor());
        data["reason"] = json!("已处理外部异常，交回规则调度");
        commit.replace_record(
            &ResourceSnapshot {
                resource: ResourceKey::new("governance", &driver.id),
                revision: selected.revision,
                value: Some(raw.clone()),
            },
            driver,
            data,
        )
    }

    fn prepare_driver_controller(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        catalog: &ConfigurationCatalogSnapshot,
    ) -> Result<(Id, Option<(ArtifactSeal, String)>)> {
        let owner = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([root.instance.owner_id, false]).to_string(),
        )?;
        commit.witness([version(&owner)])?;
        if let Some(existing) = owner.value.as_ref().filter(|row| {
            row["data"]["status"] == "paused" && row["data"]["root_instance_id"] == root.record.id
        }) {
            let row = restored(self, &owner)?;
            let mut controller: WorkflowController = row.decode()?;
            require(
                controller.owner_id == root.instance.owner_id
                    && controller.project_id == root.instance.project_id,
                "原经理归属不符",
            )?;
            let (next, snapshot) = self.prepare_controller_restart(
                commit,
                &mut controller,
                Some((&root.record.id, &root.instance)),
                &catalog.state,
                &json!({}),
            )?;
            let current = ResourceSnapshot {
                resource: ResourceKey::new("governance", &row.id),
                revision: owner.revision,
                value: Some(existing.clone()),
            };
            commit.replace_record(&current, row.clone(), json!(next))?;
            self.prepare_controller_lease(commit, &row.id, &next, true)?;
            Ok((row.id, snapshot))
        } else {
            Ok((
                self.prepare_native_root_controller(
                    commit,
                    &root.record.id,
                    &root.instance,
                    catalog,
                )?,
                None,
            ))
        }
    }
    pub(crate) fn native_workflow_members(&self, root: &str, cursor: &str) -> Result<Vec<Id>> {
        let key = ResourceKey::new("workflow_members", json!([root, cursor, 16]).to_string());
        let selected = one(self.store.as_ref(), &key.kind, &key.id)?;
        serde_json::from_value(
            selected
                .value
                .ok_or_else(|| err("storage", "流程成员分页缺失"))?,
        )
        .map_err(|e| err("storage", e.to_string()))
    }
    pub fn workflow_driver_query(&self, p: &Value) -> Result<Value> {
        if p["view"] == "actions" {
            return self.workflow_driver_actions(p);
        }
        let root = WorkflowHeaderFacts::read(self, &text(p, "id")?)?;
        let driver = one(
            self.store.as_ref(),
            "workflow_driver_root",
            &root.instance.root_instance_id,
        )?;
        let after = p["after"].as_str().unwrap_or("");
        let ids = self.native_workflow_members(&root.instance.root_instance_id, after)?;
        let mut waiting = vec![];
        let mut runtime_approvals = vec![];
        let mut runtime_questions = vec![];
        let approvals = self.controller_step_approvals(&root.instance.root_instance_id)?;
        for id in &ids {
            let member = WorkflowHeaderFacts::read(self, id)?;
            let ancestors = self.controller_ancestors(id)?;
            for e in &member.instance.steps {
                if let Some(turn) = &e.turn_id {
                    let pending = one(self.store.as_ref(), "turn_pending_interactions", turn)?;
                    for raw in pending
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let destination = match raw["kind"].as_str() {
                            Some("tool_approval") => &mut runtime_approvals,
                            Some("agent_question") => &mut runtime_questions,
                            _ => continue,
                        };
                        let mut item = raw.clone();
                        item["instance_id"] = json!(id);
                        item["ancestor_instance_ids"] = json!(ancestors);
                        item["owner_id"] = json!(member.instance.owner_id);
                        destination.push(item);
                    }
                }
            }
            let offset = p["step_offset"].as_u64().unwrap_or(0) as usize;
            for e in member.instance.steps.iter().skip(offset).take(16) {
                if matches!(
                    e.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                ) {
                    continue;
                }
                let selected = self.native_step_readiness(&member, &member.step(self, &e.id)?)?;
                if e.status == StepExecutionStatus::AwaitingAcceptance
                    || (selected["actions"]["accept"]["allowed"] != true
                        && selected["dispatchable"] != true)
                {
                    waiting.push(self.driver_waiting_item(&member, e, &ancestors, &selected)?);
                }
            }
        }
        Ok(
            json!({"waiting":waiting,"approvals":approvals,"runtime_approvals":runtime_approvals,"runtime_questions":runtime_questions,"driver":driver.value.map(|raw|self.store.restore_runtime_record(&raw)).transpose()?,"root_instance_id":root.instance.root_instance_id,"children_inherit":true,"next_after":if ids.len()==16{ids.last()}else{None},"step_limit":16}),
        )
    }
    fn workflow_driver_actions(&self, p: &Value) -> Result<Value> {
        use crate::read_models::{fields, identifier};
        fields(p, &["project_id", "id", "view", "steps"])?;
        let root = identifier(p, "id")?;
        let project = identifier(p, "project_id")?;
        require(
            self.store.project_id().as_deref() == Some(&project),
            "步骤操作不属于当前项目",
        )?;
        let candidates = p["steps"]
            .as_array()
            .ok_or_else(|| err("invalid_params", "需要待处理步骤列表"))?;
        let mut waiting = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for candidate in candidates {
            fields(candidate, &["instance_id", "execution_id", "step_revision"])?;
            let instance = identifier(candidate, "instance_id")?;
            let execution = identifier(candidate, "execution_id")?;
            let revision = candidate["step_revision"]
                .as_u64()
                .filter(|revision| *revision > 0)
                .ok_or_else(|| err("invalid_params", "需要确切步骤版本"))?;
            require(
                seen.insert((instance.clone(), execution.clone())),
                "待处理步骤重复",
            )?;
            let resources =
                match WorkflowResources::read(self.store.as_ref(), &instance, &execution) {
                    Err(error)
                        if matches!(error.code.as_str(), "not_found" | "revision_conflict") =>
                    {
                        continue;
                    }
                    result => result?,
                };
            require(
                resources.instance.root_instance_id == root,
                "待处理步骤不属于当前根流程",
            )?;
            if resources.step.revision != revision
                || !matches!(
                    resources.execution.status,
                    StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::NeedsReconciliation
                        | StepExecutionStatus::Failed
                        | StepExecutionStatus::WaitingInput
                )
            {
                continue;
            }
            let member = WorkflowHeaderFacts {
                record: resources.record.clone(),
                instance: resources.instance.clone(),
                header: resources.header.clone(),
            };
            let selected = match self.native_step_readiness(&member, &resources) {
                Err(error) if error.code == "revision_conflict" => continue,
                result => result?,
            };
            let ancestors = self.controller_ancestors(&instance)?;
            waiting.push(self.driver_waiting_item(
                &member,
                &resources.execution,
                &ancestors,
                &selected,
            )?);
        }
        Ok(json!({"root_instance_id":root,"waiting":waiting,"observed_only":true}))
    }

    fn driver_waiting_item(
        &self,
        member: &WorkflowHeaderFacts,
        e: &StepExecution,
        ancestors: &[String],
        selected: &Value,
    ) -> Result<Value> {
        let mut waiting_for = Vec::<&str>::new();
        if e.status == StepExecutionStatus::WaitingInput || selected["input_gap"].is_string() {
            waiting_for.push("input");
        }
        if matches!(
            e.status,
            StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
        ) {
            if selected["completion_satisfied"] == false
                && selected["completion_overridden"] != true
            {
                waiting_for.push("completion");
            }
            if selected["human_satisfied"] == false {
                waiting_for.push("confirmation");
            }
        }
        if e.status == StepExecutionStatus::NeedsReconciliation {
            waiting_for.push("reconciliation");
        }
        if step_provider_wait(e).is_some() {
            waiting_for.push("provider_limit");
        }
        let mut item = json!({"revision":member.record.revision,"plan_revision_id":member.instance.active_plan_revision_id,"control_version":member.instance.control_version,"step_name":member.instance.plan.document.steps.iter().find(|s|s.node_id==e.node_id).map(|s|&s.name),"ancestor_instance_ids":ancestors,"waiting_for":waiting_for,"instance_id":member.record.id,"owner_id":member.instance.owner_id,"execution_id":e.id,"step":e.step,"path":e.path,"status":e.status,"reason":e.reason,"actions":selected["actions"],"step_revision":selected["step_revision"],"input_digest":e.input_digest,"outputs":e.outputs});
        if let Some(wait) = selected.get("provider_wait") {
            item["provider_wait"] = wait.clone();
        }
        if e.status == StepExecutionStatus::AwaitingAcceptance
            && selected["actions"]["accept"]["allowed"] == true
        {
            item["materials"] = json!(self.controller_approval_materials(member, e, false)?);
        }
        if let Some(recovery) = selected.get("source_publication_recovery") {
            item["source_publication_recovery"] = recovery.clone();
        }
        if let Some(recovery) = selected.get("recovery").filter(|v| !v.is_null()) {
            item["recovery"] = recovery.clone();
            item["retry_count"] = selected["retry_count"].clone();
            item["retry_limit"] = selected["retry_limit"].clone();
            item["manager_assigned"] = selected["manager_assigned"].clone();
        }
        if selected["human_input_requested"] == true {
            item["human_input_requested"] = json!(true);
        }
        Ok(item)
    }
    /// Every root that the Host can offer to a worker. Discovery and admission are separate.
    pub fn rust_drivers(&self) -> Result<Vec<String>> {
        let mut ids = vec![];
        let mut after = None;
        loop {
            let page =
                self.store
                    .runtime_record_page("workflow_driver", "rust", after.as_deref())?;
            ids.extend(page.ids);
            after = page.next_after;
            if after.is_none() {
                return Ok(ids);
            }
        }
    }

    /// Takes one root a step further. The page was a wake-up hint: the driver is loaded again,
    /// with its epoch, before any command. Accepting a step and dispatching its only successor
    /// are two public commands and one visit, so that the successor does not wait for a turn of
    /// every other root in between. `live` is asked again before each of them.
    pub fn drive_rust_visit(&self, id: &str, live: impl Fn() -> Result<bool>) -> Result<()> {
        let began = std::time::Instant::now();
        let run = || -> Result<()> {
            let read = || one(self.store.as_ref(), "governance", id);
            let active = |r: &ResourceSnapshot| {
                r.value
                    .as_ref()
                    .is_some_and(|v| v["type"] == "workflow_driver" && v["data"]["mode"] == "rust")
            };
            let row = read()?;
            if !active(&row) || !live()? {
                return Ok(());
            }
            let Some(next) = self.drive_native_rust_driver(&row, began, Visit::Root(&live))? else {
                return Ok(());
            };
            if !live()? {
                return Ok(());
            }
            let fresh = read()?;
            if !active(&fresh) {
                return Ok(());
            }
            let _span = self.store.observe_query("driver.follow_control");
            self.drive_native_rust_driver(&fresh, began, Visit::Follow(&next, &live))
                .map(|_| ())
        };
        match run() {
            Err(e)
                if matches!(
                    e.code.as_str(),
                    "revision_conflict" | "storage_busy" | "blocked" | "change_pending"
                ) =>
            {
                let _span = self.store.observe_query("driver.conflict");
                Ok(())
            }
            result => result,
        }
    }

    pub fn drive_rust_workflows(&self) -> Result<()> {
        let began = std::time::Instant::now();
        for (visited, selected) in self
            .pending_runtime_records("workflow_driver", "rust")?
            .into_iter()
            .enumerate()
        {
            if visited > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            match self.drive_native_rust_driver(&selected, began, Visit::Batch) {
                Err(error)
                    if matches!(
                        error.code.as_str(),
                        "revision_conflict" | "storage_busy" | "blocked" | "change_pending"
                    ) =>
                {
                    continue;
                }
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }
    fn drive_native_rust_driver(
        &self,
        selected: &ResourceSnapshot,
        began: std::time::Instant,
        visit: Visit<'_>,
    ) -> Result<Option<ControlHint>> {
        let mut selected = selected.clone();
        let mut row = restored(self, &selected)?;
        let root = WorkflowHeaderFacts::read(self, &row.definition_id)?;
        if let Visit::Follow(hint, ..) = &visit
            && (!hint.valid(&root, row.data["epoch"].as_u64().unwrap_or(0))
                || row.data["retiring_controller_id"].is_string()
                || row.data["expires_at"].as_u64().unwrap_or(0) <= now())
        {
            let _stale = self.store.observe_query("driver.stale_hint");
            return Ok(None);
        }
        if let Some(id) = row.data["retiring_controller_id"]
            .as_str()
            .map(str::to_owned)
        {
            let command = Command {
                command_id: format!("rust-retire-controller:{}:{}", row.id, selected.revision),
                target: Some(root.record.id.clone()),
                expected_revision: Some(root.record.revision),
                payload: json!({"controller_id":id}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Driver {
                    driver_id: row.id.clone(),
                    epoch: row.data["epoch"].as_u64().unwrap_or(0),
                },
                Some(root.instance.project_id.clone()),
            );
            let mut commit = WorkflowCommit::new(
                self,
                "workflow.driver.retire_controller",
                &command,
                &context,
            )?;
            commit.witness([version(&root.header)])?;
            self.pause_driver_controller(&mut commit, &root.record.id, &id)?;
            let mut data = row.data.clone();
            data["retiring_controller_id"] = Value::Null;
            commit.replace_record(&selected, row, data)?;
            let fingerprint = configuration_hash(&("workflow-driver-retire/v1", &command));
            commit.finish(&fingerprint, json!({"id":id}))?;
            return Ok(None);
        }
        if matches!(
            root.instance.status,
            StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
        ) {
            return Ok(None);
        }
        let policy: WorkflowScheduling = serde_json::from_value(row.data["policy"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        if let Visit::Follow(hint, ..) = &visit
            && policy.max_actions_per_tick <= hint.actions
        {
            return Ok(None);
        }
        if !matches!(visit, Visit::Follow(..))
            && row.data["expires_at"].as_u64().unwrap_or(0) < now() + policy.lease_seconds * 500
        {
            let mut data = row.data.clone();
            if data["expires_at"].as_u64().unwrap_or(0) < now() {
                data["epoch"] = json!(data["epoch"].as_u64().unwrap_or(0) + 1);
            }
            data["expires_at"] = json!(now() + policy.lease_seconds * 1000);
            update_record(&mut row, data);
            self.store.commit_changes(&PreparedChangeSet {
                command_id: format!("driver-renew:{}:{}", row.id, selected.revision),
                fingerprint: configuration_hash(&row.data),
                read_set: ReadSet::new(vec![version(&selected), version(&root.header)])?,
                changes: vec![ResourceChange {
                    resource: selected.resource.clone(),
                    value: self.store.encode_runtime_record(&row)?,
                }],
                result: json!({"id":row.id}),
                time: now() as i64,
            })?;
            selected = one(self.store.as_ref(), "governance", &row.id)?;
        }
        let catalog = self.store.configuration_snapshot()?;
        let recovery_handoff = root
            .instance
            .plan
            .document
            .orchestrator_role_ref
            .as_ref()
            .is_some_and(|role| root.instance.role_agent_bindings.contains_key(role));
        let control = profile_control_policy(
            &catalog.state,
            root.instance
                .plan
                .harness_permission_ref
                .as_deref()
                .ok_or_else(|| err("permission_unconfigured", "根驱动缺少控制 Profile"))?,
            Some(&policy.agent),
        )?;
        let permits = |op: &str| {
            control.allowed_operations.contains(op) && !control.human_operations.contains(op)
        };
        let key = format!("rust-members:{}", row.id);
        let after = self
            .runtime_callback_cursors
            .lock()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let mut ids: VecDeque<Id> = match &visit {
            Visit::Follow(..) => vec![root.record.id.clone()],
            Visit::Root(_) => self.open_members_after(&root.record.id, &after)?,
            Visit::Batch => {
                let page = self.native_workflow_members(&root.record.id, &after)?;
                if page.is_empty() && !after.is_empty() {
                    self.native_workflow_members(&root.record.id, "")?
                } else {
                    page
                }
            }
        }
        .into();
        // Both kinds of short visit are followed by another one; a visit to a root is not.
        let spent = |visited: usize| {
            !matches!(visit, Visit::Root(_))
                && visited > 0
                && began.elapsed() >= std::time::Duration::from_millis(25)
        };
        // A step whose command was refused does not keep the others waiting.
        let mut refused = BTreeMap::<Id, Error>::new();
        let mut actions = 0;
        let mut visited = 0;
        while let Some(id) = ids.pop_front() {
            if actions >= policy.max_actions_per_tick || spent(visited) {
                break;
            }
            if let Visit::Root(live) = &visit
                && visited > 0
                && !live()?
            {
                break;
            }
            visited += 1;
            self.runtime_callback_cursors
                .lock()
                .insert(key.clone(), id.clone());
            // Reuse the validated root only before the first command, also a refused one:
            // the root may have moved under it. Later ones must read current facts.
            let loaded;
            let member = if id == root.record.id && actions == 0 && refused.is_empty() {
                &root
            } else {
                loaded = WorkflowHeaderFacts::read(self, &id)?;
                &loaded
            };
            if member.instance.cancel_requested
                || member.instance.paused
                || matches!(
                    member.instance.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                )
            {
                continue;
            }
            let step_key = format!("rust-steps:{}:{id}", row.id);
            let after = self
                .runtime_callback_cursors
                .lock()
                .get(&step_key)
                .cloned()
                .unwrap_or_default();
            // Narrow candidates using this committed header before expensive
            // resource readiness checks. These facts only skip impossible
            // actions; the public command still validates the complete basis.
            let executions = self
                .driver_candidates(member)
                .into_iter()
                .filter(|e| match &visit {
                    Visit::Follow(hint, ..) => {
                        e.id == hint.successor && e.status == StepExecutionStatus::Queued
                    }
                    _ => !refused.contains_key(&e.id),
                })
                .filter(|execution| match execution.status {
                    StepExecutionStatus::Queued => true,
                    StepExecutionStatus::AwaitingAcceptance
                    | StepExecutionStatus::WaitingConfirmation => true,
                    StepExecutionStatus::Failed => {
                        (recovery_handoff && execution.failure.is_some())
                            || crate::workflow_recovery::interrupted_agent_retry_safe(execution)
                            || execution.failure.as_ref().is_some_and(|failure| {
                                failure.automatic_retry_safe()
                                    && ((failure.code == "stale_target"
                                        && crate::publishes_candidate(
                                            &member.instance.plan.document,
                                        ))
                                        || member
                                            .instance
                                            .plan
                                            .document
                                            .scheduling
                                            .retry_error_codes
                                            .contains(&failure.code))
                            })
                    }
                    StepExecutionStatus::WaitingInput | StepExecutionStatus::Cancelled => {
                        recovery_handoff
                    }
                    StepExecutionStatus::NeedsReconciliation => {
                        recovery_handoff || execution.session_id.is_some()
                    }
                    _ => false,
                })
                .collect::<Vec<_>>();

            let selected_steps = executions
                .iter()
                .filter(|e| e.id > after)
                .chain(executions.iter().filter(|e| e.id <= after))
                .take(if matches!(visit, Visit::Root(_)) {
                    usize::MAX
                } else {
                    16
                })
                .copied()
                .collect::<Vec<_>>();
            if selected_steps.is_empty() {
                let _idle = self.store.observe_query("driver.no_candidate");
            }
            let advisory = self.store.advisory_read_scope();
            let mut chosen = None;
            for (looked, e) in selected_steps.into_iter().enumerate() {
                if let Visit::Root(live) = &visit
                    && looked > 0
                    && looked % 16 == 0
                    && !live()?
                {
                    break;
                }
                self.runtime_callback_cursors
                    .lock()
                    .insert(step_key.clone(), e.id.clone());
                // The actual step, change fence, approval and retry evidence
                // are always consulted together by native_step_readiness.
                // Warm only this decision's bounded advisory scope. If the
                // cache refuses a row the normal read still runs.
                if !matches!(visit, Visit::Batch) {
                    let _probe = self.store.observe_query("driver.candidate_facts");
                    self.store.read_resources(&[
                        ResourceKey::new("workflow_step", json!([id, e.id]).to_string()),
                        ResourceKey::new("workflow_change_pending", &id),
                        ResourceKey::new("workflow_confirmations", &e.id),
                        ResourceKey::new(
                            "workflow_logical_retries",
                            json!([member.instance.project_id, id, e.node_id, e.id]).to_string(),
                        ),
                    ])?;
                }
                let resources = WorkflowResources::from_header(
                    self.store.as_ref(),
                    &member.record,
                    &member.instance,
                    &member.header,
                    &e.id,
                )?;
                let ready = {
                    let _span = self.store.observe_query("driver.readiness");
                    self.native_step_readiness(member, &resources)?
                };
                if matches!(visit, Visit::Follow(..)) {
                    if permits("dispatch") && ready["dispatchable"] == true {
                        chosen = Some(("workflow.step.dispatch", Some(resources)));
                    }
                    break;
                }
                if recovery_handoff
                    && row.data["recovery_execution_id"] != e.id
                    && !root.instance.paused
                    && !root.instance.cancel_requested
                    && ready["recovery"]["kind"] != crate::workflow_readiness::STOPPED_BY_PERSON
                    && (e.status == StepExecutionStatus::Cancelled
                        || e.failure
                            .as_ref()
                            .is_none_or(|f| f.code != "child_execution_failed"))
                    && (matches!(
                        ready["recovery"]["status"].as_str(),
                        Some("needs_manager" | "in_flight" | "exhausted" | "external_blocked")
                    ) || ready["source_publication_recovery"]["retry_allowed"] == true
                        // A refusal by the business or the domain: the manager judges it.
                        || (e.status == StepExecutionStatus::Failed
                            && ready["recovery"].is_null()
                            && ready["actions"]["retry"]["allowed"] == true))
                {
                    drop(advisory);
                    self.handoff_rust_recovery(&selected, &root, &resources, &catalog)?;
                    return Ok(None);
                }
                let retry = permits("retry")
                    && (self.rust_retry_ready(&resources, &ready)?
                        || (!recovery_handoff && self.rust_restart_ready(&resources, &ready)?));
                let method = if retry {
                    Some("workflow.step.retry")
                } else if permits("accept") && ready["actions"]["accept"]["allowed"] == true {
                    Some("workflow.step.accept")
                } else if permits("dispatch") && ready["dispatchable"] == true {
                    Some("workflow.step.dispatch")
                } else {
                    None
                };
                if let Some(method) = method {
                    chosen = Some((method, Some(resources)));
                    break;
                }
                let _blocked = self.store.observe_query(match e.status {
                    StepExecutionStatus::WaitingConfirmation => "driver.wait_confirmation",
                    StepExecutionStatus::WaitingInput => "driver.wait_input",
                    StepExecutionStatus::NeedsReconciliation => "driver.wait_reconciliation",
                    _ => "driver.not_ready",
                });
                if spent(1) {
                    break;
                }
            }
            if !matches!(visit, Visit::Follow(..))
                && chosen.is_none()
                && permits("complete")
                && !refused.contains_key(&id)
                && self.native_completion_ready(member)?
            {
                chosen = Some(("workflow.complete", None));
            }
            drop(advisory);
            let Some((method, execution)) = chosen else {
                continue;
            };
            let e = execution.as_ref().map(|r| &r.execution);
            let c = Command {
                command_id: self.unspent_command_id(format!(
                    "rust:{}:{}:{method}:{}:{}",
                    row.id,
                    row.data["epoch"],
                    e.map(|e| e.id.as_str()).unwrap_or(&id),
                    execution
                        .as_ref()
                        .map(|r| r.step.revision)
                        .unwrap_or(member.header.revision)
                ))?,
                target: Some(id.clone()),
                expected_revision: Some(member.record.revision),
                payload: json!({"plan_revision_id":member.instance.active_plan_revision_id,"control_version":member.instance.control_version,"expected_step_revision":execution.as_ref().map(|r|r.step.revision),"step":e.map(|e|&e.step),"execution_id":e.map(|e|&e.id),"input_digest":e.map(|e|&e.input_digest),"outputs":e.map(|e|&e.outputs),"reason":"Rust 驱动选择实际共同就绪集合"}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Driver {
                    driver_id: row.id.clone(),
                    epoch: row.data["epoch"].as_u64().unwrap_or(0),
                },
                Some(member.instance.project_id.clone()),
            );
            if let Visit::Follow(_, live) = &visit
                && !live()?
            {
                return Ok(None);
            }
            let _action = self.store.observe_query(method);
            if let Err(error) = self.execute_in_context(method, c, &context) {
                refused.insert(e.map_or_else(|| id.clone(), |e| e.id.clone()), error);
                if !matches!(visit, Visit::Root(_)) {
                    break;
                }
                // The run again, without that step.
                ids.push_front(id);
                continue;
            }
            actions += 1;
            if let Visit::Follow(..) = visit {
                return Ok(None);
            }
            if matches!(visit, Visit::Root(_))
                && method == "workflow.step.accept"
                && actions < policy.max_actions_per_tick
                && member.record.id == root.record.id
                && permits("dispatch")
                && let Some(execution) = e
                && let Some(hint) = ControlHint::after(
                    member,
                    execution,
                    row.data["epoch"].as_u64().unwrap_or(0),
                    actions,
                )
            {
                self.note_refusal(&selected, &row, refused)?;
                return Ok(Some(hint));
            }
        }
        self.note_refusal(&selected, &row, refused)?;
        Ok(None)
    }

    /// Keeps why a command of this visit was refused. Of several it is always the same one, and
    /// it is written once: a refusal that lasts must not wake the scheduler again and again. What
    /// a moment later can go through is written each time, which brings the root back at once.
    fn note_refusal(
        &self,
        selected: &ResourceSnapshot,
        row: &ConfigurationRecord,
        refused: BTreeMap<Id, Error>,
    ) -> Result<()> {
        let Some(error) = refused.into_values().next() else {
            return Ok(());
        };
        let reason = json!({"code":error.code,"message":error.message});
        let lasting = !error.retryable_conflict();
        let current = one(self.store.as_ref(), "governance", &row.id)?;
        if current.revision != selected.revision || lasting && row.data["reason"] == reason {
            return Ok(());
        }
        let mut data = row.data.clone();
        data["reason"] = reason;
        let mut next = row.clone();
        update_record(&mut next, data);
        let fingerprint = configuration_hash(&next.data);
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!(
                "driver-reason:{}:{}:{fingerprint}",
                row.id, current.revision
            ),
            fingerprint,
            read_set: ReadSet::new(vec![version(&current)])?,
            changes: vec![ResourceChange {
                resource: current.resource,
                value: self.store.encode_runtime_record(&next)?,
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        Ok(())
    }

    /// The open runs of a root, the one after `last` first and `last` at the end.
    fn open_members_after(&self, root: &str, last: &str) -> Result<Vec<Id>> {
        let members = one(self.store.as_ref(), "workflow_open_members", root)?;
        let members = members
            .value
            .ok_or_else(|| err("storage", "未结束的流程成员读取缺失"))?;
        let mut ids: Vec<Id> =
            serde_json::from_value(members).map_err(|e| err("storage", e.to_string()))?;
        let next = ids.partition_point(|id| id.as_str() <= last);
        ids.rotate_left(next);
        Ok(ids)
    }

    fn handoff_rust_recovery(
        &self,
        selected: &ResourceSnapshot,
        root: &WorkflowHeaderFacts,
        blocked: &WorkflowResources,
        catalog: &ConfigurationCatalogSnapshot,
    ) -> Result<()> {
        let driver = restored(self, selected)?;
        let epoch = driver.data["epoch"].as_u64().unwrap_or(0);
        let next_epoch = epoch
            .checked_add(1)
            .filter(|epoch| *epoch <= i64::MAX as u64)
            .ok_or_else(|| err("resource_exhausted", "驱动代次超出范围"))?;
        let command = Command {
            command_id: self.unspent_command_id(format!(
                "rust-recovery-handoff:{}:{}",
                driver.id, selected.revision
            ))?,
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"execution_id":blocked.execution.id, "step_revision":blocked.step.revision}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Driver {
                driver_id: driver.id.clone(),
                epoch,
            },
            Some(root.instance.project_id.clone()),
        );
        let mut commit =
            WorkflowCommit::new(self, "workflow.driver.recovery_handoff", &command, &context)?;
        commit.witness([
            version(selected),
            version(&root.header),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
        ])?;
        commit.witness(blocked.reads.versions().iter().cloned())?;
        let (controller, handoff) = self.prepare_driver_controller(&mut commit, root, catalog)?;
        let mut data = driver.data.clone();
        data["mode"] = json!("agent-workflow");
        data["epoch"] = json!(next_epoch);
        data["controller_id"] = json!(controller);
        data["origin"] = json!(context.actor());
        data["recovery_execution_id"] = json!(blocked.execution.id);
        data["reason"] = json!("自动调度已将异常交给调度 Agent");
        commit.replace_record(selected, driver, data)?;
        let fingerprint = configuration_hash(&("workflow-recovery-handoff/v1", &command));
        let result = json!({"id":controller, "execution_id":blocked.execution.id});
        if let Some((seal, body)) = handoff {
            self.seal_command_changes(
                commit.prepare(&fingerprint, result)?,
                seal,
                &body,
                root.record.scope.clone(),
            )?;
        } else {
            commit.finish(&fingerprint, result)?;
        }
        Ok(())
    }
}

// --- Merged from workflow_driver.rs ---
pub(crate) const DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES: u64 = 30;

pub(crate) fn validate_selection(
    _s: &ProjectState,
    value: &Value,
    _scope: &Scope,
) -> Result<OrchestrationSelection> {
    let selection: OrchestrationSelection = serde_json::from_value(value.clone())
        .map_err(|e| err("invalid_configuration", e.to_string()))?;
    selection.validate()?;
    Ok(selection)
}
