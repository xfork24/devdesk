# 项目写隔离实施和验收

2026-12-26，在 main 上以 `87dbf24e` 为对照，`4ccb33e7` 为首个候选，`95be92d1` 为针对首轮压测调整的第二个候选。见[原设计](SQLITE-ISOLATION.md)和[上一轮写等待复盘](ANALYSIS.md)。本轮按要求排除存量数据迁移。详见[两轮配对与连接预算试验](PERFORMANCE.md)。

## 当前切换范围

默认新建库仍为 v66。仅在全新私有数据根用 `DEVDESK_SQLITE_OWNER_WAL=1` 启动 Host 时，新建的 UUID 项目使用 v67。v67 文件记录项目身份与布局代次，关闭变量并重启也必须继续识别 v67。v66 即使在打开开关后重启也保持单库。全局库、全局讨论、旧归档、服务账本及设置参数保持原样。旧程序的 v66 校验会拒绝 v67。启动入口见[数据集](../../../crates/adapters/src/storage/dataset.rs)和[连接池](../../../crates/adapters/src/storage/connection_pool.rs)。

**放行边界**。当前实现采用项目检查点和各对象尚未物化的已提交记录共同表示最新状态。它能在一个实例及项目库同时持有写锁时确认独立写入。项目汇总、调度和强原子批次仍需在部分入口等待项目检查点。只有在共享瓶颈、恢复与保留策略均达标后，才能启用为默认布局。

| 阶段 | 代码与可验证行为 | 尚存边界 |
|---|---|---|
| S0 归属 | [路由](../../../crates/adapters/src/storage/resource_commits/owners/route.rs)按资源种类、所有者、前置版本和隐式依赖判定。开启性能日志可见 `owner_route`，含命令摘要、访问类型、所有者数量和去向 | 统计范围为 v67 的 PreparedChangeSet，原生调用按项目写入处理。完整入口清单见下文 |
| S1 行模型 | [表结构](../../../crates/adapters/src/storage/resource_commits/owners/schema.sql)与[读写](../../../crates/adapters/src/storage/resource_commits/owners/rows.rs)将头、冻结计划、执行、权限版本、历史、墓碑分开。单步更新通过执行 ID 和原版本定位。头和步骤组合读在同一快照组装并计算原摘要 | 结构变更后按原生修订重新校准行。物化仍维护兼容 JSON 和完整摘要。单步投影只推进相关版本，结构变更仍用全量触发器 |
| S2 独立提交 | [事务入口](../../../crates/adapters/src/storage/resource_commits/owners/mod.rs)在实例或材料库同一事务提交新行、原始命令、回执及 outbox。单项读、有限流程头与步骤读、重放可直接看见已确认内容 | 同对象下一笔、依赖交叉和积压达到 128 笔时会追平检查点。仍存在共享总预算 |
| S3 一致性 | 按命令、所有者、事实和选中记录保护，复核原始读集。旧入口取得排他保护并先追平。混合命令只在原项目事务中提交。保持整数事件位置和现有调度、委托与外部副作用协议 | 不拆开强原子操作。尚未提供逐源订阅令牌，旧事件流须按序物化。旧的派发、授权和撤销只要涉及共享写就继续串行 |
| S4 材料与容量 | Context 以自身 ID 定位，同一 owner 的多个背景独立。按所有者排队，每项目限制同时持有的租约，冷连接纳入 Host 总预算，优先回收对象库的空闲连接 | 文档修订、快照以及变更多个对象的写入继续由项目库执行。排队仍占调用线程 |
| S5 新建与恢复 | [登记和恢复](../../../crates/adapters/src/storage/resource_commits/owners/files.rs)校验路径、身份、格式和登记，重新打开时按游标恢复尾部。功能测试覆盖备份恢复、旧库保持原状、失去文件和进程退出 | 限新建试点。保留完整日志，归档和清理未压缩对象库副本。尚未覆盖所有故障点，禁止在要求彻底清除业务内容的数据根上开启 |

## S0 访问与写入边界

| 路径 | 决定与等待范围 |
|---|---|
| 工作流启动、计划替换、控制、撤权、审批、取消、父子交接、控制器租约与有副作用的混合批次 | 既有项目事务，同时处理本次事实、版本和事件。共享事务和已获准的独立提交互斥，重放不能授予新的执行许可 |
| 普通步骤原执行更新 | 实例库。允许同一执行的派发、决定、输入清单、等待区间与命令来源及事件。等待区间防止重复活动记录。选中谓词和衍生版本无法确认时回原事务 |
| 编辑已有背景 | 材料库。内容、版本、命令来源、审计事件和原回执同时提交，验证归属及原读集。背景创建继续走项目事务 |
| 讨论、会话、配置、归档、删除与其他原生 SQL | 项目库写连接先过屏障。兼容事件尾读、历史、显示索引及调度沿用原 SQL 和触发器。单独打开 SQLite 文件的离线工具需先停机并通过当前 Host 完成恢复 |
| 重放、恢复和展示 | 先匹配未物化的原始回执，落盘后沿用原回执和归档检索。游标在对象事务结束前预留。早先位置未确定时，旧事件阅读不能跨过缺口。异常提交冻结项目直至重启核对 |

