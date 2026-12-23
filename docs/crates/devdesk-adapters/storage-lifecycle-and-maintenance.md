# 存储生命周期、归档与维护

当项目长期运行并积累大量已终结工作流、历史正文与会话缓存时，本专题中的模块负责离线升级、冷历史归档、终结工作包封装、按对象清理、共享缓存去重与无业务内容泄露的性能观测。

## 1. 终结工作包、冷归档与按需只读投影

| 模块 | 核心机制与边界 |
|---|---|
| [feature_pack/mod.rs](../../../crates/adapters/src/lifecycle/feature_pack/mod.rs) | 封装不可变的终结工作包（work package，`devdesk-feature-pack/v1`，布局 `single-host-resource-v2-feature-packs`），在归档包写入并校验完成后才允许退役旧散文件 |
| [feature_cache.rs](../../../crates/adapters/src/lifecycle/feature_cache.rs) | 实现 `ArchivedWorkCache`：为已归档工作项维护带索引、可丢弃的只读快照缓存（版本号 `VERSION = 5`，基于 `.last-used` 实行 7 天保留窗口），随时可从不可变工作包重建 |
| [feature_projection.rs](../../../crates/adapters/src/lifecycle/feature_projection.rs) | 为终结工作包提供一次性只读 SQL 投影（覆盖 `artifacts`、`snapshots`、`sessions`、`turns`、`executions` 等表）；主连接仍独占项目写事务及事件/目录时钟 |
| [history_archive.rs](../../../crates/adapters/src/lifecycle/history_archive.rs) | 不可变、带校验和的 gzip 历史块归档（布局 `single-host-resource-v2-cold-history`，引用标记 `$devdesk_history_v1`）。SQLite 保留主键与索引字段，大正文仅在精确读取时按需解压核验 |

终态工作的归档无需人工命令：调度器调用 `maintain_terminal_history`，在项目空闲时由 `feature_pack::archive_ready` 封装终结工作包，再由 `history_archive::archive` 归并冷历史并回收空闲页。

## 2. 离线升级、备份、搬迁与人工对象清除

- **[schema_migration/mod.rs](../../../crates/adapters/src/storage/schema_migration/mod.rs)**：实现 `devdesk-host storage plan|migrate|upgrade-global|rollback`。支持全局库 v24 → v25、项目与讨论库 v64 → v66，其他版本直接拒绝。全部候选校验通过后写入切换清单，再逐库原子替换；工程数据的转换由工程适配器经 `register_project_v64_migration` 登记。
- **[schema_migration/online.rs](../../../crates/adapters/src/storage/schema_migration/online.rs)**：实现 `storage backup|restore|admit`。备份在短暂的跨库写入屏障内固定各库的读事务，屏障结束后再复制和计算摘要；恢复出的数据集须先提交核对结果（`admit`）才能由 Host 打开。

- **[project_migration.rs](../../../crates/adapters/src/lifecycle/project_migration.rs)**：只提供 `relocate`，在项目目录移动后重新接回，保留项目身份与封存事实，并通过 `WorkspaceLeaseProvider::repair_relocated` 修复工作树路径。由领域外部存储恢复流程调用，没有单独的 CLI 命令。
- **[domain_work_purge.rs](../../../crates/adapters/src/lifecycle/domain_work_purge.rs)**：面向项目本地、由真实 `Human` 发起的领域对象工作清除（带 `domain-work-purge:` 幂等回执）。由于审计/运行表默认受 `*_no_delete` 触发器保护，本模块在核验该对象无活跃执行与阻断依赖后，于单事务内安全移除受影响工作记录并恢复全部触发器；存在活跃阻断时返回结构化 `domain.entity.purge` 诊断信息。

## 3. 缓存维护与 WAL 整理

- **[storage_maintenance.rs](../../../crates/adapters/src/lifecycle/storage_maintenance.rs)**：执行开库 `PRAGMA wal_checkpoint(TRUNCATE)`、宿主机共享缓存目录管理，以及在 Docker 写入前把闲置会话软链/索引物化为私有可写文件。
- **[session_cache.rs](../../../crates/adapters/src/lifecycle/session_cache.rs)**：`CodexCache` 对 `codex/plugins/cache`、`codex/cache/codex_apps_*`、`codex/skills/.system`、`runtime/node/node_modules` 等目录实行“闲置存内容索引、运行期物化私有副本、释放后回写索引并清理副本”的去重策略。

## 4. 可选性能观测（无业务内容）

- **[performance/mod.rs](../../../crates/adapters/src/performance/mod.rs)** 与 **[performance/transactions.rs](../../../crates/adapters/src/performance/transactions.rs)**：opt-in 有界请求与单事务耗时统计（路径上限 `MAX_PATHS = 128`、15 档读连接池延迟直方图与丢弃计数），严格不记录任何请求参数、凭据或业务正文。

相关验证：[frozen_history_performance.rs](../../../crates/adapters/tests/frozen_history_performance.rs)、[workflow_performance.rs](../../../crates/adapters/tests/workflow_performance.rs)、[workflow_storage_scaling.rs](../../../crates/adapters/tests/workflow_storage_scaling.rs)。架构背景见[数据与恢复设计](../../design/data-and-recovery.md)。
