# `devdesk-engineering` 工程扩展规则与编排

`devdesk-engineering` 是 L1 工程应用层（分层秩 3）。它向 L0 注册扩展组、工具语义、工程 RPC 和出厂目录，并负责仓库操作计划、测试配置、回执校验、重试和恢复。工程规则通过本 crate 的 `Git`、`Tests`、`PullRequests` 端口委托物理操作，由 `devdesk-engineering-adapters` 提供生产实现。L0 提供通用的权限、状态提交和扩展账本。 [工程端口](../../../crates/engineering/src/extension/ports.rs) · [工程执行适配器](../devdesk-engineering-adapters/overview.md)

## 两组内置工程扩展

[src/lib.rs](../../../crates/engineering/src/lib.rs) 导出两个扩展组常量与对应描述符构造函数。扩展的身份、输入、Hook 与资源来自 [engineering-git/extension.json](../../../kernel/engineering-git/extension.json) 和 [engineering-tests/extension.json](../../../kernel/engineering-tests/extension.json)，处理器语义来自代码中的 `HANDLERS`：

### 1. `ENGINEERING_GIT = "engineering.git/1"`（`git_extension()`）

- **12 个平台处理器及 `ToolSemantics`**（定义于 [platform_plan.rs](../../../crates/engineering/src/platform/platform_plan.rs) 的 `HANDLERS`）：

| Handler | 关键 `ToolSemantics` 与 `ReconciliationKind` |
|---|---|
| `github.repository.prepare` | `requires_network: true` |
| `workspace.current` | 纯读取（`HandlerContract::pure`） |
| `workspace.snapshot` | `produces_workspace_snapshot: true` |
| `workspace.checkpoint` | `produces_workspace_snapshot: true`、`preserves_workspace_continuation: true` |
| `workspace.target` | `ToolSemantics::standard()` |
| `git.source.publish` | `reconciliation: ReconciliationKind::StatePublication` |
| `git.delivery.open` | `reconciliation: ReconciliationKind::DeliveryStart` |
| `git.delivery.checks` | `requires_network: true`，只读，轮询到作业结束 |
| `git.delivery.merge` | `reconciliation: ReconciliationKind::DeliveryFinalize` |
| `git.candidate` | 默认语义，内部工具，不向 Agent 开放 |
| `git.advance` | 默认语义，内部工具，不向 Agent 开放 |
| `git.publish` | 内部工具，`requires_network: true`、`reconciliation: ReconciliationKind::RemotePublish` |

- **内核输入（`core_inputs`）**：`engineering.git.head`、`engineering.git.snapshot`（其中 `engineering.git.snapshot` 登记在 `core_input_selections`，支持领域包声明受控快照筛选规则）。
- **扩展 Hook（`hooks`）**：`worktree_branch`、`pull_request_creation`（供软件研发等领域包绑定分支命名与 PR 描述策略）。
- **受保护工作区路径（`protected_workspace_paths`）**：`[".git"]`。仅当项目所属领域包在 manifest 中声明依赖 `engineering.git/1` 时，`.git` 才会被加入受保护路径集合；不依赖该扩展的领域（如来件登记）不受 `.git` 约束。

### 2. `ENGINEERING_TESTS = "engineering.tests/1"`（`tests_extension()`）

- **2 个平台处理器及 `ToolSemantics`**：

| Handler | 关键 `ToolSemantics` |
|---|---|
| `tests.run` | `read_only_agent_call: true`、`requires_runtime_lease: true`、`emits_verification_report: true`、`supports_independent_check_authoring: true` |
| `tests.project` | `reports_external_verification_failure: true`、`optional_when_input_field_null: Some(("test_configuration", "regression"))`（项目未配置回归测试条目时跳过） |

- **扩展 Hook（`hooks`）**：`test_discovery`（声明需要内核输入 `core: Some("engineering.git.snapshot")`）。
- **扩展资源集合（`resources`）**：`reporters`（各测试框架报告器脚本）、`authoring_guidance`（独立 Red 测试自检说明）。
- **工作流提供输入（`provided_inputs`）**：`test_configuration` 的提供者键为 `verification_configuration`，由工程扩展解析项目的测试配置。

## 注册与连接解析入口

- **`descriptors()`**：返回 `[git_extension(), tests_extension()]`。
- **`register()`**：由工程适配器在装配时调用，幂等登记两组描述符、工程 RPC、配置包及 `EngineeringEngineExtension`。配置包来自本 crate 编译嵌入的 `kernel/engineering/`。 [构建脚本](../../../crates/engineering/build.rs) · [注册入口](../../../crates/engineering/src/lib.rs)
- **`git_connection(connection: &Value)`**：解析领域包写入 `Project.connection` 的不透明 JSON，提取非空的 `(repository, mainline)` 并校验交付分支命名空间；缺少任一字段返回 `domain_contract` 错误。

## 工程操作实现入口

| 行为 | 源码 |
|---|---|
| 仓库连接、同步、工作副本和异步意图 | [repository_runtime.rs](../../../crates/engineering/src/repository/repository_runtime.rs) · [repository_ledger.rs](../../../crates/engineering/src/repository/repository_ledger.rs) |
| 工具计划、执行委托及回执核对 | [platform_plan.rs](../../../crates/engineering/src/platform/platform_plan.rs) · [platform/delivery/mod.rs](../../../crates/engineering/src/platform/delivery/mod.rs) |
| 工作区视图、续跑与改进试验的工作区 | [workspace_views.rs](../../../crates/engineering/src/workspace/workspace_views.rs) · [workspace_continuation.rs](../../../crates/engineering/src/workspace/workspace_continuation.rs) · [trial_workspaces.rs](../../../crates/engineering/src/workspace/trial_workspaces.rs) |
| 提示词贡献 | [prompt_contribution.rs](../../../crates/engineering/src/prompt_contribution.rs) |
| 测试配置、候选回归证据、交付与工作区恢复 | [testing/mod.rs](../../../crates/engineering/src/testing/mod.rs) · [candidate_test_evidence.rs](../../../crates/engineering/src/testing/candidate_test_evidence.rs) · [delivery_recovery/recovery.rs](../../../crates/engineering/src/delivery_recovery/recovery.rs) |

## 测试与边界

[src/lib.rs](../../../crates/engineering/src/lib.rs) 内联单元测试验证：
1. 未注册扩展前 `PlatformRegistry::kernel_only()` 不认识 `git.publish` / `tests.run`；
2. 注册后仅在启用 `engineering.git/1` 时才把 `.git` 加入 `protected_workspace_paths`；
3. 重复调用 `register()` 保持幂等。

配套出厂工具定义位于 `kernel/engineering/`（见 [Kernel 文档](../../kernel/README.md)），外部执行实现见 [devdesk-engineering-adapters](../devdesk-engineering-adapters/overview.md)。全量文件清单见 [files.md](files.md)。
