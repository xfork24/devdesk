# P0–P5 实施和功能验收

2026-12-27，独立分支 `codex/catalog-and-workflow-latency`，基线 `2722865f9`。[原计划](PLAN.md)引用的[旧压测](../../benchmarks/sqlite-connections-2026-12-26/README.md)仅作背景。此次只做功能验证，未启动 W1、浏览器、稳态、容量试验或真实服务负载。未修改 main、存储版本、默认连接预算或历史数据。

## 实施边界

| 阶段 | 变更和约束 | 可复核证据 |
|---|---|---|
| P0 | 目录读记录实例、库摘要、版本、命中与拒绝原因。拆开装载、刷新、还原、容量估计、投影、指纹和索引。记录同一调度任务的抢占名额结果、占用、退避、回收、读取、接续与独立提交区间。保留原始 W1 序列 | [测量](../../../crates/adapters/src/performance/mod.rs)、[离线配对](../../../tests/performance/scheduling_evidence.py)、[离线用例](../../../tests/performance/test_scheduling_evidence.py) |
| P1 | 事件页、历史和工具摘要不取目录。选中调用详情后才还原并脱敏。普通 status 在原树范围和同一快照内按确切源裁剪步骤，批量查当前页引用。缺源、标签不全和完整详情使用同快照目录，Core 直接使用返回的显示事实 | [操作读取](../../../crates/adapters/src/workflow/operational_reads.rs)、[状态页](../../../crates/adapters/src/workflow/workflow_details.rs)、[Core 展示](../../../crates/core/src/workflow/reads/workflow_detail.rs) |
| P2 | 每个库的缓存按 catalog_clock 合并并发构建。普通等待者释放租约再等待，唤醒后重读，等待上限 2 秒。已有事务不能切换快照，可自行解析。旧读者不能覆盖较新版本。容量不足时按最近使用回收未固定的条目，保留 128 MiB 总量与 32 MiB 单项目录估算上限。每库至多一页显示定义，估算上限 128 KiB，计入同一预算。运行状态、审批和会话重新读取 | [缓存及测试](../../../crates/adapters/src/configuration/configuration_cache.rs)。预留量是序列化长度估算，不等于 RSS |
| P3 | 用借用字段校验头与实例，省去只为删除 steps 而做的复制。按 Engine 和实例复用依赖位置和反向索引，每次核对项目、计划、控制版本、图结构和步骤身份，按变化刷新候选。每个 Engine 最多保留 16 份，单份最多 1,024 个节点和 4,096 条边。每次决策批读步骤、变更、确认、重试见证，命令仍重验 | [候选索引](../../../crates/core/src/workflow/execution/driver_index.rs)、[流程头](../../../crates/core/src/workflow/evidence/workflow_commits.rs)。调试构建用同一快照完整枚举核对。仍需读取完整权威实例并线性核对，未引入新写点 |
| P4 | 成功自动接纳后，仅允许同根唯一、单依赖、自动的 control 后继尝试一次普通派发，重新确认 live、代次、计划、策略、状态与权限。保留两个命令、事务、回执和幂等键。25 ms 为软预算，超时交回项目队列。每项目最多 128 个待处理标识，去重、普通与接续交替、等待 200 ms 后优先，超额由持久候选补扫。沿用总体及项目名额限制和轮转 | [根驱动](../../../crates/core/src/workflow/execution/workflow_driving.rs)、[候选队列](../../../crates/host/src/workspace/runtime/ready.rs)、[入场及回收](../../../crates/host/src/workspace/runtime/background.rs)。提示没有执行权限，重启从持久状态恢复 |
| P5 | 连接池优先回收空闲副本，首个复用项目读句柄的排序保护最多 256 ms，仍可立即回收。保留 FIFO、代次复核、锁外关闭、读重试与写不重放。RPC 移交参数和结果的所有权，拆分准备、阻塞队列、准入、序列化、线程返回和客户端阶段 | [预算](../../../crates/adapters/src/storage/connection_pool/budget.rs)、[Host](../../../crates/host/src/main.rs)、[前台客户端](../../../tests/performance/joint_frontends.py) |

## 核心验收链路

- 摘要断言没有 `catalog.read` 或 `catalog.build`，混合分页保留调用元数据。状态用例检查 73 步分页覆盖和唯一性、同页命中前后逐字段相等、正常查询无全目录构造。既有用例涵盖归档、权限隔离、补偿、失败详情与会话。
- 缓存检查不同库、版本、引用和页成员隔离，冷读同时到达、构建失败及中断后重试、固定读者、陈旧发布、回滚和超大条目。连接检查最小预算、FIFO、超时取消和旧回收候选不能关闭新租约。
- 工作流用例注入充足和零预算，分别确认接续及让出。接纳后排空、两次提交之间真实暂停均保留前一步且不派发后继。覆盖人工确认、控制权撤回、子流程、重启、双根去重、跨项目轮转及四领域隔离。[工作流专项](../../../crates/adapters/tests/orchestration.rs)
- 验证 RPC 取消、写入幂等、错误诊断与 REST 共用调度。模拟连接断开，确认可选复用客户端不重发写入。离线用固定日志和临时 SQLite 检查均匀轮换、同根配对、重叠或缺失、重复接纳、截止仍未派发、逐请求差值及观察流量排除。

## 架构复核

- A1 平台只传递持久化事实、派发提示和精确版本的展示数据。完整目录及轻量标签都不能作为新写命令的授权依据。
- A2 只有原有资源命令执行接纳和派发。队列、索引、计时与观测无业务写权限。人审、未知副作用及外部执行保留原路径。
- A3 未新增 Agent 配置来源。复用当前项目设置、冻结计划、统一运行时和 Profile 校验，不更改 Agent、Harness、沙箱及权限选择优先级。

