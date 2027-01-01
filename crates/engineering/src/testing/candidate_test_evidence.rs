//! Read-only evidence for the advisory step already declared by a delivery plan.
use crate::ports::TestBaselineKind;
use crate::{
    platform_delivery::DeliveryAction, platform_plan::EngineeringPlatformAction, runtime_support::*,
};

pub(crate) const RECEIPT_PREFIX: &str = "candidate-test-receipt:";

pub(crate) fn evidence_index_id(execution_id: &str) -> String {
    format!("{RECEIPT_PREFIX}{execution_id}:index")
}

/// The step whose workspace the tool step `key` runs on.
fn workspace_source<'a>(steps: &'a [StepDefinition], key: &str) -> Option<&'a str> {
    let step = steps.iter().find(|step| step.key == key)?;
    let StepExecutor::Tool { arguments, .. } = &step.executor else {
        return None;
    };
    match arguments.get("workspace") {
        Some(InputBinding::Source { source }) => Some(&source.step),
        _ => None,
    }
}

/// The recipe of a test step that is expected to fail (`red`) or to pass.
fn test_recipe(step: &StepDefinition, red: bool) -> Option<&InputBinding> {
    let StepExecutor::Tool { arguments, .. } = &step.executor else {
        return None;
    };
    let expects_failure = matches!(arguments.get("expect_assertion_failure"),
        Some(InputBinding::Constant { value }) if *value == true);
    arguments.get("recipe").filter(|_| expects_failure == red)
}

/// Follow the checkpoints behind a test run to the step that opened the workspace.
fn workspace_origin(
    steps: &[StepDefinition],
    opens_workspace: impl Fn(&str) -> bool,
    step: &str,
) -> Option<String> {
    let mut key = step;
    for _ in steps {
        if let Some(source) = workspace_source(steps, key) {
            key = source;
            continue;
        }
        let step = steps.iter().find(|step| step.key == key)?;
        let StepExecutor::Tool { tool_ref, .. } = &step.executor else {
            return None;
        };
        return opens_workspace(tool_ref).then(|| key.to_owned());
    }
    None
}

fn verify_leaf_tests(task: &Value, red: &str, green: &str, source: &str) -> Result<()> {
    require(
        task["red"]["execution_id"] == red
            && task["green"]["execution_id"] == green
            && task["green"]["candidate"] == source
            && task["same_frozen_recipe_source"] == true
            && task["same_recipe"] == true,
        "本轮独立测试、冻结配方或源提交与候选不匹配",
    )
}

fn source_input(manifest: &ConfigurationRecord, section: &str, name: &str) -> Result<Id> {
    manifest.data[section]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["input"] == name))
        .ok_or_else(|| err("evidence_scope", "候选测试缺少原冻结输入来源"))
        .and_then(|row| text(row, "origin_ref"))
}

