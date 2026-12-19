# `devdesk-host` 文件索引

返回 [host 概览](overview.md)。本表列出 `crates/host` 的全部源码文件，由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/host/Cargo.toml) | Crate 清单（唯一二进制入口，装配全部 5 个库 Crate 与 Axum/Tokio） |
| [src/composition.rs](../../../crates/host/src/composition.rs) | Composition root for built-in L1 extensions. |
| [src/diagnostics/active_frontend_performance.rs](../../../crates/host/src/diagnostics/active_frontend_performance.rs) | Opt-in local HTTP regression fixture, with real resource commits and scheduler. Control steps have no provider I/O. This is not the full browser/W2/P6 workload. |
| [src/diagnostics/loading_performance.rs](../../../crates/host/src/diagnostics/loading_performance.rs) | Explicit, offline performance entrypoints. Only a copied, compatible dataset is accepted. |
| [src/diagnostics/performance_history.rs](../../../crates/host/src/diagnostics/performance_history.rs) | Explicit, typed history for opt-in performance fixtures. No external effects or model completions are fabricated: discussion Turns were cancelled before dispatch, and their messages are labelled fixture inputs. |
| [src/diagnostics/performance_repository.rs](../../../crates/host/src/diagnostics/performance_repository.rs) | Test-only seed of a private local repository from actual Git receipts. |
| [src/diagnostics/workflow_snapshot.rs](../../../crates/host/src/diagnostics/workflow_snapshot.rs) | View a disposable, credential-free copy of a stopped trial with the real HTTP routes and Web client. Never start either background scheduler. |
| [src/domains/delegation/service.rs](../../../crates/host/src/domains/delegation/service.rs) | A service can only observe or control the ticket created by its own source workflow. Starting a second work item from a service callback is forbidden. |
| [src/domains/delegation/service_tests.rs](../../../crates/host/src/domains/delegation/service_tests.rs) | `exact_receipt_cannot_be_rebound_to_another_service_or_revision` |
| [src/domains/delegation.rs](../../../crates/host/src/domains/delegation.rs) | Project-scoped delegation API and same-Host transport. The source keeps the outbox, while only the destination can admit a contract and create its work. |
| [src/domains/engineering_tests.rs](../../../crates/host/src/domains/engineering_tests.rs) | `removed_project_only_ignores_parked_repository_connections`、`catalog_only_archive`、`global_commands_adopt_active_domain_sources_and_deactivation_hides_them` |
| [src/domains/handoff/contract.rs](../../../crates/host/src/domains/handoff/contract.rs) | The service form of the managed SDK handoff uses the existing immutable definition and grant. Neither the service child nor the offer supplies H1. |
| [src/domains/handoff/contract_tests.rs](../../../crates/host/src/domains/handoff/contract_tests.rs) | `ticket`、`v2_offer_requires_the_signed_scope_and_the_right_operation`、`service_candidate_cannot_substitute_an_experiment_or_another_business` |
| [src/domains/handoff/plan.rs](../../../crates/host/src/domains/handoff/plan.rs) | Check the reviewed plan against the exact tested tree. Reading a tree here never runs a command from the author's prose. |
| [src/domains/handoff/repair.rs](../../../crates/host/src/domains/handoff/repair.rs) | Resolve a repair against the immutable delivery immediately preceding the requested revision, never the moving tip of the outbox. |
| [src/domains/handoff.rs](../../../crates/host/src/domains/handoff.rs) | Build a managed SDK archive only from immutable, authorized delivery receipts. The receiving project gets a fresh material, never a path into the source tree. |
| [src/domains/l1.rs](../../../crates/host/src/domains/l1.rs) | Read-only discovery. The material RPC is a shared kernel transport for SDK services. It does not impose a requires.extensions group on existing packages. |
| [src/domains/mod.rs](../../../crates/host/src/domains/mod.rs) | Client-neutral domain directory, commands, and update notifications. |
| [src/domains/release/batches.rs](../../../crates/host/src/domains/release/batches.rs) | Preserve the public trial's RPC records before its temporary Host disappears. The isolated project is not an authority that the receiving role may access. |
| [src/domains/release/candidates.rs](../../../crates/host/src/domains/release/candidates.rs) | Pin H2 and H3 to the actual build delivery. A deterministic rebuild can produce the same archive bytes from a different engineering revision. |
| [src/domains/release/controller_tests.rs](../../../crates/host/src/domains/release/controller_tests.rs) | `receipt`、`controller_release_status_never_crosses_execution_or_discloses_candidate`、`controller_release_status_requires_real_handover_evidence` |
| [src/domains/release/coverage.rs](../../../crates/host/src/domains/release/coverage.rs) | The signed checklist is compared to the exact independent review that reached the analyst. The policy is selected by the frozen workflow. |
| [src/domains/release/decisions.rs](../../../crates/host/src/domains/release/decisions.rs) | A signature remains an immutable historical receipt. A separate, permanent withdrawal record invalidates its future use, including by frozen old plans. |
| [src/domains/release/extension.rs](../../../crates/host/src/domains/release/extension.rs) | Bind an additive package change to the public baseline seen by the interviewer, architect, independent reviewer, signer and receiving project. |
| [src/domains/release/feedback.rs](../../../crates/host/src/domains/release/feedback.rs) | Route a released workbook to the intake that actually delivered it. The browser cannot nominate a different source project, actor, agent or file. |
| [src/domains/release/holdout.rs](../../../crates/host/src/domains/release/holdout.rs) | A separately supplied acceptance set stays in the owning project. The candidate receives the two inputs only. Neither answer nor input refs become workflow bindings, delegated artifacts, or manager context. |
| [src/domains/release/impact.rs](../../../crates/host/src/domains/release/impact.rs) | An approval names the full affected set, the old choices and the one project that may adopt a different Standard. No secrets or file paths leave their project in the impact report. |
| [src/domains/release/lifecycle.rs](../../../crates/host/src/domains/release/lifecycle.rs) | A managed domain delivery stays on the original root. Approval of a definition never grants access to another project or to sample files. |
| [src/domains/release/retests.rs](../../../crates/host/src/domains/release/retests.rs) | Supplemental public examples come only from an authenticated return of the actual H2 draft. They never replace or rewrite the signed definition. |
| [src/domains/release/service_trial.rs](../../../crates/host/src/domains/release/service_trial.rs) | The H1 plan describes observable operations. H2 checks evidence generated by the isolated Host, never assertions supplied in the candidate archive. |
| [src/domains/release.rs](../../../crates/host/src/domains/release.rs) | Build, trial, promote and verify the hand-off using the same package bytes. The role initiating the service never gets an administrative browser token. |
| [src/domains/report_dispatch_tests.rs](../../../crates/host/src/domains/report_dispatch_tests.rs) | Offline controller fixture. It can only send ordinary tool requests. All receipt creation, workbook operations and plan checks use Host services. |
| [src/domains/sandbox.rs](../../../crates/host/src/domains/sandbox.rs) | Token-bound assets and RPC authority for isolated domain pages. |
| [src/domains/tests.rs](../../../crates/host/src/domains/tests.rs) | `multi_domain_archive`、`domain`、`four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution` |
| [src/lifecycle/authority.rs](../../../crates/host/src/lifecycle/authority.rs) | Instance-scoped optimistic lifecycle admission; locks cover bookkeeping only. |
| [src/main.rs](../../../crates/host/src/main.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（路由、认证中间件与 CLI 子命令） |
| [src/services/accounting.rs](../../../crates/host/src/services/accounting.rs) | Read-only administrator projection of existing usage. Billing is not inferred from a customer's identity, a progress event or a parent's receipt. |
| [src/services/calls.rs](../../../crates/host/src/services/calls.rs) | Child acceptance and its parent receipt are committed by one Host writer. Only the logical dependency is supplied by a reducer. |
| [src/services/composition_tests.rs](../../../crates/host/src/services/composition_tests.rs) | Ledger-level race and recovery tests, independent of service package names. |
| [src/services/controller/tests.rs](../../../crates/host/src/services/controller/tests.rs) | Neutral packages exercise the project reader, service writer and original delegation outbox. The provider's model turns are replaced with receipts. |
| [src/services/controller.rs](../../../crates/host/src/services/controller.rs) | Existing workflow roots have no public submission. Each controller intent owns one private caller receipt; its provider runs as an ordinary child in the service ledger. Only the original project outbox may drive this receipt. |
| [src/services/http.rs](../../../crates/host/src/services/http.rs) | `credential`、`external_rpc`、`args` |
| [src/services/mod.rs](../../../crates/host/src/services/mod.rs) | Package-defined L2 operations. Outside callers never acquire a Host session. |
| [src/services/offers.rs](../../../crates/host/src/services/offers.rs) | Optional transport for packages whose source is a Rust workflow with a delegation step. The operator selects the provider. Neither the website nor a reducer can substitute a destination or introduce a material reference. |
| [src/services/registry.rs](../../../crates/host/src/services/registry.rs) | Logical dependencies are resolved only against an operator's frozen pair of service contracts. A handler may never choose a project or a credential. |
| [src/services/release.rs](../../../crates/host/src/services/release.rs) | Scoped pilot and release facts in the same ledger as service submissions. Only publication mappings are changed. Grants never leave this ledger and are never copied, prolonged or recreated by a release or a rollback. |
| [src/services/release_tests.rs](../../../crates/host/src/services/release_tests.rs) | `fixture`、`managed_service_rejects_ambiguous_scope_and_unsettled_work`、`managed_service_pilot_tracks_the_exact_download_and_public_listing` |
| [src/services/requests.rs](../../../crates/host/src/services/requests.rs) | `file`、`metadata`、`find` |
| [src/services/routing.rs](../../../crates/host/src/services/routing.rs) | A relay is a reference to the original live question, never an independent vote. |
| [src/services/runner.rs](../../../crates/host/src/services/runner.rs) | Durable one-effect-at-a-time scheduling. No client call drives a request. |
| [src/services/store.rs](../../../crates/host/src/services/store.rs) | One writer transaction orders receipt replay, cancellation, decisions and publication. |
| [src/services/workbench.rs](../../../crates/host/src/services/workbench.rs) | Trusted workbench entry and package-defined intake effects. |
| [src/services/workflow/gates.rs](../../../crates/host/src/services/workflow/gates.rs) | Service interactions are offers of an existing workflow decision. A caller supplies neither a workflow id nor an operator identity or execution version. |
| [src/services/workflow/public_review.rs](../../../crates/host/src/services/workflow/public_review.rs) | A reviewer's narrative may quote internal tools, test answers and file IDs. Build the customer view from the immutable trial, never free-form checks. |
| [src/services/workflow.rs](../../../crates/host/src/services/workflow.rs) | Narrow bindings from a package reducer to its own workflow tree. |
| [src/transport/event_admission.rs](../../../crates/host/src/transport/event_admission.rs) | Authenticated event admission and the independent HTTP/1 browser safeguard. |
| [src/transport/event_hub.rs](../../../crates/host/src/transport/event_hub.rs) | Shared, bounded invalidation tails and exact historical replay. |
| [src/transport/material_chain_tests.rs](../../../crates/host/src/transport/material_chain_tests.rs) | The whole chain with nothing replaced: a signed extension runs as a real child process, registers `material.document.*`, and `material.process` serves a document request through it. The Host's policy, the bridge's material callbacks and the extension's own code are all the real ones. Needs `node`, as the extension tests in `devdesk-engineering-adapters` do. |
| [src/transport/material_delegate.rs](../../../crates/host/src/transport/material_delegate.rs) | Read-only document operations may be served by an extension instead of the managed SDK. |
| [src/transport/material_package_tests.rs](../../../crates/host/src/transport/material_package_tests.rs) | The packaged `material.document` extension, built and signed by the release scripts, serving real document operations through `material.process`: the bundled interpreter, the hash-locked packages, the SDK runner and the Host's read-back checks, with nothing replaced. |
| [src/transport/material_processor.rs](../../../crates/host/src/transport/material_processor.rs) | Project-local material processing. No user-controlled executable, path or credentials. |
| [src/transport/material_recovery_tests.rs](../../../crates/host/src/transport/material_recovery_tests.rs) | A process crash can occur after the service records the product but before the workflow persists its observation. These tests construct that precise service boundary; no executable should be invoked to satisfy a stored result. |
| [src/transport/material_seam_tests.rs](../../../crates/host/src/transport/material_seam_tests.rs) | The Host owns the policy around a material operation: who may run it, on which pinned inputs, what a result must prove before it is sealed, and how a repeated command replays. These tests replace the executor, so they hold for any implementation of it. |
| [src/transport/material_v4.rs](../../../crates/host/src/transport/material_v4.rs) | Resolve evidence from sealed, project-scoped processor receipts. The SDK never accepts OCR text, a rendered page or a calibration table from an RPC. |
| [src/transport/materials.rs](../../../crates/host/src/transport/materials.rs) | Control messages carry only claims. Binary requests revalidate the session, project, contribution and domain lease on every chunk. |
| [src/transport/ocr_policy.rs](../../../crates/host/src/transport/ocr_policy.rs) | Private project OCR grants. The only selector crossing the package boundary is a profile id pinned to the current revision. Neither an endpoint nor an API key can be selected by a plugin, uploaded document or Agent. |
| [src/transport/sessions/principal_tests.rs](../../../crates/host/src/transport/sessions/principal_tests.rs) | `write`、`sessions`、`login` |
| [src/transport/sessions/principals.rs](../../../crates/host/src/transport/sessions/principals.rs) | Optional private project credentials. Read locks span command admission through commit. A policy replacement invalidates affected leases before becoming active. |
| [src/transport/sessions.rs](../../../crates/host/src/transport/sessions.rs) | The control plane issues opaque, process-local leases after a credential exchange. |
| [src/workspace/adapter_injection_tests.rs](../../../crates/host/src/workspace/adapter_injection_tests.rs) | `shutdown_during_tick_preserves_queued_work_and_cleans_up_the_started_writer`、`StopOnDispatch`、`open_session` |
| [src/workspace/configuration/configuration_read.rs](../../../crates/host/src/workspace/configuration/configuration_read.rs) | Capture committed configuration views once; never synchronize or restore engineering history on a directory read. |
| [src/workspace/configuration/model_providers.rs](../../../crates/host/src/workspace/configuration/model_providers.rs) | Model provider RPC surface: assembled from published provider sources, never a compiled-in roster. Discovery I/O delegates to adapters. |
| [src/workspace/configuration/permission_resources.rs](../../../crates/host/src/workspace/configuration/permission_resources.rs) | `permission_runtime_digest`、`send_permission_conversation`、`permission_session_status` |
| [src/workspace/configuration/templates.rs](../../../crates/host/src/workspace/configuration/templates.rs) | Reset only the current definition directory; immutable project bindings retain their history. |
| [src/workspace/global_discussion.rs](../../../crates/host/src/workspace/global_discussion.rs) | `open_conversation`、`performance_discussion_fixture`、`initialize_global_discussion` |
| [src/workspace/global_discussion_tests.rs](../../../crates/host/src/workspace/global_discussion_tests.rs) | `discussion_open_resolves_an_instance_from_the_agent_definition`、`dataset_discussions_are_separate_from_project_selection_and_require_an_unambiguous_scope` |
| [src/workspace/integrations/integrations.rs](../../../crates/host/src/workspace/integrations/integrations.rs) | `text`、`execute_configured_tool`、`integration_permissions` |
| [src/workspace/mod.rs](../../../crates/host/src/workspace/mod.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md)、[后台调度与跨项目协调](background-scheduling.md) |
| [src/workspace/projects.rs](../../../crates/host/src/workspace/projects.rs) | `domain_packages`、`project_visibility`、`with_public_project` |
| [src/workspace/pure_l0_host_tests.rs](../../../crates/host/src/workspace/pure_l0_host_tests.rs) | `pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages` |
| [src/workspace/records/governance.rs](../../../crates/host/src/workspace/records/governance.rs) | `role_experience_project`、`experience_scope`、`restore_experience` |
| [src/workspace/records/history_tests.rs](../../../crates/host/src/workspace/records/history_tests.rs) | `add_history`、`combined_history_keeps_global_and_each_project_in_their_own_database`、`operational_pages_do_not_restore_aggregate_history_and_preserve_exact_calls` |
| [src/workspace/rpc_commands.rs](../../../crates/host/src/workspace/rpc_commands.rs) | `dispatch_method`、`dispatch_inner` |
| [src/workspace/rpc_dispatch.rs](../../../crates/host/src/workspace/rpc_dispatch.rs) | `dispatch_public_rpc`、`dispatch`、`dispatch_display_read` |
| [src/workspace/runtime/background.rs](../../../crates/host/src/workspace/runtime/background.rs) | Bounded scheduler workers. This registry deduplicates coordinator stages; requests and resource commits never acquire it to read or write business data. |
| [src/workspace/runtime/runtime_reads.rs](../../../crates/host/src/workspace/runtime/runtime_reads.rs) | Bounded display cache. A cache miss always computes outside the structural mutex; simultaneous readers never queue behind another reader's SQL/decoding. |
| [src/workspace/runtime/runtime_setup.rs](../../../crates/host/src/workspace/runtime/runtime_setup.rs) | Runtime ports are assembled here; policy and durable receipts are core use cases. |
| [src/workspace/runtime/workflow_live.rs](../../../crates/host/src/workspace/runtime/workflow_live.rs) | Explicit local integration scene: real Host scheduler, Git, Docker, SQLite and artifacts. No model, credentials, network service or business Feature is used. |
| [src/workspace/scheduler.rs](../../../crates/host/src/workspace/scheduler.rs) | `subscribe_configuration_changes`、`invalidate_project_display_reads`、`event_engine` |
| [src/workspace/tests.rs](../../../crates/host/src/workspace/tests.rs) | `role_experience_uses_historical_agent_revisions_and_keeps_project_scope`、`experience_uses_one_entry_per_turn_and_hides_late_captures_after_deletion`、`experience_can_be_deleted_from_global_discussion_before_opening_a_session` |

<!-- crate-files:end -->
