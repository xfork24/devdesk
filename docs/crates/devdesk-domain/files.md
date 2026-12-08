# `devdesk-domain` 文件索引

返回 [domain 概览](overview.md)。本表用于按文件名定位源码；理解模块关系与约束请先阅读概览中的 4 篇专题。

由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/domain/Cargo.toml) | Crate 清单（纯领域依赖，无 I/O / 异步运行时） |
| [src/agent_context.rs](../../../crates/domain/src/agent_context.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/agent_task.rs](../../../crates/domain/src/agent_task.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/agents.rs](../../../crates/domain/src/agents.rs) | [配置源、引用图与规范](configuration-and-sources.md) |
| [src/artifact.rs](../../../crates/domain/src/artifact.rs) | [工作归属、产物与工程契约](work-and-materials.md) |
| [src/configuration.rs](../../../crates/domain/src/configuration.rs) | [配置源、引用图与规范](configuration-and-sources.md) |
| [src/configuration_graph.rs](../../../crates/domain/src/configuration_graph.rs) | [配置源、引用图与规范](configuration-and-sources.md) |
| [src/configuration_usages.rs](../../../crates/domain/src/configuration_usages.rs) | [配置源、引用图与规范](configuration-and-sources.md)（精确修订的只读反向引用） |
| [src/conversation.rs](../../../crates/domain/src/conversation.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/deliverable.rs](../../../crates/domain/src/deliverable.rs) | [工作归属、产物与工程契约](work-and-materials.md) |
| [src/execution.rs](../../../crates/domain/src/execution.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md)（版本化运行定义与执行实例） |
| [src/execution_recipe.rs](../../../crates/domain/src/execution_recipe.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md)（Harness/Sandbox 配方编译） |
| [src/governance.rs](../../../crates/domain/src/governance.rs) | [配置源、引用图与规范](configuration-and-sources.md)（版本化配置治理与冻结工作流契约） |
| [src/integrations.rs](../../../crates/domain/src/integrations.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/lib.rs](../../../crates/domain/src/lib.rs) | [工作归属、产物与工程契约](work-and-materials.md)（`MaterialOwner`、`EngineeringState`、`Error`、`valid_dag`） |
| [src/model_provider.rs](../../../crates/domain/src/model_provider.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/orchestration.rs](../../../crates/domain/src/orchestration.rs) | [工作流结构、规则与编排](workflows-and-checks.md)（`PlatformPermission`、`WorkflowController`） |
| [src/permission.rs](../../../crates/domain/src/permission.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/permission_profile.rs](../../../crates/domain/src/permission_profile.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md) |
| [src/repository.rs](../../../crates/domain/src/repository.rs) | [工作归属、产物与工程契约](work-and-materials.md)（仓库、工作副本与变更请求契约） |
| [src/runtime.rs](../../../crates/domain/src/runtime.rs) | [运行环境、会话、权限与接入](runtime-and-permissions.md)（6 种 `HarnessProvider` 与 `HarnessTraits`） |
| [src/source.rs](../../../crates/domain/src/source.rs) | [配置源、引用图与规范](configuration-and-sources.md) |
| [src/spec_checks.rs](../../../crates/domain/src/spec_checks.rs) | [工作归属、产物与工程契约](work-and-materials.md) |
| [src/standards.rs](../../../crates/domain/src/standards.rs) | [配置源、引用图与规范](configuration-and-sources.md)（`WorkReference`、`domain_entity_key`） |
| [src/template_catalog.rs](../../../crates/domain/src/template_catalog.rs) | [配置源、引用图与规范](configuration-and-sources.md)（模板目录成员关系） |
| [src/testing.rs](../../../crates/domain/src/testing.rs) | [工作归属、产物与工程契约](work-and-materials.md)（冻结测试命令与验证发现契约） |
| [src/workflow.rs](../../../crates/domain/src/workflow.rs) | [工作流结构、规则与编排](workflows-and-checks.md) |
| [src/workflow_change.rs](../../../crates/domain/src/workflow_change.rs) | [工作流结构、规则与编排](workflows-and-checks.md) |
| [src/workflow_driver.rs](../../../crates/domain/src/workflow_driver.rs) | [工作流结构、规则与编排](workflows-and-checks.md)（驱动器数据策略） |
| [src/workflow_failure.rs](../../../crates/domain/src/workflow_failure.rs) | [工作流结构、规则与编排](workflows-and-checks.md) |
| [src/workflow_time.rs](../../../crates/domain/src/workflow_time.rs) | [工作流结构、规则与编排](workflows-and-checks.md) |

<!-- crate-files:end -->
