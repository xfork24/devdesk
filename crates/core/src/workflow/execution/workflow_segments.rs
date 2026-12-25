//! Finite delegation consumes its own operation budget in the step commit.
use crate::{
    concurrency::*,
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::{WorkflowResources, version},
    *,
};
#[path = "scoped_segments.rs"]
mod scoped_segments;
pub(crate) use scoped_segments::{
    authorize_scope, compatible, guard_scope_action, guard_scope_change,
};
pub(crate) fn segment_driver_matches(driver: Option<&Value>, grant: &Value) -> bool {
    match driver {
        Some(d) => {
            d["id"] == grant["driver_id"]
                && d["data"]["epoch"] == grant["driver_epoch"]
                && d["data"]["mode"] == grant["driver_mode"]
        }
        None => grant["driver_id"].is_null(),
    }
}
impl Engine {
    /// The same predicate is used when offering, granting and committing work.
    pub(crate) fn segment_coverage(
        &self,
        member: &WorkflowHeaderFacts,
        driver: &Value,
        controller: &str,
        epoch: u64,
    ) -> Result<ResourceSnapshot> {
        one(
            self.store.as_ref(),
            "workflow_delegated_nodes",
            &json!([
                member.record.id,
                driver["id"],
                member.instance.active_plan_revision_id,
                controller,
                epoch,
                driver["data"]["epoch"]
            ])
            .to_string(),
        )
    }

    /// Advisory work list for the current manager, across the whole live workflow tree.
    /// Every dispatch still goes through the original authority and readiness checks.
    pub(crate) fn manager_pending_dispatch(
        &self,
        root_id: &str,
        controller_id: &str,
        controller: &WorkflowController,
    ) -> Result<Vec<Value>> {
        if !controller.policy.allowed_operations.contains("dispatch")
            || controller.policy.human_operations.contains("dispatch")
        {
            return Ok(vec![]);
        }
        let driver = one(self.store.as_ref(), "workflow_driver_root", root_id)?;
        let Some(driver) = driver.value.filter(|row| {
            agent_driver(&row["data"]["mode"]) && row["data"]["controller_id"] == controller_id
        }) else {
            return Ok(vec![]);
        };
        // A stopped segment no longer owns the step. Rework may have delivered
        // a new result, with no dispatchable successor until someone accepts it.
        let may_accept = controller.policy.allowed_operations.contains("accept")
            && !controller.policy.human_operations.contains("accept");
        let candidate = |status: &StepExecutionStatus| {
            *status == StepExecutionStatus::Queued
                || (may_accept && *status == StepExecutionStatus::AwaitingAcceptance)
        };
        let mut pending = vec![];
        let mut after = String::new();
        loop {
            let page = self.native_workflow_members(root_id, &after)?;
            let Some(last) = page.last() else { break };
            after.clone_from(last);
            for id in page {
                let member = WorkflowHeaderFacts::read(self, &id)?;
                let workflow = &member.instance;
                if workflow.paused
                    || workflow.cancel_requested
                    || matches!(
                        workflow.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                    )
                    || !workflow.steps.iter().any(|step| candidate(&step.status))
                {
                    continue;
                }
                let covered =
                    self.member_segment_nodes(&member, Some(&driver), controller_id, controller)?;
                let mut steps = vec![];
                for step in workflow
                    .steps
                    .iter()
                    .filter(|step| candidate(&step.status) && !covered.contains(&step.node_id))
                {
                    let resources = member.step(self, &step.id)?;
                    let ready = self.native_step_readiness(&member, &resources)?;
                    let accept = step.status == StepExecutionStatus::AwaitingAcceptance
                        && ready["actions"]["accept"]["allowed"] == true;
                    if ready["dispatchable"] == true || accept {
                        let mut item = json!({"execution_id":step.id,"step":step.step,"step_revision":resources.step.revision});
                        if accept {
                            item["action"] = json!("accept");
                        }
                        steps.push(item);
                        if steps.len() == 32 {
                            break;
                        }
                    }
                }
                if !steps.is_empty() {
                    let mut item = json!({"instance_id":id,"expected_revision":member.record.revision,
                        "plan_revision_id":workflow.active_plan_revision_id,"control_version":workflow.control_version,"steps":steps});
                    let document = &workflow.plan.document;
                    if document.has_phases() {
                        let phases = document
                            .stages
                            .iter()
                            .filter(|phase| {
                                document.steps.iter().any(|op| {
                                    op.stage == phase.key
                                        && steps.iter().any(|s| s["step"] == op.key)
                                })
                            })
                            .map(|stage| &stage.key)
                            .collect::<Vec<_>>();
                        item["dispatch_phases"] = json!(phases);
                    }
                    pending.push(item);
                    if pending.len() == 16 {
                        return Ok(pending);
                    }
                }
            }
        }
        Ok(pending)
    }

