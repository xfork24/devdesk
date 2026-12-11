# Git、工作树与 GitHub 交付

本专题说明 `CliGit`（实现 `ports::Git`）与 `GitHubPullRequests`（实现 `ports::PullRequests`）如何把工程工具调用落盘为受控、可恢复、可核对的本地 Git 与远端 GitHub 操作。所有进程调用均通过 `devdesk_adapters::process` 执行，禁止 shell 拼接与原始错误泄露。

## 1. CLI Git 与工作副本管理

| 模块 | 核心职责与设计要点 |
|---|---|
| [git/mod.rs](../../../crates/engineering-adapters/src/git/mod.rs) | `CliGit`、`RepositoryFacts`、`WorktreeReceipt`、`local_git`、`local_git_snapshot`、`GitSnapshotSelection`。仅在协调器侧执行 Git 操作：管理克隆、工作树创建/清理、工作区快照、候选提交与主线推进；候选与推进身份在 SQLite 回执丢失后仍可从 Git 对象/引用确定性核对恢复 |
| [git/diff.rs](../../../crates/engineering-adapters/src/git/diff.rs) | 对已提交 Git 对象计算受界 diff：在读取 blob 之前先约束 patch 展开规模，超大对象保留精确路径与对象 ID 供按需寻址 |
| [git/delivery_projection.rs](../../../crates/engineering-adapters/src/git/delivery_projection.rs) | 在不检出、不修改、不推进源工作分支或 `main` 的前提下，构造纯代码投影提交（剔除仅用于验证的中间材料）；本阶段不产生任何远端网络副作用 |
| [git/test_configuration.rs](../../../crates/engineering-adapters/src/git/test_configuration.rs) | 从选定主线的已跟踪快照中按字节上限读取项目 manifest（如 `package.json`、`Cargo.toml` 等）供测试发现使用；**绝不**在此阶段执行任何项目脚本 |
| [git/workspace_continuation.rs](../../../crates/engineering-adapters/src/git/workspace_continuation.rs) | 校验并承接同一执行在静止态保留的未提交工作区现场，或基于内核验证过的 checkpoint 向后继尝试交接工作副本，严格绑定原 `Session`、执行 ID、冻结输入与权限范围 |

## 2. GitHub 认证、PR 发布与合入观察

| 模块 | 核心职责与设计要点 |
|---|---|
| [github/mod.rs](../../../crates/engineering-adapters/src/github/mod.rs) | `GitHubPullRequests`（实现 `ports::PullRequests`）与 `RepositoryPolicy`（`GitHubRepositoryPolicy`），统一入口：检查仓库规则、发布 PR、轮询门禁状态与观察合入结果 |
| [github/auth.rs](../../../crates/engineering-adapters/src/github/auth.rs) | `GitHubAuthStatus`、`CheckedAuth`、`api_error`：经 `devdesk_adapters::credentials` 取得受管凭据并准备脱敏的 API/CLI 请求，不向日志或错误暴露令牌 |
| [github/publication.rs](../../../crates/engineering-adapters/src/github/publication.rs) | `authorize_publication` 判定实际分支规则、调用者与预期发布范围，为交付操作提供准入结果 |
| [github/delivery.rs](../../../crates/engineering-adapters/src/github/delivery.rs) | 观察目标仓库既有的分支保护与 PR 规则，**绝不**修改或绕过仓库策略：未受保护目标分支采用精确远端 CAS 推送；受保护分支走带唯一确定性 marker 的 PR 门禁，断线或回执丢失时通过原 marker 反查已有 PR 而绝不重复创建第二个 PR |

## 3. 集成测试入口

| 测试文件 | 覆盖范围 |
|---|---|
| [tests/git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs) | `CliGit` 工作树快照、checkpoint 保留、冲突与并发回执 |
| [tests/github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs) | PR 回执丢失后基于原 marker 恢复而不重复创建 PR 等远端协议夹具 |
| [tests/project_test_configuration.rs](../../../crates/engineering-adapters/tests/project_test_configuration.rs) | 基于固定主线快照与领域策略的项目测试配置发现 |
| [tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs) | 结合生产 `CliGit` 与 Docker `CommandTests` 的本地端到端交付验收（无模型、无凭据、无远端仓库） |

相关设计：[数据与恢复设计](../../design/data-and-recovery.md) / [安全设计](../../design/security.md)。
