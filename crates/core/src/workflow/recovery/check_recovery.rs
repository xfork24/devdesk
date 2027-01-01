//! A manager can reopen the producer of an independently observed test failure
//! inside its original frozen plan. Model prose is never a test receipt.
use crate::handler_registry::RecoveryAdvice;
use crate::{
    platform_facts::{one, restored},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeSet;

pub(crate) struct TestRecovery {
    producer: String,
    report: Id,
    kind: &'static str,
    failed_test: Id,
    preserve_red: Option<String>,
    original_implementation: Option<StepExecution>,
    /// The checks pass on the previous candidate. They may still fail on the
    /// version the work started from.
    met_by_previous: bool,
}

/// The assessment of a check that is repeated on the version the work started from.
pub const REPEAT_ON_START: &str = "repeat_on_start";
/// How the reason of a retry asks for it.
pub(crate) const REPEAT_ON_START_PREFIX: &str = "repeat_on_start:";

impl TestRecovery {
    fn impacted(&self, document: &WorkflowDefinition, failed: &StepExecution) -> BTreeSet<String> {
        let mut impacted = document.impacted_nodes(&BTreeSet::from([self.producer.clone()]));
        if let Some(red) = &self.preserve_red {
            impacted.remove(red);
        }
        if self.original_implementation.is_some() {
            impacted.remove(&failed.step);
        }
        impacted
    }
}

impl Engine {
    pub(crate) fn check_recovery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<Option<TestRecovery>> {
        let instance = &resources.instance;
        let execution = &resources.execution;
        if execution.status != StepExecutionStatus::AwaitingAcceptance {
            return Ok(None);
        }
        let document = &instance.plan.document;
        let Some(step) = document.steps.iter().find(|s| s.key == execution.step) else {
            return Ok(None);
        };
        let approvals = one(self.store.as_ref(), "workflow_confirmations", &execution.id)?;
        commit.witness([version(&approvals)])?;
        if approvals
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.is_empty())
        {
            return Ok(None);
        }
        let StepExecutor::Tool {
            tool_ref,
            arguments,
            ..
        } = &step.executor
        else {
            return Ok(None);
        };
        if step.confirmation == ConfirmationPolicy::Human
            || !instance.plan.definitions.get(tool_ref).is_some_and(|tool| {
                tool.data["implementation"] == "platform"
                    && crate::handler_registry::stored_definition_semantics(&tool.data)
                        .is_some_and(|s| s.emits_verification_report)
            })
        {
            return Ok(None);
        }
        let Some(call_id) = &execution.tool_call_id else {
            return Ok(None);
        };
        let call = one(self.store.as_ref(), "governance", call_id)?;
        if call.value.is_none() {
            return Ok(None);
        }
        let row = restored(self, &call)?;
        let receipt = &row.data["receipt"];
        if row.r#type != "platform_call"
            || row.data["status"] != "succeeded"
            || row.data["request"]["execution_id"] != execution.id
            || row.data["request"]["instance_id"] != resources.record.id
            || row.data["request"]["project_id"] != instance.project_id
        {
            return Ok(None);
        }
        let independent_green =
            crate::delivery_evidence_step(document, crate::EvidencePurpose::IndependentPass)
                == Some(step.key.as_str());
        let verifier = row.data["handler"]
            .as_str()
            .filter(|name| instance.plan.definitions[tool_ref].data["qualified_name"] == *name)
            .and_then(crate::handler_semantics)
            .and_then(|s| s.verifier);
        let advice = verifier.and_then(|v| v.recovery(&row.data["request"]["arguments"], receipt));
        let (producer_key, kind) = match advice {
            Some(
                RecoveryAdvice::MissingCoverage
                | RecoveryAdvice::MetByPrevious
                | RecoveryAdvice::Environment,
            ) if !independent_green => {
                let Some(InputBinding::Source { source }) = arguments.get("recipe") else {
                    return Ok(None);
                };
                (
                    &source.step,
                    if advice == Some(RecoveryAdvice::Environment) {
                        "test_support"
                    } else {
                        "red_coverage"
                    },
                )
            }
            Some(RecoveryAdvice::Assertion | RecoveryAdvice::Environment) if independent_green => {
                let Some(InputBinding::Source { source }) = arguments.get("workspace") else {
                    return Ok(None);
                };
                let Some(snapshot) = document.steps.iter().find(|s| s.key == source.step) else {
                    return Ok(None);
                };
                let StepExecutor::Tool { tool_ref, .. } = &snapshot.executor else {
                    return Ok(None);
                };
                if snapshot.dependencies.len() != 1
                    || !instance.plan.definitions.get(tool_ref).is_some_and(|tool| {
                        crate::handler_registry::stored_definition_semantics(&tool.data)
                            .is_some_and(|s| s.produces_workspace_snapshot)
                    })
                {
                    return Ok(None);
                }
                (&snapshot.dependencies[0], "implementation")
            }
            _ => return Ok(None),
        };
        let Some(producer) = document.steps.iter().find(|s| &s.key == producer_key) else {
            return Ok(None);
        };
        if !matches!(producer.executor, StepExecutor::Agent { .. })
            || producer.confirmation == ConfirmationPolicy::Human
            || producer.access.writable_paths.is_empty()
            || !document.ancestors(step).contains(producer_key.as_str())
        {
            return Ok(None);
        }
        for report in execution.outputs.values() {
            let fact = one(self.store.as_ref(), "governance", report)?;
            let output = restored(self, &fact)?;
            if output.r#type == "workflow_output"
                && output.immutable
                && output.definition_id == execution.id
                && output.data["input_digest"] == execution.input_digest
                && output.data["provenance"]["kind"] == "platform"
                && output.data["provenance"]["tool"]
                    .as_str()
                    .and_then(crate::handler_registry::handler_semantics)
                    .is_some_and(|s| s.emits_verification_report)
                && output.data["provenance"]["call_id"] == *call_id
                && output.data["value"] == *receipt
            {
                commit.witness([version(&call), version(&fact)])?;
                return Ok(Some(TestRecovery {
                    producer: producer_key.clone(),
                    report: report.clone(),
                    kind,
                    failed_test: execution.id.clone(),
                    preserve_red: None,
                    original_implementation: None,
                    met_by_previous: advice == Some(RecoveryAdvice::MetByPrevious),
                }));
            }
        }
        Ok(None)
    }

    pub(crate) fn test_fixture_recovery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        diagnosed: &WorkflowResources,
    ) -> Result<Option<TestRecovery>> {
        let execution = &diagnosed.execution;
        let Some(rework) = &execution.rework else {
            return Ok(None);
        };
        if execution.status != StepExecutionStatus::Failed
            || !execution
                .failure
                .as_ref()
                .is_some_and(|f| f.code == "needs_manager")
            || rework.assessment["kind"] != "implementation"
        {
            return Ok(None);
        }
        let document = &root.instance.plan.document;
        let Some(green) =
            crate::delivery_evidence_step(document, crate::EvidencePurpose::IndependentPass)
                .and_then(|key| document.steps.iter().find(|s| s.key == key))
        else {
            return Ok(None);
        };
        let StepExecutor::Tool {
            tool_ref,
            arguments,
            ..
        } = &green.executor
        else {
            return Ok(None);
        };
        let Some(InputBinding::Source { source: recipe }) = arguments.get("recipe") else {
            return Ok(None);
        };
        let Some(producer) = document.steps.iter().find(|s| s.key == recipe.step) else {
            return Ok(None);
        };
        if !matches!(producer.executor, StepExecutor::Agent { .. })
            || producer.confirmation == ConfirmationPolicy::Human
            || producer.access.writable_paths.is_empty()
            || !document.ancestors(green).contains(execution.step.as_str())
        {
            return Ok(None);
        }
        let failed_test = text(&rework.assessment, "failed_execution_id")?;
        let report_id = text(&rework.assessment, "failed_test_report_id")?;
        let historic = one(self.store.as_ref(), "workflow_history_source", &failed_test)?;
        let historic_row = restored(self, &historic)?;
        let report = one(self.store.as_ref(), "governance", &report_id)?;
        let output = restored(self, &report)?;
        let Some(verifier) = root
            .instance
            .plan
            .definitions
            .get(tool_ref)
            .and_then(|tool| tool.data["qualified_name"].as_str())
            .filter(|handler| output.data["provenance"]["tool"] == *handler)
            .and_then(crate::handler_semantics)
            .filter(|s| s.emits_verification_report)
            .and_then(|s| s.verifier)
        else {
            return Ok(None);
        };
        if historic_row.r#type != "workflow_execution_history"
            || historic_row.data["workflow_instance_id"] != root.record.id
            || historic_row.data["step"] != green.key
            || historic_row.data["plan_revision_id"] != root.instance.active_plan_revision_id
            || output.r#type != "workflow_output"
            || !output.immutable
            || output.definition_id != failed_test
            || !historic_row.data["outputs"]
                .as_object()
                .is_some_and(|ports| ports.values().any(|id| id == &report_id))
            || output.scope != root.record.scope
            || !matches!(
                verifier.recovery(&Value::Null, &output.data["value"]),
                Some(RecoveryAdvice::Assertion | RecoveryAdvice::Environment)
            )
        {
            return Ok(None);
        }
        let implementation = document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "缺少原实现合同"))?;
        let original = one(
            self.store.as_ref(),
            "workflow_history_source",
            &rework.previous_execution_id,
        )?;
        let original_row = restored(self, &original)?;
        let original_implementation: StepExecution = original_row.decode()?;
        let Some(revision) = crate::extension_spi::workspace_revision(self, &root.instance)? else {
            return Ok(None);
        };
        if original_row.r#type != "workflow_execution_history"
            || original_row.scope != root.record.scope
            || original_implementation.status != StepExecutionStatus::Completed
            || original_implementation.id != rework.previous_execution_id
            || original_implementation.node_id != execution.node_id
            || original_implementation.contract_digest != execution.contract_digest
            || original_implementation.plan_revision_id != execution.plan_revision_id
            || original_implementation.workflow_instance_id != execution.workflow_instance_id
            || !revision
                .value
                .as_ref()
                .is_some_and(|r| verifier.matches_subject(r, &output.data["value"]))
        {
            return Ok(None);
        }
        commit.witness([version(&original), version(&revision)])?;
        for definition in &document.steps {
            let StepExecutor::Tool {
                tool_ref,
                arguments,
                ..
            } = &definition.executor
            else {
                continue;
            };
            if !root
                .instance
                .plan
                .definitions
                .get(tool_ref)
                .and_then(|tool| crate::handler_registry::stored_definition_semantics(&tool.data))
                .is_some_and(|s| s.emits_verification_report)
                || !matches!(arguments.get("recipe"), Some(InputBinding::Source{source}) if source.step==recipe.step && source.port==recipe.port && source.pointer==recipe.pointer)
                || !document
                    .ancestors(implementation)
                    .contains(definition.key.as_str())
            {
                continue;
            }
            let red = root.step(self, &definition.key)?;
            if red.execution.status != StepExecutionStatus::Completed {
                continue;
            }
            let Some(call_id) = red.execution.tool_call_id.as_deref() else {
                continue;
            };
            let selected = one(self.store.as_ref(), "governance", call_id)?;
            let row = restored(self, &selected)?;
            let receipt = &row.data["receipt"];
            if row.r#type != "platform_call"
                || row.data["status"] != "succeeded"
                || row.data["request"]["instance_id"] != root.record.id
                || row.data["request"]["execution_id"] != red.execution.id
                || row.data["handler"]
                    != root.instance.plan.definitions[tool_ref].data["qualified_name"]
                || row.data["handler"]
                    .as_str()
                    .and_then(crate::handler_semantics)
                    .and_then(|s| s.verifier)
                    .and_then(|v| v.recovery(&row.data["request"]["arguments"], receipt))
                    != Some(RecoveryAdvice::ExpectedFailure)
            {
                continue;
            }
            commit.witness([
                version(&historic),
                version(&report),
                version(&selected),
                version(&red.step),
            ])?;
            return Ok(Some(TestRecovery {
                producer: recipe.step.clone(),
                report: report_id,
                kind: "test_support",
                failed_test,
                preserve_red: Some(definition.key.clone()),
                original_implementation: Some(original_implementation),
                met_by_previous: false,
            }));
        }
        Ok(None)
    }

    pub(crate) fn prepare_check_recovery(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
        recovery: &TestRecovery,
    ) -> Result<StepExecution> {
        let document = &root.instance.plan.document;
        let failed_definition = document
            .steps
            .iter()
            .find(|s| s.key == failed.execution.step)
            .ok_or_else(|| err("storage", "失败步骤合同缺失"))?;
        let mut selection = FactSelection::default();
        selection.rule(&failed_definition.completion);
        let facts = failed.selected_facts(self.store.as_ref(), &selection)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        require(
            recovery.preserve_red.is_some()
                || !commit.rule(
                    &root.instance,
                    &failed_definition.node_id,
                    &failed_definition.completion,
                    &facts.facts,
                )?,
            "测试结果已满足冻结完成条件",
        )?;
        if recovery.kind == "red_coverage" {
            self.observe_method_sample(root, Some(&failed.execution.id), commit)?;
        }
        let impacted = recovery.impacted(document, &failed.execution);
        let downstream = document.impacted_nodes(&BTreeSet::from([failed.execution.step.clone()]));
        for current in root
            .instance
            .steps
            .iter()
            .filter(|e| impacted.contains(&e.step))
        {
            let definition = document
                .steps
                .iter()
                .find(|s| s.key == current.step)
                .ok_or_else(|| err("storage", "恢复步骤合同缺失"))?;
            require(
                current.id == failed.execution.id
                    || current.started.is_none()
                    || (definition.confirmation != ConfirmationPolicy::Human
                        && !downstream.contains(&current.step)),
                "技术恢复不能使后续已执行的操作或人工确认失效",
            )?;
            if matches!(recovery.kind, "test_support" | "red_coverage")
                && recovery.preserve_red.is_none()
                && current.started.is_some()
                && current.id != failed.execution.id
            {
                require(
                    current.step == recovery.producer
                        || matches!(definition.executor, StepExecutor::Tool { .. }),
                    "测试支持恢复不能重做已执行的实现或评审",
                )?;
            }
            let selected = root.step(self, &current.id)?;
            self.require_logical_retry_budget(commit, &selected, definition)?;
            if current.started.is_some() && current.id != failed.execution.id {
                let confirmations =
                    one(self.store.as_ref(), "workflow_confirmations", &current.id)?;
                commit.witness([version(&confirmations)])?;
                require(
                    !confirmations
                        .value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(|rows| !rows.is_empty()),
                    "技术恢复不能重做已经人工确认的执行",
                )?;
            }
        }
        let producer = root.step(self, &recovery.producer)?;
        let assessment = json!({
            "kind":recovery.kind,
            "failed_execution_id":recovery.failed_test,
            "failed_test_report_id":recovery.report,
            "preserved_red_step":recovery.preserve_red,
            "instructions":if recovery.preserve_red.is_some() {
                "A previous implementation attempt diagnosed the independent Green fixture. Verify the exact report and original test contract. Correct only fixture dependencies, setup, or transport in the original test directory. Preserve all assertions, expected results, case selection, interfaces and the recipe. The original accepted Red stays available as history and the platform will run a fresh Green on the corrected fixture."
            } else if recovery.kind=="test_support" {
                "Read the exact independent test report and your previous test design via workflow.outputs.read. No verified Red baseline exists yet because the independent test run failed due to a test environment, dependency, or setup fault. Repair the test dependencies, setup, recipe files, or out-of-scope/crashing test cases within your original writable paths so all in-scope task acceptance criteria fail cleanly as genuine business assertions on the frozen baseline. Do not change product behavior. The platform will rerun the independent Red test from scratch."
            } else if recovery.met_by_previous {
                "The independent tests passed on the previous candidate, so they show no defect in it. Read the exact passing report and the last review. Keep all existing case IDs, expected outcomes, acceptance references, interfaces and the recipe. Add a reproducible assertion inside a recipe file for the reported behavior and run it against that candidate. Do not modify product code, manufacture failures or assert implementation details. If the review reported no defect in the implementation, return needs_manager: the manager can have the same tests run on the version the task started from."
            } else if recovery.kind=="red_coverage" {
                "The independent tests actually passed on the frozen pre-implementation baseline, so they do not supply a Red. Read the exact passing report and audit coverage of the frozen work behavior. Keep all existing case IDs, expected outcomes, acceptance references, interfaces and the recipe. Add a reproducible assertion inside a recipe file only if it exercises a real, unmet behavior within the frozen work. Run it against the baseline and explain the gap and evidence. Do not modify product code, manufacture failures, assert implementation details, or turn documentation, test discovery or manual evidence requirements into a behavior failure. If the scoped behaviors are already satisfied or you cannot establish a genuine gap, return needs_manager with what you verified; preserve the passing report and the Red gate."
            } else {
                "Read the exact independent Green report. Repair only the implementation within the confirmed scope and the original writable paths. Preserve the tests and acceptance criteria. The platform will seal and independently retest the repaired implementation."
            },
        });
        let replacement = self.prepare_native_retry_with_assessment(
            commit,
            root,
            &producer,
            true,
            Some(&impacted),
            Some(&assessment),
        )?;
        if let Some(original) = &recovery.original_implementation {
            self.carry_forward_fixture_implementation(commit, root, failed, original, recovery)?;
        }
        let decisions = one(
            self.store.as_ref(),
            "workflow_root_decisions",
            &root.instance.root_instance_id,
        )?;
        commit.witness([version(&decisions)])?;
        for candidate in decisions
            .value
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if candidate["status"] != "pending"
                || candidate["operation"] != "workflow.change.apply"
                || candidate["instance_id"] != root.record.id
            {
                continue;
            }
            let selected = one(self.store.as_ref(), "governance", &text(candidate, "id")?)?;
            let pending = restored(self, &selected)?;
            let request = &pending.data["request"];
            let interaction = &request["interaction"];
            let references_failure = ["evidence", "materials"].into_iter().any(|list| {
                interaction[list]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|item| {
                        item["execution_id"] == recovery.failed_test
                            && item["output_id"] == recovery.report
                            && item["instance_id"] == root.record.id
                    })
            });
            if !references_failure
                || pending.r#type != "workflow_pending_decision"
                || pending.definition_id != root.record.id
                || pending.data["status"] != "pending"
                || !pending.data["decision_ref"].is_null()
                || pending.data["plan_revision_id"] != root.instance.active_plan_revision_id
                || request["operation"] != "workflow.change.apply"
            {
                continue;
            }
            let mut data = pending.data.clone();
            data["status"] = json!("withdrawn");
            data["resolution_reason"] = json!("原测试报告已由冻结计划内的经理恢复接手");
            data["recovery_execution_id"] = json!(replacement.id);
            commit.replace_record(&selected, pending, data)?;
        }
        Ok(replacement)
    }

    /// Run the same sealed checks on the version the work started from. Only a check that the
    /// previous candidate already meets can be repeated this way, and only when the caller asks
    /// for it by name: an ordinary retry would meet the previous candidate again.
    pub(crate) fn repeat_check_on_start(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        check: &WorkflowResources,
    ) -> Result<Option<StepExecution>> {
        let why = commit.command.payload["reason"]
            .as_str()
            .and_then(|reason| reason.trim().strip_prefix(REPEAT_ON_START_PREFIX))
            .map(str::trim);
        let Some(recovery) = self
            .check_recovery(commit, check)?
            .filter(|recovery| recovery.met_by_previous)
        else {
            return match why {
                None => Ok(None),
                Some(_) => Err(err(
                    "invalid_params",
                    "只有检查在上一版候选上全部通过时，才能改用任务起点重跑",
                )),
            };
        };
        if why.is_none_or(str::is_empty) {
            return Err(err(
                "invalid_params",
                "对同一版候选重跑不会有新结果。评审只要求补用例、没有指出实现缺陷时，reason 以 repeat_on_start: 开头并引用评审原文，平台改用任务起点重跑；否则用 workflow.step.rework 退回测试岗",
            ));
        }
        let definition = root
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|step| step.key == check.execution.step)
            .ok_or_else(|| err("storage", "检查步骤合同缺失"))?;
        self.require_logical_retry_budget(commit, check, definition)?;
        let assessment = json!({"kind":REPEAT_ON_START,
            "failed_execution_id":recovery.failed_test,"failed_test_report_id":recovery.report,
            "instructions":"Run the same sealed tests on the version the task started from."});
        self.prepare_native_retry_with_assessment(
            commit,
            root,
            check,
            true,
            Some(&BTreeSet::from([check.execution.step.clone()])),
            Some(&assessment),
        )
        .map(Some)
    }

    fn carry_forward_fixture_implementation(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
        original: &StepExecution,
        recovery: &TestRecovery,
    ) -> Result<()> {
        require(
            !commit.execution_active(failed)? && !commit.archived_execution_active(original)?,
            "测试夹具恢复不能接续活动写者或未知副作用",
        )?;
        self.restore_execution(commit, root, failed, original)?;
        commit.new_record(crate::governance::record("workflow_carry_forward",original.id.clone(),root.record.scope.clone(),
            original.step.clone(),1,None,json!({"from_plan":root.instance.active_plan_revision_id,"to_plan":root.instance.active_plan_revision_id,
                "source_plan":original.plan_revision_id,"execution_id":original.id,"contract_digest":original.contract_digest,
                "input_digest":original.input_digest,"outputs":original.outputs,"fixture_recovery_report":recovery.report,
                "failed_diagnosis_execution_id":failed.execution.id}),true), &format!("carry-forward:{}",original.id))?;
        Ok(())
    }

    pub(crate) fn native_check_recovery_evidence(
        &self,
        commit: &mut WorkflowCommit<'_>,
        execution: &StepExecution,
    ) -> Result<Value> {
        let Some(rework) = &execution.rework else {
            return Ok(Value::Null);
        };
        let Some(id) = rework.assessment["failed_test_report_id"].as_str() else {
            return Ok(Value::Null);
        };
        if !matches!(
            rework.assessment["kind"].as_str(),
            Some("test_support" | "red_coverage" | "implementation")
        ) {
            return Ok(Value::Null);
        }
        let source = one(self.store.as_ref(), "governance", id)?;
        let report = restored(self, &source)?;
        require(
            report.r#type == "workflow_output"
                && report.immutable
                && report.data["execution_id"] == rework.assessment["failed_execution_id"]
                && report.data["provenance"]["tool"]
                    .as_str()
                    .and_then(crate::handler_registry::handler_semantics)
                    .is_some_and(|s| s.emits_verification_report),
            "无法核对恢复步骤的原始测试报告",
        )?;
        commit.witness([version(&source)])?;
        let value = &report.data["value"];
        let verifier = report.data["provenance"]["tool"]
            .as_str()
            .and_then(crate::handler_semantics)
            .and_then(|s| s.verifier)
            .ok_or_else(|| err("extension_unavailable", "原工具校验器不可用"))?;
        let mut evidence = verifier.diagnostics(value);
        evidence["report_id"] = json!(id);
        evidence["kind"] = rework.assessment["kind"].clone();
        if matches!(
            rework.assessment["kind"].as_str(),
            Some("test_support" | "red_coverage")
        ) {
            for output in rework.outputs.values() {
                let selected = one(self.store.as_ref(), "governance", output)?;
                let original = restored(self, &selected)?;
                let value = &original.data["value"];
                if original.r#type == "workflow_output"
                    && original.immutable
                    && original.definition_id == rework.previous_execution_id
                    && let Some(contract) = verifier.original_contract(value)
                {
                    let usage = if contract.to_string().len() <= 16384 {
                        contract
                    } else {
                        Value::Null
                    };
                    evidence["original_test_contract"] =
                        json!({"output_id":output,"contract":usage});
                    commit.witness([version(&selected)])?;
                    break;
                }
            }
        }
        Ok(evidence)
    }

    pub(crate) fn check_recovery_view(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Value> {
        let Some(recovery) = self.check_recovery(commit, resources)? else {
            return Ok(Value::Null);
        };
        let remaining = self.check_recovery_remaining(root, resources, &recovery)?;
        let reason = match recovery.kind {
            "red_coverage" if recovery.met_by_previous => Some(
                "独立测试在上一版候选上全部通过，没有证明评审指出的缺陷。评审指出了实现缺陷时退回测试岗补断言；只要求补用例时改用任务起点重跑。",
            ),
            "red_coverage" => Some(
                "独立测试在基线上全部通过。需要核对原验收范围内是否缺少能触发真实 Red 的断言。",
            ),
            _ => None,
        };
        let mut view = json!({
            "status":if remaining==0 {"exhausted"} else {"needs_manager"},
            "kind":recovery.kind,"producer":recovery.producer,"report_id":recovery.report,
            "reason":reason,
            "operation":"workflow.step.rework","remaining":remaining,
            "human_required":remaining==0,"escalation_id":if remaining==0 {Some(&resources.execution.id)}else{None}
        });
        if recovery.met_by_previous {
            view["repeat_on_start"] = json!("workflow.step.retry");
        }
        Ok(view)
    }

    pub(crate) fn check_recovery_remaining(
        &self,
        root: &WorkflowHeaderFacts,
        failed: &WorkflowResources,
        recovery: &TestRecovery,
    ) -> Result<u64> {
        let document = &root.instance.plan.document;
        let impacted = recovery.impacted(document, &failed.execution);
        let mut remaining = u64::MAX;
        for definition in document.steps.iter().filter(|s| impacted.contains(&s.key)) {
            let resources = root.step(self, &definition.key)?;
            let (attempts, used) = self.logical_retries(&resources)?;
            if attempts
                .value
                .as_ref()
                .and_then(|v| v["started"].as_u64())
                .unwrap_or(0)
                != 0
            {
                remaining = remaining.min(definition.budget.retry_limit.saturating_sub(used));
            }
        }
        Ok(if remaining == u64::MAX { 1 } else { remaining })
    }
}
