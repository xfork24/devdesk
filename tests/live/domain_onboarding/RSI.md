# 领域接入团队的真实改进试验

这些脚本适用于安装接入包的本机临时 Host。模型和 Harness 来自实际安装的包。项目、登记编号、派单记录和人工反馈均为合成样本。试验只修改该临时目录中的项目设置和改进策略，不能代替业务项目验收。运行会使用已配置的真实模型额度。

## 启动与留证

先构建 Host 和接入包。在仓库根目录执行以下命令，分别在私有目录保存启动、讨论、策略和改进回执。凭据仅由 Host 加载。缺少模型访问权限、Docker 或运行镜像时应检查对应准备错误，不能换用模拟器计算通过率。

```sh
export RUN=target/domain-onboarding/rsi-live/trial-01
export RSI=tests/live/domain_onboarding
.venv/bin/python "$RSI/rsi_host.py" --output "$RUN" \
  --host target/debug/devdesk-host --archive target/domain-onboarding/packages/domain-onboarding-0.1.0.zip \
  --credentials .env --seconds 10800
```

如只验证主管流程或分析师，可在首次启动时追加 `--harness builtin-harness-codex-managed:2 --harness builtin-harness-dsh-multi-provider:3`。续接时只核对此 Host 的安装记录及版本，缺项会列出。准备阶段不会在续接时重放。

等到 `ready.json` 出现，另开终端，沿用上面的 RUN 和 RSI。一次只启动一至两个试验。普通的项目讨论完成后，脚本挑选本轮真实经验并提交用户反馈，提案交由原 Agent 完成。脚本在收到改进请求后退出，后台工作由同一 Host 推进。

```sh
.venv/bin/python "$RSI/rsi_dispatch.py" --output "$RUN"
.venv/bin/python "$RSI/rsi.py" --output "$RUN" analyst
.venv/bin/python "$RSI/rsi_observe.py" --output "$RUN" analyst
```

- `dispatch` 验证主管的流程改进。先运行旧流程复现登记错误，再要求主管仅在授权的取值范围内修正工具参数。独立 Agent 评审前，Host 对原问题、两条留出记录和两条旧记录分别运行三次旧流程和三次候选。原错误与留出错误必须修复，旧行为必须保留。另保存越权修改审批字段遭拒的 `protected.json`。流程参数改进通过独立评审后按策略由 Host 采用。
- `analyst`、`architect`、`engineer`、`tester`、`reviewer`、`operations`、`coordinator` 分别验证项目内的个人方法。各岗位的触发规则由试验反馈提供。脚本不写候选正文。每次对照由真实 Agent 独立执行，核验 30 个原生会话、模型、Harness、候选加载与只读权限，核对输入、任务、环境以及每轮可计量用量。每次登记冻结 160 万 token 及总耗时预算。首批分析师和运营岗登记了 45 分钟。并发环境中单轮冷启动有时超过两分钟，之后的新项目登记 90 分钟。已登记的试验保持原预算。
- `rsi_reference.py --output "$RUN"` 在两个新的接入项目之间测试工程岗的通用经验。只允许接收只读的旧数据兼容性观察，原始快照读取必须失败。撤回后新请求不得再携带参考，原有回执应保持不变。此项验证经验引用，个人方法采用另行验证。

再生成的两项测试各自启动短生命周期 Host，使用合成 Skill 或项目 Standard 覆盖项，无需模型凭据。

```sh
.venv/bin/python "$RSI/rsi_rebuild.py" --host target/debug/devdesk-host --output "$RUN-goal"
.venv/bin/python "$RSI/rsi_workflow_rebuild.py" --host target/debug/devdesk-host --output "$RUN-fixed"
```

## 核对实际产出、采用和回退

默认运行 `rsi_observe.py` 只读当前试验并保存 `request.json`。核对提案内容与反馈一致、实际用量和对照齐全、独立评审理由充分且未修改权限后，在已授权的合成项目传入已检查的确切候选摘要。未获授权请停在只读检查。

```sh
.venv/bin/python "$RSI/rsi_observe.py" --output "$RUN" analyst --apply "$INSPECTED_CANDIDATE_SHA256"
```

