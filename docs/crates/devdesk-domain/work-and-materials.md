# 工作归属、产物与工程契约

本专题涵盖核心工程状态容器、材料归属、产物封存、交付定义、规范内容检查，以及面向扩展端口的仓库与测试数据契约。

## 核心对象与材料归属（[lib.rs](../../../crates/domain/src/lib.rs)）

- **`MaterialOwner`**：当前仅包含两个变体：`Global`（数据集全局范围）与 `Project { id: Id }`（单项目范围），通过 `material_owner(project: Option<&str>)` 构造。不再存在 `Feature` 或 `Task` 变体；具体领域工作项的归属通过领域实体 ID 与项目 ID 表达。
- **`GLOBAL_DISCUSSION_NAMESPACE`**：固定 UUID（`00000000-0000-4000-8000-000000000000`），作为数据集级全局讨论的隔离执行命名空间，绝不对应任何 `Project` 行。
- **`Project`**：持有 `id`、`title`、`workspace`、`workspace_definition`、`connection: Option<Value>`（领域包项目连接处理器返回的不透明连接载荷，内核原样保存、由对应扩展解析）、`execution_mode`、`concurrency` 与 `revision`。
- **`EngineeringState`**：项目/讨论级的通用状态集合，包含 `projects`、`documents`、`sessions`、`contexts`、`snapshots`、`heads`、`artifacts`、`events`、`turns`、`conversation_events`、`interactions`、`proposals`、`executions`、`governance`、`orchestration_wakeups`、`orchestration_leases`、`repository_operations`、`repository_worktrees` 等（**不含** `features` 或 `tasks` 字段）。同时提供 `agent_identity` 沿修订链追溯不可变 Agent 身份，以及 `valid_dag` 校验 DAG 无环。
- **`Error` 与 `ExecutionFailureDisposition`**：结构化错误携带 `code`、`message`、调用点 `location`、`context` 链与可选 `execution_failure`。`Error::retryable_conflict()` 仅当错误码为 `revision_conflict` / `storage_busy` 且未发生或确认为 `NotApplied` 时返回 `true`，阻断对 `Unknown` / `Applied` 副作用的盲目重试。
- **`Origin`**：仅允许 `Human` 与 `External`，拒绝历史上已退役的模拟来源。

## 产物封存（[artifact.rs](../../../crates/domain/src/artifact.rs)）

`Artifact` 保存产物元数据（`id`、`project_id`、`relative_path`、`sha256`、`media_type`、`origin`）。`ArtifactSeal` 将“确定身份与摘要”的纯计算与“安全落盘”的 I/O 分离：

1. 纯领域层通过 `ArtifactSeal::prepare` 基于确定的身份、路径与字节内容计算 SHA-256 与封存元数据；
2. `devdesk-core` 在 SQLite 事务外通过 `ArtifactStore` 端口落盘并校验摘要；
3. 落盘确认后再在短事务内提交引用该 `Artifact` 的 `workflow_output` 或 `Snapshot`。

## 交付契约与结构检查

| 模块 | 关键类型与职责 |
|---|---|
| [deliverable.rs](../../../crates/domain/src/deliverable.rs) | `DeliveryTypeDefinition` 描述交付物结构约束与媒体/Schema 要求；`DeliveryProducer` 声明允许产出该交付物的来源类别（如 Agent、平台工具、子工作流），防止任意来源冒充可信交付 |
| [spec_checks.rs](../../../crates/domain/src/spec_checks.rs) | 结构化内容核查报告与依据模型，把评审结论绑定到明确的输入引用、要求条目与证据，避免空泛的“全部通过”声明绕过接纳门禁 |

## 仓库与测试数据契约

尽管具体 Git/GitHub/Docker 执行逻辑位于 `devdesk-engineering-adapters`，内核端口（`ports::Git`、`ports::Tests`、`ports::PullRequests`）所需的领域中立数据结构定义在本包中：

- **[repository.rs](../../../crates/domain/src/repository.rs)**：定义 `RepositoryContext`、`RepositoryOperation`、`RepositoryWorktree`、`RepositoryReceipt`、`WorkspaceSlotKind`、`ChangeRequestParams`、`ChangeRequestCreation`、`ChangeRequestReceipt`、`DeliveryRebaseInput` 等，把仓库登记、受管工作副本与交付变更请求表达为显式不可变数据对象（而非运行环境安装）。
- **[testing.rs](../../../crates/domain/src/testing.rs)**：定义 `TestRunner`、`VerificationDiscovery`、冻结测试命令与测试报告结构。测试命令作为显式输入被冻结在执行计划中，结果必须来自真实测试执行器，独立于模型文本声称。

相关验证：本包内联测试（`cargo test -p devdesk-domain`）、[schema_contracts.rs](../../../crates/adapters/tests/schema_contracts.rs) 与 [delivery_acceptance.rs](../../../crates/engineering-adapters/tests/delivery_acceptance.rs)。
