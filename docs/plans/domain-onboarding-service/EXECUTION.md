# 领域服务嵌套调用与外部接入实施记录

[计划](PLAN.md) · [本轮放行条件](ACCEPTANCE.md) · [实际协议](../../design/reference/domain-service-api.md)

2026-12-16。改造前基线为 DevDesk `98f48e2b`，独立日报仓库 `e9c713b9`。保留原 `intake`、`sdk.domain-package.v1` 和旧项目已保存的流程选择。新服务单独授权，客户业务和研发项目分开。实施期只做编译、构建和单项检查。统一验收使用临时数据集、合成业务及受控工程仓库，不代表真实客户签署。

## 本轮放行判断

**2026-12-16 10:24（新加坡时间）暂停，未放行。** 已停止隔离 Host 和模拟站，保留原请求。先审查[两包流程改进计划](../onboarding-engineering-workflow/PLAN.md)。主链须在同一网站请求下形成原研发委托、实际合入、试装与三次签署、首单及交接。独立技术样例不能替代这些证据。下表按已核实的断言记录，跨多个环节的验收项拆开列出。

| 结果 | 已核实范围 |
|---|---|
| 通过 | R、G 的中立服务注册、嵌套、进度、提问、授权及取消恢复。A1、A2 的网站补件、多轮试验、反例、口径修订和独立技术复验。A3 的未授权不发单、网站直调拒绝、重新授权及唯一正式委托、Feature 和实际 Task。C 的调研和规划取消。D 的原工作台与日报回归。受管发布、无界面服务及恢复单独通过 |
| 通过 | O 的服务身份、文件、项目绑定和决定检查及用量去重。E 的项目经验、个人提案、独立评价、未批准不采用和改进入口分流检查。组织物理隔离、全局经验复用和计费不在此次通过范围 |
| 失败 | A2d、A3 首次签署后的正式派单失败。旧接入包放行了无法委托的设计，原签署已撤回。原根重签和重新委托成功，期间有操作员介入。E2 的真实方法候选均未取得独立通过结论，无正式采用 |
| 有人工干预 | A4a 第二版委托经同一网站两次补问和答复，均回到原步骤。时区未自动代答，首问夹带内部评审编号。A4b 首次委托因写锁冲突被错误取消。第二版及修复版完成合入、受管构建、原票签收和工程审计。A5 首轮 H2 新增反例失败，原审批稿有内部信息，已退回。同根修复后通过 9 项受管试装，独立复验另加 3 例。新 H2、H3 审批稿已去除内部意见。原 H2、H3 于首次试点回退后撤回 |
| 受阻 | A6 在同一进程激活试点，非试点身份目录为空。A7 首单计划未核验动态文件，Host 拒绝交接并按策略回退。取件校验已改，重开试装被停用项目检查拦截，尚未复验通过。C 的真实受托 Task 停止与合入后的取消待核 |
| 未执行 | 首次交接之后的同包增设、B 的同业务修改与再次热加载、B 的经验采用与后继反馈。独立发布演练另列 |

## 改动与核查入口

| 范围 | 代码或实证入口 |
|---|---|
| 受理、授权、路由 | [目录](../../../crates/host/src/services/registry.rs)、[子请求](../../../crates/host/src/services/calls.rs)、[交互](../../../crates/host/src/services/routing.rs)、[委托](../../../crates/host/src/services/offers.rs)、[通用样例](../../../tests/entrypoints/service_composition.py) |
| 经验与用量 | [原工作流计量与参与者投影](../../../crates/host/src/services/accounting.rs)、[授权边界](../../design/organization-boundaries.md) |
| 接入 | [接入契约](../../../plugins/domain-onboarding/service-contract.mjs)、[接入状态机](../../../plugins/domain-onboarding/service-worker.mjs)、[源流程签署](../../../crates/host/src/services/workflow/gates.rs)、[外部网站](../../../tests/entrypoints/service_lifecycle.py) |
| 研发 | [软件开发包](../../../plugins/software-development/domain.json)、[受托工作](../../../crates/host/src/domains/delegation/service.rs)、[真实研发驱动](../../../tests/live/domain_onboarding/joint_service.py) |
| SDK、试装与上线 | [生成器](../../../sdk/domain/lib/service-model.mjs)、[隔离试装](../../../sdk/domain/lib/materials/service_trial.py)、[试点开放](../../../crates/host/src/services/release.rs)、[升级检查](../../../tests/entrypoints/domain_service_release.py) |

## 证据边界

组织授权对服务请求、文件、绑定与决定生效。单个数据集仍共享服务账本。未实现独立企业存储、跨机部署、自动结算和财务包。保留个人经验目录和原项目的改进策略，建议来源、实际生成候选、独立评价、正式采用和后继使用需分别核对。

## 统一验收记录

本地证据根目录为 `target/domain-onboarding/service-round-20261216`。日志、截图、原始审批稿、运行库、凭据和归档不放入 Git。下表的测试以本轮实际执行到的断言为准。不同隔离项目的成功回执不能拼为同一个请求的接入证明。所有网站账号均是模拟身份。

| 验收项 | 实测结果 | 证据及边界 |
|---|---|---|
| R、G 调用与恢复 | 中立清单项目从 `6f213bb0-08fb-4b2c-92ef-153166156af7` 发起三条调用，B 和 C 各有一张工作流委托票。D 无工作流，先交付行数 2。主管有据答“件”，另一个问题上送网站答“箱”。重启后原请求继续，子事件连续，文件摘要一致 | `composition/composition.json`、`G.log`。独立的 `delegation.log` 验证原委托接单后重启。环、预算与期限还见 [Host 单测](../../../crates/host/src/services/composition_tests.rs) |
| G 授权、修订和取消 | 网站不能穿透子请求或读内部文件。并发提问、原审稿转交、撤权、重发、只采纳替代修订通过。静默请求不能自行升权。部分撤回保留兄弟分支，根撤销收拢整棵子树 | `decisions/nested_approval.json`，根 `47ca8a2d-917d-496a-b651-9a26353763d0`。`composition/cancellation.json`、`sign.log`、`stream.log`。64 路并发事件流、超额拒绝、撤权断流及最后事件编号续接通过 |
| D 两端及历史入口 | 软件开发、领域接入两个旧受理入口从网站进入原工作流并取消。原工作台及自然语言 Feature、分支和待接单委托等 6 项浏览器用例通过。中立服务原签署和收件确认通过 | `intake.log`、`work.log`、`receipt.log`、`oldweb.log`、`pw.log`。这些回归不证明新增研发服务已完成真实交付 |
| D 日报 | 外部站直接交付 `8960488d-aa18-45d4-979c-42e1561aa5ca`，退回重审及重启 `5d4949f8-d40e-4b8a-b514-0976b09d707c`。处理、复核、审批、签后取消，两端接续、同日冲突、17 页恢复和 140 条事件回放通过 | `delivery-fix.log`、`handoff-fix.log`、`races.log`，24 张合成图片。初次网站列表读取签署者已屏蔽的输入失败，修正可选字段读取后复验。未将 OCR 准确率作为门槛 |
| A5 至 A7、B、C、D 的独立发布检查 | 三个修订共 12 份试装回执，正例、留验、预期失败和回归各 3。无 UI 服务的三次签署、试点、取回、再发现、开放与受控回退通过。6 个故障点验证原发布记录恢复 | `managed/summary.json` 和 `managed/README.md`。技术夹具使用已装配的包，不能证明接入主管派单、真实工程合入或业务签署 |
| O1 至 O3 | 同名用户、来源、服务和键分属不同组织时，外部请求、材料、交互和取消分别核权。服务账本仍保有请求正文与处置记录，原始材料及会话属所在项目，试装及发布按现有项目和包管理 | 参见 [组织边界](../../design/organization-boundaries.md)。共享项目、备份、日志、运行时目录和同包全局切换未验证为跨企业安全域。真实客户应使用独立受管环境 |
| O4、O5 | 建议按原交互及人员留摘要，真实参与者和用量取自原工作流，独立改进使用单独环境。固定用量 100 + 40 + 10，重放仍为 150，追加 6 后为 156，缺价与缺测分别计数 | [用量归集测试](../../../crates/host/src/services/accounting.rs)。费用承担方未指定，不能当账单。组织间经验正式授权流转、财务包与分布式部署均留在后续范围 |

另见[研发与改进实证操作](ENGINEERING.md)和[受管发布复现步骤](RELEASE.md)。

### 实际运行的变更与失败现场

1. 原接入包 `90732302` 的 Pi 主管可正常规划。要求工具禁网的分析师无法由当前 Pi 满足预检。保留该权限约束，受限岗位调整为 DSH，其余兼容岗位继续 Pi，均优先使用 GLM 5.3 Flash。第一轮 `service-live-20261216` 留档。
2. `service-live-2026121601` 的根 `d7806ea6-5e8c-4762-87fc-edb425cf54b1` 已发出技术探索。混合两种解释的原型失败，随后单方案错误地进入比选，导致根失败。补齐接入包参数预检、技术问题回送和分轮约束。
3. `service-live-2026121602` 的根 `80e1e37f-2b16-4330-984a-eaaa507f4acd` 因模型输出封套错误触发原工作流恢复。此前外部请求先于主管恢复终止。修订后由原主管管理重试，持续无进展转为明确的负责人核对提示，保留原根和取消入口。上述失败的根均不用于宣称接续成功。
4. 同一项目中披露客户归属后，原业务发布键仍可能跨组织争用。修复为带组织的独立发布序列，原无组织历史保持兼容。`org/organization-revisions.json` 实测同一日报日的甲、乙、甲为 `[1,1,2]`。`cas-next.log` 复查同组织同日冲突，`direct-next.log` 复查无界面试点。
5. `cancelG-next.log` 有一次静默模式拒绝转交后超过 90 秒仍处于取消中。隔离复验 `recovery-g` 在同样的时限内确认原票、下级和父级依次停止，且受理取消后杀停 Host，重启仍有唯一取消终态。另以 `--silent` 连做 4 次，均未放宽期限，`silent/silent-{0..3}.json` 均通过。首次超时未重现，不能排除负载影响。示例处理器查询停止进度时改为间隔等待，避免空转。
6. 在实测主管会话中发现同一游标重复等待。旧主管把 `pending_events` 理解成超时，在当前轮内读取事件历史。只有结束这一轮 Host 才会正式投递下一页。为此在[内核回执](../../../crates/core/src/workflow/controller/controller_calls.rs)和接入包新版作业指引中明确如何结束本轮。审批和事件确认权限保持原状。`waitfix-usage.log` 实测主管派发子项后收到下一轮事件。用量追溯另列缓存输入。
7. 最早的适配器测试命令遗漏 `test-fixtures`，导致集成测试无法编译。已按所需特性重跑经验目录、导入、领域包和主管等待测试。最早的核心筛选式没有匹配模块，改为整个 core 库。首次组织验收中，Host、研发及其适配器共 364 通过、21 忽略（去掉启动子进程的重复输出）。core 库 88 通过、1 忽略，适配器领域包 33 通过、1 忽略，经验目录和导入 12 通过。依据为 `rust.log`、`core-after.log`、`experience-rc.log`。原有忽略用例未改成通过。

