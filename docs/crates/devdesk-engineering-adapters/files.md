# `devdesk-engineering-adapters` 文件索引

本文件列出 `crates/engineering-adapters` 的源码文件与职责，由 `python3 scripts/check/check-docs.py --write` 维护。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/engineering-adapters/Cargo.toml) | Cargo.toml |
| [src/git.rs](../../../crates/engineering-adapters/src/git.rs) | Coordinator-only Git operations. Candidate and advance identities survive lost DB receipts. |
| [src/git_delivery_projection.rs](../../../crates/engineering-adapters/src/git_delivery_projection.rs) | Construct a code-only commit without checking out, editing, or advancing the source Feature, its Tasks, or main. No remote effect happens here. |
| [src/git_diff.rs](../../../crates/engineering-adapters/src/git_diff.rs) | Compare committed Git objects, bounding patch expansion before reading blobs. Large objects remain addressable by their exact names and object identities. |
| [src/git_test_configuration.rs](../../../crates/engineering-adapters/src/git_test_configuration.rs) | Read bounded, tracked manifests from the selected mainline. Never execute project scripts here. |
| [src/git_workspace_continuation.rs](../../../crates/engineering-adapters/src/git_workspace_continuation.rs) | A native writer may continue only the exact quiescent work recorded by the kernel for that same Session, execution, frozen input and permission scope. |
| [src/github.rs](../../../crates/engineering-adapters/src/github.rs) | GitHub PR publication and observed merges; existing rules are never changed or bypassed. |
| [src/github_auth.rs](../../../crates/engineering-adapters/src/github_auth.rs) | `SavedCredential`、`GitHubAuthStatus`、`prepare_command` |
| [src/github_delivery.rs](../../../crates/engineering-adapters/src/github_delivery.rs) | PR publication observes existing repository rules without installing policy. Unprotected targets use an exact remote CAS; protected targets use PR gates. |
| [src/lib.rs](../../../crates/engineering-adapters/src/lib.rs) | External execution adapters for the built-in engineering extension modules (`engineering.git/1` and `engineering.tests/1`): CLI Git, GitHub Pull Requests, and Dockerized command test runners (P4 / M-3). |
| [src/tests.rs](../../../crates/engineering-adapters/src/tests.rs) | Credential-free, fixed-revision tests in owned Docker containers. Never infer test success from LLM output. |
| [tests/command_tests.rs](../../../crates/engineering-adapters/tests/command_tests.rs) | `git`、`git_fixture`、`fixture` |
| [tests/configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs) | `engine`、`command`、`publish` |
| [tests/delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs) | Explicit local acceptance using the production Git and Docker test adapters. No model, credentials, remote repository, or user dataset is used. |
| [tests/git_resources.rs](../../../crates/engineering-adapters/tests/git_resources.rs) | `git`、`snapshot_worktree_fixture`、`checkpoint_creates_missing_commonjs_exports_without_replacing_existing_interfaces` |
| [tests/github_resources.rs](../../../crates/engineering-adapters/tests/github_resources.rs) | `lost_pr_receipt_is_recovered_by_the_original_marker_without_creating_a_second_pr` |
| [tests/project_test_configuration.rs](../../../crates/engineering-adapters/tests/project_test_configuration.rs) | `SOFTWARE_DOMAIN_FIXTURE`、`git`、`repository_fixture` |

<!-- crate-files:end -->
