# SQLite、资源提交与产物文件

存储层实现了 `devdesk-core` 的 `EngineeringStore` 与 `ArtifactStore` 端口，负责把应用层经过验证的有限读写请求落盘为原子 SQLite 短事务与校验过的产物/Payload 文件，绝不在数据库长事务内执行外部 I/O。

## 1. 分库布局与 Schema 版本

- **项目/讨论工程库（`SqliteStore`，[lib.rs](../../../crates/adapters/src/lib.rs)）**：当前 Schema 版本 **`PROJECT_SCHEMA_VERSION = 64`**。每个项目拥有独立 SQLite 数据库与文件目录；全局讨论使用独立命名空间，不与业务项目混库。打开前校验数据集锁、布局标记与 `user_version`，拒绝不兼容版本。
- **全局配置库（`GlobalStore`，[catalog.rs](../../../crates/adapters/src/catalog.rs)）**：当前 Schema 版本 **`GLOBAL_SCHEMA_VERSION = 25`**（定义于 [global_migration.rs](../../../crates/adapters/src/global_migration.rs)）。
- **连接池与读取作用域**：[connection_pool.rs](../../../crates/adapters/src/connection_pool.rs) 管理并发读连接池，[resource_read_scope.rs](../../../crates/adapters/src/resource_read_scope.rs) 维护单次读事务快照范围，避免大事务阻塞写入。
- **开库裁剪与紧凑存储（[project_storage.rs](../../../crates/adapters/src/project_storage.rs)）**：打开项目库时检查已提交旧记录，仅在核对回执与终态 Turn 匹配后在同一事务内裁剪已完成交接的运行载荷。

## 2. OCC 原子资源提交与源编解码

| 模块 | 核心职责 |
|---|---|
| [resource_commits.rs](../../../crates/adapters/src/resource_commits.rs) | 将 `core` 的 `PreparedChangeSet` 映射到受控 SQL 表：短事务内逐条比对 `ReadSet` 原版本与集合版本令牌，校验 `command_id` 幂等重放（长指纹用 SHA-256 核对），写入变更、事件与回执 |
| [store_changes.rs](../../../crates/adapters/src/store_changes.rs) | 在事务成功提交后发出进程内变更提示，驱动 `EventHub` 失效尾流（仅作提示，不替代事务持久化） |
| [source_store.rs](../../../crates/adapters/src/source_store.rs)、[source_views.rs](../../../crates/adapters/src/source_views.rs)、[source_dependencies.rs](../../../crates/adapters/src/source_dependencies.rs) | 源定义持久化、只读视图解码以及治理正文所消费精确源修订的依赖见证 |

## 3. 产物文件与 Payload 对象存储

- **`FileArtifacts`（[lib.rs](../../../crates/adapters/src/lib.rs)）与 [named_artifacts.rs](../../../crates/adapters/src/named_artifacts.rs)**：实现 `ArtifactStore`。`core` 先准备 `ArtifactSeal`，在 SQL 事务外安全落盘并验证 SHA-256，再提交引用记录；读取时按产物身份与摘要核验，绝不接受客户端传入的任意宿主路径。当快照正文与已封存文件逐字节一致时，SQLite 仅保存 Artifact 引用与有界摘要。
- **[payload_store.rs](../../../crates/adapters/src/payload_store.rs)**：将长正文以项目内 SHA-256 内容寻址对象存放在 `payloads/` 目录（先落盘再短事务提交引用），精确读取时校验字节长度与摘要；调度与列表查询仅使用内联索引字段，不展开大正文。备份项目时必须同时保留数据库、`artifacts/` 与 `payloads/`。

## 4. 有界专用读模型（避免恢复完整 `EngineeringState`）

| 查询域 | 实现模块 | 说明 |
|---|---|---|
| 领域实体分页 | [domain_entity_page.rs](../../../crates/adapters/src/domain_entity_page.rs) | 在 SQL 层完成筛选、排序与分页，并附带各实体所有者的工作流状态 |
| 工作流摘要/详情/意图/事件 | [workflow_readers.rs](../../../crates/adapters/src/workflow_readers.rs)、[workflow_details.rs](../../../crates/adapters/src/workflow_details.rs)、[workflow_intents.rs](../../../crates/adapters/src/workflow_intents.rs)、[workflow_events.rs](../../../crates/adapters/src/workflow_events.rs)、[workflow_observations.rs](../../../crates/adapters/src/workflow_observations.rs)、[workflow_projection.rs](../../../crates/adapters/src/workflow_projection.rs)、[workflow_stop_events.rs](../../../crates/adapters/src/workflow_stop_events.rs) | 面向展示与调度的有界读取；投影元数据绝不替代权威资源授权 |
| 对话与运行态查询 | [conversation_queries.rs](../../../crates/adapters/src/conversation_queries.rs)、[conversation_reads.rs](../../../crates/adapters/src/conversation_reads.rs)、[conversation_sources.rs](../../../crates/adapters/src/conversation_sources.rs)、[conversation_captures.rs](../../../crates/adapters/src/conversation_captures.rs)、[context_calls.rs](../../../crates/adapters/src/context_calls.rs)、[tool_calls.rs](../../../crates/adapters/src/tool_calls.rs) | 仅加载单轮/单次调用所需冻结事实，不重建无关历史 |
| 执行页、项目记录与工作区 | [read_models.rs](../../../crates/adapters/src/read_models.rs)、[execution_read.rs](../../../crates/adapters/src/execution_read.rs)、[project_records.rs](../../../crates/adapters/src/project_records.rs)、[workspace_read.rs](../../../crates/adapters/src/workspace_read.rs)、[standard_reads.rs](../../../crates/adapters/src/standard_reads.rs)、[repository_contexts.rs](../../../crates/adapters/src/repository_contexts.rs) | 项目资料列表支持 `snapshot_digest="seek"` + `next_cursor` 游标分页 |
| 运维与调度读取 | [operational_reads.rs](../../../crates/adapters/src/operational_reads.rs)、[scheduling_read.rs](../../../crates/adapters/src/scheduling_read.rs)、[runtime_queries.rs](../../../crates/adapters/src/runtime_queries.rs) | 通过读连接池提供高并发调度提示与运行观测 |

相关验证：[resource_commits.rs](../../../crates/adapters/tests/resource_commits.rs)、[materialization_receipts.rs](../../../crates/adapters/tests/materialization_receipts.rs)、[advisory_read_bounds.rs](../../../crates/adapters/tests/advisory_read_bounds.rs)、[read_models.rs](../../../crates/adapters/tests/read_models.rs)、[workflow_storage_scaling.rs](../../../crates/adapters/tests/workflow_storage_scaling.rs)。
