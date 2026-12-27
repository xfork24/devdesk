# Git、工作树与 GitHub 交付

`CliGit` 实现 `ports::Git`，`GitHubPullRequests` 实现 `ports::PullRequests`。所有进程调用都经 `devdesk_adapters::process`，不做 shell 拼接，也不返回原始错误文本。

## 1. CLI Git 与工作副本管理

| 模块 | 职责 |
|---|---|
| [git/mod.rs](../../../crates/engineering-adapters/src/git/mod.rs) | `CliGit`、`RepositoryFacts`、`WorktreeReceipt`、`local_git`、`local_git_snapshot`、`GitSnapshotSelection`。只在协调器侧执行 Git 操作：管理克隆、工作树创建/清理、工作区快照、候选提交与主线推进；候选与推进身份在 SQLite 回执丢失后仍可从 Git 对象与引用核对恢复 |
| [git/export.rs](../../../crates/engineering-adapters/src/git/export.rs) | `ExportBudget`、`CliGit::preflight_export` 和 `export_scoped` 共用冻结清单，核对资源、批量读取、校验、发布及重启重试 |
| [git/diff.rs](../../../crates/engineering-adapters/src/git/diff.rs) | 比较已提交的 Git 对象并生成 diff |
| [git/delivery_projection.rs](../../../crates/engineering-adapters/src/git/delivery_projection.rs) | 在不检出、不修改、不推进源工作分支或 `main` 的前提下，构造纯代码投影提交（剔除只用于验证的中间材料），不访问远端。[package_source.rs](../../../crates/engineering-adapters/src/git/delivery_projection/package_source.rs) 在回归与评审前把 SDK 的源码辅助脚本附到候选提交，只操作 Git 对象 |
| [git/test_configuration.rs](../../../crates/engineering-adapters/src/git/test_configuration.rs) | 从选定主线的已跟踪快照中按字节上限读取项目 manifest（如 `package.json`、`Cargo.toml` 等）供测试发现使用，不执行项目脚本 |
| [git/workspace_continuation.rs](../../../crates/engineering-adapters/src/git/workspace_continuation.rs) | 校验并承接同一执行在静止态保留的未提交工作区现场，或基于内核验证过的 checkpoint 向后继尝试交接工作副本，绑定原 `Session`、执行 ID、冻结输入与权限范围 |
| [git/retry_workspace.rs](../../../crates/engineering-adapters/src/git/retry_workspace.rs) | 重试时轮换已登记的私有执行槽。旧工作树连同索引、忽略和未跟踪文件原样归档，工作流输入仍指向同一个槽 |

### 冻结修订导出

接入仓库时 `RepositoryReceipt::Connected.export` 保存主线的项目、提交、范围、资源估计和清单摘要，可从 `query.repository` 的操作回执读取。每次派发按照实际候选提交重新预检。只读设计工作区、独立测试和项目回归经 `export_revision` 读取全树。需要限制范围的适配器可以显式给 `export_scoped` 和 `preflight_export` 传入相对文件或目录列表（数量不限，单个路径最多 128 级），空列表表示全树。范围缺失、子模块、符号链接、特殊对象和路径越界均会拒绝。

导出只受时间与磁盘空间限制，文件数量和大小没有上限。默认时限 180 秒；工作盘预计开销为文件总字节加每个文件 4 KiB，此外保留 128 MiB。调用者只能收紧预算。估时包含 100 ms 启动开销、每个文件 6 ms 落盘开销和按 16 MiB/s 计算的传输时间。批次最多 512 项、约 4 MiB，超过批次大小的单个文件单独读取。

导出持有执行目录专属文件锁。在创建临时目录前写入 `export-intent.json`，逐批核对 Git 对象、大小和执行位，保存 `export-manifest.json`。发布前重新通过 Git 对本地每份文件计算对象 ID，目录原子改名后写入 `export-receipt.json`。同一请求重试会核对原始 Git 树、磁盘清单和执行位。已发布但缺回执时核验后补写，匹配的未发布目录可以重建。未知路径、身份冲突和已发布内容漂移保留现场。竞争者收到 `resource_pending` 后可重试。

在完整检出中使用 `cargo test --locked -p devdesk-engineering-adapters --test command_tests full_devdesk_tree -- --ignored --nocapture` 核对每个 Git 对象。相同入口改用 `d12_three_rounds` 可测三轮全树、扩展树和少量变更的首次导出与重复核验。常规边界和故障注入使用 `cargo test --locked -p devdesk-engineering-adapters --lib --test command_tests -- d03 d04 export_rejects`。

## 2. GitHub 认证、PR 发布与合入观察

| 模块 | 职责 |
|---|---|
| [github/mod.rs](../../../crates/engineering-adapters/src/github/mod.rs) | `GitHubPullRequests`（实现 `ports::PullRequests`）与 `RepositoryPolicy`（`GitHubRepositoryPolicy`），统一入口：检查仓库规则、发布 PR、轮询门禁状态与观察合入结果 |
| [github/auth.rs](../../../crates/engineering-adapters/src/github/auth.rs) | `GitHubAuthStatus`、`CheckedAuth`、`api_error`：经 `devdesk_adapters::credentials` 取得受管凭据并准备脱敏的 API/CLI 请求，不向日志或错误暴露令牌 |
| [github/repositories.rs](../../../crates/engineering-adapters/src/github/repositories.rs)、[github/preflight.rs](../../../crates/engineering-adapters/src/github/preflight.rs)、[github/actions.rs](../../../crates/engineering-adapters/src/github/actions.rs) | 远端仓库准备、发布前预检与 Actions 检查 |
| [github/publication.rs](../../../crates/engineering-adapters/src/github/publication.rs) | `authorize_publication` 判定实际分支规则、调用者与预期发布范围，为交付操作提供准入结果 |
| [github/delivery.rs](../../../crates/engineering-adapters/src/github/delivery.rs) | 观察目标仓库既有的分支保护与 PR 规则，不修改也不绕过。未受保护的目标分支用精确的远端 CAS 推送；受保护分支走带确定性 marker 的 PR 门禁，断线或回执丢失时按原 marker 反查已有 PR，不创建第二个 |

## 3. 集成测试入口

| 测试文件 | 覆盖范围 |
|---|---|
| [tests/git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs) | `CliGit` 工作树快照、checkpoint 保留、冲突与并发回执 |
| [tests/github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs) | PR 回执丢失后基于原 marker 恢复而不重复创建 PR 等远端协议夹具 |
| [tests/published_head.rs](../../../crates/engineering-adapters/tests/published_head.rs) | 只读核对已合入的修订是否仍在远端主线 |
| [tests/project_test_configuration.rs](../../../crates/engineering-adapters/tests/project_test_configuration.rs) | 基于固定主线快照与领域策略的项目测试配置发现 |
| [tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs) | 结合生产 `CliGit` 与 Docker `CommandTests` 的本地端到端交付验收（无模型、无凭据、无远端仓库） |

相关设计：[数据与恢复设计](../../design/data-and-recovery.md) / [安全设计](../../design/security.md)。
