# Git、测试和 GitHub 适配器

工程适配器接收已经确定的工作区、代码版本和操作身份，执行真实命令，再返回可以核对的结果。它们不替工作流决定批准或完成。

## Git 工作区

[git.rs](../../../crates/engineering-adapters/src/git.rs) 的 CliGit 管理仓库克隆、worktree、快照、提交关系、diff 和 Git 端口操作。`prepare_worktree`、`snapshot_worktree_scoped`、`commit_parents`、`diff` 是重要阅读点。

[repository_contexts.rs](../../../crates/adapters/src/repository_contexts.rs) 处理仓库上下文，[git_workspace_continuation.rs](../../../crates/engineering-adapters/src/git_workspace_continuation.rs) 处理工作区继续执行。输入应绑定项目和原版本，不能接受模型任意选择宿主目录。

版本推进需要核对候选提交、父提交、diff 和目标是否仍为预期值。命令退出码正常，不足以证明返回的仓库就是原请求的工作区。

[git_diff.rs](../../../crates/engineering-adapters/src/git_diff.rs) 在展开补丁前读取完整的 Git 文件清单与对象大小。超过内联预算时保留全部路径和对象身份，返回 `patch_complete: false` 的有界摘要；它不能被当作完整补丁。快照只处理当前仓库的可暂存内容，忽略规则和新增文件大小检查将运行依赖挡在提交前，已跟踪的文件不会被静默删除。

`workspace.checkpoint` 按冻结测试计划中的路径和导出名称创建缺失接口。Node 测试可声明 ESM `.mjs` 或 CommonJS `.cjs`，Python 测试可声明 `.py`。CommonJS 空函数返回解析为 `undefined` 的 Promise，支持使用 `assert.rejects` 核对异步接口。检查点保留已有的接口文件。

工作流将某个步骤的产物直接绑定到检查点的 `interfaces` 时，系统在封存产物前就使用检查点的同一规则校验这份清单。路径、运行器或重复声明有误时，失败信息留在产出清单的步骤，便于修正后重试。

独立测试从只读的 `/work` 加载测试和候选源码。Node 测试可通过 `node:os` 的 `tmpdir()` 创建临时目录，Python 测试可用 `tempfile`。把运行生成的文件写到临时目录并在用例完成后清理。只读文件系统错误和模块加载错误属于测试环境失败，不能作为业务断言的 Red 证据。

## 真实测试

[tests.rs](../../../crates/engineering-adapters/src/tests.rs) 是生产 CommandTests 实现。它在 Docker 中运行 TestRequest 指定的测试，提供 poll、stop、cleanup、inspect/reconcile 等能力。测试报告关联候选版本、环境和实际运行。

[git_test_configuration.rs](../../../crates/engineering-adapters/src/git_test_configuration.rs) 读取项目测试配置。测试安装、命令、代码输入和产物都要关联原请求；不能让模型返回一段“测试通过”替代运行结果。

项目设置从已接入的本地主线提交读取受 Git 跟踪的测试入口。Node.js 项目可通过 `.devdesk/tests.json` 固定回归文件和超时，也可在 `package.json` 中声明 `scripts.test`。入口进入远端主线后，在「项目管理」底部点击「同步仓库」，再回到「项目测试」重新识别并保存项目配置。同步采用快进方式推进受管主线工作区。测试容器离线运行。准备第三方依赖时，依据实际运行环境或回执中的镜像标识，将锁定版本安装到该镜像对应的共享依赖目录。

[verify_project_regression.py](../../../tests/live/verify_project_regression.py) 只读核对完整交付：冻结原合同、确切 Human 签核、独立 Red/Green、每个 Task/Feature 的源与合并候选回归、测试文件与 Git 内容一致、PR 合入和目标同步、原生 worker 回收。配置为空、测试跳过或零用例不能算回归通过。`--unassisted` 还拒绝额外维护输入、运行时计划修补和普通签核以外的人工控制；[workflow_benchmark.py](../../../tests/live/workflow_benchmark.py) 仅为满足该条件的已完成流程导出时序、执行、Token 和本地查询样本，不代签或推进流程。

跨步骤补充证据须使用 `workflow.outputs.read` 返回的确切 `input_ref`，在接收步骤等待输入时作为 `workflow.step.input.input` 原样转交。把 ID 或引用字符串放进说明、常量 JSON 或引用列表不会授予读取原件的权限。授权按单个来源、字段、摘要及原执行绑定，不能用转交材料代替 Human 决定。

## 远端交付

[github.rs](../../../crates/engineering-adapters/src/github.rs) 的 GitHubPullRequests 实现远端操作，[github_delivery.rs](../../../crates/engineering-adapters/src/github_delivery.rs) 处理交付状态和合入，[git_delivery_projection.rs](../../../crates/engineering-adapters/src/git_delivery_projection.rs) 处理本地交付结果。

合入要核对确切源、目标和试合并结果。无保护目标通过 beforeOid 与 force=false 限定快进；有保护目标遵守 PR 门禁。操作后读取实际提交关系与 tree，不能只因为 PR 存在就报告本次交付完成。

## 失败后的检查

网络中断时远端可能已经发生修改。inspect/reconcile 读取原操作对应的状态，帮助 core 决定如何接纳。已发生的推送不会因取消本地工作流而回滚。

验证入口：[git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs)、[github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs)、[command_tests.rs](../../../crates/engineering-adapters/tests/command_tests.rs)、[worktree_receipt_concurrency.rs](../../../crates/adapters/tests/worktree_receipt_concurrency.rs)。真实 GitHub 验收需专用仓库和授权，不能从协议夹具推断账号实际可用。
