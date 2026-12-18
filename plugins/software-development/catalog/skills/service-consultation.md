# 独立研发中的业务咨询

本指南规范软件研发流程在遇到业务歧义或模型待核实时，如何通过平台 `workflow.service` 发起受控跨领域业务咨询，以及受托研发场景下的补问红线。

## 1. 适用边界

- **受托研发不反向发起咨询**：若原始需求具有 `delegated` 来源，或 `workflow.service` 返回 `route=parent`，补问必须沿原委托返回——安排原岗位通过 `needs_input` 提问并严守原问题公开范围，严禁反向发起业务咨询或新接入。
- **独立研发按需调用**：独立 Feature / Task 在流程启动后，可先调用 `workflow.service`（`action=catalog`）查看本项目当前获准的服务列表：
  - 业务规则存在实质歧义：优先在派发需求分析前调用 `domain-onboarding.business-clarification` 澄清。
  - 已有领域模型需独立核实：调用 `domain-onboarding.model-review`。
  - 若无对应授权绑定，或普通软件开发无需跨领域协作，直接沿用原流程。

## 2. 发起与跟进流程

### 第一步：核对原步骤并调用服务

1. 通过 `workflow.inspect` 获取需要结论的原步骤 `execution_id`，先调用 `query.workflow_delegation` 核实 `latest_by_key`。
2. 调用 `workflow.service`（`action=call`），传入：
   - 服务全名 `service`、`version=1`、`execution_id`、稳定的 `request_key` 及首次 `revision=1`。
   - `input` 包含 `title`、`request`、`acceptance` 三段清晰文字（仅传必要业务事实与完成条件；模型复核时附上待核模型）。
   - `files` 仅列本需求中获准公开的 `material_id`；**严禁**转交凭据、留验答案或内部讨论记录。

### 第二步：事件等待与受控答复

- 按 `delegation_id` 查询原票（进度位于 `progress`）；无新事实时登记 `workflow.controller.wait` 并结束本轮。
- 业务补问默认由用户在原工作台答复；仅当 `question.allow_supervisor=true` 且已有可核对依据时，才可调用 `action=answer` 提交 `delegation_id`、`expected_revision`、`question_id`、`answer` 与 `evidence`，严禁代作业务选择或签署。

### 第三步：核验签收与回传

- 当状态达到 `reported` 时，核对 `report.result` 以及原交付 `delivery` 的来源、版本、Spec 与摘要；满足完成要求后调用 `workflow.delegation.adopt` 正式签收。
- 原步骤会自动接收 `runtime_context.service_results`；若步骤已在等待补充，则通过 `workflow.step.input` 送回已签收的结论及引用，继续本次研发并保留原人工审批，不创建第二个 Feature。

### 第四步：修订与取消

- 仅当出现新事实确需复核时，按同一 `request_key` 递增修订；当前仍在执行、恢复中或结果未知时严禁重发。
- 明确撤销时调用 `action=cancel`（传入 `delegation_id`、`expected_revision`、`reason`）并核对原票停止回执。
- 业务咨询结论仅用于澄清或复核，不授予任何发布或变更授权。
