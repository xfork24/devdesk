# `devdesk-host` 文件索引

返回 [host 概览](overview.md)。本表列出 `crates/host` 的全部源码文件，由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/host/Cargo.toml) | Crate 清单（唯一二进制入口，装配全部 5 个库 Crate 与 Axum/Tokio） |
| [src/active_frontend_performance.rs](../../../crates/host/src/active_frontend_performance.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（opt-in 本地 HTTP 高并发性能回归夹具） |
| [src/background.rs](../../../crates/host/src/background.rs) | [后台调度与跨项目协调](background-scheduling.md)（`Background`、`Wake` 与阶段去重排空） |
| [src/configuration_read.rs](../../../crates/host/src/configuration_read.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/domain_sandbox.rs](../../../crates/host/src/domain_sandbox.rs) | Token-bound assets and RPC authority for isolated domain pages. |
| [src/domains/engineering_tests.rs](../../../crates/host/src/domains/engineering_tests.rs) | `removed_project_only_ignores_parked_repository_connections`、`catalog_only_archive`、`global_commands_adopt_active_domain_sources_and_deactivation_hides_them` |
| [src/domains/tests.rs](../../../crates/host/src/domains/tests.rs) | `multi_domain_archive`、`domain`、`four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution` |
| [src/domains.rs](../../../crates/host/src/domains.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（`ProjectReader`、`domain.*`、`/domain-events`、`/domain-assets/`） |
| [src/event_admission.rs](../../../crates/host/src/event_admission.rs) | Authenticated event admission and the independent HTTP/1 browser safeguard. |
| [src/event_hub.rs](../../../crates/host/src/event_hub.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（`EventHub`、`ConfigurationClock` 与精确回放） |
| [src/governance.rs](../../../crates/host/src/governance.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/history_tests.rs](../../../crates/host/src/history_tests.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（多库历史隔离与运营分页回归测试） |
| [src/integrations.rs](../../../crates/host/src/integrations.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/lifecycle.rs](../../../crates/host/src/lifecycle.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md)（`Lifecycle`、`Ticket`、`Admission`） |
| [src/loading_performance.rs](../../../crates/host/src/loading_performance.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（显式离线冷加载性能基准） |
| [src/main.rs](../../../crates/host/src/main.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（路由、认证中间件与 CLI 子命令） |
| [src/model_providers.rs](../../../crates/host/src/model_providers.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/performance_history.rs](../../../crates/host/src/performance_history.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（性能基准用类型化历史夹具） |
| [src/performance_repository.rs](../../../crates/host/src/performance_repository.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（测试用私有本地仓库种子） |
| [src/permission_resources.rs](../../../crates/host/src/permission_resources.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/runtime_reads.rs](../../../crates/host/src/runtime_reads.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/runtime_setup.rs](../../../crates/host/src/runtime_setup.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/sessions.rs](../../../crates/host/src/sessions.rs) | The control plane issues opaque, process-local leases after a credential exchange. |
| [src/templates.rs](../../../crates/host/src/templates.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（模板目录与全量重置作业编排） |
| [src/workflow_live.rs](../../../crates/host/src/workflow_live.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（工作流实时调度验证） |
| [src/workspace/adapter_injection_tests.rs](../../../crates/host/src/workspace/adapter_injection_tests.rs) | `shutdown_during_tick_preserves_queued_work_and_cleans_up_the_started_writer`、`StopOnDispatch`、`open_session` |
| [src/workspace/global_discussion.rs](../../../crates/host/src/workspace/global_discussion.rs) | `open_conversation`、`performance_discussion_fixture`、`initialize_global_discussion` |
| [src/workspace/global_discussion_tests.rs](../../../crates/host/src/workspace/global_discussion_tests.rs) | `discussion_open_resolves_an_instance_from_the_agent_definition`、`dataset_discussions_are_separate_from_project_selection_and_require_an_unambiguous_scope` |
| [src/workspace/mod.rs](../../../crates/host/src/workspace/mod.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md)、[后台调度与跨项目协调](background-scheduling.md) |
| [src/workspace/projects.rs](../../../crates/host/src/workspace/projects.rs) | `domain_packages`、`project_visibility`、`with_public_project` |
| [src/workspace/pure_l0_host_tests.rs](../../../crates/host/src/workspace/pure_l0_host_tests.rs) | `pure_l0_host_runs_non_engineering_domain_and_gates_engineering_packages` |
| [src/workspace/rpc_commands.rs](../../../crates/host/src/workspace/rpc_commands.rs) | `dispatch_method`、`dispatch_inner` |
| [src/workspace/rpc_dispatch.rs](../../../crates/host/src/workspace/rpc_dispatch.rs) | `dispatch_public_rpc`、`dispatch`、`dispatch_display_read` |
| [src/workspace/scheduler.rs](../../../crates/host/src/workspace/scheduler.rs) | `subscribe_configuration_changes`、`invalidate_project_display_reads`、`event_engine` |
| [src/workspace/tests.rs](../../../crates/host/src/workspace/tests.rs) | `role_experience_uses_historical_agent_revisions_and_keeps_project_scope`、`experience_uses_one_entry_per_turn_and_hides_late_captures_after_deletion`、`experience_can_be_deleted_from_global_discussion_before_opening_a_session` |

<!-- crate-files:end -->
