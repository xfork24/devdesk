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
| 独立测试失败自动回溯 | [workflow/recovery/check_recovery.rs](../../../crates/core/src/workflow/recovery/check_recovery.rs) | 允许经理在原冻结计划内重新打开“经独立测试执行器观测失败”的生产步骤；模型自然语言陈述绝不充当测试回执 |
| 服务商限流等待 | [workflow/recovery/provider_waits.rs](../../../crates/core/src/workflow/recovery/provider_waits.rs) | 服务商拒绝服务时由 Host 挂起原执行并在恢复后继续，不计失败，也不消耗重试、返工或时间预算；暂停、取消和接管始终优先 |
| 回复格式修复 | [workflow/recovery/output_repair.rs](../../../crates/core/src/workflow/recovery/output_repair.rs) | 工作已完成但回复外层格式有缺陷时，把诊断和位置发回原会话，只要求补交缺陷部分 |
| 同因重试与矛盾证据 | [workflow/recovery/same_cause.rs](../../../crates/core/src/workflow/recovery/same_cause.rs)、[workflow/recovery/contradiction.rs](../../../crates/core/src/workflow/recovery/contradiction.rs) | 已报告缺口的步骤没有新依据时不再重跑；机器执行失败或其他岗位的否定结论可推翻已通过的评审，在返工额度内退回生产步骤 |
| 候选测试证据读取 | [candidate_test_evidence.rs](../../../crates/engineering/src/testing/candidate_test_evidence.rs) | 为交付计划声明的建议步骤提供只读候选测试证据投影 |

## 2. 两阶段计划变更

- **[workflow_change_preview.rs](../../../crates/core/src/workflow/planning/workflow_change_preview.rs)**：在不修改运行态的前提下计算目标变更影响的步骤集合、依赖端口变化、`operation_evidence` 差异与需要停止的活跃执行，生成供审阅的确定性预览。
- **[workflow_change_commit.rs](../../../crates/core/src/workflow/planning/workflow_change_commit.rs)**：应用前核对所有受影响执行已安全停止或失去写权限，并验证原计划与控制版本未漂移；提交后完整保留旧计划与历史结果，不改写既有拒绝记录。
- **[runtime_adoption.rs](../../../crates/core/src/workflow/planning/runtime_adoption.rs)** 与 **[runtime_change.rs](../../../crates/core/src/workflow/planning/runtime_change.rs)**：在安全点把运行中的根流程、活动子流程和经理一并切换到项目当前保存的 Harness 与模型，不改图、输入、权限和岗位身份；[carried_decisions.rs](../../../crates/core/src/workflow/planning/carried_decisions.rs) 保留已有的人工决定。
- **[workflow_controls.rs](../../../crates/core/src/workflow/execution/workflow_controls.rs)** 与 **[workflow_execution_controls.rs](../../../crates/core/src/workflow/execution/workflow_execution_controls.rs)**：处理工作流暂停、恢复、取消、步骤停止与继续控制，保留原始草案与原生资源版本守卫。

## 3. 核对、重启恢复与交付迁移

- **[reconciliation/mod.rs](../../../crates/core/src/workflow/recovery/reconciliation/mod.rs)**：当步骤进入 `needs_reconciliation` 时，依据原 `operation_id` 与适配器只读检查核对外部副作用的真实终态（`Applied` / `NotApplied` / `Unknown`）。
- **[bootstrap_recovery.rs](../../../crates/core/src/runtime/bootstrap_recovery.rs)** 与 **[runtime_callbacks.rs](../../../crates/core/src/runtime/runtime_callbacks.rs)**：Host 重启后的有界恢复——允许重新接纳已经持久化的观察记录，但“缺少观察记录”绝不自动重新授权外部 I/O。
- **[delivery_recovery/recovery.rs](../../../crates/engineering/src/delivery_recovery/recovery.rs)** 与 **[publication_retry.rs](../../../crates/engineering/src/delivery_recovery/publication_retry.rs)**：处理工程交付与发布的断线恢复；显式重试可沿同一精确谱系采纳已完成的物理发布结果，同时完整保留历史取消与物理操作身份。
- **[platform/delivery/migration.rs](../../../crates/engineering/src/platform/delivery/migration.rs)**：人工发起的交付传输迁移——保留逻辑工作项与全部上游源证据，仅替换发布载体及其下游确认决策。
- **[workflow/execution/workflow_evaluation.rs](../../../crates/core/src/workflow/execution/workflow_evaluation.rs)**：从原始观察值提取有界失败消息。

## 4. 从运行反馈改进后续任务

[改进策略](../../../crates/core/src/workflow/improvement/intake.rs)将基线、允许变化的内容、提案人和独立评审人冻结在项目内。个人工作方法支持从 `@new` 开始，使用 `@baseline` 指定原工作流验收。流程参数改进可将提案、独立评审、反馈三个工作流引用同时填为 `@kernel`。此模式只能修改授权清单中的现有工具参数，不能改变人审、步骤结构或发布策略。

[内核模板](../../../crates/core/src/workflow/improvement/personal.rs)分别解析提案人与评审人所绑定的 Harness 权限。提案、独立评审与反馈都使用只读执行环境，并遵循项目调度权限。两个岗位可以使用不同的模型和 Harness。若无法满足权限或独立评审条件，策略配置会失败。

新模板按冻结证据提案和评审。每个模板步骤最多 6 轮、600 秒，配对试验的总耗时和用量预算另外登记。签收说明只描述已证实的结果。提案人以 `proposal_output.agent_revision_id` 为准，采用执行者看 `adoption.actor`，人工决定另有正式回执。候选、审批及回退预演各有自己的摘要。原 Agent 的自然语言说明不能替代这些结构化记录，也不能代替后续业务验收。

个人方法模板 `rsi/v5` 和流程模板 `rsi/workflow/v3` 明确了成功交付的顶层字段。模板版本与岗位、权限共同形成来源身份。已冻结的策略继续指向原修订。新策略初始化时创建缺少的来源，同一身份下内容有差异会拒绝。回放不重新生成旧任务说明。独立评审可根据每条观察的 `step`、`port` 和 `pointer` 区分同一交付中多个字段的核验结果，无需披露留验输入和预期答案。历史回执可不含 `pointer`。

[配对评估](../../../crates/core/src/workflow/improvement/evaluation.rs)比较原问题、留出案例和历史案例的执行证据。达到门槛后还要取得独立评审回执。[采用与回退](../../../crates/core/src/workflow/improvement/adoption.rs)核对预演摘要、项目选择、候选和策略修订，生成新的项目选择。个人方法关闭自动采用时需要先提交采用决定。后继任务加载采用版本，并将实际使用结果反馈给原提案人。执行示例见[接入团队验证](../../../tests/live/domain_onboarding/RSI.md)。

相关验证：[workflow_resource_concurrency.rs](../../../crates/adapters/tests/workflow_resource_concurrency.rs)、[publication_retry.rs](../../../crates/adapters/tests/publication_retry.rs)、[delivery_migration.rs](../../../crates/adapters/tests/delivery_migration.rs)、[v65_entity_recovery.rs](../../../crates/adapters/tests/v65_entity_recovery.rs)。架构背景见[数据与恢复设计](../../design/data-and-recovery.md)。
