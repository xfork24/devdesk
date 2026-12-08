# 从代码修改到工程交付

工程交付把代码版本、测试结果、独立评审和合入动作关联起来。系统需要证明被测试、被评审和最终合入的是对应的代码，不能仅凭 Agent 的文字摘要宣布完成。

## 当前默认流程

Feature 先完成需求、设计和计划，再建立 Task 子流程。Task 的主要过程是准备工作区、编写测试、记录测试代码、运行红灯测试、实现、记录实现版本、运行绿灯测试、独立评审、回归和交付。

Feature 汇总子流程后，对整体代码继续评审和回归。Feature 评审接收已批准的冻结 Task Plan 及各 Task 的交付回执，用于核对计划范围与实际交付。当前软件开发包的流程在需求、设计、计划评审及最终主线交付处包含人工确认。具体依赖和输入见 [Feature v17](../../plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v17.json) 和 [Task v14](../../plugins/software-development/catalog/workflows/builtin-workflow-task-development-v14.json)。

产品验收轮次按当前候选发布时的子流程集合冻结证据。Project Manager 可以用 `workflow.outputs.read` 读取每个 Task 实际接纳的 Red 和 Green 原始回执，核对测试入口、Green 测试的源提交和进入 Feature 源分支的合入提交。合入候选仍以自身 SHA 对应的回归回执和正式人工审批为准。

Task 的 Tests 步骤将已批准的 PRD、Design Doc、本 Task 的验收条件和测试配置传给 Test Engineer。PRD 与 Design Doc 以明确的文件名和只读调用出现在提示词中。平台使用 Workspace Snapshot 绑定仓库、工作树、分支和基线提交，Test Engineer 按已批准材料中指出的仓库路径读取代码。Test Engineer 只为本 Task 新增或变更的可观察行为编写独立用例和必要夹具。平台在旧基线上核对由功能断言触发的 Red，并在实现后用同一份用例核对 Green。项目正式回归由实现步骤维护。

在 Feature 工作队列选中条目后，可以通过「删除」永久清理其本地数据。两次确认后，Host 清理归属它的 Task、流程历史、执行会话、材料、产物和本地工作副本。正在执行的工作须先取消，等待执行停止及仓库操作核对完成。项目和其他工作仍使用它的共享材料时，材料会保留。删除范围限于 DevDesk 本地数据，GitHub 上的 PR、分支及主线提交保持原状。

通过「关联前序 Feature」记录演进关系时，新 Feature 的工作树基线和最终交付目标都来自项目主干。由 Feature 工作流创建的 Task 使用创建者的工作树作为上级交付目标。已有的子工作树缺少创建记录时，Host 使用它唯一的上级工作关系。

## 岗位与 Agent

Engineering Standard v17 区分负责调度的 Team Manager 与承担产品验收的 Project Manager。项目设置为各岗位绑定 Agent，Agent 的 Capability 指定 Harness 和模型。使用 Agent 调度时，根经理的 Harness 必须支持编排。新 Feature 采用 Host 解析并冻结的项目或工作配置。 [Engineering Standard v17](../../plugins/software-development/catalog/standards/builtin-standard-engineering-delivery-v17.json) · [默认绑定](../../plugins/software-development/catalog/defaults.json)

Feature 的分析、设计、规划和评审步骤在两层权限均使用 Read-Only。Task 的编写测试和实现步骤在两层均使用 Full Access，独立评审在两层均使用 Read-Only。

## 独立测试与项目回归

| 步骤 | 执行者 | 结果 |
|---|---|---|
| Prepare Task Baseline | Host | 记录从哪里开始测试，包括工作树、分支和基线提交 |
| Design Independent Behavioral Tests | Test Engineer | 编写用例及必要夹具，交付 AC 映射、运行配方和需准备的接口声明 |
| Capture Test Checkpoint | Host | 封存用例与夹具的确切 Git 版本和 diff，按接口声明准备缺失模块 |
| Run Red Tests | Host | 按冻结配方运行旧版本，记录逐条失败、退出码和镜像。有效 Red 来自目标业务断言 |

