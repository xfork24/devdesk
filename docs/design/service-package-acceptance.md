# 软件开发委托的验收标准

领域接入（委托方）通过委托契约把开发交给软件开发（实施方）。两侧只通过委托契约交互，也只按委托契约里的**验收标准**验收：

1. 同一个委托，两侧用同一份验收标准，它是委托契约的一部分。实施方完全按契约交付，委托方就必须接受；不存在“按契约做完却验收不了”的情况。
2. 委托方需求变化或发现问题时，可以反复向实施方发修改委托，每次委托带自己的验收标准。
3. 两个领域包互相隔离：实施方只读委托契约，不解析委托方的内部定义；写出委托契约的代码只在委托方一侧。

## 验收标准是什么

- 委托发起时，委托方按 H1 已签定义（含已返回的公开复测样例）写一次，存进委托的 `source_basis.acceptance_criteria`。委托发起后任何一方都不能改，也不重算。格式见 `schemas/delegation-acceptance-criteria.schema.json`。
- 实施方在任务说明的 `facts.acceptance_criteria` 里看到它。委托里没有验收标准时，实施方拒绝受理，委托方不构建。
- 内容只有已签的东西：

| 规则 | 内容 |
|---|---|
| R1 | 包 `id` 等于 `package_id` |
| R2 | 存在已签 id 和版本的服务；`handler` 是字符串；`internal` 不为 `true` |
| R3 | 服务 `modes` 与已签交付模式集合相同 |
| R4 | 存在已签业务并列出该服务；业务有 `entry` 当且仅当前端为 `internal` 或 `workbench` |
| R5 | `input_schema`、`output_schema` 等于已签（忽略 `description`、`title`、`$comment`、`examples` 和 `required` 的顺序） |
| R6 | `materials`、`dependencies`、`operations`、`resources`、`min_files`、`max_files` 等于已签（文件数缺省按 0） |
| R7 | `requires.rpc` 与已签 `requires_rpc` 集合相同 |
| R8 | 首次交付：只有一个业务、只有已签服务，`has_ui` 与前端一致 |
| R9 | 验收用例 `verification.cases`（正例、反例、回归）和首单 `first` 全部通过：正例 `expected` 字段逐字相等，反例失败且错误信息包含 `reason` 原文 |

R6 里的 `min_files`、`max_files` 是 Host 受理服务请求时的实际文件数范围：`max_files` 缺省为 0，即不接收任何文件。

验收标准的 `service` 块里还有交互协议 `interactions`。它可以照抄进 `domain.json`，因为清单 schema 接受这个字段，两侧检查器也不比对它。交互行为由 R9 的用例 `responses` 验证。`"handler":"string"` 只要求 `handler` 是字符串，`"internal":false` 只要求 `internal` 不为 `true`。

验收标准必须能写成合法的清单。H1 的 spec.lint 和 H1 签署门禁都会做同一项检查（`release/acceptance_criteria.rs::manifest_issues`）：把验收标准固定的包 id、业务、服务块和 `requires_rpc`，拿去对照 `schemas/domain-package.schema.json` 本身来校验。只要有一项不合法，这份合同就无法交付，所以在签署时就拒绝。空的 `operations`、`resources` 跟空列表一样不写入验收标准。

## 两侧怎么验收

| | 实施方（软件开发） | 委托方（领域接入） |
|---|---|---|
| 时机 | 发布源码、开合并请求前的候选核验 | build 步骤组装交付包时 |
| R1–R8 | `handoff/acceptance.rs` | `release/service_trial.rs` |
| R9 | 用 SDK 试装器在隔离 Host 中跑委托里的用例 | 用同一个 SDK 试装器跑同一组用例 |
| 不通过 | 候选被拒（`candidate_check_failed`），软件主管在软件流程内退回实现 | 归为上游缺陷（`upstream_defect`），委托方主管退回 `implement` 发修改委托 |

- 两侧代码各自独立，不共用验收代码。`crates/host/src/domains/package_acceptance_cases.json` 是两侧测试共用的用例表（委托契约格式，不在运行时使用），两侧对它的结论必须一致。
- 任何一侧都不得增加本文没有写的规则。新增或修改规则先改本文，再改两侧和 schema。

## 留验、复测与人工验收

- **留验用例**只在委托方，防止实施方针对答案开发。委托方 build 照常运行留验并记录结果（`holdout_cases`），但它**不决定**这次交付是否合格。留验暴露问题时，委托方把它当作需求变化：发修改委托，并把要满足的场景写进新委托的验收标准。
- **复测样例**（H2 退回的公开样例）进入委托方的签署依据后，旧委托的依据随之失效，委托方必须发新委托；新委托的验收标准包含这些样例。
- **委托方的交付复核评审**（`verify_delivery`）只按验收标准判断，不以标准之外的要求退回。人工 H2 拒绝同样走修改委托。

## 修改委托

- 委托方主管退回 `implement` 后，工程岗按 `package-repair`（`repair_of` 写明原委托、原回报和缺陷）或按修改意图发新委托。新委托从上一次交付的提交（`service_baseline`）开始，并存自己的验收标准。
- 软件开发编排技能给出修改委托的最小计划骨架：保留基础流程要求的设计和评审节点，不重做需求分析与任务计划。

## 已删除的检查

以下检查找不到签署依据，两侧都不再做：服务不得是 `catalog`、不得带 `delegation_entry`；扩展交付时包内服务只能是已签服务或旧服务；`manifest.upgrade` 必须指向线上旧包；H1 必须为每个旧服务写回归入口。

替换线上包时的运行安全检查（在途请求、其他客户授权、试点、基线未变）不属于交付验收，保留。
