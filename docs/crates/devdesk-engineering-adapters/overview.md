# `devdesk-engineering-adapters`：工程执行适配器与装配工厂

`devdesk-engineering-adapters` 位于分层秩 3，依赖 `devdesk-domain`、`devdesk-core`、`devdesk-engineering` 与 `devdesk-adapters`。它为 `engineering.git/1` 与 `engineering.tests/1` 两组工程扩展提供真实的外部执行实现——CLI Git、GitHub Pull Request 以及无凭据 Docker 测试执行器——并向 `devdesk-host` 暴露统一的执行适配器装配工厂。

## 专题阅读地图

| 专题 | 覆盖模块与核心内容 |
|---|---|
| [Git、工作树与 GitHub 交付](git-and-github.md) | `git.rs`、`git_diff.rs`、`git_delivery_projection.rs`、`git_test_configuration.rs`、`git_workspace_continuation.rs`、`github.rs`、`github_auth.rs`、`github_delivery.rs` |
| [受管 Docker 测试执行器（`src/tests.rs`）](test-runner.md) | **生产代码** `src/tests.rs`（`CommandTests` 实现 `ports::Tests`）、无凭据容器隔离、轮询/停止/清理/核对语义 |

## 扩展注册与 `execution_adapters(root)` 工厂（[src/lib.rs](../../../crates/engineering-adapters/src/lib.rs)）

### 1. `register()`（进程级幂等注册）

通过 `OnceLock` 保证只执行一次，完成 4 项绑定：
1. 调用 `devdesk_engineering::register()` 登记 `engineering.git/1` 与 `engineering.tests/1` 的 `ExtensionDescriptor`；
2. 向 `devdesk-core` 注册 `CoreInputProvider`：
   - `"engineering.git.head"` → `GitHeadInputProvider`（调用 `git::local_git(input, false)`）
   - `"engineering.git.snapshot"` → `GitSnapshotInputProvider`（校验 `GitSnapshotSelection` 并调用 `git::local_git_snapshot`）
3. 向 `devdesk-core` 注册 `WorkspaceViewProvider` → `CliGitWorkspaceViewProvider`（桥接 `CliGit::export_revision`、`validate_view`、`prepare_rebase_bundle` 与 `repair_relocated_worktrees`，供受管 Harness 会话导出工作区及项目搬迁修复使用）。

### 2. `execution_adapters(root: &Path) -> Result<ports::ExecutionAdapters>`

这是 `devdesk-host`（[workspace/mod.rs](../../../crates/host/src/workspace/mod.rs)）创建全套核心执行适配器的唯一生产工厂。构造过程**绝不**发起任何 Docker、GitHub 或模型网络调用：

| `ports::ExecutionAdapters` 字段 | 具体实现 | 来源 Crate |
|---|---|---|
| `harness` | `Arc<RoutingHarness>` | `devdesk-adapters` |
| `git` | `Arc<CliGit>` | `devdesk-engineering-adapters` |
| `tests` | `Arc<CommandTests>` | `devdesk-engineering-adapters` |
| `pull_requests` | `Some(Arc<GitHubPullRequests>)` | `devdesk-engineering-adapters` |

> **历史迁移提示**：`execution_adapters` 曾位于 `devdesk-adapters`，现已迁至本 Crate，以确保通用内核与通用适配器不包含任何工程专属依赖或词汇。

入口：[src/lib.rs](../../../crates/engineering-adapters/src/lib.rs) · 全量文件索引：[files.md](files.md) · 扩展元数据：[devdesk-engineering](../devdesk-engineering/overview.md)。
