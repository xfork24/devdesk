//! Durable plan activation owns only the selected plan, executions and Tasks.
//! Stop requests and immutable observations precede the final optimistic commit.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    workflow_change_preview::{HUMAN_AUTHORITY, NativePreview},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    workflow_start::queued_execution,
    *,
};
use std::collections::{BTreeMap, BTreeSet};
/// A row the change was not decided on moved between the reads of this pass and its commit,
/// like a step whose check just ended. The next pass reads it again. Only a moved row of the
/// frozen basis means that the change was decided on something else.
fn overtaken(change: &ResourceSnapshot, error: &Error) -> bool {
    let Some(moved) = error
        .context
        .iter()
        .find(|context| context.operation == "verify_read_set")
        .map(|context| &context.details["resource"])
    else {
        return false;
    };
    error.retryable_conflict()
        && !change
            .value
            .as_ref()
            .and_then(|row| row["data"]["basis"].as_array())
            .into_iter()
            .flatten()
            .any(|version| version["resource"] == *moved)
}

/// A plan change that waits until its steps have stopped, as it was last judged.
pub(crate) struct WaitingChange {
    change: ConfigurationRecord,
    /// Everything the judgement rests on. While none of it changes, neither does the judgement.
    reads: ReadSet,
    subtree: Vec<WorkflowResources>,
    /// The steps with an unknown result, by their place in the subtree.
    unknown: Vec<usize>,
}
impl WaitingChange {
    fn unknown(&self) -> Vec<&WorkflowResources> {
        self.unknown.iter().map(|at| &self.subtree[*at]).collect()
    }
}
#[derive(Default)]
pub(crate) struct WaitingChanges(std::sync::Mutex<BTreeMap<Id, Arc<WaitingChange>>>);
impl WaitingChanges {
    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<Id, Arc<WaitingChange>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn get(&self, id: &str) -> Option<Arc<WaitingChange>> {
        self.entries().get(id).cloned()
    }
    fn keep(&self, waiting: WaitingChange) {
        self.entries()
            .insert(waiting.change.id.clone(), Arc::new(waiting));
    }
    fn forget(&self, id: &str) {
        self.entries().remove(id);
    }
    fn retain(&self, open: &BTreeSet<Id>) {
        self.entries().retain(|id, _| open.contains(id));
    }
}
/// The change stands; the next visit goes on with it.
fn passing(error: &Error) -> bool {
    matches!(
        error.code.as_str(),
        "storage_busy" | "workflow_tool_suspended"
    )
}

