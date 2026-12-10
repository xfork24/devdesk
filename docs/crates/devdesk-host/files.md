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
| [src/domains.rs](../../../crates/host/src/domains.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（`ProjectReader`、`domain.*`、`/domain-events`、`/domain-assets/`） |
| [src/event_hub.rs](../../../crates/host/src/event_hub.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（`EventHub`、`BrowserEventBudget` 4 流预算） |
| [src/governance.rs](../../../crates/host/src/governance.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/history_tests.rs](../../../crates/host/src/history_tests.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（多库历史隔离与运营分页回归测试） |
| [src/integrations.rs](../../../crates/host/src/integrations.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/lifecycle.rs](../../../crates/host/src/lifecycle.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md)（`Lifecycle`、`Ticket`、`Admission`） |
| [src/loading_performance.rs](../../../crates/host/src/loading_performance.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（显式离线冷加载性能基准） |
| [src/main.rs](../../../crates/host/src/main.rs) | [HTTP、认证、SSE 与 CLI 入口](http-and-security.md)（11 条 HTTP 路由、认证中间件与 CLI 子命令） |
| [src/model_providers.rs](../../../crates/host/src/model_providers.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/performance_history.rs](../../../crates/host/src/performance_history.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（性能基准用类型化历史夹具） |
| [src/performance_repository.rs](../../../crates/host/src/performance_repository.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（测试用私有本地仓库种子） |
| [src/permission_resources.rs](../../../crates/host/src/permission_resources.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/runtime_reads.rs](../../../crates/host/src/runtime_reads.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/runtime_setup.rs](../../../crates/host/src/runtime_setup.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) |
| [src/templates.rs](../../../crates/host/src/templates.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（模板目录与全量重置作业编排） |
| [src/workflow_live.rs](../../../crates/host/src/workflow_live.rs) | [领域包目录、模板编排与性能回归](domains-and-templates.md)（工作流实时调度验证） |
| [src/workspace.rs](../../../crates/host/src/workspace.rs) | [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md)、[后台调度与跨项目协调](background-scheduling.md) |

<!-- crate-files:end -->
