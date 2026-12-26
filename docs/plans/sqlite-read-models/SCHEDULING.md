# v68 工作流调度与提交路径改进

2026-12-26 · main 基线 `955e93f5` · 承接 [P0–P5 的对象存储与查询拆分](EXECUTION.md)。本文记录 S0–S5 的实现和功能证据。[压测报告](../../benchmarks/scheduling-2026-12-26.md)记录十项目三轮对照和全矩阵，49 组中 46 组通过业务与数据检查，3 组未通过。 不调整容量配置，不迁移或扫描历史数据。

## 问题和判断边界

此前十项目样本中，工作流状态提交约从 22.22 降到 11.07 次/秒。同期驱动执行均值约从 82 增至 93 ms，执行间隔从 7.76 增至 88.22 ms，项目扫描从 5.86 增至 54.26 ms，调度提示从 2.42 增至 50.83 ms。提示包含在扫描中，扫描与驱动可以重叠，不能将它们加总。旧样本有并行构建及测试干扰，且没有跑完整个矩阵。保留这些数字作为排查依据，不能当作新版本测量结果。

重点排查每轮唤醒会为多少项目重新查库、一次驱动要取多少次相同事实、同项目一个根能否阻塞其他根。保留默认 v66。新 UUID 项目在显式启用 `DEVDESK_SQLITE_OWNER_WAL=1` 时使用 v68。没有修改生产数据集、现有用户设置、全局会话配额、服务槽位或 SQLite 持久化策略。

## S0–S5 实施记录

| 阶段 | 修改和权威边界 | 入口 |
|---|---|---|
| S0 诊断 | 记录每项目刷新、候选数、快照建视图及覆盖、控制谓词、驱动页、分段、工作流观察、下一次到期、通知延迟、派发前回收、缓存命中及精确回退。跟踪开启时记录被观测的 SQLite 语句本次运行的全扫步数、排序、自动索引和虚拟机步数，排除复用语句上次执行的累计值 | [观测](../../../crates/adapters/src/performance/mod.rs) · [读路径](../../../crates/adapters/src/workflow/scheduling_read.rs) |
| S1 专用快照 | 对象模式的调度查询固定同一读事务，按原生索引读控制记录和结构头，仅覆盖已确认步骤、汇总及连续事件。未决缺口之后的步骤仍可见，订阅不跨缺口。不调用发布、补写或折叠。需要精确正文时释放读连接再完整重读 | [快照](../../../crates/adapters/src/storage/resource_commits/owners/snapshot.rs) · [谓词](../../../crates/adapters/src/runtime/runtime_queries.rs) |
| S2 增量事实 | 创建和原生结构变更时在同一事务生成实例计数。后续步骤按阶段和状态增减计数，借助局部索引查最近超时和供应商唤醒，区分普通等待接纳与带工具回执的接纳。控制器恢复和等待时间也进入下一次唤醒。应用时钟、进程代次和单调时间仍参与最终判断 | [归约](../../../crates/adapters/src/storage/resource_commits/owners/rollup.rs) · [对象索引](../../../crates/adapters/src/storage/resource_commits/owners/schema.sql) · [项目索引](../../../crates/adapters/src/storage/resource_commits/owners/projection.sql) |
| S3 项目调度 | 项目级变化代次合并重复信号。普通材料编辑继续通知前端，混合、未知和执行写保守通知调度器。多项目的过期提示通过共享有界任务表轮转刷新，每个项目最多一个刷新，刷新占总名额至多向上取整的一半。轮换刷新与业务优先级，持续变更导致刷新未消费即过期时允许直接复核。批量读领域归属，释放登记库连接后检查启用状态 | [唤醒](../../../crates/adapters/src/performance/store_changes.rs) · [领域](../../../crates/adapters/src/domain_packages/project_scope.rs) · [调度](../../../crates/host/src/workspace/scheduler.rs) · [候选](../../../crates/host/src/workspace/runtime/ready.rs) |
| S4 驱动 | 按项目及独占根的驱动 ID 去重，候选页按游标轮转。各项目先获得一次机会，再给同项目其他根机会。第一项动作复用已读根，候选步骤、变更、确认和重试在一次限定读取中准备。提示缓存只存在于单次决策，提交、交接前释放，实际命令仍复核权限、版本、计划、租约、暂停、取消和容量 | [Core 驱动](../../../crates/core/src/workflow/execution/workflow_driving.rs) · [资源读取](../../../crates/adapters/src/storage/resource_commits/read.rs) · [任务回收](../../../crates/host/src/workspace/runtime/background.rs) |
| S5 验收 | 校验新建项目、未发布步骤、重放、超时、冲突、归档、重启、排空、独立根、领域启停、共享配额与离线矩阵。功能阶段仅做压测工具离线单元测试，性能结果单列 | [对象用例](../../../crates/adapters/src/storage/resource_commits/owners/tests.rs) · [Host 用例](../../../crates/host/src/diagnostics/active_frontend_performance.rs) · [离线工具](../../../tests/performance/test_scheduling_evidence.py) |

