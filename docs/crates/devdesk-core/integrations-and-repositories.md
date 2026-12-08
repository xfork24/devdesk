# 外部集成、凭据与仓库调度

本专题说明 `devdesk-core` 如何编排外部 HTTP/MCP 工具接入、凭据候选更新、运行环境安装登记以及仓库异步操作。

> **适配器归属提示**：本层仅依赖 `ports::ToolExecutor`、`ports::CredentialCandidates`、`ports::Git`、`ports::Tests` 与 `ports::PullRequests` 抽象接口。HTTP/MCP/OAuth 与凭据的外部实现在 [devdesk-adapters 外部接入](../devdesk-adapters/external-integrations.md) 与 [凭据与权限](../devdesk-adapters/credentials-and-permissions.md)；**Git、GitHub PR 与项目测试的具体执行适配器已独立位于 [devdesk-engineering-adapters](../devdesk-engineering-adapters/overview.md)**。

## 1. 外部集成与工具调用

| 模块 | 职责与边界 |
|---|---|
| [integrations.rs](../../../crates/core/src/integrations.rs) | 固定讨论或执行采用的外部来源、项目账户绑定与授权作用域；定义存在不代表当前项目已授权 |
| [integration_operations.rs](../../../crates/core/src/integration_operations.rs) | 编排外部服务目录发现（OpenAPI/MCP）、Skill 包导入与状态核对操作 |
| [tool_creation.rs](../../../crates/core/src/tool_creation.rs) | 构造已校验的 `PreparedConfiguredTool`，冻结输入映射、Schema 约束与认证绑定 |
| [tool_calls.rs](../../../crates/core/src/tool_calls.rs) | 管理外部工具调用生命周期（派发、轮询、核对、取消）与回执记录；写请求超时后强制保留 `Unknown` 进入只读核对，不假定远端自动回滚 |

## 2. 凭据更新与运行安装登记

- **[credential_updates.rs](../../../crates/core/src/credential_updates.rs)**：管理凭据候选更新的应用身份与原子切换。新凭据先通过 `CredentialCandidates` 落入不可变候选引用，再提交权威绑定；既有运行会话继续沿用旧引用，不被热替换。
- **[runtime_registry.rs](../../../crates/core/src/runtime_registry.rs)**：管理不可变运行环境安装（Harness/Sandbox 镜像与协议验证报告）的登记，带唯一身份与缺席守卫，供 `SessionResources` 在启动会话时核验复用。

## 3. 仓库操作准备、执行与投影

- **[repository_dispatch.rs](../../../crates/core/src/repository_dispatch.rs)**：校验原仓库上下文、工作区槽位与版本守卫，持久化带唯一 `operation_id` 的仓库操作意图。
- **[repository_runtime.rs](../../../crates/core/src/repository_runtime.rs)**：在后台 `Repositories` 阶段读取待执行仓库意图，经 `ports::Git` / `ports::PullRequests` 调用具体工程适配器，并记录受信任端口返回的物理回执。
- **[repository_projection.rs](../../../crates/core/src/repository_projection.rs)**：将受信任的仓库与交付回执原子投影为项目应用视图，绝不采信模型文本声称的 commit 或合并状态。
- **[repository_updates.rs](../../../crates/core/src/repository_updates.rs)**：维护显式仓库元数据准备上下文与版本见证。

相关验证：[integration_operations.rs](../../../crates/adapters/tests/integration_operations.rs)、[tool_integrations.rs](../../../crates/adapters/tests/tool_integrations.rs)、[credential_updates.rs](../../../crates/adapters/tests/credential_updates.rs)、[runtime_registry.rs](../../../crates/adapters/tests/runtime_registry.rs)、[repository_dispatch.rs](../../../crates/adapters/tests/repository_dispatch.rs)、[repository_projection.rs](../../../crates/adapters/tests/repository_projection.rs)、[delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)。