impl Eng<'_> {
    fn evidence_record(&self, id: &str, reads: &mut ReadSet) -> Result<ConfigurationRecord> {
        let selected = one(self.store.as_ref(), "governance", id)?;
        let row = restored(self.0, &selected)?;
        *reads = reads.merge([version(&selected)])?;
        Ok(row)
    }

    fn receipt_input_manifest(
        &self,
        execution_id: &str,
        digest: &str,
        reads: &mut ReadSet,
    ) -> Result<ConfigurationRecord> {
        let manifest = self.evidence_record(&format!("workflow-inputs:{execution_id}"), reads)?;
        require(
            manifest.r#type == "workflow_input_manifest"
                && manifest.immutable
                && manifest.data["execution_id"] == execution_id
                && manifest.data["input_digest"] == digest,
            "测试证据的冻结输入与原轮次不符",
        )?;
        Ok(manifest)
    }

    fn evidence_platform_output(
        &self,
        instance: &ConfiguredWorkflowInstance,
        instance_id: &str,
        output_id: &str,
        handler: &str,
        reads: &mut ReadSet,
    ) -> Result<(ConfigurationRecord, ConfigurationRecord)> {
        let output = self.evidence_record(output_id, reads)?;
        let provenance = &output.data["provenance"];
        let call = self.evidence_record(&text(provenance, "call_id")?, reads)?;
        self.require_evidence_call(instance, instance_id, &call, handler)?;
        let value = &output.data["value"];
        require(
            output.r#type == "workflow_output"
                && output.immutable
                && output.scope == call.scope
                && provenance["kind"] == "platform"
                && provenance["tool"] == handler
                && provenance["pointer"] == ""
                && provenance["value_digest"] == configuration_hash(value)
                && output.data["execution_id"] == call.data["request"]["execution_id"]
                && call.data["receipt"] == *value,
            "交付输出与原始平台回执不符",
        )?;
        Ok((output, call))
    }

    /// The previous candidate of this task: the newest one that passed the sealed tests Red
    /// shares its recipe with, which is the one a review can have rejected. None while no
    /// candidate of this run ever passed them.
    fn reviewed_candidate(
        &self,
        resources: &WorkflowResources,
        reads: &mut ReadSet,
    ) -> Result<Option<String>> {
        let instance = &resources.instance;
        let steps = &instance.plan.document.steps;
        let recipe = steps
            .iter()
            .find(|step| step.key == resources.execution.step)
            .and_then(|step| test_recipe(step, true));
        let Some(green) = steps.iter().find(|step| {
            recipe.is_some()
                && test_recipe(step, false) == recipe
                && matches!(&step.executor, StepExecutor::Tool { tool_ref, .. }
                    if instance.plan.definitions.get(tool_ref)
                        .is_some_and(|tool| tool.data["qualified_name"] == "tests.run"))
        }) else {
            return Ok(None);
        };
        let mut earlier = instance
            .steps
            .iter()
            .find(|execution| execution.step == green.key)
            .and_then(|execution| execution.previous_execution_id.clone());
        while let Some(id) = earlier {
            let selected = one(self.store.as_ref(), "workflow_history_source", &id)?;
            *reads = reads.merge([version(&selected)])?;
            // A rebuilt child workflow links its steps to those of the run it replaces. It
            // starts from the version that run delivered, so its own start already is the
            // previous candidate.
            if selected.value.is_none() {
                return Ok(None);
            }
            let row = restored(self.0, &selected)?;
            let execution: StepExecution = row.decode()?;
            if execution.workflow_instance_id != resources.record.id {
                return Ok(None);
            }
            require(
                row.r#type == "workflow_execution_history"
                    && execution.id == id
                    && execution.step == green.key,
                "上一轮 Green 的执行历史与本流程不符",
            )?;
            if execution.status == StepExecutionStatus::Completed
                && let Some(output) = execution.outputs.get("result")
            {
                let (output, _) = self.evidence_platform_output(
                    instance,
                    &resources.record.id,
                    output,
                    "tests.run",
                    reads,
                )?;
                if output.data["value"]["status"] == "succeeded" {
                    return text(&output.data["value"], "candidate").map(Some);
                }
            }
            earlier = execution.previous_execution_id;
        }
        Ok(None)
    }

    /// The version an independent Red has to fail on. A first Red runs on its own checkpoint,
    /// which is the task's start with the tests added. Once a review has rejected a candidate,
    /// that candidate shows whether the new tests find what the review found; the version the
    /// task started from fails them anyway. Until a candidate reached a review, a repeated Red
    /// returns to the start, because its checkpoint may already contain the implementation.
    pub(crate) fn red_baseline(
        &self,
        resources: &WorkflowResources,
        subject: &Value,
        files: &[String],
        reads: &mut ReadSet,
    ) -> Result<Option<crate::ports::TestBaseline>> {
        let owner = &resources.instance.owner_id;
        let prefix = format!("tests/.devdesk/{owner}/");
        let Some(previous) = subject["changes"]["base_revision"].as_str() else {
            return Ok(None);
        };
        if subject["owner_id"] != *owner || !files.iter().all(|file| file.starts_with(&prefix)) {
            return Ok(None);
        }
        let plan = &resources.instance.plan;
        let opens_workspace = |tool: &str| {
            plan.definitions
                .get(tool)
                .is_some_and(|tool| tool.data["qualified_name"] == "workspace.current")
        };
        let Some(origin) = workspace_origin(
            &plan.document.steps,
            opens_workspace,
            &resources.execution.step,
        ) else {
            return Ok(None);
        };
        let completed = |key: &str| {
            resources
                .instance
                .steps
                .iter()
                .find(|step| step.step == key && step.status == StepExecutionStatus::Completed)
                .and_then(|step| step.outputs.get("result"))
        };
        let Some(output) = completed(&origin) else {
            return Ok(None);
        };
        let (output, _) = self.evidence_platform_output(
            &resources.instance,
            &resources.record.id,
            output,
            "workspace.current",
            reads,
        )?;
        let start = &output.data["value"];
        require(
            start["owner_id"] == *owner && start["workspace_id"] == subject["workspace_id"],
            "任务起点与测试检查点不属于同一工作空间",
        )?;
        let revision = text(start, "revision")?;
        if revision == previous {
            return Ok(Some(crate::ports::TestBaseline {
                kind: TestBaselineKind::TaskStart,
                revision,
                sealed: true,
                passes_on: None,
                interfaces: vec![],
            }));
        }
        // The checkpoint of these very tests declares the interfaces they call.
        let checkpoint = workspace_source(&plan.document.steps, &resources.execution.step)
            .and_then(completed)
            .ok_or_else(|| err("evidence_scope", "Red 缺少已完成的测试检查点"))?;
        let (sealed, call) = self.evidence_platform_output(
            &resources.instance,
            &resources.record.id,
            checkpoint,
            "workspace.checkpoint",
            reads,
        )?;
        require(
            sealed.data["value"]["revision"] == subject["revision"],
            "Red 的测试检查点与封存输出不符",
        )?;
        let interfaces = &call.data["request"]["arguments"]["interfaces"];
        let on_start = resources
            .execution
            .rework
            .as_ref()
            .is_some_and(|rework| rework.assessment["kind"] == devdesk_core::REPEAT_ON_START);
        let (kind, revision, passes_on) = match self.reviewed_candidate(resources, reads)? {
            Some(candidate) if !on_start => (TestBaselineKind::PreviousCandidate, candidate, None),
            reviewed => (TestBaselineKind::TaskStart, revision, reviewed),
        };
        Ok(Some(crate::ports::TestBaseline {
            kind,
            revision,
            sealed: false,
            passes_on,
            interfaces: if interfaces.is_null() {
                vec![]
            } else {
                TestInterface::parse_list(interfaces)?
            },
        }))
    }

    fn require_evidence_call(
        &self,
        instance: &ConfiguredWorkflowInstance,
        instance_id: &str,
        call: &ConfigurationRecord,
        handler: &str,
    ) -> Result<()> {
        let request = &call.data["request"];
        require(
            call.r#type == "platform_call"
                && call.scope.project_id() == Some(instance.project_id.as_str())
                && call.data["issuer"] == "kernel_platform"
                && call.data["handler"] == handler
                && call.data["status"] == "succeeded"
                && call.data["root_instance_id"] == instance.root_instance_id
                && request["instance_id"] == instance_id
                && request["owner_id"] == instance.owner_id
                && request["project_id"] == instance.project_id
                && request["caller"].is_null()
                && call.data["receipt_digest"] == configuration_hash(&call.data["receipt"]),
            "平台回执与该项目、流程或原执行不符",
        )
    }

    pub(crate) fn candidate_test_evidence(
        &self,
        parent: &WorkflowHeaderFacts,
        execution: &StepExecution,
        reads: &mut ReadSet,
    ) -> Result<Option<Value>> {
        let instance = &parent.instance;
        let document = &instance.plan.document;
        if document.delivery_evidence_step("candidate_advisory") != Some(execution.step.as_str()) {
            return Ok(None);
        }
        let Some(advisory) = document
            .steps
            .iter()
            .find(|step| step.key == execution.step)
        else {
            return Ok(None);
        };
        let regression_step = document.require_delivery_evidence_step("candidate_regression")?;
        let input = advisory
            .inputs
            .iter()
            .find_map(|(name, binding)| match binding {
                InputBinding::Source { source }
                    if source.step == regression_step && source.pointer.is_empty() =>
                {
                    Some(name)
                }
                _ => None,
            })
            .ok_or_else(|| err("evidence_scope", "候选意见缺少显式候选回归输入"))?;
        let input_manifest =
            self.receipt_input_manifest(&execution.id, &execution.input_digest, reads)?;
        let (regression, regression_call) = self.evidence_platform_output(
            instance,
            &parent.record.id,
            &source_input(&input_manifest, "targets", input)?,
            "tests.project",
            reads,
        )?;
        let report = &regression.data["value"];
        require(
            execution.inputs.get(input) == Some(report),
            "候选回归不属于本轮产品意见",
        )?;
        let candidate = text(report, "candidate")?;
        let regression_inputs = self.receipt_input_manifest(
            &text(&regression.data, "execution_id")?,
            &text(&regression.data, "input_digest")?,
            reads,
        )?;
        let (publication, publication_call) = self.evidence_platform_output(
            instance,
            &parent.record.id,
            &source_input(&regression_inputs, "executor_inputs", "workspace")?,
            "git.delivery.open",
            reads,
        )?;
        let published: DeliveryPublication =
            serde_json::from_value(publication.data["value"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        require(
            published.revision == candidate && published.owner_id == instance.owner_id,
            "回归测试与候选发布版本不符",
        )?;
        let effect = self.evidence_record(&text(&publication_call.data, "effect_id")?, reads)?;
        let publication_request: PlatformToolRequest =
            serde_json::from_value(publication_call.data["request"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let plan: PlatformPlan = serde_json::from_value(effect.data["plan"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let Some(EngineeringPlatformAction::Delivery(action)) =
            EngineeringPlatformAction::from_platform_action(&plan.action)?
        else {
            return Err(err("storage", "候选缺少冻结 Git 意图"));
        };
        let context = match action.as_ref() {
            DeliveryAction::Open {
                context,
                source,
                target,
                ..
            }
            | DeliveryAction::OpenSource {
                context,
                source,
                target,
                ..
            } if source == &published.source_revision && target == &published.target_revision => {
                context
            }
            _ => return Err(err("evidence_scope", "候选的冻结源或目标版本不符")),
        };
        require(
            effect.r#type == "platform_effect_intent"
                && effect.immutable
                && effect.definition_id == publication_call.id
                && effect.data["request_digest"] == configuration_hash(&publication_request)
                && context.project == instance.project_id
                && context.source.owner == instance.owner_id,
            "候选 Git 意图跨项目或流程",
        )?;
        let mut index = json!({
            "candidate_revision":candidate,
            "source_revision":published.source_revision,
            "target_revision":published.target_revision,
            "publication_receipt_id":publication_call.id,
            "candidate_regression_receipt_id":regression_call.id,
            "validation_paths_excluded":published.projection.as_ref().map(|p| &p.validation_paths),
        });
        if document.delivery_evidence_step("children").is_none()
            && !document
                .steps
                .iter()
                .any(|s| matches!(s.executor, StepExecutor::Workflow { .. }))
        {
            // A leaf is reviewing the proposed merge. It has no merged child
            // receipts yet. Bind its own independent tests to the published SHA.
            let green = parent.step(self, document.require_delivery_evidence_step("green")?)?;
            *reads = reads.merge(green.reads.versions().iter().cloned())?;
            let mut task = self.independent_test_evidence(parent, &green, execution, reads)?;
            let red = parent.step(self, document.require_delivery_evidence_step("red")?)?;
            *reads = reads.merge(red.reads.versions().iter().cloned())?;
            verify_leaf_tests(
                &task,
                &red.execution.id,
                &green.execution.id,
                &published.source_revision,
            )?;
            task["green_matches_source"] = json!(true);
            index["current"] = task;
            return Ok(Some(index));
        }
        let members = self.delivery_members(parent, reads, Some(&plan.basis))?;
        // A candidate without a projection is the plain merge of the same two revisions.
        let projection = published.projection.clone().unwrap_or(DeliveryProjection {
            source_revision: published.source_revision.clone(),
            target_revision: published.target_revision.clone(),
            validation_paths: vec![],
            domain_package_path: None,
        });
        let mut tasks = Vec::with_capacity(members.len());
        for child in members {
            let mut task =
                json!({"owner_id":child.instance.owner_id,"instance_id":child.record.id});
            if let Some(green_key) = child.instance.plan.document.delivery_evidence_step("green") {
                let green = child.step(self, green_key)?;
                *reads = reads.merge(green.reads.versions().iter().cloned())?;
                task = self.candidate_task_test_evidence(&child, &green, execution, reads)?;
                if let Some(merged) = task["merged_revision"].as_str() {
                    let ancestry =
                        self.git()
                            .is_ancestor(context, merged, &published.source_revision);
                    let comparison = self.git().preserved_changes(
                        context,
                        &text(&task, "merge_target_revision")?,
                        merged,
                        &candidate,
                        &projection,
                    );
                    match ancestry {
                        Ok(included) => task["merged_revision_in_parent_source"] = json!(included),
                        Err(error) => task["ancestry_unavailable"] = json!(error.code),
                    }
                    match comparison {
                        Ok(kept) => {
                            task["candidate_matches_merged_changes"] =
                                json!(kept.as_ref().and_then(PreservedChanges::matches));
                            task["candidate_changes"] = json!(kept);
                        }
                        Err(error) => task["candidate_comparison_unavailable"] = json!(error.code),
                    }
                }
            } else {
                task["missing_evidence"] = json!(["independent_green"]);
            }
            tasks.push(task);
        }
        index["children"] = json!(tasks);
        Ok(Some(index))
    }

    fn independent_test_evidence(
        &self,
        child: &WorkflowHeaderFacts,
        green: &WorkflowResources,
        advisory: &StepExecution,
        reads: &mut ReadSet,
    ) -> Result<Value> {
        let instance = &child.instance;
        let document = &instance.plan.document;
        let mut task = json!({"owner_id":instance.owner_id,"instance_id":child.record.id});
        let green_step = document
            .steps
            .iter()
            .find(|step| step.key == green.execution.step)
            .ok_or_else(|| err("storage", "缺少独立测试定义"))?;
        let StepExecutor::Tool { arguments, .. } = &green_step.executor else {
            return Err(err("evidence_scope", "独立 Green 必须是平台测试"));
        };
        let Some(recipe) = arguments.get("recipe") else {
            return Err(err("evidence_scope", "独立 Green 缺少冻结测试入口"));
        };
        let green_output = green
            .execution
            .outputs
            .get("result")
            .filter(|_| green.execution.status == StepExecutionStatus::Completed)
            .ok_or_else(|| err("evidence_scope", "缺少接纳的独立 Green 回执"))?;
        let (_, green_call) = self.evidence_platform_output(
            instance,
            &child.record.id,
            green_output,
            "tests.run",
            reads,
        )?;
        let green_receipt = &green_call.data["receipt"];
        task["green"] = test_ref(advisory, &green_call, green_receipt);
        let green_manifest =
            self.receipt_input_manifest(&green.execution.id, &green.execution.input_digest, reads)?;
        let green_recipe = source_input(&green_manifest, "executor_inputs", "recipe")?;
        let ancestors = document.ancestors(green_step);
        let mut red = None;
        for step in &document.steps {
            let StepExecutor::Tool {
                tool_ref,
                arguments,
                ..
            } = &step.executor
            else {
                continue;
            };
            if !ancestors.contains(step.key.as_str())
                || !matches!(arguments.get("expect_assertion_failure"), Some(InputBinding::Constant{value}) if *value == true)
                || arguments.get("recipe") != Some(recipe)
                || !instance
                    .plan
                    .definitions
                    .get(tool_ref)
                    .is_some_and(|row| row.data["qualified_name"] == "tests.run")
            {
                continue;
            }
            let resources = child.step(self, &step.key)?;
            *reads = reads.merge(resources.reads.versions().iter().cloned())?;
            let Some(output) = resources
                .execution
                .outputs
                .get("result")
                .filter(|_| resources.execution.status == StepExecutionStatus::Completed)
            else {
                continue;
            };
            let manifest = self.receipt_input_manifest(
                &resources.execution.id,
                &resources.execution.input_digest,
                reads,
            )?;
            let (_, call) = self.evidence_platform_output(
                instance,
                &child.record.id,
                output,
                "tests.run",
                reads,
            )?;
            if red
                .replace((call, source_input(&manifest, "executor_inputs", "recipe")?))
                .is_some()
            {
                return Err(err("evidence_scope", "同一测试入口存在多个 Red 来源"));
            }
        }
        if let Some((call, recipe)) = red {
            let receipt = &call.data["receipt"];
            task["red"] = test_ref(advisory, &call, receipt);
            task["same_frozen_recipe_source"] = json!(recipe == green_recipe);
            task["same_recipe"] = json!(
                receipt["execution"]["recipe_digest"].is_string()
                    && receipt["execution"]["recipe_digest"]
                        == green_receipt["execution"]["recipe_digest"]
            );
        } else {
            task["missing_evidence"] = json!(["independent_red"]);
        }
        Ok(task)
    }

    fn candidate_task_test_evidence(
        &self,
        child: &WorkflowHeaderFacts,
        green: &WorkflowResources,
        advisory: &StepExecution,
        reads: &mut ReadSet,
    ) -> Result<Value> {
        let mut task = self.independent_test_evidence(child, green, advisory, reads)?;
        let instance = &child.instance;
        let document = &instance.plan.document;
        let delivery_step = document.require_delivery_evidence_step("delivery_receipt")?;
        let delivery = child.step(self, delivery_step)?;
        *reads = reads.merge(delivery.reads.versions().iter().cloned())?;
        let delivered = delivery
            .execution
            .outputs
            .get("result")
            .filter(|_| delivery.execution.status == StepExecutionStatus::Completed)
            .ok_or_else(|| err("evidence_scope", "缺少已接纳的子流程合入回执"))?;
        let (_, merge) = self.evidence_platform_output(
            instance,
            &child.record.id,
            delivered,
            "git.delivery.merge",
            reads,
        )?;
        let receipt = &merge.data["receipt"];
        let publication = &merge.data["request"]["arguments"]["publication"];
        require(
            receipt["synchronized"] == true
                && receipt["pull_request"]["merged"] == true
                && publication["owner_id"] == instance.owner_id,
            "子流程合入版本或归属未核对",
        )?;
        task["merge_receipt_id"] = json!(merge.id);
        task["merged_revision"] = json!(text(receipt, "revision")?);
        task["merge_target_revision"] = json!(text(publication, "target_revision")?);
        task["green_matches_child_source"] =
            json!(task["green"]["candidate"] == publication["source_revision"]);
        Ok(task)
    }

    pub(crate) fn read_candidate_test_receipt(
        &self,
        execution: &StepExecution,
        instance: &ConfiguredWorkflowInstance,
        evidence: &Value,
        id: &str,
        reads: &mut ReadSet,
    ) -> Result<Value> {
        if id == evidence_index_id(&execution.id) && evidence.is_object() {
            return Ok(evidence.clone());
        }
        let prefix = format!("{RECEIPT_PREFIX}{}:", execution.id);
        let receipt_id = id
            .strip_prefix(&prefix)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| err("evidence_scope", "测试回执未授权给本轮产品意见"))?;
        let (task, proof) = evidence["children"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(evidence.get("current"))
            .find_map(|task| {
                ["red", "green"]
                    .into_iter()
                    .map(|key| &task[key])
                    .find(|proof| proof["id"] == id && proof["receipt_id"] == receipt_id)
                    .map(|proof| (task, proof))
            })
            .ok_or_else(|| err("evidence_scope", "测试回执不在本轮冻结证据中"))?;
        let call = self.evidence_record(receipt_id, reads)?;
        let request = &call.data["request"];
        require(
            call.r#type == "platform_call"
                && call.scope.project_id() == Some(instance.project_id.as_str())
                && call.data["root_instance_id"] == instance.root_instance_id
                && call.data["status"] == "succeeded"
                && call.data["handler"] == "tests.run"
                && request["instance_id"] == task["instance_id"]
                && request["owner_id"] == task["owner_id"]
                && request["project_id"] == instance.project_id
                && request["execution_id"] == proof["execution_id"]
                && call.data["receipt_digest"] == proof["value_digest"]
                && call.data["receipt_digest"] == configuration_hash(&call.data["receipt"]),
            "原始测试回执与本轮冻结引用不符",
        )?;
        Ok(call.data["receipt"].clone())
    }
}

fn test_ref(advisory: &StepExecution, call: &ConfigurationRecord, receipt: &Value) -> Value {
    json!({"id":format!("{RECEIPT_PREFIX}{}:{}",advisory.id,call.id),"receipt_id":call.id,
        "execution_id":call.data["request"]["execution_id"],"candidate":receipt["candidate"],
        "value_digest":call.data["receipt_digest"]})
}

#[test]
fn leaf_review_requires_both_current_receipts_and_published_source() {
    let task = json!({
        "red":{"execution_id":"red"},
        "green":{"execution_id":"green","candidate":"source"},
        "same_frozen_recipe_source":true,
        "same_recipe":true
    });
    verify_leaf_tests(&task, "red", "green", "source").unwrap();
    for (red, green, sha) in [
        ("prior", "green", "source"),
        ("red", "prior", "source"),
        ("red", "green", "candidate"),
    ] {
        assert!(verify_leaf_tests(&task, red, green, sha).is_err());
    }
    for field in ["red", "green", "same_frozen_recipe_source", "same_recipe"] {
        let mut changed = task.clone();
        changed[field] = Value::Null;
        assert!(verify_leaf_tests(&changed, "red", "green", "source").is_err());
    }
}

#[test]
fn a_repeated_red_finds_the_step_that_opened_the_task_workspace() {
    let tool = |key: &str, tool: &str, from: Option<&str>| {
        json!({"key":key,"name":key,"stage":"work",
            "executor":{"type":"tool","tool_ref":tool,"arguments":from.map_or(json!({}), |step|
                json!({"workspace":{"type":"source","source":{"step":step,"port":"result","pointer":""}}}))},
            "outputs":{"result":{"delivery_ref":"fixture:1"}}})
    };
    let steps: Vec<StepDefinition> = serde_json::from_value(json!([
        tool("workspace", "current", None),
        tool("tests_snapshot", "checkpoint", Some("workspace")),
        tool("red", "tests", Some("tests_snapshot")),
        tool("detached", "tests", None),
        tool("loop", "tests", Some("loop")),
    ]))
    .unwrap();
    let origin = |step: &str| workspace_origin(&steps, |tool| tool == "current", step);
    assert_eq!(origin("red").as_deref(), Some("workspace"));
    assert_eq!(origin("detached"), None, "测试没有任务工作空间");
    assert_eq!(origin("loop"), None);
    assert_eq!(origin("missing"), None);
}