### 真实接入与试验口径

- 运行库位于 `target/domain-onboarding/` 下。`service-live-2026121603/lifecycle/A` 记录外站根 `5d7277e4-0944-4f20-bc4a-5849ba5b18f6` 和原流程 `7950f9b5-486f-7d79-f964-457a899dc5bb`。外站补充时区、去重与交付要求，附编号方法建议。同一问题实际完成三轮、12 项子调用。首轮证据不充分，第二轮数值算法得到 `7=5`，网站确认不可合并，文本修订的原型及独立复验均得到 `007=2`、`7=3`，失去原始编码时返回 `needs_input`。见 `technical-evidence.json`、`numeric-counterexample.json`、`text-revision.json`、`closed-interactions.json`。H1 前未生成正式委托。
- 该请求使用真实本机模型、隔离 Git 仓库和本地 PR 接口，未向 GitHub 发送代码。原包启动的请求不热换主管。首次访谈、设计封套错误由原主管恢复。模拟业务人员通过网站答复，另由隔离环境操作员用 `orchestration.input` 发送一次工具操作提示，`approval_context=[]`，`approval=null`，见 `internal-manager-reminder.json`。
- [独立用量核对](../../../tests/entrypoints/service_lifecycle_meter.py)通过可信本地会话按原工作流和项目重算总量，逐层核对 `direct` 与 `subtree`，不读取提示词。在 Host 停止前用 `--engineering-root` 指向原试验目录并传 `--case A` 或相应事项。`meter.json` 记录取样时刻与状态，不把在途读数视为最终结算。
- H1 第一版试点错误增加组织，独立复核和预期样例也不满足签署条件。模拟签署人从网站按摘要取件并退回。旧包只返工确认步骤，操作员用原理由通过原工作台退回设计并恢复自动暂停的主管。见 `internal-rework-*.json`、`internal-manager-resume-in-place.json` 和 `preflight-*.json`。修复后的声明从原决定的冻结输入解析生产者，核对原稿、签署人与答复摘要，独立审查失败只允许退回。`direct-dependency-rejections.json` 记录外站直调七项内部服务均被拒。
- C 首次隔离现场 `service-live-2026121699/lifecycle/C` 的原请求 `1459d757-1f2f-4c5b-ba04-9747ef0cd4e8` 在设计进行时从网站停止。一次格式提醒因原步骤已经不在可输入状态被拒。原工作流已取消，主管实际稍晚结束，已知用量由 4,064,117 增为 4,319,623。为此收紧停止判据，等待原主管及其活动轮次停下。仅在已取得停止证据后结束取消。
- 第二次 C 现场 `service-live-2026121698/lifecycle/C`。请求 `4b61ddd2-7e7d-48a9-acec-9f86b869ee27` 在真实访谈进行时从网站取消。原工作流 `993fabc7-3d63-b01c-ac44-9c6d839dcd93` 和各步骤取消，主管关闭。十秒前后已知用量均为 294,993，其中缓存输入 145,472。原主管仍在运行时取得的中间计量单列。见 `meter-active.json`、`cancel.png` 和 `stop-proof.json`。
- 第三次 C 现场 `service-live-2026121697/lifecycle/C`。请求 `da0f8de0-342a-4592-b17c-eba8ef6e9e8b` 在主管规划期间取消。工作流状态投影尚未生成，Host 多次返回 `read_projection_pending`。该版只能等规划结束再取消，主管最后关闭。修正后未生成状态投影和找不到工作流均回查原事项和预留根，匹配两者才允许调用现有的取消规划操作。`controller-reserved.log` 记录错误根被拒、原根取消和原命令重放。
- 实际复核使用 `python3 tests/entrypoints/service_lifecycle_meter.py --engineering-root "$root" --case C --assert-stopped`。该工具检查网站终态、真实主管、原工作流和用量。计数以模型已有记录为限，缺价、缺测保留。E2 的费用和组织归属独立，不能混入 A 的调用树。

### 嵌套取消中的故障定位

- `Gstop-recover.log` 和对应隔离现场复现了早期静默停止超时。下游收件处于 `starting`，已有目标事项，尚未写回工作流根。现在按原命令、原配置和启动摘要查提交日志。已启动则恢复原根并送达停止，无启动回执且两侧均无目标根才记未启动。按票互斥驱动，源端可在中断后从收件端补回证明。`cases-reserved.log` 四次静默模式均通过，`delegation-reserved.log` 通过原票重启检查。
- `Gres-reserved.log` 出现另一种取消超时。请求 `31bb352e-3700-4d62-9dcd-251142432ccc` 的孙级受托工作流 `b853af37-38d2-371d-1fb0-b897b9064dd8` 已收到停止。平台已保存读取材料的结果，但取消先改变原工作流版本，导致读取回执无法采纳。原始冲突在隔离现场 `g-reserved-target.sqlite3`。新增[并发回执测试](../../../crates/engineering-adapters/tests/configured_workflows.rs)，让项目服务在返回时触发取消，分开检查只读与可能写入的操作。仅对原执行、原摘要和不可变结果相符且没有计划写入的已完成只读操作丢弃结果。保留冲突证据，不补发调用、不签收输出。
- `proof-cancelread.log` 中六项原回执及并发回归全部通过。内核对照在同一取消时点分别执行材料读取和可能写入的渲染。前者保留唯一观察、无业务采纳并取消，后者仍要求核对。`gFinal-cancelread.log` 的隔离复验使用原时限，`proof-final/composition.json` 的根 `8242ae99-047b-4c9f-af9f-2e82b50a10ea` 完成。`proof-final/cancellation.json` 的根 `dc1f14b4-74df-4039-a4cd-eb5135cb4876` 取消，核对全部后代、迟到答复和唯一终态。`silent-final` 四次静默和 `gates-final/nested_approval.json` 的决定及修订复验均通过。
- 第四次 C 现场 `service-live-2026121696/lifecycle/C`。请求 `8fc86861-7726-4553-b871-0d7485b89035` 由网站在规划期取消，原预留根 `2bb5159a-9973-9be0-413a-b8d83672ec85` 仍处于未启动状态，主管已关闭，无工作流步骤、无受托票。`stop-proof.json` 记录 `planning_cancelled` 及十秒间隔的两次核对。该预留根没有已归集轮次，不能推断规划免费。四个 C 环境均已退出。

### 真实主链与修订包的差异

- A 使用启动时的 Host `7ab96670`、接入包 `7872003d` 和软件开发包 `96c75c4a`。两包原件在 `revised3/`，恢复必须使用原件。原包第二次设计的复核步骤先后遇到缺少诊断、JSON 封套不完整，主管在原根上重试。收到有效的 `needs_manager` 后，主管自行补充步骤输入。第二版 H1 已修正试点和首单，仍有独立复核未通过、审批稿与冻结草案不一致、输入样例误列为材料操作权限三个问题。网站按文件摘要 `a286e622` 正式退回。`signed-returns.json` 核对两次退回理由与原答复摘要。第二次返工也需操作员在原流程退回设计。未将内部处置计为无人干预的接续。
- 新版接入包明确业务缺口与技术错误的不同回应，限定轻量蓝图的分组，补充真实操作权限与样例的区分。独立复核发现缺项时走原工作流返工策略，有五次预算。仅允许回到原始生产者。原 H1、H2、H3 和研发授权仍通过原角色签署。`rework-regression.log` 为共享返工预算、回放与断点检查。`webP-policy.log`、`reducer-policy.log` 和 `onboard-policy.log` 为更新包后的受理、取消、状态转换及原流程回归。旧包的在途事项未换包。
- 本次复验所用 Host 可执行文件 SHA-256 前缀为 `898054c9`，Host 归档 `66efdcca`，Web `50d255fd`，SDK `e3c55054`，接入包 `a5bfac48`，研发包 `3bb7cfb6`，日报包 `607ee1fb`。完整摘要和六份校验结果见 `current-manifest.txt`。此前的 Host `1aedc259`（归档 `0796f708`）、接入包 `5d3c3e41`、研发包 `15c527de` 对应工程指引和核对中提示复验。`R-planning.log` 含原始签名及负例。`contractGate-planning.log` 41 通过、3 忽略。`finalTicket-planning.log` 的根 `2e3bd259-79bc-4f0f-ebef-e3f2faca31b6` 嵌套委托与重启恢复通过，`static-planning.log` 通过。此前的 Host `f244123d` 用于下列冻结检查。`hostGate-freeze.log` 33 通过、3 忽略。`siteFreeze-freeze.log` 的网站请求 `32867677-01c7-46d4-8efc-801408c3b06b` 受理后取消。`rFreeze-freeze.log` 中立直装样例复验 H1、H2、H3 及首单交接通过。`static-freeze.log` 与 `lintPy-freeze.log` 最终复检通过。`host-cancelread.log` 的服务测试 14 项通过。`static-cancelread.log` 含格式、Host Clippy、架构、Web 边界和文档检查。`style-final.log` 为工作区 Clippy、Rust 格式、Web 构建、类型和风格检查，`defaults-final.log` 与 `permissions-final.log` 为配置和权限检查。
- `03a84981` 在 `8165bd74` 后补充受托交付核对。采纳回执要匹配原调用修订、原票、主管回报和归档摘要。交接还要求安装摘要与实际签收版本一致、首单有回执摘要。`reducer-binding.log` 六个局部用例含补问转交、原授权作答、修复替代和拒绝旧交接。`webB-binding.log` 与 `onboard-binding.log` 核对该版受理和原工作流。

