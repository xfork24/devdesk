//! Actual ancestors, input-runtime evidence and immutable continuation inputs.
use crate::{
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_outputs::WorkflowOutputProof,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::{BTreeMap, BTreeSet};
type ChildOutputObservation = (serde_json::Map<String, Value>, WorkflowOutputProof, u64);
impl Engine {
    pub(crate) fn native_workflow_cancelled(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        _resources: &WorkflowResources,
    ) -> Result<bool> {
        Ok(self.workflow_observation_control(commit, root)?.0)
    }

    /// Cancellation wins over a pause at any level. Already issued operations
    /// still need their receipts observed while new sends must wait.
    pub(crate) fn workflow_observation_control(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
    ) -> Result<(bool, bool)> {
        let mut paused = false;
        let mut current = root.record.id.clone();
        let mut seen = BTreeSet::new();
        loop {
            require(seen.insert(current.clone()), "实际流程祖先存在环")?;
            let run = one(self.store.as_ref(), "workflow_run_authority", &current)?;
            commit.witness([version(&run)])?;
            let value = run
                .value
                .as_ref()
                .ok_or_else(|| err("not_found", "原祖先流程缺失"))?;
            require(
                value["project_id"] == root.instance.project_id,
                "实际祖先流程跨项目",
            )?;
            paused |= value["paused"] == true;
            if value["cancel_requested"] == true
                || (current != root.record.id
                    && matches!(value["status"].as_str(), Some("completed" | "cancelled")))
            {
                return Ok((true, paused));
            }
            let Some(parent) = value["parent_execution_id"].as_str() else {
                return Ok((false, paused));
            };
            let owner = one(self.store.as_ref(), "workflow_execution_owner", parent)?;
            commit.witness([version(&owner)])?;
            current = text(
                owner
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "原父执行归属缺失"))?,
                "instance_id",
            )?;
            let step = one(
                self.store.as_ref(),
                "workflow_step_authority",
                &json!([current, parent]).to_string(),
            )?;
            commit.witness([version(&step)])?;
            if step.value.as_ref().is_none_or(|s| {
                s["stop_requested"] == true
                    || matches!(
                        s["status"].as_str(),
                        Some("completed" | "skipped" | "cancelled")
                    )
            }) {
                return Ok((true, paused));
            }
        }
    }
    pub(crate) fn native_workflow_runtime_context(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        session: &Session,
    ) -> Result<Value> {
        let binding = session
            .runtime_binding
            .as_ref()
            .map(|b| crate::workflow_facts::public_binding(&session.id, b));
        let manifest = one(
            self.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{}", resources.execution.id),
        )?;
        commit.witness([version(&manifest)])?;
        let mut inputs = BTreeMap::new();
        let mut signed = BTreeMap::new();
        if let Some(raw) = &manifest.value {
            require(
                raw["type"] == "workflow_input_manifest"
                    && raw["immutable"] == true
                    && raw["data"]["input_digest"] == resources.execution.input_digest,
                "原运行上下文缺少冻结输入证据",
            )?;
            let targets = raw["data"]["targets"]
                .as_array()
                .ok_or_else(|| err("storage", "输入证据目标缺失"))?;
            for target in targets {
                let Some(id) = target["origin_ref"].as_str() else {
                    continue;
                };
                let output = one(self.store.as_ref(), "governance", id)?;
                commit.witness([version(&output)])?;
                if let Some(raw) = &output.value
                    && raw["type"] == "workflow_output"
                    && raw["immutable"] == true
                    && raw["data"]["provenance"]["kind"] == "agent"
                {
                    let runs = raw["data"]["provenance"]["runtime_executions"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    if !runs.is_empty() {
                        if let Some(reference) =
                            raw["data"]["provenance"]["approved_input_ref"].as_str()
                        {
                            signed.insert(
                                text(target, "input")?,
                                (id.to_owned(), reference.to_owned()),
                            );
                        }
                        inputs.insert(
                            text(target, "input")?,
                            json!({"source_output_id":id,"runtime_executions":runs}),
                        );
                    }
                }
            }
        }
        let mut exceptions = Vec::new();
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == resources.execution.step)
            .ok_or_else(|| err("storage", "步骤合同缺失"))?;
        let ancestors = resources.instance.plan.document.ancestors(step);
        for e in resources
            .instance
            .steps
            .iter()
            .filter(|e| ancestors.contains(e.step.as_str()))
        {
            let selected = one(self.store.as_ref(), "workflow_confirmations", &e.id)?;
            commit.witness([version(&selected)])?;
            for row in selected
                .value
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if row["data"]["manual_approval"] == true
                    && row["data"]["input_digest"] == e.input_digest
                    && row["data"]["outputs"] == json!(e.outputs)
                {
                    exceptions.push(json!({"confirmation_ref":row["id"],"execution_id":e.id,"outputs":e.outputs,"reason":row["data"]["reason"],"scope":row["data"]["exception_scope"],"basis":row["data"]["approval_basis"]}));
                }
            }
        }
        let mut context = json!({"human_exceptions":exceptions});
        // Only a declared review consuming a producer's entire current output
        // can see a note for its last continuation. A stale execution, partial
        // pointer or unrelated branch cannot inherit a manager clarification.
        let plan = &resources.instance.plan.document;
        if plan
            .review_policies
            .values()
            .any(|p| p.review_step == step.key)
        {
            let mut notes = BTreeMap::new();
            let mut approvals = BTreeMap::new();
            for (name, binding) in &step.inputs {
                let InputBinding::Source { source } = binding else {
                    continue;
                };
                if !source.pointer.is_empty() {
                    continue;
                }
                let Some(producer) = resources.instance.steps.iter().find(|e| {
                    e.step == source.step
                        && e.status == StepExecutionStatus::Completed
                        && e.sequence > 1
                }) else {
                    continue;
                };
                let Some(output) = producer.outputs.get(&source.port) else {
                    continue;
                };
                if inputs
                    .get(name)
                    .is_none_or(|v| v["source_output_id"] != *output)
                {
                    continue;
                }
                if let Some((origin, reference)) = signed.get(name)
                    && origin == output
                    && producer.plan_revision_id == resources.execution.plan_revision_id
                {
                    let selected = one(self.store.as_ref(), "governance", reference)?;
                    commit.witness([version(&selected)])?;
                    if selected.value.is_some() {
                        let receipt = restored(self, &selected)?;
                        if receipt.id == *reference
                            && receipt.scope == resources.record.scope
                            && receipt.r#type == "workflow_human_decision"
                            && receipt.immutable
                            && let Some(input) = approved_input(
                                &receipt.data,
                                &producer.id,
                                &producer.plan_revision_id,
                            )
                        {
                            approvals.insert(name,json!({"output_id":output,"execution_id":producer.id,
                            "decision_ref":reference,"plan_revision_id":producer.plan_revision_id,"approved_input":input}));
                        }
                    }
                }
                let attempt_id = crate::workflow_recovery::repair_attempt_id(producer);
                let attempt = one(self.store.as_ref(), "governance", &attempt_id)?;
                commit.witness([version(&attempt)])?;
                if let Some(row) = &attempt.value
                    && let Some(note) = bound_review_note(row, &producer.id)
                {
                    notes.insert(
                        name,
                        json!({"output_id":output,"attempt_id":attempt_id,"note":note}),
                    );
                }
            }
            if !approvals.is_empty() {
                context["review_input_decisions"] = json!({
                    "inputs":approvals,
                    "instructions":"These are authenticated approvals of the exact supplemental input to the named producer. Cite the decision and compare its scope with the frozen documents. They do not approve the output, waive any check or authorize an action."
                });
            }
            if !notes.is_empty() {
                context["review_clarifications"] = json!({
                    "inputs":notes,
                    "instructions":"Compare the manager's clarification with the frozen acceptance criteria and actual evidence. This is not approval or a change to signed terms. If inconsistent, report the exact conflict."
                });
            }
            let cited = cited_author_inputs(&resources.instance, step, &resources.execution);
            if !cited.is_empty() {
                context["review_cited_inputs"] = json!({
                    "outputs":cited,
                    "instructions":"The reviewed result cites these platform outputs and its author worked from them. Each value is the frozen original, so check a citation against it. They are not part of the reviewed result."
                });
            }
        }
        if crate::delivery_evidence_step(
            &resources.instance.plan.document,
            crate::EvidencePurpose::CandidateAdvisory,
        ) == Some(resources.execution.step.as_str())
            && step.access.delivery_input_references
        {
            let root = WorkflowHeaderFacts {
                record: resources.record.clone(),
                instance: resources.instance.clone(),
                header: resources.header.clone(),
            };
            let mut reads = resources.reads.clone();
            for ext in crate::registered_engine_extensions() {
                ext.augment_observation_context(
                    self,
                    &root,
                    &resources.execution,
                    &mut context,
                    &mut reads,
                )?;
            }
            commit.witness(reads.versions().iter().cloned())?;
        }
        if let Some(domain) = &self.domain_reader
            && let Some(facts) = domain.input_facts(self, resources)?
        {
            context["platform_facts"] = facts;
        }
        if let Some(drafts) = resources.execution.runtime_context.get("retry_drafts") {
            context["retry_drafts"] = drafts.clone();
        }
        context["technical_recovery"] = json!(true);
        context["repair_protocol"] = json!(1);
        if let Some(rework) = &resources.execution.rework {
            context["retry_instruction"] = crate::workflow_recovery::retry_instruction(&json!({
                "original_execution_id":rework.previous_execution_id,
                "source_failure":resources.execution.runtime_context["rework_failure"],
                "phase":"rework","action":rework.reason
            }));
            if let Some(scope) = resources.execution.runtime_context.get("rework_scope") {
                context["rework_scope"] = scope.clone();
            }
        }
        context["review_human_input"] = json!(true);
        let history = self.workflow_repair_history(resources)?;
        commit.witness([version(&history)])?;
        context["repair_history"] = json!(
            history
                .value
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(16)
                .collect::<Vec<_>>()
        );
        let recovery = self.native_check_recovery_evidence(commit, &resources.execution)?;
        if !recovery.is_null() {
            context["independent_test_failure"] = recovery;
        }
        if let Some(previous) = &resources.execution.retry_of {
            let attempt = one(
                self.store.as_ref(),
                "governance",
                &crate::workflow_recovery::repair_attempt_id(&resources.execution),
            )?;
            commit.witness([version(&attempt)])?;
            if let Some(row) = attempt.value {
                let directive = &row["data"];
                require(
                    row["type"] == "workflow_repair_attempt"
                        && row["immutable"] == true
                        && directive["execution_id"] == resources.execution.id
                        && directive["original_execution_id"] == *previous,
                    "重试要求与原执行不符",
                )?;
                context["retry_instruction"] =
                    crate::workflow_recovery::retry_instruction(directive);
            }
            let directive = one(
                self.store.as_ref(),
                "governance",
                &format!("workflow-manager-retry:{}", resources.execution.id),
            )?;
            commit.witness([version(&directive)])?;
            if let Some(row) = directive.value {
                require(
                    row["type"] == "workflow_manager_retry"
                        && row["immutable"] == true
                        && row["definition_id"] == resources.execution.id
                        && row["data"]["source_execution_id"]
                            == json!(resources.execution.retry_of),
                    "重试指令与原执行不符",
                )?;
                context["manager_retry"] = row["data"].clone();
            }
        }
        if let Some(instruction) = context.get_mut("retry_instruction") {
            crate::workflow_delegation::record_latest(commit, resources, step, instruction)?;
        }
        crate::step_sessions::refresh(commit, resources, step, &mut context)?;
        let authors_independent_check =
            has_independent_check_consumer(&resources.instance.plan, step);
        let check_authoring_guidance =
            if authors_independent_check && let Some(domain) = &self.domain_reader {
                crate::extensions::test_authoring_guidance(domain, &resources.instance.project_id)?
            } else {
                None
            };
        let facts = crate::PromptFacts {
            execution: &resources.execution,
            authors_independent_check,
            check_authoring_guidance,
        };
        for ext in crate::registered_engine_extensions() {
            ext.contribute_prompt(crate::PromptSlot::StepObservation, &facts, &mut context);
        }
        let runtime = json!({"binding":binding,"inputs":inputs,"instructions":"binding is the kernel-frozen runtime selection for this Session, not a claim about arbitrary nested or remote commands. inputs contains kernel-observed outer harness execution facts bound to exact producer Turns and stop proofs. Use these image identities alongside the actual command logs and code snapshots; model-reported Node versions alone do not identify an image. Do not invent missing facts."});
        context
            .as_object_mut()
            .unwrap()
            .extend(runtime.as_object().unwrap().clone());
        Ok(context)
    }
    pub(crate) fn native_retry_supplement(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        execution: &StepExecution,
    ) -> Result<Option<String>> {
        let mut previous = execution.retry_of.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = previous {
            require(
                seen.insert(id.clone()) && seen.len() <= 32,
                "技术重试来源存在环或超过边界",
            )?;
            let history = one(self.store.as_ref(), "workflow_history_source", &id)?;
            let record = restored(self, &history)?;
            let old: StepExecution =
                serde_json::from_value(self.store.restore_runtime_value(&record.data)?)
                    .map_err(|e| err("storage", e.to_string()))?;
            require(
                record.r#type == "workflow_execution_history"
                    && record.immutable
                    && old.workflow_instance_id == execution.workflow_instance_id
                    && old.node_id == execution.node_id
                    && old.round == execution.round,
                "技术重试来源与原步骤不符",
            )?;
            commit.witness([version(&history)])?;
            let command =
                crate::workflow_recovery::step_operation(&old, "conversation.send", old.sequence);
            let input = one(self.store.as_ref(), "workflow_command_intent", &command)?;
            commit.witness([version(&input)])?;
            if let Some(raw) = &input.value {
                let facts = self
                    .store
                    .workflow_intent_facts(&text(raw, "id")?, false)?
                    .ok_or_else(|| err("not_found", "原输入意图缺失"))?;
                require(
                    facts.row.revision == input.revision && facts.record.definition_id == old.id,
                    "原输入意图在准备期间已变化",
                )?;
                let task: Value =
                    serde_json::from_str(&text(&facts.record.data["command"]["payload"], "input")?)
                        .map_err(|e| err("storage", e.to_string()))?;
                let supplemental = task["supplemental_input"].as_str();
                if let Some(reference) = supplemental
                    .and_then(|input| serde_json::from_str::<Value>(input).ok())
                    .filter(|value| {
                        value["kind"] == "platform_material"
                            && value["read_tool"] == "workflow.outputs.read"
                    })
                    .and_then(|value| {
                        Some(crate::workflow_material_inputs::MaterialInput {
                            source_id: value["source_id"].as_str()?.into(),
                            pointer: value["pointer"].as_str()?.into(),
                            value_digest: value["value_digest"].as_str()?.into(),
                        })
                    })
                {
                    if old.plan_revision_id != execution.plan_revision_id
                        || old.contract_digest != execution.contract_digest
                        || old.input_digest != execution.input_digest
                    {
                        return Ok(None);
                    }
                    let Some(reads) = self.supplemental_material_read(
                        &resources.instance,
                        &old,
                        &reference.source_id,
                        &reference.pointer,
                    )?
                    else {
                        return Ok(None);
                    };
                    let (_, value, _) = self.workflow_material_source(
                        &resources.instance.project_id,
                        &resources.instance.root_instance_id,
                        &reference.source_id,
                        &reference.pointer,
                    )?;
                    require(
                        configuration_hash(&value) == reference.value_digest,
                        "原补充材料摘要已变化",
                    )?;
                    commit.witness(reads.versions().iter().cloned())?;
                    commit.grant_material_input(resources, execution, &reference)?;
                }
                return Ok(supplemental.map(str::to_owned));
            }
            previous = old.retry_of;
        }
        Ok(None)
    }
    pub(crate) fn native_child_outputs(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        step: &StepDefinition,
    ) -> Result<Option<ChildOutputObservation>> {
        let group = one(
            self.store.as_ref(),
            "workflow_children_source",
            &resources.execution.id,
        )?;
        commit.witness([version(&group)])?;
        let raw = group
            .value
            .as_ref()
            .ok_or_else(|| err("invalid_workflow", "实际子流程关联缺失"))?;
        require(
            raw["type"] == "workflow_children" && raw["immutable"] == true,
            "子流程关联不是原不可变来源",
        )?;
        let ids: Vec<Id> = serde_json::from_value(raw["data"]["children"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let StepExecutor::Workflow { foreach, .. } = &step.executor else {
            return Err(err("storage", "非子流程步骤不能汇总"));
        };
        let mut values: BTreeMap<String, Vec<Value>> =
            step.outputs.keys().map(|k| (k.clone(), vec![])).collect();
        let mut finished = resources.execution.started.unwrap_or(0);
        // The disposition belongs to the parent invocation. Child side
        // effects retain their own observations.
        let cancelled_invocation = ExecutionFailureDisposition {
            kind: ExecutionFailureKind::Cancelled,
            effect: ExecutionFailureEffect::Applied,
        };
        for (index, id) in ids.iter().enumerate() {
            let child = WorkflowHeaderFacts::read(self, id)?;
            commit.witness([version(&child.header)])?;
            require(
                child.instance.parent_execution_id.as_deref()
                    == Some(resources.execution.id.as_str())
                    && child.instance.root_instance_id == resources.instance.root_instance_id
                    && child.instance.project_id == resources.instance.project_id,
                "实际子流程不属于原调用",
            )?;
            if let Some(failed) = child.instance.steps.iter().find(|e| {
                matches!(
                    e.status,
                    StepExecutionStatus::Failed
                        | StepExecutionStatus::Cancelled
                        | StepExecutionStatus::NeedsReconciliation
                )
            }) {
                let selected = child.step(self, &failed.id)?;
                commit.witness(selected.reads.versions().iter().cloned())?;
                let mut error = err(
                    "child_execution_failed",
                    format!("实际子流程执行未成功：{}", selected.execution.reason),
                );
                error.execution_failure = selected
                    .execution
                    .failure
                    .map(|failure| ExecutionFailureDisposition {
                        kind: failure.kind,
                        effect: failure.effect,
                    })
                    .or_else(|| {
                        (selected.execution.status == StepExecutionStatus::Cancelled)
                            .then_some(cancelled_invocation)
                    });
                return Err(error);
            }
            if child.instance.status == StepExecutionStatus::Cancelled {
                let mut error = err("child_execution_failed", "实际子流程已经取消");
                error.execution_failure = Some(cancelled_invocation);
                return Err(error);
            }
            if child.instance.status != StepExecutionStatus::Completed {
                return Ok(None);
            }
            if let Some(collection) = foreach {
                let members = raw["data"]["collection"]["value"]
                    .as_array()
                    .ok_or_else(|| err("storage", "原集合成员未冻结"))?;
                require(
                    members.len() == ids.len()
                        && child.instance.inputs.get(&collection.item_input) == members.get(index),
                    "汇总集合成员遗漏、重复或顺序变化",
                )?;
            }
            let first = child
                .instance
                .steps
                .first()
                .ok_or_else(|| err("storage", "实际子流程没有执行步骤"))?;
            let selected = child.step(self, &first.id)?;
            let mut selection = FactSelection::default();
            for name in step.outputs.keys() {
                selection.source(
                    child
                        .instance
                        .plan
                        .document
                        .outputs
                        .get(name)
                        .ok_or_else(|| err("invalid_workflow", "子流程未声明汇总端口"))?,
                );
            }
            let facts = selected.selected_facts(self.store.as_ref(), &selection)?;
            commit.witness(facts.reads.versions().iter().cloned())?;
            for name in step.outputs.keys() {
                let source = &child.instance.plan.document.outputs[name];
                values.get_mut(name).unwrap().push(
                    facts
                        .facts
                        .value(source)
                        .cloned()
                        .ok_or_else(|| err("output_invalid", "实际完成子流程缺少声明产物"))?,
                );
            }
            finished = finished.max(
                child
                    .instance
                    .steps
                    .iter()
                    .filter_map(|e| e.finished)
                    .max()
                    .unwrap_or(child.record.created_at),
            );
        }
        let outputs = values
            .into_iter()
            .map(|(name, mut values)| {
                Ok((
                    name,
                    if foreach.is_some() {
                        json!(values)
                    } else {
                        require(values.len() == 1, "非集合子流程必须有唯一真实成员")?;
                        values.remove(0)
                    },
                ))
            })
            .collect::<Result<serde_json::Map<_, _>>>()?;
        Ok(Some((
            outputs.clone(),
            WorkflowOutputProof::Children { ids, outputs },
            finished,
        )))
    }
}

// Use the actual frozen recipe binding so this also covers renamed steps and
// applies only to the agent authoring tests for a Red run.
fn has_independent_check_consumer(
    plan: &ConfiguredWorkflowPlan,
    producer: &StepDefinition,
) -> bool {
    matches!(producer.executor, StepExecutor::Agent { .. })
        && plan.document.steps.iter().any(|step| {
            let StepExecutor::Tool { tool_ref, arguments, .. } = &step.executor else {
                return false;
            };
            plan.definitions.get(tool_ref).is_some_and(|tool| {
                crate::handler_registry::stored_definition_semantics(&tool.data)
                    .is_some_and(|s| s.supports_independent_check_authoring)
            })
                && matches!(arguments.get("expect_assertion_failure"), Some(InputBinding::Constant { value }) if value == &json!(true))
                && matches!(arguments.get("recipe"), Some(InputBinding::Source { source }) if source.step == producer.key && source.pointer == "/recipe")
        })
}

// A decision approves the manager's exact input, not arbitrary quotations,
// the approver's private reason or a previous plan's broader permissions.
/// Upstream outputs that the reviewed result names and its author was given,
/// but the review was not. Without them a reviewer can only report that the
/// citation cannot be checked, and no rewrite by the author changes that.
fn cited_author_inputs(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    review: &StepExecution,
) -> BTreeMap<Id, Value> {
    let upstream =
        |step: &StepDefinition| -> Vec<(String, configured_runtime::WorkflowInputOrigin)> {
            step.inputs
                .iter()
                .filter(|(name, _)| {
                    !step.access.workspace_input_internal
                        || step.access.workspace_input.as_ref() != Some(*name)
                })
                .filter_map(|(name, binding)| match binding {
                    InputBinding::Source { source } if source.step != "$input" => {
                        Some((name.clone(), instance.input_origin(source)?))
                    }
                    _ => None,
                })
                .collect()
        };
    let given: BTreeSet<Id> = upstream(step)
        .into_iter()
        .map(|(_, origin)| origin.output_id)
        .collect();
    let mut cited = BTreeMap::new();
    for binding in step.inputs.values() {
        let InputBinding::Source { source } = binding else {
            continue;
        };
        let (Some(author), Some(execution)) = (
            instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == source.step),
            instance.steps.iter().find(|e| e.step == source.step),
        ) else {
            continue;
        };
        for (name, origin) in upstream(author) {
            let (Some(value), false) = (
                execution.inputs.get(&name),
                given.contains(&origin.output_id),
            ) else {
                continue;
            };
            if review
                .inputs
                .values()
                .any(|input| names(input, &origin.output_id))
            {
                cited.entry(origin.output_id).or_insert_with(|| {
                    json!({"author_step":author.key,"input":name,"pointer":origin.pointer,
                        "value_digest":configuration_hash(value),"value":value})
                });
            }
        }
    }
    cited
}

