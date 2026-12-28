# 第三轮分支验收补充记录

本页补充[本轮先期记录](RESULTS.md)中的权限、等待和交付证据，范围见[验收计划](PLAN.md)。测试使用隔离数据、合成身份、测试密钥、本地账本和本地模型。测试中的通过票仅用于检查协议，不构成业务方签字。正式签收、真实商户、付费模型和独立多机专项仍须另行安排。

## C10、D03　决策人与所见内容

| 场景 | 约束和验证 |
|---|---|
| 生产业务会签 | 只看本次待办、指定审批内容和必要状态。检查提交者兼任审批角色时仍拒绝查看和投票，看不到原始输入和文件，事件隐藏载荷及内部执行字段。完成后不能重读请求，授权仍有效时同一命令仅返回原精简回执，撤权后连该回执也不能重放。原浏览器三票检查见[本轮先期记录](RESULTS.md) |
| 会签中途撤权 | 两票场景先投一票，撤销首位签署人，重启 Control。旧令牌不能读取或作决定，第二位签署人可见阻断原因 `approval_revoked`，不能继续通过。请求保持等待，测试方取消 |
| 正式接入 H1、H2、H3 | 申请人不能在 Host 本地自签，已登记 IdP 的断言不能用相同主体自签。复核人员不能再签署本申请。接收决定和应用已保存的决定两处核对。允许原本机申请会话或原网站转交其他独立授权人的签名。伪造验证标志、错请求、停用签发方、旧签署角色令牌均拒绝 |
| 研发授权与合入 | 授权按明确范围办理，单独的研发授权与正式关卡分别处理。三道正式关卡不强制由三个不同的人签署。只有隔离演练 Host 显式开启 `DEVDESK_APPROVAL_REHEARSAL=1` 后才处理静默授权 |
| 首单 | H1 送审前拒绝同来源同组织的申请人自任试点。网站申请可选同组织其他主体或授权的本机操作员，本机申请需指定外部试点主体。试点通道绑定签署时的来源、组织、主体和发布版本。测试核对独立身份、材料下载、发现、重启与撤权 |

部署方要核实不同账号对应独立的自然人。Host 只能核对已登记的身份和签署证据，无法通过字符串识别一个人的所有别名。详见[签署通道](../../../design/reference/domain-service-api.md)和[接入指南](../../../plugins/domain-onboarding.md)。

## D04、D05、D12　隔离、用量与共享

- 按[客户独立部署边界](../../../design/organization-boundaries.md)验收。额外在同一测试数据库中，用两套租户和数据库账号提交相同订单号、请求键和文件名。各自完成一次测试转账，下载同名、内容不同的回执并逐字节核对。互换真实请求及成品文件编号后，双向拒绝快照、事件、归档、诊断和下载。检查另一个租户的记录在 Runtime、Adapter 和 Control 的账号下均不可见。此项不扩大客户部署范围。
- `service.trace` 明示诊断用途、非计费及承担方待定。分页中断、计数不符、游标或轮次重复、快照变化均不能把缺失用量作为准确的零。每条缺口注明项目、原因和负责角色。已知用量按根去重，费用按币种列示，不能据此认定实际扣款。
- 跨项目方法在发布前先向 Host 获取实际允许导出的正文、适用条件和版本摘要，确认时带回摘要。候选、项目或版本改变后重新核对。Playwright 先让服务器返回过期修订，核对错误可见且不能确认，再用与项目内候选不同的导出响应核对页面和发布命令。测试先复现刷新后详情自动收起、错误不可见的问题，修复后通过。真实内核的导出、摘要不符拒绝、接收方评估和撤销另由 RSI 测试覆盖。发布人仍要检查正文里是否包含专有事实。

## D06　追问与等待

- `allow_supervisor` 明确允许后，只有问题、条款引用、H1、模型修订、委托身份及修订一致且唯一时才使用已签事实。缺项、歧义和同文不同指向都交给人。委托被替代后拒绝迟到答复。
- 新报告、问题或状态写入委托账本后，提前调度匹配的观察请求。通知只调整扫描时间，不能当成业务输入。调度器仍重新读取票据、授权和有效修订。漏通知时每 5 秒检查一次，最长 300 秒回到处理器巡检。运行中的内部报告包含工作流修订号，不能据此推定已有业务进展。只有已回报和已接纳的委托才按报告摘要变化触发处理器，运行中另行比较可见进度、问题和目标。
- 两个隔离的 SQLite 项目实测 3600.013 秒。空闲票据共检查 709 次（含结束时的额外一次检查），12 次到达 300 秒巡检时点，误判变化 0 次。结束后追加问题，立即检出变化。撤销入口后重新观察，原授权被拒。两项测试均通过，日志见 `target/responsibility/hour.log`。
- 长测在增加定向事件通知和内部摘要过滤前启动。后续从正在观察的原始项目只读取得修订 1 的 `offered` 票据，新旧算法得到相同标记 `delegation:bd24e63190b31a889037d6e84cb5c7f4ab009b5e88842f114ebf5872ee2f71d2`。原票据与回放见 `target/responsibility/hour-ticket.json` 和 `target/responsibility/hour-replay.log`。最终版定向通知、720 次内部报告连续变化、进度变化与正式回报摘要变更另测通过。此项只测实际观察函数和巡检时点，不把定时到期计作变化通知，也不测整个调度进程的空闲 CPU。

## D22　交付及用量证据

长正文先经 `spec.lint` 校验和保留正文，再用 `output_reference` 作答。脚本驱动的 11 项集成测试覆盖长输入、分段草稿、重启、旧修订、截断、补交、超时对账、拒绝和返工。对照原执行与预算，不能用消息数量推断业务重做次数。

