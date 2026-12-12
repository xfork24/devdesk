# `devdesk-host` 文件索引

返回 [host 概览](overview.md)。本表列出 `crates/host` 的全部源码文件，由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/host/Cargo.toml) | Crate 清单（唯一二进制入口，装配全部 5 个库 Crate 与 Axum/Tokio） |
| [src/diagnostics/active_frontend_performance.rs](../../../crates/host/src/diagnostics/active_frontend_performance.rs) | Opt-in local HTTP regression fixture, with real resource commits and scheduler. Control steps have no provider I/O. This is not the full browser/W2/P6 workload. |
| [src/diagnostics/loading_performance.rs](../../../crates/host/src/diagnostics/loading_performance.rs) | Explicit, offline performance entrypoints. Only a copied, compatible dataset is accepted. |
| [src/diagnostics/performance_history.rs](../../../crates/host/src/diagnostics/performance_history.rs) | Explicit, typed history for opt-in performance fixtures. No external effects or model completions are fabricated: discussion Turns were cancelled before dispatch, and their messages are labelled fixture inputs. |
| [src/diagnostics/performance_repository.rs](../../../crates/host/src/diagnostics/performance_repository.rs) | Test-only seed of a private local repository from actual Git receipts. |
| [src/domains/engineering_tests.rs](../../../crates/host/src/domains/engineering_tests.rs) | `removed_project_only_ignores_parked_repository_connections`、`catalog_only_archive`、`global_commands_adopt_active_domain_sources_and_deactivation_hides_them` |
| [src/domains/mod.rs](../../../crates/host/src/domains/mod.rs) | Client-neutral domain directory, commands, and update notifications. |
| [src/domains/sandbox.rs](../../../crates/host/src/domains/sandbox.rs) | Token-bound assets and RPC authority for isolated domain pages. |
| [src/domains/tests.rs](../../../crates/host/src/domains/tests.rs) | `multi_domain_archive`、`domain`、`four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution` |
| [src/lifecycle/authority.rs](../../../crates/host/src/lifecycle/authority.rs) | Instance-scoped optimistic lifecycle admission; locks cover bookkeeping only. |
| [src/main.rs](../../../crates/host/src/main.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（路由、认证中间件与 CLI 子命令） |
| [src/transport/event_admission.rs](../../../crates/host/src/transport/event_admission.rs) | Authenticated event admission and the independent HTTP/1 browser safeguard. |
| [src/transport/event_hub.rs](../../../crates/host/src/transport/event_hub.rs) | Shared, bounded invalidation tails and exact historical replay. |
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
