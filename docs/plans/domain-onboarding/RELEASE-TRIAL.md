# 领域接入试装、签署与交接分项记录

**2026-12-14，开发环境定向验证。** [实施记录](EXECUTION.md) · [验收定义](ACCEPTANCE.md) · [实施计划](PLAN.md)

本轮在隔离 Host 上验证 P2b、P2d、P2e、P3c、P4a 的部分链路。未执行 P5 全量验收。以下路径均以仓库根下的 `target/domain-onboarding/upgrade-live/` 为基准。每次运行产生独立目录，样例、截图、日志、回执均留在本机，不进入发布包。

## 证据边界

[网页用例](../../../tests/entrypoints/onboarding_web.py)载入接入包实际网页和 RPC 声明。测试包使用固定的无外部效果 Worker 产生受审内容，流程由 Rust 驱动。正式 Host、Docker 隔离 Worker、SDK 构建、一次性密钥签名、候选试装、项目采用、沙箱 iframe 上传与浏览器下载均走正常入口。[浏览器脚本](../../../tests/browser/domain-onboarding/signatures.mjs)只对本次生成的回环地址、隔离项目和指定命令接受操作员弹窗。

这组证据验证系统执行与门禁。需求沟通质量、真实分析师交付、实际工程委托、人工业务认可和生产投产需另行核验。本轮未改真实项目，也未向外部仓库或正式环境发布。测试 Host 由脚本退出时关闭，已复查无本组残留进程。临时数据库、令牌与一次性私钥已随临时目录移除，现场按下文保留的输出复核，不能重新连接旧进程。

## 网页主链路

最近一次通过记录为 `web-revised.log` 和 `signatures-8rlvc5yg/evidence.json`。下表的截图和文件均在该目录。接入根执行为 `5a1baa7e-c38b-7403-6350-19c88aef0a2f`，候选与实际安装的 SHA-256 为 `2ddaae97d364d30c03b9d73b4e5b2d17d498f010d6b37f2f2f664d6b7943f14c`。业务日均为合成样例日期。

| 观察点 | 实际结果 | 可复核的文件 |
|---|---|---|
| H1 需求 | 网页上传两份 12 月 14 日输入，检查材料，按本版需求试算。试算前确认按钮禁用。公开样例工程量 30、工时 12、工效 2.50，阶段进度可见 | `requirements.png`、`public/rendered.xlsx` |
| H2 业务验收 | H1 后另交 12 月 15 日两份留验输入和独立预期。第二个临时 Host 运行同一候选，预期文件留在核验侧。3 组明细共核对 21 个单元格，下载的留验成品与核验对象摘要相同。留验前验收按钮禁用 | `holdout.png`、`holdout/预期日报.xlsx`、`holdout/rendered.xlsx`、`holdout.execution_id` |
| H3 上线 | 展示候选摘要和试点范围。三次独立操作员确认均有对应审批记录。安装、激活和配置后仍等首单 | `release.png`、`awaiting-first.png`、`approvals` |
| 下载中断与首次交接 | 12 月 16 日首单只生成一次。断开下载、篡改返回字节均无成功回执。浏览器保存后再故意丢弃接收回执，接入仍为 `awaiting_first`。重启并更换会话凭证，复用原件再次下载，核对内容、签署、实际配置、批次、执行、接收和复算结果，仅一次进入 `handed_over` | `pilot/without-receipt.xlsx` 与 `pilot/rendered.xlsx` 字节相同，`handed-over.png`、`first` |
| 同日更正 | 自动带入第 2 版修订号，原输入未改变时不可提交。替换材料、双击生成，只发送一次启动命令。新版与独立预期一致，旧版标识替代版本并提示重新取件 | `correction.png`、`corrected/rendered.xlsx`、`corrected/预期日报.xlsx` |
| 关联修订 | 从新版成品申请规则修订，Host 从交接记录查回原接入项目。重放同命令返回同草稿，换说明复用编号或错摘要均拒绝。草稿初始没有跨项目复制的原件，用户核对来源并另交两份材料，启动新根执行 `cdc8b578-8848-5c3f-5da4-4ba0a897040c`，新 H1 未签，原交接记录不变 | `feedback-command.json`、`revision.png`、`reopened.png`、`feedback` |
| 问题分流 | 工具缺陷另建关联草稿。受控 Worker 没有可联系的分析师，方法反馈返回明确拒绝，未代选其他角色 | `defect_draft` 及网页用例的反例断言 |

## 升级与回退

[升级用例](../../../tests/entrypoints/upgrade_smoke.py)的两个项目共用同一业务领域。新版本保留旧 Standard、流程和实体绑定，试点采用三位精度，另一项目继续按两位精度运行。主证据为 `network.log`、`run-c6y8r3nw/evidence.json` 及同目录下的五份 `rendered.xlsx`。这是独立于上表的较早一次分项运行。

