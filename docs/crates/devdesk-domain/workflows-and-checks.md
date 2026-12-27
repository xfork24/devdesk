# 工作流结构、规则与编排

本页说明工作流的静态结构、完成条件求值、计划变更、驱动策略、失败分类、时间预算与编排控制权的类型。状态迁移的并发校验与外部调度在 [devdesk-core 工作流执行](../devdesk-core/workflow-execution.md) 实现。

## 核心模块与关键类型

| 模块 | 关键类型与职责 |
|---|---|
| [workflow/mod.rs](../../../crates/domain/src/workflow/mod.rs) | `WorkflowDefinition`、`StepDefinition`、`StepExecutor`、`StepExecution`、`StepExecutionStatus`、`CompletionRule`、`WorkflowFacts` |
| [workflow_change.rs](../../../crates/domain/src/workflow/workflow_change.rs) | 计划变更草案、预览差异与变更应用契约，保留原冻结计划与历史执行谱系 |
| [workflow_driver.rs](../../../crates/domain/src/workflow/workflow_driver.rs) | 工作流驱动器的数据策略定义（面向确定性 Rust 驱动与受托 Harness 经理驱动） |
| [workflow_failure.rs](../../../crates/domain/src/workflow/workflow_failure.rs) | `ExecutionFailureDisposition`、`ExecutionFailureKind`、`ExecutionFailureEffect`（`NotApplied` / `Applied` / `Unknown`）与失败分类语义 |
| [workflow_time.rs](../../../crates/domain/src/workflow/workflow_time.rs) | 纯函数时间窗口与预算计算（由调用方注入时间戳，不读取系统时钟） |
| [orchestration.rs](../../../crates/domain/src/workflow/orchestration.rs) | `PlatformPermission`、`WorkflowController`、控制者 epoch、`OrchestrationWakeup`、`OrchestrationLease` 与不可变执行决策 |
| [approval_grant.rs](../../../crates/domain/src/workflow/approval_grant.rs) | 静默运行的代批授权：以谁的权限运行，代批的决定必须携带哪些依据 |
| [auto_plan.rs](../../../crates/domain/src/workflow/auto_plan.rs)、[obligations.rs](../../../crates/domain/src/workflow/obligations.rs)、[phases.rs](../../../crates/domain/src/workflow/phases.rs) | 自动规划提案、基础流程对自由计划的义务，以及规划阶段 |
| [improvement.rs](../../../crates/domain/src/workflow/improvement.rs)、[paired_evaluation.rs](../../../crates/domain/src/workflow/paired_evaluation.rs) | 改进请求、策略授权与配对评估合同 |
| [improvement_data.rs](../../../crates/domain/src/workflow/improvement_data.rs)、[improvement_meta.rs](../../../crates/domain/src/workflow/improvement_meta.rs) | 改进请求存储事实的类型化视图，原样往返旧字段；改进自身资产时的递归深度与权限规则 |
| [structural_improvement.rs](../../../crates/domain/src/workflow/structural_improvement.rs) | 长期工作流改进可以细化哪些已授权的步骤交接（`StructuralGrant`） |
| [workspace_mounts.rs](../../../crates/domain/src/workflow/workspace_mounts.rs) | 从基础流程学习哪些交付物可以挂载，为规划者漏写的步骤补上工作区挂载 |

## 定义、执行器与完成求值

- **`StepExecutor`**：`Agent`、`Tool`、`Workflow` 与 `Control` 四种，分别对应 Agent 会话、平台工具（kernel/extension/domain handler）、子工作流和纯控制步骤；步骤 `key` 仅用于依赖图与端口引用，不隐式映射到任何隐藏实现。
- **DAG 校验**：`lib.rs` 的 `valid_dag` 对步骤图做无环与依赖存在性校验，拓扑排序按输入顺序取首个就绪步骤，结果确定。
- **`CompletionRule::evaluate(&WorkflowFacts)`**：接收 `core` 采集并验证过来源的 `WorkflowFacts`，求值 `All`/`Any`、相等、覆盖、先后顺序、独立评审者约束、测试回执结果与人工批准条件，不查询数据库。
- **`StepExecutionStatus`**：涵盖 `queued`、`running`、`waiting_input`、`waiting_confirmation`、`awaiting_acceptance`、`completed`、`failed`、`cancelled`、`skipped` 与 `needs_reconciliation`。

## 编排权限与失败三态

- **`WorkflowController` 与 `PlatformPermission`**：声明控制者（经理或确定性驱动）持有的细粒度平台权限与代次（`epoch`）。旧代次控制者的迟到命令会被 `core` 拒绝。业务决策与人工门禁默认由 `Human` 签署；人为整个运行授予代批权限后，经理可依据绑定确切产物的通过意见代为决定，记录中保留授权来源。
- **`ExecutionFailureEffect`**：失败分为确认未生效（`NotApplied`）、已生效（`Applied`）与结果未知（`Unknown`）。`Unknown` 先进入只读核对，避免重复执行带外部副作用的步骤。

相关验证：`crates/domain/src/workflow/mod.rs` 内联纯规则测试、[configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs)、[workflows.rs](../../../crates/adapters/tests/workflows.rs)、本包的 [auto_plan.rs](../../../crates/domain/tests/auto_plan.rs) 与 [structural_improvement.rs](../../../crates/domain/tests/structural_improvement.rs)。架构设计见[工作流设计](../../design/workflow.md)。
