//! Built-in software engineering extension module (`engineering.git/1` and `engineering.tests/1`).
//!
//! Registers engineering platform handlers, domain-neutral `ToolSemantics`, kernel inputs,
//! extension hooks, and `.git` workspace metadata protection into `devdesk-core`'s dynamic
//! platform registry (P4 / M-3).
#[path = "testing/candidate_test_evidence.rs"]
mod candidate_test_evidence;
mod delivery_recovery;
#[path = "platform/platform_cleanup.rs"]
mod platform_cleanup;
#[path = "platform/delivery/mod.rs"]
mod platform_delivery;
#[path = "platform/platform_plan.rs"]
mod platform_plan;
#[path = "platform/platform_publish.rs"]
mod platform_publish;
#[path = "extension/ports.rs"]
pub mod ports;
mod prompt_contribution;
#[path = "platform/remote_ci.rs"]
mod remote_ci;
pub mod repository;
#[path = "repository/repository_ledger.rs"]
mod repository_ledger;
#[path = "repository/repository_runtime.rs"]
mod repository_runtime;
#[path = "extension/runtime_support.rs"]
mod runtime_support;
pub mod testing;
#[path = "workspace/trial_workspaces.rs"]
mod trial_workspaces;
#[path = "workspace/workspace_continuation.rs"]
mod workspace_continuation;
#[path = "workspace/workspace_views.rs"]
mod workspace_views;

use devdesk_core::{
    Command, ConfiguredWorkflowInstance, Engine, EngineExtension, EnginePlatformOutcome,
    ExtensionDescriptor, InvocationContext, PlatformToolRequest, ReconciliationKind,
    WorkspaceRecoveryAuthority,
    concurrency::{ReadSet, ResourceChange, ResourceVersion},
    extension_runtime::{
        PlatformAction, PlatformPlan, WorkflowCommit, WorkflowHeaderFacts, WorkflowResources,
        interrupted_agent_retry_safe, one, read_chunk, stable_object_id, version,
    },
};
use devdesk_domain::{
    ConfigurationRecord, Error, Id, Result, Session, StepDefinition, StepExecution, err, require,
};
use runtime_support::{Eng, EngCommit};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

pub use ports::{
    EngineeringServices, Git, PullRequests, RemoteChecksRequest, TestExecutionObservation,
    TestReporter, TestRequest, Tests, attach_engineering_services, engineering_services,
    set_adapter_git, set_adapter_pull_requests, set_adapter_tests, set_engine_git,
    set_engine_pull_requests, set_engine_tests,
};
pub use repository::*;
pub use repository_ledger::{
    STORAGE_EXTENSION, WORKSPACE_RESOURCE, operation_key, operation_value, recorded_main_head,
    revision_change, revision_key, workspace_change, workspace_key,
};
pub use testing::*;

pub fn discover_project_tests(engine: &Engine) -> Result<VerificationDiscovery> {
    let project = engine.store.project_metadata()?;
    let mainline = project
        .workspace_definition
        .as_ref()
        .map_or("main", |w| w.mainline.as_str());
    let services = engineering_services(engine);
    if let Some(domain) = &engine.domain_reader
        && let Some(result) = runtime_support::project_test_discovery(
            domain,
            services.git.as_ref(),
            &project.id,
            mainline,
        )?
    {
        return Ok(result);
    }
    services.git.discover_project_tests(&project.id, mainline)
}

pub const ENGINEERING_GIT: &str = "engineering.git/1";
pub const ENGINEERING_TESTS: &str = "engineering.tests/1";

/// `engineering.git/1`: identity and contributions from its manifest, handlers from their code.
pub const GIT_MANIFEST: &str = include_str!("../../../kernel/engineering-git/extension.json");
/// `engineering.tests/1`: identity and contributions from its manifest, handlers from their code.
pub const TESTS_MANIFEST: &str = include_str!("../../../kernel/engineering-tests/extension.json");

/// Descriptor for the `engineering.git/1` extension group.
pub fn git_extension() -> ExtensionDescriptor {
    devdesk_core::BuiltinExtensionManifest::embedded_descriptor(
        GIT_MANIFEST,
        platform_plan::HANDLERS,
    )
}

/// Descriptor for the `engineering.tests/1` extension group.
pub fn tests_extension() -> ExtensionDescriptor {
    devdesk_core::BuiltinExtensionManifest::embedded_descriptor(TESTS_MANIFEST, testing::HANDLERS)
}

/// All built-in engineering extension descriptors.
pub fn descriptors() -> Vec<ExtensionDescriptor> {
    vec![git_extension(), tests_extension()]
}

include!(concat!(env!("OUT_DIR"), "/engineering_files.rs"));

/// Whether `reference` is a tool revision the engineering catalog's defaults select for
/// `purpose` under `tool_selections` (see `devdesk_core::tool_selected` for the kernel's own).
/// The catalog is compiled into this crate, so it is always available.
pub fn tool_selected(purpose: &str, reference: Option<&str>) -> bool {
    let Some(reference) = reference else {
        return false;
    };
    configuration_bundle().is_ok_and(|bundle| {
        bundle.defaults["tool_selections"][purpose]
            .as_array()
            .is_some_and(|revisions| revisions.iter().any(|r| r == reference))
    })
}

