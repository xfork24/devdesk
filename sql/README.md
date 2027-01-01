# 数据库结构

`global/` 与 `project/` 是开发 Host 的 SQLite 基线，`runtime/` 是[生产集群](../docs/runtime/README.md)的 PostgreSQL 结构与运维脚本。

## SQLite 基线

| 文件 | 数据库 | user_version |
|---|---|---:|
| `global/schema.sql` | `<data>/core/global.sqlite3`，共享源配置、安装与项目索引 | 26 |
| `project/schema.sql` | `<storage>/projects/<id>/project.sqlite3` 或全局讨论库，项目源选择、材料与执行事实 | 67 |

数据集标记文件 `core/.devdesk-dataset` 的内容为 `devdesk-profile-runtime-v2`。空库在事务中创建当前结构；清空后仅剩标记、锁及 Finder 元数据的目录可重新初始化。Host 启动时按当前版本检查已初始化的全局库。

| 源版本 | 当前写入版本 | 固定源码与恢复路径 |
|---|---|---|
| 全局 v24 | v26 | `444ebea8419982735ee4ffcd4ee3b1bea3abafbf`，[源基线](global/schema-v24.sql)、[v25 迁移 SQL](global/migrate-24-to-25.sql)，再执行下一行的迁移 |
| 全局 v25 | v26 | `91b280c12`，[源基线](global/schema-v25.sql)、[迁移 SQL](global/migrate-25-to-26.sql) |
| 项目与全局讨论 v64 | v67 | `b9afec62ab95d4df8c83f7a712afd04d181a1634`，[源基线](project/schema-v64.sql)、[迁移命令及数据保留](../docs/design/data-and-recovery.md#离线存储升级与回退) |
| 项目与全局讨论 v66 | v67 | [源基线](project/schema-v66.sql)，迁移只把四个流程步骤触发器换成一个，不改表和数据。命令同上一行 |
| 项目 v62 | 只读导出 | `444ebea8419982735ee4ffcd4ee3b1bea3abafbf`，[旧版只读导出](../docs/design/data-and-recovery.md#旧版只读导出) |

每次修改写入基线须同时提交版本矩阵、迁移或只读导出路径，以及对应制品的数据夹具结果。旧基线 SQL 作为离线校验输入，Host 运行只采用当前写入基线。

global 24 和 25 使用 `devdesk-host storage upgrade-global --data PATH` 离线升级到 26，升级后不能降级。v26 只增加 `claude_code` 这一种可登记的 Harness。迁移保留安装登记、配置与凭据引用。命令在数据集独占锁下完成 WAL 检查点、库外备份和原子升级。

`source_definitions` 是源配置的唯一存储，主键为 `(identity, revision)`，`reference` 为 `identity:revision` 的虚拟唯一列。源修订不可删除（`source_no_delete`）。更新不再由触发器拒绝，`catalog_source_update` 只推进目录时钟，行为变更仍应发布新修订。正文只属于一个源修订，Permission 正文不重复身份、名称及版本。没有 `definitions`、`harnesses`、`sandboxes` 投影表。

`governance_records` 承载执行事件、Controller、Plan 采用记录、变更、决定、工具意图及回执。JSON 中的配置内容保存为确切源引用和实际选择；完整 Plan、Agent 执行配置、权限、工具与接入视图在读取时统一重建，不保存展开闭包。

project 60 的执行合同支持显式 time_limits v1 和步骤 time_budget 事实，显示行保存其下一期限提示。步骤物理权威仍是原实例的 steps JSON，没有拆分或双写另一套执行事实。project 59 及更旧版本在初始化写入前拒绝，不自动转换数据。

project 61 将运行记录的长正文字段改为不可变对象引用。SQLite 保留查询和校验所需的字段。归档表按摘要定位包内偏移和长度。project 60 通过显式命令迁移，Host 启动保持原版本。

project 65 的工程执行事实迁入通用扩展账本。project 66 为个人经验记录（`agent_lesson`、`lesson_use`、`lesson_outcome`）增加检索索引。project 67 用一个触发器 `workflow_steps_update` 代替四个：步骤先按位置整段比较，只解析有变化的步骤，版本号的推进规则不变。v65 不在离线迁移的支持范围内。当前项目和全局讨论库的版本均由 project/schema.sql 的 PRAGMA user_version 确定。

project 64 移除内核 `features`、`tasks` 表及 `artifacts`/`documents`/`snapshots`/`sessions` 的 `feature_id`/`task_id` 专有列；内核工作流归属收敛为 `project` 与 `domain_entity` 两种，拒绝打开 v63 及更旧的项目库，不提供旧库迁移层。

项目库另有从 Scope 计算的 owner_project 虚拟列及有界运行查询索引，覆盖 project/domain_entity 归属与子流程父执行。通用事实编解码只选择可写的物理列；虚拟列不进入源正文或变更提交。

Session、Turn、RuntimeExecution、仓库操作及 Artifact 保存不可由配置重建的执行事实。幂等记录同样保存源引用，重放时解析；人工决定、失败报告、输入来源与实际回执不因解析而改写。流程修改在接纳时形成新的 Workflow 源修订，既有执行仍关联原计划和源修订。

模板目录使用独立的代次选择记录；恢复出厂选择复用同一源引用。运行引用的源修订永久保留。凭据只保存不透明引用，不进入源正文或运行日志。

有限资源提交通过 `resource_versions(kind, resource_id, revision)` 保护资源前置条件。回执与业务事件在同一事务提交，新回执的 `operations.versions` 通过 `operations.cursor` 引用 `resource.changed` 事件中的版本列表。新 Host 同时支持旧回执的内联列表。业务入口和回调以原资源读集合校验版本，原生工作流事件随资源变化在同一事务追加。global 18 / project 48 不自动转换为当前基线。

## PostgreSQL 运行时

| 文件 | 用途 | 执行者 |
|---|---|---|
| `runtime/001.sql` | 版本 1，基础表：写入权威、当前记录、事件 | `devdesk-host --role migrate`，首个 Control 初始化空库时也会执行 |
| `runtime/002.sql` | 版本 2，v2 账本布局的表，不切换写入方 | 同上 |
| `runtime/003.sql` | 版本 3，换代交接的记录表 | 同上 |
| `runtime/004.sql` | 版本 4，按请求加锁所用的函数，写入权索引改名 | 同上 |
| `runtime/005.sql` | 版本 5，计数行、核对视图和只覆盖未结记录的索引 | 同上 |
| `runtime/006.sql` | 版本 6，发布登记、证据与节点各自成行，移除节点所用的函数 | 同上 |
| `runtime/007.sql` | 版本 7，检查点存为差异，保留策略，清理历史与文件的函数 | 同上 |
| `runtime/008.sql` | 版本 8，在线修改的规则及其修订和审计 | 同上 |
| `runtime/009.sql` | 版本 9，统一的审计记录及其索引，查找停止投递的回调，清理过期的拒绝记录和已结束的告警 | 同上 |
| `runtime/010.sql` | 版本 10，主库的任期及其依据，交接时封存候选库的函数 | 同上 |
| `runtime/011.sql` | 版本 11，按账户过滤租户的行级策略，核对作用域的函数，每个作用域自己的通知频道 | 同上 |
| `runtime/application.sql` | 应用账户的最小权限，分为全部账户、Control 和单一账户三部分 | 同上，每次迁移后重复执行 |
| `runtime/backfill.sql`、`activate.sql`、`rollback.sql` | v2 布局的回填、切换和退回 | 数据库所有者 |
| `runtime/import_occupations.sql` | 补录历史业务键与目标流水 | 数据库所有者 |
| `runtime/continuity.sql`、`witness.sql` 及 `_v2` 版本 | 在线或停写后计算状态摘要，保存到库外 | 恢复操作员 |
| `runtime/handover.sql` | 由 `scripts/domain/handover.py` 调用，执行一个交接阶段。只有第二阶段读取全部内容 | 恢复操作员 |
| `runtime/rotate.sql`、`rotate_v2.sql` | 停写并核对后切换写入世代 | 恢复操作员 |

带版本号的脚本由 `devdesk-host --role migrate` 按顺序执行，每个版本一个事务，并登记到 `runtime_schema`。已发布的版本不再修改，新的变更写成下一个编号，登记到 [`versions.rs`](../crates/adapters/src/storage/service_cluster/versions.rs)。

执行顺序和前提见[存储与恢复](../docs/runtime/storage-and-recovery.md)。
