# 新数据对象读写功能验收

2026-12-26 · 基线 `6aede4cb` · 候选 `47b78751`，首轮 `c122ae87` 单独留存 · [实施边界](EXECUTION.md)

在单独工作树下对临时新建数据执行。默认新建 v66，设置 `DEVDESK_SQLITE_OWNER_WAL=1` 时新建 v68。测试内显式指定布局的用例仍按用例指定布局执行，表中包含同一用例的重复运行。旧项目不做升级。

| 验收组 | 通过 | 失败 | 按标记忽略 |
|---|---:|---:|---:|
| 适配器，开关关闭 | 428 | 0 | 11 |
| 适配器，开关开启 | 428 | 0 | 11 |
| Host 调度与事件，开关关闭 | 15 | 0 | 0 |
| Host 调度与事件，开关开启 | 15 | 0 | 0 |
| 两内置包驱动模式矩阵，每种布局 | 24 组合 | 0 | 0 |
| Core 库测试 | 251 | 0 | 1 |
| 编排，开关开启，最终 Release | 277 | 0 | 0 |

[内置领域包驱动矩阵](../../../tests/entrypoints/package_driver_modes.py)用本工作树构建的同一对 ZIP，分别安装到两套新数据根。软件开发与领域接入各三个独立入口，覆盖 manual、rust、agent 和 agent_auto，检查启动、规划及首步动作。每种布局为一个独立 Host 测试内的 24 个组合。采用离线执行器。

聚焦 Host 的筛选用例包含调度预算轮转、变更通知与周期补查、空闲后重新唤醒、百路订阅共享读取、跨项目时钟隔离、显式重置边界。编排覆盖父子流程、受托执行、审批与撤权、竞争、取消、重试、超时、重启、归档与恢复。首版完整 Release 编排通过后停止仍在运行的早期调试版重复套件，早期 159 项不计入结果。忽略的项目包括真实镜像和网络环境、独立诊断和计时实验，容量实验另列。

## 关键反例与回归

- [对象隔离](../../../crates/adapters/src/storage/resource_commits/owners/tests.rs)的 11 项回归在真实 SQLite 文件上运行。首轮新反例失败，第二步覆盖了第一步的实例修订，预期 3，实际 2。加入隐含实例版本见证后，第二步与第一步都可见，发布、折叠和重开后仍保持正确内容。
- 中间版 `ea815be8` 的 Release 编排通过 273 项，4 项失败。复用读连接时，命令上下文临时视图把列别名误当成视图定义的分隔符。改为核对完整视图头，新增待发布的步骤与命令记录在重复借用和回收后的可见性测试。
- 交换两个实例的暂停方，同时锁住项目写者，在另一实例和另一项目独立完成写入与重放。100 个同版本写者仅一个成功，其他返回冲突。不同指纹复用同 ID 被拒绝。混合批次冲突不留下部分修改。
- 一项预留暂停，另一实例推进两步，一份背景连续 133 次编辑到修订 134。历史能查到后提交事件，订阅和尾读停在安全前缀，调度变化标记前进。先固定读事务，再恢复消费，跨水位的结果保持不变。物理主库此时有两条步骤差量，原生实例修订仍为 1。强原子交接后完整记录与摘要相等。
- 项目写锁未释放时检查工具查询、工作台、配置、项目元数据、按目标和事件 ID 筛选的混合历史。追平后逐字段核对。两个同归属根先后结束运行，活动归属数从 1 保持 1 再降为 0。清除派生统计行后原有步骤重算与阶段进度一致。
- 子进程暂停发布后直接退出，两次重开核验回执、状态和事件位置。缺失已登记库时拒绝打开。模拟删除提交后未清理对象文件，重开后只清理目标材料并保留相邻对象和回执。停机目录复制后重放一致。
- 检查通过的静态项包含 Cargo 格式、三个受影响 crate 的全目标 Clippy（拒绝警告）、架构约束、文档清单和链接。详细命令、运行日志、首个失败和构建记录保存在仓库外私有验收目录。

## 复核命令

核对项目代码版本后，在私有目录执行。开关关闭时去掉对应环境变量再次运行适配器与 Host。

```sh
export DEVDESK_SQLITE_OWNER_WAL=1
cargo test --offline --locked -p devdesk-adapters --features test-fixtures --lib --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test project_creation --test frozen_history_performance --test runtime_resources --test schema_contracts --test workflow_storage_scaling --test dataset_preflight --test read_models --no-fail-fast -- --test-threads=3
cargo test --offline --locked -p devdesk-host -- event_hub:: workspace::background:: scheduler_ service_scheduler_resumes --test-threads=2
python3 -B tests/entrypoints/package_driver_modes.py --out "$OUT"
cargo test --offline --locked -p devdesk-core --lib
cargo test --offline --locked --release -p devdesk-adapters --features test-fixtures --test orchestration -- --test-threads=3
cargo clippy --offline --locked -p devdesk-adapters -p devdesk-host -p devdesk-core --all-targets --features devdesk-adapters/test-fixtures -- -D warnings
cargo fmt --all -- --check
python3 -B scripts/check/check-architecture.py
python3 -B scripts/check/check-docs.py
```

## 不作通过认定的项目

没有在用户机器上真实填满磁盘或断电。未覆盖每个文件系统错误点、全部派生表物理损坏后的自动重建、长期运行时无限历史的清理和所有授权组合。未进行正式浏览器 W2、多机、真实模型和两个内置业务包的全流程签署。候选保留试点开关和完整备份要求，未改变默认数据库格式及资源参数。