- 第三版设计通过独立审查的结构核对，尚有 M4 待问。模拟申请人通过网站明确非数值数量视为缺少有效数量，整批拒绝并定位错误行。一次缺少输出摘要的交付由原流程重试。签署稿中错用其他复核编号，第三次退回。第四份稿件已正确处理 M4，但两处改写冻结原文，又从网站退回。
- 第五份签署稿 `4030bcee` 的 16 项预检及独立审核均通过，8 个试装输入。网站 H1 确认号 `cc7e2075-2c13-3f91-8d70-76cadd73f671`。见 `preflight-3215f843-093d-a0ae-2695-4e393816cef9.json`、`h1-verified.json` 和 `h1-before-binding.json`。签署后原请求仍在运行，正式委托为零，随后才另配研发服务绑定。
- 核对中增加必填字段诊断，只列出契约缺项。新契约可向 H1 签署人展示复核项、主题和业务处置，隐藏内部依据，旧契约不改变稿件摘要。待签时预检冻结原文与真实签署共享校验，核对失败只允许退回。`hint-hint.log` 四项诊断检查通过，`hostGate-signed.log` 共 32 通过、3 忽略。见 `static-signed.log`、`onboard-projection.log`、`pageGate-signed.log` 和 `rgate-signed.log`。最后一项使用独立直接装配样例核对原三签和交接。

### 正式研发委托与撤签

- 运营方配置绑定后，获授权的模拟研发授权人按另一份审批稿 `1e461fdf` 确认。授权 `0a8ff60f-3b7a-48b4-a3ef-a7569a0881c8` 与原 H1 分开。原工程本地基线 `f605f4a7`。实施人员首次误把上游返工当作自身返工，提交直接装配路线，被主管退回。后续七次发单尝试均被拒，实际票数为零。见 `p3/H1-original-offer.json`。业务稿选择委托研发，但蓝图全部为 `workflow` 或 `na`，没有列明本次要开发的领域项。另有工具参数误用。不能靠手工填票绕开。
- 核对无票、无发布、无未决副作用后，由隔离项目操作员通过 `workflow.release.withdraw` 撤回原确认，保留撤签记录和独立授权历史。再走 `workflow.step.rework` 回到原设计。见 `internal-withdraw-h1.json` 和 `internal-after-withdraw.json`。只有新设计复核、新签署及对应授权均有效才能再次正式委托。
- 新版在独立复核、签署和实施间逐项检查冻结蓝图、契约、修订、变动、验收输入及实施路线。Host 在展示可签状态及最终签署前使用同一检查。扩展已有包时，只计本次实际增改范围的领域项。旧稿在新契约下被拒，见 `new-schema-check.json`。同时修正未启动的下游步骤错误继承上游返工上下文。`unstarted-rework.log` 两项真实工作流回归通过，含既有返工预算、断点及重放。`hostGate-route.log`、`wRoute-route.log`、`rRoute-route.log`、`reducer-route.log`、`onboard-route.log` 与 `static-route.log` 均通过。

### 重签和正式接单

第四轮设计明确了待开发项，9 个试装输入包含 M4。独立审查 `8a07c5ab-540a-553e-b5bc-60c5cd638cc7` 无缺项。原网站以审批稿 `98a5dafe` 重新通过 17 项预检后签署 H1，确认号 `38c8be74-3764-5527-dbbf-7ca1033db8dc`。随后的授权稿 `152a1aaa` 与原授权不同。新授权仅允许在受管环境中使用合成数据。授权前票数仍为零。见 `h1-reapproved-preflight.json`、`new-auth-preflight.json`、`h1-reauthorized.json`。

- 01:55 原接入工作流在 `implement` 发出第 1 版正式委托，服务为 `software-development.package-delivery`，原票 `bc888b34f3438758a38eb989dbae4a030e9c818ebe301bdf05d99b273fd9716d`。唯一子请求 `7c9eceaf-3efb-489b-b8f8-7072479e39dc`，唯一受托 Feature `ae043872-19e0-4331-b930-73edc82f08c1`，研发工作流 `237e22c9-cefd-01c6-eeda-915e17065b5d`。与新 H1 逐值核对契约及原基线，原件转交数为零。见 `p3/A-admission.json` 与 `lifecycle/A/first-real-delivery.json`。原接入请求仍为运行中。

### 研发工程计划和进度

受托 Feature 实际生成 20 步。PRD、需求评审、工作区、设计、设计评审及初版计划在原根执行。工程侧按模拟身份在隔离项目逐稿核对。网站单独观察到研发子项进度 2/20、6/20，工程审批留在研发项目。时区在 H1 中已有依据，未人为制造研发补问。见 `p3/A-progress.ndjson` 及 `offer-observation.ndjson`。

1. 初稿 `b119be63` 中的 `node --test tests/` 在隔离原基线和 Node v24.13.0 上实际退出 1。执行冻结的两份文件返回 0。评审没有拦住目录调用错误，工程审批人依据实测在原项目退回。见 `p3/A-plan-runtime-check.json`、`p3/A-plan-return.json`。
2. 第二稿 `771e5d7d` 修正命令，但第一项任务要运行下一项任务才会创建的文件。实际报文件缺失。原有回归覆盖仓库和清单，不能代替新增行为测试。工程审批人再次退回。见 `p3/A-plan2-scope-check.json`、`p3/A-plan2-missing-file.json`、`p3/A-plan2-return.json`。后续新单的工程指引补充按可独立验证的行为拆任务、核实命令和文件前置条件，不增加原有 4096 字符预算，也不替换在途委托。

3. 第三稿由同一研发主管重做，按 12 项公开验收条件规划单个可独立验证的任务。原计划通过独立复审及一次模拟工程批准。Task `fe866916-7f04-51a3-a1a3-06095f75df38`，子工作流 `0679f124-68c3-1877-8e1a-ce757e14b7a3`。见 `real-tasks.ndjson`。02:14 两项目原用量与服务树逐层核对，接入 101,216,983，研发 8,830,261，合计 110,047,244，含缓存输入 95,170,048。该读数是执行中快照，没有单价，不能换算费用。
4. 先冻结五份独立测试。在空白基线的测试候选 `9fa0bbb3` 上，14 项断言失败，第一项是未找到目标服务处理器。见 `p3/A-task-red-result.json`。这说明确实能检出服务缺失，尚不足以证明各条算法判据能独立检出错误。

5. 开发者首次交付错误地在输出中重复声明状态。Host 拒绝，网站显示等待研发恢复，随后主管在原任务自动恢复。`p3/A-task-implementation-rejected.json` 和 `offer-observation.ndjson` 记录拒绝、阻塞和恢复。第一次通过全部 14 项独立测试的候选是 `231283fd`。`p3/A-task-green-result.json` 仅证明测试通过。
6. 对同一提交使用冻结 SDK 检查，拒绝无效升级对象。清单 Schema 另发现版本、权限及交互模式不符，交付文件引用也需更正。由隔离操作员提交 SDK 实际拒绝依据，未代写实现，未批准合入。见 `p3/A-sdk-231283fd954253e7793d7ea072036c2d90f0e128.json` 与 `p3/A-sdk-review-request.json`。新试验仓库补充无领域代码的结构检查，旧库保持原基线。`seed-structure.log` 九项通过。
7. 评审指向不存在的证据路径被拒。原评审重试时工具暂停，产生结果未知。经原生停止回执核对，Host 判定 `agent_interrupted_retryable`，主管重试使原 Task 和父级自动恢复。见 `p3/A-review-reconciliation.json`。原票状态为运行、受托工作待核对时，旧软件开发包曾错误显示“研发执行中”。新版先看受托执行的核对与失败状态，保持原票、进度和等待，不把核对中报成已取消。

8. `sw-recoverystage.log` 含三项研发服务的状态往返和原受理入口，`work-recoverystage.log`、`static-recoverystage.log` 和 `R-recoverystage.log` 通过。该复验没有改变旧包的运行语义。
9. 第三次评审放行了 `231283fd`，本地 Task PR 1 的原始回归和合入回归均为 2/2。相同 SDK 拒绝合入候选 `65dc5e76`。见 `p3/A-task-regression-result.json`、`p3/A-task-merge_regression-result.json`。隔离工程驱动新增最终审批前的 SDK 检查，`frozen-sdk-candidate.log` 记录真实两个提交被拒、中立合规 Git 树通过及模式漂移拒绝。该项只保护本次工程验收，产品中的受管构建仍从实际合入提交出发。

10. 交付评审因主管暂停时机再次中断。Host 三次拒绝不符合条件的变更后主管暂停。核对操作及停止凭证、PR 未合入、原主线和 Feature 未变后，隔离项目模拟技术审批人正式发起 `workflow.execution.reconcile` 和 `workflow.step.rework`。从 implementation 返工，沿用原计划、原 Task、原 H1、原票及独立测试。见 `p3/A-delivery-review-inspect.json`、`p3/A-formal-rework.json` 与 `p3/A-after-rework-*.json`。这是人工处置，不能记为自动完成。
11. 第二轮真实开发者交付 `c1dc4f75a0a4bff3870d19c63ab74ce4cce7d464`。冻结 SDK 检查通过，输入、输出及模式与 H1 一致，返回真实文件编号。原独立测试 14/14，开发和回归 9/9，包括 SDK 声明及文件编号两项补测。见 `p3/A-sdk-c1dc4f75*.json`、`p3/A-task-green-6f903ec7-*.json`、`p3/official-tests-c1dc4f75*.json`。同一提交通过审批前的检查，尚需核对合入候选本身。

