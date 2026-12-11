# 返工、计划变更与故障恢复

本专题覆盖工作流启动后的全部演进、人工例外处理、返工重试、计划变更与异常核对路径。贯穿始终的铁律是：**保留原冻结输入、原拒绝与原物理操作身份**，绝不把新尝试与历史执行混为一谈，也绝不在外部结果未知时盲目重发副作用。

## 1. 评审例外、返工与重试

| 场景 | 模块 | 核心机制与不变量 |
|---|---|---|
| 人工评审与例外签署 | [workflow_review.rs](../../../crates/core/src/workflow/planning/workflow_review.rs) | 针对精确产物的确认、拒绝与例外签署；经理仅可发起提议/请求，只有真实 `Human` 可签署批准 |
| 拒绝后的受控返工 | [workflow_rework.rs](../../../crates/core/src/workflow/planning/workflow_rework.rs) | 计算返工影响范围、消费原拒绝记录并检查共享返工额度，保持新旧执行谱系清晰可追溯 |
| 技术失败重试 | [workflow/recovery/retries.rs](../../../crates/core/src/workflow/recovery/retries.rs) | 仅在允许重试且预算充足时按原冻结条件发起新尝试；等待核对的步骤须先核验原执行停止证明与已落盘工作区 |
| 前驱草稿继承 | [workflow/recovery/retry_drafts.rs](../../../crates/core/src/workflow/recovery/retry_drafts.rs) | 允许重试读取前驱尝试留下的精确草稿；草稿不具备正式 `workflow_output` 溯源，也不能单独满足任何完成规则 |
| 修复尝试去重与升级 | [workflow/recovery/repair_attempts.rs](../../../crates/core/src/workflow/recovery/repair_attempts.rs) | 通过 `repair_attempt_id`、`action_digest` 防止重复修复环路，必要时触发 `workflow_notice_escalation` 升级提醒 |
| 独立测试失败自动回溯 | [workflow/recovery/test_recovery.rs](../../../crates/core/src/workflow/recovery/test_recovery.rs) | 允许经理在原冻结计划内重新打开“经独立测试执行器观测失败”的生产步骤；模型自然语言陈述绝不充当测试回执 |
| 候选测试证据读取 | [candidate_test_evidence.rs](../../../crates/engineering/src/testing/candidate_test_evidence.rs) | 为交付计划声明的建议步骤提供只读候选测试证据投影 |

## 2. 两阶段计划变更

- **[workflow_change_preview.rs](../../../crates/core/src/workflow/planning/workflow_change_preview.rs)**：在不修改运行态的前提下计算目标变更影响的步骤集合、依赖端口变化、`operation_evidence` 差异与需要停止的活跃执行，生成供审阅的确定性预览。
- **[workflow_change_commit.rs](../../../crates/core/src/workflow/planning/workflow_change_commit.rs)**：应用前核对所有受影响执行已安全停止或失去写权限，并验证原计划与控制版本未漂移；提交后完整保留旧计划与历史结果，不改写既有拒绝记录。
- **[workflow_controls.rs](../../../crates/core/src/workflow/execution/workflow_controls.rs)** 与 **[workflow_execution_controls.rs](../../../crates/core/src/workflow/execution/workflow_execution_controls.rs)**：处理工作流暂停、恢复、取消、步骤停止与继续控制，保留原始草案与原生资源版本守卫。

## 3. 核对、重启恢复与交付迁移

- **[reconciliation/mod.rs](../../../crates/core/src/workflow/recovery/reconciliation/mod.rs)**：当步骤进入 `needs_reconciliation` 时，依据原 `operation_id` 与适配器只读检查核对外部副作用的真实终态（`Applied` / `NotApplied` / `Unknown`）。
- **[bootstrap_recovery.rs](../../../crates/core/src/runtime/bootstrap_recovery.rs)** 与 **[runtime_callbacks.rs](../../../crates/core/src/runtime/runtime_callbacks.rs)**：Host 重启后的有界恢复——允许重新接纳已经持久化的观察记录，但“缺少观察记录”绝不自动重新授权外部 I/O。
- **[delivery_recovery/recovery.rs](../../../crates/engineering/src/delivery_recovery/recovery.rs)** 与 **[publication_retry.rs](../../../crates/engineering/src/delivery_recovery/publication_retry.rs)**：处理工程交付与发布的断线恢复；显式重试可沿同一精确谱系采纳已完成的物理发布结果，同时完整保留历史取消与物理操作身份。
- **[platform/delivery/migration.rs](../../../crates/engineering/src/platform/delivery/migration.rs)**：人工发起的交付传输迁移——保留逻辑工作项与全部上游源证据，仅替换发布载体及其下游确认决策。
- **[workflow/execution/workflow_evaluation.rs](../../../crates/core/src/workflow/execution/workflow_evaluation.rs)**：从原始观察值提取有界失败消息。

相关验证：[workflow_resource_concurrency.rs](../../../crates/adapters/tests/workflow_resource_concurrency.rs)、[publication_retry.rs](../../../crates/adapters/tests/publication_retry.rs)、[delivery_migration.rs](../../../crates/adapters/tests/delivery_migration.rs)、[v65_entity_recovery.rs](../../../crates/adapters/tests/v65_entity_recovery.rs)。架构背景见[数据与恢复设计](../../design/data-and-recovery.md)。
