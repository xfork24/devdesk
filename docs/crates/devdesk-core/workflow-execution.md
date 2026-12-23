# 工作流启动、派发与输出接纳

本专题覆盖工作流从创建冻结计划、就绪判定、步骤派发、后台意图驱动，到结构化输出解析、封存与完成规则求值的完整主路径。

## 1. 启动、授权与资源加载

- **[workflow_start.rs](../../../crates/core/src/workflow/execution/workflow_start.rs)**：工作流实例创建与初始冻结计划提交，包括面向领域实体的 `start_domain_workflow`（在同一原子事务中绑定 `DomainWorkflowBinding` 并初始化已知的零次返工额度）。
- **[workflow_resources.rs](../../../crates/core/src/workflow/evidence/workflow_resources.rs)** 与 **[workflow_commits.rs](../../../crates/core/src/workflow/evidence/workflow_commits.rs)**：按最小必要集合加载本次操作涉及的工作流、步骤、输出与控制资源，通过 `WorkflowCommit` 统一构造 `ReadSet` 见证、变更集与事件。
- **[workflow_authorization.rs](../../../crates/core/src/workflow/workflow_authorization.rs)**：校验当前调用方（`Human`、授权经理控制会话、持有代批授权的经理或确定性驱动）及控制者 `epoch` 是否具备操作权限。

## 2. 就绪性、预算、派发与子流程

| 关注点 | 模块 | 核心职责 |
|---|---|---|
| 就绪与动作资格 | [workflow_readiness.rs](../../../crates/core/src/workflow/execution/workflow_readiness.rs) | 检查上游依赖是否满足，计算 `WorkflowActionEligibility` 与 `WorkflowStepActions` |
| 预算与时间上限 | [workflow_budget.rs](../../../crates/core/src/workflow/execution/workflow_budget.rs) | 校验尝试次数、操作预算与时间窗口 |
| 材料输入与证据 | [workflow/reads/workflow_detail.rs](../../../crates/core/src/workflow/reads/workflow_detail.rs)、[workflow_material_inputs.rs](../../../crates/core/src/workflow/evidence/workflow_material_inputs.rs)、[workflow_observation_facts.rs](../../../crates/core/src/workflow/evidence/workflow_observation_facts.rs) | 从显式上游端口与输入引用收集材料；编写独立检查的步骤会读取活动领域包的 `authoring_guidance`，由工程扩展的 [prompt_contribution.rs](../../../crates/engineering/src/prompt_contribution.rs) 写入 `test_execution_policy.independent_test_self_check` |
| 步骤派发 | [workflow_dispatch.rs](../../../crates/core/src/workflow/execution/workflow_dispatch.rs) | `dispatch_step` 校验依赖/权限/预算后创建 `StepExecution`，经 `runtime_intent` 持久化 `session.open`（Agent）或 `workflow.tool.execute`（平台工具）意图 |
| 子工作流 | [workflow_children.rs](../../../crates/core/src/workflow/execution/workflow_children.rs) | 父步骤创建、关联与汇总子工作流实例，复用零次返工额度初始化 |
| 分段委托 | [workflow_segments.rs](../../../crates/core/src/workflow/execution/workflow_segments.rs) | 管理经理授权的有限节点分段委托。`prepare_human_requests` 与 `complete_instance` 受 64 操作预算和人类门禁约束 |

## 3. 后台意图与驱动执行

- **[workflow_runtime.rs](../../../crates/core/src/workflow/execution/workflow_runtime.rs)**：`pending_workflow_intents` 按分页游标拉取待处理意图，`workflow_intent_drivable` 在物理执行前二次核对执行资格，`observe_workflow_intent` 落盘观察结果。
- [workflow_driving.rs](../../../crates/core/src/workflow/execution/workflow_driving.rs) 使用资源级公开命令和持久租约（`OrchestrationLease`）推进工作流。确定性 Rust 驱动与受托经理驱动共用这些执行契约。

输入等材料命令的同批文件由 [sealed_commands.rs](../../../crates/core/src/entity/sealed_commands.rs) 预分配身份并保存有限接纳计划。单个文件观察在本地存储竞争超过重试窗口时，原调用先完成本批其余文件的原始写入尝试，再返回竞争错误；保留进行中所有权，避免恢复扫描提前接纳。重放只核对原身份文件及冻结版本，不重写文件或替换正文；缺失字节仍需核对，过期读集不能接纳。

## 4. 输出解析、封存与规则求值

1. **解析回复（[agent_output.rs](../../../crates/core/src/session/agent_output.rs)）**：从已完成的 `ConversationTurn` 解码单份结构化 JSON；允许的可识别格式修复会记录原文偏移与审计事件，且仍须经过完整交付与审批校验。
2. **输出准入与封存（[workflow_outputs.rs](../../../crates/core/src/workflow/evidence/workflow_outputs.rs)）**：`prepare_native_outputs` 要求显式的 `WorkflowOutputProof`（严格区分 Agent、平台工具与子工作流来源），核验 `status`、`summary`、端口声明、体量、`DeliveryTypeDefinition`、`spec_checks` 与生产来源，在 SQL 事务外通过 `ArtifactStore` 写入 `ArtifactSeal`，随后短事务提交 `workflow_output`。`needs_input` 进入等待输入，`blocked` 进入失败，合格 `completed` 进入 `awaiting_acceptance` 或 `waiting_confirmation`。
3. **事实采集与完成规则**从权威资源组装 `WorkflowFacts` 并调用 `domain::CompletionRule::evaluate`。`publish_workflow_rule_hints` 生成带原始版本见证的展示提示。命令准入依据实时事实重新计算规则。 [求值](../../../crates/core/src/workflow/execution/workflow_evaluation.rs) · [事实](../../../crates/core/src/workflow/evidence/workflow_facts.rs) · [规则与提示](../../../crates/core/src/workflow/planning/workflow_rules.rs)
4. **有界读取**按作用域提供经脱敏的展示投影和运行事实，直接读取本次所需数据。 [工作流详情](../../../crates/core/src/workflow/reads/workflow_detail.rs) · [工作流控制读取](../../../crates/core/src/workflow/reads/workflow_control_reads.rs) · [读模型](../../../crates/core/src/entity/read_models.rs)

相关验证：[workflows.rs](../../../crates/adapters/tests/workflows.rs)、[workflow_resource_concurrency.rs](../../../crates/adapters/tests/workflow_resource_concurrency.rs)、[v65_entity_recovery.rs](../../../crates/adapters/tests/v65_entity_recovery.rs)。架构背景见[工作流设计](../../design/workflow.md)。
