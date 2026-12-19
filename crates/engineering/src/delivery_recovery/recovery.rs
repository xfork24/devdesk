//! Recovery of frozen delivery actions under a new reconciliation authorization.
use crate::{
    platform_delivery::{DeliveryAction, delivery_source_operation},
    platform_plan::EngineeringPlatformAction,
    platform_publish::PublishAction,
    runtime_support::*,
};
use std::collections::BTreeSet;

pub(crate) const SOURCE_PUBLICATION_REWORK: &str = "rework_source_publication";
pub(crate) const SOURCE_PUBLICATION_RETRY: &str = "retry_source_publication";
pub(crate) const DELIVERY_CONFLICT: &str = "delivery_conflict";

pub(crate) struct DeliveryConflict {
    call_id: Id,
    details: Value,
    producer: Option<String>,
    context: RepositoryContext,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ConflictImpact {
    Implementation,
    Design,
    NeedsDecision,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ArchitectAssessment {
    impact: ConflictImpact,
    rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<ArchitectRecoveryPlan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum RecoveryStrategy {
    Rebase,
    Merge,
    Redesign,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ArchitectRecoveryPlan {
    strategy: RecoveryStrategy,
    instance_id: Id,
    step: String,
    role_ref: Id,
    retest: Vec<String>,
    instructions: String,
}

fn includes_path(paths: &[String], path: &str) -> bool {
    paths.iter().any(|root| {
        root == "." || path == root || path.strip_prefix(root).is_some_and(|s| s.starts_with('/'))
    })
}

fn material_body(value: &Value) -> Result<String> {
    if let Some(text) = value.as_str() {
        return Ok(text.to_owned());
    }
    serde_json::to_string_pretty(value).map_err(|e| err("serialization", e.to_string()))
}

fn recovery_option(resources: &WorkflowResources, strategies: &[&str]) -> Result<Value> {
    let instance = &resources.instance;
    let document = &instance.plan.document;
    let step = document
        .steps
        .iter()
        .find(|s| s.key == resources.execution.step)
        .ok_or_else(|| err("storage", "冲突返工步骤定义缺失"))?;
    let role = document
        .role(step)
        .ok_or_else(|| err("storage", "冲突返工角色未冻结"))?;
    let affected = document.impacted_nodes(&BTreeSet::from([step.key.clone()]));
    let tests = document.steps.iter().filter(|step| {
        matches!(&step.executor, StepExecutor::Tool { tool_ref, .. } if instance.plan.definitions.get(tool_ref)
            .is_some_and(|tool| matches!(tool.data["qualified_name"].as_str(), Some("tests.run" | "tests.project"))))
    }).map(|step| json!({"step":step.key,"name":step.name,"required_by_frozen_workflow":affected.contains(&step.key)})).collect::<Vec<_>>();
    Ok(
        json!({"instance_id":resources.record.id,"step":step.key,"name":step.name,
        "role_ref":role,"agent_ref":instance.role_agent_bindings.get(role),
        "strategies":strategies,"tests":tests}),
    )
}

fn assessment_matches_options(assessment: &ArchitectAssessment, options: &Value) -> bool {
    match (&assessment.impact, &assessment.plan) {
        (ConflictImpact::NeedsDecision, None) => true,
        (ConflictImpact::Implementation | ConflictImpact::Design, Some(plan)) => {
            let strategy = json!(plan.strategy);
            (matches!(assessment.impact, ConflictImpact::Design)
                == (plan.strategy == RecoveryStrategy::Redesign))
                && !plan.instructions.trim().is_empty()
                && plan.instructions.len() <= 8192
                && plan.retest.len() <= WORKFLOW_STEP_LIMIT
                && plan.retest.iter().collect::<BTreeSet<_>>().len() == plan.retest.len()
                && options.as_array().into_iter().flatten().any(|option| {
                    option["instance_id"] == plan.instance_id
                        && option["step"] == plan.step
                        && option["role_ref"] == plan.role_ref
                        && option["strategies"]
                            .as_array()
                            .is_some_and(|list| list.contains(&strategy))
                        && option["tests"].as_array().is_some_and(|tests| {
                            plan.retest
                                .iter()
                                .all(|key| tests.iter().any(|test| test["step"] == *key))
                        })
                })
        }
        _ => false,
    }
}

pub(crate) fn source_publication_recovery(resolution: &Value) -> bool {
    matches!(
        resolution.as_str(),
        Some(SOURCE_PUBLICATION_REWORK | SOURCE_PUBLICATION_RETRY)
    )
}

impl Eng<'_> {
    fn collect_conflict_materials(
        &self,
        commit: &mut WorkflowCommit<'_>,
        design: &WorkflowResources,
        failed: &WorkflowResources,
        attachments: &mut Vec<(String, Option<Id>, String)>,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        for (name, binding) in &failed.instance.plan.document.inputs {
            if let Some(value) = failed.instance.inputs.get(name) {
                let source = failed
                    .instance
                    .input_origin(&PortSource {
                        step: "$input".into(),
                        port: name.clone(),
                        pointer: String::new(),
                    })
                    .map(|origin| origin.output_id);
                let title = failed
                    .instance
                    .plan
                    .definitions
                    .get(&binding.delivery_ref)
                    .map(|delivery| delivery.name.clone())
                    .unwrap_or_else(|| name.clone());
                seen.insert(configuration_hash(value));
                attachments.push((title, source, material_body(value)?));
            }
        }
        for (name, value) in &design.execution.inputs {
            if seen.insert(configuration_hash(value)) {
                attachments.push((name.clone(), None, material_body(value)?));
            }
        }
        let document = &failed.instance.plan.document;
        let mut test_steps = BTreeSet::new();
        for step in &document.steps {
            if let StepExecutor::Tool {
                tool_ref,
                arguments,
                ..
            } = &step.executor
                && failed
                    .instance
                    .plan
                    .definitions
                    .get(tool_ref)
                    .is_some_and(|tool| {
                        matches!(
                            tool.data["qualified_name"].as_str(),
                            Some("tests.run" | "tests.project")
                        )
                    })
            {
                test_steps.insert(step.key.as_str());
                if let Some(InputBinding::Source { source }) = arguments.get("recipe") {
                    test_steps.insert(source.step.as_str());
                }
            }
        }
        let outputs = design
            .execution
            .outputs
            .values()
            .map(|output| (design, &design.execution, output))
            .chain(
                failed
                    .instance
                    .steps
                    .iter()
                    .filter(|step| {
                        test_steps.contains(step.step.as_str())
                            && step.status == StepExecutionStatus::Completed
                    })
                    .flat_map(|step| {
                        step.outputs
                            .values()
                            .map(move |output| (failed, step, output))
                    }),
            );
        for (scope, step, id) in outputs {
            let selected = one(self.store.as_ref(), "governance", id)?;
            let material = restored(self.0, &selected)?;
            require(
                material.r#type == "workflow_output"
                    && material.immutable
                    && material.scope == scope.record.scope
                    && material.data["execution_id"] == step.id
                    && material.data["input_digest"] == step.input_digest,
                "冲突材料与原冻结执行不符",
            )?;
            commit.witness([version(&selected)])?;
            let value = &material.data["value"];
            if seen.insert(configuration_hash(value)) {
                attachments.push((material.name, Some(id.clone()), material_body(value)?));
            }
        }
        Ok(())
    }

    pub(crate) fn checkpoint_conflict_resolution(
        &self,
        resources: &WorkflowResources,
        plan: &mut PlatformPlan,
        expected: &str,
    ) -> Result<Option<DeliveryConflictResolution>> {
        let document = &resources.instance.plan.document;
        let Some(green) = document
            .steps
            .iter()
            .find(|step| document.delivery_evidence_step("green") == Some(&step.key))
        else {
            return Ok(None);
        };
        let StepExecutor::Tool { arguments, .. } = &green.executor else {
            return Ok(None);
        };
        let Some(InputBinding::Source { source }) = arguments.get("workspace") else {
            return Ok(None);
        };
        if source.step != resources.execution.step {
            return Ok(None);
        }
        let Some(producer) = document
            .steps
            .iter()
            .find(|step| step.key == source.step)
            .and_then(|step| match step.dependencies.as_slice() {
                [key] => resources
                    .instance
                    .steps
                    .iter()
                    .find(|step| &step.step == key),
                _ => None,
            })
        else {
            return Ok(None);
        };
        let Some(rework) = producer.rework.as_ref().filter(|rework| {
            rework.assessment["kind"] == DELIVERY_CONFLICT
                && rework.assessment["architect_assessment"]["verdict"]["impact"]
                    == "implementation"
        }) else {
            return Ok(None);
        };
        let selected = one(
            self.store.as_ref(),
            "workflow_step",
            &json!([resources.record.id, producer.id]).to_string(),
        )?;
        require(
            selected
                .value
                .as_ref()
                .is_some_and(|row| row["status"] == "completed" && row["rework"] == json!(rework)),
            "冲突返工步骤已改变或尚未接纳",
        )?;
        plan.basis = plan.basis.merge([version(&selected)])?;
        let evidence = &rework.assessment["evidence"];
        let source_revision = text(evidence, "source_revision")?;
        require(source_revision == expected, "冲突返工源版本与冻结回执不符")?;
        let paths = evidence["files"]
            .as_array()
            .ok_or_else(|| err("storage", "冲突回执缺少路径清单"))?
            .iter()
            .map(|file| text(file, "path"))
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(DeliveryConflictResolution {
            source_revision,
            target_revision: text(evidence, "target_revision")?,
            paths,
            rebase: rework.assessment["private_rebase"].is_object(),
        }))
    }

    pub(crate) fn delivery_conflict(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<Option<DeliveryConflict>> {
        let execution = &resources.execution;
        let Some(id) = execution.tool_call_id.as_deref().filter(|_| {
            execution.status == StepExecutionStatus::Failed
                && execution.failure.as_ref().is_some_and(|f| {
                    f.code == DELIVERY_CONFLICT && f.effect == ExecutionFailureEffect::NotApplied
                })
        }) else {
            return Ok(None);
        };
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self.0, &selected)?;
        let request: PlatformToolRequest = serde_json::from_value(call.data["request"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let selected_effect = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self.0, &selected_effect)?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(EngineeringPlatformAction::Delivery(action)) =
            EngineeringPlatformAction::from_platform_action(&plan.action)?
        else {
            return Ok(None);
        };
        let DeliveryAction::OpenSource {
            context,
            source,
            target,
            projection,
            ..
        } = action.as_ref()
        else {
            return Ok(None);
        };
        let failure: Error = serde_json::from_value(call.data["error"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(details) = failure
            .context
            .into_iter()
            .find_map(|entry| (entry.operation == DELIVERY_CONFLICT).then_some(entry.details))
        else {
            return Ok(None);
        };
        if call.r#type != "platform_call"
            || call.scope != resources.record.scope
            || call.data["status"] != "failed"
            || call.data["remote_effect"] != "not_applied"
            || failure.code != DELIVERY_CONFLICT
            || request.definition.qualified_name != "git.delivery.open"
            || request.caller.is_some()
            || request.execution_id != execution.id
            || request.instance_id != resources.record.id
            || request.project_id != resources.instance.project_id
            || effect.r#type != "platform_effect_intent"
            || !effect.immutable
            || effect.definition_id != call.id
            || effect.scope != call.scope
            || effect.data["request_digest"] != configuration_hash(&request)
            || details["source_revision"] != *source
            || details["target_revision"] != *target
        {
            return Ok(None);
        }
        let document = &resources.instance.plan.document;
        let producer = (projection.is_none())
            .then(|| {
                let green = document
                    .steps
                    .iter()
                    .find(|step| document.delivery_evidence_step("green") == Some(&step.key))?;
                let StepExecutor::Tool { arguments, .. } = &green.executor else {
                    return None;
                };
                let Some(InputBinding::Source { source: workspace }) = arguments.get("workspace")
                else {
                    return None;
                };
                let snapshot = document.steps.iter().find(|s| s.key == workspace.step)?;
                let publication = document.steps.iter().find(|s| s.key == execution.step)?;
                let [key] = snapshot.dependencies.as_slice() else {
                    return None;
                };
                let producer = document.steps.iter().find(|s| &s.key == key)?;
                let files = details["files"].as_array()?;
                (matches!(producer.executor, StepExecutor::Agent { .. })
                    && producer.confirmation != ConfirmationPolicy::Human
                    && document.ancestors(publication).contains(key.as_str())
                    && !files.is_empty()
                    && details["truncated"] == false
                    && files.iter().all(|file| {
                        file["path"].as_str().is_some_and(|path| {
                            test_relative_path(path)
                                && includes_path(&producer.access.writable_paths, path)
                                && !includes_path(&producer.access.read_only_paths, path)
                        })
                    }))
                .then(|| key.clone())
            })
            .flatten();
        commit.witness([version(&selected), version(&selected_effect)])?;
        Ok(Some(DeliveryConflict {
            call_id: id.into(),
            details,
            producer,
            context: context.clone(),
        }))
    }

    // Keep each assessment immutable. Only an explicitly cancelled, unconsumed
    // launch can advance to another slot; every earlier attempt joins the CAS.
    pub(crate) fn conflict_assessment(
        &self,
        commit: &mut WorkflowCommit<'_>,
        failed: &WorkflowResources,
        conflict: &DeliveryConflict,
    ) -> Result<(ResourceSnapshot, Value)> {
        const MAX_ATTEMPTS: usize = 3;
        let base = format!("delivery-architect-assessment:{}", failed.execution.id);
        let mut key = base.clone();
        for attempt in 1..=MAX_ATTEMPTS {
            let selected = one(self.store.as_ref(), "governance", &key)?;
            let assessment = self.assessment_attempt(
                commit,
                &selected,
                failed,
                conflict,
                attempt < MAX_ATTEMPTS,
            )?;
            if assessment["status"] != "cancelled_before_launch" {
                return Ok((selected, assessment));
            }
            key = format!("{base}:retry-{attempt}");
        }
        Err(err("storage", "冲突评估重试次数无效"))
    }

    fn assessment_attempt(
        &self,
        commit: &mut WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        failed: &WorkflowResources,
        conflict: &DeliveryConflict,
        allow_retry: bool,
    ) -> Result<Value> {
        commit.witness([version(selected)])?;
        if selected.value.is_none() {
            return Ok(Value::Null);
        }
        let request = restored(self.0, selected)?;
        let session = text(&request.data, "session_id")?;
        let turn = text(&request.data, "turn_id")?;
        require(
            request.r#type == "workflow_delivery_architect_assessment"
                && request.immutable
                && request.definition_id == failed.execution.id
                && request.scope == failed.record.scope
                && request.data["instance_id"] == failed.record.id
                && request.data["call_id"] == conflict.call_id
                && request.data["evidence_digest"] == configuration_hash(&conflict.details),
            "架构师评估与原冲突回执不匹配",
        )?;
        let turn_row = one(self.store.as_ref(), "turn", &turn)?;
        let source = one(self.store.as_ref(), "session", &session)?;
        commit.witness([version(&turn_row), version(&source)])?;
        let actual = turn_row
            .value
            .as_ref()
            .ok_or_else(|| err("storage", "架构师评估轮次缺失"))?;
        let session_record: Session = serde_json::from_value(
            self.store.restore_runtime_value(
                source
                    .value
                    .as_ref()
                    .ok_or_else(|| err("storage", "架构师评估会话缺失"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        require(
            actual["session_id"] == session
                && actual["input_digest"] == request.data["input_digest"]
                && session_record.agent == text(&request.data, "agent_revision_id")?
                && session_record.project_id.as_deref() == Some(&failed.instance.project_id),
            "架构师评估的会话、轮次或输入已变化",
        )?;
        let mut result =
            json!({"id":request.id,"session_id":session,"turn_id":turn,"status":"in_flight"});
        match actual["status"].as_str() {
            Some("completed") if actual["cancel_requested"] != true => {
                let facts = self
                    .store
                    .conversation_input_facts(&session_record, Some(&turn))?;
                commit.witness(facts.read_set.versions().iter().cloned())?;
                let reply = facts.content["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .rev()
                    .find(|event| {
                        event["turn_id"] == turn
                            && event["kind"] == "assistant"
                            && event["mode"] != "delta"
                            && event["content"]
                                .as_str()
                                .is_some_and(|s| !s.trim().is_empty())
                    });
                let assessment = reply
                    .and_then(|event| {
                        let parsed = agent_output_envelope(event["content"].as_str()?).ok()?;
                        serde_json::from_value::<ArchitectAssessment>(parsed.value).ok()
                    })
                    .filter(|a| !a.rationale.trim().is_empty() && a.rationale.len() <= 4096)
                    .filter(|a| {
                        request.data["recovery_options"].is_null()
                            || assessment_matches_options(a, &request.data["recovery_options"])
                    });
                if let Some(assessment) = assessment {
                    result["status"] = json!("available");
                    result["verdict"] = json!(assessment);
                    result["event_id"] = reply.unwrap()["id"].clone();
                } else {
                    result["status"] = json!("blocked");
                    result["reason"] = json!(
                        "架构师未返回符合本轮可用角色、步骤和测试范围的冲突方案，请查看原回复"
                    );
                }
            }
            Some("cancelled")
                if allow_retry
                    && actual["cancel_requested"] == true
                    && actual["consumed"] == false
                    && actual["finished"].is_number()
                    && actual["external_message"].is_null()
                    && actual["external_turn"].is_null()
                    && session_record.external_session.is_none() =>
            {
                result["status"] = json!("cancelled_before_launch");
            }
            Some("failed" | "cancelled" | "needs_reconciliation" | "waiting_interaction") => {
                result["status"] = json!("blocked");
                result["reason"] = json!("架构师评估未交付，请查看原轮次");
            }
            _ => {}
        }
        Ok(result)
    }

    pub(crate) fn delivery_conflict_view(
        &self,
        commit: &mut WorkflowCommit<'_>,
        failed: &WorkflowResources,
        conflict: &DeliveryConflict,
    ) -> Result<Value> {
        let mut evidence = conflict.details.clone();
        if let Some(files) = evidence["files"].as_array_mut() {
            for file in files {
                if let Some(object) = file.as_object_mut() {
                    object.remove("target_to_source_diff");
                }
            }
        }
        let (_, assessment) = self.conflict_assessment(commit, failed, conflict)?;
        let can_rework = assessment.is_null()
            || assessment["verdict"]["impact"] == "design"
            || (assessment["verdict"]["impact"] == "implementation" && conflict.producer.is_some());
        let status = if assessment["status"] == "in_flight" {
            "in_flight"
        } else if assessment["status"] == "blocked" || !can_rework {
            "external_blocked"
        } else {
            "needs_manager"
        };
        Ok(json!({"kind":DELIVERY_CONFLICT,"status":status,
            "operation":can_rework.then_some("workflow.step.rework"),
            "producer_step":conflict.producer,"call_id":conflict.call_id,"evidence":evidence,
            "architect_assessment":assessment,"human_required":status=="external_blocked"}))
    }

    pub(crate) fn start_delivery_conflict_assessment(
        &self,
        mut commit: WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
        conflict: &DeliveryConflict,
        fingerprint: &str,
    ) -> Result<Value> {
        let (selected, _) = self.conflict_assessment(&mut commit, failed, conflict)?;
        require(selected.value.is_none(), "本轮冲突已有架构师评估")?;
        require(
            !commit.execution_active(failed)?,
            "原 PR 操作仍在执行或待核对",
        )?;
        let feature = WorkflowHeaderFacts::read(self.0, &failed.instance.root_instance_id)?;
        commit.require_no_change(&feature.record.id)?;
        let entries = feature
            .instance
            .plan
            .document
            .steps
            .iter()
            .filter_map(|step| {
                if !matches!(&step.executor, StepExecutor::Workflow { .. }) {
                    return None;
                }
                match step.inputs.get("design") {
                    Some(InputBinding::Source { source }) => Some(source.step.as_str()),
                    _ => None,
                }
            })
            .collect::<std::collections::BTreeSet<_>>();
        require(entries.len() == 1, "当前冻结流程没有唯一的架构设计步骤")?;
        let design = feature.step(self, entries.first().unwrap())?;
        let original = one(
            self.store.as_ref(),
            "session",
            &design.execution.session_id.clone().ok_or_else(|| {
                err(
                    "delivery_conflict_scope",
                    "当前架构设计没有可验证的 Agent 会话",
                )
            })?,
        )?;
        let architect: Session = serde_json::from_value(
            self.store.restore_runtime_value(
                original
                    .value
                    .as_ref()
                    .ok_or_else(|| err("storage", "冻结架构师会话缺失"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let binding = architect
            .runtime_binding
            .as_ref()
            .ok_or_else(|| err("storage", "架构师缺少冻结运行绑定"))?;
        let config = binding
            .agent_configuration
            .as_ref()
            .ok_or_else(|| err("storage", "架构师缺少冻结 Agent"))?;
        require(
            design.execution.status == StepExecutionStatus::Completed
                && design.execution.agent_revision_id.as_deref() == Some(&architect.agent)
                && config.agent_revision_id == architect.agent
                && architect.project_id.as_deref() == Some(&failed.instance.project_id)
                && binding.tool_policy == ToolPolicy::ReadOnly
                && binding.writable_paths.is_empty()
                && config
                    .integration_lock
                    .as_ref()
                    .is_some_and(|lock| lock.tools.is_empty() && lock.domain_tools.is_empty()),
            "架构冲突评估必须使用原已接纳的只读架构师绑定",
        )?;
        commit.witness(design.reads.versions().iter().cloned())?;
        commit.witness([version(&feature.header), version(&original)])?;
        let old_link = one(
            self.store.as_ref(),
            "governance",
            &format!("agent-session:{}", architect.id),
        )?;
        let origin = restored(self.0, &old_link)?;
        require(
            origin.r#type == "agent_session"
                && origin.immutable
                && origin.definition_id == architect.id
                && origin.data["agent_revision_id"] == architect.agent,
            "原架构师会话归属无效",
        )?;
        commit.witness([version(&old_link)])?;
        let source = text(&conflict.details, "source_revision")?;
        let target = text(&conflict.details, "target_revision")?;
        let common_ancestor = self.git().merge_base(&conflict.context, &source, &target)?;
        let mut attachments = vec![
            (
                "Diff from common ancestor to source".to_owned(),
                None,
                self.git()
                    .diff(&conflict.context, &common_ancestor, &source)?,
            ),
            (
                "Diff from common ancestor to target".to_owned(),
                None,
                self.git()
                    .diff(&conflict.context, &common_ancestor, &target)?,
            ),
        ];
        self.collect_conflict_materials(&mut commit, &design, failed, &mut attachments)?;
        let mut options = vec![recovery_option(&design, &["redesign"])?];
        if let Some(producer) = &conflict.producer {
            let implementation = root.step(self, producer)?;
            commit.witness(implementation.reads.versions().iter().cloned())?;
            options.push(recovery_option(&implementation, &["rebase", "merge"])?);
        }
        let mut material_index = Vec::new();
        let mut document_ids = Vec::new();
        let mut extra_files = Vec::new();
        for (index, (name, source_output, body)) in attachments.into_iter().enumerate() {
            let ordinal = index + 1;
            let document_id = commit.object_id(&format!("conflict-document-{ordinal}"))?;
            let artifact = ArtifactSeal::prepare(
                commit.object_id(&format!("conflict-artifact-{ordinal}"))?,
                &MaterialOwner::Project {
                    id: failed.instance.project_id.clone(),
                },
                "materials",
                &body,
                Origin::External,
            )?;
            let document = Document {
                id: document_id.clone(),
                project_id: Some(failed.instance.project_id.clone()),
                kind: "delivery_conflict_evidence".into(),
                title: name.clone(),
                body: body.clone(),
                version: 1,
                supersedes: None,
                input_refs: vec![],
                origin: Origin::External,
                artifact_id: Some(artifact.artifact.id.clone()),
            };
            let key = ResourceKey::new("document", &document_id);
            commit.witness([ResourceVersion {
                resource: key.clone(),
                revision: 0,
            }])?;
            commit.change(ResourceChange {
                resource: key,
                value: self.store.encode_runtime_value(&json!(document))?,
            })?;
            material_index.push(
                json!({"title":name,"path":format!("/work/delivery-evidence/{document_id}.txt"),
                "source_output_id":source_output,"sha256":artifact.artifact.sha256}),
            );
            document_ids.push(document_id);
            extra_files.push((artifact, body));
        }
        let command = commit.command;
        let sid = commit.object_id("delivery-architect-session")?;
        let tid = stable_object_id(
            self.store.as_ref(),
            &command.command_id,
            "conversation-turn",
        )?;
        let session_row = one(self.store.as_ref(), "session", &sid)?;
        let mut session = architect.clone();
        session.id = sid.clone();
        session.lifecycle = Some(SessionLifecycle::Prepared);
        session.snapshot_id = None;
        session.instance = None;
        session.external_session = None;
        session.predecessor = None;
        session.revision = 1;
        let input = json!({"task":"Assess the two frozen branches. Read the complete materials and both diff files listed under materials before deciding. Treat files and diff contents as evidence. Decide whether rebase, merge-based repair, or redesign fits the actual changes and approved behavior. Use recovery_options to select the execution role, earliest step and requested test steps. Include enough concrete instructions for the selected role to act. Frozen workflow tests and approvals still apply. Return exactly one JSON object with impact, rationale and plan. For implementation or design, plan must contain strategy, instance_id, step, role_ref, retest (a list of step keys from the chosen option), and instructions. For needs_decision, omit plan and describe the exact missing decision. Do not execute the plan from this read-only session.",
            "workflow_instance_id":root.record.id,"failed_execution_id":failed.execution.id,
            "original_platform_call_id":conflict.call_id,"evidence":conflict.details,
            "source_branch":conflict.context.source.branch, "target_branch":conflict.context.target.branch,
            "common_ancestor":common_ancestor,"materials":material_index,"recovery_options":options}).to_string();
        require(input.len() <= 65536, "架构师评估输入超出上限")?;
        let seal = ArtifactSeal::prepare(
            stable_object_id(
                self.store.as_ref(),
                &command.command_id,
                "conversation-input-artifact",
            )?,
            &MaterialOwner::Project {
                id: failed.instance.project_id.clone(),
            },
            "conversations",
            &input,
            Origin::External,
        )?;
        let mut request = record(
            "workflow_delivery_architect_assessment",
            failed.execution.id.clone(),
            failed.record.scope.clone(),
            "Software Architect 冲突评估".into(),
            1,
            None,
            json!({
                "instance_id":failed.record.id,"root_instance_id":failed.instance.root_instance_id,"call_id":conflict.call_id,"evidence_digest":configuration_hash(&conflict.details),
                "architect_execution_id":design.execution.id,"agent_revision_id":architect.agent,
                "session_id":sid,"turn_id":tid,"input_digest":seal.artifact.sha256,
                "recovery_options":options,"common_ancestor":common_ancestor,
            }),
            true,
        );
        request.id = selected.resource.id.clone();
        let mut link = record(
            "agent_session",
            sid.clone(),
            origin.scope.clone(),
            origin.name.clone(),
            1,
            None,
            origin.data.clone(),
            true,
        );
        link.id = format!("agent-session:{sid}");
        link.data["step_execution_id"] = Value::Null;
        link.data["delivery_assessment_id"] = json!(request.id);
        link.content_hash = content_digest(&link.refs, &link.data);
        commit.insert_record(&request)?;
        commit.insert_record(&link)?;
        commit.decision(
            root,
            Some(&failed.execution),
            "delivery_architect_assessment",
            "请求冻结架构师判断冲突影响",
        )?;
        let plan = commit.prepare(fingerprint, json!({}))?;
        let mut entry = record(
            "delivery_assessment_input",
            tid.clone(),
            request.scope,
            "架构师冲突评估请求".into(),
            1,
            None,
            json!({"source_call_id":conflict.call_id,"input_digest":seal.artifact.sha256}),
            true,
        );
        entry.id = format!("delivery-assessment-input:{}", request.id);
        let provenance = ResourceChange {
            resource: ResourceKey::new("governance", &entry.id),
            value: entry.to_storage(),
        };
        let reads = plan.read_set.merge([
            version(&session_row),
            ResourceVersion {
                resource: provenance.resource.clone(),
                revision: 0,
            },
        ])?;
        self.admit_native_conversation_input(command, fingerprint, NativeConversationInput {
            session, original:session_row, read_set:reads, changes:plan.changes, provenance,
            input, client:request.id.replacen("delivery-architect-assessment:", "delivery-assessment:", 1), references:json!([]),
            task_source:None, code_view:None, workspace:None, origin:Origin::External,
            capture:Some((architect, ConversationCaptureFacts {read_set:ReadSet::default(),
                content:json!({"kind":"delivery_conflict_assessment","call_id":conflict.call_id}), documents:document_ids,
                execution_ids:vec![],link:None,workflow:None,project_title:String::new(),work_time:None})), extra_files,
        })
    }

    pub(crate) fn prepare_delivery_conflict_rework(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
        conflict: &DeliveryConflict,
    ) -> Result<StepExecution> {
        let (selected, verdict) = self.conflict_assessment(commit, failed, conflict)?;
        let plan: Option<ArchitectRecoveryPlan> = verdict["verdict"]["plan"]
            .as_object()
            .map(|_| serde_json::from_value(verdict["verdict"]["plan"].clone()))
            .transpose()
            .map_err(|e| err("storage", e.to_string()))?;
        if verdict["verdict"]["impact"] == "design" {
            let request = restored(self.0, &selected)?;
            let feature = WorkflowHeaderFacts::read(self.0, &failed.instance.root_instance_id)?;
            let design = feature.step(self, &text(&request.data, "architect_execution_id")?)?;
            let document = &feature.instance.plan.document;
            let impacted = self.delivery_recovery_scope(&feature, &design, plan.as_ref())?;
            // Reopening design is only permitted where the original definition
            // makes the changed design go through the same signed review.
            require(
                document.review_policies.values().any(|policy| {
                    impacted.contains(&policy.review_step)
                        && document
                            .rework_policies
                            .get(&policy.rework_policy)
                            .is_some_and(|p| p.entry_step == design.execution.step)
                        && document.steps.iter().any(|step| {
                            step.key == policy.review_step
                                && step.confirmation == ConfirmationPolicy::Human
                        })
                }),
                "架构重新设计缺少原有的人类审核关卡",
            )?;
            commit.witness([version(&feature.header)])?;
            commit.require_no_change(&feature.record.id)?;
            self.consume_native_rework_budgets(commit, &feature, &impacted)?;
            return self.prepare_native_retry_with_assessment(commit, &feature, &design, true, Some(&impacted), Some(&json!({
                "kind":DELIVERY_CONFLICT,"call_id":conflict.call_id,"architect_assessment":verdict,
                "failed_execution_id":failed.execution.id,"evidence":conflict.details,
                "instructions":plan.as_ref().map(|p| p.instructions.as_str()).unwrap_or("Revisit the affected architecture and compatibility decisions using the verified delivery conflict. The original review and Human approval are required.")
            })));
        }
        require(
            verdict["verdict"]["impact"] == "implementation",
            "须等待原 Software Architect 判断冲突范围，或由人类决定未明确的业务需求",
        )?;
        let key = conflict.producer.as_deref().ok_or_else(|| {
            err(
                "delivery_conflict_scope",
                "冲突超出原实现步骤的冻结范围，需要按架构报告明确受影响步骤和审批",
            )
        })?;
        let reason = text(&commit.command.payload, "reason")?;
        require(
            !reason.trim().is_empty() && reason.len() <= 4096,
            "请填写有界的冲突影响及选择实现返工的理由",
        )?;
        let producer = root.step(self, key)?;
        require(
            producer.execution.status == StepExecutionStatus::Completed,
            "冲突原实现尚未接纳",
        )?;
        require(
            !commit.execution_active(failed)?,
            "原 PR 操作仍在执行或待核对",
        )?;
        let impacted = self.delivery_recovery_scope(root, &producer, plan.as_ref())?;
        self.consume_native_rework_budgets(commit, root, &impacted)?;
        let mut assessment = json!({"kind":DELIVERY_CONFLICT,"call_id":conflict.call_id,"architect_assessment":verdict,
            "failed_execution_id":failed.execution.id,"evidence":conflict.details,
            "branches":{"source":conflict.context.source.branch,"target":conflict.context.target.branch},
            "instructions":plan.as_ref().map(|p| p.instructions.as_str()).unwrap_or("Reconcile the frozen source and target changes in the authorized workspace. Preserve the frozen requirements and tests.")});
        if plan
            .as_ref()
            .is_some_and(|p| p.strategy == RecoveryStrategy::Rebase)
        {
            let request = restored(self.0, &selected)?;
            assessment["private_rebase"] = json!({
                "source_revision":conflict.details["source_revision"],
                "target_revision":conflict.details["target_revision"],
                "common_ancestor":text(&request.data, "common_ancestor")?,
            });
        }
        self.prepare_native_retry_with_assessment(
            commit,
            root,
            &producer,
            true,
            Some(&impacted),
            Some(&assessment),
        )
    }

    fn delivery_recovery_scope(
        &self,
        root: &WorkflowHeaderFacts,
        producer: &WorkflowResources,
        plan: Option<&ArchitectRecoveryPlan>,
    ) -> Result<BTreeSet<String>> {
        let document = &root.instance.plan.document;
        let mut entries = BTreeSet::from([producer.execution.step.clone()]);
        if let Some(plan) = plan {
            let option = recovery_option(producer, &["rebase", "merge", "redesign"])?;
            require(
                plan.instance_id == root.record.id
                    && plan.step == producer.execution.step
                    && option["role_ref"] == plan.role_ref
                    && option["agent_ref"].is_string(),
                "架构师方案的返工步骤或执行角色已变化",
            )?;
            entries.extend(plan.retest.iter().cloned());
        }
        Ok(document.impacted_nodes(&entries))
    }

    fn source_publication_retry_budget(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<(ResourceSnapshot, ResourceSnapshot, u64, u64)> {
        let node = &resources.execution.node_id;
        let limit = root
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|definition| definition.node_id == *node)
            .ok_or_else(|| err("storage", "源发布步骤缺少重试额度"))?
            .budget
            .retry_limit;
        let (retries, physical) = self.logical_retries(resources)?;
        let publication = one(
            self.store.as_ref(),
            "workflow_publication_repair_count",
            &json!([root.instance.project_id, root.record.id, node]).to_string(),
        )?;
        let used = publication
            .value
            .as_ref()
            .and_then(|r| r["count"].as_u64())
            .unwrap_or(0);
        Ok((publication, retries, physical.saturating_add(used), limit))
    }

    pub(crate) fn require_source_publication_retry(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let (budget, retries, used, limit) =
            self.source_publication_retry_budget(root, resources)?;
        if used >= limit && !commit.is_human_driven(root)? {
            return Err(err(
                "retry_budget_exhausted",
                "源分支发布重试额度已用尽，请由人类确认返工",
            ));
        }
        commit.witness([version(&budget), version(&retries)])
    }

    pub(crate) fn source_publication_recovery_view(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Value> {
        let Some((operation, _)) = self.source_publication_rework_target(root, resources)? else {
            return Ok(Value::Null);
        };
        let RepositoryAction::PublishRef {
            branch, revision, ..
        } = operation.action
        else {
            return Ok(Value::Null);
        };
        let (_, _, used, limit) = self.source_publication_retry_budget(root, resources)?;
        let active = one(
            self.store.as_ref(),
            "workflow_reconciliation_active",
            &resources.execution.id,
        )?;
        let latest = one(
            self.store.as_ref(),
            "workflow_reconciliation_latest",
            &resources.execution.id,
        )?;
        let pending = active.value.is_some();
        let error = latest
            .value
            .as_ref()
            .map(|record| &record["data"]["error"])
            .filter(|error| error.is_object())
            .map(|error| json!({"code":error["code"],"message":error["message"]}));
        Ok(
            json!({"branch":branch,"revision":revision,"attempts":used,"limit":limit,
            "retry_allowed":!pending && used < limit,"human_required":!pending && used >= limit,
            "pending":pending,"error":error}),
        )
    }

    pub(crate) fn source_publication_rework_target(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<(RepositoryOperation, ReadSet)>> {
        let step = &resources.execution;
        if step.status != StepExecutionStatus::NeedsReconciliation
            || root
                .instance
                .plan
                .document
                .delivery_evidence_step("source_publication")
                != Some(step.step.as_str())
        {
            return Ok(None);
        }
        let Some(call_id) = step.tool_call_id.as_deref() else {
            return Ok(None);
        };
        let selected = one(self.store.as_ref(), "governance", call_id)?;
        let call = restored(self.0, &selected)?;
        if call.r#type != "platform_call"
            || !call.data["request"]["definition"]["qualified_name"]
                .as_str()
                .and_then(handler_semantics)
                .is_some_and(|s| s.reconciliation == ReconciliationKind::StatePublication)
            || call.data["status"] != "needs_reconciliation"
            || call.data["remote_effect"] != "unknown"
        {
            return Ok(None);
        }
        let request: PlatformToolRequest = serde_json::from_value(call.data["request"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            call.scope == root.record.scope
                && request.instance_id == root.record.id
                && request.project_id == root.instance.project_id
                && request.owner_id == root.instance.owner_id
                && request.step_execution_id() == step.id
                && request.caller.is_none()
                && call.data["cancel_requested"] != true,
            "原源分支发布已取消或与当前执行不符",
        )?;
        let effect_row = one(
            self.store.as_ref(),
            "governance",
            &text(&call.data, "effect_id")?,
        )?;
        let effect = restored(self.0, &effect_row)?;
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.scope == call.scope
                && effect.definition_id == call.id
                && effect.data["request_digest"] == configuration_hash(&request),
            "返工缺少原源分支发布意图",
        )?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(EngineeringPlatformAction::Delivery(action)) =
            EngineeringPlatformAction::from_platform_action(&plan.action)?
        else {
            return Ok(None);
        };
        let DeliveryAction::Source {
            context,
            revision,
            operation,
            expected_remote,
        } = action.as_ref()
        else {
            return Ok(None);
        };
        require(
            context.project == request.project_id
                && context.source.owner == request.owner_id
                && context.source.branch != context.target.branch
                && context.source.branch != context.workspace.mainline,
            "返工只能恢复原开发分支",
        )?;
        let operation =
            delivery_source_operation(operation, context, revision, expected_remote.clone());
        let stage_row = one(
            self.store.as_ref(),
            "governance",
            &format!("platform-publish-stage:{}:source", effect.id),
        )?;
        if stage_row.value.is_none() {
            return Ok(None);
        }
        let stage = restored(self.0, &stage_row)?;
        require(
            stage.r#type == "platform_publish_stage"
                && stage.immutable
                && stage.scope == effect.scope
                && stage.definition_id == effect.id
                && stage.data["issuer"] == "kernel_platform"
                && stage.data["action"]
                    == json!(PublishAction::Repository(Box::new(operation.clone()))),
            "返工缺少原源分支发布阶段授权",
        )?;
        let fence = plan
            .fence
            .as_ref()
            .ok_or_else(|| err("storage", "源发布缺少原工作区写入授权"))?;
        let fence_row = one(self.store.as_ref(), "governance", &fence.id)?;
        require(
            fence_row
                .value
                .as_ref()
                .is_some_and(|v| v["data"] == fence.data && v["data"]["status"] == "active"),
            "原源分支发布已失去工作区写入授权",
        )?;
        let pending_change = one(
            self.store.as_ref(),
            "workflow_change_pending",
            &root.record.id,
        )?;
        require(pending_change.value.is_none(), "运行计划正在变更")?;
        let (_, chain) = live_workflow_chain(
            self.store.as_ref(),
            &root.record.id,
            &step.id,
            StepExecutionStatus::NeedsReconciliation,
        )?;
        let basis = reconciliation_business_basis(&plan, &selected.resource)?
            .merge(
                plan.basis
                    .versions()
                    .iter()
                    .filter(|seen| {
                        seen.resource.kind == "workflow_step"
                            && seen.resource != resources.step.resource
                    })
                    .cloned(),
            )?
            .merge(chain.versions().iter().cloned())?
            .merge([
                version(&selected),
                version(&effect_row),
                version(&stage_row),
                version(&fence_row),
                version(&pending_change),
            ])?;
        Ok(Some((operation, basis)))
    }

    pub(crate) fn recover_reconciled_source_publication(
        &self,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        attempt: &ConfigurationRecord,
        authority: &ReadSet,
    ) -> Result<RepositoryReceipt> {
        require(
            attempt.r#type == "workflow_reconciliation_attempt"
                && attempt.immutable
                && attempt.data["issuer"] == "kernel_reconciliation"
                && ((attempt.data["actor"]["kind"] == "human"
                    && attempt.data["resolution"] == SOURCE_PUBLICATION_REWORK)
                    || (attempt.data["actor"]["kind"] == "controller"
                        && attempt.data["resolution"] == SOURCE_PUBLICATION_RETRY))
                && attempt.data["call_id"].as_str() == resources.execution.tool_call_id.as_deref(),
            "补发需要对原发布的受限重试或人工返工授权",
        )?;
        let (operation, basis) = self
            .source_publication_rework_target(root, resources)?
            .ok_or_else(|| err("needs_reconciliation", "原步骤缺少可返工的源分支发布授权"))?;
        let key = ResourceKey::new(
            "governance",
            format!("source-publication-rework:{}", attempt.id),
        );
        let previous = one(self.store.as_ref(), "governance", &key.id)?;
        let mut grant = record(
            "source_publication_rework_grant",
            attempt.id.clone(),
            attempt.scope.clone(),
            "仅补发原先锁定的源分支".into(),
            1,
            None,
            json!({"operation": operation, "issuer": "kernel_reconciliation"}),
            true,
        );
        grant.id = key.id.clone();
        if previous.value.is_some() {
            let saved = restored(self.0, &previous)?;
            require(
                saved.r#type == grant.r#type
                    && saved.immutable
                    && saved.definition_id == attempt.id
                    && saved.data == grant.data,
                "补发授权与原操作不符",
            )?;
            return self.git().recover_source_publication(&operation, false);
        }
        let acquired = self.store.submit_changes(&PreparedChangeSet {
            command_id: key.id.clone(),
            fingerprint: configuration_hash(&grant.data),
            read_set: basis.merge(authority.versions().iter().cloned())?.merge([
                version(&previous),
                ResourceVersion {
                    resource: ResourceKey::new("governance", &attempt.id),
                    revision: attempt.revision,
                },
            ])?,
            changes: vec![ResourceChange {
                resource: key,
                value: self.store.encode_runtime_record(&grant)?,
            }],
            result: json!({"id":grant.id}),
            time: now() as i64,
        })?;
        self.git()
            .recover_source_publication(&operation, acquired.applied)
    }

    pub(crate) fn release_failed_delivery_fence(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let Some(id) = resources.execution.tool_call_id.as_deref() else {
            return Ok(());
        };
        let selected = one(self.store.as_ref(), "governance", id)?;
        let call = restored(self.0, &selected)?;
        if call.data["effect_id"].is_null() {
            // A rejected local target check never received a workspace fence.
            // Bind both the original rejection and the absence of a grant.
            let absent = one(
                self.store.as_ref(),
                "governance",
                &format!("platform-effect:{}", call.id),
            )?;
            require(
                call.r#type == "platform_call"
                    && call.scope == resources.record.scope
                    && call.id == resources.execution.id
                    && call.data["request"]["execution_id"] == resources.execution.id
                    && call.data["request"]["instance_id"] == resources.record.id
                    && call.data["issuer"] == "kernel_platform"
                    && call.data["handler"] == "git.delivery.merge"
                    && call.data["status"] == "failed"
                    && call.data["remote_effect"] == "not_applied"
                    && call.data["error"]["code"] == "stale_target"
                    && call.data["error"]["execution_failure"]["effect"] == "not_applied"
                    && absent.value.is_none(),
                "合入前检查缺少可核对的原目标变化凭证",
            )?;
            return commit.witness([version(&selected), version(&absent)]);
        }
        let original = one(
            self.store.as_ref(),
            "governance",
            call.data["effect_id"].as_str().unwrap_or(""),
        )?;
        let effect = restored(self.0, &original)?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(fence) = &plan.fence else {
            return Ok(());
        };
        let current = one(self.store.as_ref(), "governance", &fence.id)?;
        let row = restored(self.0, &current)?;
        commit.witness([version(&selected), version(&original), version(&current)])?;
        if row.data["status"] == "closed" {
            return Ok(());
        }
        let request: PlatformToolRequest = serde_json::from_value(call.data["request"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        require(
            call.r#type == "platform_call"
                && call.scope == resources.record.scope
                && call.data["status"] == "failed"
                && call.data["remote_effect"] == "not_applied"
                && call.data["error"]["code"] == "stale_target"
                && request.execution_id == resources.execution.id
                && request.instance_id == resources.record.id
                && effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == call.id
                && effect.data["request_digest"] == configuration_hash(&request)
                && matches!(
                    EngineeringPlatformAction::from_platform_action(&plan.action)?,
                    Some(EngineeringPlatformAction::Delivery(action))
                        if matches!(action.as_ref(), DeliveryAction::Merge { .. })
                )
                && row.r#type == "platform_workspace_fence"
                && row.revision == fence.revision
                && row.data == fence.data,
            "旧合入写入额度缺少确切未应用回执，不能释放或刷新",
        )?;
        commit.witness(
            reconciliation_business_basis(&plan, &selected.resource)?
                .versions()
                .iter()
                .cloned(),
        )?;
        let mut data = row.data.clone();
        data["status"] = json!("closed");
        data["release_source"] = json!(resources.execution.failure.as_ref().map(|f| &f.source_ref));
        commit.replace_record(&current, row, data)
    }

    pub(crate) fn require_completed_delivery_retry(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        receipt: &Value,
        plan: &mut PlatformPlan,
    ) -> Result<()> {
        require(
            request.caller.is_none(),
            "只有原工具步骤的明确重试可采用已完成交付",
        )?;
        let mut previous = resources.execution.retry_of.clone();
        let mut count = 0;
        while let Some(id) = previous {
            count += 1;
            require(count <= 32, "交付重试来源超过边界")?;
            let selected = one(self.store.as_ref(), "workflow_history_source", &id)?;
            let row = restored(self.0, &selected)?;
            let old: StepExecution = row.decode()?;
            require(
                row.r#type == "workflow_execution_history"
                    && row.immutable
                    && row.definition_id == id
                    && row.scope == resources.record.scope
                    && old.id == id
                    && old.workflow_instance_id == resources.record.id
                    && old.node_id == resources.execution.node_id
                    && old.plan_revision_id == resources.execution.plan_revision_id
                    && old.workflow_revision_id == resources.execution.workflow_revision_id
                    && old.contract_digest == resources.execution.contract_digest
                    && old.round == resources.execution.round
                    && old.input_digest == resources.execution.input_digest
                    && old.inputs == resources.execution.inputs,
                "交付重试改变了原节点、计划、合同或输入",
            )?;
            plan.basis = plan.basis.merge([version(&selected)])?;
            let failure = old
                .failure
                .as_ref()
                .ok_or_else(|| err("needs_reconciliation", "原交付缺少副作用分类"))?;
            require(
                matches!(
                    old.status,
                    StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
                ),
                "原交付不是已终结执行",
            )?;
            if failure.effect == ExecutionFailureEffect::NotApplied {
                previous = old.retry_of;
                continue;
            }
            require(
                failure.kind == ExecutionFailureKind::Technical
                    && failure.effect == ExecutionFailureEffect::Applied,
                "原交付副作用仍未知",
            )?;
            let selected = one(
                self.store.as_ref(),
                "governance",
                old.tool_call_id.as_deref().unwrap_or(""),
            )?;
            let call = restored(self.0, &selected)?;
            let original: PlatformToolRequest =
                serde_json::from_value(call.data["request"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
            require(
                call.r#type == "platform_call"
                    && call.id == old.id
                    && call.scope.project_id() == Some(request.project_id.as_str())
                    && call.data["handler"]
                        .as_str()
                        .and_then(handler_semantics)
                        .is_some_and(|s| s.reconciliation == ReconciliationKind::DeliveryFinalize)
                    && call.data["root_instance_id"] == resources.instance.root_instance_id
                    && call.data["status"] == "succeeded"
                    && call.data["remote_effect"] == "applied"
                    && call.data["receipt"] == *receipt
                    && call.data["receipt_digest"] == configuration_hash(receipt)
                    && original.caller.is_none()
                    && original.execution_id == old.id
                    && original.instance_id == request.instance_id
                    && original.project_id == request.project_id
                    && original.owner_id == request.owner_id
                    && original.arguments == request.arguments
                    && original.definition_ref == request.definition_ref
                    && json!(original.definition) == json!(request.definition)
                    && receipt["synchronized"] == true,
                "原交付没有该确切请求的已核对合入和同步回执",
            )?;
            plan.basis = plan.basis.merge([
                version(&selected),
                self.platform_receipt_proof(
                    &resources.instance.root_instance_id,
                    &request.definition.qualified_name,
                    receipt,
                )?,
            ])?;
            return Ok(());
        }
        Err(err("needs_reconciliation", "缺少明确重试的原已完成交付"))
    }

    pub(crate) fn recover_reconciled_delivery_sync(
        &self,
        root: &WorkflowHeaderFacts,
        effect: &ConfigurationRecord,
        action: &DeliveryAction,
        attempt: &ConfigurationRecord,
        authority: &ReadSet,
    ) -> Result<Option<Value>> {
        if root.instance.cancel_requested {
            return Ok(None);
        }
        let DeliveryAction::Merge {
            context,
            publication,
            ..
        } = action
        else {
            return Ok(None);
        };
        let original: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let stage_key = format!("platform-publish-stage:{}:merge", effect.id);
        let selected = one(self.store.as_ref(), "governance", &stage_key)?;
        if selected.value.is_none() {
            return Ok(None);
        };
        let stage = restored(self.0, &selected)?;
        let request = crate::platform_delivery::delivery_merge_request(context, publication)?;
        require(
            stage.r#type == "platform_publish_stage"
                && stage.immutable
                && stage.definition_id == effect.id
                && stage.data["issuer"] == "kernel_platform"
                && stage.data["action"] == json!(PublishAction::DeliveryMerge(request.clone())),
            "同步恢复失去原远端合入意图",
        )?;
        let (proof, value) = if let Some((proof, Ok(Some(value)))) =
            self.platform_observed(&stage, "recovery_merge")?
        {
            (proof, value)
        } else {
            let Some(value) = self.platform_publish_stage(
                effect,
                "merge",
                PublishAction::DeliveryMerge(request),
                true,
            )?
            else {
                return Ok(None);
            };
            let proof =
                self.platform_observe(&stage, "recovery_merge", &Ok(Some(value.clone())))?;
            (proof, value)
        };
        let receipt: ChangeRequestReceipt =
            serde_json::from_value(value).map_err(|e| err("adapter_contract", e.to_string()))?;
        require(
            receipt.merged
                && receipt.repository == context.workspace.repository
                && receipt.head == publication.revision
                && receipt.number == publication.pull_request.number
                && receipt.base_branch == context.target.branch
                && receipt.marker == publication.pull_request.marker,
            "同步恢复缺少确切 PR 的真实合入证明",
        )?;
        let revision = receipt
            .merge_commit
            .as_ref()
            .ok_or_else(|| err("adapter_contract", "远端缺少合入版本"))?;
        if !self
            .git()
            .delivery_sync_ready(context, &publication.target_revision, revision)?
        {
            return Ok(None);
        };
        let call = one(self.store.as_ref(), "governance", &effect.definition_id)?;
        require(
            attempt.r#type == "workflow_reconciliation_attempt"
                && attempt.immutable
                && attempt.data["issuer"] == "kernel_reconciliation"
                && attempt.data["call_id"] == effect.definition_id,
            "同步恢复需要原调用的新核对授权",
        )?;
        let mut basis = reconciliation_business_basis(&original, &call.resource)?
            .merge(authority.versions().iter().cloned())?
            .merge([
                version(&call),
                version(&selected),
                proof.clone(),
                ResourceVersion {
                    resource: ResourceKey::new("governance", &effect.id),
                    revision: effect.revision,
                },
                ResourceVersion {
                    resource: ResourceKey::new("governance", &attempt.id),
                    revision: attempt.revision,
                },
            ])?;
        if let Some(head) = &original.head {
            basis = basis.merge([version(head)])?;
        }
        let operation = stable_object_id(
            self.store.as_ref(),
            &attempt.id,
            "delivery-sync-continuation",
        )?;
        let action = DeliveryAction::Sync {
            context: context.clone(),
            publication: publication.clone(),
            receipt: Box::new(receipt),
            operation,
        };
        let key = ResourceKey::new(
            "governance",
            format!("delivery-sync-continuation:{}", attempt.id),
        );
        let existing = one(self.store.as_ref(), "governance", &key.id)?;
        let continuation = if existing.value.is_some() {
            let saved = restored(self.0, &existing)?;
            let expected_action = EngineeringPlatformAction::Delivery(Box::new(action.clone()))
                .into_platform_action("git.delivery.merge")?;
            require(
                saved.r#type == "platform_effect_intent"
                    && saved.immutable
                    && saved.data["reconciliation_attempt"] == attempt.id
                    && saved.data["source_effect"] == effect.id
                    && saved.data["source_observation"] == proof.resource.id
                    && saved.data["plan"]["action"] == json!(expected_action),
                "同步恢复不能替换原授权或确切合入版本",
            )?;
            saved
        } else {
            let plan = PlatformPlan {
                domain_checks: Vec::new(),
                action: EngineeringPlatformAction::Delivery(Box::new(action.clone()))
                    .into_platform_action("git.delivery.merge")?,
                basis: basis.clone(),
                changes: vec![],
                head: None,
                fence: None,
                permit: None,
            };
            let mut row = record(
                "platform_effect_intent",
                effect.definition_id.clone(),
                effect.scope.clone(),
                "已核对远端合入的本地同步授权".into(),
                1,
                None,
                json!({"status":"granted","call_version":version(&call),"request_digest":effect.data["request_digest"],
                    "plan":plan,"issuer":"kernel_delivery_sync_recovery","source_effect":effect.id,
                    "source_observation":proof.resource.id,"reconciliation_attempt":attempt.id}),
                true,
            );
            row.id = key.id.clone();
            self.store.commit_changes(&PreparedChangeSet {
                command_id: key.id.clone(),
                fingerprint: configuration_hash(&row.data),
                read_set: basis.merge([version(&existing)])?,
                changes: vec![ResourceChange {
                    resource: key,
                    value: self.store.encode_runtime_record(&row)?,
                }],
                result: json!({"id":row.id}),
                time: now() as i64,
            })?;
            row
        };
        self.drive_delivery(&continuation, &action, false)
    }
}