NodeTest 的接口声明支持 `.js`、`.cjs` 和 `.mjs`。现有模块保持原样。生成缺失的 `.js` 模块时，Host 使用冻结版本中最近一层 `package.json` 的模块类型，未声明类型时使用 CommonJS。被拒绝的接口清单记录具体路径和校验原因，团队主管可在授权额度内修正原测试交付。工作树中的未封存文件须经过核对后才能交给新执行。

编写测试的提示词附带 [Test Design 自检指导](../../plugins/software-development/runtime/test-design-self-check.md)。Agent 用最终配方和冻结基线逐条核对完整日志，并在交付前修好测试代码自身的错误。模拟外部供应商时，本地客户端仍要向实际监听的应用发出真实 HTTP 请求，避免替身接走两段请求。可用正式 Red 隔离环境时使用它，否则记录镜像差异和未核实的条件。这个自检由 Agent 执行。正式 Red 和 Green 仍由 Host 独立出具回执，Green 在实现候选上使用同一组已封存用例。

项目正式回归独立于 Task 的独立测试。已跟踪的 `.devdesk/tests.json` 可声明回归入口。入口更新到远端主线后，在「项目管理」点击「同步仓库」，再到「项目测试」重新从仓库识别并保存。未配置回归入口时，步骤可记录为跳过。完整跑过的回归可从具体候选 SHA 和测试回执核查。 [回归入口与实际执行](../crates/devdesk-adapters/engineering-resources.md#真实测试)

## 每一阶段产出什么证据

| 阶段 | 关键结果 | 下一阶段为何需要 |
|---|---|---|
| 工作区准备 | 仓库、工作树、分支和基准提交 | 确认代码操作属于哪个项目和版本 |
| checkpoint | 固定提交与 diff | 避免测试期间工作目录变化导致结果含糊 |
| 实际测试 | 候选版本、环境、命令、退出和报告 | 验证实际代码，不采信模型自述 |
| 独立评审 | 评审对象、结论和内容检查依据 | 确认评审针对本次产物，满足独立性要求 |
| 源发布和目标检查 | 远端源版本、目标版本、试合并结果 | 确认交付的源与目标没有被悄悄更换 |
| 合入与同步 | 远端结果、父提交/tree、当地工作区同步 | 证明交付真实发生并与本地记录一致 |

## 谁执行，谁判断

core 根据工作流准备 `tests.run`、`workspace.checkpoint`、`git.source.publish` 等操作，检查来源、版本和权限。软件开发包用 `operation_evidence` 绑定已接纳的流程事实，并声明验证器需要的上下文（源与候选修订、来源分支、目标、项目测试配置）；四次交付操作执行前与流程完成前，Docker 内的领域处理器核对这些事实与确切源、评审、测试和人工批准。证据合同的通用规则见[领域包设计](domain-packages.md#依赖与协商)。adapters 调用 Git、Docker 测试容器及 GitHub API/CLI，core 根据实际回执接纳结果。

测试命令由项目测试配置和当前流程选择。测试容器不会因此获得模型凭据。测试实现细节见[工程适配器](../crates/devdesk-adapters/engineering-resources.md)。

流程完成时，Host 从已接纳的合入回执和原始平台意图恢复交付上下文，按验证器的完整输入摘要查找可复用的决定。若远端已合入且本地已同步，可以核对原执行并完成登记。 [完成证据实现](../../crates/core/src/platform_delivery.rs)

## 合入时的并发控制

Feature 主线交付先基于确切目标生成单父候选并完成回归和人工确认。无保护主线使用 `beforeOid` 与 `force=false` 原子快进到该候选。受保护主线使用 GitHub 的 PR rebase merge，核对实际新提交的唯一父提交和文件树，并遵守仓库的 PR 门禁。

合入前发现目标分支前移，且确认旧合入尚未发生时，从目标读取开始重做。Host 优先复用同一个归属已验证的 PR，并将候选、回归及人工批准绑定到新版本。旧的源评审、源回归和人工确认仍可在历史记录查看。如果受保护分支在 GitHub 接受请求期间前移，合入回执的父提交或文件树与冻结版本不符时保留现场待核对。

目标分支已经指向本轮验证的确切合入提交，且 GitHub 尚未更新 PR 合入状态时，Host 等待原 PR 的回执。GitHub 确认合入后，Host 按原候选、回归和批准校验并同步。

如果结果不明，系统先读取远端状态和提交关系再继续，不能直接重复推送或把现有 PR 当作本次操作成功的充分证据。最后还需核对父提交、tree 与本地同步。Task 在开发分支 PR 上冻结双父试合并。Feature 从冻结的源构建代码候选，排除流程专用验证材料并保留项目正式测试。

Feature 候选分支的首次推送超时后，「核对并重试」会查询确切的远端分支。原执行尚未授予创建 PR 的权限且分支仍不存在时，允许重试候选发布步骤。Git 在写入时原子校验分支仍不存在，以防覆盖延迟写入的候选分支。

源分支发布若在推送子进程启动前因凭据检查失败，记录为远端写入未应用的技术失败。修复凭据后可按原步骤重试。推送之后的核验失败仍需要核对远端。团队主管收到实际步骤、诊断码、错误说明和外部影响状态，依据这些记录报告阻塞和处理方式。

源分支发布使用有界的 Git 远端读取。若 `ls-remote` 超时，Host 使用同一 GitHub 凭据通过 API 查询原仓库的确切分支。只有经过身份核验的完整响应才能证明分支存在或缺失。两条读取路径均失败时，诊断保留 Git 超时和 API 失败原因。

待核对的源分支发布若保有原发布授权、确切分支和已验证提交，团队主管可用该步骤的技术重试额度恢复。额度耗尽后，操作者可在团队主管待办或原步骤点击「从此步骤返工」。两种恢复都读取远端。远端指向原提交时直接接纳。分支缺失时，新的授权允许按原提交创建一次，Git 在写入时原子校验分支仍不存在。分支指向其他提交时保留原执行并报告冲突。恢复后接纳同一发布步骤，保留原实现、评审和回归。普通「核对执行结果」仍只读取原发布的远端状态。

## 返工与验证范围

评审拒绝会保留原结论，返工建立新的执行关联，并受额度和范围约束。经理不能删除拒绝记录来恢复“通过”的外观。

开 PR 的候选生成或最终合入遇到 Git 确认的源与目标代码冲突时，Host 保存 `delivery_conflict` 回执。团队主管通过 `workflow.step.rework` 转交原冻结的 Software Architect。评估包含源分支、目标分支、两个冻结 SHA、共同祖先、冲突路径和双方差异，以及 PRD、设计、测试设计及可用测试回执的完整只读文件入口。评估有独立的会话和轮次。`workflow.inspect` 返回评估会话、轮次、原回复和方案。

架构师提交包含 `impact`、`rationale` 和 `plan` 的 JSON 对象。方案选择 rebase、合并修复或重新设计，指明冻结流程中的返工起点、执行 Role、处理指令和需要重跑的测试。可选范围来自当前流程的已授权步骤与角色。无法确定范围时可报告 `needs_decision` 并说明问题。Host 校验方案绑定的是同一冲突回执和真实架构师轮次，由团队主管调度。步骤所依赖的原有测试、评审与人工审批始终生效，既有记录保留。

Task 选用 rebase 时，实施 Agent 在隔离目录使用两端冻结提交执行 Git rebase。Host 从受管工作区封存修复，检查冻结测试和目标分支的独立变更，把结果记录为以准确目标 SHA 为唯一父提交的检查点。已推送的 Task 分支仅在远端仍指向原冻结源 SHA 时更新。若已经开过 PR，目标前进触发候选更新，复用现有 PR 并重新核对目标、回归和审批。

实施镜像缺 Git 时，Host 在独立容器准备本地 Git 工具，和冻结 bundle 一并交给实施轮次。工具只允许本地文件传输。重发超时后，Host 先读取远端确切分支。已经写入新 SHA 时接纳原回执。仅在远端仍是原冻结源 SHA 时授予一次带精确 lease 的补发。其他 SHA 或分支缺失都由经理核对。

本地协议夹具可以验证 GitHub 请求参数或错误处理，无法证明当前账号、远端保护规则或真实模型可用。真实工程验收需要专用仓库和明确认证，入口见[测试说明](../../tests/README.md)。
