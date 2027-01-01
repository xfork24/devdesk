//! Public workflow controls retain their original draft and native versions.
use crate::{
    concurrency::*,
    governance::record,
    material_commands::stable_object_id,
    platform_facts::{PlatformAction, PlatformPlan, one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};

#[path = "countersign.rs"]
mod countersign;

/// Whether a person may be asked for this call at all, and everything its arguments lack.
fn requested_call(operation: &str, arguments: &Value, instance: &str, plan: &str) -> Result<()> {
    let mut problems = Problems::default();
    problems.check(require(
        crate::controllers::is_control_tool(operation)
            || matches!(operation, "workflow.step.confirm" | "workflow.step.approve"),
        format!(
            "不是可请求的人类决定：operation={operation}。operation 填批准后要执行的工具全名，例如 workflow.step.approve、workflow.step.rework、workflow.step.input、workflow.change.apply"
        ),
    ));
    if arguments["plan_revision_id"] != plan {
        let nested = if arguments["arguments"].is_object() {
            "参数多包了一层：把 arguments.arguments 里的字段直接写在 arguments 下。"
        } else {
            ""
        };
        problems.add(err(
            "blocked",
            format!(
                "arguments.plan_revision_id 必填，须为 instance_id={instance} 的当前计划 {plan}，实际为 {}。顶层 plan_revision_id 不能替代它。{nested}计划已变化时先重新核对原请求",
                arguments["plan_revision_id"]
            ),
        ));
    }
    if (operation.starts_with("workflow.step.") || operation == "workflow.execution.reconcile")
        && arguments["execution_id"].as_str().is_none_or(str::is_empty)
    {
        problems.add(err(
            "invalid_params",
            "arguments.execution_id 必填。请使用 workflow.inspect 返回的当前步骤 execution.id，步骤名和产物 ID 不能作为执行 ID",
        ));
    }
    if let Some(target) = arguments["instance_id"]
        .as_str()
        .or_else(|| arguments["id"].as_str())
    {
        problems.check(require(
            target == instance,
            format!(
                "决定目标与流程不一致：arguments.instance_id 为 {target}，顶层 instance_id 为 {instance}。两处填步骤所在的同一流程"
            ),
        ));
    }
    problems.settle()
}

/// A step call a person decides carries the versions the manager read, all of them current.
fn require_step_versions(
    execution: &StepExecution,
    step_revision: u64,
    control_version: u64,
    operation: &str,
    arguments: &Value,
) -> Result<()> {
    let mut problems = Problems::default();
    for (field, current) in [
        ("expected_step_revision", step_revision),
        ("control_version", control_version),
    ] {
        problems.check(require(
            arguments[field] == current,
            format!(
                "arguments.{field} 须为 {current}，实际为 {}",
                arguments[field]
            ),
        ));
    }
    if operation == "workflow.step.input" && execution.status != StepExecutionStatus::WaitingInput {
        let instead = match execution.status {
            StepExecutionStatus::Completed => "已完成的步骤改用 workflow.step.rework 返工",
            StepExecutionStatus::Failed => "失败的步骤按 workflow.inspect 的 recovery 恢复",
            _ => "请按 workflow.inspect 的 possible_actions 选择此步骤现在可做的操作",
        };
        problems.add(err(
            "blocked",
            format!("只有等待输入（waiting_input）的步骤能补充输入。{instead}"),
        ));
    }
    problems.settle().map_err(|mut error| {
        error.message = format!(
            "请核对步骤「{}」的执行 {}（当前状态 {}）：{}。重新读取 workflow.inspect，确认原请求仍适用后再提交",
            execution.step,
            execution.id,
            execution.status.name(),
            error.message
        );
        error
    })
}

/// A decision on a result names exactly the result that is waiting for it.
fn require_exact_result(execution: &StepExecution, arguments: &Value) -> Result<()> {
    let mut problems = Problems::default();
    problems.check(require(
        matches!(
            execution.status,
            StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
        ),
        format!(
            "步骤「{}」当前状态为 {}，只有 awaiting_acceptance 或 waiting_confirmation 的结果能请人决定",
            execution.step,
            execution.status.name()
        ),
    ));
    for (field, current) in [
        ("input_digest", json!(execution.input_digest)),
        ("outputs", json!(execution.outputs)),
    ] {
        problems.check(require(
            arguments[field] == current,
            format!(
                "arguments.{field} 须为 {current}，实际为 {}",
                arguments[field]
            ),
        ));
    }
    problems.settle().map_err(|mut error| {
        error.message = format!("决定必须绑定当前可接纳的原产物。{}", error.message);
        error
    })
}

#[test]
fn a_refused_decision_request_names_every_argument_to_correct() {
    let refused = |operation: &str, arguments: Value| {
        requested_call(operation, &arguments, "run", "plan-2").unwrap_err()
    };
    // The call was wrapped once more and its plan only stands at the top.
    let error = refused(
        "workflow.step.rework",
        json!({"arguments":{"plan_revision_id":"plan-2"},"instance_id":"other"}),
    );
    assert_eq!(error.code, "blocked");
    for part in [
        "arguments.plan_revision_id 必填，须为 instance_id=run 的当前计划 plan-2，实际为 null",
        "多包了一层",
        "arguments.execution_id 必填",
        "arguments.instance_id 为 other",
    ] {
        assert!(error.message.contains(part), "{part}: {error:?}");
    }
    let good = json!({"plan_revision_id":"plan-2","execution_id":"e"});
    let error = refused("approve", good.clone());
    assert!(error.message.contains("workflow.step.approve"), "{error:?}");
    requested_call("workflow.step.rework", &good, "run", "plan-2").unwrap();
}

#[test]
fn a_step_decision_names_only_what_differs_and_what_to_do_instead() {
    let mut execution = crate::workflow_recovery::example_step("review", "completed");
    execution.outputs = std::collections::BTreeMap::from([("result".into(), "o".into())]);
    let check = |operation: &str, arguments: Value| {
        require_step_versions(&execution, 6, 1, operation, &arguments)
    };
    let error = check(
        "workflow.step.rework",
        json!({"expected_step_revision":5,"control_version":1}),
    )
    .unwrap_err();
    assert!(
        error
            .message
            .contains("arguments.expected_step_revision 须为 6，实际为 5"),
        "{error:?}"
    );
    assert!(
        !error.message.contains("arguments.control_version"),
        "{error:?}"
    );
    assert!(!error.message.contains("waiting_input"), "{error:?}");
    let error = check(
        "workflow.step.input",
        json!({"expected_step_revision":6,"control_version":1}),
    )
    .unwrap_err();
    assert!(
        error.message.contains("completed") && error.message.contains("workflow.step.rework"),
        "{error:?}"
    );
    let error =
        require_exact_result(&execution, &json!({"input_digest":"i","outputs":{}})).unwrap_err();
    for part in [
        "当前状态为 completed",
        "arguments.outputs 须为 {\"result\":\"o\"}",
    ] {
        assert!(error.message.contains(part), "{part}: {error:?}");
    }
    assert!(!error.message.contains("input_digest"), "{error:?}");
}

fn permits_automatic_rework(policy: &WorkflowControlPolicy) -> bool {
    policy.allowed_operations.contains("rework") && !policy.human_operations.contains("rework")
}

fn is_automatic_rework(recovery: &Value) -> bool {
    recovery["kind"] == "confirmation_blocked"
        && recovery["status"] == "needs_manager"
        && recovery["human_required"] == false
        && recovery["operation"] == "workflow.step.rework"
}

#[test]
fn automated_gate_rework_does_not_displace_reserved_or_exhausted_decisions() {
    let mut policy = WorkflowControlPolicy::default();
    assert!(permits_automatic_rework(&policy));
    policy.human_operations.insert("rework".into());
    assert!(!permits_automatic_rework(&policy));
    policy.human_operations.clear();
    policy.allowed_operations.remove("rework");
    assert!(!permits_automatic_rework(&policy));
    let automatic = json!({"kind":"confirmation_blocked","status":"needs_manager","operation":"workflow.step.rework","human_required":false});
    assert!(is_automatic_rework(&automatic));
    for (key, value) in [
        ("kind", json!("input_review")),
        ("status", json!("exhausted")),
        ("operation", Value::Null),
        ("human_required", json!(true)),
    ] {
        let mut other = automatic.clone();
        other[key] = value;
        assert!(!is_automatic_rework(&other));
    }
}

// Conversation may clarify a decision, but only its dedicated approval
// action may sign the exact outputs of a required business checkpoint.
fn require_explicit_decision(method: &str, tags: &[String]) -> Result<()> {
    require(
        method != "orchestration.input"
            || !tags.iter().any(|t| t.starts_with("required-decision:")),
        "请在原业务签署卡核对并逐项确认，聊天内容不能替代人工签署",
    )
}

#[test]
fn required_decisions_cannot_be_signed_by_chat() {
    for gate in ["requirements", "acceptance", "release"] {
        let tags = [format!("required-decision:{gate}")];
        assert!(require_explicit_decision("orchestration.input", &tags).is_err());
        assert!(require_explicit_decision("workflow.step.confirm", &tags).is_ok());
        assert!(require_explicit_decision("workflow.decision.resolve", &tags).is_ok());
    }
    assert!(require_explicit_decision("orchestration.input", &["review".into()]).is_ok());
}

/// Other commits may land while a command is decided. Loop fuel, not a limit.
pub(crate) const ATTEMPTS: usize = 8;

/// A version the platform read for itself was overtaken before the commit. The
/// caller neither stated it nor can correct it. A version the caller did state
/// is refused before the commit and carries no such context.
pub(crate) fn overtaken(error: &Error) -> bool {
    error.retryable_conflict()
        && error
            .context
            .iter()
            .any(|context| context.operation == "verify_read_set")
}

impl Engine {
    /// Decides a workflow command on the current facts. When something the
    /// platform read changes meanwhile, it reads again with the same command, so
    /// only a version the caller stated comes back as a conflict.
    pub(crate) fn native_workflow_command(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        for attempt in 1.. {
            match self.native_workflow_command_once(method, c, fingerprint, context) {
                Err(error) if overtaken(&error) && attempt < ATTEMPTS => {}
                result => return result,
            }
        }
        unreachable!("the final attempt returns")
    }

    fn native_workflow_command_once(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if let Some(result) =
            crate::dispatch_engine_extension_command(self, method, c, fingerprint, context)?
        {
            return Ok(Some(result));
        }
        if method == "workflow.approval.revoke" {
            let root = c
                .target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程目标"))?;
            return self
                .revoke_approval(root, &c.command_id, context)
                .map(|grant| Some(json!({"approval_grant":grant})));
        }
        if method == "workflow.segment.dispatch" {
            return self
                .native_segment_dispatch(c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.driver.select" {
            return self.native_driver_select(c, fingerprint, context).map(Some);
        }
        if method == "workflow.change.apply" {
            return self
                .native_workflow_change_command(c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.change.reconcile" {
            return self
                .native_workflow_change_reconcile(c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.decision.reconcile" {
            return self
                .reconcile_material_decision(c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.start" {
            return self
                .native_workflow_start(c, fingerprint, context)
                .map(Some);
        }
        if [
            "workflow.execution.stop",
            "workflow.step.input",
            "workflow.step.retry",
            "workflow.step.rework",
            "workflow.step.reconcile",
            "workflow.execution.reconcile",
            "workflow.step.human_review",
        ]
        .contains(&method)
        {
            if method == "workflow.step.human_review"
                && let Some(result) = self.replay_sealed_command(&c.command_id, fingerprint)?
            {
                return Ok(Some(result));
            }
            if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
                return Ok(Some(receipt.result));
            }
            return self
                .native_workflow_execution_control(method, c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.step.dispatch" {
            if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
                return Ok(Some(receipt.result));
            }
            return self
                .native_workflow_dispatch_command(c, fingerprint, context)
                .map(Some);
        }
        if ![
            "workflow.pause",
            "workflow.resume",
            "workflow.cancel",
            "workflow.step.confirm",
            "workflow.step.approve",
            "workflow.step.accept",
            "workflow.materials.import",
            "workflow.decision.request",
            "workflow.decision.resolve",
            "workflow.decision.accept",
            "workflow.complete",
        ]
        .contains(&method)
        {
            return Ok(None);
        }
        if method == "workflow.materials.import"
            && let Some(result) = self.replay_sealed_command(&c.command_id, fingerprint)?
        {
            return Ok(Some(result));
        }
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(Some(receipt.result));
        }
        if method == "workflow.decision.resolve" {
            return self
                .native_workflow_decision(c, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.decision.accept" {
            return self
                .native_delegate_decision(c, fingerprint, context)
                .map(Some);
        }
        let root = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程目标"))?,
        )?;
        let mut commit = WorkflowCommit::new(self, method, c, context)?;
        commit.witness([version(&root.header)])?;
        commit.authorize(&root)?;
        root.active()?;
        if !["workflow.pause", "workflow.cancel"].contains(&method) {
            commit.require_no_change(&root.record.id)?;
        }
        let reason = c.payload["reason"].as_str().unwrap_or(method);
        let result = match method {
            "workflow.pause" | "workflow.resume" | "workflow.cancel" => {
                self.prepare_instance_control(&mut commit, &root, reason)?
            }
            "workflow.step.confirm" | "workflow.step.approve" | "workflow.step.accept" => {
                self.prepare_step_control(&mut commit, &root, reason)?
            }
            "workflow.materials.import" => {
                return self
                    .import_workflow_material(commit, &root, reason, fingerprint)
                    .map(Some);
            }
            "workflow.decision.request" => {
                self.prepare_decision_request(&mut commit, &root, reason)?
            }
            "workflow.complete" => self.prepare_workflow_completion(&mut commit, &root, reason)?,
            _ => unreachable!(),
        };
        commit.finish(fingerprint, result).map(Some)
    }

    fn prepare_instance_control(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        reason: &str,
    ) -> Result<Value> {
        let c = commit.command;
        let method = commit.method;
        let context = commit.context;
        root.guard_request(c, None)?;
        let mut next = root.instance.as_ref().clone();
        next.control_version += 1;
        let active = one(
            self.store.as_ref(),
            "workflow_active_pause",
            &root.record.id,
        )?;
        commit.witness([version(&active)])?;
        if method == "workflow.pause" {
            if !next.paused {
                require(active.value.is_none(), "原暂停区间尚未结束")?;
                commit.new_record(
                    record(
                        "workflow_pause_interval",
                        root.record.id.clone(),
                        root.record.scope.clone(),
                        reason.into(),
                        1,
                        None,
                        json!({"started":now(),"finished":null,"actor":context.actor()}),
                        false,
                    ),
                    "workflow-pause-interval",
                )?;
            }
            next.paused = true;
        } else {
            if active.value.is_some() {
                let row = restored(self, &active)?;
                let mut data = row.data.clone();
                data["finished"] = json!(now());
                commit.replace_record(
                    &ResourceSnapshot {
                        resource: ResourceKey::new("governance", &row.id),
                        revision: active.revision,
                        value: active.value.clone(),
                    },
                    row,
                    data,
                )?;
            }
            next.paused = false;
            if method == "workflow.cancel" {
                next.cancel_requested = true;
            }
        }
        commit.header(root, &next)?;
        commit.decision(root, None, method.rsplit('.').next().unwrap(), reason)?;
        Ok(json!({"id":root.record.id,"accepted":true,"control_version":next.control_version}))
    }

    /// Completes a step on its result once every rule of the step holds, and records who
    /// decided it: the actor of this commit.
    pub(crate) fn accept_result(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        facts: &WorkflowFacts,
        reason: &str,
    ) -> Result<(StepExecution, Id)> {
        commit.require_acceptance(resources, facts)?;
        let (wait_reads, wait_changes) = self.resume_native_workflow_wait(&resources.execution)?;
        commit.witness(wait_reads.versions().iter().cloned())?;
        for change in wait_changes {
            commit.change(change)?;
        }
        let mut next = resources.execution.clone();
        next.status = StepExecutionStatus::Completed;
        // Also settle legacy reconciled results whose positive
        // outputs were admitted without clearing the old failure.
        if let Some(failure) = next.failure.take()
            && next.reason == failure.message
        {
            next.reason = "已接纳原执行结果".into();
        }
        commit.step(resources, &mut next)?;
        let decision = commit.decision(root, Some(&resources.execution), "accept", reason)?;
        Ok((next, decision))
    }

    fn prepare_step_control(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        reason: &str,
    ) -> Result<Value> {
        let c = commit.command;
        let method = commit.method;
        let key = c.payload["execution_id"]
            .as_str()
            .or_else(|| c.payload["step"].as_str())
            .ok_or_else(|| err("invalid_params", "缺少原执行"))?;
        let resources = root.step(self, key)?;
        root.guard_request(c, Some(&resources.step))?;
        self.require_execution_time(&resources)?;
        commit.witness(resources.reads.versions().iter().cloned())?;
        let definition = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == resources.execution.step)
            .ok_or_else(|| err("storage", "原步骤定义缺失"))?;
        let mut selected = FactSelection::default();
        selected.rule(&definition.completion);
        selected.approval(&definition.key);
        let facts = resources.selected_facts(self.store.as_ref(), &selected)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        require(
            c.payload["execution_id"] == resources.execution.id
                && c.payload["input_digest"] == resources.execution.input_digest
                && c.payload["outputs"] == json!(resources.execution.outputs),
            "决定必须绑定原执行、原输入和原产物",
        )?;
        // A client may miss the confirmation response while the manager
        // still owns acceptance. Return the existing receipt only for the
        // same direct signature. Never turn a second click into acceptance.
        if method == "workflow.step.confirm"
            && c.payload["accept_result"] != true
            && commit.context.can_sign_human_decision()
            && matches!(
                resources.execution.status,
                StepExecutionStatus::WaitingConfirmation | StepExecutionStatus::AwaitingAcceptance
            )
            && let Some(existing) = self.existing_confirmation(commit, &resources)?
            && same_operator(
                &existing["data"]["operator"],
                &json!(commit.context.operator_identity()),
            )
            && existing["data"]["manual_approval"] == false
            && existing["data"]["override_completion"] == false
            && existing["data"]["request_id"].is_null()
            && c.payload["request_id"].is_null()
            && existing["data"]["reason"] == c.payload["reason"]
            && existing["data"]["acknowledgements"] == c.payload["acknowledgements"]
        {
            return Ok(json!({"id":root.record.id,"accepted":true,
                "already_confirmed":true,"confirmation_id":existing["id"]}));
        }
        if method == "workflow.step.accept" {
            let (next, decision) =
                self.accept_result(commit, root, &resources, &facts.facts, reason)?;
            Ok(
                json!({"id":root.record.id,"execution":next,"decision_id":decision,"plan_revision_id":root.instance.active_plan_revision_id,"control_version":root.instance.control_version}),
            )
        } else {
            self.prepare_native_confirmation(
                commit,
                &resources,
                &c.payload,
                method == "workflow.step.approve",
                &facts.facts,
            )?;
            self.settle_matching_step_decisions(commit, &resources, reason, None)?;
            commit.decision(
                root,
                Some(&resources.execution),
                if method == "workflow.step.approve" {
                    "approve"
                } else {
                    "confirm"
                },
                reason,
            )?;
            Ok(json!({"id":root.record.id,"accepted":true}))
        }
    }

    fn import_workflow_material(
        &self,
        mut commit: WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        reason: &str,
        fingerprint: &str,
    ) -> Result<Value> {
        let c = commit.command;
        root.guard_request(c, None)?;
        let catalog = self.store.configuration_snapshot()?;
        let delivery = catalog
            .state
            .configuration(&text(&c.payload, "delivery_ref")?)?;
        require(
            delivery.r#type == "delivery_type" && delivery.scope.visible_from(&root.record.scope),
            "交付类型不可用",
        )?;
        let definition: DeliveryTypeDefinition = delivery.decode()?;
        require(
            !matches!(
                definition.producer,
                Some(DeliveryProducer::Platform { .. } | DeliveryProducer::Workflow)
            ),
            "平台或子流程产物必须引用实际执行",
        )?;
        let value = c
            .payload
            .get("value")
            .ok_or_else(|| err("invalid_params", "缺少材料正文"))?;
        self.enforce_delivery_value(&catalog.state, delivery, value)?;
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        let body = value.to_string();
        let seal = ArtifactSeal::prepare(
            stable_object_id(
                self.store.as_ref(),
                &c.command_id,
                "workflow-material-artifact",
            )?,
            &MaterialOwner::Project {
                id: root.instance.project_id.clone(),
            },
            "materials",
            &body,
            Origin::Human,
        )?;
        let material_id = commit.object_id("workflow-material")?;
        let manifest = commit.delivery_manifest(
            &material_id,
            &root.instance.plan,
            None,
            delivery,
            value,
            "sealed",
        )?;
        let material = TypedMaterial {
            delivery: Some(manifest),
            project_id: root.instance.project_id.clone(),
            root_instance_id: root.instance.root_instance_id.clone(),
            delivery_ref: delivery.id.clone(),
            value: value.clone(),
            value_digest: configuration_hash(value),
            artifact_id: seal.artifact.id.clone(),
            source: text(&c.payload, "source")?,
        };
        let id = commit.new_record(
            record(
                "typed_material",
                root.instance.root_instance_id.clone(),
                root.record.scope.clone(),
                reason.into(),
                1,
                None,
                json!(material),
                true,
            ),
            "workflow-material",
        )?;
        commit.decision(root, None, "import", reason)?;
        self.seal_command_changes(
            commit.prepare(fingerprint, json!({"id":id,"material":material}))?,
            seal,
            &body,
            root.record.scope.clone(),
        )
    }

    // A direct operator signature can land between the manager's inspection
    // and request. Witness the same execution index on both write paths so
    // the losing request cannot leave a permanently pending duplicate.
    /// Named approvers, a countersignature or a position outside the project operator
    /// are an outside rule: a grant given by one person does not replace them.
    pub(crate) fn names_deciders(&self, resources: &WorkflowResources) -> Result<bool> {
        let c = Command {
            command_id: "decision-rule-only".into(),
            target: Some(resources.record.id.clone()),
            expected_revision: Some(resources.record.revision),
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: resources.record.id.clone(),
            },
            Some(resources.instance.project_id.clone()),
        );
        let mut reads = WorkflowCommit::new(self, "query.workflow.readiness", &c, &context)?;
        Ok(countersign::restricted(&countersign::rule(
            &mut reads, resources,
        )?))
    }

    fn require_unsigned_output(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<()> {
        require(
            self.existing_confirmation(commit, resources)?.is_none(),
            "该确切执行与产物已有确认",
        )
    }

    pub(crate) fn existing_confirmation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<Option<Value>> {
        let execution = &resources.execution;
        let approvals = one(self.store.as_ref(), "workflow_confirmations", &execution.id)?;
        commit.witness([version(&approvals)])?;
        let outputs = json!(execution.outputs);
        Ok(approvals
            .value
            .as_ref()
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .find(|r| {
                        r["data"]["input_digest"] == execution.input_digest
                            && r["data"]["outputs"] == outputs
                    })
                    .cloned()
            }))
    }

    fn prepare_decision_request(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        reason: &str,
    ) -> Result<Value> {
        let c = commit.command;
        let context = commit.context;
        let read_current = || {
            json!({
                "instance_id":root.record.id,"view":"summary",
                "expected_revision":root.record.revision,
                "plan_revision_id":root.instance.active_plan_revision_id,
                "control_version":root.instance.control_version
            })
        };
        root.guard_request(c, None)
            .map_err(|error| error.with_context("workflow.decision.request", read_current()))?;
        let operation = text(&c.payload, "operation")?;
        text(&c.payload, "reason")?;
        let arguments = &c.payload["arguments"];
        requested_call(
            &operation,
            arguments,
            &root.record.id,
            &root.instance.active_plan_revision_id,
        )
        .map_err(|error| error.with_context("workflow.decision.request", read_current()))?;
        if operation == "workflow.change.apply" {
            self.require_applicable_change(root, arguments, context)
                .map_err(|error| error.with_context("workflow.decision.request", read_current()))?;
        }
        if arguments["execution_id"].is_string()
            && !matches!(
                operation.as_str(),
                "workflow.step.confirm" | "workflow.step.accept" | "workflow.step.approve"
            )
        {
            self.require_step_decision(commit, root, &operation, arguments)?;
        }
        let time_resources = if matches!(
            operation.as_str(),
            "workflow.step.confirm" | "workflow.step.accept" | "workflow.step.approve"
        ) {
            let resources = root.step(self, &text(arguments, "execution_id")?)?;
            self.require_execution_time(&resources)?;
            commit.witness(resources.reads.versions().iter().cloned())?;
            require_exact_result(&resources.execution, arguments)?;
            if matches!(context.actor(), WorkflowActor::Controller { .. })
                && (self.check_recovery(commit, &resources)?.is_some()
                    || self.review_recovery(commit, root, &resources)?["status"] == "needs_manager")
            {
                return Err(err(
                    "technical_recovery_pending",
                    format!(
                        "当前结果须先走适用的恢复和返工流程。{}",
                        self.pending_recovery(root, &resources)?
                    ),
                ));
            }
            if !matches!(context.actor(), WorkflowActor::Human)
                && self.silent_run(&root.instance.root_instance_id)?
            {
                return Err(err(
                    "silent_approval",
                    "本流程由提交人授权静默审批，不向人请求签核。意见为接纳时用 workflow.decision.accept 作出决定；只有人能决定时登记等待，流程会以该原因停下",
                ));
            }
            if resources.execution.status == StepExecutionStatus::WaitingConfirmation
                && let Some(blocked_reason) = self
                    .domain_reader
                    .as_ref()
                    .and_then(|reader| reader.confirmation_block_reason(self, &resources))
            {
                return Err(err(
                    "confirmation_blocked",
                    format!(
                        "当前版本无法审批通过：{blocked_reason}。请先核查并从责任步骤返工修订后再提交人工确认"
                    ),
                ));
            }
            Some(resources)
        } else {
            None
        };
        let mut request = c.payload.clone();
        countersign::freeze(commit, time_resources.as_ref(), &mut request)?;
        if operation == "workflow.step.approve" {
            let resources = root.step(self, &text(arguments, "execution_id")?)?;
            require(
                self.check_recovery(commit, &resources)?.is_none(),
                "此独立测试失败应由团队主管恢复",
            )?;
            request["approval_basis"] = self.native_approval_basis(commit, &resources)?;
            for field in ["issues", "recommendation"] {
                text(&request["interaction"], field)?;
            }
            // One request per exact result, including requests a human
            // rejected. A new command ID cannot recreate the same plea.
            let mut guard = record(
                "workflow_approval_request",
                root.record.id.clone(),
                root.record.scope.clone(),
                reason.into(),
                1,
                None,
                json!({"basis":request["approval_basis"]}),
                true,
            );
            guard.id = format!(
                "workflow-approval:{}",
                configuration_hash(&request["approval_basis"])
            );
            commit.insert_record(&guard)?;
        }
        if matches!(context.actor(), WorkflowActor::Controller { .. })
            || !request["interaction"].is_null()
        {
            request["interaction"] = self.validate_controller_interaction(
                commit,
                root,
                &request["interaction"],
                arguments,
            )?;
        }
        if operation == "workflow.step.input"
            && let WorkflowActor::Controller {
                controller_id,
                epoch,
                ..
            } = context.actor()
        {
            let resources = root.step(self, &text(arguments, "execution_id")?)?;
            let reviewed = one(
                self.store.as_ref(),
                "controller_execution_review",
                &json!([controller_id, epoch, root.record.id, resources.execution.id]).to_string(),
            )?;
            require(
                reviewed.value.is_some(),
                "请先实际读取此执行及已有材料，再请求只有人类可提供的输入",
            )?;
            commit.witness([version(&reviewed)])?;
            require(
                commit
                    .resolve_material_inputs(root, &text(arguments, "input")?)?
                    .is_empty(),
                "已读到的原始平台材料应直接转交，不需要人类签署",
            )?;
            require(
                request["interaction"]["evidence"]
                    .as_array()
                    .is_some_and(|items| {
                        items.iter().any(|item| {
                            item["execution_id"] == resources.execution.id
                                && item["instance_id"] == root.record.id
                        })
                    }),
                "向人类请求事实前，经理必须引用已核对的原执行依据",
            )?;
            let decisions = one(
                self.store.as_ref(),
                "workflow_step_decisions",
                &resources.execution.id,
            )?;
            commit.witness([version(&decisions)])?;
            require(
                !decisions
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|row| {
                        row["data"]["request"]["operation"] == "workflow.step.input"
                            && row["data"]["request"]["arguments"]["expected_step_revision"]
                                == resources.step.revision
                    }),
                "此执行已有待处理的补充输入请求",
            )?;
        }
        if let Some(resources) = time_resources {
            self.require_unsigned_output(commit, &resources)?;
            if let Some(mut budget) = resources.execution.time_budget.clone()
                && budget.human_wait_closed
            {
                let mut next = resources.execution.clone();
                budget.human_wait_closed = false;
                budget.human_wait_started_at = None;
                next.time_budget = Some(budget);
                commit.step(&resources, &mut next)?;
            }
        }
        let effect = self.requested_effect(root, &operation, arguments)?;
        let mut pending = record(
            "workflow_pending_decision",
            root.record.id.clone(),
            root.record.scope.clone(),
            reason.into(),
            1,
            None,
            json!({"status":"pending","plan_revision_id":root.instance.active_plan_revision_id,"request":request,"effect":effect,"actor":context.actor(),"operator":context.operator_identity()}),
            false,
        );
        let id = if let WorkflowActor::Segment { .. } = context.actor() {
            let resources = root.step(self, &text(arguments, "execution_id")?)?;
            pending.id = crate::workflow_segments::segment_human_request_id(&resources.execution);
            let id = pending.id.clone();
            commit.insert_record(&pending)?;
            id
        } else {
            commit.new_record(pending, "workflow-pending-decision")?
        };
        Ok(json!({"id":id,"status":"pending"}))
    }

    fn prepare_workflow_completion(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        reason: &str,
    ) -> Result<Value> {
        crate::discussion_rules::require_current(&root.instance.plan.document)?;
        if root.record.id == root.instance.root_instance_id {
            if let Some(reader) = &self.domain_reader {
                commit.witness(reader.workflow_completion_reads(self, root)?)?;
            }
            commit.witness([crate::workflow_delegation::completion_guard(
                self,
                &root.record.id,
            )?])?;
        }
        for decision in root
            .instance
            .plan
            .document
            .steps
            .iter()
            .filter(|s| s.tags.iter().any(|t| t.starts_with("required-decision:")))
        {
            require(
                decision.confirmation == devdesk_domain::ConfirmationPolicy::Human
                    && !decision.allow_completion_override
                    && root.instance.steps.iter().any(|s| {
                        s.step == decision.key && s.status == StepExecutionStatus::Completed
                    }),
                "强制人工决定尚未确认",
            )?;
        }
        let c = commit.command;
        root.guard_request(c, None)?;
        require(
            root.instance.steps.iter().all(|e| {
                matches!(
                    e.status,
                    StepExecutionStatus::Completed | StepExecutionStatus::Skipped
                )
            }),
            "仍有未接纳的步骤",
        )?;
        let first = root
            .instance
            .steps
            .first()
            .ok_or_else(|| err("storage", "流程没有步骤"))?;
        let resources = root.step(self, &first.id)?;
        let mut selection = FactSelection::default();
        selection.rule(&root.instance.plan.document.completion);
        for source in root.instance.plan.document.outputs.values() {
            selection.source(source);
        }
        let evidence = root
            .instance
            .plan
            .document
            .operation_evidence
            .values()
            .filter_map(|contract| {
                contract
                    .checks
                    .get("$completion")
                    .map(|names| (contract, names))
            })
            .flat_map(|(contract, names)| names.iter().map(|name| &contract.sources[name]))
            .collect::<Vec<_>>();
        for entry in &evidence {
            selection.source(&entry.source);
        }
        let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        let keys = root
            .instance
            .steps
            .iter()
            .map(|e| ResourceKey::new("workflow_step", json!([root.record.id, e.id]).to_string()))
            .collect::<Vec<_>>();
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len()
                && rows.iter().zip(&keys).all(|(r, k)| {
                    &r.resource == k
                        && r.value.as_ref().is_some_and(|v| {
                            matches!(v["status"].as_str(), Some("completed" | "skipped"))
                        })
                }),
            "原步骤已变化",
        )?;
        commit.witness(rows.iter().map(version))?;
        require(
            commit.rule(
                &root.instance,
                "$workflow",
                &root.instance.plan.document.completion,
                &facts.facts,
            )? && root
                .instance
                .plan
                .document
                .outputs
                .values()
                .all(|source| facts.facts.value(source).is_some()),
            "整体完成条件或最终交付未满足",
        )?;
        for entry in evidence {
            let skipped_conditional = root
                .instance
                .steps
                .iter()
                .find(|step| step.step == entry.source.step)
                .is_some_and(|step| step.status == StepExecutionStatus::Skipped)
                && root
                    .instance
                    .plan
                    .document
                    .steps
                    .iter()
                    .find(|step| step.key == entry.source.step)
                    .is_some_and(|step| step.condition != CompletionRule::Always);
            if skipped_conditional {
                continue;
            }
            let proof = facts
                .facts
                .value(&entry.source)
                .ok_or_else(|| err("blocked", "流程完成需要已接纳的证据"))?;
            // A source annotated with a platform operation is witnessed here. One
            // annotated with a Human confirmation, or left unannotated, is a sealed
            // step result that the contract's verifier weighs below.
            let Some(operation) = entry.platform_operation.as_deref() else {
                continue;
            };
            let execution = root
                .instance
                .steps
                .iter()
                .find(|step| step.step == entry.source.step)
                .ok_or_else(|| err("storage", "完成证据生产步骤缺失"))?;
            commit.witness(self.witnessed_platform_evidence(
                &root.record.id,
                &root.instance.root_instance_id,
                execution,
                operation,
                proof,
            )?)?;
        }
        // Every contract that guards completion has to allow it, with the same
        // facts and context an operation gets.
        let guards: Vec<(String, OperationEvidence)> = root
            .instance
            .plan
            .document
            .operation_evidence
            .iter()
            .filter(|(_, binding)| binding.checks.contains_key("$completion"))
            .map(|(contract, binding)| (contract.clone(), binding.clone()))
            .collect();
        for (contract, binding) in guards {
            let mut evidence = PlatformPlan {
                domain_checks: Vec::new(),
                action: PlatformAction::Value(Value::Null),
                basis: ReadSet::new(Vec::new())?,
                changes: Vec::new(),
                head: None,
                fence: None,
                permit: None,
            };
            let names = binding.checks["$completion"].clone();
            let sealed = self.operation_facts(&binding, &names, &resources, &mut evidence, None)?;
            let input = self.completion_evidence_input(
                &contract,
                &binding,
                &resources,
                sealed,
                &mut evidence,
            )?;
            commit.witness(evidence.basis.versions().iter().cloned())?;
            // The answer is observed against the facts it was given. Until the facts
            // change, a later attempt replays it instead of asking the verifier again.
            let mut anchor = record(
                "workflow_completion_evidence",
                root.record.id.clone(),
                root.record.scope.clone(),
                contract.clone(),
                1,
                None,
                json!({"contract":contract,"verifier":binding.verifier}),
                true,
            );
            anchor.id = format!(
                "workflow-completion-evidence:{}",
                configuration_hash(&(root.record.id.as_str(), contract.as_str()))
            );
            let phase = format!("domain-authorization:{}", configuration_hash(&input));
            let answer =
                if let Some((witnessed, answer)) = self.platform_observed(&anchor, &phase)? {
                    commit.witness([witnessed])?;
                    answer
                } else {
                    let answer = self
                        .read_evidence_decision(&root.instance.project_id, &binding.verifier, input)
                        .map(Some);
                    let witnessed = self.platform_observe(&anchor, &phase, &answer)?;
                    commit.witness([witnessed])?;
                    answer
                };
            let decision = answer?.ok_or_else(|| err("storage", "领域验证器没有给出决定"))?;
            commit.new_record(
                record(
                    "workflow_completion_evidence",
                    root.record.id.clone(),
                    root.record.scope.clone(),
                    contract.clone(),
                    1,
                    None,
                    json!({"contract":contract,"verifier":binding.verifier,"decision":decision}),
                    false,
                ),
                "workflow-completion-evidence",
            )?;
        }
        let decision = commit.decision(root, None, "complete", reason)?;
        let submitted = commit.commit_domain_outputs(&root.instance, &facts.facts, &decision)?;
        commit.record_domain_submission(&root.instance, &submitted)?;
        self.observe_improvement_use(root, &decision, commit)?;
        self.observe_periodic_tasks(root, &decision, commit)?;
        commit.new_record(record("workflow_completion",root.record.id.clone(),root.record.scope.clone(),reason.into(),1,None,json!({"plan_revision_id":root.instance.active_plan_revision_id,"decision_id":decision}),true),"workflow-completion")?;
        let mut next = root.instance.as_ref().clone();
        next.status = StepExecutionStatus::Completed;
        next.control_version += 1;
        commit.header(root, &next)?;
        Ok(json!({"completed":true,"decision_id":decision}))
    }

    pub(crate) fn prepare_native_confirmation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        payload: &Value,
        manual: bool,
        facts: &WorkflowFacts,
    ) -> Result<()> {
        crate::discussion_rules::require_current(&resources.instance.plan.document)?;
        require(
            commit.context.can_sign_human_decision(),
            "人工确认需要实际 Human 来源",
        )?;
        if commit.method != "workflow.decision.resolve" {
            let rule = countersign::rule(commit, resources)?;
            require(
                !countersign::restricted(&rule) && !rule["within_minutes"].is_u64(),
                "请按已确认的决定职责发起正式审批",
            )?;
        }
        let execution = &resources.execution;
        require(
            matches!(
                execution.status,
                StepExecutionStatus::AwaitingAcceptance | StepExecutionStatus::WaitingConfirmation
            ) && !resources.instance.cancel_requested,
            "原步骤不再等待确认",
        )?;
        require(
            payload["execution_id"] == execution.id
                && payload["input_digest"] == execution.input_digest
                && payload["outputs"] == json!(execution.outputs),
            "确认内容不属于原执行",
        )?;
        require(
            self.exact_human_review_rejection(commit, resources)?
                .is_none(),
            "本轮评审产物已被人工退回，需返工后重新审批",
        )?;
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "确认步骤定义缺失"))?;
        require_explicit_decision(commit.method, &step.tags)?;
        let valid = step.completion.evaluate(facts);
        require(
            valid || self.check_recovery(commit, resources)?.is_none(),
            "此独立测试失败需要团队主管恢复，不能作为审批通过",
        )?;
        if manual || !valid {
            text(payload, "reason")?;
        }
        if !valid && !manual {
            require(
                step.allow_completion_override && payload["override_completion"] == true,
                "完成条件未满足且未授权直接通过",
            )?;
        }
        self.require_unsigned_output(commit, resources)?;
        let acknowledgements = &commit.command.payload["acknowledgements"];
        if !acknowledgements.is_null() {
            require(
                acknowledgements.is_array() && acknowledgements.to_string().len() <= 16 * 1024,
                "附加确认必须是有界的逐项决定",
            )?;
            text(payload, "reason")?;
        }
        if let Some(domain) = &self.domain_reader {
            commit.witness(domain.confirmation_reads(self, resources, payload)?)?;
        }
        self.verify_confirmation(commit, resources, &payload["reason"], None)?;
        commit.new_record(record("workflow_confirmation",execution.id.clone(),resources.record.scope.clone(),"人工确认".into(),1,None,json!({"execution_id":execution.id,"actor":commit.context.actor(),"operator":commit.context.operator_identity(),"input_digest":execution.input_digest,"outputs":execution.outputs,"reason":payload["reason"],"override_completion":!valid,"manual_approval":manual,"approval_basis":payload["approval_basis"],"exception_scope":payload["exception_scope"],"request_id":payload["request_id"],"acknowledgements":acknowledgements}),true),"workflow-confirmation")?;
        if payload["accept_result"] == true {
            let driver = one(
                self.store.as_ref(),
                "workflow_driver_root",
                &resources.instance.root_instance_id,
            )?;
            commit.witness([version(&driver)])?;
            require(
                driver
                    .value
                    .as_ref()
                    .is_none_or(|row| !agent_driver(&row["data"]["mode"])),
                "Agent 流程的人工决定只能确认；结果必须由团队主管接纳",
            )?;
            require(
                !commit.execution_active(resources)?,
                "原执行器或工具调用尚未停止，请稍后重试",
            )?;
            let (reads, changes) = self.resume_native_workflow_wait(execution)?;
            commit.witness(reads.versions().iter().cloned())?;
            for change in changes {
                commit.change(change)?;
            }
            let mut next = execution.clone();
            next.status = StepExecutionStatus::Completed;
            commit.step(resources, &mut next)?;
            let root = WorkflowHeaderFacts {
                record: resources.record.clone(),
                instance: resources.instance.clone(),
                header: resources.header.clone(),
            };
            commit.decision(
                &root,
                Some(execution),
                "accept",
                payload["reason"]
                    .as_str()
                    .unwrap_or("实际人类确认并接纳当前结果"),
            )?;
        } else if execution.time_budget.is_some() {
            self.close_execution_human_wait(commit, resources)?;
        }

        Ok(())
    }
    fn native_workflow_decision(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            context.can_sign_human_decision(),
            "只有实际人类可以签署决定",
        )?;
        let selected = one(
            self.store.as_ref(),
            "governance",
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少决定目标"))?,
        )?;
        let pending = restored(self, &selected)?;
        if c.expected_revision != Some(selected.revision) {
            return Err(err("revision_conflict", "原决定版本已变化"));
        }
        require(
            pending.r#type == "workflow_pending_decision" && pending.data["status"] == "pending",
            "原决定已经结束",
        )?;
        let mut commit = WorkflowCommit::new(self, "workflow.decision.resolve", c, context)?;
        let approved = match (
            c.payload.get("approved"),
            c.payload.get("delegate_to"),
            c.payload.get("delegate_until"),
            c.payload.get("revoke_delegation"),
        ) {
            (Some(Value::Bool(value)), None, None, None) => *value,
            (None, Some(_), Some(_), None) | (None, None, None, Some(Value::Bool(true))) => false,
            _ => return Err(err("invalid_params", "需要明确选择批准、拒绝、转交或撤回")),
        };
        let reason = text(&c.payload, "reason")?;
        let result =
            self.prepare_controller_decision(&mut commit, &selected, pending, approved, &reason)?;
        commit.finish(fingerprint, result)
    }
    fn require_step_decision(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        operation: &str,
        arguments: &Value,
    ) -> Result<()> {
        let resources = root.step(self, &text(arguments, "execution_id")?)?;
        require_step_versions(
            &resources.execution,
            resources.step.revision,
            root.instance.control_version,
            operation,
            arguments,
        )?;
        if operation == "workflow.step.input" {
            text(arguments, "input").map_err(|_| {
                err("invalid_params", format!(
                    "arguments.input 必填。请填写获人工确认后要转交给「{}」执行 {} 的确切内容。interaction 只用于说明请人决定的事项。",
                    resources.execution.step, resources.execution.id
                )).with_context("workflow.decision.request", json!({
                    "operation":operation,"instance_id":root.record.id,
                    "execution_id":resources.execution.id,
                    "expected_step_revision":resources.step.revision,
                    "plan_revision_id":root.instance.active_plan_revision_id,
                    "control_version":root.instance.control_version
                }))
            })?;
            // An Agent may claim a platform material that does not exist (round 10:
            // an architect filed a new experiment as one). A manager that found
            // nothing to transfer asks a person; material it has read still cannot
            // be relayed through a person (the read-material guard below).
        }
        if matches!(commit.context.actor(), WorkflowActor::Controller { .. })
            && matches!(
                operation,
                "workflow.step.retry" | "workflow.step.rework" | "workflow.execution.reconcile"
            )
        {
            // A blocked decision reports recovery on the consumer. Asking for
            // approval on its completed producer must not skip that recovery.
            // Preserve project policies that explicitly reserve rework for a human.
            if operation == "workflow.step.rework"
                && arguments["rework"].is_null()
                && let WorkflowActor::Controller { controller_id, .. } = commit.context.actor()
            {
                let row = one(self.store.as_ref(), "governance", controller_id)?;
                let controller: WorkflowController = restored(self, &row)?.decode()?;
                commit.witness([version(&row)])?;
                if permits_automatic_rework(&controller.policy) {
                    let impacted = root.instance.plan.document.impacted_nodes(
                        &std::collections::BTreeSet::from([resources.execution.step.clone()]),
                    );
                    for gate in root.instance.steps.iter().filter(|step| {
                        step.status == StepExecutionStatus::WaitingConfirmation
                            && impacted.contains(&step.step)
                    }) {
                        let current = root.step(self, &gate.id)?;
                        let state = self.native_step_readiness(root, &current)?;
                        let recovery = &state["recovery"];
                        if is_automatic_rework(recovery) {
                            return Err(err(
                                "technical_recovery_pending",
                                format!(
                                    "下游 {} 的签署门禁允许主管自主返工。请按实际证据从责任步骤直接调用 workflow.step.rework，填写 reason，省略 decision_ref、rework 和 preview_hash。不得预设复核结论。",
                                    gate.step
                                ),
                            ));
                        }
                    }
                }
            }
            let ready = self.native_step_readiness(root, &resources)?;
            if matches!(
                ready["recovery"]["status"].as_str(),
                Some("needs_manager" | "in_flight")
            ) || ready["source_publication_recovery"]["retry_allowed"] == true
                || ready["source_publication_recovery"]["pending"] == true
            {
                return Err(err(
                    "technical_recovery_pending",
                    format!(
                        "调度 Agent 须先处理此执行的可恢复异常，暂不能请人决定 {operation}。{}",
                        crate::workflow_recovery::recovery_next_step(&resources.execution, &ready)
                    ),
                ));
            }
        }
        commit.witness(resources.reads.versions().iter().cloned())
    }
    pub(crate) fn close_execution_human_wait(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let mut next = resources.execution.clone();
        if let Some(budget) = next.time_budget.as_mut() {
            budget.resume_after_person(now());
            budget.human_wait_closed = true;
            commit.step(resources, &mut next)?;
        }
        Ok(())
    }
    pub(crate) fn prepare_controller_decision(
        &self,
        commit: &mut WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        pending: ConfigurationRecord,
        approved: bool,
        reason: &str,
    ) -> Result<Value> {
        require(
            commit.context.can_sign_human_decision(),
            "决定需要实际 Human 来源",
        )?;
        let binding = commit.context.decision_binding(&pending)?;
        let root = WorkflowHeaderFacts::read(self, &pending.definition_id)?;
        root.active()?;
        require(
            pending.r#type == "workflow_pending_decision"
                && pending.data["status"] == "pending"
                && root.instance.active_plan_revision_id == pending.data["plan_revision_id"],
            "原决定或计划已经变化",
        )?;
        commit.witness([version(selected), version(&root.header)])?;
        let operation = pending.data["request"]["operation"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if approved {
            commit.witness(self.workflow_peer_guard(&root.instance.root_instance_id, None)?)?;
        }
        let mut data = pending.data.clone();
        let waiting = countersign::vote(commit, &mut data, approved, reason)?;
        let arguments = pending.data["request"]["arguments"].clone();
        let args = &arguments;
        if args["execution_id"].is_string()
            && !matches!(
                operation.as_str(),
                "workflow.step.confirm" | "workflow.step.accept" | "workflow.step.approve"
            )
        {
            self.require_step_decision(commit, &root, &operation, args)?;
        }
        if matches!(
            operation.as_str(),
            "workflow.step.confirm" | "workflow.step.accept" | "workflow.step.approve"
        ) {
            let resources = root.step(self, &text(args, "execution_id")?)?;
            self.require_execution_time(&resources)?;
            require(
                matches!(
                    resources.execution.status,
                    StepExecutionStatus::AwaitingAcceptance
                        | StepExecutionStatus::WaitingConfirmation
                ) && args["input_digest"] == resources.execution.input_digest
                    && args["outputs"] == json!(resources.execution.outputs),
                "待决定的执行与产物已变化",
            )?;
            commit.witness(resources.reads.versions().iter().cloned())?;
            if operation == "workflow.step.approve" {
                require(
                    pending.data["request"]["approval_basis"]
                        == self.native_approval_basis(commit, &resources)?,
                    "人工例外的评审、候选或输入已经变化",
                )?;
            }
            let definition = resources
                .instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == resources.execution.step)
                .ok_or_else(|| err("storage", "原决定步骤缺失"))?;
            // Count no implicit vote, even when additional signers remain.
            require_explicit_decision(commit.method, &definition.tags)?;
            if approved && !waiting {
                if matches!(
                    operation.as_str(),
                    "workflow.step.confirm" | "workflow.step.approve"
                ) || definition.confirmation == ConfirmationPolicy::Human
                {
                    let mut selection = FactSelection::default();
                    selection.rule(&definition.completion);
                    let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
                    commit.witness(facts.reads.versions().iter().cloned())?;
                    let mut payload = args.clone();
                    payload["reason"] = json!(reason);
                    payload["request_id"] = json!(pending.id);
                    payload["approval_basis"] = pending.data["request"]["approval_basis"].clone();
                    payload["exception_scope"] =
                        pending.data["request"]["interaction"]["issues"].clone();
                    let driver = one(
                        self.store.as_ref(),
                        "workflow_driver_root",
                        &root.instance.root_instance_id,
                    )?;
                    commit.witness([version(&driver)])?;
                    // A manager's request grants permission to sign these exact
                    // outputs. It never delegates business acceptance to Human.
                    payload["accept_result"] = json!(
                        operation != "workflow.step.approve"
                            && pending.data["actor"]["kind"] == "human"
                            && driver
                                .value
                                .as_ref()
                                .is_none_or(|row| !agent_driver(&row["data"]["mode"]))
                    );
                    self.prepare_native_confirmation(
                        commit,
                        &resources,
                        &payload,
                        operation == "workflow.step.approve",
                        &facts.facts,
                    )?;
                }
            } else if !waiting && resources.execution.time_budget.is_some() {
                self.close_execution_human_wait(commit, &resources)?;
            }
        }
        if waiting {
            let mut result = commit.context.decision_options(
                &data["request"],
                &data,
                &data["operator"]["subject_id"],
            );
            result.as_object_mut().unwrap().remove("counted");
            result["id"] = json!(pending.id);
            result["revision"] = json!(pending.revision + 1);
            result["status"] = json!("pending");
            commit.replace_record(selected, pending, data)?;
            return Ok(result);
        }
        let id=commit.new_record(record("workflow_human_decision",pending.id.clone(),pending.scope.clone(),reason.into(),1,None,json!({"binding":binding,"approved":approved,"actor":commit.context.actor(),"operator":commit.context.operator_identity(),"plan_revision_id":pending.data["plan_revision_id"],"request":pending.data["request"],"reason":reason,"votes":data["votes"],"transfer_history":data["transfer_history"]}),true),"workflow-human-decision")?;
        let result = json!({"id":pending.id,"status":if approved{"approved"}else{"rejected"},"decision_ref":id});
        data["status"] = json!(if approved { "approved" } else { "rejected" });
        data["decision_ref"] = json!(id);
        let pending_id = pending.id.clone();
        commit.replace_record(selected, pending, data)?;
        if approved
            && matches!(
                operation.as_str(),
                "workflow.step.confirm" | "workflow.step.accept" | "workflow.step.approve"
            )
        {
            let resources = root.step(self, &text(args, "execution_id")?)?;
            self.settle_matching_step_decisions(commit, &resources, reason, Some(&pending_id))?;
        }
        Ok(result)
    }
    pub(crate) fn settle_matching_step_decisions(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        reason: &str,
        skip: Option<&str>,
    ) -> Result<()> {
        let selected = one(
            self.store.as_ref(),
            "workflow_step_decisions",
            &resources.execution.id,
        )?;
        commit.witness([version(&selected)])?;
        for raw in selected
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let row = ConfigurationRecord::from_storage(raw.clone())?;
            if skip == Some(row.id.as_str()) {
                continue;
            }
            let args = &row.data["request"]["arguments"];
            if row.definition_id != resources.record.id
                || row.data["plan_revision_id"] != resources.instance.active_plan_revision_id
                || args["input_digest"] != resources.execution.input_digest
                || args["outputs"] != json!(resources.execution.outputs)
            {
                continue;
            }
            let selected = ResourceSnapshot {
                resource: ResourceKey::new("governance", &row.id),
                revision: row.revision,
                value: Some(raw.clone()),
            };
            require(
                !countersign::restricted(&row.data["request"]),
                "须先完成该结果的独立决定",
            )?;
            let binding = commit.context.decision_binding(&row)?;
            let id=commit.new_record(record("workflow_human_decision",row.id.clone(),row.scope.clone(),reason.into(),1,None,json!({"binding":binding,"approved":true,"actor":commit.context.actor(),"operator":commit.context.operator_identity(),"plan_revision_id":row.data["plan_revision_id"],"request":row.data["request"],"reason":reason,"source":"workflow_confirmation"}),true),&format!("workflow-human-decision:{}",row.id))?;
            let mut data = row.data.clone();
            data["status"] = json!("approved");
            data["decision_ref"] = json!(id);
            commit.replace_record(&selected, row, data)?;
        }
        Ok(())
    }
}