个人方法在 `awaiting_decision` 状态再次核对采用预演和策略修订，再调用正式决定接口。进入 `using` 后重复执行同一命令，用新登记编号检查实际加载。进入 `finished` 后再次执行，检查原 Agent 的反馈和实际使用结果，获取回退预演，按确切修订回退，再执行同一输入。主管流程使用 `dispatch` 参数在 `finished` 后检查回退。`bindings.json` 核验提案、独立评审及反馈会话的 Agent、Capability、模型、Harness、工具与权限修订。个人方法同时核验实际使用与回退会话的岗位绑定、项目私有 Skill 引用及正文。仅当 `verified.json` 落盘才表示上述核对全部通过。

`needs_reconciliation` 表示原操作结果待核对，不能视作失败后自动补发。保留现场，以独立目录承载新的合成样本。完成后执行 `touch "$RUN/stop"`，等待测试 Host 正常退出并释放本地凭据副本。续接同一数据目录时沿用启动参数并加 `--resume`。原生协议和目录中的运行材料均为私有记录，不应提交。

## 2026-12-14 的定向验证

本地证据目录为 `target/domain-onboarding/rsi-live/bounded/`。下列结果适用于独立合成任务。

七个岗位中，主管的流程改进和五个功能岗的个人方法完成采用、后续执行与回退。工程岗出现独立拒绝和对照结果不确定，尚未完成采用、后继验证与回退。各项目最终结果汇总在 `../verification-summary.json`。

