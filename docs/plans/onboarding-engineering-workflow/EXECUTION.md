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

2026-12-16 本轮收尾，真实端到端验收未通过。GLM 重试已恢复，随后因相同工具参数错误反复出现，按停手条件封存。以下相对证据路径均在 `target/domain-onboarding/workflow-round-20261216/`。采用隔离 Host、合成业务、本机 Pi 与 DSH 的 GLM-5.3-Flash 绑定、回环 Git 与 PR 服务。验收不写入外部仓库。每笔请求使用自己的冻结版本，不合并不同请求的进度、审批或交付。

### 首轮组合和专项复验

`acceptance-git.txt`、`current-manifest.txt` 记录首轮源码与核验摘要。Host、Web、SDK 为 0.6.0，接入包 0.5.1、软件开发包 0.6.69、打桩日报包 0.4.0。打桩日报复现锁定包摘要。SDK 保留旧入口的生成结果，只在声明了主管组件时传入新属性。后续复测单列构建摘要。

| 已核对的范围 | 结果和证据 |
|---|---|
| 内核、适配器、Host | `l0wf-v1.log` 的 97 和 36 项通过，`rustWF-v1.log` 的 11、34 和 180 项通过。各套件中标记忽略的测试未计入。`agentsWF-v1.log` 的 10 项编排检查含同一步骤三轮、失败回传和重启恢复。`gits-v1.log` 验证实际 Git 树 |
| 领域服务与交付 | `delivery.log`、`handoff.log`、`stream.log`、`sign.log` 覆盖日报的静默和交互式交付、退回重启、执行与等待中的取消、内外协作、撤权和续流。`pubWF-final.log` 覆盖直接装配、试点重启、首单不符、手动与取消。`providerWF-final.log` 覆盖嵌套委托重启。均通过 |
| 跨三层调用 | 最初普通授权禁止第二层代转文件，最内层停在 ready，父请求一直等待。`diagnose-g` 留存最小重现。`01d34e7a` 将已提交调用与原票关联，核对来源、根、目标、入口和文件后沿用子请求的输入引用。普通转授和已撤销授权仍被拒绝。`reG.log`、`reG4.log`、`cases-final.log` 均通过，覆盖重启重放、并行补问、签署撤权、静默模式与取消 |
| 工作台 | 初跑 10 项通过 8 项，另两项定位到旧首页入口和重名选择项。`99ddf145` 修正测试并补入请求、会话和取消回显断言，`ui-fix.log` 两项通过。`newSW-final.log` 记录显式指定发布 Host 后的软件开发包检查 |

### 真实模型联调

- 内部发起的独立澄清见 `controller-real/verify-consultation.log` 和 `controller-real/consumer.json`。普通研发 v20 根 `a1f87d77-09a4-7800-1341-e424dc44e1f8` 发起一次业务澄清。业务方确认夜班规则后，首稿漏摘要被拒，第二轮沿用同一 Session 和原答复。原研发主管签收，需求岗实际收到交付。此项只证明委托和回流，整项研发交付单列。
- 接入 A 现场 `service-live-2026121611`，请求 `659af6b3-a541-4af1-8182-d39a64e30847`。技术问题遗漏顶层 `input_kind`，分析师后续给出文字推算，未形成受托研发实验回执，业务方未确认。续答时 DSH 首步六次请求均遇 HTTP 429 / 1302。平台仅收到通用失败，对账结果未决。保留人工核对状态，无 H1、研发票或发布。`p6/A-diagnostic.json` 记录协议摘要和 10 次执行释放情况。`p6/meter-A.log` 为非终局计量。`01312000` 明确缺项及纠正方式，接入流程声明技术问题前缀，识别紧贴 JSON 的标记，普通问题中引用该标记不触发服务答复。`fixReducer.log` 11 项及 `hostCheck.log` 两项专项通过。
- 取消 C 现场 `service-live-2026121612`，请求 `1a7f8f8b-5f8a-4ca1-b82a-d77aca2a6e91`。主管在 H1 前遇到 429。架构师的 `verification` 缺 `kind`，冻结输入已有明确字段要求，Host 按原 Schema 拒绝。未到可验证真实 Task 取消的阶段。`cancel-real/summary.json` 和 `outline-diagnostic.json` 保存判据及恢复位置。两处 Host 均停机并移除临时绑定，停机不算业务取消。

直接装配用例和早期取消不能替代真实受托研发、H2 退修复测、H3、首单交接、增设变更或在途 Task 取消。E2 仍保留独立评审未采用的原结论。
### GLM 重试与最终判定

限流只解释前两笔请求的中断。`5188ff11` 将供应商首步连续拒绝且确无用量、输出、工具操作、已确认静止的情况归类为未生效。不确定的调用仍需核对。`p7/harness.log` 有 41 项通过、1 项忽略。用户要求重试后，另开以下两笔隔离请求，均已取得真实响应。没有提升流程重试额度。