| 下载目录 | 业务日 | 实际 E3 与显示格式 |
|---|---|---|
| `first/` 原试点 | 12 月 16 日 | 2，`0.00` |
| `upgraded/` 原试点升级 | 12 月 17 日 | 2.333，`0.000` |
| `unaffected/` 另一项目沿用旧版 | 12 月 17 日 | 2.33，`0.00` |
| `next/` 试点后继批次 | 12 月 18 日 | 2，`0.000` |
| `restored/` 试点回退后新接单 | 12 月 19 日 | 2.33，`0.00` |

- 项目原有的 37 分钟超时、Harness 权限、角色绑定与调度方式均逐项核对。代次由 2 到 3，再到 4。回退恢复原活动包摘要与试点完整配置，旧版首单仍可查，另一项目的选择保持不变。
- 等首单期间重启后，新增项目、强制激活其他版本、改变另一项目配置及写入其业务实体均被阻止。`gate.log` 另验已获准的在途调用先排空，再锁定版本切换，重开后保护仍有效。
- `sdk-feedback.log` 的 5 项 SDK 检查通过。覆盖能力清单摘要、固定工具版本、Role 与 Harness 绑定、重复构建可复现，以及用 `--previous-archive` 连续构建 1、2、3 版并核对保留的历史定义。同版冒充升级被拒绝。

## 两项目的模板、修订和回退后制表

2026-12-14 15:09（新加坡时间）补验。[双模板用例](../../../tests/entrypoints/report_template_upgrade.py)在同一 Host 创建独立接入测试项目和两个业务项目。证据为 `template-live.log`、`templates-3orqsb5s/evidence.json` 及同目录文件。三个版本均以真实受管构建、一次性密钥、试装和三次测试签署发布。测试 Worker 只准备签署内容。模板必须匹配各自 Standard 引用的规则内 SHA-256。此次用同一活动包保留的不同 Standard 实现两个项目使用不同模板，未做同一 Standard 内的模板任选。

| 合成业务日 | 试点项目 | 第二项目 | 本次核对 |
|---|---|---|---|
| 12 月 16 日 | V1 甲区明细表 | 首单后创建，沿用 V1 | `initial`。两项目分别设定 37、18 分钟调度超时 |
| 12 月 17 日 | V2 乙区汇总表 | V1 甲区明细表 | `pilot-B`、`other-A`。V2 活动包保留 V1，模板标题、冻结窗格、打印区、合并和第二工作表均可识别 |
| 12 月 18 日 | V3 乙区汇总表，E3 为 2.333 | V1 甲区明细表，E3 为 2.33 | `revised-B`、`retained-A`。预演后把第二项目调度超时改为 23 分钟，旧 H3 被拒且没有发布任务，见 `stale.json`。重新走完整签署。V3 激活后重启 Host，未交接前拒绝另建项目，前三份成品仍可按摘要取回 |
| 12 月 19 日 | 回退至 V2 乙区汇总表，E3 为 2.33 | V1 甲区明细表，E3 为 2.33 | `restored-B`、`restored-A`。恢复 V2 原包与试点配置，第二项目配置保持不变。两个项目都再次完成网页制表 |

七个目录各保留两份原件、正确和异版模板、独立预期、实际成品、`receipt.json` 与 `verified.json`。每次先试传异版模板，提交按钮禁用，未发起工作流。替换后各发起一次，七个不同执行都按本项目采用的 Standard 和 Workflow 完成，每份核对 23 个非空单元格，复算与下载摘要一致。最后回读全部七份原成品均保持原 SHA-256。另存三份 `candidate-*.zip` 和 `manifest-*.json`，V2 保留 V1，V3 保留 V1、V2。激活代次依次为 2、3、4，回退后为 5。

此处使用合成修订输入直接发起每版受管构建，证明模板与选择隔离、再生成、升级、回退以及后续制表。网页主链路中的规则反馈草稿属于另一接入事项。两者没有串成一次由用户反馈驱动并经真实岗位重签的再投产。

## 发现的问题与复测

