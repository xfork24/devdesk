# SQLite、资源提交、产物与集群存储

第 1 至 4 节说明开发 Host 的存储：实现 `devdesk-core` 的 `ProjectStore` 与 `ArtifactStore` 端口，把有限读写请求落成 SQLite 短事务和校验过的文件。第 5 节说明集群角色使用的 PostgreSQL 与对象存储。两者都不在事务内执行外部 I/O。

## 1. 分库布局与 Schema 版本

- **项目与讨论库（`SqliteStore`，[sqlite_store.rs](../../../crates/adapters/src/storage/sqlite_store.rs)）**：Schema v67。每个项目有独立的 SQLite 数据库与文件目录，全局讨论使用独立命名空间。开库时校验布局标记与 `user_version`。
- **全局配置库（`GlobalStore`，[catalog.rs](../../../crates/adapters/src/configuration/catalog.rs)）**：`GLOBAL_SCHEMA_VERSION = 26`，打开时取得数据集独占锁。
- **按对象分库的写入布局（[owners/mod.rs](../../../crates/adapters/src/storage/resource_commits/owners/mod.rs)）**：默认关闭。以 `DEVDESK_SQLITE_OWNER_WAL=1` 启动时，新建项目使用 v68，工作流和上下文先写入各自的 `owners-v1/` 日志库，再按序合并回项目库。已有的 v67 项目不转换，v68 项目在关闭变量后仍可打开。
- **连接池与读取缓存**：[connection_pool.rs](../../../crates/adapters/src/storage/connection_pool.rs) 限制并管理连接。[resource_read_scope.rs](../../../crates/adapters/src/storage/resource_read_scope.rs) 在一次只读处理内按线程缓存已读资源，不持有连接或事务，提交后失效，命令路径不使用它。
- **开库裁剪与紧凑存储（[project_storage.rs](../../../crates/adapters/src/lifecycle/project_storage.rs)）**：打开项目库时检查旧记录，核对回执与终态 Turn 匹配后，在同一事务内裁剪已完成交接的运行载荷。

## 2. OCC 原子资源提交与源编解码

| 模块 | 核心职责 |
|---|---|
| [resource_commits/mod.rs](../../../crates/adapters/src/storage/resource_commits/mod.rs) | 将 `core` 的 `PreparedChangeSet` 映射到受控 SQL 表：短事务内逐条比对 `ReadSet` 原版本与集合版本令牌，校验 `command_id` 幂等重放（长指纹用 SHA-256 核对），写入变更、事件与回执 |
| [store_changes.rs](../../../crates/adapters/src/performance/store_changes.rs) | 在事务成功提交后发出进程内变更提示，驱动 `EventHub` 失效尾流，只作提示 |
| [source_store.rs](../../../crates/adapters/src/configuration/source_store.rs)、[source_views.rs](../../../crates/adapters/src/configuration/source_views.rs)、[source_dependencies.rs](../../../crates/adapters/src/configuration/source_dependencies.rs) | 源定义持久化、只读视图解码以及治理正文所消费精确源修订的依赖见证 |

资源提交模块将表与列的映射、资源值读取、修订校验和提交事务分别放在独立文件。`SqliteStore` 按所实现的存储端口组织实现文件。 [资源提交目录](../../../crates/adapters/src/storage/resource_commits) · [存储端口实现](../../../crates/adapters/src/storage/store_impls)

## 3. 产物文件与 Payload 对象存储

- **`FileArtifacts`（[file_artifacts.rs](../../../crates/adapters/src/storage/file_artifacts.rs)）与 [named_artifacts.rs](../../../crates/adapters/src/storage/named_artifacts.rs)**：实现 `ArtifactStore`。`core` 先准备 `ArtifactSeal`，在 SQL 事务外安全落盘并验证 SHA-256，再提交引用记录。读取时按产物身份与摘要核验，不接受客户端传入的宿主路径。快照正文与已封存文件逐字节一致时，SQLite 只保存引用与有界摘要。
- **[payload_store.rs](../../../crates/adapters/src/storage/payload_store.rs)**：将长正文以项目内 SHA-256 内容寻址对象存放在 `payloads/` 目录（先落盘再短事务提交引用），精确读取时校验长度与摘要。调度与列表查询只用内联索引字段。备份项目时要同时保留数据库、`artifacts/` 与 `payloads/`。

## 4. 有界读模型

这些查询直接读取所需的行，不恢复完整 `ProjectState`。

