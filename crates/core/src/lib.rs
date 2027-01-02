//! Application use cases and ports. Adapters cannot advance domain state.
#![forbid(unsafe_code)]
pub mod service_binding;
pub mod service_runtime;
pub mod service_transactions;
pub use agent_context::context_tool_definition;
#[path = "application/invocation.rs"]
mod invocation;
pub use invocation::{InvocationContext, Membership, ProjectGrant, ProjectRole, same_operator};
#[path = "configuration/catalog/catalog_sync.rs"]
mod catalog_sync;
pub use devdesk_spi::concurrency;
#[path = "configuration/catalog/configuration_catalog.rs"]
mod configuration_catalog;
#[path = "configuration/catalog/configuration_publication.rs"]
mod configuration_publication;
pub use configuration_publication::{
    ConfigurationPublication, configuration_transfer_witness, prepare_configuration_publication,
    validate_domain_configuration, with_ephemeral_domain_sources,
};
#[path = "configuration/runtime/credential_updates.rs"]
pub mod credential_updates;
/// Domain Protocol negotiation. `Capabilities::current()` reads the SPI registry directly, so
/// call [`handler_registry::ensure_kernel`] (an `Engine` or the factory bundle does) first.
pub use devdesk_spi::domain_protocol;
#[path = "integration/effect_reconciliation.rs"]
pub mod effect_reconciliation;
#[path = "entity/experience_directory.rs"]
pub mod experience_directory;
#[path = "extension_spi/extensions.rs"]
pub mod extensions;
#[path = "integration/integration_operations.rs"]
pub mod integration_operations;
#[path = "entity/lesson_records.rs"]
pub mod lesson_records;
#[path = "entity/project_creation.rs"]
pub mod project_creation;
#[path = "entity/project_reservation.rs"]
pub mod project_reservation;
#[path = "session/provider_tools.rs"]
mod provider_tools;
pub use provider_tools::{ConversationRuntimeFacts, ProviderTurn};
#[path = "session/conversation/conversation_captures.rs"]
mod conversation_captures;
#[path = "session/conversation/conversation_controls.rs"]
mod conversation_controls;
#[path = "session/conversation/conversation_observations.rs"]
mod conversation_observations;
#[path = "session/conversation/conversation_start.rs"]
mod conversation_start;
#[path = "session/conversation/conversation_submission.rs"]
mod conversation_submission;
#[path = "session/conversation/conversation_workers.rs"]
mod conversation_workers;
#[path = "session/conversation/rules.rs"]
mod discussion_rules;
pub use discussion_rules::discussion_permission_lock;
#[path = "session/context_observations.rs"]
mod context_observations;
#[path = "runtime/in_flight.rs"]
mod in_flight;
#[path = "session/interaction_delivery.rs"]
mod interaction_delivery;
#[path = "workflow/controller/manager_publication.rs"]
mod manager_publication;
#[path = "entity/material_commands.rs"]
mod material_commands;
#[path = "entity/materials.rs"]
mod materials;
#[path = "session/native_context_calls.rs"]
mod native_context_calls;
#[path = "entity/proposal_commands.rs"]
mod proposal_commands;
#[path = "runtime/provider_gate.rs"]
mod provider_gate;
pub use provider_gate::ProviderGate;
#[path = "runtime/runtime_callbacks.rs"]
mod runtime_callbacks;
#[path = "entity/sealed_commands.rs"]
mod sealed_commands;
#[path = "session/session_commands.rs"]
mod session_commands;
#[path = "entity/work_owners.rs"]
mod work_owners;
#[path = "workflow/delegation/mod.rs"]
pub mod workflow_delegation;
#[path = "entity/workspace_commands.rs"]
mod workspace_commands;
pub use conversation_captures::ConversationCaptureFacts;
pub use conversation_start::{ConversationAuthority, ConversationStartSource};
pub use native_context_calls::ContextCallFacts;
#[path = "entity/read_models.rs"]
pub mod read_models;
pub use devdesk_spi::{peer_transport, rpc_contracts};
#[path = "configuration/runtime/runtime_registry.rs"]
pub mod runtime_registry;
#[path = "configuration/runtime/settings.rs"]
pub mod settings;
#[path = "integration/tool_calls.rs"]
pub mod tool_calls;
#[path = "integration/tool_creation.rs"]
mod tool_creation;
pub use configuration_catalog::*;
pub use tool_creation::PreparedConfiguredTool;
#[path = "configuration/catalog/configuration_queries.rs"]
mod configuration_queries;
pub use configuration_queries::{
    configuration_index, configuration_records, configuration_reference_usages,
    configuration_selection_record, configuration_summary, project_configuration_context,
    summarize_configuration_result,
};
#[path = "configuration/policy/default_permissions.rs"]
mod default_permissions;
#[path = "platform/resource_receipts.rs"]
mod resource_receipts;
#[path = "session/session_assembly.rs"]
mod session_assembly;
pub use default_permissions::{extension_sandbox_permissions, template_permission_defaults};
#[path = "configuration/catalog/builtin_defaults.rs"]
mod builtin_defaults;
pub use builtin_defaults::resolve_configuration_defaults;
#[path = "configuration/adoption/configuration.rs"]
mod configuration;
#[path = "configuration/adoption/configuration_changes.rs"]
mod configuration_changes;
#[path = "configuration/adoption/configuration_transfers.rs"]
mod configuration_transfers;
pub use configuration_changes::{
    ConfigurationChangeSet, ConfigurationDiagnostic, ConfigurationOperation,
    check_configuration_retirements, configuration_fingerprint, configuration_identity_usage,
    configuration_usage,
};
#[path = "session/agent_output.rs"]
mod agent_output;
#[path = "workflow/execution/configured_runtime.rs"]
mod configured_runtime;
#[path = "workflow/execution/configured_workflows.rs"]
mod configured_workflows;
#[path = "workflow/controller/controller_event_ledger.rs"]
mod controller_event_ledger;
#[cfg(test)]
#[path = "workflow/controller/controller_event_tests.rs"]
mod controller_event_tests;
#[path = "workflow/controller/controller_events.rs"]
mod controller_events;
#[path = "workflow/controller/controller_interaction_reads.rs"]
mod controller_interaction_reads;
#[path = "workflow/controller/controller_interactions.rs"]
mod controller_interactions;
#[path = "workflow/controller/controller_messages.rs"]
mod controller_messages;
#[path = "workflow/controller/controller_progress.rs"]
mod controller_progress;
#[path = "workflow/controller/controller_updates.rs"]
mod controller_updates;
pub use controller_updates::{host_started, set_host_build};
#[path = "workflow/controller/controllers.rs"]
mod controllers;
#[path = "workflow/controller/possible_action_delegations.rs"]
mod possible_action_delegations;
#[path = "workflow/controller/possible_action_steps.rs"]
mod possible_action_steps;
#[path = "workflow/controller/possible_actions.rs"]
mod possible_actions;
pub use controller_events::append_workflow_events;
#[path = "workflow/controller/manager_workspace.rs"]
mod manager_workspace;
pub use manager_workspace::{render_project_artifact, render_project_record};
#[path = "configuration/policy/spec_lint.rs"]
mod spec_lint;
pub use manager_workspace::{ManagerServices, manager_tools, read_project_knowledge};
#[path = "platform/command_observations.rs"]
mod command_observations;
#[path = "workflow/controller/controller_calls.rs"]
mod controller_calls;
#[path = "workflow/controller/controller_lifecycle.rs"]
mod controller_lifecycle;
#[path = "workflow/controller/controller_runtime.rs"]
mod controller_runtime;
#[path = "platform/draft_edits.rs"]
mod draft_edits;
#[cfg(test)]
#[path = "entity/human_governance.rs"]
mod human_governance;
#[path = "workflow/controller/orchestration.rs"]
mod orchestration;
#[path = "platform/platform_facts.rs"]
mod platform_facts;
#[path = "platform/platform_observations.rs"]
mod platform_observations;
#[path = "platform/platform_preflight.rs"]
mod platform_preflight;
#[path = "platform/platform_preparation.rs"]
mod platform_preparation;
#[path = "platform/platform_reads.rs"]
mod platform_reads;
#[path = "platform/workflow_lint.rs"]
mod workflow_lint;
pub use workflow_lint::workflow_lint_schema;
#[path = "workflow/execution/driver_index.rs"]
mod driver_index;
#[path = "workflow/execution/platform_acceptance.rs"]
mod platform_acceptance;
#[path = "platform/platform_reconciliation.rs"]
mod platform_reconciliation;
#[path = "platform/platform_replies.rs"]
mod platform_replies;
#[path = "platform/platform_runtime.rs"]
mod platform_runtime;
#[path = "platform/platform_tools.rs"]
mod platform_tools;
#[path = "configuration/adoption/project_standards.rs"]
mod project_standards;
#[path = "configuration/adoption/standards.rs"]
mod standards;
#[path = "workflow/execution/workflow_driving.rs"]
mod workflow_driving;
#[path = "workflow/execution/workflow_segments.rs"]
mod workflow_segments;
pub use agent_context::{agent_context_tools, discussion_handler};
pub use agent_messages::is_agent_message_tool;
pub use controllers::{control_tools, is_control_tool};
pub use standards::{compare_work_standards, work_standard_choices, work_standard_selection};
pub use workflow_readiness::{WorkflowActionEligibility, WorkflowStepActions};
#[path = "workflow/planning/appended_repair.rs"]
mod appended_repair;
#[path = "workflow/planning/carried_decisions.rs"]
mod carried_decisions;
#[path = "workflow/planning/runtime_adoption.rs"]
mod runtime_adoption;
#[path = "workflow/planning/runtime_decisions.rs"]
mod runtime_decisions;
#[path = "workflow/planning/runtime_members.rs"]
mod runtime_members;
#[path = "workflow/planning/runtime_planning.rs"]
mod runtime_planning;
#[path = "workflow/planning/runtime_targets.rs"]
mod runtime_targets;
#[path = "workflow/planning/workflow_change_commit.rs"]
mod workflow_change_commit;
#[path = "workflow/planning/workflow_change_preview.rs"]
mod workflow_change_preview;
#[path = "workflow/planning/workflow_review.rs"]
mod workflow_review;
#[path = "workflow/planning/workflow_rework.rs"]
mod workflow_rework;
pub use configured_runtime::task_input as render_source_task;
pub use configured_runtime::{
    ConfiguredAgentRequest, ConfiguredToolRequest, ConfiguredWorkflowInstance,
};
pub use configured_workflows::{ConfiguredWorkflowPlan, compile_workflow_sources};
#[path = "extension_spi/extension_spi.rs"]
pub mod extension_spi;
pub use extension_spi::{
    EngineExtension, EnginePlatformOutcome, EvidencePurpose, ExtensionContext,
    ExtensionReconcileOutcome, ExtensionToolPlan, ExtensionToolResult, HookDispatcher,
    MaterialAccess, PlatformExtension, PromptFacts, PromptSlot, UPSTREAM_DEFECT_CODE,
    WORKSPACE_HISTORY_MOUNT, WorkspaceHistory, WorkspaceLeaseProvider, WorkspaceRecoveryAuthority,
    authorize_extension_credential, delivery_evidence_step, dispatch_engine_extension_command,
    dispatch_extension_rpc, drive_engine_platform_cleanup, engine_extension_by_id,
    extension_for_group, extension_for_handler, extension_matches_owned_journal,
    extension_owns_rpc, names_upstream_defect, normalize_extension_connection,
    on_extension_entity_purge, on_extension_project_connected, prepare_engine_extensions,
    prepare_extension_authentication, publishes_candidate, register_engine_extension,
    register_extension_bundle, register_platform_extension, register_workspace_lease_provider,
    registered_engine_extensions, registered_extension_bundles, registered_platform_extensions,
    registered_scrubbed_env_vars, registered_text_recognition, require_delivery_evidence_step,
    stop_engine_extensions, tick_engine_extensions, tick_registered_extensions,
    validate_extension_project_state, workspace_lease_provider, workspace_lease_providers,
};
/// Domain-neutral OCC and record primitives exposed for L1 `EngineExtension` crates.
pub mod extension_runtime {
    pub use crate::agent_output::{
        AgentOutput, FormatEdit, agent_output_envelope, remember_linted, resolve_linted_outputs,
    };
    pub use crate::conversation_admission::NativeConversationInput;
    pub use crate::conversation_captures::ConversationCaptureFacts;
    pub use crate::domain_entities::{
        extract as extract_entity, workspace_parent, workspace_target_owner,
    };
    pub use crate::environment::now;
    pub use crate::governance::{record, update_record};
    pub use crate::material_commands::stable_object_id;
    pub use crate::orchestration::read_chunk;
    pub use crate::platform_facts::{
        DomainEvidenceCheck, PlatformAction, PlatformPlan, one, restored,
    };
    pub use crate::platform_reconciliation::reconciliation_business_basis;
    pub use crate::work_owners::WorkOwnerFacts;
    pub use crate::workflow_commits::{WorkflowCommit, WorkflowHeaderFacts};
    pub use crate::workflow_facts::{FactSelection, SelectedWorkflowFacts, public_binding};
    pub use crate::workflow_recovery::interrupted_agent_retry_safe;
    pub use crate::workflow_resources::{WorkflowResources, live_workflow_chain, version};
}
#[path = "extension_spi/kernel_handlers.rs"]
pub mod handler_registry;
pub use devdesk_spi::extension_manifest::{self, BuiltinExtensionManifest};
pub use devdesk_spi::handler_registrations;
pub use handler_registry::{
    CoreInputProvider, ExtensionDescriptor, HandlerContract, HandlerRegistration, PlatformRegistry,
    ReconciliationKind, RegisteredHandler, SideEffect, ToolSemantics,
    core_input_requires_selection, definition_categories, definition_semantics,
    extension_is_privileged, handler_contract, handler_in_category, handler_known,
    handler_semantics, kernel_registry, protected_workspace_paths, provide_core_input,
    register_core_input_provider, register_extension, validate_core_input_selection,
    validate_platform_definition,
};
pub use platform_facts::EvidenceFact;
pub use platform_preparation::PreparedConfiguredPlatform;
pub use platform_tools::{PlatformToolRequest, platform_handlers};
#[path = "application/command_catalog.rs"]
mod command_catalog;
#[path = "configuration/adoption/frozen_views.rs"]
pub mod frozen_views;
#[path = "configuration/adoption/template_reset_jobs.rs"]
pub mod template_reset_jobs;
#[path = "configuration/adoption/templates.rs"]
mod templates;
#[path = "configuration/adoption/tool_selections.rs"]
mod tool_selections;
pub use command_catalog::*;
pub use templates::{ConfigurationBundle, install_configuration_bundle, read_configuration_bundle};
pub use tool_selections::{platform_agent, selected_tools, tool_selected, tool_selection};
#[path = "entity/domain_entities.rs"]
mod domain_entities;
#[path = "entity/entity_batches.rs"]
mod entity_batches;
pub use devdesk_spi::driver_capabilities::{
    DriverCapabilities, driver_capabilities, driver_supports, install_driver_capabilities,
};
pub use domain_entities::{
    DomainOutputBinding, DomainRelation, DomainWorkflowBinding, EntityFilter, EntityIndexFilter,
    EntityQuery, EntityScope, EntitySearch, EntitySelection, handler_entities,
    handler_entities_for, index_entries,
};
pub use entity_batches::{EntityBatch, EntityWrite, entity_batch_receipt};
#[path = "application/environment.rs"]
mod environment;
pub use configuration::{
    project_configuration_references, retired as configuration_retired,
    visible as configuration_visible,
};
use environment::now;
pub use environment::{id, with_application_environment};
pub use templates::{
    builtin_sources, copy_template_catalog, current_template_defaults,
    domain_owned_global_record_ids, initialize_template_catalog, register_template_members,
    reset_domain_template_catalog, reset_template_catalog, restore_template_catalog,
    template_bundle_info, template_catalog_counts, template_catalog_has_custom_history,
    template_catalog_pristine, template_factory_counts, template_hard_reset_generation,
    update_factory_catalog,
};
#[path = "session/conversation/conversation_runtime.rs"]
mod conversation_runtime;
#[path = "session/conversation/conversations.rs"]
mod conversations;
#[path = "integration/integrations.rs"]
mod integrations;
pub use integrations::{
    freeze_discussion_integrations, freeze_integrations, integration_deletion_targets,
};
#[path = "session/agent_context.rs"]
mod agent_context;
#[path = "session/agent_messages.rs"]
mod agent_messages;
pub use orchestration::read_workflow_outputs;
#[path = "entity/governance.rs"]
mod governance;
#[path = "session/live_runs.rs"]
mod live_runs;
#[path = "configuration/policy/permission_resources.rs"]
mod permission_resources;
pub use permission_resources::{
    apply_permission_bindings, insert_permission_profiles, permission_profile_export,
};
#[path = "configuration/policy/permission_switch.rs"]
mod permission_switch;
pub use permission_switch::permission_switch_id;
#[path = "workflow/approval/mod.rs"]
mod approval;
#[path = "workflow/planning/auto_planning.rs"]
mod auto_planning;
#[path = "runtime/bootstrap_recovery.rs"]
mod bootstrap_recovery;
#[path = "workflow/controller/controller_definitions.rs"]
mod controller_definitions;
#[path = "session/conversation/conversation_admission.rs"]
mod conversation_admission;
#[path = "workflow/evidence/delivery_rows.rs"]
mod delivery_rows;
#[path = "workflow/execution/dispatch_queue.rs"]
mod dispatch_queue;
#[path = "session/formal_inputs.rs"]
mod formal_inputs;
#[path = "session/formal_sessions.rs"]
mod formal_sessions;
#[path = "workflow/evidence/operation_evidence.rs"]
mod operation_evidence;
#[path = "workflow/planning/plan_scope.rs"]
mod plan_scope;
#[path = "application/ports.rs"]
pub mod ports;
#[path = "workflow/evidence/signed_decisions.rs"]
mod signed_decisions;
#[path = "workflow/evidence/step_sessions.rs"]
mod step_sessions;
#[path = "session/worker_reconciliation.rs"]
mod worker_reconciliation;
#[path = "workflow/workflow_authorization.rs"]
mod workflow_authorization;
#[path = "workflow/execution/workflow_budget.rs"]
mod workflow_budget;
#[path = "workflow/execution/workflow_children.rs"]
mod workflow_children;
#[path = "workflow/evidence/workflow_commits.rs"]
mod workflow_commits;
#[path = "workflow/reads/workflow_control_reads.rs"]
mod workflow_control_reads;
#[path = "workflow/execution/workflow_controls.rs"]
mod workflow_controls;
#[path = "workflow/reads/workflow_detail.rs"]
mod workflow_detail;
#[path = "workflow/execution/workflow_dispatch.rs"]
mod workflow_dispatch;
#[path = "workflow/execution/workflow_evaluation.rs"]
mod workflow_evaluation;
#[path = "workflow/execution/workflow_execution_controls.rs"]
mod workflow_execution_controls;
#[path = "workflow/evidence/workflow_facts.rs"]
mod workflow_facts;
#[path = "workflow/improvement/intake.rs"]
mod workflow_improvement;
#[path = "workflow/evidence/workflow_material_inputs.rs"]
mod workflow_material_inputs;
#[path = "workflow/evidence/workflow_observation_facts.rs"]
mod workflow_observation_facts;
#[path = "workflow/evidence/workflow_outputs.rs"]
mod workflow_outputs;
#[path = "workflow/execution/workflow_readiness.rs"]
mod workflow_readiness;
#[path = "workflow/recovery/mod.rs"]
mod workflow_recovery;
pub use workflow_recovery::{
    DISPATCH_EVIDENCE_TAG, ProviderWaitEntry, REPEAT_ON_START, WORKER_OUT_OF_MEMORY,
    controller_provider_wait, provider_wait_view, step_operation, step_provider_wait,
};
#[path = "workflow/execution/launch_bindings.rs"]
mod launch_bindings;
#[path = "workflow/evidence/workflow_resources.rs"]
mod workflow_resources;
#[path = "workflow/planning/workflow_rules.rs"]
mod workflow_rules;
#[path = "workflow/execution/workflow_runtime.rs"]
mod workflow_runtime;
#[path = "workflow/execution/workflow_start.rs"]
mod workflow_start;
pub use workflow_runtime::{PreparedWorkflowIntent, WorkflowIntentFacts, WorkflowIntentPage};
// Shared domain types and execution ports.
use devdesk_domain::*;
pub use ports::Harness as HarnessPort;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