    /// Queued steps held back by a prerequisite outside the workflow (an
    /// operator publishing an entry, binding a service or signing a grant).
    /// Nothing in the workflow changes when that prerequisite is met, so no
    /// event can wake a manager that is waiting for it: the manager's wait
    /// registers these steps and the platform watches them instead.
    pub(crate) fn manager_externally_held(&self, root_id: &str) -> Result<Vec<Value>> {
        let Some(reader) = self.domain_reader.as_ref() else {
            return Ok(vec![]);
        };
        let mut held = vec![];
        let mut after = String::new();
        loop {
            let page = self.native_workflow_members(root_id, &after)?;
            let Some(last) = page.last() else { break };
            after.clone_from(last);
            for id in page {
                let member = WorkflowHeaderFacts::read(self, &id)?;
                let workflow = &member.instance;
                if workflow.paused
                    || workflow.cancel_requested
                    || matches!(
                        workflow.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                    )
                {
                    continue;
                }
                for step in workflow
                    .steps
                    .iter()
                    .filter(|step| step.status == StepExecutionStatus::Queued)
                {
                    let resources = member.step(self, &step.id)?;
                    if reader
                        .step_external_block_reason(self, &resources)
                        .is_some()
                    {
                        held.push(json!({"instance_id":id,"execution_id":step.id}));
                    }
                }
            }
        }
        Ok(held)
    }

    /// Splits a manager's registered watch: the steps still held, and the ones
    /// whose prerequisite was met while they stayed queued.
    pub(crate) fn manager_external_watch(
        &self,
        watch: &[Value],
    ) -> Result<(Vec<Value>, Vec<Value>)> {
        let Some(reader) = self.domain_reader.as_ref() else {
            return Ok((vec![], vec![]));
        };
        let (mut held, mut released) = (vec![], vec![]);
        for entry in watch {
            let (Some(instance), Some(execution)) = (
                entry["instance_id"].as_str(),
                entry["execution_id"].as_str(),
            ) else {
                continue;
            };
            let member = WorkflowHeaderFacts::read(self, instance)?;
            let workflow = &member.instance;
            let queued = !workflow.paused
                && !workflow.cancel_requested
                && workflow
                    .steps
                    .iter()
                    .any(|step| step.id == execution && step.status == StepExecutionStatus::Queued);
            if !queued {
                // Dispatched, cancelled or replaced by other means: its own
                // events reach the manager, there is nothing left to watch.
                continue;
            }
            let resources = member.step(self, execution)?;
            if reader
                .step_external_block_reason(self, &resources)
                .is_some()
            {
                held.push(entry.clone());
            } else {
                released.push(entry.clone());
            }
        }
        Ok((held, released))
    }

