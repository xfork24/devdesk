# P4 与 P5 验收归档

归档保留阶段方案、当时实际提交的输入、冻结用例及执行回执。 [原始治理计划快照](plans/governance.md) · [原始 RSI 方案快照](plans/rsi.md) · [逐文件来源与 SHA‑256](manifest.json)

| 阶段 | 验收设计与原始输入 | 执行证据 |
|---|---|---|
| P4 领域模型编译与运行 | [三制品验收脚本原文](p4/domain-model-contract.py.txt)、[稿件领域模型](p4/editorial.json)、[软件开发审批模型](p4/software-approval.json)、[稿件模型修订 2](p4/editorial-revision-2.json)、[不存在的能力绑定](p4/missing-operation.json)、[用于发布和采用预验证的空白领域模型](p4/authoring-model.json) | [三制品验收报告](p4/report.json) · [方案和复跑入口](../P3-P4.md#p4-确定性领域模型编译) |
| P5a 无预置 Workflow | [初版主管消息原件](p5a/cold-start/v1-message-envelope.json)、[继任主管消息原件](p5a/cold-start/v2-message-envelope.json)、[项目前置状态](p5a/cold-start/initial.json)、[实际失败输入](p5a/cold-start/actual-failure.json) | [原报告](p5a/cold-start/report.json) · [两版定义与执行](../P5A.md#2026-12-11-验收) |
| P5a 真实仓库交付与回退 | [完整交付需求](p5a/repository/delivery-requirement.md)、[保留任务需求](p5a/repository/holdout-requirement.md)、[回退启动需求](p5a/repository/rollback-requirement.md)、[仓库基线](p5a/repository/repository-baseline.json)、[仓库工作流初版](p5a/repository/workflow-v1.json)、[仓库工作流后继版](p5a/repository/workflow-v2.json) | [真实仓库验收](../P5A.md#真实仓库验收) |
| P5a 自动改进与拒绝复试 | [失败入口策略](p5a/native-closure/policy.json)、[经验对话策略](p5a/native-closure/discussion-policy.json)、[人机反馈原文](p5a/native-closure/discussion-input.txt)、[拒绝复试策略](p5a/native-closure/rejection-policy.json) | [原结果](p5a/native-closure/RESULT.json) · [逐轮回执](../p5a-evidence/native-repository.json) |
| P5b 测试工程师 | [Git 夹具来源](p5b/fixture.json)、[原运行输入](p5b/original-run-inputs.json)、[原失败与保留任务策略](p5b/initial-policy.json)、[第二轮策略](p5b/discussion-policy.json)、[经验反馈原文](p5b/experience-input.txt)、[早期被拒试跑策略](p5b/earlier-discussion-policy.json)、[独立断言源文件](p5b/independent-assertions/) | [原结果](p5b/RESULT.json) · [逐轮回执](../p5b-evidence/receipts.json) |
| P5c DevDesk Manager | [初始方案](plans/p5c-original.md)、[独立验收计划](p5c/independent-acceptance-plan.json) | [本页 P5c 原件](#p5c-原件) · [P5c 进展](../P5C.md) |

复制的原件保留字节内容。JSON 内的输入按清单标注的字段提取，并记录源文件及归档内容各自的摘要。P4 使用固定模型样例，业务访谈稿留待真实接入场景。含本机连接信息或运行凭据的数据集仍随隔离试点留在本机运行目录。可用的完整工作流版本、会话和运行记录由各阶段回执反查。

## P4 领域分析师访谈入口

- [三 Host 与独立 SDK 复验](p4/intake/technical-report.json) · [首次访谈原题](p4/intake/intake-preflight-original-brief.txt) · [实际发送的输入](p4/intake/intake-preflight-input.json) · [接纳回执](p4/intake/intake-preflight-admission.json)
- [真实模型会话](p4/intake/intake-preflight-session.json) · [分析师提出的核对问题](p4/intake/intake-preflight-replies.json) · [构建摘要](p4/intake/intake-preflight-build.json) · [初次能力声明拒绝](p4/intake/intake-preflight-invalid-capability.txt)

## P5c 原件

### 平台失败与立项

- [冻结的 HTTP 探针输入](p5c/original-probe-input.json) · [基线 HTTP 原响应](p5c/baseline-http-capabilities.json) · [基线 CLI 原输出](p5c/baseline-cli-capabilities.json) · [项目改进策略](p5c/policy.json)
- [Manager 收到的冻结请求](p5c/manager-proposal-inputs.json) · [原始 Feature 需求](p5c/manager-feature-requirement.txt) · [已签 PRD](p5c/approved-prd.md) · [需求签署回执](p5c/requirement-confirmation.json)
- [只读 Agent 经验对话原文](p5c/experience-dialogue-input.txt) · [真实经验引用](p5c/experience-dialogue-references.json) · [接纳回执](p5c/experience-dialogue-admission.json)

### 设计与任务计划

- [设计恢复的源码导出回执](p5c/design-export-proof.json) · [第一版设计](p5c/design-first-output.json) · [首轮独立评审](p5c/design-first-review.json)
- [实例标识验收口径变更](p5c/design-clarification-request.json) · [现场核对](p5c/design-clarification-observed.json) · [签署记录](p5c/design-clarification-signed-projection.json) · [向独立评审转交的回执](p5c/design-review-material-transfer.json)
- [修订设计](p5c/design-revision-output.json) · [通过的独立设计复审](p5c/design-final-review.json) · [设计签署](p5c/design-confirmation.json)
- [Feature 任务计划](p5c/feature-task-plan.json) · [独立任务计划评审](p5c/task-plan-review.json) · [计划签署](p5c/task-plan-confirmation.json)

### 独立测试与 Task 交付

- [初次冻结的制品验收脚本](p5c/independent-verifier-frozen.py.txt) · [设计复审后的制品验收脚本](p5c/independent-verifier-reviewed.py.txt) · [Node 容器预检](p5c/node-container-preflight.json)
- [Task 独立测试设计](p5c/task-independent-test-design.json) · [实际执行的测试源文件](p5c/task-independent-descriptor.test.mjs) · [基线失败](p5c/task-independent-red.json) · [初版通过](p5c/task-independent-green.json) · [初版 Task Host 制品预检](p5c/task-host-preflight-result.json)
- [独立文档检查对照](p5c/task-independent-docs-comparison.json) · [主管收到的验收反馈](p5c/task-docs-feedback.json) · [任务写入范围变更](p5c/task-docs-scope-request.json) · [重新生成的预演](p5c/task-docs-refresh-request.json) · [重新签署](p5c/task-docs-refresh-decision.json)
- [Task 工作区恢复](p5c/task-worktree-recovery.json) · [恢复后的派发输入](p5c/task-worktree-recovery-input.json) · [修订提交的独立测试](p5c/task-revised-green.json) · [修订提交的 Git 模式文档检查](p5c/task-revised-docs-git-mode.json)
- [被退回的独立复审](p5c/task-revised-review-output.json) · [将原签署材料绑定到独立复评](p5c/task-review-scope-binding-request.json) · [转交批准](p5c/task-review-scope-binding-decision.json)
- [通过的独立复评](p5c/task-approved-review.json) · [Task 源提交回归](p5c/task-approved-regression.json) · [PR 发布回执](p5c/task-approved-publication.json) · [实际合并候选回归](p5c/task-approved-merge_regression.json) · [Task 合入回执](p5c/task-approved-merge.json)

### Feature 合并候选验收

- [Feature PR 发布回执](p5c/feature-current-publication.json) · [源提交回归](p5c/feature-current-regression.json) · [实际合并候选回归](p5c/feature-current-merge_regression.json)
- [制品验收逐项摘要](p5c/feature-independent-candidate-summary.json) · [封存材料](p5c/feature-independent-candidate-material.json) · [原始 HTTP、CLI、RPC 和采样记录](p5c/feature-host/) · [性能逐样本结果](p5c/feature-host/RESULT.json)
- [产品验收的初次凭据错误](p5c/feature-product-acceptance-credential-failure.json) · [目录中可用的 Codex 配置](p5c/product-acceptance-codex-binding.json) · [向主管转交验收材料原文](p5c/feature-independent-candidate-feedback.json)
- [角色重绑实际预演](p5c/product-acceptance-operator-preview.json) · [签名 Host 凭据探测](p5c/product-acceptance-credential-status-signed.json) · [绑定验收材料的门禁](p5c/product-acceptance-bind-proof-decision.json) · [SPI 单元测试](p5c/feature-host/spi-tests-output.txt) · [架构检查](p5c/feature-host/architecture-check-output.txt)
- [隔离 Host 的实际凭据状态](p5c/product-acceptance-credential-status-live-signed.json) · [材料绑定的执行回执](p5c/product-acceptance-bind-proof-application.json) · [产品验收当前状态](p5c/product-acceptance-current-check.json)

### Feature 实际合入与签名制品复测

- [远端合入、产品验收与正式回归回执](p5c/feature-final-delivery.json) · [四项人工门禁](p5c/feature-final-human-confirmations.json)
- [并发构建时详情 p95 超阈值的原始采样](p5c/feature-host/signed-retest-with-concurrent-build.json) · [签名基线与候选的同机复测](p5c/feature-host/signed-retest-quiet.json)
- [局部角色重绑与上游证据保留](p5c/local-role-rebinding-tests.txt) · [系统自动交付反馈的 Agent 会话](p5c/platform-delivery-feedback-session.json) · [重启后的反馈状态](p5c/platform-delivery-feedback-after-restart.json)

### 实际采用、回退与反馈

- [原 Core 启动时的钥匙串提示](p5c/release/original-core-keychain-prompt.txt) · [首次启动超时](p5c/release/original-core-startup-timeout.txt)
- [原项目的隔离切换脚本](p5c/release/switch-on-original-project.py.txt) · [隔离范围](p5c/release/copy-provenance.json) · [采用](p5c/release/adoption.json) · [候选 HTTP 响应](p5c/release/adoption-http-capabilities.json) · [原场景复跑](p5c/release/adoption-probe.json)
- [回退](p5c/release/rollback.json) · [回退后 HTTP 响应](p5c/release/rollback-http-capabilities.json) · [切换前历史](p5c/release/history-before-switch.json) · [回退后历史](p5c/release/history-after-rollback.json) · [恢复原 Core 后读到的复跑记录](p5c/release/original-project-probe-after-rollback.json)
- [Agent 经验原始输入](p5c/release/experience-feedback-input.json) · [原始经验引用](p5c/release/experience-feedback-reference.json) · [接纳回执](p5c/release/experience-feedback-admission.json) · [实际会话](p5c/release/experience-feedback-session.json) · [改进请求记录](p5c/release/experience-feedback-improvement.json)
- [自动反馈流程状态](p5c/release/native-feedback-workflow.json) · [已归档与在线记录对照](p5c/release/native-feedback-archive-location.json) · [归档回归](p5c/release/feature-pack-tests.txt)
- [适配器并行测试](p5c/release/adapter-suite-parallel.txt) · [适配器与 Standard 快照串行结果](p5c/release/adapter-suite-serial.txt) · [最终代码归档模块复测](p5c/release/feature-pack-final-tests.txt)

### main 自动签收复验

- [构建前 Git 核对](p5c/main-feedback/preflight-git.txt) · [签名 Host 和包摘要](p5c/main-feedback/build-context.json) · [复跑入口](../../../../tests/live/p5c_feedback_closure.py)
- [真实探针响应](p5c/main-feedback/capabilities.json) · [原探针输入](p5c/main-feedback/probe-input.json) · [项目改进策略](p5c/main-feedback/policy-input.json) · [单步交付夹具](p5c/main-feedback/delivery-fixture.json)
- [提案与立项](p5c/main-feedback/proposal/register-outputs.json) · [实际本地交付](p5c/main-feedback/delivery/seal-outputs.json) · [反馈的冻结输入与执行](p5c/main-feedback/feedback/run.json) · [Agent 签收材料](p5c/main-feedback/feedback/acknowledge-outputs.json)
- [完整状态流转](p5c/main-feedback/transitions.jsonl) · [签收前在线状态](p5c/main-feedback/notifying-live-storage.json) · [完成请求](p5c/main-feedback/terminal-request.json) · [终态工作包核对](p5c/main-feedback/finished-archive-storage.json) · [归档后读回](p5c/main-feedback/finished-after-archive.json)
- [原试点记录核对](p5c/main-feedback/original-records-check.json) · [最终回归](p5c/main-feedback/checks.txt) · [早期试跑证据](p5c/main-feedback/attempts/)

### 真实发布证据的自动反馈复验

- [复验设计与证据核验脚本](p5c/release-followthrough/prepare-release-evidence.py.txt) · [初始平台探针输入](p5c/release-followthrough/probe-input.json) · [绑定策略](p5c/release-followthrough/policy-input.json) · [交付步骤定义](p5c/release-followthrough/delivery-fixture.json)
- [确切远端合入引用](p5c/release-followthrough/remote-trial-reference.json) · [签名制品兼容与性能复验](p5c/release-followthrough/signed-retest-result.json) · [交付、采用与回退证据摘要](p5c/release-followthrough/release-evidence.json)
- [原 Feature 与请求的只读核对](p5c/release-followthrough/original-intact.json) · [冻结反馈输入和实际执行](p5c/release-followthrough/feedback/run.json) · [实际 Agent 签收](p5c/release-followthrough/feedback/acknowledge-outputs.json) · [状态变化](p5c/release-followthrough/transitions.jsonl) · [工作包归档](p5c/release-followthrough/finished-archive-storage.json) · [归档读回](p5c/release-followthrough/finished-after-archive.json)

## P4 订单接入试点

- [验收方案](p4/order/plan.md) · [既有业务原话和资料依据](p4/intake/order-original-brief.txt) · [领域分析师访谈](p4/intake/order-interview-session.json) · [业务方确认的规则及用例](p4/order/confirmed-business-input.txt)
- [第一稿模型](p4/order/order-model-01/model.json) · [独立 SDK 拒绝](p4/order/order-model-01/compile-result.txt) · [反馈原文](p4/order/compiler-feedback.txt) · [修订后的分析师会话](p4/order/order-model-02/interview-session.json) · [通过编译的模型](p4/order/order-model-02/model.json)
- [SDK 集成输入](p4/order/sdk-integration.json) · [独立 Worker](p4/order/sdk-worker.mjs) · [两次构建摘要](p4/order/determinism.json) · [包审查、安装及激活](p4/order/order-run-01/domain-admission.json)
- [两例实际输入](p4/order/order-run-01/trial.json) · [缺地址拒绝回执](p4/order/order-run-01/missing-address-result.json) · [被拒原订单读回](p4/order/order-run-01/missing-address-order.json) · [审核会话](p4/order/order-run-01/review-session.json) · [冻结审核输出](p4/order/order-run-01/complete-review-output.json) · [确认前销售订单查询](p4/order/order-run-01/sales-before-confirmation.json)
- [业务批准原文与精确输入](p4/order/order-decision-01/confirmed-input.json) · [错误输出拒绝](p4/order/order-decision-01/wrong-output-rejection.txt) · [批准回执](p4/order/order-decision-01/confirmation-receipt.json) · [重复确认回执](p4/order/order-decision-01/confirmation-replay.json) · [完成回执](p4/order/order-decision-01/complete-after-confirmation.json) · [销售订单及关联](p4/order/order-decision-01/sales-after-confirmation.json) · [最终业务验收](p4/order/business-signoff.json)

## P5c 单请求端到端试点

- [授权原文](p5c/e2e-711efcb0/authorization.txt) · [验收方案](p5c/e2e-711efcb0/acceptance-plan.md) · [冻结流程设计](p5c/e2e-711efcb0/acceptance-design.json) · [基线提交与制品](p5c/e2e-711efcb0/baseline/) · [专用分支核对](p5c/e2e-711efcb0/github-admission.json)
- [基线输入](p5c/e2e-711efcb0/run/baseline-probe-input.json) · [实际失败](p5c/e2e-711efcb0/run/baseline-failure/) · [提案与立项](p5c/e2e-711efcb0/run/frozen-proposal/) · [Manager 提案会话](p5c/e2e-711efcb0/run/proposal-agent-session.json)
- [源码导出失败](p5c/e2e-711efcb0/run/design-export-failure/) · [隔离恢复制品和原地重试](p5c/e2e-711efcb0/recovery/) · [设计评审中断原件](p5c/e2e-711efcb0/run/design-review-interrupted-session.json) · [首轮设计独立退回](p5c/e2e-711efcb0/run/design-review-rejection.json)
- [初版任务计划](p5c/e2e-711efcb0/run/first-task-plan.json) · [向团队主管提交的执行约束](p5c/e2e-711efcb0/run/plan-scheduling-constraint-input.json) · [冻结 Node 回归容器预检](p5c/e2e-711efcb0/project-test-preflight.json) · [网络观测基线预检](p5c/e2e-711efcb0/network-trace/matrix-preflight/RESULT.json)
- [Task 合入及测试原件](p5c/e2e-711efcb0/run/task-final/) · [Feature 候选和测试原件](p5c/e2e-711efcb0/run/feature-candidate/) · [签名候选验收报告及原件](p5c/e2e-711efcb0/candidate-verification-02/) · [产品复评补充材料](p5c/e2e-711efcb0/product-exhibits-import-readback.json)
- [候选 CI](p5c/e2e-711efcb0/github-candidate-ci.json) · [基线 CI](p5c/e2e-711efcb0/github-baseline-ci.json) · [重新独立评审的预演与签署](p5c/e2e-711efcb0/run/gates/1dc4a566-820a-0270-841e-965488e05467/)
- [阶段性收尾](../P5C.md#阶段性收尾) · [修复计划独立复审](p5c/e2e-711efcb0/stage-close-approved-plan-review.json) · [三项 Task 登记](p5c/e2e-711efcb0/stage-close-task-registration.json) · [Feature 与 Task 暂停回执](p5c/e2e-711efcb0/stage-close-pause-receipts.json) · [收尾读回](p5c/e2e-711efcb0/stage-close-readback.json)