pub use ports::{
    ArtifactStore, CatalogStore, EntityStore, ExtensionRecord, ExtensionStateStore, ProjectStore,
    ResourceCommitStore, RuntimeQueueStore, WorkflowReadStore,
};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Command {
    pub command_id: String,
    pub target: Option<String>,
    pub expected_revision: Option<u64>,
    #[serde(default)]
    pub payload: Value,
}
pub fn command_fingerprint(method: &str, c: &Command) -> String {
    serde_json::to_string(&(method, &c.target, &c.expected_revision, &c.payload)).unwrap()
}
/// Independent coordinator stages; background occupancy is not a business lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulingStage {
    Controllers,
    Tools,
    Platform,
    Extensions,
    Conversations,
    Workflows,
    PlanChanges,
    Segments,
    Drivers,
}
impl SchedulingStage {
    pub fn name(self) -> &'static str {
        match self {
            Self::Controllers => "controllers",
            Self::Tools => "tools",
            Self::Platform => "platform",
            Self::Extensions => "extensions",
            Self::Conversations => "conversations",
            Self::Workflows => "workflows",
            Self::PlanChanges => "plan_changes",
            Self::Segments => "segments",
            Self::Drivers => "drivers",
        }
    }
    pub const ALL: &'static [Self] = &[
        Self::Conversations,
        Self::Workflows,
        Self::Controllers,
        Self::Tools,
        Self::Platform,
        Self::Extensions,
        Self::PlanChanges,
        Self::Segments,
        Self::Drivers,
    ];
}
pub struct Engine {
    pub(crate) driver_indexes: driver_index::DriverIndexes,
    pub(crate) waiting_changes: workflow_change_commit::WaitingChanges,
    configuration_reset: std::sync::Mutex<()>,
    pub(crate) pending_journals: Arc<runtime_callbacks::PendingJournals>,
    pub(crate) effect_in_flight: Arc<in_flight::InFlight>,
    pub(crate) runtime_callback_cursors:
        crate::runtime_callbacks::RuntimeCursor<std::collections::BTreeMap<String, Id>>,
    pub(crate) experience_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) workflow_intent_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) provider_tool_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) provider_poll_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) unjournaled_provider_polls: provider_tools::BufferedProviderPollQueue,
    pub(crate) unjournaled_context_observations: context_observations::BufferedContextObservations,
    pub(crate) conversation_capture_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    session_schedule: conversation_runtime::SessionSchedule,
    pub(crate) peer_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) context_call_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub(crate) tool_cursor: crate::runtime_callbacks::RuntimeCursor<Option<Id>>,
    pub context_reader: Option<Arc<dyn ports::AgentContextReader>>,
    pub manager_services: Option<ManagerServices>,
    pub configuration_backend: Option<Arc<dyn ports::ConfigurationBackend>>,
    pub tool_executor: Option<Arc<dyn ports::ToolExecutor>>,
    pub domain_reader: Option<Arc<dyn ports::DomainReader>>,
    pub store: Arc<dyn ProjectStore>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub harness: Arc<dyn ports::Harness>,
    pub(crate) provider_gate: Arc<ProviderGate>,
    pub extension_services:
        std::collections::HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>,
}
fn text(v: &Value, k: &str) -> Result<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| err("invalid_params", format!("缺少 {k}")))
}
fn opt(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

fn event(s: &mut ProjectState, target: &str, kind: &str, detail: &str) {
    s.events.push(Event {
        id: s.events.last().map_or(1, |e| e.id + 1),
        target: target.into(),
        kind: kind.into(),
        detail: detail.into(),
        time: now(),
    });
}
fn revision(s: &ProjectState, id: &str) -> Option<u64> {
    s.projects
        .iter()
        .find(|x| x.id == id)
        .map(|x| x.revision)
        .or_else(|| s.contexts.iter().find(|x| x.id == id).map(|x| x.revision))
}
/// Seed shared configuration without creating project or execution facts.
pub fn seed_configuration(s: &mut ProjectState) {
    initialize_template_catalog(s).expect("validated embedded template catalog");
}

impl Engine {
    /// Assemble an engine through the same contracts for all provider implementations.
    pub fn new(
        store: Arc<dyn ProjectStore>,
        artifacts: Arc<dyn ArtifactStore>,
        adapters: ports::ExecutionAdapters,
    ) -> Self {
        // SPI readers that bypass the core accessors (protocol negotiation, for one) must
        // already see the kernel handlers.
        handler_registry::ensure_kernel();
        Self {
            configuration_reset: std::sync::Mutex::new(()),
            driver_indexes: Default::default(),
            runtime_callback_cursors: Default::default(),
            waiting_changes: Default::default(),
            pending_journals: Default::default(),
            effect_in_flight: Default::default(),
            experience_cursor: Default::default(),
            workflow_intent_cursor: Default::default(),
            provider_tool_cursor: Default::default(),
            provider_poll_cursor: Default::default(),
            unjournaled_provider_polls: Default::default(),
            unjournaled_context_observations: Default::default(),
            conversation_capture_cursor: Default::default(),
            session_schedule: Default::default(),
            peer_cursor: Default::default(),
            context_call_cursor: Default::default(),
            tool_cursor: Default::default(),
            context_reader: None,
            manager_services: None,
            configuration_backend: None,
            tool_executor: None,
            domain_reader: None,
            store,
            artifacts,
            harness: adapters.harness,
            provider_gate: adapters.provider_gate,
            extension_services: adapters.extension_services,
        }
    }
    pub fn with_manager_services(mut self, services: ManagerServices) -> Self {
        self.manager_services = Some(services);
        self
    }
    pub fn with_context_reader(mut self, reader: Arc<dyn ports::AgentContextReader>) -> Self {
        self.context_reader = Some(reader);
        self
    }
    pub fn with_configuration_backend(
        mut self,
        backend: Arc<dyn ports::ConfigurationBackend>,
    ) -> Self {
        self.configuration_backend = Some(backend);
        self
    }
    pub fn execute(&self, method: &str, c: Command) -> Result<Value> {
        self.execute_in_context(
            method,
            c,
            &InvocationContext::local_engine(self.store.project_id()),
        )
    }
    /// Trusted coordinator resolves configuration after checking the original request's replay key.
    /// RPC callers cannot provide this override.
    pub fn execute_resolved(
        &self,
        method: &str,
        c: Command,
        original_fingerprint: &str,
    ) -> Result<Value> {
        self.execute_resolved_in_context(
            method,
            c,
            original_fingerprint,
            &InvocationContext::local_engine(self.store.project_id()),
        )
    }
    pub fn execute_resolved_in_context(
        &self,
        method: &str,
        c: Command,
        original_fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            [
                "session.open",
                "permission.bindings.apply",
                "integration.tools.publish",
                "skill.import",
            ]
            .contains(&method),
            "该命令不支持绑定解析",
        )?;
        self.execute_internal(method, c, Some(original_fingerprint), context)
    }
    pub fn execute_in_context(
        &self,
        method: &str,
        c: Command,
        context: &InvocationContext,
    ) -> Result<Value> {
        self.execute_internal(method, c, None, context)
    }
    fn execute_internal(
        &self,
        method: &str,
        c: Command,
        original_fingerprint: Option<&str>,
        context: &InvocationContext,
    ) -> Result<Value> {
        require(
            !matches!(context.actor(), WorkflowActor::Coordinator { .. }),
            "系统事实投影不能调用公开业务写入",
        )?;
        context.authorize_method(method, self.store.project_id().as_deref())?;
        if matches!(
            method,
            "workflow.decision.request" | "workflow.decision.resolve"
        ) && ["operator", "subject_id", "actor", "signer", "grant"]
            .iter()
            .any(|k| c.payload.get(*k).is_some())
        {
            return Err(err("permission_denied", "决定主体只能来自认证上下文"));
        }
        if method == "conversation.confirm_rules" {
            return self.confirm_rules(method, &c, context);
        }
        if let Some(value) = crate::conversation_controls::control(self, method, &c, context)? {
            return Ok(value);
        }
        if let Some(value) = self.reconcile_frozen_platform_read(method, &c, context)? {
            return Ok(value);
        }
        if let Some(value) = crate::tool_calls::control(self.store.as_ref(), method, &c, context)? {
            return Ok(value);
        }
        if method == "project.create" && self.store.project_id().is_some() {
            return crate::project_creation::create(self.store.as_ref(), &c, context)
                .map(|receipt| receipt.result);
        }
        require(!c.command_id.is_empty(), "command_id 不能为空")?;
        let fingerprint = original_fingerprint
            .map(str::to_owned)
            .unwrap_or_else(|| command_fingerprint(method, &c));
        let fingerprint = if matches!(
            method,
            "configuration.change.apply" | "workflow.change.apply"
        ) && c.payload.get("preview_hash").is_some()
        {
            context.review_hash(&fingerprint)
        } else {
            fingerprint
        };
        // Resolve the actor before accepting an idempotent decision receipt.
        let fingerprint = if matches!(
            method,
            "workflow.decision.request"
                | "workflow.decision.resolve"
                | "workflow.step.confirm"
                | "workflow.step.approve"
                | "workflow.step.human_review"
                | "agent.channel.configure"
                | "workflow.improvement.decide"
                | "workflow.improvement.experience"
                | "workflow.improvement.configure"
                | "workflow.improvement.rollback"
                | "workflow.improvement.release"
                | "orchestration.input"
        ) && let Some(operator) = context.operator_identity()
        {
            configuration_hash(&(fingerprint, operator))
        } else {
            fingerprint
        };
        if method == "workflow.improvement.release" {
            return self.observe_platform_release(&c, &fingerprint, context);
        }
        if method == "workflow.improvement.experience" {
            return self.configure_rsi_experience(&c, &fingerprint, context);
        }
        if method == "workflow.improvement.decide" {
            return self.decide_improvement(&c, &fingerprint, context);
        }
        if method == "workflow.improvement.rollback" {
            return self.rollback_improvement(&c, &fingerprint, context);
        }
        if method == "agent.channel.configure" {
            return self.configure_agent_channel(&c, &fingerprint, context);
        }
        if method == "workflow.improvement.configure" {
            return self.configure_workflow_improvement(&c, &fingerprint, context);
        }
        if let Some(result) = self.native_workspace_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) =
            dispatch_engine_extension_command(self, method, &c, &fingerprint, context)?
        {
            return Ok(result);
        }
        if let Some(result) = self.native_controller_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) = self.native_workflow_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) = self.native_material_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) = self.native_proposal_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) =
            self.native_conversation_submission(method, &c, &fingerprint, context)?
        {
            return Ok(result);
        }
        if let Some(result) = self.native_session_command(method, &c, &fingerprint, context)? {
            return Ok(result);
        }
        if let Some(result) =
            self.native_configuration_command(method, &c, &fingerprint, context)?
        {
            return Ok(result);
        }
        Err(err(
            "method_not_found",
            format!("未知或未声明原生资源提交的命令 {method}"),
        ))
    }
    fn apply_command(
        &self,
        method: &str,
        c: &Command,
        s: &mut ProjectState,
        actor: &WorkflowActor,
        authority: Option<&InvocationContext>,
    ) -> Result<Value> {
        if let Some(result) = self.configuration_change_command(method, c, s, actor)? {
            return Ok(result);
        }
        if let Some(result) = self.standard_command(method, c, s)? {
            return Ok(result);
        }
        if let Some(result) = self.configured_workflow_command(method, c, s, authority)? {
            let signed = c
                .target
                .as_deref()
                .filter(|_| method == "project.configuration.update")
                .and_then(|project| crate::runtime_decisions::sign_saved(s, project, actor));
            return Ok(signed.unwrap_or(result));
        }

        if let Some(target) = &c.target
            && let Some(actual) = revision(s, target)
            && c.expected_revision != Some(actual)
            && !(method == "conversation.send" && crate::controllers::authorized_send(s, c))
        {
            return Err(err(
                "revision_conflict",
                format!("当前 revision={actual}，请刷新后重试"),
            ));
        }
        let target = c.target.as_deref().unwrap_or("");
        require(
            s.projects.iter().all(|p| p.execution_mode == "live"),
            "历史项目只读，请创建新项目",
        )?;
        require(c.payload.get("scenario").is_none(), "不再支持模拟场景参数")?;
        if let Some(result) = self.integration_command(method, c, s)? {
            return Ok(result);
        }
        if let Some(result) = self.permission_resource_command(method, c, s)? {
            return Ok(result);
        }
        if let Some(result) = self.governance_command(
            method,
            c,
            s,
            authority.is_some_and(|ctx| ctx.managed_instance),
        )? {
            event(s, target, method, &format!("command_id={}", c.command_id));
            return Ok(result);
        }
        Err(err("method_not_found", format!("未知配置命令 {method}")))
    }
    pub fn extension_context<'a>(&'a self, project_id: Option<&'a str>) -> ExtensionContext<'a> {
        ExtensionContext {
            materials: Some(self),
            store: self.store.as_ref(),
            artifacts: self.artifacts.as_ref(),
            domain_reader: self.domain_reader.as_deref(),
            project_id,
            host_root: None,
        }
    }

    pub fn extension_context_with_host_root<'a>(
        &'a self,
        project_id: Option<&'a str>,
        host_root: &'a std::path::Path,
    ) -> ExtensionContext<'a> {
        ExtensionContext {
            materials: Some(self),
            store: self.store.as_ref(),
            artifacts: self.artifacts.as_ref(),
            domain_reader: self.domain_reader.as_deref(),
            project_id,
            host_root: Some(host_root),
        }
    }

    /// Runs one scheduling tick across all registered L1 platform extensions.
    pub fn tick_extensions(&self) -> Result<bool> {
        let project = self.store.project_id();
        let ctx = self.extension_context(project.as_deref());
        tick_registered_extensions(&ctx)
    }

    /// Runs one scheduling tick with an explicit Host data root.
    pub fn tick_extensions_with_host_root(&self, host_root: &std::path::Path) -> Result<bool> {
        let project = self.store.project_id();
        let ctx = self.extension_context_with_host_root(project.as_deref(), host_root);
        tick_registered_extensions(&ctx)
    }

    /// Dispatches an RPC method to registered L1 platform extensions.
    pub fn dispatch_extension_rpc(&self, method: &str, params: Value) -> Result<Option<Value>> {
        let project = self.store.project_id();
        let ctx = self.extension_context(project.as_deref());
        dispatch_extension_rpc(&ctx, method, params)
    }

    /// Dispatches an RPC method to registered L1 platform extensions with an explicit Host root.
    pub fn dispatch_extension_rpc_with_host_root(
        &self,
        host_root: &std::path::Path,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        let project = self.store.project_id();
        let ctx = self.extension_context_with_host_root(project.as_deref(), host_root);
        dispatch_extension_rpc(&ctx, method, params)
    }

    pub fn runtime_cursor_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.runtime_callback_cursors.lock().get(key).cloned())
    }

    pub fn runtime_cursor_set(&self, key: &str, value: String) -> Result<()> {
        self.runtime_callback_cursors
            .lock()
            .insert(key.to_owned(), value);
        Ok(())
    }

    pub fn runtime_cursor_remove(&self, key: &str) -> Result<()> {
        self.runtime_callback_cursors.lock().remove(key);
        Ok(())
    }

    pub fn set_extension_service<T: Send + Sync + 'static>(&mut self, service: Arc<T>) {
        self.extension_services
            .insert(std::any::TypeId::of::<T>(), service);
    }

    pub fn extension_service<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.extension_services
            .get(&std::any::TypeId::of::<T>())
            .and_then(|s| Arc::clone(s).downcast::<T>().ok())
    }

    /// Runs registered engine-level extension resource preparation (e.g. workspace slots).
    pub fn prepare_extension_resources(&self) -> Result<()> {
        prepare_engine_extensions(self)
    }

    /// Runs registered engine-level extension background resource stages.
    pub fn tick_extension_resources(&self) -> Result<()> {
        tick_engine_extensions(self)?;
        self.tick_extensions()?;
        Ok(())
    }

    pub fn run_scheduling_stage(
        &self,
        stage: SchedulingStage,
        allowance: usize,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if should_stop() {
            return Ok(());
        }
        let result = match stage {
            SchedulingStage::Controllers => self.drive_controllers(),
            SchedulingStage::Tools => self.drive_tool_calls(),
            SchedulingStage::Platform => self.drive_platform_tools(),
            SchedulingStage::Extensions => self.tick_extension_resources(),
            SchedulingStage::Conversations => {
                self.tick_conversations_with_stop(allowance, should_stop)
            }
            SchedulingStage::Workflows => self.evaluate_native_workflows(),
            SchedulingStage::PlanChanges => self.drive_workflow_changes_until(should_stop),
            SchedulingStage::Segments => self.drive_workflow_segments(),
            SchedulingStage::Drivers => self.drive_rust_workflows(),
        };
        result.map_err(|error| {
            error.with_context(
                "Engine::run_scheduling_stage",
                json!({"project_id":self.store.project_id(),"stage":stage.name()}),
            )
        })
    }
    pub fn tick(&self, global_limit: usize) -> Result<()> {
        self.tick_until(global_limit, &|| false)
    }
    /// `project_allowance` includes this project's existing writers. Admission
    /// subtracts those writers exactly once, inside the conversation stage.
    /// Complete each owned stage before honoring shutdown so its receipts and
    /// writer revocation remain recoverable.
    pub fn tick_until(
        &self,
        project_allowance: usize,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        for &stage in SchedulingStage::ALL {
            if should_stop() {
                break;
            }
            self.run_scheduling_stage(stage, project_allowance, should_stop)?;
        }
        Ok(())
    }
    pub fn query(&self, method: &str, p: &Value, global_limit: usize) -> Result<Value> {
        for ext in crate::registered_engine_extensions() {
            if let Some(value) = ext.execute_query(self, method, p)? {
                return Ok(value);
            }
        }
        if matches!(
            method,
            "query.runtimes" | "query.history" | "query.tool_calls"
        ) {
            return self.store.operational_read(method, p);
        }
        if method == "query.artifact" {
            let id = text(p, "id")?;
            if self.store.namespace() == concurrency::StoreNamespace::Configuration {
                return Err(err("not_found", "Artifact 不存在"));
            }
            return self
                .store
                .read_resources(&[concurrency::ResourceKey::new("artifact", id)])?
                .into_iter()
                .next()
                .and_then(|row| row.value)
                .ok_or_else(|| err("not_found", "Artifact 不存在"));
        }
        if method == "query.workspace" {
            if self.store.project_id().is_some() {
                return self.store.workspace_reading(p);
            }
            return Ok(
                json!({"projects":[],"features":[],"total_features":0,"total_projects":0,"configurations":[],"definitions":[],"delivery_types":[],"harnesses":[],"sandboxes":[],"detail":null,"repository_ready":false,"data_root":self.store.root(),"execution_mode":"live","global_concurrency":global_limit}),
            );
        }

        if method == "query.events" {
            return Ok(json!(self.store.events_after(
                p["cursor"].as_u64().unwrap_or(0),
                p["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize
            )?));
        }
        if method == "query.workflow_executions" {
            return self.workflow_executions(p);
        }
        if method == "query.workflow_improvement" {
            return self.query_workflow_improvement(p);
        }
        if method == "query.workflow_record" {
            return self.workflow_record(p);
        }
        if method == "query.workflow_contexts" {
            return self.workflow_contexts(p);
        }
        if method == "query.workflow_materials" {
            return self.workflow_materials(p);
        }
        if let Some(result) = self.configuration_change_query(method, p) {
            return result;
        }
        if method == "query.spec_lint" {
            return self.specification_lint(p);
        }
        if method == "query.project_knowledge" {
            let project = self
                .store
                .project_id()
                .ok_or_else(|| err("project_required", "需要项目"))?;
            return self.manager_knowledge("project.overview", &project, p);
        }
        if method == "query.workflow_driver" {
            if p["view"] == "summary" {
                return Ok(json!(self.store.workflow_driver_summary(&text(p, "id")?)?));
            }
            return self.workflow_driver_query(p);
        }
        if method == "query.orchestration" {
            return self.controller_workspace_view(p);
        }
        if let Some(result) = self.workflow_control_query(method, p) {
            return result;
        }
        if let Some(result) = self.configured_runtime_query(method, p) {
            return result;
        }
        if let Some(result) = self.standard_query(method, p) {
            return result;
        }
        if let Some(result) = self.configured_workflow_query(method, p) {
            return result;
        }
        if let Some(result) = self.integration_query(method, p) {
            return result;
        }
        if let Some(result) = self.configuration_query(method, p) {
            return result;
        }
        if let Some(result) = self.governance_query(method, p) {
            return result;
        }
        if let Some(result) = self.conversation_query(method, p) {
            return result;
        }
        Err(err("method_not_found", "未知查询"))
    }
}