    fn segment_test_rework_witnesses(
        &self,
        root: &WorkflowHeaderFacts,
        segment: &ConfigurationRecord,
        nodes: &[Value],
    ) -> Result<Option<Vec<ResourceVersion>>> {
        let blocked = segment.data["blocked_execution_id"].as_str();
        for producer in &root.instance.steps {
            let Some(rework) = &producer.rework else {
                continue;
            };
            if producer.status != StepExecutionStatus::Completed
                || !nodes.iter().any(|node| node == &producer.node_id)
                || !matches!(
                    rework.assessment["kind"].as_str(),
                    Some("test_support" | "red_coverage")
                )
                || !rework.assessment["preserved_red_step"].is_null()
            {
                continue;
            }
            let (Some(failed), Some(report)) = (
                rework.assessment["failed_execution_id"].as_str(),
                rework.assessment["failed_test_report_id"].as_str(),
            ) else {
                continue;
            };
            if blocked.is_some_and(|id| id != failed) {
                continue;
            }
            let Some(successor) = root.instance.steps.iter().find(|step| {
                nodes.iter().any(|node| node == &step.node_id)
                    && step
                        .rework
                        .as_ref()
                        .is_some_and(|context| context.previous_execution_id == failed)
            }) else {
                continue;
            };
            let original = one(self.store.as_ref(), "workflow_history_source", failed)?;
            let Some(record) = original.value.as_ref() else {
                continue;
            };
            let history = &record["data"];
            if record["immutable"] == true
                && record["definition_id"] == failed
                && history["workflow_instance_id"] == root.record.id
                && history["node_id"] == successor.node_id
                && history["plan_revision_id"] == root.instance.active_plan_revision_id
                && history["status"] == "awaiting_acceptance"
                && history["outputs"]
                    .as_object()
                    .is_some_and(|outputs| outputs.values().any(|id| id == report))
            {
                let producer = root.step(self, &producer.id)?;
                let successor = root.step(self, &successor.id)?;
                let mut witnesses = vec![
                    version(&original),
                    version(&producer.step),
                    version(&successor.step),
                ];
                // Before the stop recorded an execution ID, the dispatch
                // decision is the link from the failed run to this grant.
                if blocked.is_none() {
                    let dispatch = one(
                        self.store.as_ref(),
                        "workflow_dispatch_source",
                        &json!([failed, root.instance.active_plan_revision_id]).to_string(),
                    )?;
                    let Some(decision_id) = dispatch
                        .value
                        .as_ref()
                        .and_then(|value| value["data"]["decision_id"].as_str())
                    else {
                        continue;
                    };
                    let decision = one(self.store.as_ref(), "governance", decision_id)?;
                    if !decision.value.as_ref().is_some_and(|record| {
                        record["type"] == "workflow_decision"
                            && record["immutable"] == true
                            && record["data"]["operation"] == "dispatch"
                            && record["data"]["instance_id"] == root.record.id
                            && record["data"]["execution_id"] == failed
                            && record["data"]["actor"]
                                == json!({
                                    "kind": "segment", "authorization_id": segment.id,
                                })
                    }) {
                        continue;
                    }
                    witnesses.extend([version(&dispatch), version(&decision)]);
                }
                return Ok(Some(witnesses));
            }
        }
        Ok(None)
    }