[交付分析脚本](../../../../tests/live/delivery_evidence.py)在只读事务中核对项目、根流程和完整用量分页。要对齐同一执行快照，在执行结束后以该根和项目查询 `query.sessions` 的 `view=usage`，把包含末页的结果数组交给脚本。按每次步骤执行列出一次通过、确定性格式修正、请求补交、合并补交、交付驳回和实际返工。各类可以重叠。保留轮次和执行标识、耗时与用量，省略正文及工具实参。没有模型计量时，不能将零个已知 Token 当成免费。

| 隔离驱动和根流程 | 调度至首轮 | Host 轮次 | 提供方观测 | 其中工具 | 终轮至步骤落定 | 已知费用 |
|---|---:|---:|---:|---:|---:|---|
| Pi `40bc7fc5-347e-fcca-4617-13965f4d3ec5` | 2737 ms | 32205 ms | 1061 ms | 456 ms | 0 ms | 未知 |
| DSH `9c914758-2742-0b1f-6c4c-a6a418872c70` 首步 | 1674 ms | 13252 ms | 缺测 | 缺测 | 0 ms | 未知 |
| DSH 同一流程的确认步 | 720 ms | 14368 ms | 缺测 | 缺测 | 0 ms | 未知 |
| Pi 长正文 `ef777539-0c31-cac7-5e84-f25fda0af7a2` | 4076 ms | 36162 ms | 1602 ms | 866 ms | 0 ms | 未知 |
| DSH 长正文 `e86501a2-4eb9-c7dc-3db8-33dbf25da895` | 3100 ms | 30326 ms | 缺测 | 缺测 | 0 ms | 未知 |
| Pi 截断补交 `97969de6-f71e-c7a1-d8c9-206c2d894e26` | 3360 ms | 27226、22393 ms | 1263、489 ms | 562、0 ms | 0 ms | 未知 |

长正文为 17,310 个 UTF-8 字节，包含中文、表情符号、引号、换行和代码。Pi 和 DSH 均通过一次工具调用保存，步骤仅提交引用，按交付记录逐字核对封存正文。返回的 `spec_lint_digest` 为 `68b2ac137acbabbe1c7dfcdf17f8af02ed9b3513cf6e6f351d836565630a53ca`，按 JSON 字符串的序列化结果计算。

另一次 Pi 试验把首轮回复截断在摘要第 5 个字符处。原会话第二轮从既有工具回执恢复引用，成功封存同一正文。核对整段流程的用量分页、两轮会话和工具记录，得到一次格式补交、零次业务重做。两轮合计一次 `spec.lint`，补交没有再执行工具。

表中为真实 CLI 与本地固定模型的样本。提供方和工具耗时包含在轮次中，各列不能相加。单次计时不用于外部性能承诺。

## 复验入口

在仓库根目录使用 Node 24、仓库 SDK、可用的本地 Docker、已准备的 Harness 和预先构建的 Host。真实 CLI 夹具使用全新的报告目录，测试会在该目录写入 `delivery-evidence.json`。单独分析其他已授权的快照时再使用最后一条命令。以下运行时测试会创建隔离的测试存储。长时间观察单独执行。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
cargo test --locked --offline -p devdesk-host -- services::idp_tests services::composition_tests services::approval services::release::tests services::accounting services::pilot_run services::watching services::workflow::gates domains::delegation:: domains::handoff::
cargo test --locked --offline -p devdesk-host -- services::watching::observed --include-ignored --nocapture
python3 scripts/check/runtime-suites.py execution tenants --host "$PWD/target/debug/devdesk-host" --out "$PWD/target/responsibility/cluster"
node --test plugins/domain-onboarding/services/lifecycle/tests/lifecycle.test.mjs
DEVDESK_PYTHON="$(command -v python3)" DEVDESK_E2E_PORT=4771 npm --prefix web run test:e2e -- tests/browser/kernel/project-improvement.spec.ts --workers=1 --output target/responsibility/publication
cargo test --locked --offline -p devdesk-adapters --test orchestration -- decision_principals::rsi_personal_first_method
cargo test --locked --offline -p devdesk-engineering-adapters --features test-fixtures --test configured_workflows -- text_drafts_are_exact a_reconciled_turn_delivers the_original_work_and_budget large_delivery_inputs truncated_completed_turn a_step_corrects_its_checked_draft a_supplemental_input automatic_review_blocks_rejection policy_rework_shares_limits pending_service_keeps_its_original_target
python3 -m unittest discover -s tests/live -p 'test_delivery_evidence.py'
python3 tests/entrypoints/pi_harness.py --provider pi --phase project --long-delivery --binary target/debug/devdesk-host --reports target/responsibility/pi-long
python3 tests/entrypoints/pi_harness.py --provider dsh --phase project --long-delivery --binary target/debug/devdesk-host --reports target/responsibility/dsh-long
python3 tests/entrypoints/pi_harness.py --provider pi --phase project --truncate-long --binary target/debug/devdesk-host --reports target/responsibility/pi-resubmit
python3 tests/live/delivery_evidence.py "$PROJECT_DB" --project "$PROJECT" --root "$ROOT_ID" --usage "$USAGE_PAGES"
```

本地结果保存在 `target/responsibility/`。Host 最终定向测试 138 项通过（122.36 秒），一小时实测另行运行并通过。生产执行组 167 秒通过。租户组首次在并发构建时超过隔离用例使用的 10.5 秒预占时限，测试改用仓库已有的长预占夹具，保留四次审批、数据库权限断言和专门的过期测试。重跑全组 370 秒通过，追加双向成品文件校验后单独重跑 `apart` 通过。生命周期 12 项、项目改进页面 9 项（含跨项目发布）、RSI 共享全链 1 项、交付集成 11 项、分析脚本 3 项通过。Web 类型检查、lint 和 Core 构建通过。
