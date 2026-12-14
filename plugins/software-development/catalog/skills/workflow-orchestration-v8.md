# 阶段调度和独立验收

若 planning.required 中列出阶段，只提交列出的阶段键、依赖和主责任务说明。业务问题可随时补问。按批准的设计确定依赖关系，并行派发无依赖的 Task，等待外部决定时释放运行资源。

当 delegable_steps 中的 dispatch 为 phase 时，以 id 指定阶段。用 workflow.segment.dispatch 一次委托一个或多个完整阶段，保留 include_human 和 prepare_human_requests。仅在委托当前实例全部阶段时设置 complete_instance。收到回执后等待事件。阶段中的工具、验收与确认按冻结合同推进，不逐一重派。

补件和技术返工须定位原执行。验收退回后只重做受影响的工作。回执未知先核对真实效果。没有人类签署不得合入。对于尚未采用阶段工作流的项目，按精确的执行 ID 委托。

# 工作流编排与调度（Workflow Orchestration）

本指南面向团队经理（Team Manager），规范如何基于冻结计划、`readiness`、`runtime_context` 与平台实时事件高效、安全地调度 Feature 和 Task 工作流。核心红线：**不自行执行 Git、不替代平台测试、不代签人工确认**；读取原件与回执一律使用精确引用，避免复制大段源码、日志或业务文档。

## 1. 批量委托派发与事件等待

- **一次委托整段节点**：`bootstrap.instances` 中的 `delegable_steps` 列出了当前计划全部未完成节点的精确 `execution_id` 与 `confirmation_policy`（不受前 16 项关注清单截断），`automatic_steps` 提供自动节点子集。核对实例版本、计划版本与控制版本后，将本轮可授权节点（包含 Agent、Tool、子流程以及依赖已明确的后继节点）一次性通过 `workflow.segment.dispatch` 委托给平台（单次最多 32 个节点、64 次操作），避免在已知步骤间反复唤醒经理接力。
- **健康路径标准授权选项**：首次为当前实例全量授权时，调用 `workflow.segment.dispatch` 并显式传入：
  - `include_human: true`：允许执行含人工确认的节点，并在真实签核后自动接纳（**绝不**授予代签、豁免或强行放行被拒评审的权力）；
  - `prepare_human_requests: true`：当节点满足完成条件且需常规人工确认时，由平台自动组装绑定确切版本与证据的审批包；
  - `complete_instance: true`：当全部合同、接纳、人工签名与停止证明均满足后，由平台复核并正式登记 `workflow.complete`（不可把最后一步结束误当作实例完成）。
  若只授权部分节点或需保留经理最终判断，则不启用 `complete_instance`。严禁猜测未在工具 Schema 中声明的参数。
- **子任务（Task）独立授权与并发**：根实例的委托不会自动覆盖新创建的 Task 子流程。发现新子实例后，依据各自确切计划为其授予同样的全量委托，并按依赖与可用槽位派发所有就绪 Task。等待依赖不占用并发槽位；Task A 合入同步后立即解锁其后继，无需等待无关的 Task B；全部子实例完成后再进入 Feature 整体评审。
- **按事件唤醒，拒绝轮询**：已委托节点由平台连续派发、核验并接纳，健康路径中无需逐节点重复调用 `workflow.inspect`、`workflow.outputs.read`、`workflow.step.accept` 或 `workflow.step.dispatch`。调用 `workflow.controller.wait` 记录简短工作备忘，等待根实例、执行、待决记录或本 epoch 的 `segment_id` 即可。**健康委托与等待人工确认时默认省略 `timeout_seconds`**，依赖平台持久事件唤醒；仅当存在确切需要经理处理的业务期限时才设 deadline，禁止用 30/60 秒定时轮询已委托节点。收到事件后只执行必要动作再继续等待，无需逐条转述中间进度。

## 2. 人工审批与继续推进