impl Engine {
    pub(crate) fn native_workflow_change_reconcile(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "计划历史恢复仅供人类维护",
        )?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let root = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程目标"))?,
        )?;
        root.active()?;
        root.guard_request(c, None)?;
        require(!root.instance.paused, "暂停中的流程不能恢复执行")?;
        let change_id = text(&c.payload, "change_id")?;
        let (executions, reads) = self.unchanged_change_executions(&root, &change_id)?;
        let mut commit = WorkflowCommit::new(self, "workflow.change.reconcile", c, context)?;
        commit.authorize(&root)?;
        commit.require_no_change(&root.record.id)?;
        commit.witness(reads.versions().iter().cloned())?;
        let catalog = self.store.configuration_snapshot()?;
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        let mut replaced = vec![];
        for original in &executions {
            let resources = root.step(self, &original.node_id)?;
            let current = &resources.execution;
            require(
                current.status == StepExecutionStatus::Queued
                    && current.inputs.is_empty()
                    && current.input_digest.is_empty()
                    && current.outputs.is_empty()
                    && current.session_id.is_none()
                    && current.turn_id.is_none()
                    && current.tool_call_id.is_none()
                    && current.started.is_none()
                    && current.finished.is_none(),
                "替代执行已启动，不能恢复旧执行",
            )?;
            require(
                !commit.execution_active(&resources)?
                    && !commit.archived_execution_active(original)?,
                "不能恢复活动写者或未知副作用",
            )?;
            let target = one(
                self.store.as_ref(),
                "workflow_step",
                &json!([root.record.id, original.id]).to_string(),
            )?;
            require(
                target.value.is_none() && target.revision > 0,
                "原执行不属于已归档的步骤",
            )?;
            let key = ResourceKey::new("workflow_step_restore", resources.step.resource.id.clone());
            commit.witness(resources.reads.versions().iter().cloned())?;
            commit.witness([
                version(&target),
                ResourceVersion {
                    resource: key.clone(),
                    revision: resources.step.revision,
                },
            ])?;
            commit.change(ResourceChange {
                resource: key,
                value: self
                    .store
                    .encode_configuration_value(&catalog, &json!(original))?,
            })?;
            commit.new_record(
                record(
                    "workflow_execution_history",
                    current.id.clone(),
                    root.record.scope.clone(),
                    current.step.clone(),
                    1,
                    None,
                    json!(current),
                    true,
                ),
                &format!("workflow-history:{}", current.id),
            )?;
            commit.withdraw_superseded_requests(&resources)?;
            commit.new_record(record("workflow_carry_forward",original.id.clone(),root.record.scope.clone(),original.step.clone(),1,None,
                json!({"from_plan":root.instance.active_plan_revision_id,"to_plan":root.instance.active_plan_revision_id,"source_plan":original.plan_revision_id,"execution_id":original.id,"contract_digest":original.contract_digest,"input_digest":original.input_digest,"outputs":original.outputs,"reconciled_change_id":change_id}),true), &format!("carry-forward:{}",original.id))?;
            replaced.push(current.id.clone());
        }
        let mut next = root.instance.as_ref().clone();
        next.control_version += 1;
        commit.header(&root, &next)?;
        let restored_ids = executions.iter().map(|e| &e.id).collect::<Vec<_>>();
        let id = commit.new_record(record("workflow_change_reconciliation",root.record.id.clone(),root.record.scope.clone(),"恢复计划变更中未受影响的执行".into(),1,None,
            json!({"change_id":change_id,"plan_revision_id":root.instance.active_plan_revision_id,"restored_execution_ids":restored_ids,"replaced_execution_ids":replaced,"actor":context.actor()}),true), "change-reconciliation")?;
        commit.decision(
            &root,
            None,
            "change.reconcile",
            "从不可变历史恢复原合同未改变且替代执行尚未启动的已完成执行",
        )?;
        commit.finish(
            fingerprint,
            json!({"id":id,"status":"reconciled","restored_execution_ids":restored_ids}),
        )
    }

    fn workflow_change_activation_basis(
        &self,
        context: &InvocationContext,
        reads: &ReadSet,
    ) -> Result<ReadSet> {
        let WorkflowActor::Controller {
            controller_id,
            session_id,
            turn_id,
            epoch,
        } = context.actor()
        else {
            return Ok(reads.clone());
        };
        // The prepare commit checks the complete native caller read set.
        // Once admitted, call completion and worker cleanup may proceed while
        // activation waits for quiescence. Retain the immutable action grant
        // and stable controller authority instead of those transport versions.
        let mut transient = BTreeSet::from([
            ResourceKey::new("governance", controller_id),
            ResourceKey::new("session", session_id),
            ResourceKey::new("session_live_workers", session_id),
            ResourceKey::new("tool_turn", turn_id),
        ]);
        for original in context.original_authority().versions() {
            if original.resource.kind == "tool_worker" {
                transient.insert(original.resource.clone());
            } else if original.resource.kind == "governance" {
                let selected = one(self.store.as_ref(), "governance", &original.resource.id)?;
                if selected.value.as_ref().is_some_and(|row| {
                    row["type"] == "controller_tool_call"
                        && row["definition_id"] == *controller_id
                        && row["data"]["turn_id"] == *turn_id
                        && row["data"]["method"] == "workflow.change.apply"
                }) {
                    transient.insert(original.resource.clone());
                }
            }
        }
        let authority = one(self.store.as_ref(), "controller_authority", controller_id)?;
        require(
            authority.value.as_ref().is_some_and(|row| {
                row["data"]["epoch"] == *epoch
                    && row["data"]["session_id"] == *session_id
                    && row["data"]["status"] == "active"
            }),
            "原经理授权已变化，不能准备计划变更",
        )?;
        ReadSet::new(
            reads
                .versions()
                .iter()
                .filter(|version| !transient.contains(&version.resource))
                .cloned()
                .collect(),
        )?
        .merge([version(&authority)])
    }

    pub(crate) fn native_workflow_change_command(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let root = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少原流程"))?,
        )?;
        root.active()?;
        root.guard_request(c, None)?;
        let changes: WorkflowChangeSet = serde_json::from_value(c.payload["changeset"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        if changes.operations.iter().any(|op| {
            matches!(
                op,
                WorkflowChangeOperation::SetRuntime { .. }
                    | WorkflowChangeOperation::AdoptProjectRuntime { .. }
            )
        }) {
            let manager = matches!(context.actor(), WorkflowActor::Controller { .. });
            require(
                matches!(context.actor(), WorkflowActor::Human)
                    || manager && changes.saved_runtime().is_some(),
                "只有人类可切换当前流程运行环境。主管只能改用项目当前保存的配置",
            )?;
            changes.validate()?;
        }
        if let Some(configuration_ref) = changes.saved_runtime() {
            if let WorkflowActor::Controller { controller_id, .. } = context.actor() {
                return self.adopt_runtime_as_manager(
                    c,
                    fingerprint,
                    context,
                    &root,
                    &changes,
                    controller_id,
                );
            }
            return self.apply_project_runtime(
                c,
                fingerprint,
                context,
                &root,
                &changes,
                configuration_ref,
            );
        }
        let (preview, facts) = self.prepare_native_change_preview(&root, &changes)?;
        // Any step that went on renews the hash. A signature decides then, because it covers
        // what the change does and gives up.
        let reviewed = c.payload["preview_hash"] == context.review_hash(&preview.preview_hash);
        require(
            reviewed || c.payload["decision_ref"].is_string(),
            "预演已过期，请保留草稿并重新预演",
        )?;
        let mut commit = WorkflowCommit::new(self, "workflow.change.apply", c, context)?;
        commit.authorize(&root)?;
        crate::workflow_segments::guard_scope_change(&mut commit, &root, &preview)?;
        for key in root.instance.plan.document.rework_policies.keys() {
            require(
                preview.plan.document.rework_policies.contains_key(key),
                "计划后继必须保留返工预算身份；调整额度不能删除或重命名策略",
            )?;
        }
        // 引用本流程驳回结论的追加修复只照抄已声明的步骤和门禁，新增的规则不是主管改出来的。
        let rewrites_policies = root.instance.plan.document.rework_policies
            != preview.plan.document.rework_policies
            || root.instance.plan.document.review_policies != preview.plan.document.review_policies;
        let beyond_the_manager = rewrites_policies && changes.cited_repair().is_none()
            || changes
                .operations
                .iter()
                .any(|op| matches!(op, WorkflowChangeOperation::AdoptReworkBaseline { .. }))
            || preview.footprint["replanning"]["authority"] == HUMAN_AUTHORITY;
        if !reviewed || beyond_the_manager && !matches!(context.actor(), WorkflowActor::Human) {
            commit.require_signed_request(&root)?;
        }
        commit.require_no_change(&root.record.id)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        if let WorkflowActor::Controller { controller_id, .. } = context.actor() {
            let actual = one(self.store.as_ref(), "governance", controller_id)?;
            let row = restored(self, &actual)?;
            let controller: WorkflowController = row.decode()?;
            for (_, requirement) in &preview.waivers {
                require(
                    controller
                        .policy
                        .waivable_requirements
                        .contains(requirement),
                    "原控制策略不允许此豁免",
                )?;
            }
            commit.witness([version(&actual)])?;
        }
        // The prepared plan freezes any instance-local sources with the request.
        for source in preview
            .plan
            .definitions
            .values()
            .filter(|r| r.is_definition())
        {
            if let Some(old) = facts.catalog.record(&source.id) {
                require(old == source, "候选源身份内容冲突")?;
            }
        }
        let activation_reads = self.workflow_change_activation_basis(context, &commit.reads)?;
        // Verify the stable token in the prepare transaction as well, before
        // handing its original version to the asynchronous activation.
        commit.witness(activation_reads.versions().iter().cloned())?;
        let basis = ReadSet::new(
            activation_reads
                .versions()
                .iter()
                .filter(|v| {
                    !matches!(
                        v.resource.kind.as_str(),
                        "workflow_header" | "workflow_step" | "workflow_change_pending"
                    )
                })
                .cloned()
                .collect(),
        )?;
        let mut row = record(
            "workflow_change",
            root.record.id.clone(),
            root.record.scope.clone(),
            changes.reason.clone(),
            1,
            None,
            json!({"status":"prepared","changeset":changes,"preview":preview,"actor":context.actor(),"basis":basis,"control_version":root.instance.control_version,"root_instance_id":root.instance.root_instance_id,"origin_command":c}),
            false,
        );
        row.id = commit.object_id("workflow-change")?;
        let id = row.id.clone();
        let key = ResourceKey::new("governance", &id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: self
                .store
                .encode_configuration_record(&facts.catalog, &row)?,
        })?;
        commit.decision(&root, None, "change.prepare", &changes.reason)?;
        commit.finish(fingerprint, json!({"id":id,"status":"prepared"}))
    }
    pub fn drive_workflow_changes(&self) -> Result<()> {
        self.drive_workflow_changes_until(&|| false)
    }
    /// Visits every open change: no later commit announces one that was left out. A change that
    /// still waits for what it waited for costs a comparison of versions.
    pub(crate) fn drive_workflow_changes_until(
        &self,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        // One change that cannot be advanced must not stop the others.
        let mut unexpected = None;
        let mut open = BTreeSet::new();
        for status in ["prepared", "waiting_quiescence"] {
            let mut after = None;
            loop {
                let page =
                    self.store
                        .runtime_record_page("workflow_change", status, after.as_deref())?;
                for id in page.ids {
                    if should_stop() {
                        return unexpected.map_or(Ok(()), Err);
                    }
                    if !open.insert(id.clone()) {
                        continue;
                    }
                    if let Err(error) = self.advance_open_change(&id) {
                        unexpected.get_or_insert(error);
                    }
                }
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
        }
        self.waiting_changes.retain(&open);
        unexpected.map_or(Ok(()), Err)
    }
    fn advance_open_change(&self, id: &str) -> Result<()> {
        if let Some(waiting) = self.waiting_changes.get(id)
            && self.store.unchanged(&waiting.reads)?
        {
            let _still = self.store.observe_query("plan_change.still_waiting");
            match self.inspect_unknown_step_of_change(&waiting.change, &waiting.unknown()) {
                Ok(()) => return Ok(()),
                Err(error) if passing(&error) => return Ok(()),
                // Whether this ends the change is decided on what is stored now.
                Err(_) => self.waiting_changes.forget(id),
            }
        }
        let selected = one(self.store.as_ref(), "governance", id)?;
        let adoption = selected
            .value
            .as_ref()
            .is_some_and(|row| row["data"]["adoption"].is_object());
        if adoption {
            self.advance_runtime_adoption(&selected)
        } else {
            self.advance_or_refuse_change(&selected)
        }
    }
    fn advance_or_refuse_change(&self, selected: &ResourceSnapshot) -> Result<()> {
        let error = match self.advance_native_workflow_change(selected) {
            Ok(()) => return Ok(()),
            Err(error) if passing(&error) || overtaken(selected, &error) => {
                return Ok(());
            }
            Err(error) => error,
        };
        let current = one(self.store.as_ref(), "governance", &selected.resource.id)?;
        if current.revision != selected.revision {
            return Ok(());
        }
        let mut row = restored(self, &current)?;
        let mut data = row.data.clone();
        data["status"] = json!("conflicted");
        data["error"] = json!(error);
        update_record(&mut row, data);
        self.store.commit_changes(&PreparedChangeSet {
            command_id: format!("workflow-change-conflict:{}:{}", row.id, current.revision),
            fingerprint: configuration_hash(&row.data),
            read_set: ReadSet::new(vec![version(&current)])?,
            changes: vec![ResourceChange {
                resource: current.resource,
                value: self.store.encode_runtime_record(&row)?,
            }],
            result: json!({"id":row.id}),
            time: now() as i64,
        })?;
        Ok(())
    }
    fn native_change_subtree(
        &self,
        root: &WorkflowHeaderFacts,
        preview: &NativePreview,
    ) -> Result<(Vec<WorkflowResources>, Vec<ResourceVersion>)> {
        let mut result = vec![];
        let mut groups = vec![];
        let mut todo = vec![];
        for step in root.steps(self, |e| preview.affected.contains(&e.step))? {
            todo.push((step, 0));
        }
        let mut seen = BTreeSet::new();
        while let Some((resources, depth)) = todo.pop() {
            require(
                seen.insert(resources.execution.id.clone()),
                "实际子树存在环",
            )?;
            let group = one(
                self.store.as_ref(),
                "workflow_children_source",
                &resources.execution.id,
            )?;
            groups.push(version(&group));
            if let Some(raw) = &group.value {
                for id in raw["data"]["children"]
                    .as_array()
                    .ok_or_else(|| err("storage", "原子流程集合缺失"))?
                {
                    let child = WorkflowHeaderFacts::read(
                        self,
                        id.as_str()
                            .ok_or_else(|| err("storage", "原子流程 ID 无效"))?,
                    )?;
                    require(
                        child.instance.parent_execution_id.as_deref()
                            == Some(resources.execution.id.as_str()),
                        "原子流程归属不符",
                    )?;
                    for step in child.steps(self, |_| true)? {
                        todo.push((step, depth + 1));
                    }
                }
            }
            result.push(resources);
        }
        Ok((result, groups))
    }
    /// A pending change blocks every other operation on the run, so nobody else would find out
    /// what an affected step with an unknown result did. One step at a time: each inspection
    /// is bound to the revision of the run it started from.
    fn inspect_unknown_step_of_change(
        &self,
        change: &ConfigurationRecord,
        unknown: &[&WorkflowResources],
    ) -> Result<()> {
        let mut next = None;
        for resources in unknown {
            let owner = WorkflowHeaderFacts::read(self, &resources.record.id)?;
            let command = Command {
                command_id: format!(
                    "workflow-change-inspect:{}:{}:{}",
                    change.id, resources.execution.id, resources.step.revision
                ),
                target: Some(owner.record.id.clone()),
                expected_revision: Some(owner.record.revision),
                payload: json!({"change_id":change.id,"execution_id":resources.execution.id}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Coordinator {
                    source_id: change.id.clone(),
                },
                Some(owner.instance.project_id.clone()),
            );
            let mut commit =
                WorkflowCommit::new(self, "runtime.workflow.change.inspect", &command, &context)?;
            let recovery = self.workflow_reconciliation_recovery(&mut commit, resources)?;
            match recovery["status"].as_str() {
                Some("in_flight") => return Ok(()),
                Some("needs_manager")
                    if resources.execution.status == StepExecutionStatus::NeedsReconciliation =>
                {
                    next.get_or_insert((owner, *resources, command));
                }
                _ => {}
            }
        }
        let Some((owner, resources, command)) = next else {
            return Ok(());
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: change.id.clone(),
            },
            Some(owner.instance.project_id.clone()),
        );
        let method = "runtime.workflow.change.inspect";
        let mut commit = WorkflowCommit::new(self, method, &command, &context)?;
        commit.coordinator_origin =
            Some(json!({"kind":"runtime_coordinator","authorization_id":change.id}));
        commit.witness([version(&owner.header)])?;
        self.prepare_native_execution_reconciliation(&mut commit, &owner, resources, false)?;
        commit
            .finish(
                &command_fingerprint(method, &command),
                json!({"id":change.id,"execution_id":resources.execution.id}),
            )
            .map(|_| ())
    }
    fn advance_native_workflow_change(&self, selected: &ResourceSnapshot) -> Result<()> {
        let change = restored(self, selected)?;
        require(change.r#type == "workflow_change", "不是运行计划变更")?;
        let root = WorkflowHeaderFacts::read(self, &change.definition_id)?;
        let changes: WorkflowChangeSet = serde_json::from_value(change.data["changeset"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let preview: NativePreview = serde_json::from_value(change.data["preview"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            !root.instance.cancel_requested
                && root.instance.active_plan_revision_id == changes.plan_revision_id
                && root.instance.control_version == change.data["control_version"],
            "变更的原计划或控制决定已变化",
        )?;
        let c = Command {
            command_id: format!("workflow-change-stage:{}:{}", change.id, selected.revision),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"change_id":change.id}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: change.id.clone(),
            },
            Some(root.instance.project_id.clone()),
        );
        let mut stop = WorkflowCommit::new(self, "runtime.workflow.change.quiesce", &c, &context)?;
        stop.coordinator_origin =
            Some(json!({"kind":"runtime_coordinator","authorization_id":change.id}));
        stop.witness([version(selected), version(&root.header)])?;
        let (subtree, groups) = self.native_change_subtree(&root, &preview)?;
        let mut waiting = false;
        let mut unknown = vec![];
        for (at, resources) in subtree.iter().enumerate() {
            let active = stop.execution_active(resources)?;
            if active {
                waiting = true;
                if !matches!(
                    resources.execution.status,
                    StepExecutionStatus::Completed
                        | StepExecutionStatus::Skipped
                        | StepExecutionStatus::Cancelled
                ) {
                    stop.request_execution_stop(resources, &changes.reason)?;
                }
            }
            if resources
                .execution
                .failure
                .as_ref()
                .is_some_and(|f| f.effect == ExecutionFailureEffect::Unknown)
            {
                waiting = true;
                if !active {
                    unknown.push(at);
                }
            }
        }
        if waiting {
            if change.data["status"] != "waiting_quiescence" {
                let mut data = change.data.clone();
                data["status"] = json!("waiting_quiescence");
                stop.replace_record(selected, change.clone(), data)?;
            }
            let changed = stop.has_changes();
            let reads = stop.reads.clone();
            if changed {
                let fingerprint = configuration_hash(&(
                    "workflow-change-quiesce/v1",
                    &change.id,
                    selected.revision,
                    &stop.reads,
                ));
                stop.finish(
                    &fingerprint,
                    json!({"id":change.id,"status":"waiting_quiescence"}),
                )?;
            }
            let uncertain: Vec<_> = unknown.iter().map(|at| &subtree[*at]).collect();
            match self.inspect_unknown_step_of_change(&change, &uncertain) {
                Err(error) if !passing(&error) => return Err(error),
                _ => {}
            }
            // What was asked to stop, how each affected step stood, and which runs it has. Steps
            // that moved while they were read are no basis to wait on; the next pass reads again.
            let steps = subtree.iter().flat_map(|step| step.reads.versions());
            if !changed && let Ok(reads) = reads.merge(steps.cloned().chain(groups)) {
                self.waiting_changes.keep(WaitingChange {
                    change,
                    reads,
                    subtree,
                    unknown,
                });
            }
            return Ok(());
        }
        // All stop witnesses are kept, while the original business/source
        // versions remain unchanged throughout the wait.
        let actor: WorkflowActor = serde_json::from_value(change.data["actor"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            !matches!(
                actor,
                WorkflowActor::Coordinator { .. } | WorkflowActor::Segment { .. }
            ),
            "计划修改缺少实际原决定者",
        )?;
        let context =
            InvocationContext::workflow(actor.clone(), Some(root.instance.project_id.clone()));
        let c = Command {
            command_id: format!("workflow-change-activate:{}", change.id),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"change_id":change.id,"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version}),
        };
        let mut commit =
            WorkflowCommit::new(self, "runtime.workflow.change.activate", &c, &context)?;
        let basis: ReadSet = serde_json::from_value(change.data["basis"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        commit.witness(basis.versions().iter().cloned())?;
        commit.witness(stop.reads.versions().iter().cloned())?;
        for previous in preview.footprint["executions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let e = root
                .instance
                .steps
                .iter()
                .find(|e| e.id == previous["id"])
                .ok_or_else(|| err("stale_preview", "原受影响执行已替换"))?;
            let actual = json!(e);
            for key in [
                "inputs",
                "input_digest",
                "outputs",
                "contract_digest",
                "node_id",
            ] {
                require(
                    actual[key] == previous[key],
                    "停止期间原输入、产物或合同变化，需要重新预演",
                )?;
            }
        }
        let before = self.store.configuration_snapshot()?;
        let mut catalog = before.state.as_ref().clone();
        commit.rework_policy = changes.cited_repair().map(|(policy, _)| policy.to_owned());
        self.consume_native_rework_budgets(&mut commit, &root, &preview.affected)?;
        for op in &changes.operations {
            if let WorkflowChangeOperation::AdoptReworkBaseline {
                policy,
                used,
                evidence,
            } = op
            {
                require(
                    preview.affected.is_empty(),
                    "采用历史额度基准须保留原执行；后续返工使用独立预演",
                )?;
                let id = crate::workflow_rework::budget_id(&root.instance, policy);
                let selected = one(self.store.as_ref(), "governance", &id)?;
                require(selected.value.is_none(), "已有业务返工计数不能重新起算")?;
                let mut row = record(
                    "workflow_rework_budget",
                    root.instance.owner_id.clone(),
                    root.record.scope.clone(),
                    policy.clone(),
                    1,
                    None,
                    json!({"used":used,"history_baseline_known":true,"evidence":evidence,"actor":actor,"adopted_from_plan":root.instance.active_plan_revision_id}),
                    false,
                );
                row.id = id.clone();
                commit.insert_record(&row)?;
                commit.new_record(record("workflow_rework_baseline",id.clone(),root.record.scope.clone(),policy.clone(),1,None,json!({"used":used,"evidence":evidence,"actor":actor,"change_id":change.id}),true),&format!("rework-baseline:{id}"))?;
            }
        }
        let mut next = root.instance.as_ref().clone();
        next.plan = Arc::new(preview.plan.clone());
        next.workflow_ref = preview.plan.workflow_revision_id.clone();
        next.inputs = preview.inputs.clone();
        next.role_agent_bindings = preview.bindings.clone();
        next.control_version += 1;
        next.status = StepExecutionStatus::Running;
        let mut steps = vec![];
        let mut continued: Vec<(Id, StepExecution)> = vec![];
        for step in &preview.plan.document.steps {
            if preview.aggregation_updates.contains(&step.key) {
                let original = root
                    .instance
                    .steps
                    .iter()
                    .find(|e| e.node_id == step.node_id)
                    .ok_or_else(|| err("stale_preview", "原汇总执行缺失"))?;
                let mut continued = original.clone();
                continued.plan_revision_id.clear();
                continued.status = StepExecutionStatus::Running;
                continued.failure = None;
                continued.finished = None;
                continued.reason = changes.reason.clone();
                steps.push(continued);
                continue;
            }
            if let Some(restored) = preview
                .restored_executions
                .iter()
                .find(|e| e.node_id == step.node_id)
            {
                require(
                    matches!(
                        restored.status,
                        StepExecutionStatus::Completed
                            | StepExecutionStatus::Skipped
                            | StepExecutionStatus::Cancelled
                            | StepExecutionStatus::AwaitingAcceptance
                            | StepExecutionStatus::WaitingConfirmation
                    ) || (restored.status == StepExecutionStatus::Failed
                        && restored
                            .failure
                            .as_ref()
                            .is_some_and(|f| f.effect != ExecutionFailureEffect::Unknown)),
                    "回退不能重新激活旧执行器或未知副作用",
                )?;
                require(
                    !commit.archived_execution_active(restored)?,
                    "回退不能恢复活动写者或未知副作用",
                )?;
                steps.push(restored.clone());
                continue;
            }
            if !preview.affected.contains(&step.key)
                && let Some(old) = root
                    .instance
                    .steps
                    .iter()
                    .find(|e| e.node_id == step.node_id)
            {
                steps.push(old.clone());
                continue;
            }
            let path = root
                .instance
                .steps
                .first()
                .and_then(|e| e.path.rsplit_once('/'))
                .map(|(prefix, _)| format!("{prefix}/{}", step.key))
                .unwrap_or_else(|| format!("/{}", step.key));
            let mut e = queued_execution(
                &root.record.id,
                &next.workflow_ref,
                step,
                stable_object_id(
                    self.store.as_ref(),
                    &change.id,
                    &format!("plan-replacement:{}", step.node_id),
                )?,
                path,
            );
            e.round = root
                .instance
                .steps
                .iter()
                .find(|e| e.node_id == step.node_id)
                .map_or(1, |old| {
                    if old.started.is_some() || old.status != StepExecutionStatus::Queued {
                        old.round + 1
                    } else {
                        old.round
                    }
                });
            e.time_budget = root
                .instance
                .steps
                .iter()
                .find(|old| old.node_id == step.node_id)
                .and_then(|old| old.time_budget.as_ref())
                .zip(step.budget.time_limits.as_ref())
                .map(|(budget, limits)| budget.for_successor(limits));
            if let Some(old) = root
                .instance
                .steps
                .iter()
                .find(|old| old.node_id == step.node_id)
            {
                let same_role = root
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|s| s.node_id == old.node_id)
                    .is_some_and(|s| {
                        crate::step_sessions::same_responsibility(
                            &root.instance.plan.document,
                            s,
                            &next.plan.document,
                            step,
                        )
                    });
                crate::step_sessions::link_successor(old, &mut e, same_role);
                if root
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|s| s.node_id == old.node_id)
                    .is_some_and(|prior| kept_workspace_successor(prior, step, old))
                {
                    // Continue the kept changes with the frozen inputs, as a retry would.
                    e.inputs = old.inputs.clone();
                    e.input_digest = old.input_digest.clone();
                    e.retry_of = Some(old.id.clone());
                    e.round = old.round;
                    continued.push((e.id.clone(), old.clone()));
                }
            }
            if preview.bypassed.contains(&step.key) {
                e.status = StepExecutionStatus::Skipped;
                e.reason = changes.reason.clone();
                if let Some(budget) = e.time_budget.as_mut() {
                    budget.next_deadline_at = None;
                }
            }
            steps.push(e);
        }
        let runtime_change = matches!(
            changes.operations.as_slice(),
            [WorkflowChangeOperation::SetRuntime { .. }]
        );
        if runtime_change {
            // Keep the queued rework's execution identity, feedback, checkpoint and limits.
            // Only its prospective plan reference changes. Completed evidence is immutable.
            for e in &mut steps {
                if e.status == StepExecutionStatus::Queued {
                    e.plan_revision_id.clear();
                }
            }
        }
        next.steps = steps;
        let mut frozen = crate::orchestration::freeze_plan_record(
            &mut next,
            &root.record.scope,
            &changes.reason,
        )?;
        let original_frozen_id = frozen.id.clone();
        frozen.id = stable_object_id(self.store.as_ref(), &change.id, "plan-revision")?;
        next.active_plan_revision_id = frozen.id.clone();
        for e in &mut next.steps {
            if e.plan_revision_id == original_frozen_id {
                e.plan_revision_id = frozen.id.clone();
            }
        }
        commit.initialize_rework_budgets(
            &next,
            &root.record.scope,
            Some(&root.instance.plan.document),
        )?;
        for (id, old) in &continued {
            let successor = next
                .steps
                .iter()
                .find(|e| &e.id == id)
                .ok_or_else(|| err("storage", "延期后继执行缺失"))?;
            let mut handoff = record(
                "workflow_retry_workspace",
                successor.id.clone(),
                root.record.scope.clone(),
                "延长时限后继续原工作区".into(),
                1,
                None,
                kept_workspace_handoff(old, successor, &change.id)?,
                true,
            );
            handoff.id = format!("workflow-retry-workspace:{}", successor.id);
            commit.insert_record(&handoff)?;
        }
        frozen.data["plan"] = json!(next.plan);
        // The plan keeps naming the selection its roles run on.
        let selection = self.plan_runtime_source(&root)?;
        if runtime_change {
            let seen =
                crate::standards::project_configuration(&before.state, &root.instance.project_id);
            frozen.data["runtime_switch"] = json!(change.id);
            frozen.data["runtime_configuration"] = json!({"configuration_ref":selection["configuration_ref"],
                "change_id":change.id,"temporary":true,"instead_of":seen.map(|row| &row.id)});
        } else if selection["change_id"].is_string() {
            frozen.data["runtime_configuration"] = json!({"configuration_ref":selection["configuration_ref"],
                "change_id":selection["change_id"],"temporary":selection["temporary"],
                "instead_of":selection["instead_of"]});
        }
        frozen.content_hash = content_digest(&frozen.refs, &frozen.data);
        register_template_members(&mut catalog, template_catalog_generation(&before.state));
        let candidate =
            ConfigurationCatalogSnapshot::new(catalog, before.revision, before.repository_ready)?;
        let publication =
            prepare_configuration_publication(self.store.as_ref(), &before, &candidate)?;
        commit.witness(publication.read_set.versions().iter().cloned())?;
        for change in publication.changes {
            commit.change(change)?;
        }
        let key = ResourceKey::new("governance", &frozen.id);
        commit.witness([ResourceVersion {
            resource: key.clone(),
            revision: 0,
        }])?;
        commit.change(ResourceChange {
            resource: key,
            value: self
                .store
                .encode_configuration_record(&candidate, &frozen)?,
        })?;
        let mut used = BTreeSet::new();
        for original in &root.instance.steps {
            let resources = root.step(self, &original.id)?;
            // Every request names the plan it was made under, so a step the
            // change leaves alone needs a fresh request as well.
            commit.withdraw_superseded_requests(&resources)?;
            if let Some(replacement) = next
                .steps
                .iter_mut()
                .find(|e| e.node_id == original.node_id)
            {
                used.insert(replacement.id.clone());
                if replacement.id == original.id {
                    commit.witness(resources.reads.versions().iter().cloned())?;
                    if runtime_change && original.status == StepExecutionStatus::Queued {
                        commit.step(&resources, replacement)?;
                    }
                    if preview.aggregation_updates.contains(&original.step) {
                        commit.new_record(
                            record(
                                "workflow_execution_history",
                                original.id.clone(),
                                root.record.scope.clone(),
                                original.step.clone(),
                                1,
                                None,
                                json!(original),
                                true,
                            ),
                            &format!("workflow-history:{}", original.id),
                        )?;
                        commit.new_record(record("workflow_aggregation_amendment", original.id.clone(), root.record.scope.clone(), changes.reason.clone(), 1, None, json!({"from_plan":original.plan_revision_id,"to_plan":replacement.plan_revision_id,"from_contract":original.contract_digest,"to_contract":replacement.contract_digest,"children_unchanged":true,"change_id":change.id,"actor":actor}), true), &format!("aggregation-amendment:{}", original.id))?;
                        commit.step(&resources, replacement)?;
                    }
                } else {
                    commit.new_record(
                        record(
                            "workflow_execution_history",
                            original.id.clone(),
                            root.record.scope.clone(),
                            original.step.clone(),
                            1,
                            None,
                            json!(original),
                            true,
                        ),
                        &format!("workflow-history:{}", original.id),
                    )?;
                    let target = one(
                        self.store.as_ref(),
                        "workflow_step",
                        &json!([root.record.id, replacement.id]).to_string(),
                    )?;
                    require(target.value.is_none(), "恢复或替换的执行已经存在")?;
                    let key = ResourceKey::new(
                        if target.revision > 0 {
                            "workflow_step_restore"
                        } else {
                            "workflow_step_replace"
                        },
                        resources.step.resource.id.clone(),
                    );
                    commit.witness(resources.reads.versions().iter().cloned())?;
                    commit.witness([
                        ResourceVersion {
                            resource: key.clone(),
                            revision: resources.step.revision,
                        },
                        version(&target),
                    ])?;
                    commit.change(ResourceChange {
                        resource: key,
                        value: self
                            .store
                            .encode_configuration_value(&candidate, &json!(replacement))?,
                    })?;
                }
            } else {
                commit.new_record(
                    record(
                        "workflow_execution_history",
                        original.id.clone(),
                        root.record.scope.clone(),
                        original.step.clone(),
                        1,
                        None,
                        json!(original),
                        true,
                    ),
                    &format!("workflow-history:{}", original.id),
                )?;
                let key =
                    ResourceKey::new("workflow_step_delete", resources.step.resource.id.clone());
                commit.witness(resources.reads.versions().iter().cloned())?;
                commit.witness([ResourceVersion {
                    resource: key.clone(),
                    revision: resources.step.revision,
                }])?;
                commit.change(ResourceChange {
                    resource: key,
                    value: Value::Null,
                })?;
            }
        }
        for e in next.steps.iter().filter(|e| !used.contains(&e.id)) {
            let key = ResourceKey::new(
                "workflow_step_create",
                json!([root.record.id, e.id]).to_string(),
            );
            commit.witness([ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?;
            commit.change(ResourceChange {
                resource: key,
                value: self.store.encode_runtime_value(&json!(e))?,
            })?;
        }
        for e in next
            .steps
            .iter()
            .filter(|e| e.plan_revision_id != next.active_plan_revision_id)
        {
            commit.new_record(record("workflow_carry_forward",e.id.clone(),root.record.scope.clone(),e.step.clone(),1,None,json!({"from_plan":root.instance.active_plan_revision_id,"to_plan":next.active_plan_revision_id,"source_plan":e.plan_revision_id,"execution_id":e.id,"contract_digest":e.contract_digest,"input_digest":e.input_digest,"outputs":e.outputs,"invocation_timeout_extended":preview.budget_updates.contains(&e.step),"reverted_change_id":preview.reverted_change_id}),true),&format!("carry-forward:{}",e.id))?;
        }
        if let Some(parent) = &root.instance.parent_execution_id {
            commit.new_record(record("workflow_child_override",parent.clone(),root.record.scope.clone(),changes.reason.clone(),1,None,json!({"child_instance_id":root.record.id,"from_plan":root.instance.active_plan_revision_id,"change_id":change.id,"actor":actor}),true),"child-override")?;
        }
        for e in next
            .steps
            .iter()
            .filter(|e| preview.bypassed.contains(&e.step))
        {
            commit.decision(&root, Some(e), "bypass", &changes.reason)?;
        }
        for (node, requirement) in &preview.waivers {
            commit.new_record(record("workflow_waiver",root.record.id.clone(),root.record.scope.clone(),changes.reason.clone(),1,None,json!({"plan_revision_id":next.active_plan_revision_id,"node_id":node,"requirement":requirement,"actor":actor,"change_id":change.id}),true),&format!("waiver:{node}:{requirement}"))?;
        }
        let _ = &changes;
        let mut children = BTreeSet::new();
        for resources in subtree
            .iter()
            .filter(|resources| resources.record.id != root.record.id)
        {
            commit.withdraw_superseded_requests(resources)?;
            if children.insert(resources.record.id.clone()) {
                let child = WorkflowHeaderFacts {
                    record: resources.record.clone(),
                    instance: resources.instance.clone(),
                    header: resources.header.clone(),
                };
                let mut cancelled = child.instance.as_ref().clone();
                cancelled.cancel_requested = true;
                cancelled.paused = false;
                cancelled.status = StepExecutionStatus::Cancelled;
                commit.header(&child, &cancelled)?;
            }
        }
        // Encode the new header against the new canonical source publication.
        let header = ResourceChange {
            resource: root.header.resource.clone(),
            value: {
                let mut data = json!(next);
                data.as_object_mut().unwrap().remove("steps");
                self.store.encode_configuration_value(&candidate, &data)?
            },
        };
        commit.witness([version(&root.header)])?;
        commit.change(header)?;
        if root.record.id == root.instance.root_instance_id {
            let selected = one(self.store.as_ref(), "workflow_driver_root", &root.record.id)?;
            if selected.value.is_some() {
                let driver = restored(self, &selected)?;
                let actual = ResourceSnapshot {
                    resource: ResourceKey::new("governance", &driver.id),
                    revision: selected.revision,
                    value: selected.value,
                };
                let mut data = driver.data.clone();
                data["policy"] = json!(next.plan.document.scheduling);
                commit.replace_record(&actual, driver, data)?;
            }
        }
        if root.record.id == root.instance.root_instance_id {
            let selected = one(
                self.store.as_ref(),
                "controller_owner_source",
                &json!([root.instance.owner_id, false]).to_string(),
            )?;
            commit.witness([version(&selected)])?;
            if selected.value.is_some() {
                let row = restored(self, &selected)?;
                let mut controller: WorkflowController = row.decode()?;
                if controller.root_instance_id.as_deref() == Some(root.record.id.as_str()) {
                    let budget = crate::controller_definitions::manager_scheduling_budget(
                        &candidate.state,
                        &next,
                    );
                    controller.policy = profile_control_policy(
                        &candidate.state,
                        &controller.harness_permission_ref,
                        Some(&budget),
                    )?;
                    controller.policy_digest = configuration_hash(&controller.policy);
                    if runtime_change {
                        controller.role_runtime_binding = next
                            .plan
                            .role_runtime_bindings
                            .get(&controller.role_ref)
                            .cloned();
                    }
                    let actual = ResourceSnapshot {
                        resource: ResourceKey::new("governance", &row.id),
                        revision: selected.revision,
                        value: selected.value,
                    };
                    commit.replace_record(&actual, row, json!(controller))?;
                }
            }
        }
        let mut data = change.data.clone();
        data["status"] = json!("applied");
        data["new_plan_revision_id"] = json!(next.active_plan_revision_id);
        commit.replace_record(selected, change.clone(), data)?;
        commit.decision(&root, None, "change", &changes.reason)?;
        let fingerprint = configuration_hash(&(
            "native-plan-activation/v1",
            &change.id,
            &preview.preview_hash,
        ));
        commit.finish(&fingerprint,json!({"id":change.id,"status":"applied","plan_revision_id":next.active_plan_revision_id}))?;
        Ok(())
    }
}

/// A plan change that only extends a timed-out writer's limit continues the
/// workspace that writer kept, the way a technical retry does.
fn kept_workspace_successor(
    prior: &StepDefinition,
    next: &StepDefinition,
    old: &StepExecution,
) -> bool {
    !next.access.writable_paths.is_empty()
        && crate::workflow_recovery::interrupted_agent_retry_safe(old)
        && crate::workflow_change_preview::stopped_agent_timeout(prior, next, old)
}

/// The kept checkpoint is bound to the stopped attempt's plan and contract. The
/// amendment names exactly which successor plan and contract may continue it.
fn kept_workspace_handoff(
    old: &StepExecution,
    successor: &StepExecution,
    change_id: &str,
) -> Result<Value> {
    let checkpoint = old
        .failure
        .as_ref()
        .map(|failure| failure.source_ref.clone())
        .ok_or_else(|| err("storage", "原执行缺少工作区记录"))?;
    Ok(json!({
        "previous_execution_id": old.id,
        "checkpoint_id": checkpoint,
        "amendment": {
            "kind": "timeout_extension",
            "change_id": change_id,
            "from_plan_revision_id": old.plan_revision_id,
            "to_plan_revision_id": successor.plan_revision_id,
            "from_contract_digest": old.contract_digest,
            "to_contract_digest": successor.contract_digest,
        },
    }))
}

#[cfg(test)]
mod kept_workspace_tests {
    use super::*;

    fn writer() -> (StepDefinition, StepExecution) {
        let prior: StepDefinition = serde_json::from_value(json!({
            "key":"implement","node_id":"implement-1","stage":"build","name":"Implement",
            "executor":{"type":"agent","role_ref":"developer:1"},
            "access":{"writable_paths":["."]}
        }))
        .unwrap();
        let old: StepExecution = serde_json::from_value(json!({
            "step":"implement","node_id":"implement-1","id":"old","workflow_instance_id":"w",
            "workflow_revision_id":"v","plan_revision_id":"plan-1","contract_digest":"c1",
            "path":"implement","round":2,"sequence":1,
            "status":"failed","input_digest":"input","inputs":{},"outputs":{},
            "started":10,"finished":310010,"reason":"deadline",
            "failure":{"kind":"technical","effect":"applied","code":"agent_interrupted_retryable",
                "message":"stopped","source_ref":"checkpoint-1"}
        }))
        .unwrap();
        (prior, old)
    }

    #[test]
    fn only_a_pure_timeout_extension_of_a_kept_writer_continues_its_workspace() {
        let (prior, old) = writer();
        let mut next = prior.clone();
        next.budget.timeout_seconds = 3600;
        assert!(kept_workspace_successor(&prior, &next, &old));
        let mut reader = prior.clone();
        reader.access.writable_paths.clear();
        let mut longer_reader = reader.clone();
        longer_reader.budget.timeout_seconds = 3600;
        assert!(!kept_workspace_successor(&reader, &longer_reader, &old));
        let mut restarted = old.clone();
        restarted.failure.as_mut().unwrap().code = "agent_workspace_restart".into();
        assert!(!kept_workspace_successor(&prior, &next, &restarted));
        let mut role = next.clone();
        role.executor =
            serde_json::from_value(json!({"type":"agent","role_ref":"other:1"})).unwrap();
        assert!(!kept_workspace_successor(&prior, &role, &old));
    }

    #[test]
    fn the_handoff_binds_the_checkpoint_to_the_amended_plan_and_contract() {
        let (_, old) = writer();
        let mut successor = old.clone();
        successor.id = "new".into();
        successor.plan_revision_id = "plan-2".into();
        successor.contract_digest = "c2".into();
        let data = kept_workspace_handoff(&old, &successor, "change-1").unwrap();
        assert_eq!(data["previous_execution_id"], "old");
        assert_eq!(data["checkpoint_id"], "checkpoint-1");
        assert_eq!(
            data["amendment"],
            json!({"kind":"timeout_extension","change_id":"change-1",
                "from_plan_revision_id":"plan-1","to_plan_revision_id":"plan-2",
                "from_contract_digest":"c1","to_contract_digest":"c2"})
        );
    }

    #[test]
    fn a_change_overtaken_by_an_unrelated_step_is_tried_again() {
        // A check of a step ended between the reads and the commit of an approved change. The
        // change was not decided on that step, so it must not be given up.
        let key = |kind: &str, id: &str| ResourceKey::new(kind, id);
        let change = ResourceSnapshot {
            resource: key("governance", "change"),
            revision: 3,
            value: Some(json!({"data":{"basis":[
                {"resource":key("workflow_instance", "root"),"revision":7}]}})),
        };
        let conflict = |moved: ResourceKey| {
            err("revision_conflict", "资源版本已变化")
                .technical_not_applied()
                .with_context(
                    "verify_read_set",
                    json!({"resource":moved,
                    "expected_revision":4,"actual_revision":5}),
                )
        };
        assert!(overtaken(&change, &conflict(key("workflow_step", "s1"))));
        assert!(!overtaken(
            &change,
            &conflict(key("workflow_instance", "root"))
        ));
        assert!(!overtaken(
            &change,
            &err("revision_conflict", "计划修订已变化")
        ));
    }
}
