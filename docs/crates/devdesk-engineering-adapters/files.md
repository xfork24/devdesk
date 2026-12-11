# `devdesk-engineering-adapters` 文件索引

返回 [engineering-adapters 概览](overview.md)。本表列出 `crates/engineering-adapters` 的全部源码与测试文件，由 `python3 scripts/check/check-docs.py --write` 维护。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/engineering-adapters/Cargo.toml) | Crate 清单（依赖 `domain`/`core`/`engineering`/`adapters`，含 `test-fixtures` feature） |
| [src/git.rs](../../../crates/engineering-adapters/src/git.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（`CliGit`、工作树快照、候选与推进） |
| [src/git_delivery_projection.rs](../../../crates/engineering-adapters/src/git_delivery_projection.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（不改动源分支与主线的纯代码投影提交） |
| [src/git_diff.rs](../../../crates/engineering-adapters/src/git_diff.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（有界已提交对象 diff 对比） |
| [src/git_test_configuration.rs](../../../crates/engineering-adapters/src/git_test_configuration.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（从固定主线快照读取有界 manifest，不执行脚本） |
| [src/git_workspace_continuation.rs](../../../crates/engineering-adapters/src/git_workspace_continuation.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（同执行工作区静止现场续跑与 checkpoint 交接） |
| [src/github.rs](../../../crates/engineering-adapters/src/github.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（`GitHubPullRequests` 实现 `ports::PullRequests`） |
| [src/github_auth.rs](../../../crates/engineering-adapters/src/github_auth.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（GitHub 凭据检查与脱敏命令准备） |
| [src/github_delivery.rs](../../../crates/engineering-adapters/src/github_delivery.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（远端分支保护观察、CAS 推送与 marker PR 门禁） |
| [src/github_publication.rs](../../../crates/engineering-adapters/src/github_publication.rs) | Rule and actor verification for remote GitHub publication writes. |
| [src/lib.rs](../../../crates/engineering-adapters/src/lib.rs) | [engineering-adapters 概览](overview.md)（`register()`、`execution_adapters(root)` 与扩展提供者注册） |
| [src/storage_migration.rs](../../../crates/engineering-adapters/src/storage_migration.rs) | The v64 engineering rows and the v65 engineering extension use the same domain types. Keep the legacy encodings at this boundary. |
| [src/tests.rs](../../../crates/engineering-adapters/src/tests.rs) | [受管 Docker 测试执行器（`src/tests.rs`）](test-runner.md)（**生产代码** `CommandTests` 实现 `ports::Tests`） |
| [tests/command_tests.rs](../../../crates/engineering-adapters/tests/command_tests.rs) | [受管 Docker 测试执行器（`src/tests.rs`）](test-runner.md)（`CommandTests` 集成测试） |
| [tests/configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs) | [受管 Docker 测试执行器（`src/tests.rs`）](test-runner.md)（扩展组准入与配置工作流集成测试） |
| [tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（本地 `CliGit` + `CommandTests` 端到端交付验收） |
| [tests/git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（Git 工作树、快照与 checkpoint 回归测试） |
| [tests/github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（PR marker 断线恢复集成测试） |
| [tests/project_test_configuration.rs](../../../crates/engineering-adapters/tests/project_test_configuration.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（主线快照测试发现集成测试） |

<!-- crate-files:end -->