## 保留的安全路径

- 每轮仍遍历打开的引擎引用并核对领域启用状态。首次打开、引擎替换、存在会话或正在变化的写者计数需要直接复核。未能读取写者数量时禁止增加全局授权。派发前只额外回收无会话预留的已结束任务。
- 待处理提示最多复用 75 ms，空闲最多 1 秒。时间倒退、到达下一唤醒时间、项目变化或引擎替换使提示过期。供应商和上下文内存缓冲继续参与检查。通知、提示和游标均不能作为执行权凭据。
- 结构摘要不匹配、缺失汇总、失败、待核对、带工具调用的等待接纳或已停止分段仍可能触发项目完整快照。未按明确资源键限定的跨实例查询保留原路径。结构写、同实例写竞争、共享容量和物理存储开销仍存在。
- 各阶段的候选提示不能改变幂等键和外部副作用核对规则。服务调度、Docker、正式浏览器端到端与真实模型容量不在本次功能验收结论内。

## 功能验收结果

2026-12-26 在 main 工作区完成。下表各项均为 0 失败。没有执行 W1、W2、容量、吞吐或计时专项实验。

| 范围 | 通过 | 按标记忽略 |
|---|---:|---:|
| 适配器库和十组存储集成测试，默认 v66 | 434 | 10 |
| 适配器库和十组存储集成测试，开启 v68 | 434 | 10 |
| Host 调度、共享名额、事件与领域生命周期，每种布局 | 30 | 0 |
| Core 库 | 251 | 1 |
| v68 Release 编排 | 277 | 0 |
| 关闭内置工程扩展的纯 Host | 1 | 0 |
| 内置包安装与驱动入口，每种布局 | 24 个组合 | 0 |
| Python 离线工具回归 | 30 | 0 |

适配器数字包含 17 个对象存储用例。两种布局共用完全相同的两份内置包 ZIP，分别在独立数据根安装。编排和内置包矩阵覆盖调度和驱动改动，最后补充的材料审计事件过滤与释放缺口通知由随后重跑的两套存储和 Host 回归覆盖。另通过 rustfmt、工作区全目标 Clippy（启用适配器测试夹具，警告视为错误）、架构、默认配置、权限资产与文档检查。

## 功能验收方法

两个布局分别在临时目录创建项目，同一测试显式指定布局时以用例选择为准。数据集开关只在测试进程设置。内置包测试复用相同的两份 ZIP，实际安装软件开发与领域接入包，各检查三个独立入口的启动、规划及第一步。离线执行器不联系模型。复验的套件不累计为新增用例。

