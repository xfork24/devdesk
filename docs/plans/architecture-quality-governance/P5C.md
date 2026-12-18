# P5c DevDesk Manager 的平台改进

[原始验收方案与输入](acceptance/README.md)

DevDesk Manager 的第 2 版保留原 Role，通过新的 L0 Capability 声明 `platform` 改进对象。默认使用 Codex Harness 与 GPT‑6.2 Sol High。宿主从已提交的流程失败或 Agent 经验对话创建请求，保留具体来源，并用冻结的 Capability 执行提案。

项目操作员先指定诊断流程、允许登记的领域对象类型和正式交付流程。软件开发包验证诊断交付，使用普通的 `entities.create` 登记 Feature。完成登记后，Host 从实际活动领域读取已授权的工作流绑定，冻结确切包和 Feature 后启动正常的工程流程。独立评审、测试与人工确认继续使用原流程。交付完成后向原 DevDesk Manager 反馈确切交付回执。制品验证、部署版本和回退另以运行记录为据。

试点使用实际 Host 的认证 `/capabilities?detail=1` 响应复现缺口。已有 RPC 能力列表可发现改进 API，外部消费者还需要确切的改进对象目录，以区分 Workflow、Skill 和平台改进支持。独立验收比较详细 HTTP 和 CLI、旧格式客户端与轻量目录、延迟以及切回基线后的历史。

[能力定义](../../../kernel/core/capabilities/builtin-devdesk-capability-administrator-v2.json) · [验收入口](../../../tests/live/p5c_platform_improvement.py)

## 当前回执

DevDesk Manager 从实测失败生成了 L0 诊断，登记了 Feature，并启动 Software Development 的 Feature Development v17。实际会话冻结为 `builtin-devdesk-agent-administrator:2`、Codex Harness 与 GPT‑6.2 Sol High。需求的独立评审五项通过，按操作员对专用分支的委托核对两份原件后通过人工门禁。

首次设计派发报告源码导出超过 2,000 个文件。试点提交有 2,130 个常规 Git 文件，约 30.7 MiB，且两个已跟踪的大文件超过通用命令的 1 MiB 输出限制。恢复 Host 的导出使用独立文件数和总字节预算，沿用原 Feature 和需求确认，通过现有技术重试重新派发。

首轮设计独立评审发现，冻结 PRD 的逐值比较会把新 Host 正常生成的 `lifecycle.instance_id` 判为不兼容。核对旧进程原始响应、恢复 Host 的三次真实认证请求和生命周期源码后，通过工程流程记录了验收口径决定。各 Host 验证实例标识的有效性和进程内稳定性。HTTP 其余字段和 CLI 仍按原口径逐值比较。 [原始请求](acceptance/p5c/design-clarification-request.json) · [现场核对](acceptance/p5c/design-clarification-observed.json) · [决定回执](acceptance/p5c/design-clarification-decision.json)

独立设计复审和任务计划评审各通过五项检查。两次人工确认均绑定原产物。正式 Task 使用同一个冻结的 Node 回归入口。断网、只读的 Docker 预检在原提交上执行该入口，实际通过一项。候选制品另外执行原场景、独立保留用例、兼容性和性能验证。 [设计复审](acceptance/p5c/design-final-review.json) · [任务计划](acceptance/p5c/feature-task-plan.json) · [容器预检](acceptance/p5c/node-container-preflight.json)

独立测试工程师生成的测试在基线因描述符缺失触发业务断言，实测 1 项失败。同一源文件、摘要和配方在初版 Task 实现提交的隔离容器中实测 1 项通过。该提交构建的 Host 通过行为与性能预检。同时，独立文档检查发现新增 SPI 文件后清单过期。团队主管按正式变更流程增加生成清单的写入范围，保留原独立测试和基线回执。已封存上一版实现提交并恢复隔离 Task 的冻结起点，团队主管在新计划下实际重派。 [基线回执](acceptance/p5c/task-independent-red.json) · [初版实现回执](acceptance/p5c/task-independent-green.json) · [制品预检](acceptance/p5c/task-host-preflight-result.json) · [文档检查对照](acceptance/p5c/task-independent-docs-comparison.json) · [工作区恢复](acceptance/p5c/task-worktree-recovery.json)