| 查询域 | 实现模块 | 说明 |
|---|---|---|
| 领域实体分页 | [domain_entity_page.rs](../../../crates/adapters/src/workflow/domain_entity_page.rs) | 在 SQL 层完成筛选、排序与分页，并附带各实体所有者的工作流状态 |
| 工作流摘要/详情/意图/事件 | [workflow_readers.rs](../../../crates/adapters/src/workflow/workflow_readers.rs)、[workflow_details.rs](../../../crates/adapters/src/workflow/workflow_details.rs)、[workflow_intents.rs](../../../crates/adapters/src/workflow/workflow_intents.rs)、[workflow_events.rs](../../../crates/adapters/src/workflow/workflow_events.rs)、[workflow_observations.rs](../../../crates/adapters/src/workflow/workflow_observations.rs)、[workflow_projection.rs](../../../crates/adapters/src/workflow/workflow_projection.rs)、[workflow_stop_events.rs](../../../crates/adapters/src/workflow/workflow_stop_events.rs) | 面向展示与调度的有界读取。投影元数据不作为授权依据 |
| 对话与运行态查询 | [conversation_queries.rs](../../../crates/adapters/src/conversation/conversation_queries.rs)、[conversation_reads.rs](../../../crates/adapters/src/conversation/conversation_reads.rs)、[conversation_sources.rs](../../../crates/adapters/src/conversation/conversation_sources.rs)、[conversation_captures.rs](../../../crates/adapters/src/conversation/conversation_captures.rs)、[context_calls.rs](../../../crates/adapters/src/conversation/context_calls.rs)、[tool_calls.rs](../../../crates/adapters/src/conversation/tool_calls.rs) | 只加载单轮或单次调用所需的冻结事实 |
| 执行页、项目记录与工作区 | [read_models.rs](../../../crates/adapters/src/workflow/read_models.rs)、[execution_read.rs](../../../crates/adapters/src/workflow/execution_read.rs)、[project_records.rs](../../../crates/adapters/src/configuration/project_records.rs)、[workspace_read.rs](../../../crates/adapters/src/extensions/workspace_read.rs)、[standard_reads.rs](../../../crates/adapters/src/configuration/standard_reads.rs) | 项目资料列表支持 `snapshot_digest="seek"` + `next_cursor` 游标分页 |
| 运维与调度读取 | [operational_reads.rs](../../../crates/adapters/src/workflow/operational_reads.rs)、[scheduling_read.rs](../../../crates/adapters/src/workflow/scheduling_read.rs)、[runtime_queries.rs](../../../crates/adapters/src/runtime/runtime_queries.rs) | 通过读连接池提供高并发调度提示与运行观测 |

## 5. 集群存储（[service_cluster.rs](../../../crates/adapters/src/storage/service_cluster.rs)）

集群角色通过 `Store` 读写 PostgreSQL，通过 `Objects` 读写 S3 兼容对象存储，不使用 SQLite。

| 模块 | 职责 |
|---|---|
| [service_cluster.rs](../../../crates/adapters/src/storage/service_cluster.rs) | `Store` 按独占写入、业务事务、探测和续租分开使用连接，`Tx` 提供记录读写、事件、历史、变更流、到期查询与局部回滚 |
| [objects.rs](../../../crates/adapters/src/storage/service_cluster/objects.rs) | `Objects`（含 `objects/keys.rs`、`objects/parts.rs`）经 `curl` 以 SigV4 访问对象存储，支持条件写入、分段上传、双写镜像与摘要校验，单对象上限 64 MiB |
| [accounts.rs](../../../crates/adapters/src/storage/service_cluster/accounts.rs)、[address.rs](../../../crates/adapters/src/storage/service_cluster/address.rs)、[settings.rs](../../../crates/adapters/src/storage/service_cluster/settings.rs) | 数据库租户角色与行级策略（`011.sql`）、PostgreSQL 连接串与 TLS 证书校验、连接前配置检查 |
| [bells.rs](../../../crates/adapters/src/storage/service_cluster/bells.rs) | 提交后通过 `NOTIFY` 唤醒等待进程，等待方另每 3 秒兜底轮询一次 |
| [connections.rs](../../../crates/adapters/src/storage/service_cluster/connections.rs)、[link.rs](../../../crates/adapters/src/storage/service_cluster/link.rs)、[line.rs](../../../crates/adapters/src/storage/service_cluster/line.rs) | 有上限连接池、单连接预备语句与客户端侧连接活跃超时检测（断开或旧主库连接不再借出） |
| [coordination.rs](../../../crates/adapters/src/storage/service_cluster/coordination.rs)、[policy.rs](../../../crates/adapters/src/storage/service_cluster/policy.rs)、[registry.rs](../../../crates/adapters/src/storage/service_cluster/registry.rs) | 数据库身份核对、业务键占用与组配额、带修订缓存的现行规则、受管发布与节点登记 |
| [audit.rs](../../../crates/adapters/src/storage/service_cluster/audit.rs)、[desk.rs](../../../crates/adapters/src/storage/service_cluster/desk.rs)、[findings.rs](../../../crates/adapters/src/storage/service_cluster/findings.rs)、[meter.rs](../../../crates/adapters/src/storage/service_cluster/meter.rs)、[rounds.rs](../../../crates/adapters/src/storage/service_cluster/rounds.rs) | 统一审计与回调查询、无锁审批/运维台列表、告警状态行、拒绝计量以及轻量可领取 Agent 轮次查询 |
| [durability.rs](../../../crates/adapters/src/storage/service_cluster/durability.rs)、[manager.rs](../../../crates/adapters/src/storage/service_cluster/manager.rs)、[term.rs](../../../crates/adapters/src/storage/service_cluster/term.rs) | 数据持久化确认条件、Patroni 高可用状态查询，以及主库任期核验（新主库须证明未丢失已确认记录，否则关闭全库） |
| [ledger.rs](../../../crates/adapters/src/storage/service_cluster/ledger.rs)、[locks.rs](../../../crates/adapters/src/storage/service_cluster/locks.rs) | v2 事务账本行级拆分布局，以及三类事务的锁定范围与全局加锁顺序 |
| [retention.rs](../../../crates/adapters/src/storage/service_cluster/retention.rs) | 保留策略、清理声明签名以及历史与孤立对象的数据库函数调用 |

