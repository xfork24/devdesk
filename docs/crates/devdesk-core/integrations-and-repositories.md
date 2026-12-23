# 外部集成、凭据与仓库调度

本专题说明 `devdesk-core` 如何编排外部 HTTP/MCP 工具接入、凭据候选更新、运行环境安装登记以及仓库异步操作。

通用工具调用与凭据更新使用 `core` 的 `ToolExecutor`、`CredentialCandidates` 等端口。工程扩展在自己的 crate 声明 `Git`、`Tests`、`PullRequests`，并经 L0 扩展机制参加调度。 [通用外部接入](../devdesk-adapters/external-integrations.md) · [工程端口](../../../crates/engineering/src/extension/ports.rs) · [工程执行适配器](../devdesk-engineering-adapters/overview.md)

## 1. 外部集成与工具调用

| 模块 | 职责与边界 |
|---|---|
| [integrations.rs](../../../crates/core/src/integration/integrations.rs) | 固定讨论或执行采用的外部来源、项目账户绑定与授权作用域；定义存在不代表当前项目已授权 |
| [integration_operations.rs](../../../crates/core/src/integration/integration_operations.rs) | 编排外部服务目录发现（OpenAPI/MCP）、Skill 包导入与状态核对操作 |
| [tool_creation.rs](../../../crates/core/src/integration/tool_creation.rs) | 构造已校验的 `PreparedConfiguredTool`，冻结输入映射、Schema 约束与认证绑定 |
| [tool_calls.rs](../../../crates/core/src/integration/tool_calls.rs) | 管理外部工具调用生命周期（派发、轮询、核对、取消）与回执记录；写请求超时后强制保留 `Unknown` 进入只读核对，不假定远端自动回滚 |

## 2. 凭据更新与运行安装登记

- **[credential_updates.rs](../../../crates/core/src/configuration/runtime/credential_updates.rs)**：管理凭据候选更新的应用身份与原子切换。新凭据先通过 `CredentialCandidates` 落入不可变候选引用，再提交权威绑定；既有运行会话继续沿用旧引用，不被热替换。
- **[runtime_registry.rs](../../../crates/core/src/configuration/runtime/runtime_registry.rs)**：管理不可变运行环境安装（Harness/Sandbox 镜像与协议验证报告）的登记，带唯一身份与缺席守卫，供 `SessionResources` 在启动会话时核验复用。

## 3. 仓库操作准备、执行与投影

- **[repository_runtime.rs](../../../crates/engineering/src/repository/repository_runtime.rs)** 在后台 `Extensions` 阶段读取通用扩展账本中的仓库意图，调用工程适配器并持久化回执。
- **[provisioning.rs](../../../crates/engineering/src/repository/provisioning.rs)** 与 **[prepared.rs](../../../crates/engineering/src/repository/prepared.rs)** 负责项目仓库的准备与已准备仓库的接入。

相关验证：[integration_operations.rs](../../../crates/adapters/tests/integration_operations.rs)、[tool_integrations.rs](../../../crates/adapters/tests/tool_integrations.rs)、[credential_updates.rs](../../../crates/adapters/tests/credential_updates.rs)、[runtime_registry.rs](../../../crates/adapters/tests/runtime_registry.rs)、[delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)。