项目库的兼容物化在下次有需要的读取、原生写、正常退出或重新打开时驱动。项目游标允许间隙，保持递增。项目库每次将事实、投影、事件和回执作为一个原生事务提交。中断恢复只需处理超过已有事件尾部的已确认记录。依赖单 Host 独占，禁止其他进程修改项目文件。

## 首轮压测后的修正

在新数据上，工作台、调度、事件等入口也会查询项目库。一次独立提交先在对象库落盘，随后需要项目级视图的请求会调用 `owner.checkpoint`。请求可能排在其他发布者之后，还要等前序事件、重验读集、更新项目数据、事件和回执。这里的检查点指应用层的项目汇总，与 SQLite 把 WAL 页写回主文件的操作不同。

- 配置目录和项目元数据不再等待无关写入。按 ID 查询单份背景时，先取得待发布版本，再校验项目、归属和 SQL 快照中的原记录，仅当后者版本更低时覆盖正文。按实例查询进度只需发布到该实例已提交的最后位置，仍遵守全局事件顺序。跨实例结果继续追平。
- 对新建项目，[步骤投影](../../../crates/adapters/src/storage/resource_commits/owners/projection.sql)校验原位置与新位置的执行 ID，并证明去掉这一步后其他步骤和头部完全相同。满足条件才用增量触发器，更新执行版本、必要的授权版本和容量版本。证明失败中止事务。结构编辑沿用完整校验。既有文件不改表。
- 通过资源提交创建流程和背景后，释放项目写连接，再尝试预建空库。每个新对象独立承担一次建库，失败时首次编辑重试。新建表和身份合并提交，文件和登记在首次允许写入前同步目录。首次填充步骤行、重启后重开连接和连接回收仍有开销。创建耗时计入容量诊断。

## 功能验收与回退

[隔离用例](../../../crates/adapters/src/storage/resource_commits/owners/tests.rs)使用真实文件、提交入口、事务内屏障以及子进程提前退出。测试交换暂停方，检查未释放时项目写入数为零、另一个工作流的持久回执、直接读回、两份同归属材料、其他项目以及释放后的事件顺序。对比流程头、步骤、完整摘要与物化后记录。另测 100 个相同原版本命令、混合成功与冲突、重启两次和缺失文件。

停机备份需要复制整个项目目录及其依赖数据根，包括 `owners-v1`、登记、主库、残留 WAL、封存文件、外部正文与全局关联。恢复到独立目录，先由新版本校验并完成重放，核对回执、事件位置与实际数据。回退仅限切换前无新写的整套备份。有已确认新写时继续使用能识别 v67 的版本向前修复，禁止擦除登记、降低 user_version 或用单个旧库覆盖。

本轮 A1–A3 检查范围为平台事实、执行权限与运行配置。适配器仅根据核心已准备的请求决定存储位置，回执不触发第二次执行；原命令执行方、Agent 配置与工具派发入口不变。功能回归不替代真实供应商、浏览器或正式容量验收。

### 固定版本回归记录

首版启用 v67 时通过 675 项，忽略 10 项。改进版启用 v67 时通过 400 项常规测试和 277 项 Release 编排测试，常规测试忽略 11 项。关闭开关时另跑 77 项回归，忽略 2 项。各组零失败，部分用例在两种模式下重复运行。忽略项包含真实 Docker、独立计时和容量类诊断，其中 `owner_file_capacity` 已在 Release 单独运行。适配器 Clippy、格式、架构检查、文档检查与四项比较脚本测试通过。仅存储相关回归，未运行全产品端到端。

在仓库根目录执行下列命令可复核改进版主要测试。容量用例使用独立的临时数据集。

~~~sh
export DEVDESK_SQLITE_OWNER_WAL=1
cargo test --offline --locked -j2 -p devdesk-adapters --features test-fixtures --lib --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test project_creation --test frozen_history_performance --test runtime_resources --test schema_contracts --test workflow_storage_scaling --test dataset_preflight --no-fail-fast -- --test-threads=3
cargo test --locked --offline -j2 --release -p devdesk-adapters --features test-fixtures --test orchestration -- --test-threads=3
unset DEVDESK_SQLITE_OWNER_WAL
cargo test --offline --locked -j2 -p devdesk-adapters --features test-fixtures --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test schema_contracts --test dataset_preflight --no-fail-fast -- --test-threads=3
for mode in 0 1; do
  DEVDESK_SQLITE_OWNER_WAL=$mode cargo test --locked --offline -j2 --release -p devdesk-adapters --features test-fixtures --test workflow_resource_concurrency -- owner_file_capacity --nocapture --exact --ignored
done
~~~
