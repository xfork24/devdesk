# 工作归属、产物与交付契约

本专题涵盖核心状态容器、材料归属、产物封存、交付定义与规范内容检查，并说明仓库与测试数据契约为何不在本 crate。

## 核心对象与材料归属（[records/mod.rs](../../../crates/domain/src/records/mod.rs)）

- **`MaterialOwner`**：当前仅包含两个变体：`Global`（数据集全局范围）与 `Project { id: Id }`（单项目范围），通过 `material_owner(project: Option<&str>)` 构造。不再存在 `Feature` 或 `Task` 变体；具体领域工作项的归属通过领域实体 ID 与项目 ID 表达。
- **`GLOBAL_DISCUSSION_NAMESPACE`**：固定 UUID（`00000000-0000-4000-8000-000000000000`），作为数据集级全局讨论的隔离执行命名空间，绝不对应任何 `Project` 行。
- **`Project`**：持有 `id`、`title`、`workspace`、`workspace_definition`、`connection: Option<Value>`（领域包项目连接处理器返回的不透明连接载荷，内核原样保存、由对应扩展解析）、`execution_mode`、`concurrency` 与 `revision`。
- **`ProjectState`**：项目与讨论的通用状态集合，包含 `projects`、`documents`、`sessions`、`contexts`、`snapshots`、`artifacts`、`events`、`turns`、`conversation_events`、`interactions`、`proposals`、`executions`、`governance`、`orchestration_wakeups` 和 `orchestration_leases`。Feature、Task、仓库操作等领域数据由对应领域对象或扩展持有。`extension_tables: BTreeMap<String, Vec<Value>>` 为 L1 提供通用扩展行集合。`agent_identity` 沿修订链追溯 Agent 身份，DAG 校验入口 `valid_dag` 仍由 [lib.rs](../../../crates/domain/src/lib.rs) 提供。
- **`Origin`**：仅允许 `Human` 与 `External`，拒绝历史上已退役的模拟来源。

## 错误与失败处置（[error/mod.rs](../../../crates/domain/src/error/mod.rs)）

`Error` 携带错误码、消息、调用点、上下文和可选的 `ExecutionFailureDisposition`。`retryable_conflict()` 只在错误码为 `revision_conflict` 或 `storage_busy`，且副作用无记录或确认为 `NotApplied` 时返回 `true`。失败处置的枚举和语义位于 [workflow/workflow_failure.rs](../../../crates/domain/src/workflow/workflow_failure.rs)。

## 产物封存（[artifact.rs](../../../crates/domain/src/delivery/artifact.rs)）

`Artifact` 保存产物元数据（`id`、`project_id`、`relative_path`、`sha256`、`media_type`、`origin`）。`ArtifactSeal` 将“确定身份与摘要”的纯计算与“安全落盘”的 I/O 分离：

1. 纯领域层通过 `ArtifactSeal::prepare` 基于确定的身份、路径与字节内容计算 SHA-256 与封存元数据；
2. `devdesk-core` 在 SQLite 事务外通过 `ArtifactStore` 端口落盘并校验摘要；
3. 落盘确认后再在短事务内提交引用该 `Artifact` 的 `workflow_output` 或 `Snapshot`。

## 交付契约与结构检查

| 模块 | 关键类型与职责 |
|---|---|
| [deliverable.rs](../../../crates/domain/src/delivery/deliverable.rs) | `DeliveryTypeDefinition` 描述交付物结构约束与媒体/Schema 要求；`DeliveryProducer` 声明允许产出该交付物的来源类别（如 Agent、平台工具、子工作流），防止任意来源冒充可信交付 |
| [spec_checks.rs](../../../crates/domain/src/delivery/spec_checks.rs) | 结构化内容核查报告与依据模型，把评审结论绑定到明确的输入引用、要求条目与证据，避免空泛的“全部通过”声明绕过接纳门禁 |

## 扩展数据契约的隔离边界

仓库与测试数据契约（`RepositoryContext`、`RepositoryOperation`、`RepositoryWorktree`、`TestRunner`、`VerificationRecipe`、`ChangeRequestParams` 等）已全部迁出 `devdesk-domain`，归属到可选的软件工程 L1 扩展 crate（[crates/engineering/src/repository/mod.rs](../../../crates/engineering/src/repository/mod.rs) 与 [crates/engineering/src/testing/mod.rs](../../../crates/engineering/src/testing/mod.rs)）。`devdesk-domain` 保持 100% 领域无关，仅承载核心通用数据结构与纯校验逻辑。

相关验证：本包内联测试（`cargo test -p devdesk-domain`）与 [schema_contracts.rs](../../../crates/adapters/tests/schema_contracts.rs)。