12. 第二稿的 Task 合入候选 `4dbb5611f48ba74e946b5e698caca8cbb000d798` 与源提交树一致。SDK、两份回归各 2/2 及交付复核均通过。02:52 Task 完成 15 步，原本地 PR 1 合入 Feature，见 `p3/A-task-merge.json`。Feature 的 implementation 已接收，尚未合入本地主线。接入与研发都仍只关联第一张委托。时区已有明确约定，原票没有发生研发补问，不计 A4a 通过。

### 原根因限额暂停与恢复

- 02:52 至 02:55 原主管及一次正式恢复后的主管均收到 GLM HTTP 429、代码 1308，明确为五小时额度用尽，服务商给出的重置时间是 2026-12-16 05:27:09（新加坡）。见 `p3/A-provider-recovery.json` 和 `p3/A-model-budget.json`，后者是脱敏摘要。没有再试模型或改在途岗位。两份执行都已释放写入权。未审批 Feature 合入、未生成受管包、未发布。
- 原接入执行停在 `verify_delivery` 前，研发主管第 4 代为 failed，受托根等待 `workspace_current`。较早网站快照中接入主管仍在运行，停机后只读复核确认接入主管第 3 代于 02:57:55 也收到 429/1308。`p3/A-stopped-audit.json` 保存两端最后回执，114 个执行均已释放写入权，没有活动轮次或未完成的服务操作。恢复时仍需对两个主管分别核对。原根、委托票和 Feature 仍为 running，票据到期为 2026-12-23 01:55:53（新加坡）。`lifecycle/A/paused-state.json` 和 `paused-site.png` 显示在途网站仍报研发执行中，没有待审批或结果。新版在原工作流保持运行、主管失败或待恢复时另报等待恢复，只投影状态，不传输供应商错误或凭据。
- `meter.json` 在 02:56 的读数为接入 102,856,382、研发 56,646,688，合计 159,503,070，含缓存输入 138,976,256。两方共 113 轮，其中 6 轮缺测，全部缺价。最后一次接入主管失败在该快照之后，故不能作为终局读数。该项只统计原 A 根及其后代，不含前序试验、C 和 E2。02:59 记录测试 Host 正常关闭，移除两份临时 GLM 绑定和 50 份会话副本，见 `revised3/host-v2.log`。原库、原件和回环 Git 保留。另见 `lifecycle/A/shutdown-proof.json`、`resume-identity.json`。恢复时勿答复 `p3/A-stale-decision.json` 中由已替换的旧定义产生的决定，勿重新受理或重做已完成的 Task。

