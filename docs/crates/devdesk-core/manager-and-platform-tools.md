# 团队主管与平台工具

本专题涵盖受托经理 Agent（Workflow Controller）的编排权限、事件唤醒机制、经理工作台只读/治理工具，以及所有平台工具（Kernel / Extension / Domain Handler）的受控执行管道。

## 1. 工具调用的统一接入链路

1. 适配器将各 Harness 的动态工具请求（Codex/DSH 原生工具调用、Pi RPC 扩展或 OpenCode/mcode/ZCode 的 MCP 桥）转为 `ConversationObservation::ToolCall`。
2. **[provider_tools.rs](../../../crates/core/src/session/provider_tools.rs)** 与 **[controller_calls.rs](../../../crates/core/src/workflow/controller/controller_calls.rs)** 将调用严格绑定到当前授权的 `Session`、`ConversationTurn`、调用 ID 与冻结权限，绝不把模型参数里的 `project_id` 或 `actor` 当作可信身份。
3. **[platform_tools.rs](../../../crates/core/src/platform/platform_tools.rs)** 结合 `PlatformRegistry`（[handler_registry.rs](../../../crates/spi/src/extensions/handler_registry.rs)）和已采用的 `ToolDefinition` 路由到具体处理器；存在 Rust handler 但未在当前 Capability 中采用的工具无法被模型调用。完整工具清单见[工具与原语参考](../../design/reference/tools-and-primitives.md)。
4. **[platform_replies.rs](../../../crates/core/src/platform/platform_replies.rs)** 将工具回执绑定回原 `call_id` 与供应商请求身份，再经 `ports::Harness::answer_tool_call` 回复给模型。

## 2. 两组经理工具能力

| 能力组 | 定义模块 | 核心作用 |
|---|---|---|
| `control_tools()`（`ToolCategory::Control`） | [controllers.rs](../../../crates/core/src/workflow/controller/controllers.rs) | 根/子工作流检查、派发、接纳、返工、重试、分段委托（`workflow.segment.dispatch`）、等待事件（`workflow.controller.wait`）与人工决定请求 |
| `manager_tools()`（`ToolCategory::Manager`） | [manager_workspace.rs](../../../crates/core/src/workflow/controller/manager_workspace.rs) | 项目概览、记录/产物分块读取（含摘要校验与凭据字段脱敏）、配置查询/变更预览与应用、`spec.lint` 检查 |

- `ManagerServices` 向经理工作台注入共享配置 Engine 与 `ProjectInventory`。工作台只读/配置能力与根工作流调度权分别授权；普通步骤 Agent 获得部分读取工具，不代表其成为工作流控制者。
- **[orchestration.rs](../../../crates/core/src/workflow/controller/orchestration.rs)**：管理冻结计划发布、有界控制读取与 `read_workflow_outputs`（下游只从显式配置端口读取产物，而非按任意文件名搜索）。

## 3. 经理生命周期、事件投递与实体创建

- **[controller_definitions.rs](../../../crates/core/src/workflow/controller/controller_definitions.rs)**：仅从完整源目录与显式工作/根事实推导控制者配置，不扫描运行历史。
- **[controller_events.rs](../../../crates/core/src/workflow/controller/controller_events.rs)** 与 **[controller_runtime.rs](../../../crates/core/src/workflow/controller/controller_runtime.rs)**：持久化待投递控制事件并由 `drive_controllers` 推进 `conversation.send`，浏览器离线不影响后台经理继续。控制者 `epoch` 与会话绑定拒绝旧控制者的迟到命令。
- **[controller_lifecycle.rs](../../../crates/core/src/workflow/controller/controller_lifecycle.rs)**、**[controller_interactions.rs](../../../crates/core/src/workflow/controller/controller_interactions.rs)** 与 **[controller_interaction_reads.rs](../../../crates/core/src/workflow/controller/controller_interaction_reads.rs)**：处理人工接管/换任经理（后继快照走不可变产物封存）以及基于权威工作流资源的人类交互材料投影。
- **领域实体与工作流启动**：经理或工作流步骤通过内核平台工具 **`entities.create`**（在 [platform_facts.rs](../../../crates/core/src/platform/platform_facts.rs) 登记并处理）创建受领域包 Schema 校验的 `domain_entity`，并通过 [workflow_start.rs](../../../crates/core/src/workflow/execution/workflow_start.rs) 的 **`start_domain_workflow`**（以及 `workflow.start` / 子工作流创建）在同一原子事务中绑定 `DomainWorkflowBinding` 并初始化零次返工额度。历史上硬编码的 `feature.create` 已完全退役。
- **跨项目委托**：[workflow/delegation/](../../../crates/core/src/workflow/delegation/mod.rs) 提供同一 Host 内的持久交接。双方各自只提交本项目数据库，发送方凭稳定的接收身份和命令键安全重投。Host 侧接口与传输见 [domains/delegation.rs](../../../crates/host/src/domains/delegation.rs)。
- **代批授权**：[workflow/approval/](../../../crates/core/src/workflow/approval/mod.rs) 允许人为整个运行授予一次静默审批，此后经理依据绑定确切输出的通过意见代为决定。没有有效授权时，人工门禁规则不变。
- **分段委托与正常回收合并**：`workflow.segment.dispatch` 的 `prepare_human_requests` 与 `complete_instance` 选项默认关闭，分别受权限、64 操作预算与人类门禁约束；[workflow/execution/workflow_segments.rs](../../../crates/core/src/workflow/execution/workflow_segments.rs) 复用精确审批材料投影，并允许对已授权的正常 worker 静止与停止证明事件做无损合并（不跳过任何输出校验与失败通知）。

