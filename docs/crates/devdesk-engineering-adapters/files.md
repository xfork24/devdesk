# `devdesk-engineering-adapters` 文件索引

返回 [engineering-adapters 概览](overview.md)。本表列出 `crates/engineering-adapters` 的全部源码与测试文件，由 `python3 scripts/check/check-docs.py --write` 维护。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/engineering-adapters/Cargo.toml) | Crate 清单（依赖 `domain`/`core`/`engineering`/`adapters`，含 `builtin-engineering` 与 `test-fixtures` feature） |
| [src/environment.rs](../../../crates/engineering-adapters/src/environment.rs) | What this extension tells an Agent about its container: whether version control works there, and how a local test run differs from the managed one. |
| [src/execution/command_tests.rs](../../../crates/engineering-adapters/src/execution/command_tests.rs) | Credential-free, fixed-revision tests in owned Docker containers. Never infer test success from LLM output. |
| [src/git/delivery_projection/package_source.rs](../../../crates/engineering-adapters/src/git/delivery_projection/package_source.rs) | Attach the SDK's source helpers to the candidate before its regression and review. Operate on Git objects only. Never run code from the repository. |
| [src/git/delivery_projection.rs](../../../crates/engineering-adapters/src/git/delivery_projection.rs) | Construct a code-only commit without checking out, editing, or advancing the source Feature, its Tasks, or main. No remote effect happens here. |
| [src/git/diff.rs](../../../crates/engineering-adapters/src/git/diff.rs) | Compare committed Git objects. |
| [src/git/export.rs](../../../crates/engineering-adapters/src/git/export.rs) | Read an exact tree with bounded Git processes and publish only a verified workspace. |
| [src/git/mod.rs](../../../crates/engineering-adapters/src/git/mod.rs) | Coordinator-only Git operations. Candidate and advance identities survive lost DB receipts. |
| [src/git/retry_workspace.rs](../../../crates/engineering-adapters/src/git/retry_workspace.rs) | Only registered, private execution slots can be rotated. Keep the old worktree (including its index, ignored and untracked files) as an archive. The workflow input continues to refer to the same immutable slot. |
| [src/git/test_configuration.rs](../../../crates/engineering-adapters/src/git/test_configuration.rs) | Read bounded, tracked manifests from the selected mainline. Never execute project scripts here. |
| [src/git/workspace_continuation.rs](../../../crates/engineering-adapters/src/git/workspace_continuation.rs) | A native writer may continue only the exact quiescent work recorded by the kernel for that execution, frozen input and permission scope. A stopped author needs a kernel-verified checkpoint to hand its work to a successor. |
| [src/github/actions.rs](../../../crates/engineering-adapters/src/github/actions.rs) | The SDK owns this workflow. Commit statuses (including our own regression status) and successful checks from other workflows cannot satisfy it. |
| [src/github/auth.rs](../../../crates/engineering-adapters/src/github/auth.rs) | `SavedCredential`、`GitHubAuthStatus`、`CheckedAuth` |
| [src/github/candidate.rs](../../../crates/engineering-adapters/src/github/candidate.rs) | 只读核对候选提交、双亲与已测目录树，外部交付和回执核对仍由交付客户端执行。 |
| [src/github/checks.rs](../../../crates/engineering-adapters/src/github/checks.rs) | Every workflow GitHub Actions ran for one pushed commit, as evidence for the people and agents who judge the delivery. It decides nothing: a failed run is a complete receipt. |
| [src/github/checks_tests.rs](../../../crates/engineering-adapters/src/github/checks_tests.rs) | Recorded responses of GitHub Actions (`tests/fixtures/github-actions`): a commit whose workflows all passed, one with failures, and one with a workflow that was started three times. A run in progress and a foreign commit are the same recordings with that one field changed. |
| [src/github/delivery.rs](../../../crates/engineering-adapters/src/github/delivery.rs) | PR publication observes existing repository rules without installing policy. Unprotected targets use an exact remote CAS; protected targets use PR gates. |
| [src/github/mod.rs](../../../crates/engineering-adapters/src/github/mod.rs) | GitHub PR publication and observed merges; existing rules are never changed or bypassed. |
| [src/github/preflight.rs](../../../crates/engineering-adapters/src/github/preflight.rs) | Read-only checks of the GitHub side before a request is accepted. They ask the questions `repositories::prepare` asks later, so a request that would stop there is refused with a reason while nothing has been started yet. |
| [src/github/publication.rs](../../../crates/engineering-adapters/src/github/publication.rs) | Rule and actor verification for remote GitHub publication writes. |
| [src/github/repositories.rs](../../../crates/engineering-adapters/src/github/repositories.rs) | Host-credential repository creation with durable intent and replay receipts. |
| [src/handoff.rs](../../../crates/engineering-adapters/src/handoff.rs) | Verify terminal delivery provenance before exporting a clean tree for the SDK. |
| [src/lib.rs](../../../crates/engineering-adapters/src/lib.rs) | [engineering-adapters 概览](overview.md)（`register()`、`execution_adapters(root)` 与扩展提供者注册） |
| [src/preflight.rs](../../../crates/engineering-adapters/src/preflight.rs) | The engineering part of the pre-flight a Host runs before it accepts a request. The Host calls it once per project that will take part, with that project's store, and adds the returned rows to its own. |
| [src/storage/migration.rs](../../../crates/engineering-adapters/src/storage/migration.rs) | The v64 engineering rows and the v65 engineering extension use the same domain types. Keep the legacy encodings at this boundary. |
| [tests/command_tests.rs](../../../crates/engineering-adapters/tests/command_tests.rs) | [受管 Docker 测试执行器](test-runner.md)（`CommandTests` 集成测试） |
| [tests/configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs) | [受管 Docker 测试执行器](test-runner.md)（扩展组准入与配置工作流集成测试） |
| [tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（本地 `CliGit` + `CommandTests` 端到端交付验收） |
| [tests/external_tool_workflow.rs](../../../crates/engineering-adapters/tests/external_tool_workflow.rs) | A workflow step runs a tool published by a signed out-of-process L1 extension: signature check, handshake, tool records from the manifest, project gating, the real child process, and the receipt the engine seals. Nothing in core or the Host knows this extension. |
| [tests/git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（Git 工作树、快照与 checkpoint 回归测试） |
| [tests/github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（PR marker 断线恢复集成测试） |
| [tests/project_test_configuration.rs](../../../crates/engineering-adapters/tests/project_test_configuration.rs) | [Git、工作树与 GitHub 交付](git-and-github.md)（主线快照测试发现集成测试） |
| [tests/published_head.rs](../../../crates/engineering-adapters/tests/published_head.rs) | The read-only core of cross-root reuse: is a merged revision still on the remote mainline? |
| [tests/support/git_daemon.rs](../../../crates/engineering-adapters/tests/support/git_daemon.rs) | A loopback Git server for tests that need a `git://` remote; it stops when dropped. |
| [tests/support/manual_retry.rs](../../../crates/engineering-adapters/tests/support/manual_retry.rs) | Isolated Host recovery tests. No provider or running project is used. |
| [tests/support/remote_checks.rs](../../../crates/engineering-adapters/tests/support/remote_checks.rs) | The step that reads remote CI waits for it, says what it waits for, and continues by itself. |
| [tests/support/review_matrix.rs](../../../crates/engineering-adapters/tests/support/review_matrix.rs) | The table a review and a test design share: one row for every acceptance item, one cell for every kind of input. The self-check and the submission refuse the same gaps. |
| [tests/support/revision_exports.rs](../../../crates/engineering-adapters/tests/support/revision_exports.rs) | D03/D04/D12. No remote access, private disposable project, exact local Git objects. |
| [tests/support/rework_from_review.rs](../../../crates/engineering-adapters/tests/support/rework_from_review.rs) | What a rejected code review sends back, on a real Git worktree: only the implementation, or the tests first. Each version is judged by what its source actually contains. |
| [tests/support/staged_publication_contention.rs](../../../crates/engineering-adapters/tests/support/staged_publication_contention.rs) | Resume a real staged engineering action; only the remote Git port is substituted. |
| [tests/support/workspace_waits.rs](../../../crates/engineering-adapters/tests/support/workspace_waits.rs) | A step waits for a working copy only while the platform is still making it. |

<!-- crate-files:end -->
