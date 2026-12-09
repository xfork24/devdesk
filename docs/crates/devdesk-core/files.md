# `devdesk-core` 文件索引

返回 [core 概览](overview.md)。本表用于按文件名定位源码；理解完整用例流程请先读概览中的 8 篇专题。

由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/core/Cargo.toml) | Crate 清单（依赖 `devdesk-domain`，含 `test-fixtures` feature） |
| [src/bootstrap_recovery.rs](../../../crates/core/src/bootstrap_recovery.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/command_catalog.rs](../../../crates/core/src/command_catalog.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（`template_definition_write`、`template_catalog_query`） |
| [src/concurrency.rs](../../../crates/core/src/concurrency.rs) | [Engine、端口与资源提交](engine-and-ports.md)（`ReadSet`、`ResourceKey`、`PreparedChangeSet`） |
| [src/configuration/builtin_defaults.rs](../../../crates/core/src/configuration/builtin_defaults.rs) | Template defaults are resolved from the active database catalog. |
| [src/configuration/catalog_sync.rs](../../../crates/core/src/configuration/catalog_sync.rs) | Explicit background publication; ordinary reads only compose disposable catalogs. |
| [src/configuration/configuration.rs](../../../crates/core/src/configuration/configuration.rs) | Explicit reusable capabilities, visibility and configuration reference checks. |
| [src/configuration/configuration_catalog.rs](../../../crates/core/src/configuration/configuration_catalog.rs) | A disposable, configuration-only read model. Execution facts remain in EngineeringStore. |
| [src/configuration/configuration_changes.rs](../../../crates/core/src/configuration/configuration_changes.rs) | One configuration candidate/validation/commit pipeline for UI and managed callers. |
| [src/configuration/configuration_publication.rs](../../../crates/core/src/configuration/configuration_publication.rs) | Publication of a complete configuration candidate. Only configuration records are compared; execution history is never loaded or diffed here. |
| [src/configuration/configuration_queries.rs](../../../crates/core/src/configuration/configuration_queries.rs) | Disposable query projections. Exact source revisions remain the authority for editing and execution. |
| [src/configuration/configuration_transfers.rs](../../../crates/core/src/configuration/configuration_transfers.rs) | Recoverable publication across independent global/project stores. Staged sources stay hidden. |
| [src/configuration/credential_updates.rs](../../../crates/core/src/configuration/credential_updates.rs) | Credential publication is a versioned binding to a verified immutable vault candidate. |
| [src/configuration/default_permissions.rs](../../../crates/core/src/configuration/default_permissions.rs) | `template_permission_defaults`、`ensure_default_permissions`、`initialize_permission_bindings` |
| [src/configuration/frozen_views.rs](../../../crates/core/src/configuration/frozen_views.rs) | Pure reconstruction of frozen application selections; no environment access. |
| [src/configuration/permission_resources.rs](../../../crates/core/src/configuration/permission_resources.rs) | Versioned profiles and assignments share the durable configuration command ledger. |
| [src/configuration/permission_switch.rs](../../../crates/core/src/configuration/permission_switch.rs) | Permission adoption freezes its original request before stopping old writers. |
| [src/configuration/project_standards.rs](../../../crates/core/src/configuration/project_standards.rs) | Materialize project choices into immutable source revisions; execution never applies overlays. |
| [src/configuration/runtime_registry.rs](../../../crates/core/src/configuration/runtime_registry.rs) | Immutable installation registration has its own identity and absence guard. |
| [src/configuration/settings.rs](../../../crates/core/src/configuration/settings.rs) | Global preferences use independent resource revisions, never a project revision. |
| [src/configuration/spec_lint.rs](../../../crates/core/src/configuration/spec_lint.rs) | A single structural checker for authoring previews and accepted immutable values. |
| [src/configuration/standards.rs](../../../crates/core/src/configuration/standards.rs) | Standard publication and consumer selections. No independent quality policy lives here. |
| [src/configuration/template_reset_jobs.rs](../../../crates/core/src/configuration/template_reset_jobs.rs) | Durable progress for a committed full template reset. |
| [src/configuration/templates.rs](../../../crates/core/src/configuration/templates.rs) | Embedded factory definitions, database copies, and append-only catalog generations. |
| [src/entity/domain_entities.rs](../../../crates/core/src/entity/domain_entities.rs) | Domain-owned object data is scoped to its project across package versions. |
| [src/entity/experience_directory.rs](../../../crates/core/src/entity/experience_directory.rs) | Eventual, version-monotone metadata projection. It never admits execution or replaces authoritative snapshot contents/history at the source namespace. |
| [src/entity/governance.rs](../../../crates/core/src/entity/governance.rs) | Configuration commands, immutable publication and workflow runtime coordination. |
| [src/entity/human_governance.rs](../../../crates/core/src/entity/human_governance.rs) | Business decisions remain human-owned regardless of the selected driver policy. |
| [src/entity/material_commands.rs](../../../crates/core/src/entity/material_commands.rs) | Human material and manual context edits use explicit ownership facts. File sealing is outside SQL and retains the original finite admission plan. |
| [src/entity/project_creation.rs](../../../crates/core/src/entity/project_creation.rs) | Creation after the Host has durably reserved this project's identity. The registration/provisioning lifecycle is separate from this atomic metadata. |
| [src/entity/project_reservation.rs](../../../crates/core/src/entity/project_reservation.rs) | Durable project identity reservation. Provisioning happens after this finite insert; retries and competing submissions return the same reserved database. |
| [src/entity/proposal_commands.rs](../../../crates/core/src/entity/proposal_commands.rs) | Proposals freeze a real completed discussion and an exact target revision. Extraction and adoption never grant workflow or platform evidence. |
| [src/entity/sealed_commands.rs](../../../crates/core/src/entity/sealed_commands.rs) | Local material writes retain their exact finite admission plan across file I/O. Recovery authenticates the original file identity before admitting it. |
| [src/entity/work_owners.rs](../../../crates/core/src/entity/work_owners.rs) | Explicit ownership facts shared by material and conversation use cases. |
| [src/entity/workspace_commands.rs](../../../crates/core/src/entity/workspace_commands.rs) | Workspace metadata edits admitted from explicit native facts. |
| [src/environment.rs](../../../crates/core/src/environment.rs) | [Engine、端口与资源提交](engine-and-ports.md)（作用域化 ID 与时钟环境） |
| [src/extension_spi/domain_protocol.rs](../../../crates/core/src/extension_spi/domain_protocol.rs) | What a domain package asks of the kernel, and what this Host answers. |
| [src/extension_spi/driver_capabilities.rs](../../../crates/core/src/extension_spi/driver_capabilities.rs) | Executable protocol facts are supplied by the installed adapters, never by source declarations. |
| [src/extension_spi/extension_spi.rs](../../../crates/core/src/extension_spi/extension_spi.rs) | Executable L1 Platform Extension SPI. |
| [src/extension_spi/extensions.rs](../../../crates/core/src/extension_spi/extensions.rs) | Extension groups are kernel-provided capabilities that only some domains need. A domain package binds its own handlers to the hooks a group declares. |
| [src/extension_spi/handler_registry.rs](../../../crates/core/src/extension_spi/handler_registry.rs) | Dynamic registration of kernel and extension platform handlers, capabilities, and domain-neutral tool semantics (P4 / M-1 & M-2). |
| [src/in_flight.rs](../../../crates/core/src/in_flight.rs) | [Engine、端口与资源提交](engine-and-ports.md)（进程内技术尝试去重表） |
| [src/integration/integration_operations.rs](../../../crates/core/src/integration/integration_operations.rs) | Only a newly applied intent authorizes its discovery/import attempt; observations are immutable and completion never refreshes its original guards. |
| [src/integration/integrations.rs](../../../crates/core/src/integration/integrations.rs) | Integration resource commands and durable tool invocation coordination. |
| [src/integration/tool_calls.rs](../../../crates/core/src/integration/tool_calls.rs) | Resource-owned tool lifecycle. Only a fresh durable claim grants external I/O. |
| [src/integration/tool_creation.rs](../../../crates/core/src/integration/tool_creation.rs) | Manual and workflow tool admission. Configuration validation uses the complete catalog; original source references and absence predicates commit together. |
| [src/invocation.rs](../../../crates/core/src/invocation.rs) | [Engine、端口与资源提交](engine-and-ports.md)（应用边界构造的可信 `InvocationContext`） |
| [src/lib.rs](../../../crates/core/src/lib.rs) | [Engine、端口与资源提交](engine-and-ports.md)（`Engine` 与 9 个 `SchedulingStage`） |
| [src/platform/candidate_test_evidence.rs](../../../crates/core/src/platform/candidate_test_evidence.rs) | Read-only evidence for the advisory step already declared by a delivery plan. |
| [src/platform/delivery_recovery.rs](../../../crates/core/src/platform/delivery_recovery.rs) | Recovery of frozen delivery actions under a new reconciliation authorization. |
| [src/platform/platform_cleanup.rs](../../../crates/core/src/platform/platform_cleanup.rs) | Test disposal has its own once-only grant. Missing acknowledgements use read-only inspection and never trigger another cleanup operation. |
| [src/platform/platform_delivery.rs](../../../crates/core/src/platform/platform_delivery.rs) | Frozen source publication, PR preparation, observed merge and local sync. Every physical stage retains its own grant and raw observation. |
| [src/platform/platform_delivery_projection.rs](../../../crates/core/src/platform/platform_delivery_projection.rs) | The source work retains validation materials. Only its reviewed code projection is published as a mainline PR, after all source gates have passed. |
| [src/platform/platform_facts.rs](../../../crates/core/src/platform/platform_facts.rs) | A platform action's actual, finite authorization facts and original updates. |
| [src/platform/platform_observations.rs](../../../crates/core/src/platform/platform_observations.rs) | Platform requests are admitted from the literal provider journal against actual worker/Turn/step/controller leases. Rejections are kernel facts. |
| [src/platform/platform_preparation.rs](../../../crates/core/src/platform/platform_preparation.rs) | Freeze a platform request before image preparation. A later live lease may admit that same request; it never recomputes arguments or changes its origin. |
| [src/platform/platform_publish.rs](../../../crates/core/src/platform/platform_publish.rs) | Each remote write has one durable grant. PR polling is read only; publishing a candidate never advances or merges the remote target branch. |
| [src/platform/platform_reads.rs](../../../crates/core/src/platform/platform_reads.rs) | Read-only platform tools use exact source contracts and selected records. |
| [src/platform/platform_reconciliation.rs](../../../crates/core/src/platform/platform_reconciliation.rs) | A new explicit inspection may adopt a positive original physical receipt. It cannot dispatch the old operation or overwrite newer business resources. |
| [src/platform/platform_replies.rs](../../../crates/core/src/platform/platform_replies.rs) | Kernel platform replies have a separate once-only delivery grant and raw acknowledgement. A missing acknowledgement never grants another send. |
| [src/platform/platform_runtime.rs](../../../crates/core/src/platform/platform_runtime.rs) | Once-granted platform effects. Physical observations are immutable and survive rejection by the original resource-level admission conditions. |
| [src/platform/platform_tools.rs](../../../crates/core/src/platform/platform_tools.rs) | Managed platform tool requests and dynamic handler registry facade. |
| [src/platform/publication_retry.rs](../../../crates/core/src/platform/publication_retry.rs) | Explicit retries may adopt an already completed publication from their own exact lineage. Old cancellation and physical operation identities stay intact. |
| [src/platform/repository_runtime.rs](../../../crates/core/src/platform/repository_runtime.rs) | Repository effects receive a once-only native grant. Their literal raw observations survive conflicts with the original admission versions. |
| [src/platform/workflow_delivery_migration.rs](../../../crates/core/src/platform/workflow_delivery_migration.rs) | Human-requested transport migration keeps the logical work and its source evidence, while replacing the publication and every downstream decision. |
| [src/platform/workspace_continuation.rs](../../../crates/core/src/platform/workspace_continuation.rs) | Preserve quiescent, uncommitted work between Turns of the same execution. |
| [src/ports.rs](../../../crates/core/src/ports.rs) | [Engine、端口与资源提交](engine-and-ports.md)（全部 15 个核心端口 trait） |
| [src/read_models.rs](../../../crates/core/src/read_models.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（有界展示投影，绝不用于授权） |
| [src/resource_receipts.rs](../../../crates/core/src/resource_receipts.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（物化回执与经验导入记录） |
| [src/rpc_contracts.json](../../../crates/core/src/rpc_contracts.json) | [Engine、端口与资源提交](engine-and-ports.md)（JSON-RPC 入口合同清单） |
| [src/rpc_contracts.rs](../../../crates/core/src/rpc_contracts.rs) | [Engine、端口与资源提交](engine-and-ports.md)（RPC 合同装载、准入与回归检查） |
| [src/runtime_callbacks.rs](../../../crates/core/src/runtime_callbacks.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（已授权操作的有界回调恢复） |
| [src/session/agent_context.rs](../../../crates/core/src/session/agent_context.rs) | Durable context calls share Agent identity without requiring a Workflow caller. |
| [src/session/agent_output.rs](../../../crates/core/src/session/agent_output.rs) | Decode one result from the completed Turn. Delivery admission is separate. |
| [src/session/conversation_admission.rs](../../../crates/core/src/session/conversation_admission.rs) | One finite input admission shared by native discussion and formal callers. |
| [src/session/conversation_captures.rs](../../../crates/core/src/session/conversation_captures.rs) | Completed conversation snapshots are derived from explicit, bounded facts. Durable capture attempts keep artifact I/O out of business transactions. |
| [src/session/conversation_controls.rs](../../../crates/core/src/session/conversation_controls.rs) | Human conversation control and provider admissions share native Turn CAS. |
| [src/session/conversation_observations.rs](../../../crates/core/src/session/conversation_observations.rs) | Original worker observations are admitted against finite conversation facts. No conversation history or partial EngineeringState is used by this path. |
| [src/session/conversation_runtime.rs](../../../crates/core/src/session/conversation_runtime.rs) | Durable intent -> external receipt -> domain projection. Provider I/O never runs in a transaction. |
| [src/session/conversation_start.rs](../../../crates/core/src/session/conversation_start.rs) | Once-admitted worker opening and input dispatch with original-version callbacks. |
| [src/session/conversation_submission.rs](../../../crates/core/src/session/conversation_submission.rs) | Discussion submission freezes a bounded committed context and two exact local files before one Session/Turn admission. Formal task inputs use their separate original workflow/controller authority. |
| [src/session/conversation_workers.rs](../../../crates/core/src/session/conversation_workers.rs) | A worker stop is a durable, once-admitted external attempt. Its original proof retires only that worker, independently of later Turn decisions. |
| [src/session/conversations.rs](../../../crates/core/src/session/conversations.rs) | Bounded conversation query dispatch. Business writes have native commands. |
| [src/session/formal_inputs.rs](../../../crates/core/src/session/formal_inputs.rs) | Formal input uses its actual immutable workflow grant or an explicit Human supplement to a waiting step. No coordinator is recorded as a Human. |
| [src/session/formal_sessions.rs](../../../crates/core/src/session/formal_sessions.rs) | A formal Session freezes its original native grant before runtime setup. Configuration publication during that setup cannot silently select a new Agent, permission pair, integration closure, Actor, or parent execution. |
| [src/session/interaction_delivery.rs](../../../crates/core/src/session/interaction_delivery.rs) | Human answers are delivered by the actual native worker, once per original answer revision. An unknown reply never acquires another external attempt. |
| [src/session/live_runs.rs](../../../crates/core/src/session/live_runs.rs) | `stop_owned_runtime`、`stop_owned_external_tools` |
| [src/session/native_context_calls.rs](../../../crates/core/src/session/native_context_calls.rs) | Resource-owned read intents and once-admitted native context replies. |
| [src/session/provider_tools.rs](../../../crates/core/src/session/provider_tools.rs) | Native worker tool requests cross a durable observation/admission boundary. Context/platform calls retain a guarded bridge until their writer family moves. |
| [src/session/session_assembly.rs](../../../crates/core/src/session/session_assembly.rs) | Application assembly of immutable Agent/Session choices. Environment facts arrive via ports. |
| [src/session/session_commands.rs](../../../crates/core/src/session/session_commands.rs) | Public discussion Session admission uses native ownership, immutable Agent sources and the actual predecessor. Formal sessions retain their own grants. |
| [src/session/worker_reconciliation.rs](../../../crates/core/src/session/worker_reconciliation.rs) | Explicit lifecycle recovery receives a distinct once-only stop grant. Recovery of that grant inspects its original worker and never resends it. |
| [src/workflow/configured_runtime.rs](../../../crates/core/src/workflow/configured_runtime.rs) | Durable execution of configuration-owned steps using the existing native ports. |
| [src/workflow/configured_workflows.rs](../../../crates/core/src/workflow/configured_workflows.rs) | Generic work definitions. Business identifiers never select an executor. |
| [src/workflow/controller_automation_event_tests.rs](../../../crates/core/src/workflow/controller_automation_event_tests.rs) | `automatic_notices_coalesce_only_owned_normal_human_progress`、`only_the_owned_proven_normal_stop_is_coalesced_before_output_admission`、`child_delegated_completion_wakes_root_controller` |
| [src/workflow/controller_calls.rs](../../../crates/core/src/workflow/controller_calls.rs) | Native controller actions retain literal arguments and their original write versions. Results and reply acknowledgements have immutable journals. |
| [src/workflow/controller_definitions.rs](../../../crates/core/src/workflow/controller_definitions.rs) | Controller configuration is derived from the complete source catalog and explicit actual work/root facts. It does not inspect runtime history. |
| [src/workflow/controller_event_tests.rs](../../../crates/core/src/workflow/controller_event_tests.rs) | `row`、`state`、`args` |
| [src/workflow/controller_events.rs](../../../crates/core/src/workflow/controller_events.rs) | Commit-time workflow facts. Notifications never choose a business action. |
| [src/workflow/controller_interaction_reads.rs](../../../crates/core/src/workflow/controller_interaction_reads.rs) | Human-facing projections from exact workflow resources, never an incomplete EngineeringState. Display witnesses do not replace command authorization. |
| [src/workflow/controller_interactions.rs](../../../crates/core/src/workflow/controller_interactions.rs) | Human statements and immutable interaction evidence. |
| [src/workflow/controller_lifecycle.rs](../../../crates/core/src/workflow/controller_lifecycle.rs) | Human manager lifecycle commands carry explicit owner/controller versions. Successor snapshots are sealed through the same durable artifact protocol. |
| [src/workflow/controller_runtime.rs](../../../crates/core/src/workflow/controller_runtime.rs) | The controller coordinator observes one bounded actual work slice at a time. It grants a durable original Session/input intent before Host materialization. |
| [src/workflow/controllers.rs](../../../crates/core/src/workflow/controllers.rs) | Durable manager sessions and native workflow tool calls. |
| [src/workflow/manager_publication.rs](../../../crates/core/src/workflow/manager_publication.rs) | The actual controller/native call grants one precise configuration action. Cross-store completion consumes that immutable grant and original sources. |
| [src/workflow/manager_workspace.rs](../../../crates/core/src/workflow/manager_workspace.rs) | Project-bound manager tools. No tool accepts an arbitrary RPC method or database path. |
| [src/workflow/orchestration.rs](../../../crates/core/src/workflow/orchestration.rs) | Frozen instance plans and bounded control reads. |
| [src/workflow/workflow_authorization.rs](../../../crates/core/src/workflow/workflow_authorization.rs) | Invocation authority is checked from real driver/controller leases and exact human decisions, independently of the workflow's business rules. |
| [src/workflow/workflow_budget.rs](../../../crates/core/src/workflow/workflow_budget.rs) | Budget time is the union of real pause/wait intervals. Overlapping parent, child and human waits are counted once; an open interval causes no tick writes. |
| [src/workflow/workflow_change_commit.rs](../../../crates/core/src/workflow/workflow_change_commit.rs) | Durable plan activation owns only the selected plan, executions and Tasks. Stop requests and immutable observations precede the final optimistic commit. |
| [src/workflow/workflow_change_preview.rs](../../../crates/core/src/workflow/workflow_change_preview.rs) | Plan preview over a complete configuration catalog and explicitly selected actual runtime facts. No whole-project snapshot or synthetic runtime state. |
| [src/workflow/workflow_children.rs](../../../crates/core/src/workflow/workflow_children.rs) | Foreach expands the declared collection into actual child roots in one native grant. Work bindings validate each selected owner and frozen catalog. |
| [src/workflow/workflow_commits.rs](../../../crates/core/src/workflow/workflow_commits.rs) | Explicit workflow resources and mutations. A step update never replaces a sibling, and a header update never writes the steps array. |
| [src/workflow/workflow_control_reads.rs](../../../crates/core/src/workflow/workflow_control_reads.rs) | Exact read-only control facts do not reconstruct an unrelated frozen plan. |
| [src/workflow/workflow_controls.rs](../../../crates/core/src/workflow/workflow_controls.rs) | Public workflow controls retain their original draft and native versions. |
| [src/workflow/workflow_detail.rs](../../../crates/core/src/workflow/workflow_detail.rs) | Explicit display facts for one instance. No aggregate runtime restoration. |
| [src/workflow/workflow_dispatch.rs](../../../crates/core/src/workflow/workflow_dispatch.rs) | Dispatch prepares one actual execution and its durable runtime commands. Source compilation is configuration-only. Writer preflight only reads Git; external mutations remain in durable runtime commands. |
| [src/workflow/workflow_driving.rs](../../../crates/core/src/workflow/workflow_driving.rs) | Rust and delegated drivers issue the same public resource-level commands. Native leases and bounded cursors replace aggregate writer transactions. |
| [src/workflow/workflow_evaluation.rs](../../../crates/core/src/workflow/workflow_evaluation.rs) | Bounded projection of actual runtime receipts into their original execution. Business dispatch/acceptance remains an explicit versioned command. |
| [src/workflow/workflow_execution_controls.rs](../../../crates/core/src/workflow/workflow_execution_controls.rs) | Execution controls revoke original grants and retain the exact old attempt. Requesting stop never manufactures a physical stop or remote-effect proof. |
| [src/workflow/workflow_facts.rs](../../../crates/core/src/workflow/workflow_facts.rs) | Explicit rule inputs, selected native executions and immutable observations. A WorkflowFacts is the rule's declared interface, never a partial store state. |
| [src/workflow/workflow_material_inputs.rs](../../../crates/core/src/workflow/workflow_material_inputs.rs) | Platform material is supplemental evidence, never a Human answer or approval. |
| [src/workflow/workflow_observation_facts.rs](../../../crates/core/src/workflow/workflow_observation_facts.rs) | Actual ancestors, input-runtime evidence and immutable continuation inputs. |
| [src/workflow/workflow_outputs.rs](../../../crates/core/src/workflow/workflow_outputs.rs) | Output acceptance validates literal producer facts, prepares named files, and seals them outside SQL under the original finite admission plan. |
| [src/workflow/workflow_readiness.rs](../../../crates/core/src/workflow/workflow_readiness.rs) | Bounded control queries and readiness use actual selected workflow facts. Display eligibility is advisory; every command repeats authoritative CAS. |
| [src/workflow/workflow_reconciliation.rs](../../../crates/core/src/workflow/workflow_reconciliation.rs) | An explicit reconciliation is a new, versioned authorization. Its immutable observations never rewrite the old callback's versions. An explicit source-publication rework can only write the original ref at its frozen expected state. |
| [src/workflow/workflow_recovery.rs](../../../crates/core/src/workflow/workflow_recovery.rs) | A manager can reopen the producer of an independently observed test failure inside its original frozen plan. Model prose is never a test receipt. |
| [src/workflow/workflow_repair_attempts.rs](../../../crates/core/src/workflow/workflow_repair_attempts.rs) | `repair_attempt_id`、`REPAIR_INPUT_PREFIX`、`RecoveryAttention` |
| [src/workflow/workflow_resources.rs](../../../crates/core/src/workflow/workflow_resources.rs) | Actual workflow resources, with independent native step/header epochs. |
| [src/workflow/workflow_retries.rs](../../../crates/core/src/workflow/workflow_retries.rs) | A retry/rework creates new execution identities and archives each original attempt. Unknown effects remain behind an explicit reconciliation request. |
| [src/workflow/workflow_retry_drafts.rs](../../../crates/core/src/workflow/workflow_retry_drafts.rs) | A retry can read the exact draft left by its predecessor. Drafts carry neither workflow output provenance nor authority to satisfy a check. |
| [src/workflow/workflow_review.rs](../../../crates/core/src/workflow/workflow_review.rs) | Exact-result exceptions. A manager can propose, only Human can sign. |
| [src/workflow/workflow_rework.rs](../../../crates/core/src/workflow/workflow_rework.rs) | Business rework uses immutable previews and a shared logical-work CAS budget. |
| [src/workflow/workflow_rules.rs](../../../crates/core/src/workflow/workflow_rules.rs) | Business rules consume explicit facts. Activity and waivers contribute their actual resource witnesses to the same optimistic commit. |
| [src/workflow/workflow_runtime.rs](../../../crates/core/src/workflow/workflow_runtime.rs) | Workflow intent observation retains the original dispatch baseline. |
| [src/workflow/workflow_segments.rs](../../../crates/core/src/workflow/workflow_segments.rs) | Finite delegation consumes its own operation budget in the step commit. |
| [src/workflow/workflow_start.rs](../../../crates/core/src/workflow/workflow_start.rs) | Work start compiles only the complete configuration catalog. Native owner and active-root predicates protect creation, plan publication and source heads. |

<!-- crate-files:end -->
