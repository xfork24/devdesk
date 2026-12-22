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
| R4 | 已签业务列出该服务和版本，省略业务 `entry`。处理器的运行时入口仍须登记 |
| R5 | `input_schema`、`output_schema` 等于已签（忽略 `description`、`title`、`$comment`、`examples` 和 `required` 的顺序） |
| R6 | `materials`、`dependencies`、`operations`、`resources`、`min_files`、`max_files` 等于已签（文件数缺省按 0） |
| R7 | `requires.rpc` 与已签 `requires_rpc` 集合相同 |
| R8 | 首次交付只有一个业务和已签服务，`has_ui=false`，不包含顶层 `ui` 或 `ui/` 文件 |
| R9 | 验收用例 `verification.cases`（正例、反例、回归）和首单 `first` 全部通过：正例 `expected` 字段逐字相等，反例失败且错误信息包含 `reason` 原文 |
| R10 | 修改已有包时（`unchanged_services`）：基线包（`baseline_digest`）里除 `changed` 以外的每个服务都还在，`services[]` 条目逐字不变（契约摘要相同）；它若有自己的模块（`services/<服务>/handler.mjs`），模块路径和字节也不变（代码摘要相同）。旧包里共用 `runtime/worker.mjs` 的服务只比对契约 |

对于 `workbench` 和 `internal`，Host 在委托时写入 `verification.page = "platform"`。试装激活候选后，验收器核对 `query.domain.active` 返回的包摘要、业务标识、服务和版本，确认其可从平台目录进入，再通过服务接口执行 R9。候选核验和委托方构建都不写入页面，不因导航要求业务声明 `query.workspace`。历史委托按已冻结条件核验。

R10 的基线摘要由两侧各自在核对时从基线归档读出（`DomainPackages::service_manifest_against`），验收标准里只写基线摘要和被修改的服务，不写摘要值。

R6 里的 `min_files`、`max_files` 是 Host 受理服务请求时的实际文件数范围：`max_files` 缺省为 0，即不接收任何文件。

验收标准的 `service` 块里还有交互协议 `interactions`。它可以照抄进 `domain.json`，因为清单 schema 接受这个字段，两侧检查器也不比对它。交互行为由 R9 的用例 `responses` 验证。`"handler":"string"` 只要求 `handler` 是字符串，`"internal":false` 只要求 `internal` 不为 `true`。

验收标准必须能写成合法的清单。H1 的 spec.lint 和 H1 签署门禁都会做同一项检查（`release/acceptance_criteria.rs::manifest_issues`）：把验收标准固定的包 id、业务、服务块和 `requires_rpc`，拿去对照 `schemas/domain-package.schema.json` 本身来校验。只要有一项不合法，这份合同就无法交付，所以在签署时就拒绝。空的 `operations`、`resources` 跟空列表一样不写入验收标准。

## 设计、实施与评审

同一委托的设计和评审引用任务中的 `facts.acceptance_criteria`。签署前先核对文件、模式、交互与 RPC。状态操作的 `fixed.type_ref` 须与实体类型文件中的完整键一致，例如 `demo.batch:1`。旧首版已签短名仅在唯一的本包同名版本 1 声明下允许等价，例外不适用于新增合同。

实施执行 SDK check 和 ci。Host 在实现检查点核验归档、合同与公开试装，`acceptance_report` 提供结果或具体问题，失败时保留已封存代码。独立评审复查实际变更和覆盖范围，引用通过的证据。发布前重新导出源码计算摘要，只有平台台账中相同委托、归属、签署依据、判据、树和工具链的通过记录可以复用。SDK 编译器、试装器、Schema 和引导代码变化都会使旧报告失效。失败、缺失或无法验证的报告不能放行。

## 两侧怎么验收