| 路径 | 核验结果 |
|---|---|
| `dispatch/protected.json` | 真实 Host 拒绝把审批字段列作可编辑参数。另用 `candidate_changes_only_explicit_values_on_the_frozen_base` 和 `paired_evaluation_accounts_for_all_repeats_and_rejects_cherry_picking` 验证候选越权和旧样例退化被拒绝。 |
| `dispatch/request.json` | 请求 `workflow_improvement_request:4beb2aae-aa13-556e-91cf-ae42836edcd4`。接入主管使用 Codex 和 GPT-6.2 Sol High，唯一改动为把派单目标来源从 `/cached` 切到 `/receipt`。工程岗使用 DSH 和 GLM 5.3 Flash 独立评审。评审记录了无法读取原始材料的限制，依据冻结摘要及实际运行结果通过。 |
| `dispatch/verified.json` | 30 次工具流程对照，旧版 9/15，候选 15/15。正式采用后由原主管签收，随后检查回退预演并调用正式回退。项目配置修订 1、2、3 的同一输入输出依次是 crew-A、crew-B、crew-A。 |
| `analyst/verified.json` | 请求 `workflow_improvement_request:36105298-8484-3736-ac9b-50a3eba7b3ea`。分析师 Codex 和 GPT-6.2 Sol High 生成大写 K 触发补问小计行的项目内 Skill。30 个真实会话，旧版 9/15，候选 15/15，分别 281142 和 286042 token。工程岗 DSH 和 GLM 5.3 Flash 使用冻结报告与执行快照独立通过，注明直接读取受限。核对预演后采用。未见编号 K61 触发补问，原分析师签收。首次回退遇到存储忙，重新读取核对预演摘要仍一致，以同一命令编号成功回退。K61 恢复不触发。 |
| `../counted/operations/verified.json` | 请求 `workflow_improvement_request:25593f78-a821-161d-774c-e5a0829f3960`。运营岗 ZCode 和 GLM 5.3 Flash，架构师 Codex 独立评审。30 个真实会话，旧版 9/15，候选 15/15，分别 268589 和 266022 token。新编号 S61 触发复查上一版回退材料，回退后不触发。此项只测是否触发。签收的自然语言把执行采用的协调器写成提案人，并混淆候选与审批摘要。结构化记录显示原运营岗提案，两摘要各自绑定不同内容。已修订新模板以区分这两项，原回执按原样留存。 |
| `../counted/reviewer/verified.json` | 请求 `workflow_improvement_request:36affca8-1d41-7eb9-8243-3ec77a4d1dea`。审查岗 OpenCode 和 GLM 5.3 Flash，架构师 Codex 独立评审。30 个真实会话，旧版 9/15，候选 15/15，分别 203149 和 201738 token。新编号 R61 正确触发跨夜班次切日复核，原审查岗签收，回退后不再触发。同一命令在短事务冲突后重试，保持了原修订、摘要和命令编号。 |
| `../arch/architect/verified.json` | 请求 `workflow_improvement_request:ccd9d584-aaa5-6af6-641f-69c19fe5c076`。架构师 Codex 和 GPT-6.2 Sol High，工程岗 DSH 独立评审。30 个真实会话，旧版 9/15，候选 15/15，分别 270892 和 276452 token。A61 正确触发追溯单位换算前原始列，回退后不触发。修订指引后，签收区分了提案岗和采用执行者，分别列出了候选摘要与审批摘要，说明仅有后继加载回执。 |
| `../meterfix/tester/verified.json` | 请求 `workflow_improvement_request:55cb8c1d-29e8-43c5-a90b-b2d60f1b7f8c`。测试岗 Pi 和 GLM 5.3 Flash，架构师 Codex 独立评审。新项目 30 个真实会话，旧版 9/15，候选 15/15，分别 125969 和 131632 token。T61 正确触发分子分母来源复核，回退后不触发。签收依据冻结反馈，直接读取原始记录受限。本轮未重现限流。评审指出候选耗时约增加 23%，用量约增加 4.5%，仍在登记预算内。 |
| `../mapping2/engineer/inconclusive.json` | 请求 `workflow_improvement_request:86933f25-d540-04d0-c2cd-664bc0b9d33f`。工程岗 DSH 和 GLM 5.3 Flash，旧版 6/15、候选 14/15，分别 230911 和 235501 token。Host 以 `conditions_changed` 结案，未进入独立批准或采用。原工程岗签收了不确定结果。 |
| `reference/verified.json` | 两个接入项目的工程岗真实会话通过。直接读取原项目快照被拒绝。新项目只得到兼容性观察。撤回后新轮次没有参考且历史回执保留。 |
| `../rebase-4/verified.json` | 使用合成的项目内 Skill，在真实 Host 中重新生成目标团队并安装。激活后仍保留原选择。预演批准后复用私有 Skill 引用，归档内不含私有正文和引用。修改同一岗位的候选被阻止。连续两次再生成均保留同一项目方法，回退后恢复原绑定。 |
| `../fixed-2/verified.json` | 真实项目使用 `editorial-review.standard:1`，覆盖项将工具参数改为读取原始标题。新需求仅修改交付名时，生成模型保留应用过的字段选择和人审。双改同一字段时返回冲突路径。 |

额外的主管个人方法试验在旧 Host 的第 19 次调用遇到冷启动超时，留存 18 轮和待核对状态。它与已完成的主管流程改进分别记录。其他功能岗的正式采用和后继执行以各自 `verified.json` 为准。

Pi 测试岗第一次试验（`runtime2/tester/blocked.json`）提案达到原模板的 300 秒上限，保留待核对状态。新模板明确使用冻结输入，取消无关目录搜索，并将改进模板单步期限设为 600 秒。第二个独立项目（`runtime3/tester/missing-metering.json`）提案成功。第七个样本中 Pi 遇到 3 次 HTTP 429 限流空帧后同轮成功，旧适配器将整轮计量判为未知。保留现场并停止这个项目，未改写原样本。修复后的适配器仅排除明确未进入推理的限流帧。`cargo test --locked -j1 -p devdesk-adapters --lib harness::pi::` 的 3 项定向测试通过。

DSH 工程岗在 `meterfix/attempts/engineer-bad-summary/` 的试验第 19 轮把摘要写入 `outputs.summary`，Host 按正式契约拒绝。该次试验留下 18 份完整记录和 `blocked.json`。步骤终态为 `failed`，请求已 `blocked` 且禁止继续写入，无法用 `workflow.step.input` 补正。新项目在任务说明中明确顶层 `status`、`summary`、`outputs` 平级，沿用相同检查条件和预算，重新登记完整试验。旧记录不参与新试验。