/// Embedded `kernel/engineering` configuration bundle owned by the engineering extension.
pub fn configuration_bundle() -> Result<&'static devdesk_core::ConfigurationBundle> {
    static BUNDLE: OnceLock<Result<devdesk_core::ConfigurationBundle>> = OnceLock::new();
    BUNDLE
        .get_or_init(|| {
            devdesk_core::read_configuration_bundle(|path| {
                ENGINEERING_FILES
                    .iter()
                    .find(|(name, _)| *name == path)
                    .map(|(_, body)| *body)
                    .ok_or_else(|| err("invalid_template", format!("缺少工程扩展文件 {path}")))
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

struct EngineeringEngineExtension;

impl EngineExtension for EngineeringEngineExtension {
    fn workspace_revision(
        &self,
        engine: &Engine,
        project: &str,
        owner: &str,
    ) -> Result<Option<devdesk_core::concurrency::ResourceSnapshot>> {
        let snapshot = repository_ledger::unwrap_resource(repository_ledger::read_revision(
            engine.store.as_ref(),
            project,
            owner,
        )?);
        Ok(snapshot.value.is_some().then_some(snapshot))
    }

    fn id(&self) -> &str {
        ENGINEERING_GIT
    }

    fn execute_command(
        &self,
        engine: &Engine,
        method: &str,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if method == "workflow.delivery.republish" {
            return Eng(engine)
                .native_delivery_republish(command, fingerprint, context)
                .map(Some);
        }
        if method == "workflow.workspace.reconcile" {
            return Eng(engine)
                .reconcile_workspace_continuation(command, fingerprint, context)
                .map(Some);
        }
        repository_runtime::RepositoryRuntime(engine).native_repository_command(
            method,
            command,
            fingerprint,
            context,
        )
    }

    fn tick_resources(&self, engine: &Engine) -> Result<()> {
        repository_runtime::RepositoryRuntime(engine).tick_repositories()
    }

    fn prepare_resources(&self, engine: &Engine) -> Result<()> {
        repository_runtime::RepositoryRuntime(engine).prepare_task_worktrees()
    }

    fn drive_platform_cleanup(&self, engine: &Engine) -> Result<()> {
        Eng(engine).drive_platform_test_cleanup()
    }

    fn prepare_platform_plan(
        &self,
        engine: &Engine,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
        operation_id: &str,
        plan: &mut PlatformPlan,
    ) -> Result<Option<PlatformAction>> {
        Eng(engine).prepare_engineering_platform_plan(request, resources, operation_id, plan)
    }

    fn execute_platform_action(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        _handler: &str,
        action_plan: &Value,
        fresh: bool,
        active: bool,
    ) -> Result<Option<EnginePlatformOutcome>> {
        Eng(engine)
            .execute_engineering_platform_action(effect, action_plan, fresh, active)
            .map(Some)
    }

    fn reconcile_platform_action(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        _handler: &str,
        action_plan: &Value,
    ) -> Result<Option<Result<Option<Value>>>> {
        Eng(engine)
            .reconcile_engineering_platform_action(effect, action_plan)
            .map(Some)
    }

    fn validate_platform_result(
        &self,
        engine: &Engine,
        _handler: &str,
        action_plan: &Value,
        receipt: &Value,
    ) -> Result<()> {
        Eng(engine).validate_engineering_platform_result(action_plan, receipt)
    }

    fn on_platform_result_admitted(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        _handler: &str,
        action_plan: &Value,
        observation: &ResourceVersion,
        receipt: &Value,
    ) -> Result<Vec<ResourceChange>> {
        Eng(engine).admit_engineering_platform_result(effect, action_plan, observation, receipt)
    }

    fn stop_platform_action(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        _handler: &str,
        action_plan: &Value,
    ) -> Result<()> {
        if let platform_plan::EngineeringPlatformAction::Test { request: test, .. } =
            platform_plan::EngineeringPlatformAction::from_value(action_plan)?
        {
            Eng(engine).stop_platform_test(effect, &test)?;
        }
        Ok(())
    }

    fn is_unapplied_platform_error(
        &self,
        _handler: &str,
        action_plan: &Value,
        error: &Error,
    ) -> bool {
        Eng::is_unapplied_engineering_error(action_plan, error)
    }

    fn non_dispatch_independent_of_configuration(&self, error: &Error) -> bool {
        error.code == "test_export_not_dispatched"
    }

    fn verify_unapplied_platform_action(
        &self,
        engine: &Engine,
        effect: &ConfigurationRecord,
        _handler: &str,
        action_plan: &Value,
        error: &Error,
    ) -> Result<ReadSet> {
        Eng(engine).verify_unapplied_engineering_action(effect, action_plan, error)
    }

    fn augment_observation_context(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        execution: &StepExecution,
        context: &mut Value,
        reads: &mut ReadSet,
    ) -> Result<()> {
        if let Some(evidence) = Eng(engine).candidate_test_evidence(root, execution, reads)? {
            context["candidate_test_evidence"] = evidence;
        }
        Ok(())
    }

    fn evidence_role(&self, purpose: devdesk_core::EvidencePurpose) -> Option<&'static str> {
        use devdesk_core::EvidencePurpose::*;
        Some(match purpose {
            CandidateCheck => "candidate_regression",
            CandidateAdvisory => "candidate_advisory",
            Publication => "source_publication",
            PostPublicationCheck => "source_regression",
            Review => "review",
            IndependentPass => "green",
        })
    }

    fn contribute_prompt(
        &self,
        slot: devdesk_core::PromptSlot,
        facts: &devdesk_core::PromptFacts<'_>,
        target: &mut Value,
    ) {
        prompt_contribution::contribute(slot, facts, target);
    }

    fn compact_runtime_context_for_prompt(&self, execution: &StepExecution, input: &mut Value) {
        if execution.rework.is_some() {
            drop_repeated_scope_diff(input);
        }
        if let Some(evidence) = execution.runtime_context["candidate_test_evidence"].as_object() {
            let mut index = evidence.clone();
            index.remove("children");
            let leaf = index.remove("current").is_some();
            let id = candidate_test_evidence::evidence_index_id(&execution.id);
            index.insert("id".into(), json!(id));
            input["runtime_context"]["candidate_test_evidence"] = json!(index);
            input["candidate_test_instructions"] = json!({
                "tool_call_name": "workflow_outputs_read",
                "arguments": {"instance_id": execution.workflow_instance_id, "ids": [id], "max_bytes": 65536},
                "citations": "Cite original receipt IDs and tested SHAs in the check's evidence text. Never put candidate-test-receipt IDs or their digests in locations. Use only the matching source_ref, value_digest and locator from this attempt's input_sources.<input>.location_guidance for each location.",
                "instructions": "Read the evidence index using this call, then the red.id and green.id for each child workflow listed. Read one ID at a time and continue with offset set to the returned next_offset until it is null. Verify each receipt's value_digest against the index. Cite the original receipt IDs and tested SHAs. Verify Red shows the expected assertion failure and Green passes with the same frozen recipe. Check whether the tested source matches the child publication, the child merge is included in the parent source, and the candidate preserves the merged changes outside validation paths: candidate_matches_merged_changes is the three-way result, explained by candidate_changes. Files in merged_with_target also changed on the target and files in changed_later were changed elsewhere by a later child. Both still have the change and are not a mismatch. Files in rewritten had the same lines written again, and then the result is null: read their final content and decide. Files in differing no longer have the change. Check whether a later child removed it on purpose, and report it as lost if none did. Use the frozen candidate regression to assess the final SHA. Report missing evidence, failures, skipped tests or unverified links precisely. Do not ask a human to retrieve a receipt listed here."
            });
            if leaf {
                input["candidate_test_instructions"]["instructions"] = json!(
                    "Read this evidence index, then current.red.id and current.green.id, one ID at a time, following next_offset until null. Verify each value_digest, the expected Red assertion failure, passing Green on the published source with the same frozen recipe, and the candidate regression on the proposed merge. Cite the original receipt IDs and tested SHAs. This is a pre-merge Task review. Report any missing evidence or skipped tests precisely."
                );
            }
        }
    }

    fn read_execution_evidence(
        &self,
        engine: &Engine,
        header: &WorkflowHeaderFacts,
        execution: &StepExecution,
        part: &str,
        receipt_id: Option<&str>,
        reads: &mut ReadSet,
    ) -> Result<Option<Value>> {
        if part != "candidate_test_evidence" {
            return Ok(None);
        }
        let evidence =
            if let Some(frozen) = execution.runtime_context.get("candidate_test_evidence") {
                frozen.clone()
            } else {
                require(
                    execution.plan_revision_id == header.instance.active_plan_revision_id,
                    "历史执行不属于当前冻结计划",
                )?;
                Eng(engine)
                    .candidate_test_evidence(header, execution, reads)?
                    .ok_or_else(|| err("evidence_scope", "该步骤没有候选测试证据"))?
            };
        let value = if let Some(receipt) = receipt_id {
            Eng(engine).read_candidate_test_receipt(
                execution,
                &header.instance,
                &evidence,
                receipt,
                reads,
            )?
        } else {
            evidence
        };
        Ok(Some(value))
    }

    fn read_output_evidence_ref(
        &self,
        engine: &Engine,
        instance: &ConfiguredWorkflowInstance,
        step: &StepDefinition,
        execution: &StepExecution,
        id: &str,
        pointer: &str,
        request: &Value,
        budget: usize,
        reads: &mut ReadSet,
    ) -> Result<Option<Value>> {
        if !id.starts_with(candidate_test_evidence::RECEIPT_PREFIX) {
            return Ok(None);
        }
        require(
            pointer.is_empty()
                && step.access.delivery_input_references
                && instance
                    .plan
                    .document
                    .delivery_evidence_step("candidate_advisory")
                    == Some(step.key.as_str()),
            "只能读取本轮产品意见的完整测试证据",
        )?;
        let value = Eng(engine).read_candidate_test_receipt(
            execution,
            instance,
            &execution.runtime_context["candidate_test_evidence"],
            id,
            reads,
        )?;
        let mut req = request.clone();
        req["max_bytes"] = json!(budget.max(1));
        let mut chunk = read_chunk(&value, &req)?;
        chunk["id"] = json!(id);
        Ok(Some(chunk))
    }

    fn inspect_step_readiness(
        &self,
        engine: &Engine,
        _root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        reads: &mut ReadSet,
        readiness: &mut Value,
    ) -> Result<Option<&'static str>> {
        let command = Command {
            command_id: String::new(),
            target: Some(resources.record.id.clone()),
            expected_revision: None,
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            devdesk_domain::WorkflowActor::Human,
            Some(resources.instance.project_id.clone()),
        );
        let mut probe = WorkflowCommit::new(engine, "workflow.inspect", &command, &context)?;
        if let Some(conflict) = Eng(engine).delivery_conflict(&mut probe, resources)? {
            readiness["recovery"] =
                Eng(engine).delivery_conflict_view(&mut probe, resources, &conflict)?;
            *reads = reads.merge(probe.reads.versions().iter().cloned())?;
            return Ok(Some(delivery_recovery::DELIVERY_CONFLICT));
        }
        *reads = reads.merge(probe.reads.versions().iter().cloned())?;
        Ok(None)
    }

    fn inspect_step_detail_recovery(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<Value>> {
        let view = Eng(engine).source_publication_recovery_view(root, resources)?;
        Ok((!view.is_null()).then_some(view))
    }

    fn is_conflict_failure_code(&self, code: &str) -> bool {
        code == delivery_recovery::DELIVERY_CONFLICT
    }

    fn is_upstream_defect_failure_code(&self, code: &str) -> bool {
        matches!(
            code,
            platform_delivery::CANDIDATE_REFUSED | platform_plan::CHECKPOINT_SOURCE_MOVED
        )
    }

    fn rework_failed_step(
        &self,
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        let conflict = Eng(engine)
            .delivery_conflict(commit, resources)?
            .ok_or_else(|| err("delivery_conflict_scope", "缺少与本轮匹配的 Host 冲突回执"))?;
        if Eng(engine)
            .conflict_assessment(commit, resources, &conflict)?
            .0
            .value
            .is_none()
        {
            let mut assessment_commit =
                WorkflowCommit::new(engine, commit.method, command, context)?;
            assessment_commit.reads = commit.reads.clone();
            let receipt = Eng(engine).start_delivery_conflict_assessment(
                assessment_commit,
                root,
                resources,
                &conflict,
                fingerprint,
            )?;
            return Ok(Some(json!({
                "assessment_started": true,
                "receipt": receipt,
            })));
        }
        let next =
            Eng(engine).prepare_delivery_conflict_rework(commit, root, resources, &conflict)?;
        Ok(Some(json!(next)))
    }

    fn on_retry_failed_step(
        &self,
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
    ) -> Result<()> {
        Eng(engine).release_failed_delivery_fence(commit, resources)
    }

    fn retry_target_resolution(
        &self,
        engine: &Engine,
        commit: &mut WorkflowCommit<'_>,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<Option<&'static str>> {
        let human_retry = matches!(commit.context.actor(), devdesk_domain::WorkflowActor::Human)
            && matches!(
                commit.method,
                "workflow.step.retry" | "workflow.step.rework"
            );
        let Some((_, basis)) = Eng(engine).source_publication_rework_target(root, resources)?
        else {
            return Ok(None);
        };
        require(
            (human_retry && commit.method == "workflow.step.rework")
                || commit.command.payload["execution_id"] == resources.execution.id
                || (human_retry && commit.command.target.as_deref() != Some(&root.record.id)),
            "恢复原源分支必须绑定确切执行",
        )?;
        commit.witness(basis.versions().iter().cloned())?;
        if commit.method == "workflow.step.retry" && !human_retry {
            require(
                matches!(
                    commit.context.actor(),
                    devdesk_domain::WorkflowActor::Controller { .. }
                ),
                "源分支技术重试由团队主管执行",
            )?;
            Eng(engine).require_source_publication_retry(commit, root, resources)?;
            Ok(Some(delivery_recovery::SOURCE_PUBLICATION_RETRY))
        } else {
            require(
                matches!(commit.context.actor(), devdesk_domain::WorkflowActor::Human),
                "源分支人工返工需要实际用户确认",
            )?;
            Ok(Some(delivery_recovery::SOURCE_PUBLICATION_REWORK))
        }
    }

    fn recover_reconciled_attempt(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        attempt: &ConfigurationRecord,
        basis: &ReadSet,
        effect: &ConfigurationRecord,
        action: &PlatformAction,
    ) -> Result<Option<Value>> {
        if delivery_recovery::source_publication_recovery(&attempt.data["resolution"]) {
            let receipt = Eng(engine)
                .recover_reconciled_source_publication(root, resources, attempt, basis)?;
            return Ok(Some(json!(receipt)));
        }
        if let Some(platform_plan::EngineeringPlatformAction::Delivery(delivery)) =
            platform_plan::EngineeringPlatformAction::from_platform_action(action)?
        {
            return Eng(engine)
                .recover_reconciled_delivery_sync(root, effect, &delivery, attempt, basis);
        }
        Ok(None)
    }

    fn verify_step_workspace_dispatch(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        execution: &StepExecution,
        step: &StepDefinition,
        rework_workspace: Option<&(String, Value)>,
    ) -> Result<()> {
        let rework = rework_workspace.map(|(name, workspace)| {
            let mut execution = execution.clone();
            execution.inputs.insert(name.clone(), workspace.clone());
            execution
        });
        let (view, _, reads) = commit.engine.formal_workspace(
            &resources.instance,
            rework.as_ref().unwrap_or(execution),
            step,
        )?;
        commit.witness(reads.versions().iter().cloned())?;
        if let Some(view) = view {
            let view: FrozenCode =
                serde_json::from_value(view).map_err(|e| err("storage", e.to_string()))?;
            if let Some(trial) = commit.engine.skill_trial_witness(resources, false)? {
                require(
                    trial_workspaces::trial_id(&view.context.source).is_some(),
                    "岗位对照不得挂载正式工作副本",
                )?;
                commit.witness([trial])?;
            }
            // A timeout extension continues the checkpoint under the amended plan and contract.
            let mut amendment = Value::Null;
            // Sent again after its provider dropped it: the same execution goes on in its files.
            let resumed = execution
                .provider_wait
                .as_ref()
                .and_then(|wait| wait.checkpoint_id.clone());
            let checkpoint_id = if rework.is_some() {
                None
            } else if interrupted_agent_retry_safe(execution) {
                execution
                    .failure
                    .as_ref()
                    .map(|failure| failure.source_ref.clone())
            } else if resumed.is_some() {
                resumed.clone()
            } else if execution.retry_of.is_some() {
                let handoff = one(
                    commit.engine.store.as_ref(),
                    "governance",
                    &format!("workflow-retry-workspace:{}", execution.id),
                )?;
                commit.witness([version(&handoff)])?;
                handoff
                    .value
                    .as_ref()
                    .filter(|row| {
                        row["type"] == "workflow_retry_workspace"
                            && row["immutable"] == true
                            && row["data"]["previous_execution_id"] == json!(execution.retry_of)
                            && row["definition_id"] == execution.id
                    })
                    .and_then(|row| {
                        amendment = row["data"]["amendment"].clone();
                        row["data"]["checkpoint_id"].as_str().map(str::to_owned)
                    })
            } else {
                None
            };
            let (plan, contract) =
                workspace_continuation::frozen_checkpoint_contract(execution, &amendment)?;
            if let Some(id) = checkpoint_id {
                let checkpoint = one(commit.engine.store.as_ref(), "governance", &id)?;
                commit.witness([version(&checkpoint)])?;
                let checkpoint = checkpoint
                    .value
                    .ok_or_else(|| err("workspace_recovery_required", "原工作区记录缺失"))?;
                let authority = &checkpoint["data"]["authority"];
                require(
                    checkpoint["type"] == "workspace_continuation_checkpoint"
                        && checkpoint["immutable"] == true
                        && checkpoint["data"]["issuer"] == "kernel_workspace_checkpoint"
                        && authority["execution_id"]
                            == execution
                                .retry_of
                                .as_deref()
                                .filter(|_| {
                                    resumed.is_none() && !interrupted_agent_retry_safe(execution)
                                })
                                .unwrap_or(&execution.id)
                        && authority["plan_revision_id"] == plan
                        && authority["node_id"] == execution.node_id
                        && authority["input_digest"] == execution.input_digest
                        && authority["contract_digest"] == contract
                        && checkpoint["data"]["view"] == json!(view)
                        && workspace_continuation::checkpoint_within_scope(&checkpoint["data"]),
                    "原工作区记录与本次重试不匹配",
                )?;
                match EngCommit(commit)
                    .require_interrupted_workspace_state(&view, &checkpoint["data"]["state"])
                {
                    Ok(()) => return Ok(()),
                    Err(error)
                        if (resumed.is_some() || execution.retry_of.is_some())
                            && matches!(
                                error.code.as_str(),
                                "blocked" | "workspace_recovery_required" | "git" | "not_found"
                            ) => {}
                    Err(error) => return Err(error),
                }
            }
            let services = engineering_services(commit.engine);
            if let Err(error) = services
                .git
                .validate_workspace(&view.context, &view.revision)
            {
                // Restoration is only performed on the authorized dispatch,
                // never for readiness reads, rework or an automatic retry.
                let Some(previous) = &execution.retry_of else {
                    return Err(error);
                };
                let job = one(
                    commit.engine.store.as_ref(),
                    "workflow_reconciliation_latest",
                    previous,
                )?;
                commit.witness([version(&job)])?;
                let requested = job.value.as_ref().is_some_and(|row| {
                    let data = &row["data"];
                    data["retry_requested"] == true
                        && data["actor"]["kind"] == "human"
                        && data["issuer"] == "kernel_reconciliation"
                        && data["instance_id"] == resources.record.id
                        && data["retry_execution_id"] == execution.id
                        && data["status"] == "retry_ready"
                });
                if !requested
                    || commit.method != "workflow.step.dispatch"
                    || view.context.source.owner != resources.instance.owner_id
                    || trial_workspaces::trial_id(&view.context.source).is_some()
                {
                    return Err(error);
                }
                let writers = one(
                    commit.engine.store.as_ref(),
                    "conversation_writers",
                    &view.context.project,
                )?;
                commit.witness([version(&writers)])?;
                if !writers
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|writers| {
                        writers
                            .iter()
                            .all(|writer| writer["workspace_path"] != view.context.source.worktree)
                    })
                {
                    return Err(err("retry_writer_active", "正在等待工作区写入结束"));
                }
                services.git.restore_retry_workspace(
                    &view.context,
                    &view.revision,
                    &execution.id,
                )?;
            }
        }
        Ok(())
    }

    fn on_turn_completed_checkpoint(
        &self,
        engine: &Engine,
        session: &Session,
        turn_id: &str,
    ) -> Result<Option<(ConfigurationRecord, ReadSet)>> {
        Eng(engine).workspace_turn_checkpoint(session, turn_id)
    }

    fn checkpoint_within_scope(&self, checkpoint_data: &Value) -> bool {
        workspace_continuation::checkpoint_within_scope(checkpoint_data)
    }

    fn preserve_interrupted_workspace(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        session: &Session,
        turn_id: &str,
    ) -> Result<Option<Id>> {
        EngCommit(commit)
            .preserve_interrupted_workspace(resources, session, turn_id)
            .map(Some)
    }

    fn prepare_output_repair_successor(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
    ) -> Result<()> {
        EngCommit(commit).prepare_output_repair_successor(resources, next)
    }

    fn record_output_repair_wait(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        previous_turn: &str,
        old_finish: u64,
        submitted: u64,
    ) -> Result<()> {
        EngCommit(commit).record_output_repair_wait(resources, previous_turn, old_finish, submitted)
    }

    fn unapplied_conversation_start(
        &self,
        engine: &Engine,
        turn_id: &str,
    ) -> Result<Option<(Error, Id, ReadSet)>> {
        Eng(engine).unapplied_conversation_start(turn_id)
    }

    fn workspace_recovery_source(
        &self,
        engine: &Engine,
        execution: &StepExecution,
    ) -> Result<Option<(Id, Id)>> {
        Eng(engine).workspace_recovery_source(execution)
    }

    fn recover_workspace_continuation(
        &self,
        engine: &Engine,
        command: &Command,
        fingerprint: &str,
        context: &InvocationContext,
        authority: Option<&WorkspaceRecoveryAuthority<'_>>,
    ) -> Result<Option<Value>> {
        Eng(engine)
            .recover_workspace_continuation(command, fingerprint, context, authority)
            .map(Some)
    }

    fn augment_controller_recovery_guidance(&self, snapshot: &mut Value, steps: &[Value]) {
        platform_plan::augment_controller_recovery_guidance(snapshot, steps);
    }

    fn validate_step_output_interfaces(&self, interfaces: &Value) -> Result<()> {
        TestInterface::parse_list(interfaces).map(|_| ())
    }

    fn execute_query(
        &self,
        engine: &Engine,
        method: &str,
        params: &Value,
    ) -> Result<Option<Value>> {
        if method == "query.project_test_configuration" {
            return Ok(Some(json!(discover_project_tests(engine)?)));
        }
        if method == "query.repository" {
            return repository_runtime::RepositoryRuntime(engine)
                .query_repository(params)
                .map(Some);
        }
        Ok(None)
    }

    fn resolve_provided_input(
        &self,
        engine: &Engine,
        source: &str,
        project_configuration: &Value,
    ) -> Result<Option<Value>> {
        if source != "verification_configuration" {
            return Ok(None);
        }
        let tests = project_configuration
            .get("extension_configurations")
            .and_then(|map| map.get("test_configuration"))
            .filter(|v| !v.is_null())
            .or_else(|| {
                project_configuration
                    .get("test_configuration")
                    .filter(|v| !v.is_null())
            })
            .cloned()
            .map_or_else(
                || {
                    let found = discover_project_tests(engine)?;
                    Ok(json!(found.configuration))
                },
                Ok,
            )?;
        serde_json::from_value::<VerificationConfiguration>(tests.clone())
            .map_err(|e| err("invalid_params", e.to_string()))?
            .validate()?;
        Ok(Some(tests))
    }

    fn authorize_project_selection(
        &self,
        _source: &str,
        _value: &mut Value,
        _command: &Command,
        _authority: Option<&InvocationContext>,
    ) -> Result<()> {
        Ok(())
    }

    fn validate_provided_input(&self, source: &str, value: &Value) -> Result<()> {
        if source == "verification_configuration" {
            serde_json::from_value::<VerificationConfiguration>(value.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?
                .validate()?;
        }
        Ok(())
    }

    fn prepare_discussion_workspace_view(
        &self,
        engine: &Engine,
        session: &Session,
    ) -> Result<Option<(Value, ReadSet)>> {
        Eng(engine).prepare_discussion_workspace_view(session)
    }

    fn prepare_formal_workspace_view(
        &self,
        engine: &Engine,
        instance: &ConfiguredWorkflowInstance,
        execution: &StepExecution,
        step: &StepDefinition,
    ) -> Result<Option<(Value, ReadSet)>> {
        Eng(engine).prepare_formal_workspace_view(instance, execution, step)
    }

    fn build_workspace_lease(
        &self,
        _engine: &Engine,
        view: &Value,
        operation_id: &str,
        session_id: &str,
        exclusive_write: bool,
    ) -> Result<Option<devdesk_core::ports::FrozenResourceLease>> {
        Eng::build_workspace_lease(view, operation_id, session_id, exclusive_write)
    }

    fn workspace_view_path(&self, view: &Value) -> Option<String> {
        Eng::workspace_view_path(view)
    }

    fn read_execution_publication_progress(
        &self,
        engine: &Engine,
        project: &str,
        root: &str,
        execution: &StepExecution,
    ) -> Result<Option<Value>> {
        let Some(id) = &execution.tool_call_id else {
            return Ok(None);
        };
        let source = one(engine.store.as_ref(), "governance", id)?;
        let Some(raw) = source.value else {
            return Ok(None);
        };
        let call = ConfigurationRecord::from_storage(raw)?;
        if call.r#type == "platform_call" && call.data["handler"] == "git.delivery.checks" {
            // Kept in the memory of the adapter, so only the current Host can say it.
            let waiting = (call.data["status"] == "running"
                && call.scope.project_id() == Some(project)
                && call.data["root_instance_id"] == root)
                .then(|| {
                    Eng(engine)
                        .pull_requests()?
                        .remote_checks_progress(&call.id)
                })
                .flatten();
            return Ok(waiting.map(|view| json!({"call_id":id,"kind":"remote_ci","waiting":view})));
        }
        if call.r#type != "platform_call"
            || !call.data["handler"]
                .as_str()
                .and_then(devdesk_core::handler_semantics)
                .is_some_and(|s| s.reconciliation == ReconciliationKind::RemotePublish)
        {
            return Ok(None);
        }
        let data = &call.data;
        require(
            call.scope.project_id() == Some(project)
                && data["issuer"] == "kernel_platform"
                && data["root_instance_id"] == root
                && data["request"]["execution_id"] == execution.id
                && data["request"]["instance_id"] == execution.workflow_instance_id
                && data["request"]["project_id"] == project,
            "原发布进度跨执行或根",
        )?;
        let Some(effect) = data["effect_id"].as_str() else {
            return Ok(None);
        };
        let stage = format!("platform-publish-stage:{effect}:pull_request");
        let grant = one(engine.store.as_ref(), "governance", &stage)?;
        let Some(raw) = grant.value else {
            return Ok(None);
        };
        let grant = ConfigurationRecord::from_storage(raw)?;
        require(
            grant.r#type == "platform_publish_stage"
                && grant.immutable
                && grant.scope.project_id() == Some(project)
                && grant.definition_id == effect
                && grant.data["issuer"] == "kernel_platform",
            "原发布阶段身份不符",
        )?;
        let request: ChangeRequestParams =
            serde_json::from_value(grant.data["action"]["PublishChange"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        let observation = one(
            engine.store.as_ref(),
            "platform_observation_head",
            &json!([stage, "result"]).to_string(),
        )?;
        let Some(raw) = observation.value else {
            return Ok(None);
        };
        let row = ConfigurationRecord::from_storage(raw)?;
        require(
            row.r#type == "platform_effect_observation"
                && row.immutable
                && row.scope.project_id() == Some(project)
                && row.definition_id == stage
                && row.data["effect_id"] == stage
                && row.data["phase"] == "result"
                && row.data["issuer"] == "kernel_platform",
            "原发布观察身份不符",
        )?;
        let Some(value) = row.data["result"].get("Ok") else {
            return Ok(None);
        };
        let receipt: ChangeRequestReceipt =
            serde_json::from_value(value.clone()).map_err(|e| err("storage", e.to_string()))?;
        require(
            receipt.head == data["request"]["arguments"]["candidate"]["revision"]
                && receipt.repository == request.repository
                && receipt.head == request.candidate
                && receipt.base_branch == request.base_branch
                && receipt.head_branch == request.head_branch
                && receipt.marker == request.marker()
                && request.project == project,
            "原发布观察改变候选",
        )?;
        Ok(Some(
            json!({"call_id":id,"effect_id":effect,"status":data["status"],"candidate":receipt.head,"creation_receipt":receipt,"observation_id":row.id,"observed_at":row.created_at,"advisory":true,"next":"External merge requires a separate authorized action; this creation observation is not a current remote-state read or a completion receipt."}),
        ))
    }

    fn validate_project_state(
        &self,
        before: &devdesk_domain::ProjectState,
        after: &devdesk_domain::ProjectState,
    ) -> Result<()> {
        validate_repositories(before, after)
    }

    fn validate_project_update(
        &self,
        engine: &Engine,
        before: &devdesk_domain::Project,
        after: &devdesk_domain::Project,
    ) -> Result<ReadSet> {
        let binding = repository_ledger::project_status(engine.store.as_ref(), &before.id)?;
        if binding
            .value
            .as_ref()
            .is_some_and(|v| v["resource_exists"] == true)
        {
            require(
                after.workspace == before.workspace
                    && json!(after.workspace_definition) == json!(before.workspace_definition),
                "已有仓库工作副本的项目不能原地切换绑定",
            )?;
        }
        ReadSet::new(vec![version(&binding)])
    }

    fn source_release_binding(
        &self,
        project: &devdesk_domain::Project,
        profile: &Value,
    ) -> Result<Option<[String; 2]>> {
        let Some(connection) = project.connection.as_ref() else {
            return Ok(None);
        };
        let Ok((repository, branch)) = git_connection(connection) else {
            return Ok(None);
        };
        require(
            profile.as_object().is_some_and(|fields| fields.len() == 4)
                && profile["project_id"] == project.id
                && profile["repository"] == repository
                && profile["branch"] == branch
                && !matches!(branch.as_str(), "main" | "master")
                && project
                    .workspace_definition
                    .as_ref()
                    .is_none_or(|workspace| {
                        workspace.repository == repository && workspace.mainline == branch
                    }),
            "源码发布授权必须与当前项目、仓库和独立目标分支一致",
        )?;
        Ok(Some([repository, branch]))
    }

    fn on_project_connected(
        &self,
        engine: &Engine,
        project_id: &str,
        connection: &Value,
    ) -> Result<()> {
        if git_connection(connection).is_err() {
            return Ok(());
        }
        let state = repository_ledger::project_status(engine.store.as_ref(), project_id)?;
        if state
            .value
            .as_ref()
            .is_some_and(|row| row["connection_exists"] == false)
        {
            engine.execute(
                "repository.connect",
                Command {
                    command_id: format!("domain-project-connect:{project_id}"),
                    target: Some(project_id.into()),
                    expected_revision: Some(engine.store.project_metadata()?.revision),
                    payload: connection.clone(),
                },
            )?;
        } else if let Some(requested) = connection.get("branch_namespace") {
            let saved = repository_ledger::read_key(
                engine.store.as_ref(),
                repository_ledger::ledger_key(
                    "extension_op_by_dedup",
                    project_id,
                    repository_ledger::CONNECTION_DEDUP,
                ),
            )?;
            require(
                saved
                    .value
                    .is_some_and(|v| v["action"]["branch_namespace"] == *requested),
                "已绑定的项目分支命名空间不同，不能复用",
            )?;
        }
        Ok(())
    }

    fn provided_configuration_slots(&self) -> &'static [(&'static str, &'static str)] {
        &[("test_configuration", "verification_configuration")]
    }

    fn derive_platform_operations(
        &self,
        store: &dyn devdesk_core::ProjectStore,
        request: &PlatformToolRequest,
    ) -> Result<BTreeMap<String, Id>> {
        let mut ops = BTreeMap::new();
        ops.insert(
            "base".into(),
            stable_object_id(store, &request.execution_id, "publish-base")?,
        );
        ops.insert(
            "candidate".into(),
            stable_object_id(store, &request.execution_id, "publish-candidate")?,
        );
        ops.insert(
            "pull_request".into(),
            stable_object_id(store, &request.execution_id, "publish-pr")?,
        );
        Ok(ops)
    }

    fn workflow_delivery_summary(
        &self,
        store: &dyn devdesk_core::ProjectStore,
        project: &str,
        instance_id: &str,
    ) -> Result<Option<Value>> {
        let key = format!("workflow-delivery:{instance_id}");
        let snap = one(store, "governance", &key)?;
        let Some(raw) = snap.value else {
            return Ok(None);
        };
        let row = ConfigurationRecord::from_storage(raw)?;
        if row.r#type != "workflow_delivery"
            || row.scope.project_id() != Some(project)
            || row.id != key
            || row.definition_id != instance_id
        {
            return Ok(None);
        }
        let publication = &row.data["publication"];
        let Ok(published) = serde_json::from_value::<DeliveryPublication>(publication.clone())
        else {
            return Ok(None);
        };
        let pr = &published.pull_request;
        let expected = if pr.head_branch == published.source_branch {
            &published.source_revision
        } else {
            &published.revision
        };
        if pr.marker != format!("<!-- devdesk:project={project}:merge={instance_id} -->")
            || &pr.head != expected
            || pr.base != published.target_revision
            || pr.number == 0
            || pr.merged
        {
            return Ok(None);
        }
        // A remote observation may still be awaiting reconciliation. Only the
        // committed completion binds the PR, merge commit and local sync.
        let completion = &row.data["completion"];
        let merged = !completion.is_null();
        if row.data["synchronized"] != merged {
            return Ok(None);
        }
        if merged {
            let Ok(receipt) =
                serde_json::from_value::<ChangeRequestReceipt>(completion["pull_request"].clone())
            else {
                return Ok(None);
            };
            if completion["publication"] != *publication
                || !receipt.merged
                || receipt.number != pr.number
                || receipt.repository != pr.repository
                || receipt.head != pr.head
                || receipt.base != pr.base
                || receipt.head_branch != pr.head_branch
                || receipt.base_branch != pr.base_branch
                || receipt.marker != pr.marker
                || receipt
                    .merge_commit
                    .as_deref()
                    .is_none_or(|sha| sha.is_empty() || completion["revision"] != sha)
                || completion["synchronized"] != true
                || completion["sync"]["synchronized"] != true
                || completion["sync"]["revision"] != completion["revision"]
            {
                return Ok(None);
            }
        }
        Ok(Some(json!({
            "instance_id":instance_id, "owner_id":published.owner_id,
            "source_branch":published.source_branch,"head_branch":pr.head_branch,
            "pull_request_url":pr.url, "pull_request_number":pr.number,
            "source_revision":published.source_revision, "target_revision":published.target_revision,
            "candidate_revision":published.revision, "merged_revision":completion["revision"],
            "merged":merged, "synchronized":merged,
        })))
    }
}

static REGISTERED: OnceLock<()> = OnceLock::new();

/// Registers the engineering extension groups, their configuration bundle, and
/// engine-level repository runtime with `devdesk-core` (idempotent).
pub fn register() {
    REGISTERED.get_or_init(|| {
        for descriptor in descriptors() {
            let reference = descriptor.reference();
            if devdesk_core::extensions::extension_group(&reference).is_none() {
                devdesk_core::register_extension(descriptor)
                    .expect("engineering extension descriptors must register cleanly");
            }
        }
        if let Ok(bundle) = configuration_bundle() {
            devdesk_core::register_extension_bundle(bundle.clone());
        }
        devdesk_core::rpc_contracts::register_extension_contracts(include_str!(
            "rpc_contracts.json"
        ));
        devdesk_core::register_engine_extension(Arc::new(EngineeringEngineExtension));
    });
}

/// Interprets an opaque project connection payload for packages requiring `engineering.git/1`.
pub fn git_connection(connection: &Value) -> Result<(String, String)> {
    let field = |name: &str, missing: &str| {
        connection[name]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| err("domain_contract", missing))
    };
    let mainline = field("mainline", "连接缺少目标分支")?;
    DeliveryBranch::namespace_for(connection, &mainline)?;
    Ok((field("repository", "连接缺少仓库")?, mainline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_release_checks_the_live_connection_and_workspace() {
        let mut project = devdesk_domain::Project {
            id: "p".into(),
            title: "Delivery".into(),
            workspace: "repo".into(),
            workspace_definition: None,
            execution_mode: "local".into(),
            concurrency: 1,
            revision: 1,
            connection: Some(json!({"repository":"owner/repo","mainline":"staging/a"})),
        };
        let grant = json!({"repository":"owner/repo","branch":"staging/a","project_id":"p","signature":"proof"});
        let binding = |p: &devdesk_domain::Project, g: &Value| {
            EngineeringEngineExtension.source_release_binding(p, g)
        };
        assert_eq!(
            binding(&project, &grant).unwrap().unwrap(),
            ["owner/repo", "staging/a"]
        );
        for (key, value) in [
            ("project_id", "other"),
            ("repository", "other/repo"),
            ("branch", "staging/b"),
            ("alias", "staging/a"),
        ] {
            let mut changed = grant.clone();
            changed[key] = json!(value);
            assert!(binding(&project, &changed).is_err());
        }
        project.workspace_definition = Some(devdesk_domain::Workspace {
            repository: "owner/repo".into(),
            path: "repo".into(),
            mainline: "staging/b".into(),
        });
        assert!(binding(&project, &grant).is_err());
        project.workspace_definition = None;
        for denied in ["main", "master"] {
            let mut changed = grant.clone();
            changed["branch"] = json!(denied);
            project.connection.as_mut().unwrap()["mainline"] = json!(denied);
            assert!(binding(&project, &changed).is_err());
        }
    }

    #[test]
    fn the_declared_evidence_roles_resolve_in_the_shipped_delivery_workflow() {
        use devdesk_core::EvidencePurpose::*;
        let shipped = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/software-development/catalog"
        );
        let read = |file: &str| -> Value {
            let text = std::fs::read_to_string(format!("{shipped}/{file}")).unwrap();
            serde_json::from_str(&text).unwrap()
        };
        let defaults = read("defaults.json");
        let (_, revision) = defaults["workflow_ref"]
            .as_str()
            .and_then(|name| name.rsplit_once(':'))
            .unwrap();
        let catalog = read(&format!(
            "workflows/builtin-workflow-feature-development-v{revision}.json"
        ));
        let evidence = catalog["data"]["operation_evidence"].as_object().unwrap();
        let extension = EngineeringEngineExtension;
        for purpose in [
            CandidateCheck,
            CandidateAdvisory,
            Publication,
            PostPublicationCheck,
            Review,
        ] {
            let role = extension
                .evidence_role(purpose)
                .expect("the extension names a role for every purpose the kernel asks about");
            assert!(
                evidence
                    .values()
                    .any(|binding| binding["sources"].get(role).is_some()),
                "{purpose:?} is played by `{role}`, which the workflow must declare"
            );
        }
    }

    #[test]
    fn engineering_descriptors_register_and_protect_git_only_when_enabled() {
        let mut registry = devdesk_core::kernel_registry();
        assert!(!registry.handler_known("github.repository.prepare"));
        assert!(!registry.handler_known("git.publish"));
        assert!(!registry.handler_known("tests.run"));
        for descriptor in descriptors() {
            registry.register_extension(descriptor).unwrap();
        }
        assert!(registry.handler_known("github.repository.prepare"));
        assert!(registry.handler_known("git.publish"));
        assert!(registry.handler_known("tests.run"));
        assert_eq!(
            registry
                .protected_workspace_paths(&[".codex", ".agents"], Some(&["engineering.git/1"])),
            vec![".git", ".codex", ".agents"]
        );
        assert_eq!(
            registry.protected_workspace_paths(&[".codex", ".agents"], Some(&[])),
            vec![".codex", ".agents"]
        );
    }

    #[test]
    fn process_registration_is_idempotent() {
        register();
        register();
        assert!(devdesk_core::handler_known("workspace.snapshot"));
        assert!(devdesk_core::handler_known("tests.run"));
    }
}

/// A reworked step reads the sealed workspace of its earlier attempt. That
/// snapshot carries the full diff twice when the scope diff equals it; keep
/// one copy so the task stays within the prompt limit.
fn drop_repeated_scope_diff(input: &mut Value) {
    const MARKER: &str = "(identical to changes.diff)";
    let Some(inputs) = input.get_mut("inputs").and_then(Value::as_object_mut) else {
        return;
    };
    for value in inputs.values_mut() {
        let same = matches!(
            (value["changes"]["diff"].as_str(), value["scope_changes"]["diff"].as_str()),
            (Some(full), Some(scope)) if full == scope && full.len() > 1024
        );
        if same {
            value["scope_changes"]["diff"] = json!(MARKER);
        }
    }
}

#[cfg(test)]
mod prompt_diff_tests {
    use super::*;

    #[test]
    fn a_repeated_scope_diff_is_kept_once() {
        let diff = "x".repeat(4096);
        let mut input = json!({"inputs": {
            "workspace": {"changes": {"diff": diff}, "scope_changes": {"diff": diff, "base_revision": "b"}},
            "other": {"changes": {"diff": "a"}, "scope_changes": {"diff": "b"}},
            "plain": "text"
        }});
        drop_repeated_scope_diff(&mut input);
        assert_eq!(input["inputs"]["workspace"]["changes"]["diff"], json!(diff));
        assert_eq!(
            input["inputs"]["workspace"]["scope_changes"]["diff"],
            "(identical to changes.diff)"
        );
        assert_eq!(
            input["inputs"]["workspace"]["scope_changes"]["base_revision"],
            "b"
        );
        // Different or small diffs stay untouched.
        assert_eq!(input["inputs"]["other"]["scope_changes"]["diff"], "b");
    }
}