| | 实施方（软件开发） | 委托方（领域接入） |
|---|---|---|
| 时机 | 实现检查点预验，源码推送及开合并请求前确认报告有效 | build 步骤组装交付包时 |
| R1–R8、R10 | `handoff/acceptance.rs` | `release/service_trial.rs` |
| R9 | 用 SDK 试装器在隔离 Host 中跑委托里的用例 | 用同一个 SDK 试装器跑同一组用例 |
| 不通过 | 候选被拒（`candidate_check_failed`），软件主管在软件流程内退回实现 | 归为上游缺陷（`upstream_defect`），委托方主管退回 `implement` 发修改委托 |

- 两侧共享状态操作的比较规则。`crates/host/src/domains/package_acceptance_cases.json` 是两侧测试共用的用例表（委托契约格式，不在运行时使用），两侧对它的结论必须一致。
- 任何一侧都不得增加本文没有写的规则。新增或修改规则先改本文，再改两侧和 schema。

## 验收回执：公开用例只跑一次

两侧用同一份标准、同一个试装器、同一个 Host，跑两遍结论必然相同。所以公开用例只在实施方候选核验时由 Host 跑一次，委托方采信 Host 出具的回执。格式见 `schemas/delegation-acceptance-receipt.schema.json`。

- **出具**：候选核验的 R9 试装通过后，Host 把试装结果和试装成品（按内容摘要封存在实施方项目）写成回执，按委托、源码树、判据和工具链摘要记在实施方台账（`handoff/receipt.rs`）。回执由 Host 写，开发 agent 碰不到。
- **随交付回报**：回报时 Host 用合入后的源码树摘要找回执。只有验收标准摘要、源码树摘要、平台（SDK 版本、catalog 摘要、试装器摘要、Host 二进制摘要）都和出具时相同，才把回执写进 `report.package.acceptance_receipt`，并把试装成品只读授权给委托方项目。否则写 `{"status":"absent","reason":…}`。
- **委托方采信**：build 核对回执与委托所存验收标准、收到的交付包、交付证明里的源码树、当前平台是否一致，用例条数是否与标准相同（`release/receipt.rs`）。全部一致就采信回执的试装结果，不再跑公开用例。试装结果里被试归档摘要（未签名候选）改记为交付归档摘要，两者来自同一源码树。有任何不一致就完整重跑。试装记录 `trial.acceptance` 写明 `adopted`（附回执摘要）或 `rerun`（附原因）。
- 回执只替代重复运行，不增减规则。采信与重跑判据相同，重跑不通过照旧归为上游缺陷。
- 没有回执的旧委托一律重跑，行为与引入回执前相同。

## 留验、复测与人工验收

- **留验用例**只在委托方，防止实施方针对答案开发，从不进入回执。委托方 build 照常运行留验（不收集成品，不与交付试装的成品目录冲突）并记录结果（`holdout_cases`），但它**不决定**这次交付是否合格。留验暴露问题时，委托方把它当作需求变化：发修改委托，并把要满足的场景写进新委托的验收标准。
- **复测样例**（H2 退回的公开样例）进入委托方的签署依据后，旧委托的依据随之失效，委托方必须发新委托；新委托的验收标准包含这些样例。
- **委托方的交付复核评审**（`verify_delivery`）只按验收标准判断，不以标准之外的要求退回。人工 H2 拒绝同样走修改委托。

## 修改委托

- 委托方主管退回 `implement` 后，工程岗按 `package-repair`（`repair_of` 写明原委托、原回报和缺陷）或按修改意图发新委托。新委托从上一次交付的提交（`service_baseline`）开始，并存自己的验收标准。
- 软件开发编排技能给出修改委托的最小计划骨架：保留基础流程要求的设计和评审节点，不重做需求分析与任务计划。

## 已删除的检查

以下检查找不到签署依据，两侧都不再做：服务不得是 `catalog`、不得带 `delegation_entry`；扩展交付时包内服务只能是已签服务或旧服务；`manifest.upgrade` 必须指向线上旧包；H1 必须为每个旧服务写回归入口。

替换线上包时的运行安全检查（在途请求、其他客户授权、试点、基线未变）不属于交付验收，保留。