第二项工程岗试验的拒绝和签收见 `meterfix/engineer/rejected.json`。请求 `workflow_improvement_request:d28cd724-52bd-148b-6dd5-9a3c3e39712a` 完成 30 轮，原方法 9/15，候选 15/15。候选明确要求同一轮完成旧版模板映射核对，原有布尔断言仅覆盖是否触发。独立架构师据此拒绝采用。工程岗签收了拒绝理由，未产生采用或回退记录。

针对证据缺口，工程样例保留原五个编号，增加旧列、期望目标列和当前目标列。独立断言分别核对 `extra_check`、`mapped_target`、`legacy_mapping_result`。G17 的映射应匹配，G44 应发现差异。M16、X23 和 H11 跳过检查。脚本核实每条断言的字段路径、输出编号、匹配状态和内容摘要。实际使用与回退都用新编号 G61，期望列为 span，当前列为 length。每项试验独立留证，不能用重跑结果改写已拒绝的请求。

`mapping/engineer/blocked.json` 保存了提案 JSON 重复 `status` 被拒绝的记录。新版内核模板明确成功交付顶层三个字段只出现一次，沿用原格式校验。个人方法、流程改进的旧模板修订均保持不变。模板初始化、持久化回放和权限隔离由 `cargo test --locked -j1 -p devdesk-core --lib workflow_improvement::personal::template_tests` 覆盖。

最后一次工程岗对照的 `mapping2/engineer/observations.json` 按正式输出 ID 读取了 30 份不可变回执，逐项核对全部 90 条字段摘要和断言。原方法对 M16、X23 和 H11 各误触发一次。候选正确处理了 G17 和 G44，但在 H11 第三次执行时识别出编号不符合大写 G 前缀，仍错误触发了映射核对。保留这次结果，停止复测。后续可将明确的编号条件表达为可执行规则，由执行器判定触发并核对回执一致性。

### 追加一次工程岗判定依据检查

在前述对照结束后，新增一个有明确修订的独立试验 `basis/engineer/`。使用 `rsi.py` 的 `--previous-engineering-run` 参数指向 `mapping2/engineer/`。脚本先核对原始会话、H11 交付值和封存断言摘要，再把失败原因作为用户反馈交给提出方法的工程岗。两组执行使用同一通用任务和交付契约，不在任务中指定触发字符或传入历史答案。原五个输入、每侧三轮及三项映射断言完全保留。

试验先要求 Agent 分开记录 `actual_prefix`、`rule_prefix`、`matched`、`reason`，再决定是否执行。无已装载规则时，规则前缀记为减号。交付结构要求依据代码、是否命中、是否执行和映射输出属于同一分支。新增三项断言核对实际首字符、命中与依据。原样例输入与断言对照、15 个依据矛盾反例均通过本地检查。该检查只验证合成任务契约，不能替代 Agent 实测。

请求 `workflow_improvement_request:f6c44d9f-2a0a-32c0-0d5a-333bcc386d39` 中，DSH 在提案回执写入了两个不同的顶层 `summary`，并多写一个右花括号。Host 按正式 JSON 契约拒绝，状态为 `blocked`。未进入配对测评、采用或回退。原始输出与核验记录见 `basis/engineer/last.json`、`blocked.json` 和 `stopped.json`。按一次请求限制停止，保留之前的不确定结果。

上述 12 个 RSI 临时 Host 均已停止。回收 272 份隔离会话登录副本、空认证文件和 DSH 会话凭据。使用 `probe_credentials.py` 逐个复查，剩余为零。保留运行记录供排查。
## 提案格式退回的定向验证

工程岗被拒的结果保持不变。新增限制只允许原提案岗对首次 JSON 解析失败的只读单步提案补交一次。Host 核对请求、策略修订、到期时间和已有预算。保留原输出，两轮均计入预算，不替 Agent 修正文案，也不重新执行测评或独立审核。

`target/domain-onboarding/proposal-format4.log` 使用测试 Harness 覆盖首轮重复字段、第二轮更正、两次计费预留与结算、独立决定和回退。该项验证平台处理逻辑。真实工程岗仍未通过方法采用条件。
