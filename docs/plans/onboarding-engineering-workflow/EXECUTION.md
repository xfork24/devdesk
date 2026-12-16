# 内置团队协作改造与验收记录

2026-12-16 · [改进计划](PLAN.md) · [逐步职责](WORKFLOW.md) · [验证条件](VERIFICATION.md) · [原现场](../domain-onboarding-service/EXECUTION.md)

## 范围与版本

审查通过后以 `17b3c7df` 封存现场。原有接入、研发、试点和 RSI 证据保持原判。统一验收另起隔离数据集，禁止借用旧签署、手动补工程票、伪造交付或清除旧材料。

| 项目 | 运行约定 |
|---|---|
| 平台 | `core-v17`。在 `material.describe` 增加 `with_delivery: true` 时同时返回引用和文件 Delivery。跨项目只能使用被授予的本地引用。源版本、原项目、保管角色、规范和摘要可查。历史材料无证时保留原状 |
| 会话 | `step_session_id` 标识逻辑步骤。`session_round` 表示执行轮次。每轮保留自己的实际执行与写权限，重放不增加轮次。`step_history` 供执行记录回看。失败后新一轮的 `failure_resolutions` 逐项引用原执行、变化、核验和结果 |
| 接入 | `domain-onboarding.lifecycle` v1 使用 `domain-onboarding.onboarding:3` 和 `domain-onboarding.standard:9`。老请求仍按其冻结修订运行。获权主管使用 `workflow.service` 访问注册服务。正式研发按 H1 和独立授权使用受管入口，复核按签收回执确认，首单按真实服务回执核对 |
| 研发 | `software-development.standard-engineering-delivery:21` 与 `software-development.workflow-feature-development:21` 供受托研发项目明确选择。普通 Feature 默认仍为 20，Task 为 17。新工作流复用 `tests.project` 执行基线回归。任务计划 v5 列出需要与创建的文件。签署前在原提交核对来源和依赖。受托服务候选在合入前用 SDK 校验，合入同步后再导出并签名 |

### H2 退回

补充报告可以只填意见。实现缺陷通过 `return` 一起提交 `reason` 和 `retest`，在模拟站可填 JSON，驱动使用 `--retest 文件名`。样例中的公开错误码须替换为原签条款中的原文。

```json
{
  "clause": "exceptions",
  "actual": "负值被接受并计入汇总",
  "case": {
    "kind": "negative",
    "input": { "quantity": -1 },
    "expected": {},
    "reason": "INVALID_QUANTITY"
  }
}
```

平台核对原 H2、样本、候选和 H1，登记反例原件，在原实现步骤退修。使用 `data.defect` 说明公开缺陷，Host 生成原委托编号与回报摘要。修复版本沿用最近有效交付的提交。后续试装按冻结的 H1 加历次有效反例执行。旧候选没有新反例凭据时不能再通过核验。规则变化须另行重签。当前补充入口只接受公开的 JSON 正反例，禁止指定其他服务、替换留验样本或附入文件路径。

## 实施期间的基本验证

- P0 的试点恢复、试装与首单文件双向校验有 10 项 Host 和 3 项 SDK 检查通过。
- P2 的独立模拟 Harness 使用真实 SQLite，覆盖三次执行、两次错误与反馈、中途重启、历史读取和重复操作。3 项会话单测与 6 项编排检查通过。
- P4 的 17 项 Host 定向测试、7 项服务处理器测试、前端类型检查和接入包 SDK 构建通过。
- 证据目录为 `target/domain-onboarding/workflow-round-20261216`。本节只记录局部检查。真实委托、两端界面及整套交付另行判断。

## 统一验收

尚未启动。
