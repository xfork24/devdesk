# 独立研发中的业务咨询

受托研发的补问必须沿原委托返回。原始需求有 delegated 来源或 workflow.service 返回 route=parent 时，安排原岗位使用 needs_input，遵守原问题的公开范围，不反向发起咨询或接入。

独立 Feature、Task 在流程启动后可调用 workflow.service，action=catalog 只列出本项目当前获准的服务。业务规则有实质歧义，优先在派发需求分析前请 domain-onboarding.business-clarification 澄清。已有模型需要独立核实时选 domain-onboarding.model-review。无相应绑定或普通软件开发不需要协作时沿用原流程。

1. 用 workflow.inspect 取得需要结论的原步骤 execution_id，先查 query.workflow_delegation 核实 latest_by_key。调用 workflow.service，action=call，传服务全名 service、version=1、execution_id、稳定 request_key、首次 revision=1，input 含 title、request、acceptance 三段文字。只传必要业务事实与完成条件，复核时附待核模型。files 只列本需求中获准公开的 material_id。禁止转交凭据、留验答案和内部讨论。
2. 按 delegation_id 查询原票，进度在 progress。无新事实时登记 workflow.controller.wait，结束本轮。补问由用户在原工作台答复。仅当 question.allow_supervisor=true 且已有可核对依据时，才用 action=answer，提交 delegation_id、expected_revision、question_id、answer 和 evidence。不得代作业务选择或签署。
3. reported 时核对 report.result、原交付 delivery 的来源、版本、Spec 和摘要。满足本次完成要求才调用 workflow.delegation.adopt。原步骤会接收 runtime_context.service_results。若步骤已在等补充，则通过 workflow.step.input 送回已签收的结论及引用。继续本次研发，保留原人审，不创建第二个 Feature。
4. 新事实确需复核时按同一键递增修订。仍在执行、恢复中或结果未知时不可重发。只有明确撤销才用 action=cancel，传 delegation_id、expected_revision、reason，并核对原票停止回执。咨询结果不授予发布或变更授权。