| 路径 | 已核实 | 停止位置与证据 |
|---|---|---|
| 新建 A，`service-live-2026121614`，请求 `11f0de3c-4633-4cbe-a720-583f5c6dd181` | 同一技术问题经过四轮，16 个子调用。两项数值分配错误即便总量相等也被退回。后续验证了编号 007 与 7 合并的反例、按原文保留和原始信息丢失时请求补充。四个已关闭交互重放均拒绝。访谈同一 Session 第三轮签收，带有前两项失败的处理结果 | 设计前四轮先后遇到端口、封套和空业务流程问题。第 5 轮四次 `spec.lint` 交替传入字符串草稿或只交 `delivery`，改变正文却重复参数错误。正式提交仍有验收条款类型错误。见 `p7/A-technical.log`、`p7/A-replay.log`、`p7/outline-live.json`、`p7/A-stopped.log`。运行构建见 `p7/commit.txt`、`pinHost.log` |
| 取消 C，`service-live-2026121615`，请求 `d1f31963-d998-4536-8610-92f6d25f9f45` | 访谈两轮签收。领域设计从 13 处错误降至 1 处，修正了 12 处 acceptance 类型 | 第二轮同样在明确反馈后重复传入字符串，业务流程列表仍为空。停在 H1 前，未生成真实 Task。见 `cancel-retry/summary.json`、`outline-lint-calls.json`、`outline-check.json` 及该目录 19 项校验记录 |
| 内部研发发起，`service-live-2026121613` | 原票补问、回流和需求确认通过 | 设计评审第二、三轮均少了关闭 outputs 的右括号，修正说明和编号实际存在，但层级错误。未交付。见 `controller-real/summary.md` 和 `design-review-envelopes.json` |

### 停机后的纠正与复验

- `f614e4ca` 补充封套层级反馈，限制可确定的缺括号修复并留痕，保留修正编号校验。`realRepro-2.log` 对原回复离线复现，`proofFix.log` 17 项通过。`467fb264` 区分业务流程清单和可选的扩展工作流引用，补充重试约束。`advice.log` 的 14 和 2 项通过。
- `a4b903b0` 对工作流只展示 `delivery_ref` 与 `value`，管理和讨论保留原有模式。按冻结输出显示完整引用，合并反馈不同字段的格式错误。用步骤会话、合同和确定的参数错误识别重复。即使正文改变，错误的传参形式仍会被拦截。改正参数后，草稿继续按原 Spec 校验，内容不合格仍然不能签收。复核报告专用传输与普通文本保持兼容。
- `diagTools.log` 11 项、`diagFinal.log` 7 项工作流与 5 项内核检查通过。含同一轮连续两组错误、重复被拒、正确传参但内容不合格、最终合格的六次回执。`clippyWF-v2.log` 通过。没有用修正后的程序替换原请求或继续耗用模型。真实 H1、实际受托研发、H2 退修、H3 上线、首单交接、后续增设与变更、真实在途 Task 取消和终局计量仍未验收。E2 保持原判。

### 保留现场与恢复

A 的 28 次执行和 C 的 10 次执行均已收回写权限，分别清除两项临时绑定及 10、5 份会话副本。A 的观察站与 Host 同时退出，最后一次临时访问撤权遇到连接关闭，原授权有效期 900 秒。停止 Host 不等于取消请求。A 的 `812bdfcc`、`56791051`，C 的 `d0734b85` 和内部研发的 `ee773736` 回合仍需核对。重启这些根前先查原回执与副作用。不要代填协议、回写历史或混用签署。后续验证新组合使用新根。

主验收 `joint_engineering.py host-v2` 默认监听 `127.0.0.1:56803`，`service_lifecycle_observe.py` 默认监听 `127.0.0.1:52435`。并行试验可显式加 `--port 0`。保留本机认证，模拟站只展示获准的脱敏记录。常规 DevDesk 启动端口不变。

停机后如需重新查看，以下两条命令在各自终端执行。先将 `root` 设为 `target/domain-onboarding/service-live-2026121614`，`WEB` 设为本轮冻结的 Web 目录。切换实时验收前先停止这两个查看进程，使用相同端口启动实时 Host 和观察站。

```sh
python3 tests/entrypoints/service_lifecycle_snapshot.py --engineering-root "$root" --web "$WEB"
python3 tests/entrypoints/service_lifecycle_observe.py --engineering-root "$root" --case A --snapshot
```

工作台仅在测试程序的临时副本上提供查询，不启用后台调度。网站快照不连接 Host。A 以 12:39:16 的最后一次外部查询为准，原观察站没有持久化 SSE，按原请求从服务公开事件账本导出至该游标，保留 1,228 条事件、15 条已录 RPC 和 5 条业务记录。新观察站直接保存脱敏事件。浏览器已核对外站、接入列表和执行记录。快照仅供查看。
