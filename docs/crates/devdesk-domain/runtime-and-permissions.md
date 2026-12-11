# 运行环境、会话、权限与接入

本专题定义跨模块传递的会话交互、Agent 任务、运行环境安装、模型服务商、双层权限规则及外部集成数据契约。实际容器、进程通信与钥匙串操作在 [devdesk-adapters](../devdesk-adapters/overview.md) 实现。

## 会话、任务与上下文

| 模块 | 关键类型与职责 |
|---|---|
| [conversation.rs](../../../crates/domain/src/agents/conversation.rs) | `SessionScope`、`SessionLifecycle`、`ConversationTurn`、`ConversationEvent`、`ConversationEventKind`、`MessageMode`、`PendingInteraction`、`InteractionKind`、`Proposal` |
| [agent_task.rs](../../../crates/domain/src/agent_task.rs) | `ConfiguredAgentTask`：发给受管 Agent 的单轮结构化任务输入，绑定原会话、执行 ID 与冻结配置，不靠工作目录或模型名推断归属 |
| [agent_context.rs](../../../crates/domain/src/agent_context.rs) | Agent 可引用的上下文条目、经验引用与只读知识视图类型；经验引用仅授权读取该显式条目，不等于源项目任意访问权 |

## 运行环境、6 种 Harness 与执行配方

- **[execution.rs](../../../crates/domain/src/execution/execution.rs)**：版本化运行定义（`Harness`、`Sandbox`）与具体执行实例（`ExecutionInstance`、`RuntimeExecution`、`RuntimeBinding`、`FrozenResourceHandle`、`FrozenCode`）。
- **[runtime.rs](../../../crates/domain/src/execution/runtime.rs)**：
  - **`HarnessProvider`**：枚举全部 6 种受支持的 Harness 提供方——`Codex`、`Dsh`、`Pi`、`Opencode`、`Mcode`、`Zcode`。
  - **`HarnessTraits`**：描述每种提供方的静态特征（协议家族、会话历史归属、工具桥传输等），与运行期由适配器上报的 `DriverCapabilities` 共同决定可用能力。
- **[execution_recipe.rs](../../../crates/domain/src/execution/execution_recipe.rs)**：将 Harness 安装输入与 Sandbox 基础镜像编译为确定性的 `ExecutionRecipe` 与内容摘要，防止同名镜像跳过完整性检查。
- **[model_provider.rs](../../../crates/domain/src/model_provider.rs)**：`ProviderFacts`、模型服务商连接路由、凭据引用键与容量/路由规则。

## 双层权限模型

- **[permission_profile.rs](../../../crates/domain/src/permission_profile.rs)**：定义权限 Profile 结构、文件系统/网络/工具规则及合法性约束。
- **[permission.rs](../../../crates/domain/src/permissions/permission.rs)**：定义权限分配、目标绑定与执行期落盘校验要求。

Harness 层权限（限制程序与原生工具）与 Sandbox 层权限（限制容器挂载与网络）是两道独立边界：放宽或替换其中一层不会自动取消另一层约束；若当前平台无法完整落实所选规则，适配器必须拒绝启动而非降级放行。

## 外部集成契约（[integrations.rs](../../../crates/domain/src/execution/integrations.rs)）

定义外部服务来源（HTTP/OpenAPI、MCP、Skill 包）、项目级账户与 OAuth 绑定、工具定义（Schema/输入映射）以及 `ToolReceipt`。新增集成协议需同步修改本模块、`schemas/`、`devdesk-core` 校验路径与 `devdesk-adapters` 执行器，仅新增枚举变体不足以投入生产。

相关验证：[agent_capabilities.rs](../../../crates/adapters/tests/agent_capabilities.rs)、[permission_profiles.rs](../../../crates/adapters/tests/permission_profiles.rs)、[tool_integrations.rs](../../../crates/adapters/tests/tool_integrations.rs)。架构背景见[Agent 运行时设计](../../design/agent-runtime.md)与[安全设计](../../design/security.md)。