    fn segment_recovery_witnesses(
        &self,
        root: &WorkflowHeaderFacts,
        segment: &ConfigurationRecord,
    ) -> Result<Option<Vec<ResourceVersion>>> {
        let blocked = segment.data["blocked_execution_id"].as_str();
        let nodes = segment.data["node_ids"]
            .as_array()
            .ok_or_else(|| err("storage", "原委托节点缺失"))?;
        if segment.data["reason"] == "步骤完成条件尚未满足"
            && let Some(witnesses) = self.segment_test_rework_witnesses(root, segment, nodes)?
        {
            return Ok(Some(witnesses));
        }
        for current in &root.instance.steps {
            if !nodes.iter().any(|node| node == &current.node_id) {
                continue;
            }
            // Subflow recovery updates the same parent execution instead of
            // creating a replacement. Its normal acceptance still verifies
            // the child's current completion proof.
            if blocked == Some(current.id.as_str())
                && segment.data["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with("实际子流程执行未成功"))
                && matches!(
                    current.status,
                    StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::WaitingConfirmation
                        | StepExecutionStatus::Completed
                )
                && current.failure.is_none()
                && root.instance.plan.document.steps.iter().any(|step| {
                    step.node_id == current.node_id
                        && matches!(step.executor, StepExecutor::Workflow { .. })
                })
            {
                let recovered = root.step(self, &current.id)?;
                return Ok(Some(vec![version(&recovered.step)]));
            }
            let Some(previous) = current.retry_of.as_deref() else {
                continue;
            };
            if matches!(
                current.status,
                StepExecutionStatus::Failed
                    | StepExecutionStatus::Cancelled
                    | StepExecutionStatus::NeedsReconciliation
                    | StepExecutionStatus::WaitingInput
            ) || blocked.is_some_and(|id| id != previous)
            {
                continue;
            }
            let original = one(self.store.as_ref(), "workflow_history_source", previous)?;
            let Some(record) = original.value.as_ref() else {
                continue;
            };
            let history = &record["data"];
            if record["definition_id"] != previous
                || history["workflow_instance_id"] != root.record.id
                || history["node_id"] != current.node_id
                || history["plan_revision_id"] != root.instance.active_plan_revision_id
                || history["status"] != "failed"
                || (blocked.is_none()
                    && !((history["reason"] == segment.data["reason"]
                        && history["failure"]["code"] == "output_invalid")
                        || (segment.data["reason"] == "实际 Agent 轮次失败"
                            && history["failure"]["code"] == "agent_failed_not_applied"
                            && history["failure"]["effect"] == "not_applied")
                        || (segment.data["reason"] == "步骤完成条件尚未满足"
                            && matches!(
                                history["failure"]["code"].as_str(),
                                Some(
                                    "project_regression_environment"
                                        | "project_regression_assertion"
                                )
                            )
                            && history["failure"]["effect"] == "not_applied")))
            {
                continue;
            }
            let retry = root.step(self, &current.id)?;
            return Ok(Some(vec![version(&original), version(&retry.step)]));
        }
        Ok(None)
    }

    pub(crate) fn native_segment_dispatch(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        require(
            matches!(
                context.actor(),
                WorkflowActor::Human | WorkflowActor::Controller { .. }
            ),
            "委托需要实际人类或原经理决定",
        )?;
        let root = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程"))?,
        )?;
        root.active()?;
        root.guard_request(c, None)?;
        let mut commit = WorkflowCommit::new(self, "workflow.segment.dispatch", c, context)?;
        commit.authorize(&root)?;
        commit.require_no_change(&root.record.id)?;
        commit.witness([version(&root.header)])?;
        let keys: Vec<Id> = serde_json::from_value(c.payload["steps"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        require(
            !keys.is_empty() && keys.len() <= 32,
            "委托需要 1 至 32 个确切节点",
        )?;
        let document = &root.instance.plan.document;
        let phases = document
            .stages
            .iter()
            .filter(|stage| stage.dispatch.is_some() && keys.contains(&stage.key))
            .map(|stage| &stage.key)
            .collect::<Vec<_>>();
        let keys = document.dispatch_operations(keys)?;
        let mut nodes = std::collections::BTreeSet::new();
        let mut needed_operations = 0u64;
        for key in keys {
            let e = root.step(self, &key)?;
            let step = root
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.node_id == e.execution.node_id)
                .ok_or_else(|| err("not_found", "委托步骤合同缺失"))?;
            require(
                (step.confirmation == ConfirmationPolicy::Automatic
                    || c.payload["include_human"] == true)
                    && nodes.insert(step.node_id.clone()),
                "委托节点重复或未显式允许人审节点执行",
            )?;
            scoped_segments::guard_assignment(&mut commit, &e)?;
            commit.witness(e.reads.versions().iter().cloned())?;
            if !matches!(
                e.execution.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Skipped
            ) {
                needed_operations += if e.execution.status == StepExecutionStatus::Queued {
                    2
                } else {
                    1
                };
                if c.payload["prepare_human_requests"] == true
                    && step.confirmation == ConfirmationPolicy::Human
                {
                    needed_operations += 1;
                }
            }
        }
        let driver = one(
            self.store.as_ref(),
            "workflow_driver_root",
            &root.instance.root_instance_id,
        )?;
        let actual = driver.value.as_ref();
        let prepare_human = c.payload["prepare_human_requests"] == true;
        let complete_instance = c.payload["complete_instance"] == true;
        require(
            !(prepare_human || complete_instance)
                || needed_operations + u64::from(complete_instance) <= 64,
            "自动准备与收尾超出有界委托操作预算，请先缩小执行批次",
        )?;
        require(
            !prepare_human || c.payload["include_human"] == true,
            "准备审批请求需要显式包含 Human 节点",
        )?;
        // A resumed grant can rely on terminal executions, without acquiring
        // dispatch/accept authority over those nodes or any later rework.
        let mut prior = std::collections::BTreeMap::new();
        if complete_instance {
            for e in root
                .instance
                .steps
                .iter()
                .filter(|e| !nodes.contains(&e.node_id))
            {
                let facts = root.step(self, &e.id)?;
                require(
                    matches!(
                        facts.execution.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                    ),
                    "自动完成须覆盖所有未结束节点。只委托其中一部分时请省略 complete_instance",
                )?;
                commit.witness([version(&facts.step)])?;
                prior.insert(&e.node_id, &e.id);
            }
        }
        if let WorkflowActor::Controller { controller_id, .. } = context.actor() {
            let selected = one(self.store.as_ref(), "governance", controller_id)?;
            let owner = restored(self, &selected)?;
            let controller: WorkflowController = owner.decode()?;
            for (enabled, operation) in [
                (prepare_human, "request_decision"),
                (complete_instance, "complete"),
            ] {
                if enabled {
                    controller.policy.permits(operation)?;
                    require(
                        !controller.policy.human_operations.contains(operation),
                        "自动委托操作仍需要独立人类授权",
                    )?;
                }
            }
            commit.witness([version(&selected)])?;
        }
        require(
            matches!(context.actor(), WorkflowActor::Human)
                || actual.is_some_and(|d| agent_driver(&d["data"]["mode"])),
            "当前经理不持有根 Agent 驱动",
        )?;
        commit.witness([version(&driver)])?;
        if let Some(d) = actual.filter(|d| agent_driver(&d["data"]["mode"]))
            && let Some(id) = d["data"]["controller_id"].as_str()
        {
            let manager = one(self.store.as_ref(), "governance", id)?;
            let controller: WorkflowController = restored(self, &manager)?.decode()?;
            let coverage = self.segment_coverage(&root, d, id, controller.epoch)?;
            commit.witness([version(&manager), version(&coverage)])?;
            if coverage
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .any(|node| nodes.contains(node))
                })
                && c.payload.get("scope").is_none()
            {
                return Err(err(
                    "already_delegated",
                    "该范围已有执行方，请读取最新动作清单",
                ));
            }
        }
        let mut data = json!({"status":"active","plan_revision_id":root.instance.active_plan_revision_id,"node_ids":nodes,"include_human":c.payload["include_human"]==true,"prepare_human_requests":prepare_human,"complete_instance":complete_instance,"actor":context.actor(),"driver_id":actual.map(|d|&d["id"]),"driver_epoch":actual.map(|d|&d["data"]["epoch"]),"driver_mode":actual.map(|d|&d["data"]["mode"]),"max_operations":64,"operations":0});
        if !prior.is_empty() {
            data["prior_executions"] = json!(prior);
        }
        if !phases.is_empty() {
            data["phases"] = json!(phases);
        }
        if let Some(released) = scoped_segments::assign(&mut commit, &root, &nodes, &mut data)? {
            return commit.finish(fingerprint, released);
        }
        let mut result = json!({"status":"active"});
        if !phases.is_empty() {
            result["phases"] = json!(phases);
            result["operation_count"] = json!(nodes.len());
        }
        if let Some(scope) = data.get("scope") {
            result["invitation"] = scope["invitation"].clone();
        }
        let id = commit.new_record(
            record(
                "workflow_segment",
                root.record.id.clone(),
                root.record.scope.clone(),
                text(&c.payload, "reason")?,
                1,
                None,
                data,
                false,
            ),
            "workflow-segment",
        )?;
        result["id"] = json!(id);
        commit.finish(fingerprint, result)
    }
    pub fn drive_workflow_segments(&self) -> Result<()> {
        for selected in self.pending_runtime_records("workflow_segment", "stopped")? {
            let segment = restored(self, &selected)?;
            let restored_authority = segment.data["reason"] == "blocked: 原委托决定者已撤权";
            // Earlier Hosts stopped before recording the exact failed execution.
            let legacy_retry = segment.data["reason"].as_str().is_some_and(|reason| {
                reason == "实际 Agent 轮次失败"
                    || reason == "步骤完成条件尚未满足"
                    || reason.starts_with("实际 Agent 输出不是声明的 JSON 封套:")
            });
            if !(restored_authority
                || segment.data["blocked_execution_id"].is_string()
                || legacy_retry)
                || segment.data["actor"]["kind"] != "controller"
                || segment.data["operations"].as_u64().unwrap_or(u64::MAX)
                    >= segment.data["max_operations"].as_u64().unwrap_or(0)
            {
                continue;
            }
            let root = WorkflowHeaderFacts::read(self, &segment.definition_id)?;
            let driver = one(
                self.store.as_ref(),
                "workflow_driver_root",
                &root.instance.root_instance_id,
            )?;
            let authority = one(
                self.store.as_ref(),
                "controller_authority",
                &text(&segment.data["actor"], "controller_id")?,
            )?;
            if root.instance.paused
                || root.instance.cancel_requested
                || matches!(
                    root.instance.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                )
                || root.instance.active_plan_revision_id != segment.data["plan_revision_id"]
                || !segment_driver_matches(driver.value.as_ref(), &segment.data)
                || !authority.value.as_ref().is_some_and(|r| {
                    r["data"]["status"] == "active"
                        && r["data"]["epoch"] == segment.data["actor"]["epoch"]
                })
            {
                continue;
            }
            let mut guards = vec![
                version(&selected),
                version(&root.header),
                version(&driver),
                version(&authority),
            ];
            if !restored_authority {
                let Some(retry) = self.segment_recovery_witnesses(&root, &segment)? else {
                    continue;
                };
                guards.extend(retry);
            }
            let mut next = segment.clone();
            let mut data = next.data.clone();
            data["status"] = json!("active");
            data["reason"] = json!("");
            data.as_object_mut().unwrap().remove("blocked_execution_id");
            update_record(&mut next, data);
            match self.store.commit_changes(&PreparedChangeSet {
                command_id: format!("segment-resume:{}:{}", segment.id, selected.revision),
                fingerprint: configuration_hash(&next.data),
                read_set: ReadSet::new(guards)?,
                changes: vec![ResourceChange {
                    resource: selected.resource,
                    value: self.store.encode_runtime_record(&next)?,
                }],
                result: json!({"id":segment.id}),
                time: now() as i64,
            }) {
                Err(error) if error.retryable_conflict() => continue,
                result => {
                    result?;
                }
            }
        }
        let began = std::time::Instant::now();
        for (visited, selected) in self
            .pending_runtime_records("workflow_segment", "active")?
            .into_iter()
            .enumerate()
        {
            if visited > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            let segment = restored(self, &selected)?;
            let root = WorkflowHeaderFacts::read(self, &segment.definition_id)?;
            let driver = one(
                self.store.as_ref(),
                "workflow_driver_root",
                &root.instance.root_instance_id,
            )?;
            let actor = &segment.data["actor"];
            let authority = if actor["kind"] == "controller" {
                Some(one(
                    self.store.as_ref(),
                    "controller_authority",
                    &text(actor, "controller_id")?,
                )?)
            } else {
                None
            };
            let manager_revoked = authority.as_ref().is_some_and(|authority| {
                !authority.value.as_ref().is_some_and(|current| {
                    current["data"]["status"] == "active"
                        && current["data"]["epoch"] == actor["epoch"]
                })
            });
            let revoked = root.instance.cancel_requested
                || !compatible(&root, &segment.data)
                || !segment_driver_matches(driver.value.as_ref(), &segment.data);
            let scoped = segment.data["scope"].is_object();
            if scoped
                && !revoked
                && !manager_revoked
                && !scoped_segments::ready(self, &root, &selected, &segment)?
            {
                continue;
            }
            let ids = segment.data["scope"]["order"]
                .as_array()
                .or_else(|| segment.data["node_ids"].as_array())
                .ok_or_else(|| err("storage", "原委托节点缺失"))?;
            let mut status = if revoked {
                Some(("stopped", "计划或驱动授权变化".to_owned()))
            } else if manager_revoked {
                Some(("stopped", "blocked: 原委托决定者已撤权".into()))
            } else if !scoped && segment.data["operations"].as_u64().unwrap_or(u64::MAX) >= 64 {
                Some(("stopped", "委托预算已耗尽".into()))
            } else {
                None
            };
            let mut complete = true;
            let mut blocked_execution_id = None;
            if status.is_none() && !root.instance.paused {
                for id in ids {
                    let resources = root.step(
                        self,
                        id.as_str()
                            .ok_or_else(|| err("storage", "原委托 ID 无效"))?,
                    )?;
                    let e = &resources.execution;
                    if matches!(
                        e.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                    ) {
                        continue;
                    }
                    complete = false;
                    // An ordinary factual question suspends the grant. Only the
                    // original input command can release it. Each tick still
                    // checks cancellation, plan, driver and manager authority.
                    if e.status == StepExecutionStatus::WaitingInput && e.failure.is_none() {
                        break;
                    }
                    if matches!(
                        e.status,
                        StepExecutionStatus::Failed
                            | StepExecutionStatus::Cancelled
                            | StepExecutionStatus::NeedsReconciliation
                            | StepExecutionStatus::WaitingInput
                    ) {
                        status = Some(("stopped", e.reason.clone()));
                        if matches!(
                            e.status,
                            StepExecutionStatus::Failed | StepExecutionStatus::NeedsReconciliation
                        ) {
                            blocked_execution_id = Some(e.id.clone());
                        }
                        break;
                    }
                    let ready = self.native_step_readiness(&root, &resources)?;
                    if matches!(
                        e.status,
                        StepExecutionStatus::AwaitingAcceptance
                            | StepExecutionStatus::WaitingConfirmation
                    ) && ready["completion_satisfied"] == false
                        && ready["completion_overridden"] != true
                    {
                        status = Some((
                            "stopped",
                            ready["actions"]["accept"]["reason"]
                                .as_str()
                                .unwrap_or("步骤完成条件尚未满足")
                                .to_owned(),
                        ));
                        blocked_execution_id = Some(e.id.clone());
                        break;
                    }
                    if e.status == StepExecutionStatus::WaitingConfirmation
                        && ready["human_satisfied"] != true
                    {
                        if ready["confirmation_blocked_reason"].is_string() {
                            status = Some((
                                "stopped",
                                ready["confirmation_blocked_reason"]
                                    .as_str()
                                    .unwrap_or("当前版本无法审批通过，需团队主管核查并返工")
                                    .to_owned(),
                            ));
                            blocked_execution_id = Some(e.id.clone());
                            break;
                        }
                        if segment.data["prepare_human_requests"] == true {
                            match self
                                .prepare_segment_human_request(&segment, &root, &resources, &ready)
                            {
                                Ok(true) => break,
                                Ok(false) => {}
                                Err(error) if error.retryable_conflict() => break,
                                Err(error) => {
                                    status = Some(("stopped", error.to_string()));
                                    break;
                                }
                            }
                        }
                        // Dispatch delegation never supplies a Human signature.
                        // Keep the grant durable while unrelated nodes advance;
                        // acceptance still repeats the exact signature checks.
                        continue;
                    }
                    let method = if ready["dispatchable"] == true {
                        Some("workflow.step.dispatch")
                    } else if ready["actions"]["accept"]["allowed"] == true {
                        Some("workflow.step.accept")
                    } else {
                        None
                    };
                    if let Some(method) = method {
                        let mut c = Command {
                            command_id: format!(
                                "segment:{}:{method}:{}:{}",
                                segment.id, e.id, resources.step.revision
                            ),
                            target: Some(root.record.id.clone()),
                            expected_revision: Some(root.record.revision),
                            payload: json!({"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version,"expected_step_revision":resources.step.revision,"step":e.step,"execution_id":e.id,"input_digest":e.input_digest,"outputs":e.outputs,"reason":"原有界委托"}),
                        };
                        if scoped {
                            c.payload["scope_cursor"] = segment.data["scope"]["cursor"].clone();
                            c.command_id.push_str(&format!(":{}", selected.revision));
                        }
                        c.command_id = self.unspent_command_id(c.command_id)?;
                        let context = InvocationContext::workflow(
                            WorkflowActor::Segment {
                                authorization_id: segment.id.clone(),
                            },
                            Some(root.instance.project_id.clone()),
                        );
                        match self.execute_in_context(method, c, &context) {
                            Ok(_) => {}
                            Err(error)
                                if matches!(
                                    error.code.as_str(),
                                    "storage_busy" | "revision_conflict" | "change_pending"
                                ) => {}
                            Err(error) => {
                                status = Some(("stopped", error.to_string()));
                                blocked_execution_id = Some(e.id.clone());
                            }
                        }
                        break;
                    }
                }
            } else {
                complete = false;
            }
            if complete {
                if segment.data["complete_instance"] == true
                    && !matches!(
                        root.instance.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
                    )
                {
                    if self.native_completion_ready(&root)? {
                        match self.complete_segment_instance(&segment, &root) {
                            Ok(_) => {}
                            Err(error) if error.retryable_conflict() => {}
                            Err(error) => status = Some(("stopped", error.to_string())),
                        }
                    } else {
                        status =
                            Some(("stopped", "整体完成条件或交付证据未满足，需经理核对".into()));
                    }
                    // Completion changes the header and consumes this grant in
                    // the same guarded command. Observe its terminal state next tick.
                    if status.is_none() {
                        continue;
                    }
                }
                if status.is_none() {
                    status = Some(("completed", String::new()));
                }
            }
            if let Some((status, reason)) = status {
                let mut next = segment.clone();
                let mut data = next.data.clone();
                data["status"] = json!(status);
                data["reason"] = json!(reason);
                if let Some(execution_id) = blocked_execution_id {
                    data["blocked_execution_id"] = json!(execution_id);
                }
                update_record(&mut next, data);
                let result = self.store.commit_changes(&PreparedChangeSet {
                    command_id: format!("segment-status:{}:{}", segment.id, selected.revision),
                    fingerprint: configuration_hash(&next.data),
                    read_set: ReadSet::new(
                        [version(&selected), version(&root.header), version(&driver)]
                            .into_iter()
                            .chain(authority.as_ref().map(version))
                            .collect(),
                    )?,
                    changes: vec![ResourceChange {
                        resource: selected.resource,
                        value: self.store.encode_runtime_record(&next)?,
                    }],
                    result: json!({"id":segment.id}),
                    time: now() as i64,
                });
                if let Err(error) = result
                    && !matches!(error.code.as_str(), "storage_busy" | "revision_conflict")
                {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

// --- Merged from workflow_segment_actions.rs ---
pub(crate) fn segment_human_request_id(execution: &StepExecution) -> String {
    format!(
        "segment-human-request:{}",
        configuration_hash(&(
            &execution.workflow_instance_id,
            &execution.id,
            &execution.input_digest,
            &execution.outputs
        ))
    )
}

impl Engine {
    pub(crate) fn prepare_segment_human_request(
        &self,
        segment: &ConfigurationRecord,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        ready: &Value,
    ) -> Result<bool> {
        if ready["actions"]["accept"]["code"] != "human_confirmation"
            || ready["completion_satisfied"] != true
            || ready["human_satisfied"] == true
            || ready["confirmation_blocked_reason"].is_string()
            || self.silent_run(&root.instance.root_instance_id)?
        {
            return Ok(false);
        }
        // All grants for the same exact result share one identity. The insert
        // guards absence atomically, including concurrent overlapping grants.
        let identity = segment_human_request_id(&resources.execution);
        // Includes rejected/resolved requests: never recreate the same plea.
        if let Some(prior) = one(self.store.as_ref(), "governance", &identity)?.value {
            require(
                prior["data"]["status"] != "rejected",
                "普通人工签核已拒绝，需经理处理",
            )?;
            return Ok(false);
        }
        // Preserve a request already prepared by a manager/Human for this result.
        if self
            .controller_approval_context(&root.instance.root_instance_id)?
            .iter()
            .any(|r| {
                r["current"] == true
                    && r["approval_source"] != "workflow_step"
                    && r["data"]["request"]["arguments"]["execution_id"] == resources.execution.id
            })
        {
            return Ok(false);
        }
        let packet = self
            .controller_step_approvals(&root.instance.root_instance_id)?
            .into_iter()
            .find(|p| {
                p["human_required"] == true
                    && p["arguments"]["execution_id"] == resources.execution.id
            })
            .ok_or_else(|| err("blocked", "原审批材料尚未就绪"))?;
        let mut arguments = packet["arguments"].clone();
        arguments["instance_id"] = json!(root.record.id);
        arguments["accept_result"] = json!(false);
        let command = Command {
            command_id: format!(
                "{identity}:{}:{}",
                root.header.revision, resources.step.revision
            ),
            target: Some(root.record.id.clone()),
            expected_revision: Some(root.record.revision),
            payload: json!({"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version,
                "operation":"workflow.step.confirm","arguments":arguments,"interaction":packet["interaction"],
                "reason":"原有界委托准备普通人工签核材料；不授予签署或豁免权"}),
        };
        self.execute_in_context(
            "workflow.decision.request",
            command,
            &InvocationContext::workflow(
                WorkflowActor::Segment {
                    authorization_id: segment.id.clone(),
                },
                Some(root.instance.project_id.clone()),
            ),
        )?;
        Ok(true)
    }

    pub(crate) fn complete_segment_instance(
        &self,
        segment: &ConfigurationRecord,
        root: &WorkflowHeaderFacts,
    ) -> Result<Value> {
        self.execute_in_context("workflow.complete", Command {
            command_id: format!("segment:{}:complete:{}",segment.id,root.header.revision),
            target: Some(root.record.id.clone()), expected_revision: Some(root.record.revision),
            payload: json!({"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version,
                "reason":"原完整节点委托核对全部接纳、完成规则及交付证据后登记完成"}),
        }, &InvocationContext::workflow(WorkflowActor::Segment { authorization_id: segment.id.clone() },Some(root.instance.project_id.clone())))
    }
}
