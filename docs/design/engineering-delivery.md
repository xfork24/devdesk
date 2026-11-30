# 从代码修改到工程交付

工程交付把代码版本、测试结果、独立评审和合入动作关联起来。系统需要证明被测试、被评审和最终合入的是对应的代码，不能仅凭 Agent 的文字摘要宣布完成。

## 当前默认流程

Feature 先完成需求、设计和计划，再建立 Task 子流程。Task 的主要过程是准备工作区、编写测试、记录测试代码、运行红灯测试、实现、记录实现版本、运行绿灯测试、独立评审、回归和交付。

Feature 汇总子流程后，对整体代码继续评审和回归。Feature 评审接收已批准的冻结 Task Plan 及各 Task 的交付回执，用于核对计划范围与实际交付。当前软件开发包的流程在需求、设计、计划评审及最终主线交付处包含人工确认。具体依赖和输入以[当前 Feature](../../plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v6.json)与[Task](../../plugins/software-development/catalog/workflows/builtin-workflow-task-development-v5.json)定义为准。

## 跨 Harness 软件工程

软件开发包提供可选的「跨 Harness 软件工程」Standard。它发布单独的 Feature 和 Task 入口，沿用默认 Feature v6 和 Task v5 的依赖、交付证据、人工确认、独立 Red/Green 及回归门禁。岗位绑定由包内声明式目录发布。 [Standard](../../plugins/software-development/catalog/standards/software-development.standard-mixed-harness-engineering-v1.json) · [Feature](../../plugins/software-development/catalog/workflows/software-development.workflow-mixed-harness-feature-v1.json) · [Task](../../plugins/software-development/catalog/workflows/software-development.workflow-mixed-harness-task-v1.json)

| 岗位 | 出厂 Harness | 出厂模型 |
|---|---|---|
| 项目经理、任务拆解和根调度 | Codex | GPT-6.2-Sol |
| 需求分析 | Pi | MiniMax-M3.1-Flash |
| 架构设计 | OpenCode | MiniMax-M3.1-Flash |
| Task 实现 | mcode | MiniMax-M3.1-Flash |
| 独立测试、阶段评审与 Task 评审 | DSH | MiniMax-M3.1-Flash |
| Feature 独立交付评审 | ZCode | MiniMax-M3.1-Flash |

1. 激活软件开发 ZIP 并打开 GitHub 项目。准备各 Harness 的镜像和凭据，核对项目测试配置。 [运行准备](run-binary.md#模型与运行准备)
2. 在项目设置选用「跨 Harness 软件工程」Standard、配套 Feature 工作流与「Agent 调度」，核对各 Role 的 Agent 和权限后保存并应用到项目。工作或项目的已保存岗位绑定优先，领域包默认值补齐其余岗位。
3. 新建并启动 Feature。经理派发各岗位，Host 保存各步确切的 Agent、模型连接、安装与权限；子流程使用配套 Task 入口。通过工作台核对四次人审和实际 Red/Green、评审及 Git 交付回执。

历史实跑覆盖五种业务 Harness 调用真实模型、Codex 根经理调度及 Feature 和 Task 的合入。0.6 主线复验包含完整 Codex Feature，以及使用正式镜像和受控模型的 Harness 分项验证。 [跨 Harness 交付记录](../plans/mixed-harness-workflow/EXECUTION.md#054-与现有项目验收) · [0.6 主线复验](../plans/arch-harness-merge/MAIN-FEATURE-ACCEPTANCE.md)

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

准备交付后，目标分支可能已被其他人修改。因此合入要核对确切源、目标和试合并版本。无保护目标使用 `beforeOid` 与 `force=false` 限定原子快进；受保护目标遵守 PR 门禁。Feature/main 交付还需要对应 Human 决定。

如果结果不明，系统先读取远端状态和提交关系再继续，不能直接重复推送或把现有 PR 当作本次操作成功的充分证据。最后还需核对父提交、tree 与本地同步。Task 在开发分支 PR 上冻结双父试合并。Feature 从冻结的源构建代码候选，排除流程专用验证材料并保留项目正式测试。

源分支发布若在推送子进程启动前因凭据检查失败，记录为远端写入未应用的技术失败。修复凭据后可按原步骤重试。推送之后的核验失败仍需要核对远端。项目经理收到实际步骤、诊断码、错误说明和外部影响状态，依据这些记录报告阻塞和处理方式。

源分支发布使用有界的 Git 远端读取。若 `ls-remote` 超时，Host 使用同一 GitHub 凭据通过 API 查询原仓库的确切分支。只有经过身份核验的完整响应才能证明分支存在或缺失。两条读取路径均失败时，诊断保留 Git 超时和 API 失败原因。

待核对的源分支发布若保有原发布授权、确切分支和已验证提交，项目经理可用该步骤的技术重试额度恢复。额度耗尽后，操作者可在项目经理待办或原步骤点击「从此步骤返工」。两种恢复都读取远端。远端指向原提交时直接接纳。分支缺失时，新的授权允许按原提交创建一次，Git 在写入时原子校验分支仍不存在。分支指向其他提交时保留原执行并报告冲突。恢复后接纳同一发布步骤，保留原实现、评审和回归。普通「核对执行结果」仍只读取原发布的远端状态。

## 返工与验证范围

评审拒绝会保留原结论，返工建立新的执行关联，并受额度和范围约束。经理不能删除拒绝记录来恢复“通过”的外观。

本地协议夹具可以验证 GitHub 请求参数或错误处理，无法证明当前账号、远端保护规则或真实模型可用。真实工程验收需要专用仓库和明确认证，入口见[测试说明](../../tests/README.md)。