- 05:27 按 [原环境恢复步骤](ENGINEERING.md#恢复已停机的隔离联调) 通过离线及在线检查。原两包、原 Host、SDK、工程提交和 H1 均一致。两种 Harness 重新配置隔离临时绑定。通过复核摘要恢复研发主管至第 5 代，保持原岗位与策略。真实 Pi 会话已收到 GLM 回复，原 Task 未重派。05:29 原 Feature 接续完成两项工作区检查，进入评审。见 `p3/recovered-online-preflight.log`、`p3/resume-engineering-0527.log`、`p3/A-progress.ndjson` 及 `revised3/resume-0527.log`。网站原申请仍可查，只有一笔正式受托请求。

- 05:34 研发主管在 Feature 最终审批处等待，验明写入权已释放后，接入主管从原 H1、原绑定和原工作流恢复至第 4 代。见 `p3/A-live-resume-check.log`、`p3/A-live-onboarding-restart.log` 和 `lifecycle/A/resumed-site.json`。原网站进度可接续，无额外外部签署。Feature PR 2 候选 `3f649adcc499d0e15f602ada24ca15566a0ccae6` 通过两份回归、独立 SDK 检查和产品验收，尚需核对应由原评审人实际读到的完整测试证据。

- 05:35 最终审批前逐段核对原评审岗位的读取凭据。Task 交付评审完整读取，Feature 产品验收缺少 Red 报告偏移 65,536 开始的最后 17,325 字节。05:36 正式拒绝旧审批，单独退回 `product_acceptance`，原 Task、发布提交与候选回归未失效。见 `p3/A-agent-fetch.json`、`p3/A-product-return.json` 和 `p3/A-product-rework.json`。

### 研发交付与接入签收的边界

- 05:40 再审 `4c26a676` 完整读到 Red 的 82,861 字节。核实两组各三份分段读取、SDK、两级回归以及四项风险处置，重新批准 `d02090e4`。保留 `p3/A-candidate-v2-round2.log`、`actual-advisory-reads.json` 与 `p3/A-pr2-risk-b4d3e9dc.json`。极端文本、数值精度及实际业务环境仍有适用限制。
- 05:41 本地 PR 2 合入隔离 main `3f649adcc499d0e15f602ada24ca15566a0ccae6`，首父为 `f605f4a7`。原票在 05:41:17 收到受管包 `6b1ac5aa292df45eb4fd3fcf15efd78903608573c2ce5bf78c4d7dadc3bbdcd1`，报告摘要 `5f99ffd9324cd7395c34b71f6f60679586465f1e6374b4b4bb9e73862d4b90f9`。`p3/A-partial` 留存 22 项独立复核材料，含四项实际签署和 14 项 Red、Green。工程审计已按 Feature 和执行编号核验签署归属，不能混用不同任务的签署。无 GitHub 发布。
- 05:42:15 旧 Host 在子请求第 900 步遭遇 SQLite 写锁，用一般存储错误处理并触发服务停止。委托从 reported 经 cancelling 到 cancelled，接入主管未签收、未采纳，试装及发布均为零。根请求仍在运行。见 `lifecycle/A/cancelled-delivery-failure.json`、`p6/prepatch-host.log`。原票不得恢复、重复提交或当作已验收基线。计量快照 `p6/initial-meter.json` 当时已知用量 163,121,323，含缓存输入 141,179,648，缺价。此为 A 及其子调用，未含其他试验。
- 旧版审计在递归分页时持有写锁。新版 `service.trace` 在 WAL 读快照上读取调用关系，SQLite BUSY 和 LOCKED 进入可重试分支。使用两个独立连接检查并发写、快照一致性、锁冲突保留原票和恢复。`contractGate-trace.log` 43 通过、3 忽略，另见 `R-trace.log`、`traceG-trace.log`、`traceAu-trace.log`、`finalTicket-trace.log`、`traceSite-trace.log`、`static-trace.log` 和 `lintPy-trace.log`。旧 Host `3aac857a`（归档 `998254d4`）用于此前的公开拒绝原因检查，A 最初运行的 Host 为 `7ab96670`。
- 05:50 隔离 Host 正常停机，移除两份模型绑定和一份会话副本。以修复后的 Host 恢复原数据集，保留原两包、SDK、Web 和签名身份。升级前后 `p6/check-before.log` 与 `p6/check-after.log` 相同。此次停机计入故障恢复。原 H1 已通过 `workflow.release.withdraw` 撤回，原稿的异常规则须独立重审。原合入只证明真实源码位置。网站预检要求原工程的实际 main，对已合入但被取消的交付还核对本根、原基线、目标、签名、回执和新稿身份。另须新 H1 和单独授权。
- 05:51 操作员通过 `workflow.step.rework` 将同一根退回设计。原主管第 4 代有一轮待核对，查询两个执行均已释放写权。只停止该轮，核实 cancelled、无活动轮次后恢复原主管至第 6 代。见 `p6/recovery-*-receipt.json`、`p6/original-turn-stop.json` 和 `p6/manager-resumed.json`。

### 同一根重新确认与授权

- 05:54 在真实长流程上再次读取含 13 个子请求的调用树，3.83 秒内根的事件序号由 7882 增至 7886，状态始终为 running，见 `p6/read-lock-overlap.json`。这是旧现场上新读路径的并发验证。
- 05:55 设计岗位 JSON 结构无效。直接补输入被拒，确认无交付且写权释放后按原执行技术重试。新设计恢复了实际合入基线，但额外引入成功结果字段，且在错误码之后附上了具体样例和核验说明。操作员通过 `orchestration.input` 提交两项技术差异，没有代签。原主管退回时发现下游仍在复核，内核拒绝覆盖。主管停止下游后重新返工，第二份设计 `0c135460` 与原签署稿逐项对照，只变动基线、公开异常约定及 5 条负例的 reason。9 组案例、首单和试点范围均保留，见 `p6/delta-0c135460-c2fd-60ae-80d4-d40313eab4e9.json`。06:06 独立复核 `c5ec7cda` 无缺项。
- 06:07 网站实际收到的确认稿 `0f49bbe2` 又带回旧基线，改写变更说明，增加了未被提出的处置。三个检查拒绝，原网站退回。两轮确认稿缺少业务摘要，未生成有效交付。核对原轮次、释放状态及错误后，操作员正式重试，保留拒绝和重试回执。纯文本任务没有可继续的工作区时，可用 `--action repair-format --retry-turn` 加上核对过的失败轮次显式提交 `workflow.step.retry`。已接纳、无写权释放记录或轮次不符时不得重试。
- 06:13 新稿 `52b0101c` 与复核稿一致，18 项预检通过。原网站重新签署 H1 `aefb10d6-3e7e-3fdf-3c60-a20022e0cfd3`，此时仍只有原取消票。06:14 研发授权人按另一份稿件 `7a5efbc0` 独立授权，Host 复查目的项目、`managed`、`synthetic_only` 和新 H1 对应。见 `p6/h1-check-b.log` 和 `p6/recovery-{sign,authorize}-site.json`。期间有操作员介入，不能据此判为无人值守通过。

### 第二版研发委托

- 第一次实施输出引用上次已取消的委托。岗位说明曾被主管接纳，实际 `workflow.delegation.adopt` 因原票无效被拒。接入主管核对后将其退回，随后发单时缺少 `materials`、验收条件类型错误。实际工具参数和岗位总结不一致。隔离操作员仅向 `needs_manager` 的实施执行补充协议诊断，使用同一命令恢复短事务冲突，未直接创建委托。详见 `p6/impl-technical.json` 和 `p6/correct-offer.json`。
- 06:21 原接入根下第二版正式发单。与前票同键 `work-area-summary`、同入口 `sdk.domain-package.v2`、同项目，绑定新 H1，服务 `software-development.package-delivery`。票 `fd646d648ffd8ba23e92e27279dd3ba9972e44e187f2f1fa08b22ce3c10c8c4d`，子请求前缀 `b482d22c`，受托根 `de594586-ac1d-d112-9ce9-ca3de22edd3e`。这是取消后的重新委托，不是 H2 受控缺陷修复。
- 研发规划连续三次校验失败，执行释放，操作员核对原预留编号和未完成目标，恢复原主管并补充规划格式说明。见 `p6/plan2-resume.json`、`p6/plan2-feedback.json`。委托在规划期的停顿原先仍显示执行中。新版本按所有者和预留编号共同查规划主管，不返回原始诊断。修正研发包等待提示并区分请求键、空材料列表、验收文本字段错误。`contractGate-planning2.log` 43 通过、3 忽略，`planner-planning2.log` 15 通过，`driverRecovery-planning2.log`、`sw-recovery2.log`、`R-recovery2.log` 通过。原现场继续运行 `40f4708c`（归档 `7e4c2d56`）与最初冻结的两包。
- 需求岗原输出不是合法 JSON。确认无交付、原执行写权已释放后技术重试。第二份 PRD 认为单文件唯一性已足以确定 id 的含义，没有在原票补问。06:31 按实际需求稿和评审快照 `c6a67264` 正式退回。见 `p6/requirements-retry.json`、`p6/prd-review2.log` 及 `p6/prd-return2.log`。

- 06:33 至 06:35 第二版研发在同一次返工中先后发起两轮补问。原网站待办 `a9726d32` 和 `e3fd2a7a` 分别由模拟申请人确认新加坡自然日与 id 文本流水标识。第二问的答复同原票 `last_answer` 一致，PRD `92f5bb26` 采纳了两项业务事实。原始消息见 `p6/q{1,2}-{status,reply}.log` 与原站点 `responses.ndjson`。第一问包含其他事项及内部评审编号前缀。未按 H1 自动代答，评审摘要外泄给合成业务网站，A4a 不通过。新版仅允许显式公开的单问或精准命中的已签事实。结构、歧义、已知标识、路径及原签署依据检查见 `contractGate-publicq2.log`，44 通过、3 忽略。服务投影、父级处理、注册、通用嵌套、授权与网站回归见 `{sw,reducer,R,publicG,publicAu,publicSite}-publicq2.log`。这些技术检查未重跑原模型场景。
- 研发项目的两段调度授权 `89feec20`、`9ede42b7` 都在第一次等待事实时停止。操作员提示后，研发主管接纳返工、派发独立复审，并再次委托准备人工确认。06:44 模拟审批人核对五项复审、PRD、原 H1、两次原始答复与权限边界，签署新快照 `1683d148`。仅同意进入设计。见 `p6/sw-prd-segment.json`、`p6/sw-regrant.json`、`p6/prd-review4.log`、`p6/prd-approve2.log`。新版内核保留普通补问期间原授权，按原步骤核收答复。初版回归夹具未驱动 Agent 投递，改用完整命令驱动后 `fact-manager.log` 通过。
- 06:45 设计稿在 JSON 封套后带多余内容，未形成有效交付。核对原会话写权释放后，操作员通过原执行发起技术重试，见 `p6/design-retry.json`。主管稍后针对旧执行发起的重复重试被拒，未创建第二个后继。

- 接单重放于 `finalTicket-publicq2.log` 失败。重启时目标工作已推进，旧实现返回了当前状态。接单提交现在原子保留首次决定的回执，重发同一命令按操作者和原命令摘要核对。`finalTicket-receipt.log` 的新根 `81034feb-f89b-b40e-b681-039c0ae88249` 通过嵌套、各阶段重启及研发回报后重放。`waitingSegment-receipt.log` 9 项通过，`contractGate-receipt.log` 44 项通过、3 忽略。`engunit-receipt.log` 两组各 9 项通过。`factSite-receipt.log` 网站回归通过。六件制品校验均通过。
- 06:48 对旧隔离 Host 原请求并发取证。`service.trace` 返回 14 个直接子请求，已知 Token 192,760,353，含复用上下文，不能折算成费用。查询期间根序号从 10330 增至 10345。耗时 17.1 秒，仅用于操作员诊断，不能代替业务事件流。详见 `p6/after-prd-trace.json`。

- 第二至四份设计输出因尾随文本和括号不配对失败。操作员向研发主管提供故障位置。一次建议误将解析器容错当作输出规范，随即更正为遵循冻结的裸 JSON 指令。见 `p6/sw-design-{diagnosis,fence,contract}.json`。主管在原额度内重试，第五份有效设计 `f03ef365` 由 `41758a0c` 独立复审。06:54 模拟审批人比对 `3f649adc` 已有文件、实际协议与原 PRD，批准新快照 `59145824` 进入计划。要求保留可下载回执、整批拒绝、文本键和五种错误码。
- 06:57 计划 `5e7d2abc` 经独立评审 `4cbe5f85` 通过，但在原合入基线实际执行 `node --test tests/` 退出 1。逐文件运行两份冻结回归通过 2 项，加上正式业务测试通过 9 项。计划把已存在的实现列为新增，另列候选构建任务。按真实技术审批退回快照 `08e6891b`，要求围绕本次增量建立独立失败证据、保留工作区已有业务并由受管构建处理合入结果。见 `p6/plan-baseline-check.json`、`plan-review.log` 和 `plan-return.log`。

- 07:04 返工计划 `477dd19e` 已纠正测试命令和依赖，却要求将内部实现说明放进业务调用的 `complete.files`。审阅真实快照 `d8682e68` 和评审稿后正式退回，详见 `p6/plan-return2.log`。已收紧网站首单和公开业务下载检查，要求仅含本次明细的引用并逐行核对原值、键与摘要。用首票合入的 `3f649adc` 实际处理两份 CSV，在核对器里分别改动文件数、引用及结果字段，三种异常均被识别。见 `p6/verify-detail.log`。未借此代替 H3 后的实际首单。
- 07:12 在同一票和受托根内，计划 `7283ab6c` 经独立评审 `bf03fe6f` 核查，实际快照 `7209afe5` 获模拟审批，见 `p6/plan-{review3,approve3}.log`。保留拒绝、字段不合法、重试与返工历史。工程说明限仓库，新增独立验收和正式回归须检查成功及失败文件边界。系统登记 Task `caeb5db2-b7b9-556e-9c65-8dfcea6159e9` 和实际子流程 `5fe04676-00f6-d306-feb4-b88201d7fd9b`。

- 07:17 独立测试候选 `2edc6ada` 只增加独立测试，12 项中 7 通过、5 项按预期断言失败，逐项对应五个公开错误码。首次实现 `ff2d9f97` 对同一镜像、同一测试配方的 12 项全部通过。审阅时补充了一行同时缺工区、重复编号的样本。设计要求先拒绝工区缺失，实际报重复编号，且没有内部实现说明。操作员给出技术复现，未替代研发修改。见 `p6/combined-error-ff2d9f97.json`、`sw-gap-check.json`。独立评审第一次缺字段，主管技术重试后评审 `8da99505` 正式拒绝。
- 07:26 研发主管在原 Task 预演并发起最小返工，保留测试。新产物 `890cdb49` 生成后自动调度仍在等已经停止的旧委托。07:30 通过 `p6/sw-task-resume.json` 提醒主管检查恢复条件，主管核对并正式重授。07:31 候选 `f1feda97` 同一独立测试 12 项全部通过。与 Red 比只变动实现、正式回归和仓库内说明。新正式回归明确拒绝同时违规样例，原用例实测得到 `E_SOURCE_LOST` 和第 3 行，未交付结果和文件。见 `p6/combined-error-f1feda97.json`、`rev2-green-*.json`。

- 07:35 返工候选经评审 `b7e08db1` 放行。正式冻结回归 2 项通过。另在隔离副本中按三份实际文件复跑共 12 项通过（含原有 2 项），见 `p6/formal-f1feda97b.json`。隔离 Git Task 试合入 `7865d987` 通过 2 项冻结回归。
- 技术复验中的新 Host 已把无人接纳的产物纳入主管待办。原委托停止或没有活动授权时，主管如有权限且步骤已满足接纳条件，`pending_dispatch` 标出 `action=accept`。待接纳产物不自动通过。需签署、无接纳权限、已覆盖、撤权或停用时仍受原规则约束。见 `unowned-handoff.log`、`sched-scheduling.log`（11 项）、`controller-scheduling.log`（3 项）、`contractGate-scheduling.log`。真实模型仍用原 Host，以上调度改进未替代真实运行中的人工提示。

- Task 交付评审 `88efd83a` 核对原主线、独立测试和实际合入候选，隔离 PR 3 合入 `7865d987`。Feature 级评审首次缺少 summary，原主管技术重试后 `17f3cb1a` 通过。产品验收 `896c9806` 建议 ready。对本地 PR 4 试合入 `1e4805f3` 执行三份逐文件测试，共 12 项通过。`candidate-v2` 重新核对两级 Git 候选、工程回归、六组实际评审读取和 SDK，见 `p6/candidate2.log`。模拟工程审批人逐条核对三项风险，仅批准原审批稿 `094205d1` 的本地合入。见 `p6/merge-review2.log`、`ack-merge2.json`、`merge-approve2.log`。
- 07:48:19 受托 Feature 完成，原票第二版 `fd646d64` 回报受管包 `0ce0505c8445a4bb889e9ad1865072c47b59fe5452ba6f7324f9530fa79f574a`。提交 `1e4805f3c8582629cbca11e3ca5ccef0b0d03d4c`，本次报告摘要 `ceb1085a79edf602691ff6f00334f64b60dbe435d73981ac18677e1241309571`。主管此前等待时已登记委托，却因没有新的工作流事件未获调度。07:49:50 操作员经 `orchestration.input` 提醒检查新回报，未提交验收结论，见 `p6/sw-report-notice.json`。主管查阅并签收了原票。`audit-v2` 核对 13 个运行时绑定、两种 Harness、四次有效工程批准、真实读取、受信签名、回执及返回 ZIP 均通过，见 `p6/audit2.log`。网站原请求继续留在隔离试装与核验阶段，未因研发合入或签收而结束。

- 旧 Host 对没有伴随 `workflow.runtime` 事件的回报未及时唤醒。已查到当时主管状态 `waiting`，原观察值为 `in_flight`，真实委托已为 `reported`。手工通知触发的下一轮同时携带了正确的 `delegation_update`。修正 SQLite 调度准入，仅为登记的委托和发布等待补上状态核对入口，内核仍比较观察值，不因普通进度启动模型轮次。`ready-watch.log` 11 项、`watchOrch-watch.log` 13 项通过。签收前活跃的旧 Host 未替换。

- 07:59 已签收的工程候选通过独立复核。前几次因输出截断、没有拿到签收证据或缺少嵌套摘要失败，主管补入原票依据，操作员给过一次封套格式提示，见 `p6/verify-format-feedback.json`。未代填结论。新版接入包明确原委托证据的传递时机和两处摘要。`onpack-review.log`、`reducer-review.log`、`onboard-review.log`、`latestSite-review.log`、`R-review.log`、`static-review.log` 和 `lintPy-review.log` 均通过。
- 原请求完成受管候选 `ee046af9` 的隔离试装，归档摘要与委托一致。正例 3、留验 1、错误码 5 共 9 项通过。独立复核后网站取得 H2 稿 `8d457b1a`。在无网络的只读 Node 容器用受管归档原处理器补测末列为空、末列缺失和空引号。第二种未返回 H1 约定的 `E_MISSING_QUANTITY`。保留 `p6/challenge-0ce0505c84.json`，08:02 模拟业务方通过原网站正式退修，见 `p6/h2-return.log`。没有确认 H2 或开放服务。
- 旧 H2 的 `checks` 和 `summary` 含试装项目、内部执行引用与留验答案。旧 Host 在模拟网站签署人身份下能看到这些数据，均为合成样例。只读进度页没有展示审批文件。按信息边界判失败。新版通过结构化试装统计和影响范围生成 H2/H3 视图，原始依据只用于内部复核和校验。

### H2 退修与恢复

- 08:07 主管核实补测记录，原受管构建与退回前相同。通过正式预演和返工回到 `implement`。首次尝试 `48e28a3e` 的冻结指令只有修复服务名，未解释 `data.repair_of`。本轮四个工具请求均缺此字段，统一报错又包含授权不足。主管经操作员诊断后补充格式及原票信息，见 `p6/repair-protocol.json`。第二轮 `300f547f` 正式发出修复票 `8db434ca`，与原 H1、签收票 `fd646d64`、摘要 `ceb1085a` 及受托项目一致。
- 08:11 接入端已发单但结论漏了顶层摘要，Host 记录 `output_invalid`、`effect=applied`。旧 Host 将源端暂时失败误作停止，子请求 `aec7cb67` 进入失败，受托方规划停止，实证 `planning_cancelled`、`service_stop=true` 且无回报。修复改为暂缓并复核，撤权、撤销和过期仍拦截。修复票只能在确认中间修订未启动研发、已经停止且原授权和合入依据一致时沿用最近签收票。
- `repairTests-resume4.log` 中 Host 16 项和工程工作流 4 项通过，首次运行适配器测试遗漏 `--features test-fixtures`，未编译。纠正后 `resumption-resume4.log` 14 项通过。`retryLint-resume4.log`、`repeatSite-resume4.log` 通过。网站提交改变源码版本，`R-resume4.log` 因包来源旧而拒绝，重新打包后 `packBoth-postsite.log`、`manifest-postsite.log`、`R-postsite.log` 通过。审批投影与旧摘要一致性见 `hostGate-privacy-proof.log`、`static-privacy-proof.log`。
- 08:22 停止旧 Host，清理两份 GLM 绑定、20 份临时会话副本。使用 `898054c9` 和独立工作台构建恢复原数据，签署、原包和旧任务声明不变。见 `p6/resume4/upgrade-sha.txt`。当时工程岗显示第 5 轮，实际累计启动 9 次，含会话内重试。原会话不支持格式补交，保留 `recovery.json` 的拒绝记录。经本次验收授权，核清真实停止回执后使用 `workflow.step.retry` 补充证据，`technical-retry.json` 已登记，没有放宽任何全局额度。
- 08:24 新一轮主管读取已清理的旧凭据而进入待核清。该轮未被消费，仅有启动和状态记录，写者全已释放。通过 `orchestration.takeover` 和 `orchestration.resume` 恢复到同一个接入根，无工具请求重放。详见 `p6/resume4/manager-recovery.json`。
- 模拟外站和只读观察器已提交 `31fcbc9d`，可按[复验说明](../../../tests/fixtures/domain-services/site/README.md)重启。通用站独立环境记录 182 次交换，包含 12 对 RPC 和 165 条 SSE 事件。历史业务提交与答复按留存字段展示，未伪造早期信封。

- 08:27 原主管转入等待，按 `technical-retry.json` 的 `dispatch_required` 回执对指定执行 `a55f80fa` 发出派发。后续主管尝试派发时版本检查拒绝重复写入。`p6/resume4/observed-task.json` 记录真实轮次 `0cd29964` 读到 5 条之前的修复记录，新指令与这次人工反馈逐字相同，原故障含 `output_invalid`、`effect=applied` 和原轮编号。新版重试将当前失败与已落库的历史分开传递，并要求先核对已生效的外部操作。
- 08:28 修复票 `af0a6edf` 被受理，修订四仍绑定原 H1，指向已签收的第二票，修复基线 `1e4805f3`。子请求 `c440ff8a`，Feature `e6d5655d`，研发根 `559f30fe`，委托段 `f0ac57cf`。触发过一次人工恢复，不能据此声称自动重试已完成闭环。
- 后续候选对有权读取原根委托的 Agent 增加停止证明与修复来源编号、摘要，不转发委托正文或外部角色身份。`resumeProjection-projection4.log` 中 1 项根范围核对和 18 项 Host 测试通过，`static-projection4.log` 通过。当前运行的 Host `898054c9` 仍使用切换前的委托查询视图。

- 08:33 在 55637 切换 Web Core，保留在途项目的冻结领域包。`target/domain-onboarding/ui-pages-20261216/v4/` 中 `final.log` 6 项、`compatible.log` 9 项通过。真实 Host 验证 36 份附件、下载、空配置和显式选择服务配置，归档会话及补件回执使用模拟记录。工作流程、材料、执行记录、角色讨论可独立打开。模拟网站及日志查看器保留在主分支 `31fcbc9d`，见[复验说明](../../../tests/fixtures/domain-services/site/README.md)。
- 08:34 研发首稿 `7797612d` 的 AC-1 用了 H1 的 `3f649adc` 作为修复起点。原票已核实 `service_baseline=1e4805f3`，但 Feature 的冻结说明只投影了 H1。人工退回，实测 `69ad1351` 的 `retry_instruction.action` 与本轮返工原因相同，完整基线及复测要求在评估中，见 `p6/resume4/prd-feedback.json`。修订实现把签署基线和修复起点分列，发单前也按实际的完整说明做容量检查。已冻结的 Feature 继续使用原输入和退回反馈。

- 08:37 第二轮需求 `5ce7f07b` 已读回原稿及评审，修正了两版基线。08:39 独立评审轮 `2aabef8c` 的内部对象未闭合，Host 拒收 JSON。研发主管保留需求，自动针对原解析位置重试评审。`p6/resume4/review-feedback.json` 记有前轮编号、`output_invalid`、影响、恢复动作和历史。接入主管原指令把 `workflow.step.input` 写成通用补救方式，已与软件开发包统一按 `technical_recovery` 的实际 `operation`、`continue_operation` 和派发回执处理。
- `resumeProjection-current.log` 1+18、`retryCore-current.log` 4+1 通过。Host `1b0d994c`、Web `473251d4`、接入包 `7de3e1f8`、研发包 `3bb7cfb6` 的 `-latest` 组通过打包、来源与校验和、状态机、旧入口、网站及静态检查。接入主管指令修订后接入包 `73828231` 的 `-guide` 组复核通过。实际开发中的 `898054c9` 不替换原绑定。

- 08:45 重试轮 `9f186d2b` 已生成可解析的评审稿，独立评审复核五项均通过，原需求未重做。核查 `e4e86347` 的 AC-1、签署口径与修复提交后执行模拟技术审批，转入设计。新版对内部括号错误追加字符位置和闭合提示，不复制原文，也不猜测如何补齐业务值。`envelope-nested.log` 9 项通过。

- 08:48 已按 `9c6e4a5b` 核对工作区 `1e4805f3`、三列与四列处理和合入回归要求。08:51 计划 `f3760a42` 将纯回归与受管构建单列开发任务。实际 Task 需要可验证的产品改动，已通过审批入口退回。后续候选明确要求将任务边界和分工写入 PRD，独立验证、回归和受管构建沿用既有环节。
- 08:52 规划 `bee6b8de` 与主管均遇 `runtime_space_insufficient`，作用为 `not_applied`。可用空间低于 4 GiB。仅清理本地已闲置的 Rust 增量编译缓存，恢复约 11 GiB 可用空间。确认主管没有活动轮次、所有写者释放后，按原修订执行 `orchestration.resume`，见 `p6/resume4/runtime-space.json`。08:55 研发主管自行按原技术故障重试规划，`p6/resume4/plan-technical-recovery.json` 同时保留原退回评估与本轮磁盘缺额。08:56 恢复后的规划将同一缺陷归为一个开发任务，AC-1 至 AC-7 仍在。

- 08:58 独立评审 `9635e98d` 通过，操作员核实计划 `3e8ad5c4`，模拟受托技术审批后创建唯一 Task `1d4bf0b2` 和子工作流 `cb4eee5b`。计划基线、原补测、旧测试不可篡改和正式回归职责明确。

### 工作台分工复验

- 按软件开发包再次整理，取代前述 v4 的四页分工。接入页汇总请求和核心结论。执行与交付使用团队主管、工作流程、材料和执行记录。会话只使用左侧角色讨论。SDK 在已声明执行页的前提下传递首页可选办理组件。`managerSDK-v5.log` 的工作台权限及团队测试 10 项通过。
- 第一轮签署联验遇到旧样例缺少第二版事项读取声明、界面已隐藏但仍保留输入状态、旧项目没有服务处理器仍读请求、流程进度断言留在原位置。适配样例读取声明、检查可见性和从工作流程读取阶段进度，修复服务声明判断。`mgr-v5c.log` 通过合成双表三签、留验、试装下载、交接与更正、关联修订。`mgrW-v5c.log` 通过丢失启动响应后唯一执行、重新打开和撤回 H1。签署和取件走隔离 Host，三岗使用确定性样例，不能替代真实主链。

- v5 提取软件开发和接入共享的工作选择器、页签、材料和执行记录阅读组件。接入首页按请求编号合并历史事项和服务请求，保留核心结论，按状态区分办理和查看。使用新接入包的「团队主管」进行补充、签署、委托、验收及上线。`ui-pages-20261216/v5/` 的 `final-v5.log`、`frozen/run.log`、`current/run.log` 分别通过 11、3、4 条用例（有重叠）。原环境只切换了兼容的 Web Core，见 `p6/resume4/upgrade-web-v5.txt`，未强切在途领域包。`webI-current5.log` 追加中断下载恢复通过，`webW-current5.log` 核对丢失回执与撤签通过。
- 并行打开接入请求列表曾出现 `storage_busy`。`cold-red.log` 复现已有写者时列表尝试获取写锁，首次并行打开本身未稳定复现。列表、文件清单与授权检查改用同一 WAL 读取快照，仍由写事务处理首单读取回执。`listReads-snap.log` 6 项通过。另将新数据集服务账本的首次建表串行化。
- 09:07 原 Task 的独立测试在修复前 1 失败、6 通过，修复后 7 项通过。`p6/resume4/` 的 `red-a05955a6…`、`green-8d8231d8…` 和 `implementation_snapshot-5b27350b…` 可核对。实际变更含针对缺末列的校验分支和独立测试。尚须核对最终合入制品。

- 09:10 研发 Task 首轮评审 `dfe6631d` 交付值漏掉 `summary`。软件主管从原规范错误中取得必填字段及交付声明，技术重试 `379f620d` 交回 `e4ccfeae` 并通过，未重开开发。见 `p6/resume4/task-review-feedback.json`。原诊断共 1170 个字符，未超本例的截断限制。后续代码额外处理大型规范记录，优先指出交付值、缺失字段和失败的检查项，在原执行保留完整报告。
- 本地主分支提交 `d8347838`。`-main5` 的 SDK、Web、两包重新打包与校验通过。制品为 Host `b41a908e`、Web `2bb6bc68`、SDK `8f5bf696`、接入 `8082e125`、研发 `463360cd` 和日报 `607ee1fb`。R、接入与软件旧入口、网站、嵌套、独立试装及升级套件通过，见 `runs.log` 和 `current-manifest.txt`。本组不包含其后新增的大型规范诊断摘要。

- `diagnosticField-field.log` 24 项、`retryCore-field.log` 4+1 项、`static-field.log` 通过。长规范报告超过 2048 字符时保留交付字段错误和失败检查标识，不改写原执行证据。09:16 Task `1d4bf0b2` 的源版本 `42a8c7e7`、候选 `af3b9146` 分别通过两项正式回归。已核实实际目标基线 `1e4805f3`。

### 交付评审证据与重试

- 09:20 `reHost-field.log`、`packBoth-field.log`、`manifest-field.log`、`R-field.log` 通过。发行候选对应 `f03d1547`，在途验收环境保留原版本。
- 09:17、09:22 交付评审 `3e6fec29`、`86011f9e` 均在五个冻结来源以外引用两个独立红绿测试回执。可以用工具读取它们，也要在评审说明列出原编号，但不能作为 `locations` 里的冻结输入。原通用错误兼指摘要不符，主管首次按摘要不符重试，没有消除非法来源。09:22 操作员使用 `orchestration.input` 提供核查结果（`p6/resume4/operator-scope.json`），主管另行发起原交付评审重试。该动作保留在记录中，不能视为全自动纠错。
- 新版交付校验分别诊断未列入冻结输入和摘要不匹配，给出具体检查项和位置序号，隐藏未授权引用。工程 Task 与 Feature 明确区分文字证据、冻结定位。`specChecks-evidence.log` 7 项通过。

- 09:25 `b2685ecf` 已由主管接纳。核对三次交付中 `source_ref` 去重后依次为 6、7、5 项，未列入当轮冻结输入的为 2、2、0 项。最后一次在说明中仍保留两份独立测试回执。见 `p6/resume4/delivery-locations.json`。当时使用原 Host，修复动作由主管给出，不能据此宣称新版自动诊断已经在该轮使用。
- 09:26 本地模拟 PR #5 合入 `af3b9146`，相对 `1e4805f3` 仅增加 `runtime/worker.mjs` 五行和独立回归文件 `trailing-quantity.test.mjs`，原用例未删改，Feature 进入整体验收。`retryCore-evidence.log` 的主管恢复、自修复、子步骤保留原文件与重试动作等 4+1 项通过，`static-evidence.log` 通过。

- 09:30 Feature 评审 `f3c264cd` 因行号 `end` 重复出现在 `locator` 外部被拒。研发主管自动重试 `c939283d` 的 `repair_history`、原始错误、纠正动作均核实，明确行号只能写入 `locator`。09:34 同步骤通过，无人工提示。`p6/resume4/feature-review-feedback.json` 可查。`3ea5938d` 对应的 `static-loc`、`reHost-loc`、`packBoth-loc`、`manifest-loc`、`R-loc` 检查通过。
- 09:37 产品意见通过，`p6/resume4/candidate.log` 核对 Agent 六次证据读取、独立测试、回归、工程审批和待合入提交。受管投影移除 `tests/.devdesk` 验证文件，较 `1e4805f3` 仅改处理器五行。产品意见披露既有案例回执数量不足。操作员在断网只读容器内，对修复前后处理器各执行九次，用本地文件回执比对行明细、汇总、整批拒绝行为，另测三个缺末列样例。见 `p6/resume4/individual-cases/`，不代替实际 Host 试装。组合错误优先级未约定。09:39 按 `5aaa2348` 技术审批，本地模拟 PR #6 合入 `4e20732f`。
- 09:39 发现接入主管也因磁盘低于 4 GiB 暂停，无生效动作。核实原会话写者全已释放且可用约 11 GiB 后执行 `orchestration.resume`，原根从修订 283 恢复。见 `p6/resume4/source-runtime-space.json`。09:40 研发 Feature 完成并回报。初次审计读取时票仍为 `reported`，签收断言未通过。09:41 接入主管自行核实并签收 `5fa740ce` 后，`audit-accepted.log` 对照真实回执、签名、Git 与归档内容通过。新交付包 `50a87be33a1fa254189b02b8375029bb2177ed49a3cf3d9a5b935482f43929e1` 的处理器复核无末列、留空、引号空值三种写法，均拒绝整批、给出 `E_MISSING_QUANTITY` 和第 3 行，见 `p6/challenge-50a87be33a.json`。

### 原票签收和 H2 复验

- 09:42 `verify_delivery` 的 `a69b9093` 返回 `needs_manager`。实现岗保存的是发单时的 `offered` 快照。复核岗当时没有查询本根委托的权限，未见到稍后的签收。操作员提醒主管按原票核对（`frozen-offer-feedback.json`），主管复查真实状态后首次补交超长，随后缩短为 1831 字符，包含本次委托、签收回报、提交、受管归档和回归依据。原执行重新核验通过。见 `p6/resume4/verified-review-input.json`。没有新建修订或修改原始输出。
- 09:46 原根受管构建与签收包逐字节一致。新候选 `50a87be3` 单独通过全部九项隔离试装，验收执行 `0678539c` 保留 H2 的退回理由和第 3 行缺列复现要求。
- 后续候选给复核角色增加已有的当前根委托只读查询工具，默认角色用新修订，保留旧绑定。指引核实最新修订和签收依据，禁止按发单快照重新发单。没有新增发单、签收或访问受托方项目的权限。超长补证明确指出 2048 字符边界。`onpack-signed-review`、`onboard-signed-review`、`static-signed-review` 和 `retryCore-signed-review` 通过。检查覆盖候选工具清单、隔离安装与恢复行为，不能把原执行的主管补证记为新角色的独立工具调用。

- 09:53 首次 H2 岗位报告 `0678539c` 因 JSON 封套未闭合被拒。原始报告还指出九例未直接覆盖三列输入。09:54 操作员用同一 Host、SDK 与签名归档启动独立隔离试装，重放原九例并逐个提交三个反例，合计 12 项通过。无尾逗号请求 `46a418f7` 明确拒绝、无部分交付且包含正确的错误码和行号。见 `p6/resume4/host-challenge.json` 和 `probe-feedback.json`。主管在执行中补交被拒。自动重试 `2695e041` 通过，明确将九例与额外复现分开。由模拟业务验收人核对额外证据并在网站签署意见中说明。09:59 H2 `591115f6`，10:03 H3 `359fdacf`。两份网站审批稿分别为 `98a491c6` 和 `f45b4dce`，仅含结构化的试装计数、签署范围及版本，未再回传内部意见正文。

### 试点回退与文件核验

- 10:04 Host `91692` 进程不变，按试点授权激活 `50a87be3`。其他主体目录为空。首单 `a3a320f6` 实际生成汇总和明细。首单预期只列汇总，签署的输出契约还要求返回动态文件编号。旧试装没有取件和绑定该文件。Host 拒绝未核验的文件并自动回退，网站下载等待超时，10:05 已复核活动版本为空且原包没有开放。原发布 `8aaf8350` 记为 `rolled_back`，不算成功交接。见 `p6/resume4/{pre-hot,pilot-hot,pilot-other,rollback-hot}.json`、`p6/first-pilot.log`、`p6/file-recovery/original-pilot/`。
- 10:08 独立试装复测实际归档，以首单同输入的公开正例下载明细，获得摘要 `882448c0`。新实现要求动态文件在签署的输出契约中声明为必填，试装留存同摘要原件，H2 与 H3 明示待核对摘要，首单仍要求原试点身份实际读取并逐一下载。不能用留验、其他服务、其他输入或旧版本回执，也不能替换已有明确摘要。`firstFiles-trial-files.log` 六项、`reducer-rolled.log`、`static-trial-files.log` 通过。旧包回退后仍显示试装中的问题另在新包修正。10:11 工作台接管原主管，核实已无活动写者。

- 10:13 旧 Host 清理两份试验登录绑定和九份会话副本。恢复原数据集与冻结角色，使用 `f0c14285` Host 和包含试装取件修复的 SDK。操作员撤回旧 H3、H2，按原根正式 `workflow.step.rework` 仅重开 `build` 及后继。H1 `aefb10d6`、委托 `af0a6edf`、签收 `5fa740ce` 不变。10:14 恢复主管。见 `p6/file-recovery/`。`firstFiles-new-pilot.log` 的 7 项及 `static-new-pilot.log` 通过。

### 暂停现场

- 10:24 停机前只读核对网站根 `5d7277e4`、接入流程 `7950f9b5`。主管状态 `paused`，修订 340、代次 12，无活动轮次，写权均释放。`verify_delivery` 已完成。`build` 因“目标域已有停用项目，请先恢复原包并核对配置”失败，经核对为 `not_applied`。后续 `acceptance`、`release`、`publish`、`handover` 排队。原发布 `8aaf8350` 已回退，无活动版本。**暂停不等于业务取消或交接成功。**
- 先停止观察器，再正常关闭 `f0c14285` 隔离 Host，两个进程均正常退出。`p6/file-recovery/start.log` 记录清理 2 份试验模型绑定和 1 份会话副本。保留原数据、冻结包、回执和[模拟网站源码](../../../tests/fixtures/domain-services/site/README.md)。没有恢复主管、重发委托、重签 H2/H3 或再次发布。
- 暂停前工作区另有未提交的同源试点恢复草案，未装入上述 Host。已结束的 `pilotReuse-restore2.log` 为 8 通过、1 失败。`inactive_pilot_requires_drained_calls_and_no_prior_access` 返回 `invalid_params`。静态检查和编译通过不能证明恢复可用。后续处理见[复盘](../onboarding-engineering-workflow/FINDINGS.md)。原表中尚未执行或失败的项目保留原判断。

### 暂停后的局部排查

在原 Host 和模拟站保持关闭的情况下，查到停用试点测试中的请求缺少 `owner`。修正测试输入，补充原计划、签名和同一项目其他发布的核对，并按同一个账本快照检查存量访问。`pilot-fix-targeted.log` 记录当时 9 项 Host 定向测试通过，未实际重启试点。其后另有统一试装与首单文件核对的工作区草案，尚未验证。现停在[方案审查](../onboarding-engineering-workflow/PLAN.md)，不把上述局部检查计入 A7。

### 经验及递归改进

真实建议、方法、评价与反馈记录见 [E2 五次试验](ENGINEERING.md)。127 份真实测量中，两轮候选得分达到 15/15，独立评审仍拒绝。其余试验分别遇到协议错误、来源引用缺失和普通编号误报。没有把提议写入项目默认版本。`experience-rc.log` 和 `rust.log` 检查实例、历史修订和项目范围。`core-after.log` 与 `E3.log` 核对 Workflow 及平台入口各自要求的授权、来源和回执。`eDec-rsi.log` 14 项通过，包括十次反馈共用一份原请求、独立试验根、撤权、重启后评价保留和指定操作员授权。该检查不证明已产生真实生产工程变更。

### 试装判据的签署前复核

- 原 H1 的 3 个正例、1 个留验及首单的期望结果可以独立复算，但 5 个负例使用了完整核验说明作为错误消息匹配文本。其中涉及内部引用，均未出现在签署的公开异常约定。见 `lifecycle/A/a5-contract-audit.json`。这是静态对照，实际试装回执需要单列。禁止向研发端发送私有留验说明，原签署不能被事后改写。
- 新签委托研发的负例要求 `reason` 是公开契约 `exceptions` 内可直接匹配的错误码或短语。接入包、复核岗位、Host 及网站均作对应核对。旧稿复查只有新增项拒绝，见 `signed-recheck-3cff251c-9f1c-6803-44cb-98ac00ae0fa1.json`。`contractGate-reason.log` 42 项通过、3 项忽略。`R-reason-final.log`、`siteReason-reason-final.log`、`rReason-reason-final.log`、`reducer-reason-final.log`、`onboard-reason-final.log`、`lintPy-reason-final.log` 和 `static-reason-final.log` 通过。

### 主管失败与恢复提示复验

- 在冻结的旧包上留存 `lifecycle/A/needs-reconciliation-observed.json`、`paused-state.json` 和 `paused-site.png`。Host `f2f4d070`（归档 `77744cdc`）和接入包 `67002967` 按原根的驱动和主管状态判断是否需要恢复，不把凭据、失败原文或内部操作暴露给网站。此状态只控制进度显示，不得据此重启或作出任何批准。
- 新版本的 `driverRecovery-quota.log` 用原生执行器启动失败、主管恢复和原根状态验证该标志。`contractGate-quota.log` 41 项通过、3 项忽略，`reducer-quota.log` 6 项通过，`sw-quota.log` 的研发处理器 4 项及原受理通过。`siteQuota-quota.log` 网站请求 `77a4e20a-abdd-4942-9dc8-d633be1e54fb` 受理及取消。`finalTicket-quota.log` 的根 `2378d998-559e-c3d9-9f1f-1ae4cd95e502` 委托重启恢复通过。`work-quota.log`、`onboard-quota.log`、`R-quota.log`、`static-quota.log` 通过。实际额度不足未在新版本上再次制造。

## 从证据恢复与复验

下文是历史复现说明。当前暂停，不执行恢复或复验。尤其不要对原数据重新执行初始化或新建 A。恢复旧现场与使用新版本验证流程改进须分开记录。

复现时按 [工程环境](ENGINEERING.md) 启动隔离 Host。新目录在 `host-v2` 就绪后运行下列准备命令。保留的旧目录恢复时须用原 Host、原 Web、原 SDK 和该项目实际冻结的包，给 `host-v2` 加 `--resume`。恢复后从 `status` 开始，已有事项不能再次提交。重建新环境及产生新模型消耗须使用获准的隔离模型账号。

```sh
site=tests/entrypoints/service_lifecycle_live.py
python3 "$site" --engineering-root "$root" --action prepare --archive "$ONBOARDING"
python3 "$site" --engineering-root "$root" --action A
python3 "$site" --engineering-root "$root" --case A --action status
```

- 首次问答按实际待办传入 `--action respond --interaction "$current" --choice answer --note "$answer"`。补件用 `--file`，明确的方法建议用 `--suggestion`。`--action technical` 对已留存的多轮技术探测、反例和修订作核查。`--action replay` 检查旧交互不能再次使用。
- H1 出现时先 `--action draft` 取回审批稿，再 `--action preflight` 对照原需求、独立复核、源版本、锁定范围和样例。若不满足要求，按实际审批稿执行 `--action respond --interaction "$current" --choice return --sha256 "$reviewed" --note "$reason"`，复核原端回执。审批须由模拟签署人按当时的真实待办独立判断，不能定时自动确认。
- 原定义签署后先观察无正式授权时的状态。`--action authorize` 单独配置研发绑定。原业务决定与研发授权仍分别经网站办理。真实工程任务核查见[研发驱动](ENGINEERING.md)。后续 H2、H3 核验原决定文件。只有试点获批才能用 `--action pilot`，开放后以 `--action verify` 核对重新发现和交接。首次交接后才能发起 D 增设与 B 修改。研发补问中若改变已签需求，使用 `--intent change_requirements`，核对原票停止、新签署和下一修订。
- 单独的 C 环境在准备后使用 `--action C`。等待规划或访谈开始，核对 `--case C --action status`，随后 `--case C --action cancel`，再运行计量核对。实际调用均经浏览器中的模拟网站。原始审批和模型记录按试验目录隔离。
- G 复验命令为 `python3 tests/entrypoints/service_composition.py --host "$HOST" --out "$fresh"`。另两个独立空目录分别追加 `--silent`、`--decisions`。委托恢复用 `python3 tests/entrypoints/delegation_restart.py --host "$HOST" --sdk "$SDK" --nested`。读取与取消并发用 `cargo test --locked -p devdesk-engineering-adapters --test configured_workflows platform_receipt_`。