| 现场 | 处理与结果 |
|---|---|
| `run.log` 等新版下载 18 秒超时，`postcheck.log` 等 75 秒仍见 `render` 排队 | 核对试点权限后，在采用前检查自动派发权限。`permission-probe.log`、`run-91plsd86/permission-refused.json` 证明只读试点在构建阶段被阻止，两项目均未改动。保留有权派发的原项目配置后通过上述五次下载 |
| 预演后改变另一项目配置，旧 H3 可能漏掉影响 | `run-5v1g1h_y/refused.json` 保留签署拒绝及待签状态。`drift.log`、`run-6qnzgzap/evidence.json` 记录重新预演并独立签署后升级、后继运行和回退 |
| 留验预期 E3 故意填错，另有直接签署、主管和待审批入口 | `occ-mismatch.log` 记录三个入口均拦住 H2，差异只报位置。`occ-optin.log` 验证旧版未签 H2 的受管流程显式加入留验，21 格通过，重启、首单和回退成功。`compare-samples.log` 中 2 项通过，包括比率相同但 30/12 错报为 60/24、公式、额外行、隐藏行、额外工作表、精度、日期和打印区域 |
| 明确聊天答复可能替代正式签署 | 在正式确认及待审批计票两处约束强制决定。`chat-live.log` 中 3 项通过，逐个给 H1、H2、H3 提供与当前审批完全匹配的聊天答复，均保持待签，无新增签署。普通非强制流程和多待办规则仍通过 |
| `webprobe.log` 早期上传等待超时。另一次隔离 Host 激活超过测试客户端 15 秒等待 | 浏览器按真实材料提交回执等待，`webprobe2.log` 通过。隔离测试客户端改为 75 秒，正式试装客户端默认值仍为 15 秒。后者失败的日志被重跑覆盖，不据此推断生产容量 |
| `web-revision.log`、`signatures-woiwwg29/failure.png` 显示阶段进度未声明 RPC，且重启后修订执行发生 Worker 超时，停在待核对 | 补齐阶段进度和任务预览 RPC 声明，构建更新后的 Host 再跑。新运行验证进度可见、无缺授权提示，关联修订到达未签 H1。未将超时执行强制改为成功，也未在同一失败现场验证恢复 |

## 逐项复核与撤回签署

2026-12-14 15:00（新加坡时间）补验。以下事例使用不同隔离项目。

- `audit-focused.log` 检查来源、加工、交接、异常、工程约束与验收六类复核。移除每类、重复或伪造发现编号、遗漏处理依据均被拒。`audit-intake.log`、`audit-launch.log` 验证新版接入包定义、独立评审输入绑定、SDK 构建和实际 Host 启动。新版签前由 Host 核对评审岗位、会话、冻结输入、不可变交付以及逐项答复。旧版冻结工作流无新标签，仍按原 H1 处理。此处未用真实团队再跑一次新契约或验证自然语言证据的真实性。
- `withdraw-fixture.log` 首轮已验证撤回 H1 后不能签 H2，撤回 H2 后不能签 H3。但 H3 撤回后，独立材料通道还能上传。修复传输入口对项目发布状态的检查后，`withdraw-admission.log` 重跑通过。试点原件可读，新上传、在途分块与提交、新建批次及启动既有批次均被拒。重启后同一撤回命令回放原凭证，继续发布被拒，显式回退成功。原决定和交付保留。另验跨根换证、改命令内容重放、重复撤回、已签未接纳时另开相同签署请求均被拒。
- `withdraw-web.log` 及 `signatures-hak7aosd/` 使用接入包实际页面、隔离 Worker 和浏览器确认 H1，再填写原因并确认撤回。`withdraw-command.json` 和 `evidence.json` 的执行、输出、签署编号、原因和命令一致。`withdrawn.png` 留存撤回状态。H2、H3 撤回只走了正式 API。已交接版本保留历史，须独立核对后回退。
- `withdraw-clippy.log` 验证 Host 二进制的 Clippy 检查。RPC 目录初检为内核 324 项、软件工程 23 项。

## 独立试装与差异位置

[试装专项](../../../tests/entrypoints/report_trial.py)为同一份签名包逐次启动独立 Host。每次都使用新数据目录，仅在试装进程退出后读取独立预期。反例在试装前由固定样例产生，不读取被测制表逻辑的结果。`trial-discrepancies.log` 记录全部 11 个拒绝和一次通过。

| 试装内容 | 观察结果 |
|---|---|
| 预期工程量错误、公式、精度不符 | 均被拒，位置分别为工作表 1 的 C3、E3、E3。返回不含预期值与独立答案名 |
| 预期有隐藏行、隐藏列、打印区域变化、增加工作表 | 均被拒。前三项只定位到工作表，最后一项仅指明工作表不一致 |
| 核验运行文件摘要变化 | 试装启动前在 `verify.py` 报 `trial_drift` |
| 原始明细错日、单位不符、未经复算的公式 | 试装返回制表步骤 `render` 及对应原因。另测材料预览定位到原件 D2、E2、C2，见 `trial-preview-locations.log`。尚未把原件位置传入试装失败回执 |
| 独立正确预期 | 原签名包重新隔离试装，执行 `571cf8c7-4330-fe9b-0b21-b47a4ef7497d`，11 个非空单元格全部匹配 |