## 4. 平台工具多阶段执行管道

平台工具不是简单的同步壳调用，而是拆分为可恢复的状态机：

| 模块 | 阶段职责 |
|---|---|
| [platform_preparation.rs](../../../crates/core/src/platform/platform_preparation.rs) | 构造带唯一 `operation_id` 的固定请求，校验 `ToolSemantics`（如网络/只读/运行租约）与 `operation_evidence` |
| [platform_facts.rs](../../../crates/core/src/platform/platform_facts.rs) | 读取本次平台调用所需的有界资源事实，处理 `entities.create` 等内核写入准备 |
| [platform_reads.rs](../../../crates/core/src/platform/platform_reads.rs) | 基于精确源合同与选中记录执行只读平台查询 |
| [platform_runtime.rs](../../../crates/core/src/platform/platform_runtime.rs) | 在 SQL 事务外执行物理调用；工程操作经 `PlatformExtension` 交给 L1 的 `Git`/`Tests`/`PullRequests` 端口 |
| [platform_publish.rs](../../../crates/engineering/src/platform/platform_publish.rs)、[platform/delivery/mod.rs](../../../crates/engineering/src/platform/delivery/mod.rs)、[platform/delivery/projection.rs](../../../crates/engineering/src/platform/delivery/projection.rs) | 准备并验证源发布、代码投影交付与远端 PR 门禁证据 |
| [platform_observations.rs](../../../crates/core/src/platform/platform_observations.rs)、[platform_reconciliation.rs](../../../crates/core/src/platform/platform_reconciliation.rs) | 接纳实际物理观察结果，按 `ReconciliationKind` 对未知副作用执行只读核对 |
| [platform_cleanup.rs](../../../crates/engineering/src/platform/platform_cleanup.rs) | 为测试容器处置颁发一次性清理授权，缺失回执时仅做只读核对而不重复清理 |

原生 Agent 已停止且其步骤已失败时，内部的只读平台调用仍可能停在 `needs_reconciliation`。已认证的本机操作员可通过现有 `tool.call.reconcile`，以原调用 ID、`expected_revision`、`resolution: "inspect"` 和 `reason` 检查原意图中冻结的本地结果。具名项目角色沿用原权限矩阵，不能直接修改工具调用。该入口仅接受 `PlatformAction::Value`，拒绝调用方提交回执，以及含业务更新、代码头、写入栅栏、操作许可或额外领域校验的计划。外部读取及写入继续按原工作流核对。

核对要求原项目、执行、会话、轮次和 Worker 的停止及撤权证明，保留原业务版本，并原子保存新核对依据、冻结值观察和调用回执。原错误观察及失败步骤保持可追溯；恢复读取不代表 Agent 完成了交付，不回复已停止的模型，也不重发输入。后续执行仍通过正常步骤重试。

若超时发生在输入封存和 Turn 接纳之前，现有 `workflow.execution.reconcile` 的 `inspect` 路径可以核对这份原输入意图。它要求确切的冻结路由、合同和输入序号，封存记录及接纳记录均不存在，没有活动 Worker、输入或未决平台调用，并存在原执行停止记录。全部版本与缺席事实须原子验证，才能将该次输入归为 `input_not_started`。已有工作区检查点能恢复同一原执行时，优先沿用原检查点恢复。已封存、已接纳或证明变化时继续沿原核对路径处理，不能仅凭缺少 Turn ID 推断未执行。原预算及历史保留，后续使用正常新执行重试。实现见 [unstarted_input.rs](../../../crates/core/src/workflow/recovery/reconciliation/unstarted_input.rs)。

相关验证：[manager_workspace.rs](../../../crates/adapters/tests/manager_workspace.rs)、[orchestration.rs](../../../crates/adapters/tests/orchestration.rs)、[entities_create.rs](../../../crates/adapters/tests/entities_create.rs)、[controller_event_tests.rs](../../../crates/core/src/workflow/controller/controller_event_tests.rs)、[controller_automation_event_tests.rs](../../../crates/core/src/workflow/controller/controller_automation_event_tests.rs)。