fn names(value: &Value, id: &str) -> bool {
    match value {
        Value::String(text) => text.contains(id),
        Value::Array(items) => items.iter().any(|item| names(item, id)),
        Value::Object(fields) => fields.values().any(|field| names(field, id)),
        _ => false,
    }
}

fn approved_input<'a>(data: &'a Value, execution: &str, plan: &str) -> Option<&'a str> {
    let request = &data["request"];
    let args = &request["arguments"];
    (data["approved"] == true
        && data["actor"]["kind"] == "human"
        && data["plan_revision_id"] == plan
        && request["operation"] == "workflow.step.input"
        && args["execution_id"] == execution)
        .then(|| args["input"].as_str())
        .flatten()
        .filter(|v| !v.trim().is_empty())
}

fn bound_review_note<'a>(row: &'a Value, execution: &str) -> Option<&'a str> {
    let data = &row["data"];
    (row["type"] == "workflow_repair_attempt"
        && row["immutable"] == true
        && data["phase"] == "manager"
        && data["original_execution_id"] == execution
        && data["execution_id"] == execution)
        .then(|| data["review_note"].as_str())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_input_is_exact_and_never_includes_the_approver_private_reason() {
        let data = json!({"actor":{"kind":"human"},"plan_revision_id":"p","approved":true,"reason":"private",
            "request":{"operation":"workflow.step.input","arguments":{"execution_id":"x","input":"agreed scope"}}});
        assert_eq!(approved_input(&data, "x", "p"), Some("agreed scope"));
        assert!(approved_input(&data, "old", "p").is_none());
        assert!(approved_input(&data, "x", "old").is_none());
        for (pointer, value) in [
            ("/approved", json!(false)),
            ("/actor/kind", json!("controller")),
            ("/request/operation", json!("workflow.step.confirm")),
            ("/request/arguments/input", json!("")),
        ] {
            let mut other = data.clone();
            *other.pointer_mut(pointer).unwrap() = value;
            assert!(approved_input(&other, "x", "p").is_none());
        }
    }

    #[test]
    fn review_note_is_bound_to_an_immutable_same_execution_attempt() {
        let row = json!({"type":"workflow_repair_attempt","immutable":true,"data":{
            "phase":"manager","original_execution_id":"x","execution_id":"x",
            "review_note":"check the original submission","action":"private"
        }});
        assert_eq!(
            bound_review_note(&row, "x"),
            Some("check the original submission")
        );
        assert!(bound_review_note(&row, "previous").is_none());
        for (pointer, bad) in [
            ("/type", json!("other")),
            ("/immutable", json!(false)),
            ("/data/phase", json!("human")),
            ("/data/execution_id", json!("previous")),
            ("/data/original_execution_id", json!("previous")),
            ("/data/review_note", Value::Null),
        ] {
            let mut changed = row.clone();
            *changed.pointer_mut(pointer).unwrap() = bad;
            assert!(bound_review_note(&changed, "x").is_none());
        }
    }

    #[test]
    fn independent_test_guidance_uses_the_red_recipe_binding() {
        let mut plan: ConfiguredWorkflowPlan = serde_json::from_value(json!({
            "workflow_revision_id": "fixture:1",
            "document": {"schema_version": 6, "steps": [
                {"key": "author", "name": "Author", "stage": "tests", "executor": {"type": "agent"}},
                {"key": "other", "name": "Other", "stage": "tests", "executor": {"type": "agent"}},
                {"key": "verify", "name": "Verify", "stage": "tests", "executor": {
                    "type": "tool", "tool_ref": "test-tool:1", "arguments": {
                        "recipe": {"type": "source", "source": {"step": "author", "port": "result", "pointer": "/recipe"}},
                        "expect_assertion_failure": {"type": "constant", "value": true}
                    }
                }}
            ]},
            "roles": {}, "definitions": {}, "permission_locks": {}, "tool_bindings": {},
            "execution_selection": {"sandbox_ref": "sandbox:1", "harness": {"mode":"follow_target"}, "sandbox": {"mode":"follow_target"}},
            "integration_locks": {}, "specification_view": []
        })).unwrap();
        let _ = crate::register_extension(crate::ExtensionDescriptor {
            id: "test.red_authoring".into(),
            version: 1,
            handlers: vec![crate::RegisteredHandler {
                name: "sample.red_test".into(),
                semantics: crate::ToolSemantics {
                    supports_independent_check_authoring: true,
                    ..crate::ToolSemantics::standard()
                },
            }],
            core_inputs: vec![],
            core_input_selections: vec![],
            hooks: vec![],
            resources: vec![],
            provided_inputs: vec![],
            protected_workspace_paths: vec![],
            privileged: false,
            satisfies: Vec::new(),
        });
        let tool = crate::governance::record(
            "tool",
            "test-tool".into(),
            Scope::global(),
            "Tests".into(),
            1,
            None,
            json!({"qualified_name": "sample.red_test"}),
            true,
        );
        plan.definitions.insert("test-tool:1".into(), tool);
        assert!(has_independent_check_consumer(
            &plan,
            &plan.document.steps[0]
        ));
        assert!(!has_independent_check_consumer(
            &plan,
            &plan.document.steps[1]
        ));
        let StepExecutor::Tool { arguments, .. } = &mut plan.document.steps[2].executor else {
            unreachable!();
        };
        arguments.insert(
            "expect_assertion_failure".into(),
            InputBinding::Constant {
                value: json!(false),
            },
        );
        assert!(!has_independent_check_consumer(
            &plan,
            &plan.document.steps[0]
        ));
    }
}
