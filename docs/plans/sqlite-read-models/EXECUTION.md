# 新项目 SQLite 对象提交与查询解耦

2026-12-26 · [原计划](PLAN.md) · [上一轮对照](../project-write-contention/PERFORMANCE.md)

本轮限定单 Host 独占数据集。默认仍建 v66，显式打开 `DEVDESK_SQLITE_OWNER_WAL=1` 后，只对全新 UUID 项目创建 v68，内部对象库版本 2。开关关闭后也能重开 v68。此前试验的 v67 需要原来的程序和原数据根，当前构建拒绝打开它。没有迁移、清空或降级步骤。正式切换须另行评审。

## 实施与入口

| 阶段 | 决策 | 实现与证据 |
|---|---|---|
| P0 | 把查询选择和项目写屏障拆开。项目配置、元数据、工具调用和控制器查询只取原生快照。相同命令查回执优先于报版本冲突 | [读取入口](../../../crates/adapters/src/storage/connection_pool.rs)、[工具和历史](../../../crates/adapters/src/workflow/operational_reads.rs)、[提交](../../../crates/adapters/src/storage/resource_commits/owners/mod.rs)。按池等待、连接许可、驱逐、打开、配置、对象队列、持有、填充、摘要和发布分别观察 |
| P1 | 已有材料按 ID、已有实例按执行行更新。有效后继能在发布前提交，显式读集与实例隐含版本都要核对。创建先持久化原生身份，材料创建后由 2 个后台线程按 128 项队列准备空库。未命中时按需建库，首次步骤在对象租约内登记和填充 | [本地行](../../../crates/adapters/src/storage/resource_commits/owners/rows.rs)、[表及增量统计](../../../crates/adapters/src/storage/resource_commits/owners/schema.sql)、[文件](../../../crates/adapters/src/storage/resource_commits/owners/files.rs)。首次建库按对象一次，结构代次更换可能再次填充。已登记文件丢失拒绝重建 |
| P2 | 每个项目只提交一个就绪项，3 个共享后台线程轮转，每轮至多 8 项，累计 1 MiB 即让出，单项不拆事务。遇到未决位置停止，后续提交重新唤醒。工作台在共同事务下只合并材料头、版本和实例统计 | [发布器](../../../crates/adapters/src/storage/resource_commits/owners/publisher.rs)、[工作台](../../../crates/adapters/src/extensions/workspace_read.rs)、[分类](../../../crates/adapters/src/workflow/step_facts.rs)。按根成员和业务归属在快照内做集合去重。完成一个根保留同归属其他根贡献。输出可能单独标记跳过时，进度退回原输出关联查询 |
| P3 | 显式事件、可选运行时变化、关闭本次提交的资源变化在本地冻结，带校验落盘。历史使用已确认集合，订阅只看未决位置前的连续前缀 | [运行事件](../../../crates/adapters/src/workflow/workflow_events.rs)、[事务内补读](../../../crates/adapters/src/storage/resource_commits/owners/snapshot.rs)、[续读](../../../crates/adapters/src/storage/store_impls/resource.rs)。保留整数位置。单次回执表明本次写的位置，不能作为已消费前缀。分页、目标筛选、工具混排与截断均在合并后进行 |
| P4 | 具体实例读取限定 ID，driver、management 和指定实例详情按原生根成员关系限定工作流树。只按归属查找和跨树谓词仍在项目快照解析。调度的变化标记与订阅分离 | [树与进度](../../../crates/adapters/src/workflow/read_models.rs)、[Host 调度](../../../crates/host/src/workspace/scheduler.rs)。未决缺口后的已确认写也改变标记。沿用调度唤醒、到期检查、17 条候选页和 1 秒空闲补查。权限、计划、租约、容量、暂停与取消仍由 Core 在实际执行前复核 |
| P5 | 单步发布按实例和序号覆盖最新差量并更新展示行、版本、统计和事件。原生强原子边界或停机才折叠回完整实例 | [原生交接](../../../crates/adapters/src/storage/resource_commits/owners/projection.rs)、[删除](../../../crates/adapters/src/lifecycle/domain_work_purge.rs)、[隔离与恢复测试](../../../crates/adapters/src/storage/resource_commits/owners/tests.rs)。发布后、交接前直接查主库可验证原生实例修订仍未变，交接后与先前完整读结果逐字段比较 |

## 一致性与保留边界

- 读者先取得已确认条目的不可变引用，随后固定 SQLite 读事务，用同一项目快照的最高已发布位置去重。在只读连接的 TEMP 库中复用空视图结构，归还连接时回滚本次读入的所有临时行。关闭归档读取前保留已有冷数据投影。精确摘要按冻结顺序和原有规范计算。每个项目最多缓存 64 个完整实例及 16 MiB 正文，单项超过 8 MiB 不缓存。命中需同时匹配实例 ID、原生结构摘要及最新修订。普通读取不改动项目库。
- 重放以原命令命名空间及指纹为准。本地事实、步骤历史、权限版本、事件差量、原回执和 outbox 同事务提交。发布目标版本与操作回执在同一项目事务更新。重启检查登记、归属、代次及未发布记录校验，按位置恢复。COMMIT 结果未知时冻结该项目，重新打开后再处理。完整停机备份包含整个数据根、对象库和登记、WAL、归档包、外部正文及全局依赖。
- 前台对象写没有 128 条同步追平阈值。每项目最多 4,096 个预留或待发布项，按序列化请求、回执和差量合计限制 64 MiB。达到上限在提交前返回 storage_busy。内存中保存有界条目和按命令、资源索引。没有自动删除持久历史或丢弃确认数据。永久删除事务登记需清理的对象，完成前或下次启动清除对应文件、登记、缓存和统计。归档保留回执及历史。
- [路由清单](../../../crates/adapters/src/storage/resource_commits/owners/route.rs)只接收一项既有背景或一步既有执行，以及归属明确的附带记录。创建、批量修改、改计划、控制头、父子交接、复杂共享谓词、撤权、归档、重置、删除和其他多权威操作沿用项目独占与原子事务，进入前按项目追平并折叠。这些路径仍可相互等待。状态推进请求如果含以上事实，也会进入该路径。没有声称整个 Host 的任意两次操作都独立。
- 仍需完整数据或跨实例谓词的查询可以组装多份实例。项目统计按实例增量维护，根和归属在读取时分组。保留原生事件索引，历史查询的待发布部分按项目预算有界。未引入第二套订阅协议、独立索引库或新的线上设置。读者、提交者、Host 默认连接预算保持 6、2、96，384 只做对照。
- A1 由存储层传递确定性事件、版本和回执。A2 仅原执行者能发起动作，后台消费者只发布已确认事实。A3 沿用原项目目录和已冻结的实例输入，查询和调度不引入新的 Agent 配置来源。工作台与领域包共用同一读写实现。跨包服务账本单独验证，协议压测不能替代真实浏览器操作或业务签署。