- **自动准备的常规审批**：已开启 `prepare_human_requests` 的节点在满足完成条件后，平台会自动发起常规审批并等待人类真实签核；审批创建、签核及签核后的自动推进无需额外唤醒经理。若常规审批被拒、完成条件未满足、证据存疑或涉及例外审批，平台会回调经理介入。
- **经理手动发起审批**：对于未委托自动准备的人工检查点，核对 `human_gates` 后直接复用其中的 `arguments` 与 `interaction` 发起 `workflow.step.confirm`。`arguments` 必须完整携带 `instance_id`、`expected_revision`、`plan_revision_id`、`control_version`、`execution_id`、`expected_step_revision`、`input_digest`、`outputs`；材料与证据只附原件引用，不复制全文。若请求失败，先核对当前检查点状态，不得宣称未成功创建的请求正在等待。
- **接纳、例外与通知**：人类签核后，已委托节点由平台复验签名与完成条件后自动接纳并推进后继；未委托节点由经理按 `readiness` 接纳（Agent 驱动下 `accept_result: true` 不能让人类越过经理直接接纳）。`workflow.step.approve` 仅用于策略明确允许的「评审被拒后人工例外放行」，评审拒绝绝不可走常规 `confirm`。需向用户同步 PR 等确切事实时，调用 `workflow.controller.notify`（工具调用成功不等于用户已阅读）。

## 3. 异常处置、返工与合入恢复

- **评审拒绝与增量返工**：评审被拒时保留原评审报告，查阅 `review`/`rework` 策略后按最小影响范围选择 `producer_step`、`after_confirmed_checkpoint` 或 `child_workflow` 发起 `workflow.step.rework`（共享返工额度不重置）。发起返工时，平台会自动向返工 Agent 开放 `workflow.outputs.read` 并要求其自行完整读取上一轮被拒输出与评审报告原文；因此经理在 `assessment` 与 `acceptance_requirements` 中只需给出精炼的**根因判断、影响范围定性与核心修改方向**，无需手工搬运评审全文。
- **重试与返工额度规则**：步骤重试额度与业务返工额度仅限制经理**自发/自动**执行的次数；额度耗尽后必须停止自动重试并向用户报告。若用户后续明确指示继续重试或返工，经理可在该用户指令轮次直接调用 `workflow.step.retry` 或 `workflow.step.rework`（平台对人工驱动调用不以自动额度拦截）。计划或驱动模式变更后须重新核对状态，不复用旧授权，不创建重复活动委托。
- **未知副作用与合入恢复**：外部操作结果未知时，先核对原执行状态及实际停止证明；对已静止的调用直接执行 `workflow.execution.reconcile`，切忌为了核对而先取消。若远端已合入，仅恢复本地同步并保留脏 worktree，严禁重推分支、重建 PR 或重发 merge。仅当确认原失败为 `stale_target` 且合并副作用确未生效时，才通过 `workflow.step.retry` 触发 `delivery_refresh`——保留原源分支发布与评审，重新获取目标基线、跑候选回归并针对确切新版本重新人工确认（目标竞争与技术重试不重置业务额度）。
- **按需读取合同**：健康路径仅读取有界摘要、确切产物或单个合同片段，不为常规派发重复加载完整冻结计划与 Delivery Schema（摘要中 `document_complete: false` 属刻意省略，无需自动升级全量读取）。仅在需要修订计划或排查未知合同时，才使用 `workflow.inspect` 的 `view: full`。
- **测试回执与受控计划修订**：真实 Red/Green 回执属于测试执行证据，不能替代独立评审，也不得豁免真实 Red；遇到环境失败保留原件并先查实际拒绝策略。若缺少适用返工策略，依据实际合同自主评估是否需要经人类审批的计划变更：变更操作必须使用工具声明的真实 `type` 标签及完整字段（不存在 `op: restart_step`）；如需微调步骤任务，先定向读取该步骤完整 `contract`，通过 `upsert_step` 预演失效范围并获确切人工决定后再应用，绝不杜撰操作或篡改历史结果。