### 超过内联限额的报表

[大报表用例](../../../tests/entrypoints/report_large.py)创建 1,800 组独立样例。第一轮 `trial-large.log` 完成末行差异拒绝，但测试脚本假定 Rust 固定流程必有岗位绑定，配置项目时缺键退出。按 SDK 默认空绑定修正用例，再次生成一次性签名包。第二轮 `trial-large-web.log`、`large-08t68juw/evidence.json` 完整通过。

独立试装将末格错误定位到工作表 1 的 E1802。在另一个全新 Host 安装同一归档，按包默认配置建项目，经过实际 iframe 提交 46,085 和 41,134 字节的两份输入，启动一次并下载 50,987 字节成品。核对 9,006 个非空单元格，逐行复算通过。成品实体只内联 1,909 字节并标注 `partial`，核对依据包括原输入摘要、冻结的规范与流程、执行、输出实体、材料及下载凭证。项目内联预算为 16 KiB。本项只在新安装的生成包运行，未模拟正在交接的两个团队同时停止。

## 定向复现

使用已安装依赖的开发环境、可用的本机 Docker、Playwright Chromium 和固定依赖 Python 环境。从仓库根目录执行，按所需场景选择单项。脚本自行创建隔离项目和一次性凭证。

```sh
cargo build --locked -p devdesk-host
out="$PWD/target/domain-onboarding/upgrade-live"
(cd web && node_modules/.bin/vite build --config vite.core.config.ts --outDir "$out/web")
host=target/debug/devdesk-host
.venv/bin/python -B tests/entrypoints/report_template_upgrade.py --host "$host" --web "$out/web"
.venv/bin/python -B tests/entrypoints/report_trial.py --host "$host" --large-web "$out/web"
.venv/bin/python -B tests/entrypoints/report_trial.py --host "$host" --discrepancies
.venv/bin/python -B tests/entrypoints/report_materials.py Reports.test_reject_wrong_date_hidden_untrusted_formula_units_and_key
cargo test --locked -p devdesk-host independent_audit_has_complete_and_unique_responses
.venv/bin/python -B plugins/domain-onboarding/build.py "$out/audit-intake.zip"
.venv/bin/python -B tests/entrypoints/domain_onboarding.py --host "$host" --archive "$out/audit-intake.zip"
.venv/bin/python -B tests/entrypoints/release_smoke.py --host "$host" --web "$out/web" --withdraw
.venv/bin/python -B tests/entrypoints/onboarding_web.py --host "$host" --web "$out/web" --withdraw
.venv/bin/python -B tests/entrypoints/onboarding_web.py --host "$host" --web "$out/web" --interrupt
.venv/bin/python -B tests/entrypoints/release_smoke.py --host "$host" --web "$out/web" --holdout mismatch
.venv/bin/python -B tests/entrypoints/release_smoke.py --host "$host" --web "$out/web" --holdout opt_in
.venv/bin/python -B tests/entrypoints/upgrade_smoke.py --host "$host" --web "$out/web"
.venv/bin/python -B tests/entrypoints/upgrade_smoke.py --host "$host" --web "$out/web" --drift
.venv/bin/python -B tests/entrypoints/upgrade_smoke.py --host "$host" --web "$out/web" --permission-probe
.venv/bin/python -B tests/entrypoints/report_samples.py Samples.test_holdout_comparison Samples.test_independent_errors
node --test tests/entrypoints/report_sdk.mjs
cargo test --locked -p devdesk-adapters --lib release_gate_drains_admitted_work_and_survives_reopen
cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration manager_chat_
```

## 未覆盖

- A14–A16、A19–A24 仅有上述分项证据。实际施工企业材料、复杂模板、业务账号隔离、正式签署人、生产权限、外部收发和生产上线均未在这里测试。
- 尚未逐个注入依赖安装、激活、创建、采用和回退中断，亦未覆盖所有签署撤回、替包、并发迁移、跨 Host、目标项目回报丢失及暂停两个团队后独立运行的组合。
- 修订链路只测到新 H1 待签，缺陷链路只测到草稿。需要另验实际修复、重新审批、投产。方法反馈正向会发起原分析师普通讨论，后续改进仍须引用有效岗位经验、独立评价并按项目策略采用。本轮没有为此调用付费模型或代签。
- 独立需求分析、真实研发委托、岗位 RSI、持续负载和完整旅程见[实施记录](EXECUTION.md)及[正式验收定义](ACCEPTANCE.md)。本记录中的 Worker 结果不计入真实 Agent 完成数。
