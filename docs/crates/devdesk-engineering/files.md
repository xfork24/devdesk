# `devdesk-engineering` 文件索引

返回 [engineering 概览](overview.md)。本表列出 `crates/engineering` 的源码文件与职责，由 `python3 scripts/check/check-docs.py --write` 维护。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/engineering/Cargo.toml) | Crate 清单（依赖 `devdesk-domain`、`devdesk-core`，无异步运行时） |
| [build.rs](../../../crates/engineering/build.rs) | `main` 通过[共用构建代码](../../../scripts/rust/catalog_build.rs)生成 `ENGINEERING_FILES` |
| [src/delivery_recovery/mod.rs](../../../crates/engineering/src/delivery_recovery/mod.rs) | Recovery and receipt reuse for engineering delivery operations. |
| [src/delivery_recovery/publication_retry.rs](../../../crates/engineering/src/delivery_recovery/publication_retry.rs) | Explicit retries may adopt an already completed publication from their own exact lineage. Old cancellation and physical operation identities stay intact. |
| [src/delivery_recovery/recovery.rs](../../../crates/engineering/src/delivery_recovery/recovery.rs) | Recovery of frozen delivery actions under a new reconciliation authorization. |
| [src/extension/ports.rs](../../../crates/engineering/src/extension/ports.rs) | Software-engineering L1 execution ports (`Git`, `Tests`, `PullRequests`) and per-engine typed service bundle attached to `devdesk_core::Engine` / `ExecutionAdapters`. |
| [src/extension/runtime_support.rs](../../../crates/engineering/src/extension/runtime_support.rs) | Shared imports and zero-cost `Engine`/`WorkflowCommit` wrappers for the software-engineering L1 engine extension. |
| [src/lib.rs](../../../crates/engineering/src/lib.rs) | [engineering 概览](overview.md)（`ENGINEERING_GIT`、`ENGINEERING_TESTS`、`register()`、`git_connection()`） |
| [src/platform/delivery/migration.rs](../../../crates/engineering/src/platform/delivery/migration.rs) | Human-requested transport migration keeps the logical work and its source evidence, while replacing the publication and every downstream decision. |
| [src/platform/delivery/mod.rs](../../../crates/engineering/src/platform/delivery/mod.rs) | Frozen source publication, PR preparation, observed merge and local sync. Every physical stage retains its own grant and raw observation. |
| [src/platform/delivery/projection.rs](../../../crates/engineering/src/platform/delivery/projection.rs) | The source work retains validation materials. Only its reviewed code projection is published as a mainline PR, after all source gates have passed. |
| [src/platform/platform_cleanup.rs](../../../crates/engineering/src/platform/platform_cleanup.rs) | Test disposal has its own once-only grant. Missing acknowledgements use read-only inspection and never trigger another cleanup operation. |
| [src/platform/platform_plan.rs](../../../crates/engineering/src/platform/platform_plan.rs) | Engineering platform tool planning, execution, reconciliation, validation, admission, unapplied-error verification, and controller recovery guidance. |
| [src/platform/platform_publish.rs](../../../crates/engineering/src/platform/platform_publish.rs) | Each remote write has one durable grant. PR polling is read only; publishing a candidate never advances or merges the remote target branch. |
| [src/platform/remote_ci.rs](../../../crates/engineering/src/platform/remote_ci.rs) | What a reading of remote CI says about the merge candidate of a delivery. |
| [src/prompt_contribution.rs](../../../crates/engineering/src/prompt_contribution.rs) | Engineering-owned prompt text: workspace hygiene, test execution and private-rebase recovery instructions. The kernel only names the prompt slot. |
| [src/repository/mod.rs](../../../crates/engineering/src/repository/mod.rs) | Repository registrations and managed worktrees are engineering objects, not runtime installations. |
| [src/repository/prepared.rs](../../../crates/engineering/src/repository/prepared.rs) | The repository a delegating run prepared, and the project that delivers into it. |
| [src/repository/provisioning.rs](../../../crates/engineering/src/repository/provisioning.rs) | User-selected repository preparation; independent of any registered workspace. |
| [src/repository/repository_ledger.rs](../../../crates/engineering/src/repository/repository_ledger.rs) | Engineering facts stored in the platform's extension ledger. |
| [src/repository/repository_runtime.rs](../../../crates/engineering/src/repository/repository_runtime.rs) | Repository effects receive a once-only native grant. Their literal raw observations survive conflicts with the original admission versions. |
| [src/rpc_contracts.json](../../../crates/engineering/src/rpc_contracts.json) | src/rpc_contracts.json |
| [src/testing/candidate_test_evidence.rs](../../../crates/engineering/src/testing/candidate_test_evidence.rs) | Read-only evidence for the advisory step already declared by a delivery plan. |
| [src/testing/mod.rs](../../../crates/engineering/src/testing/mod.rs) | Frozen test commands are explicit engineering input, independent of a model's success claim. |
| [src/testing/named_tests.rs](../../../crates/engineering/src/testing/named_tests.rs) | 受管回归逐条执行了哪些用例。名称取自运行器自己的逐条输出，受托方不能另行填写。 |
| [src/testing/regression.rs](../../../crates/engineering/src/testing/regression.rs) | What a project regression was judged on, and when one execution may answer two requests. |
| [src/testing/regression_pair_cases.json](../../../crates/engineering/src/testing/regression_pair_cases.json) | src/testing/regression_pair_cases.json |
| [src/testing/report.rs](../../../crates/engineering/src/testing/report.rs) | Trusted interpretation of the engineering.tests/1 receipt. |
| [src/workspace/trial_workspaces.rs](../../../crates/engineering/src/workspace/trial_workspaces.rs) | A bounded role evaluation borrows a task's original commit, never its writable checkout. |
| [src/workspace/workspace_continuation.rs](../../../crates/engineering/src/workspace/workspace_continuation.rs) | Preserve quiescent, uncommitted work between Turns of the same execution. |
| [src/workspace/workspace_views.rs](../../../crates/engineering/src/workspace/workspace_views.rs) | Discussion and formal workflow workspace-view freezing for `engineering.git/1`. |

<!-- crate-files:end -->