| 用例 | 可核对的行为 |
|---|---|
| 发布线程暂停，两个实例分别设置截止时间和供应商恢复时间 | 到期前、到期点与完整快照结果一致，先到期的信号不遮蔽下一时间。恢复发布前后结果相同，正常路径不组装整个实例 |
| 等待接纳、失败、缺失统计 | 普通控制步骤的等待接纳保留精简读取。携带工具回执、失败及统计缺失时走精确读取 |
| 一个决策读取四类事实 | 指定步骤、计划变更、确认及重试共同借用一次读连接，完整快照返回一致的内容和版本。作用域结束后能读到新的开始时间、步骤版本和重试见证。该次数只覆盖这组事实，不代表整个驱动 |
| 普通材料编辑、审计、事件缺口与重放 | 带 `context.revised` 和 `command_context` 的编辑仅通知读者。编辑补齐早期缺口时再次通知调度器。重放不重复发通知 |
| 两个根、会话和四领域 | 任务表拒绝相同驱动重复登记，独立驱动能够同时占用名额。排空期间两个控制流程均停留在队列，恢复后均完成，旧候选不新增事件。复核全局会话名额轮转、停止与恢复、四领域升级和卸载后准入 |
| 诊断工具 | 校验 16 种参数组合、种子身份、续接重叠不能掩盖另一条链断供、同一驱动的执行间隔和异步刷新计数。仅用内存样例与离线日志 |

主要入口如下。按需为前两条命令加上 `DEVDESK_SQLITE_OWNER_WAL=1`，关闭时清除该变量。命令只运行功能用例。

```sh
cargo test --offline --locked -p devdesk-adapters --features test-fixtures --lib --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test project_creation --test runtime_resources --test schema_contracts --test workflow_storage_scaling --test dataset_preflight --test read_models --no-fail-fast -- --test-threads=3
cargo test --offline --locked -p devdesk-host -- workspace::background:: workspace::ready:: event_hub:: scheduler_ service_scheduler_resumes workspace::adapter_injection_tests:: workspace::drain:: four_domains_run_concurrently --test-threads=2
cargo test --offline --locked -p devdesk-core --lib
DEVDESK_SQLITE_OWNER_WAL=1 cargo test --offline --locked -p devdesk-host --no-default-features -- pure_l0_host_runs_non_engineering_domain
DEVDESK_SQLITE_OWNER_WAL=1 cargo test --offline --locked --release -p devdesk-adapters --features test-fixtures --test orchestration -- --test-threads=4
python3 -B -m unittest discover -s tests/performance -p 'test_*.py'
```

[两包入口验收](../../../tests/entrypoints/package_driver_modes.py)单独选择离线的 `builtin_packages_run_in_every_driver_mode`。未运行其他显式忽略的用例，例如 Docker 真实环境、冻结外部负例、计时比例和资源开销实验。

## 压测设计与判定条件

[场景清单](../../../tests/performance/scheduling_evidence.py)仅输出参数。使用[联合前端入口](../../../tests/performance/joint_frontends.py)时区分打开项目数、实际驱动项目数和每项目独立根数，校验复用的种子身份。每组分别保留 0 和 100 个逻辑客户端。旧版默认两项目、热点及十项目入口继续可用。历史程序不识别自定义场景时需使用同一夹具补丁构建对照，保留二进制身份和配置，不跨布局复制数据根。

| 打开项目 | 驱动项目 × 每项目根数 | 排查目的 |
|---:|---|---|
| 1 | 1 × 1、1 × 4 | 单根开销与同项目独立根 |
| 2、10、50 | 2 × 2 | 固定四根，逐步增加空闲项目 |
| 10 | 10 × 1、10 × 4 | 每项目进展与公平性 |
| 100 | 10 × 4 | 大目录下少量活跃项目 |

跨领域调用沿用[独立服务场景](../../../tests/performance/host_tuning_services.py)，单独报告。保留 offered 窗口、提交计数、依赖接纳到后继派发、逐项目驱动次数、同一调度键间隔、读取借用次数和按逻辑工作流位置计算的供给缺口。新版本的调度键区分根，旧版按项目统计，跨版本应并看吞吐和依赖派发，不能直接把两种键的间隔当作同一指标。异步刷新时间单列，避免只看同步 tick 产生虚假改善。发生供给缺口、未观测根、业务失败或环境干扰时不得声称达标。

十项目先核对状态提交 ≥22 次/秒、提示均值 ≤5 ms、驱动均值 ≤82 ms、同口径间隔 ≤10 ms、每次驱动读连接借用均值 ≤25、依赖派发 P95 ≤200 ms、W1 读写 P95 各 ≤6.5 ms。后续目标依次为 ≥28、≤2、≤65、≤5、≤10、≤160、≤5。此处仅列诊断目标，不更改正式容量合同。