## 命令和结果

macOS arm64，Rust/Cargo 1.99.1，Python 3.15.3。使用新建临时数据集，默认 v66 清除 `DEVDESK_SQLITE_OWNER_WAL`，显式 v68 设为 `1`。两轮复用同一套测试，有些单元用例自建固定布局或不访问数据库。下表是执行次数，各行的复验有重叠，不累加为独立用例数。

| 套件 | v66 | 显式 v68 |
|---|---:|---:|
| 适配器库、读模型、并发、资源提交、工作流、Schema 与数据集 | 443 | 443 |
| 工作流专项 | 14 | 14 |
| Host 调度、恢复、历史与领域 | 53 | 53 |
| Core 库 | 263 | 263 |
| 主验收合计 | 773 | 773 |
| 最后改动专项复验，含新增的缓存、追踪和两次提交间暂停测试 | 37 | 37 |

主验收及专项复验无失败。仅运行下面选中的功能用例，跳过被忽略用例和大规模场景。37 项 Python 离线测试通过。静态检查覆盖整个 Rust 工作区。测试过程先发现了选样轮换在 50 项目时覆盖不足，改为每轮轮换方法。并发冷读测试的闭包借用编译错误已修复。

```bash
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 CARGO_NET_OFFLINE=true
# 下列 Rust 命令分别在两种布局下执行。主验收为实施中的检查点，追加用例由末轮专项覆盖。
cargo test --offline --locked -p devdesk-adapters --features test-fixtures --lib --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test project_creation --test runtime_resources --test schema_contracts --test workflow_storage_scaling --test dataset_preflight --test read_models --no-fail-fast -- --test-threads=2 --skip one_hundred --skip transaction_observation_profile --skip workflow_storage_growth_profile
cargo test --offline --locked -p devdesk-adapters --features test-fixtures --test orchestration -- workflow_status_pages workflow_status_includes rust_driver_ concurrent_driver_changes observations_never_dispatch inserting_a_node committed_native_action_recovers a_waiting_human_grant handback_to_rust scheduling_adoption workflow_confirmation_settles --test-threads=2
cargo test --offline --locked -p devdesk-host -- workspace::background:: workspace::ready:: event_hub:: scheduler_ service_scheduler_resumes workspace::adapter_injection_tests:: workspace::drain:: four_domains_run_concurrently workspace::tests:: workspace::configuration workspace::records::history_tests --test-threads=2 --skip one_hundred
cargo test --offline --locked -p devdesk-core --lib -- --test-threads=2 --skip one_hundred
DEVDESK_TRACE_RESOURCE_BYTES=1 cargo test --offline --locked -p devdesk-adapters --features test-fixtures --lib --test read_models --test orchestration -- configuration_cache:: performance::scheduler_trace performance::paths_keep connection_pool::budget rust_driver_ workflow_status_pages workflow_status_includes operational_tool_filter --test-threads=2
cargo test --offline --locked -p devdesk-host -- workspace::ready:: workspace::background:: scheduler_completes_two cancelled_read_scope an_idempotent_write rpc_diagnostics rest_submit_get_and_problems --test-threads=2
python3 -B -m unittest discover -s tests/performance -p 'test_*.py'
cargo fmt --all -- --check
cargo clippy --offline --locked --workspace --all-targets --features devdesk-adapters/test-fixtures -- -D warnings
./scripts/check/check-architecture.sh
python3 -B scripts/check/check-docs.py
git diff --check
```

## 合并及压测交接

2026-12-27，实施提交 `896150cba` 通过 `7a4ba06b2` 合入 main，已推送。随后用 main `f3d8d8c24` 和去除本轮 Rust 改动的同日对照版完成 release 构建。15:39 的首轮遭遇外部 Cargo 构建，已剔除。16:42 按要求停止压测和监测，未留下自动恢复任务。主矩阵 0/44，追加诊断 0/27，单因素拆解及稳态均未完成。没有可发布的新性能结论。

**等用户明确通知后再开始。** 按[复跑手册](BENCHMARK.md)重新确认版本、负载、空间和夹具，执行[逐轮清单](MATRIX.csv)。本节以下为待验事项。

1. 按原计划固定基线和优化构建，保持 96 连接预算。分开对比原 W1、`--uniform-methods`、相同种子 `--reverse-open`、独立 `--keep-alive`，并单独对照追踪开关。`DEVDESK_TRACE_RESOURCE_BYTES=1` 只用于诊断，序列化计数有成本，不进入主性能门禁。
2. `driver_intervals_us` 记录阶段和相对单调时钟起止，`offers_us` 记录相对时间、匿名任务摘要和结果。每条追踪分别最多 128 条，超出另计。`released` 是工作函数返回后的记录点，线程回收另计。`catalog_accesses` 最多 32 条。逐请求配对的客户端差值含 HTTP、日志和其他未覆盖环节。截止仍未派发、无法唯一配对分别留档。字段时间与精确提交可见时间分开解释。
3. 调度先验证无前台、再做混合负载。保留 10/50/100 项目、4/40 根、前台开关和多轮交错。按计划另测 96/192/384、后台 4/8/12 和稳态资源。CPU 栈、分配热点、真实连接复用、吞吐、延迟、FD、RSS 和公平性均待实测。额外缓存、回收顺序与接续策略都需要单因素证据。若没有收益应按原计划撤回。未改变当前默认值。
4. 未做历史迁移、全仓全部测试、真实 Agent/Docker 或浏览器端到端验收。没有用功能测试运行时间推断性能结果。按通知再启动压测，结论保存在 `docs/benchmarks/`。
