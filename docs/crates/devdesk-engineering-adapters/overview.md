# `devdesk-engineering-adapters`：工程执行适配器与装配工厂

`devdesk-engineering-adapters` 是 L1 工程执行适配器（分层秩 4）。它实现 `devdesk-engineering` 定义的端口，复用通用适配器的进程、容器、存储和凭据基础设施，在 Host 中执行 CLI Git、GitHub PR 和隔离 Docker 测试。 [编译依赖](../../../crates/engineering-adapters/Cargo.toml) · [工程端口](../../../crates/engineering/src/ports.rs)

## 专题阅读地图

| 专题 | 覆盖模块与核心内容 |
|---|---|
| [Git、工作树与 GitHub 交付](git-and-github.md) | `git.rs`、`git_diff.rs`、`git_delivery_projection.rs`、`git_test_configuration.rs`、`git_workspace_continuation.rs`、`github.rs`、`github_auth.rs`、`github_delivery.rs` |
| [受管 Docker 测试执行器（`src/tests.rs`）](test-runner.md) | **生产代码** `src/tests.rs`（`CommandTests` 实现 `ports::Tests`）、无凭据容器隔离、轮询/停止/清理/核对语义 |

## 扩展注册与 `execution_adapters(root)` 工厂（[src/lib.rs](../../../crates/engineering-adapters/src/lib.rs)）

### 1. `register()`（进程级幂等注册）

注册通过 `OnceLock` 保证进程内幂等。

1. 调用 `devdesk_engineering::register()` 登记工程扩展组、配置包、RPC 和运行编排，再注册 `EngineeringPlatformExtension`。
2. 注册 `engineering.git.head` 和 `engineering.git.snapshot` 的 `CoreInputProvider`。快照提供者校验 `GitSnapshotSelection`，再调用 Git 适配器读取声明范围。
3. 将 `CliGitWorkspaceViewProvider` 注册为 `WorkspaceLeaseProvider`，提供固定修订的工作区、隔离 rebase 材料及搬迁后的工作树修复。
4. 登记项目 v64 的工程数据迁移与历史适配。 [注册实现](../../../crates/engineering-adapters/src/lib.rs#L382)

### 2. `execution_adapters(root: &Path) -> Result<ports::ExecutionAdapters>`

Host 启用 `builtin-engineering` 时使用该工厂。它构造通用的 `ExecutionAdapters`，将 `EngineeringServices` 注入 `extension_services`，实际外部调用发生在执行阶段。 [Host 装配](../../../crates/host/src/workspace/projects.rs#L69) · [工厂实现](../../../crates/engineering-adapters/src/lib.rs#L401)

| 装配位置 | 具体实现 | 来源 Crate |
|---|---|---|
| `ExecutionAdapters.harness` | `RoutingHarness` | `devdesk-adapters` |
| `EngineeringServices.git` | `CliGit` | `devdesk-engineering-adapters` |
| `EngineeringServices.tests` | `CommandTests` | `devdesk-engineering-adapters` |
| `EngineeringServices.pull_requests` | `GitHubPullRequests` | `devdesk-engineering-adapters` |

入口：[src/lib.rs](../../../crates/engineering-adapters/src/lib.rs) · 全量文件索引：[files.md](files.md) · 扩展元数据：[devdesk-engineering](../devdesk-engineering/overview.md)。