- 写事务先获取作用域咨询锁，再核对 `runtime_authority` 的写入世代（`generation`）并取数据库时钟；世代变更后，旧进程的提交会被拒绝。
- `Store::shared` 允许并发持有共享咨询锁，按 [locks.rs](../../../crates/adapters/src/storage/service_cluster/locks.rs) 规定的全局顺序逐行加锁（违反顺序在调试构建中直接触发断言失败）。`Store::write` 独占咨询锁，用于撤权、发布、换代、启动和 Agent 轮次；锁等待队列按先来先服务排队，持续共享负载不会饿死独占写入。`Store::read` 读取一致性快照，不加锁。
- 事件先在事务内缓存，提交前由最后一条语句统一分配序号；游标行仅在该语句到事务提交期间短暂占用，保证读者看到的事件序号连续无跳号。
- 通知在业务事务提交之后，由单独的连接合并发送，因为 PostgreSQL 会让带通知的事务逐个提交。丢失通知或监听断开只增加最多 3 秒延迟，监听恢复后所有等待方重新查询。
- 名额有限的检查用 `Store::limited`：离上限较远时并行，接近上限时逐个进行，结果始终精确。
- 领取、配额和健康报告只读未结记录、部分索引和 `runtime_tally` 的计数，耗时不随历史增长。计数由约束触发器在提交时更新，因此计数行总是最后一把锁。视图 `runtime_drift` 用全部记录重算并列出差异，为空才正确。
- 事件的检查点存为差异，由 `runtime_publish` 写入，`runtime_history` 还原。删除只能经过数据库函数 `runtime_compact`、`runtime_retire` 和 `runtime_sweep`，它们在事务内重新核对条件，应用账户自己没有删除权限。
- 基线有三张表：`runtime_authority` 存世代与事件游标，`runtime_record` 存请求、账本和队列，`runtime_events` 存事件。
- 带版本号的脚本内嵌在二进制中，由 [versions.rs](../../../crates/adapters/src/storage/service_cluster/versions.rs) 逐个执行：`--role migrate` 升级，Control 的 `bootstrap` 只为空库建表。打开存储时核对版本，不同就拒绝启动。其余脚本由运维执行。

检查点、租约、备份和换主见[存储与恢复](../../runtime/storage-and-recovery.md)，调用方见[集群角色](../devdesk-host/cluster-roles.md)。验证入口是 `tests/entrypoints/runtime_storage.py`、`tests/entrypoints/runtime_storage_checks.py` 、`tests/entrypoints/runtime_standby.py` 和 `tests/entrypoints/runtime_failover.py`。

第 1 至 4 节的相关验证：[resource_commits.rs](../../../crates/adapters/tests/resource_commits.rs)、[materialization_receipts.rs](../../../crates/adapters/tests/materialization_receipts.rs)、[advisory_read_bounds.rs](../../../crates/adapters/tests/advisory_read_bounds.rs)、[read_models.rs](../../../crates/adapters/tests/read_models.rs)、[workflow_storage_scaling.rs](../../../crates/adapters/tests/workflow_storage_scaling.rs)。