重新封存的任务提交通过同一独立测试和仓库文档检查。独立复评核对了工程流程绑定的实际签署资料。Task 源提交和实际合并候选分别通过 2 项隔离回归。Task PR 合入此次授权的临时 Feature 分支，合并提交与候选回执的 SHA 一致。 [复审](acceptance/p5c/task-approved-review.json) · [合并候选回归](acceptance/p5c/task-approved-merge_regression.json) · [合入回执](acceptance/p5c/task-approved-merge.json) · [Task PR #2](https://github.com/xfork24/devdesk/pull/2)

Feature 的源提交和实际合并候选 `0023ad61b9f272d4887385c7f3ba708db9686e43` 各通过 2 项正式回归。候选 Host 从该提交构建，SPI 单元测试 7 项通过，架构和文档检查通过。独立验收覆盖原场景、认证与未认证保留用例、HTTP 与 CLI 一致性、旧领域包和改进 RPC。在每端点每制品 200 次的同机采样中，轻量接口 p95 从 1.95 ms 到 2.09 ms，详情接口从 2.02 ms 到 2.15 ms，均在已签署试点阈值内。轻量响应保持 10,732 字节，详情从 59,481 字节增至 59,564 字节。 [Feature PR #3](https://github.com/xfork24/devdesk/pull/3) · [制品验收摘要](acceptance/p5c/feature-independent-candidate-summary.json) · [原始采样](acceptance/p5c/feature-host/RESULT.json)

产品验收首次因 Pi 服务商凭据不可用而中断。恢复凭据后，原流程使用原 Pi 绑定完成产品验收。审批与合入随后通过，实际合入提交与冻结候选一致，进入专用分支 `codex/p5c-trial-20261211`。四项人工门禁的原始签署和输入产物可核对。 [Feature 交付回执](acceptance/p5c/feature-final-delivery.json) · [人工门禁原件](acceptance/p5c/feature-final-human-confirmations.json) · [Feature PR #3](https://github.com/xfork24/devdesk/pull/3)

局部角色重绑另用集成测试验证。测试真实封存一个上游交付，再把下游角色换至 Codex GPT‑6.2 Sol。变更只为该角色对应节点和其依赖链创建新执行，保留原上游执行记录、输入和输出，旧计划的原绑定仍可读取。Standard 快照套件共 9 项通过。正式 Feature 保留实际通过验收的 Pi 绑定。 [原重绑预演](acceptance/p5c/product-acceptance-operator-preview.json) · [局部重绑集成测试](acceptance/p5c/local-role-rebinding-tests.txt)

签名基线与签名候选另做了同口径制品对照。Rust 构建并发时，详情接口 p95 超出阈值，原始采样已留档。构建结束后的同机复测通过全部检查。每端点每制品采样 200 次，轻量接口 p95 从 1.144 ms 到 1.137 ms，详情接口从 2.076 ms 到 2.055 ms。 [并发构建时原始采样](acceptance/p5c/feature-host/signed-retest-with-concurrent-build.json) · [签名制品复测原始采样](acceptance/p5c/feature-host/signed-retest-quiet.json)

## 采用、回退与反馈

直接用候选启动原试点 Core 时，macOS 要求对该制品重新授权 Pi 凭据。等待超时后恢复基线。本轮 Rust 探针使用等源 Core 副本完成签名制品切换，副本未带凭据文件。两份制品串行独占同一个原试点项目库、使用同一端口，历史比较以原项目为准。 [钥匙串提示](acceptance/p5c/release/original-core-keychain-prompt.txt) · [启动超时原件](acceptance/p5c/release/original-core-startup-timeout.txt)

候选 Host 的认证详情返回了新描述符，原场景工作流执行 `9f055a90-aed5-11df-5b14-8ddd79387eb1` 完成。切回基线后缺口再次可见，原失败、提案、正式交付的计划及步骤历史逐值一致。恢复原 Core 后，同一项目仍可读取候选期间完成的探针。 [隔离方式](acceptance/p5c/release/copy-provenance.json) · [采用回执](acceptance/p5c/release/adoption.json) · [回退回执](acceptance/p5c/release/rollback.json) · [恢复原 Core 后核对](acceptance/p5c/release/original-project-probe-after-rollback.json)

从原项目的 Agent 经验入口把候选 SHA、制品摘要、原场景执行和回退结果交给 DevDesk Manager。原提案快照在当前目录不可引用，经核验后使用同一项目、同一 Agent 修订的可读快照。平台将入口记录为 `discussion`。实际回复由 Codex Harness 和 GPT‑6.2 Sol High 生成，确认收到回执，说明了新描述符的效果，也明确记录其只读权限未能独立取回探针原件。 [原始反馈](acceptance/p5c/release/experience-feedback-input.json) · [经验引用](acceptance/p5c/release/experience-feedback-reference.json) · [Agent 会话](acceptance/p5c/release/experience-feedback-session.json) · [请求回执](acceptance/p5c/release/experience-feedback-improvement.json)

Feature 合入后，系统自动将工程交付回执送回原 DevDesk Manager。Codex 轮次完成并核对了 PR 和合入 SHA，原申请仍停在 `notifying`。只读核对发现，Feature 提前封包时同时移出了仍在运行的改进请求和反馈步骤的冻结任务。归档条件已增加等待活跃改进请求的检查，回归覆盖反馈待确认、可恢复阻塞和终止状态。原轮保留实际回执和状态，修复后的签收见下方复验。 [实际 Agent 会话](acceptance/p5c/platform-delivery-feedback-session.json) · [归档位置和状态核对](acceptance/p5c/release/native-feedback-archive-location.json) · [归档回归](acceptance/p5c/release/feature-pack-tests.txt)

适配器并行测试有一项 Harness Bridge 用例发生本机连接重置。串行复跑通过 165 项适配器单元测试和 9 项 Standard 快照集成测试，适配器另有 4 项标记忽略。归档模块在最终代码下独立复测 4 项通过。 [并行原件](acceptance/p5c/release/adapter-suite-parallel.txt) · [串行原件](acceptance/p5c/release/adapter-suite-serial.txt) · [归档模块复测](acceptance/p5c/release/feature-pack-final-tests.txt)

平台改进提案可以读取请求中的冻结失败，试跑中的五类项目与工作流读取调用在普通流程步骤被权限路由拒绝。原始调用与 Agent 的说明保留在诊断会话中。

## main 上的自动签收复验

2026-12-12 从已推送、工作树干净的 `main` 提交 `c396c4bc0db4c8123aec247787c6611e6306b792` 构建并签名 Release Host。试点使用独立项目、原平台失败入口、正式提案与反馈流程，以及一条在本地封存回执的交付步骤。此轮验收自动签收与归档顺序，真实 GitHub 交付仍以原 Feature 的回执为据。 [构建前 Git 核对](acceptance/p5c/main-feedback/preflight-git.txt) · [制品摘要](acceptance/p5c/main-feedback/build-context.json) · [原探针输入](acceptance/p5c/main-feedback/probe-input.json) · [本地交付夹具](acceptance/p5c/main-feedback/delivery-fixture.json)

DevDesk 通过真实失败创建改进请求。DevDesk Manager 提案，平台立项并封存本地交付，自动启动反馈。请求修订 6 为 `notifying`，此时记录仍可从在线库读取，所属工作项尚未封包。冻结会话通过 Codex Harness 和 GPT‑6.2 Sol High 返回带原请求 ID 的签收材料。DevDesk 自动接纳材料，将同一请求修订 7 标记为 `finished`。终态随后进入工作包，归档数据库的请求修订和 RPC 读回结果均与完成回执一致。 [状态流转](acceptance/p5c/main-feedback/transitions.jsonl) · [签收前在线状态](acceptance/p5c/main-feedback/notifying-live-storage.json) · [反馈会话](acceptance/p5c/main-feedback/feedback-session.json) · [签收原件](acceptance/p5c/main-feedback/feedback/acknowledge-outputs.json) · [终态回执](acceptance/p5c/main-feedback/terminal-request.json) · [归档后原记录](acceptance/p5c/main-feedback/finished-after-archive.json)

首轮夹具忘记从捕获工具的 `/inputs` 取出实际材料，Host 拒绝了交付。修正映射后，实测签收并从工作包读回完成状态。验收脚本随后改用工作包内的数据库核对，最终命令完整通过。原 Feature 及原改进请求在复验和检出清理前后的业务记录一致。 [早期失败](acceptance/p5c/main-feedback/attempts/initial-delivery-failure.json) · [正式复跑输出](acceptance/p5c/main-feedback/run-output.txt) · [原记录核对](acceptance/p5c/main-feedback/original-records-check.json) · [架构、文档、格式与回归](acceptance/p5c/main-feedback/checks.txt)

## 真实发布证据的自动反馈复验

远端试点分支的合入提交仍为 `0023ad61b9f272d4887385c7f3ba708db9686e43`。复验核对了原 Feature 的签署与两次 2 项回归、同一项目的候选采用与回退、以及签名制品摘要。签名基线和候选在新的隔离数据中通过原场景、独立保留用例与兼容性复验。每端点每制品采样 200 次，轻量接口 p95 由 0.546 ms 到 0.570 ms，详情接口由 1.395 ms 到 1.446 ms，均通过原预算。 [远端引用核对](acceptance/p5c/release-followthrough/remote-trial-reference.json) · [制品复验](acceptance/p5c/release-followthrough/signed-retest-result.json) · [发布原件索引与摘要](acceptance/p5c/release-followthrough/release-evidence.json)

隔离 Host 再次从真实平台缺口创建请求。交付步骤封存前述已核对的真实发布证据，DevDesk 自动将冻结证据送到 DevDesk Manager。Codex Harness 与 GPT‑6.2 Sol High 生成的签收明确关联请求、合入提交及采用后的原场景执行。Host 将请求从 `notifying` 转为 `finished`，封包后读回同一终态。第一次复验已到达终态，但测试额外要求 Agent 在正文逐字复述制品摘要。第二次复验在冻结材料中校验确切摘要，并核对签收引用，全部通过。 [第一轮输出](acceptance/p5c/release-followthrough/first-attempt-output.txt) · [冻结输入与执行](acceptance/p5c/release-followthrough/feedback/run.json) · [签收原件](acceptance/p5c/release-followthrough/feedback/acknowledge-outputs.json) · [状态流转](acceptance/p5c/release-followthrough/transitions.jsonl) · [归档后读回](acceptance/p5c/release-followthrough/finished-after-archive.json)

复验沿用既有 GitHub 交付与实际采用回执，在新请求验证修复后的自动签收。原 Feature 仍为 `completed`，原请求仍为 `notifying`，原交付记录与冻结历史通过只读核对。后续以 `711efcb0` 启动了单请求端到端试点。 [原 Feature 与请求核对](acceptance/p5c/release-followthrough/original-intact.json) · [复验设计](acceptance/p5c/release-followthrough/prepare-release-evidence.py.txt)

## 711efcb0 单请求端到端试点

从 `711efcb0a26fb36c5baab6c0a21945fb66b6a4d9` 构建签名 Host，在隔离项目使用 `codex/p5c-e2e-711efcb0` 验收。认证详细目录确实缺少改进描述符，探针失败创建了新请求 `workflow_improvement_request:623e9da4-8a73-e11f-ceec-fab3f506a8fd`。DevDesk Manager v2 以 Codex Harness 和 GPT‑6.2 Sol High 提案，平台登记真实软件开发 Feature。该轮沿用 Feature v17 的工程门禁，在合入后增加试点采用步骤。Manager 等到同一隔离项目的候选采用回执后完成交付，原生反馈才有确切采用依据可送回提案角色。 [授权原文](acceptance/p5c/e2e-711efcb0/authorization.txt) · [验收设计](acceptance/p5c/e2e-711efcb0/acceptance-plan.md) · [失败输入](acceptance/p5c/e2e-711efcb0/run/baseline-probe-input.json) · [提案与立项原件](acceptance/p5c/e2e-711efcb0/run/frozen-proposal/)

独立需求评审通过后按授权签署。基线 Git 树的常规文件总量超过 Host 的 32 MiB 导出上限。隔离试点用单独的签名恢复 Host 将该上限临时提高为 48 MiB，经正常技术重试继续原请求。随后，团队主管恢复了一次中断的设计评审，并按退回意见安排设计返工。独立复审确认 HTTP 沿用已有性能门槛，CLI 保留配对实测及判定依据待核实的状态。 [实际导出失败](acceptance/p5c/e2e-711efcb0/run/design-export-failure/) · [签名恢复制品与复原回执](acceptance/p5c/e2e-711efcb0/recovery/) · [首次独立复审退回](acceptance/p5c/e2e-711efcb0/run/design-review-rejection.json)

Task PR #4 通过工程门禁并合入本次 Feature 临时分支。独立 Red 在基线按预期失败 1 项，Green 通过 1 项。Task 源分支、Task 合入候选、Feature 源分支与 Feature 合入候选四次项目回归均通过 2/2，跳过 0 项。Feature PR #5 的发布候选是 `bada43654f7ed1ea051f11693dea4d7df0e0cc5c`。 [Task 合入记录](acceptance/p5c/e2e-711efcb0/task-github-merged.json) · [Task 原始回执](acceptance/p5c/e2e-711efcb0/run/task-final/) · [Feature 候选和回归原件](acceptance/p5c/e2e-711efcb0/run/feature-candidate/)

独立制品验收在两套签名 Host 上验证了原缺口、HTTP 与 CLI 的详情一致性、轻量目录、认证、项目 RPC、旧领域包和外部网络限制。每种入口分别在基线和候选采样 200 次。默认 HTTP p95 由 1.871 ms 到 1.838 ms，详细 HTTP 由 2.017 ms 到 1.886 ms，均通过原门槛。默认 CLI p95 由 10.847 ms 到 11.823 ms，详细 CLI 由 10.817 ms 到 10.796 ms，两项 CLI 的适用门槛待核实。产品复评要求补查认证逐项证据和原失败关联，补充材料已入库。 [独立制品报告与原件](acceptance/p5c/e2e-711efcb0/candidate-verification-02/) · [产品复评](acceptance/p5c/e2e-711efcb0/run/product-reassessment-initial-report.json) · [补充原件](acceptance/p5c/e2e-711efcb0/product-exhibits-import-readback.json)

候选的 Rust 格式检查有一处失败。基线与候选的 GitHub Rust 矩阵均在 RPC 清单检查失败，发布验收均在比较 SDK 详细目录与 Host 轻量目录时失败。用户授权在该试点分支同时修复两项基线检查。独立复评确认格式问题，原生返工预演会重开已合入 Task，流程经理经签署改为追加增量修复规划。第一次规划的预检工具调用超时，原输入和停止回执已归档。 [候选 CI 原件](acceptance/p5c/e2e-711efcb0/github-candidate-ci.json) · [基线 CI 原件](acceptance/p5c/e2e-711efcb0/github-baseline-ci.json) · [新增授权](acceptance/p5c/e2e-711efcb0/ci-repair-user-authorization.json) · [独立退回](acceptance/p5c/e2e-711efcb0/run/ci-review-rejection-original.json) · [规划超时](acceptance/p5c/e2e-711efcb0/repair-planner-timeout.json)

规划重试封存了三项分别验收的修复。试点目录被移走后，用户还原了原数据，Host 读回同一请求、Feature 和计划产物。目录中断时遗留的经理 worker 已停止。用原运行适配器对其项目、会话、操作和容器逐项核对并取得撤销证明，Host 核验后恢复同一经理控制器。 [正式规划](acceptance/p5c/e2e-711efcb0/repair-planner-final-output.json) · [原请求读回](acceptance/p5c/e2e-711efcb0/restore-original-runtime-readback.json) · [执行适配器回执](acceptance/p5c/e2e-711efcb0/worker-stop-recovery/adapter-stop-domain-execution.json) · [控制器恢复](acceptance/p5c/e2e-711efcb0/restore-manager-resume-receipt.json)

独立计划评审要求补齐 RPC 清单测试所用的 Python 运行依据。两份固定镜像均在断网、源码只读的条件下实测 Node 24.13.0 调用 `/usr/bin/python3` 3.11.2，实际扫描器如期复现旧候选的两处误判。运行回执已封存并用于规划修订和复审。 [首次计划评审](acceptance/p5c/e2e-711efcb0/repair-plan-first-independent-review.json) · [断网独立环境预检](acceptance/p5c/e2e-711efcb0/repair-python-independent-red-preflight.json) · [材料回读](acceptance/p5c/e2e-711efcb0/repair-python-runtime-import-receipt.json)

### 阶段性收尾

修订计划选用正式 `tests.run` 已绑定的镜像。独立复审五项通过并完成人工签署。流程经理在同一 Feature 登记三项修复 Task，按原 Task v14 派发测试设计。按用户决定暂停该 Feature 和三个新 Task 的后续派发，保留当前执行及已合入的原 Task。 [封存修复计划](acceptance/p5c/e2e-711efcb0/repair-plan-native-image-output.json) · [独立复审](acceptance/p5c/e2e-711efcb0/stage-close-approved-plan-review.json) · [Task 登记](acceptance/p5c/e2e-711efcb0/stage-close-task-registration.json) · [暂停回执](acceptance/p5c/e2e-711efcb0/stage-close-pause-receipts.json)

本轮阶段性验证通过。能力缺口已复现，有真实立项、Task 合入、Feature PR、正式回归和签名候选制品验收。请求保留在 `delivering`，Feature PR #5 仍待完成合入门禁。完整验收从三个暂停 Task 继续，经修复后的候选回归、兼容与性能验证和正式审批，再核对同一请求的实际采用、自动签收至 `finished`、回退和回退后历史读取。此前的原生自动签收复验使用既有发布证据。 [收尾状态读回](acceptance/p5c/e2e-711efcb0/stage-close-readback.json) · [此前自动签收复验](#真实发布证据的自动反馈复验)
