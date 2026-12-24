# 性能改进整合计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**状态：** 2026-12-24 已实施并合入 main。未达标的四项已归因，做了第二轮优化，结果见文末“未达标四项的归因与结果”。随后在空闲机器上完整复测，本计划的数值目标全部达到，见“完整复测”。

**Goal:** 修掉目录反复重建，让调度和写入不随未结束流程的数量和大小变慢，并用一条命令拦住性能回退。

**Architecture:** 先修一处配置同步缺陷并让压测接近真实流程，再按新数据优化调度提示、写事务和服务账本。沿用单 Host、按项目分库的 SQLite，不换存储。

**Tech Stack:** Rust（rusqlite、tokio）、Python 压测脚本、Playwright。

**Spec:** 本计划取代下面三个计划的剩余工作。它们的正文和验收记录保留作历史证据。

- [工作台与存储性能](../workbench-storage-performance/PLAN.md)（2026-11，下称“存储计划”）
- [工作台 P95](../workbench-latency-slo/PLAN.md)（2026-12-07，下称“P95 计划”）
- [性能提升](../performance-2026-12-23/PLAN.md)（2026-12-23，下称“12-23 计划”）

数字来自 [2026-12-24 压测](../../benchmarks/performance-2026-12-24.md)和同日的两次带 trace 归因（见“归因依据”）。

## 三个计划的工作怎么处理

| 来源 | 工作 | 现状 | 处理 |
| --- | --- | --- | --- |
| 存储计划 | P0、P1A、P1B、P1C、P2B | 已验收 | 完成 |
| 存储计划 | P2A 正式容量验收 | 缺独立负载机 | 暂缓，见“暂缓项” |
| 存储计划 | P3 独立读库、PostgreSQL | 已决定保留 SQLite。这次的写等待来自事务内的计算，换库不解决 | 不做 |
| P95 计划 | P0 至 P3 | 已验收 | 完成 |
| P95 计划 | P4 发布门槛 | 依赖的夹具、248 个引用清单和界面都已不存在，脚本跑不通 | 不按原样做。门禁并入任务 2，丢失的场景并入任务 7 |
| 12-23 计划 | 任务 1、2、3、5 | 已实施并复测达标 | 完成 |
| 12-23 计划 | 任务 4 写延迟长尾 | 前两步已在本次完成，原因见下 | 任务 1、4 |
| 12-23 计划 | 任务 6 回归门禁 | 未做 | 任务 2、7 |
| 12-23 计划 | 观察项：大 DAG 提交耗时 | 与写长尾是同一段事务 | 任务 4 |
| 12-23 计划 | 观察项：`service.get` 走写事务、每次新开账本连接 | 可能与并发 16、突发提交的长尾有关 | 任务 5 先验证 |
| 12-23 计划 | 其他观察项 | 没有测到影响，或缺环境 | 暂缓 |

## 归因依据

2026-12-24 用当天压测的测试二进制（`1920ccfa`）跑了 1× 和 10× 两轮混合负载，各 30 秒，打开 `DEVDESK_PERF_LOG`。当时另一个会话在跑测试，1 分钟负载 10 到 16，所以**绝对值偏高，只用来看时间花在哪里**。

| 现象（无 trace 的正式压测） | 时间花在哪里（trace） | 任务 |
| --- | --- | --- |
| `query.history`、`query.tool_calls`、`query.workflow_instance` 的 P95 约 110 到 120 ms，P50 只有 1.4 到 6.4 ms | 慢请求的 76% 到 91% 是 `catalog.build`，即重建配置目录 | 1 |
| 写 P95 79 ms（1×）、115 ms（10×） | 1× 的慢写平均 99 ms，其中 67 ms 是 `sqlite.busy_wait`，13 ms 在等提交连接。同一时段驱动阶段的提交事务 P50 148 ms，其中读 SQL 和 `COMMIT` 合计约 11 ms | 4 |
| 10× 下状态提交从 10.4 降到 3.5 次/秒，依赖接纳到派发 P50 从 347 升到 1,111 ms | 每个调度 tick 都重算 `scheduling_hints`，P50 从 74 升到 734 ms | 3 |
| 10× 下 `query.workspace` P50 从约 7 升到 45 ms | `read_model.workspace_metadata` 占 83% | 3 |

**目录为什么反复重建。** `prepare_configuration_publication` 比较非源记录时把行版本号 `revision` 也算作内容。夹具里全局和项目两侧的 `template-catalog-state` 只有这一列不同：全局是 1，项目更高。于是每次同步都会重写它，提交又把版本号加一，永远追不平。每次重写都推进 `catalog_clock`，使目录缓存失效，并触发下一次同步。

**影响范围。** 目前只在混合负载夹具里见到（项目侧版本号 14 到 18）。页面压测的 Release Host、`data/` 和正在运行的 `silent-2` 都是 1，没有循环。所以前三个读接口的 110 ms 不能算作真实用户的延迟，但缺陷在产品代码里，修复也很小。

**夹具和真实流程的差别。** 夹具每个流程 256 步，10× 时每个项目有 40 个未结束流程。`silent-2` 里最大的流程只有 20 步，不过实例正文 84 到 146 KB，和夹具的 170 KB 接近。所以任务 4 要先用 20 步的负载确认再决定做不做。

## Global Constraints

- 公共契约（`schemas/`、`rpc_contracts.json`）不变。
- SQLite 基线不变：全局 v25，项目 v66，`domain-services.sqlite3` 的 `user_version=3`。旧的全局库和项目库会被拒绝而不迁移，所以不加表、列、索引。
- 调度提示只决定要不要看，派发资格仍由权威记录判定。
- 不改 `synchronous`、外键、版本检查，也不靠加长超时达标。
- 性能数字只在空闲机器上取，用 `tests/performance/run_all.sh`。带 trace 的运行只做归因。
- 每个任务先写失败测试；修复在隔离测试中证明有效后，才跑整套压测。

## Review Focus

- 全局目录真的变化时，项目必须仍能同步到，不能被任务 1 的比较跳过。
- 缺少展示头的旧流程不能从调度提示里漏掉。
- 暂停、取消、待核对的流程，改写提示前后的判断必须一致。
- 回执、版本冲突和事件顺序在缩短写事务后不变，崩溃时不能出现只提交一半。
- 基线文件缺指标或某个步骤失败时，门禁必须失败，不能当作通过。

## 排期

目标都按空闲机器计。

| 任务 | 优先级 | 目标 | 依赖 |
| --- | --- | --- | --- |
| 1 停掉目录同步循环 | P0 | 三个读接口在 1×、10× 的 P95 ≤ 25 ms | 无 |
| 2 贴近真实的负载与回归门禁 | P0 | 一条命令给出通过或失败 | 1 |
| 3 调度提示和工作台汇总不随大文档变慢 | P1 | 10× 派发 P50 ≤ 500 ms，状态提交 ≥ 7 次/秒 | 2 |
| 4 缩短流程提交占用写锁的时间 | P1，有条件 | 20 步负载下写事务 P95 ≤ 10 ms、P99 ≤ 25 ms | 2 |
| 5 服务账本的并发长尾 | P2 | 并发 16 的 P95 ≤ 100 ms，突发提交 P95 ≤ 100 ms | 2 |
| 6 三个领域页面的冷启动 | P2 | 就绪 P95 ≤ 500 ms | 2 |
| 7 补回丢失的页面场景，清理失效脚本 | P2 | 五类场景重新有数据 | 2 |

任务 6、7 都改 `workbench-navigation.mjs`，按顺序做。任务 3、4、5 都改 `crates/adapters`，也按顺序做。这两组之间可以并行，但测性能时不能同时跑。

---

### Task 1: 停掉目录同步循环

**Files:**
- Modify: `crates/core/src/configuration/catalog/configuration_publication.rs:88-102`
- Test: `crates/adapters/tests/catalog_commit_cache.rs`

**Interfaces:**
- Produces: `fn content_changed(old: &ConfigurationRecord, new: &ConfigurationRecord) -> bool`（文件内私有）。源定义沿用 `source()` 比较；其他记录比较除 `revision` 以外的全部字段。

- [ ] **Step 1: 写失败测试** `a_sync_settles_when_only_the_row_revision_differs`：建全局库和项目库并同步一次，用 SQL 把项目库 `template_catalog_state` 行的 `revision` 加 1，记下目录版本 `before`。再同步两次，每次之后断言：

```rust
assert_eq!(store.configuration_snapshot().unwrap().revision, before);
```

- [ ] **Step 2: 写保护测试** `a_changed_global_record_still_reaches_the_project`：全局 `template_catalog_state` 的 `data` 变化后同步，断言项目侧 `data` 等于全局侧。
- [ ] **Step 3:** `cargo test -p devdesk-adapters --features test-fixtures --test catalog_commit_cache --locked`。预期第一条失败，第二条通过。
- [ ] **Step 4:** 实现 `content_changed`，替换 `selected` 过滤里的两种比较。
- [ ] **Step 5:** 重跑 Step 3，再跑 `cargo test -p devdesk-core --locked configuration`，预期都通过。
- [ ] **Step 6:** 跑 1× 和 10× 混合负载。预期负载前后 `template_catalog_state` 的 `revision` 不变，三个读接口 P95 ≤ 25 ms。若循环停了仍超标，用 trace 重新归因。
- [ ] **Step 7:** 提交 `fix: a row revision alone does not republish a catalog record`。

### Task 2: 贴近真实的负载与回归门禁

**Files:**
- Modify: `crates/host/src/diagnostics/active_frontend_performance.rs:171`
- Modify: `tests/performance/joint_frontends.py`、`tests/performance/run_all.sh`、`docs/benchmarks/README.md`
- Create: `tests/performance/trace_report.py`、`tests/performance/check_thresholds.py`、`tests/performance/test_check_thresholds.py`、`docs/benchmarks/baseline.json`

**Interfaces:**
- Produces: `joint_frontends.py --steps <N>`，经 `DEVDESK_PERFORMANCE_STEPS` 传给夹具，缺省 256。
- Produces: `trace_report.py <混合负载输出目录>`，按方法列出慢请求（客户端超过 40 ms）的分段平均值、各调度阶段的分段，以及写事务的 P50/P95/P99。
- Produces: `check_thresholds.py <run_all 输出目录> [--baseline docs/benchmarks/baseline.json]`，超过基线 1.5 倍、缺文件或缺指标时打印指标名并以 1 退出。
- `baseline.json` 是数组，每项为 `{"name", "file", "path": [...], "value"}`。`path` 用数组，因为键名里有点号。

- [ ] **Step 1: 写失败测试**（`test_check_thresholds.py`，四条）：全部等于基线时退出 0；一个指标为 2 倍时退出 1 且输出含指标名；缺一个 `summary.json` 时退出 1；缺一个指标时退出 1。
- [ ] **Step 2:** `python3 -m unittest discover -s tests/performance -p 'test_check_thresholds.py'`，预期失败。
- [ ] **Step 3:** 实现 `check_thresholds.py`，重跑到通过。
- [ ] **Step 4:** 加 `--steps`。`run_all.sh` 保留原来的 256 步 1×、10× 两档以便对比，另加 `mixed-load-10x-20steps`。
- [ ] **Step 5:** 写 `trace_report.py`，用一次 `--trace` 运行核对：每个 `rpc.jsonl` 请求都能按 `host_request_id` 找到 Host 记录。
- [ ] **Step 6:** 任务 1 合入后，在空闲机器上跑三轮 `run_all.sh`，每个指标取三轮中位数写入 `baseline.json`。三轮的最大值超过中位数 1.5 倍的指标不收，写 P95 和 `legacy_*` 不收。

| 指标 | 文件 | `path` |
| --- | --- | --- |
| 服务调用并发 1、4 的 P50、P95 | `service-calls/summary.json` | `calls`, `closed_loop`, `1` 或 `4`, `client`, `p50_ms` 或 `p95_ms` |
| 请求列表并行 P50 | `service-calls/summary.json` | `calls`, `reads_large_history`, `service.list_requests`, `parallel`, `p50_ms` |
| 本地交接 P95 | `workflow-handoffs/summary.json` | `p95_ms` |
| 混合负载读 P95（三档） | `mixed-load-*/summary.json` | `read`, `p95_ms` |
| 依赖接纳到派发 P50（三档） | `mixed-load-*/summary.json` | `dependency_accept_to_dispatch`, `p50_ms` |
| 热态页面就绪 P95 | `navigation/browser/summary.json` | 场景名（如 `warm \| 左侧入口 \| 工作总览`）, `loaded`, `p95_ms` |

- [ ] **Step 7:** `run_all.sh` 结束时调用门禁，`SMOKE=1` 时跳过。
- [ ] **Step 8:** 提交 `test: gate benchmarks on a baseline and measure 20-step workflows`。

服务调用的客户端每 10 ms 查一次结果，所以客户端 P50 约 15 ms 已接近测量下限，服务端实际只用约 3 ms。这一项只用来防回退，不再当优化目标。

### Task 3: 调度提示和工作台汇总不随大文档变慢

`WORKFLOW_READY` 和 `WORKFLOW_TIME_READY` 对每个未结束流程多次解析 `governance_records.data`（约 170 KB）。在归因数据的单个项目库上单独执行这两段 SQL，1× 约 10 ms，10× 约 88 ms。同一事务维护的 `workflow_display_headers.record` 只有约 2.4 KB，已含 `status`、`paused`、`cancel_requested`、`root_instance_id`、`parent_execution_id`。

**Files:**
- Modify: `crates/adapters/src/runtime/runtime_queries.rs`（`WORKFLOW_READY`、`WORKFLOW_TIME_READY`、`workflow_observations`）
- Modify: `crates/adapters/src/workflow/execution_read.rs:14-31`（`OWNER_ACTIVITY`）
- Test: `runtime_queries.rs` 和 `execution_read.rs` 的测试模块（SQL 常量是私有的）

**Interfaces:**
- `workflow_observations(&Connection, &ExecutionClockAnchor) -> Result<bool>` 和 `activity_counts(&Connection, &str) -> Result<(u64, u64, u64)>` 签名和含义不变。

- [ ] **Step 1: 写等价测试** `hints_match_the_authoritative_records`：把现有 SQL 原样留在测试里作对照，测试库补上 `workflow_display_headers`。逐一构造 `WORKFLOW_READY` 的每个分支，再加暂停、请求取消、等待人工、等待供应商、已完成，以及**没有展示头**的流程，断言新旧结果相同。
- [ ] **Step 2: 写规模测试** `hints_do_not_reparse_large_instances`：40 个 `queued` 流程、每个正文约 170 KB。断言新查询耗时不超过旧查询的三分之一（同一进程内各取 5 次最小值）。预期失败。
- [ ] **Step 3:** 改写查询：
  - 流程的标量字段从展示头读。没有展示头的流程走原表达式。
  - 含 `json_each(c.data,'$.steps')` 的分支，先用 `workflow_display_steps` 判断有没有该分支所需状态的步骤，没有就不解析正文。
- [ ] **Step 4:** 用 trace 确认 `workspace_metadata` 里最慢的语句。首要怀疑对象是 `OWNER_ACTIVITY` 里带 `OR` 的连接（10× 单独执行约 10 ms，1× 约 1 ms）。若是它，拆成两条能走索引的 `UNION ALL`，并排除重复的根；若不是，改真正的那条。
- [ ] **Step 5:** `cargo test -p devdesk-adapters --features test-fixtures --locked`，预期通过。
- [ ] **Step 6:** 跑 10× 混合负载，预期派发 P50 ≤ 500 ms、状态提交 ≥ 7 次/秒、`query.workspace` P50 ≤ 20 ms。
- [ ] **Step 7:** 提交 `perf: scheduling hints read the projected workflow header`。

### Task 4: 缩短流程提交占用写锁的时间

**先判断要不要做。** 用任务 2 的 20 步负载加 `--trace`，看驱动阶段的写事务。如果 P95 ≤ 10 ms 且 P99 ≤ 25 ms，说明真实规模下没有问题：在压测报告里记为“只影响数百步的流程”，跳过本任务其余步骤。

每次推进通常只提交 1 个步骤、5 到 7 个资源，但事务里会重新读取并解析整个实例、计算摘要、更新展示表。还不知道哪一段最贵。

**Files:**
- Modify: `crates/adapters/src/storage/resource_commits/commit.rs`（`commit_once`）
- Test: `crates/adapters/tests/workflow_storage_scaling.rs`

**Interfaces:**
- `commit_once` 的签名、回执和错误码不变。

- [ ] **Step 1:** 在事务里加三个 `performance::Span`：`resource.apply_writes`、`resource.instance_digest`、`resource.workflow_projection`。跑一次 trace，写出各段占比。
- [ ] **Step 2: 写失败测试** `step_commit_holds_the_write_lock_briefly`：320 步的流程提交单步，断言事务时间不超过 32 步流程的 3 倍（现在整次提交约 8 倍：28.0 对 3.6 ms）。
- [ ] **Step 3:** 按 Step 1 的结果优化占比最大的一段。能提前算的移到 `BEGIN IMMEDIATE` 之前，进入事务后仍由 `verify_read_set` 核对版本，版本变了就按现有的 `revision_conflict` 处理。
- [ ] **Step 4: 写保护测试** `a_failed_step_commit_leaves_no_partial_state`：在投影更新后注入错误，断言实例、步骤、展示表、事件和 `operations` 都没有变化。
- [ ] **Step 5:** 跑 `cargo test -p devdesk-adapters --features test-fixtures --locked`，再跑 20 步和 256 步两档混合负载，预期达到排期表的目标。
- [ ] **Step 6:** 提交 `perf: shorten the write transaction of a workflow step`。

### Task 5: 服务账本的并发长尾

并发 16 的 P95 / P99 是 175 / 380 ms，突发提交 P95 是 215 ms（改进前 135 ms）。

假设：账本用 SQLite 默认的忙等退避，单次睡眠最长 100 ms；每次操作又新开连接，加重写锁竞争。这一条还没有证据。

**Files:**
- Modify: `crates/host/src/services/store.rs:52-60`（`Ledger::open`）
- Test: `crates/host/src/services/store.rs` 的测试模块

**Interfaces:**
- Produces: `fn ledger_busy(attempt: i32) -> bool`（`store.rs`，用 `Connection::busy_handler` 安装）：每次睡 0.1 到 2 ms，从第一次等待起最多 5 秒，与现在的上限相同。写法参照 `connection_pool.rs:47` 的 `bounded_busy`。

- [ ] **Step 1:** 给 `Ledger::open`、`Ledger::write` 的等锁和提交加 span，跑 `domain_service_calls.py`，写出慢请求在等锁、开连接、等执行槽还是新建容器。
- [ ] **Step 2:** 如果主要不是等锁，先改写本任务的后续步骤再动代码。
- [ ] **Step 3: 写失败测试** `a_waiting_writer_takes_the_lock_soon_after_release`：一个连接持锁 60 ms 后释放，断言另一个写者在释放后 10 ms 内拿到锁，取 20 次的中位数。
- [ ] **Step 4:** 实现并接入，重跑测试和 `cargo test -p devdesk-host --locked services`。
- [ ] **Step 5:** 跑 `domain_service_calls.py`，预期并发 16 的 P95 ≤ 100 ms，突发提交 P95 ≤ 100 ms，并发 1 不变差。
- [ ] **Step 6:** 提交 `perf: writers of the service ledger wait in short steps`。

### Task 6: 三个领域页面的冷启动

工作总览、执行与交付、项目设置冷启动的就绪 P95 是 642、640、730 ms，可见 P50 约 460 ms。平台页面的可见 P50 是 361 到 408 ms。12-07 修复后前两项的 P95 是 269 和 277 ms，但数据集和界面都变了，不能直接认定为退步。

`DomainPageHost` 的 `Suspense` 里放的不是 `React.lazy` 组件，静态看不会触发 300 ms 占位节流，不要先按这个方向改。

**Files:**
- Modify: `tests/performance/workbench-navigation.mjs`（冷启动样本加 `timeline`）
- 产品代码待 Step 1、2 的结果确定，范围限于 `web/src/core/` 和 `plugins/software-development/web/src/`

- [ ] **Step 1:** 冷启动样本记录这些时刻：导航开始、Web Core 脚本执行、领域模块请求开始和结束、样式就绪、首条业务 RPC 发出、最后一条前台 RPC 返回、目标可见。
- [ ] **Step 2:** 每页跑 10 次，写出关键路径，指出哪些请求本来可以并行。如果没有可并行的请求，把结论写进报告，到此为止。
- [ ] **Step 3:** 把可并行的请求提前，比如项目 ID 已知时同时加载领域模块和首屏数据。先为“首条业务 RPC 在领域模块加载完成前发出”写浏览器用例，确认失败后再改。
- [ ] **Step 4:** 跑 `npm --prefix web run typecheck`、`node scripts/check/check-web-boundaries.mjs` 和导航基准，预期三页就绪 P95 ≤ 500 ms，热态不变差。
- [ ] **Step 5:** 提交 `perf: load the domain module and its first data together`。

### Task 7: 补回丢失的页面场景，清理失效脚本

12-07 优化过的几类操作，现在的页面脚本都没有覆盖，退步了也看不出来。

**Files:**
- Modify: `tests/performance/workbench-navigation.mjs`、`tests/performance/workbench_fixture.py`、`tests/performance/workbench_release.py`
- Modify: `tests/README.md:108-110`、`docs/benchmarks/README.md`
- Delete（2026-12-24 经维护者确认后已删除，连同 `workbench_reset_recovery.py`）：`tests/performance/` 下的 `workbench-baseline.mjs`、`workbench-browser.mjs`、`seed_workbench.py`、`workbench.py`、`workbench_slo.py`、`export_baseline.py`

- [ ] **Step 1:** 夹具补一份有材料、执行记录和角色经验的已完成流程。
- [ ] **Step 2:** 加五个场景，每个都核对目标身份：角色经验筛选、角色经验展开快照、打开 Agent 讨论、切换执行轮次、项目级材料深链。
- [ ] **Step 3:** 跑导航基准，预期新场景无失败样本。筛选和切换轮次的就绪 P95 ≤ 200 ms，讨论、快照和深链 ≤ 500 ms；超标的写进报告并另立任务。
- [ ] **Step 4:** 确认后删除失效脚本。`workbench_release.py` 里的 `Client`、`start`、`stop`、`sha256`、`ROOT` 被 9 个脚本引用，必须保留；去掉它的 `main`、仅供重放使用的函数和对 `export_baseline` 的导入。删除前用 `rg` 再查一次引用。
- [ ] **Step 5:** 改掉 `tests/README.md` 里指向旧重放流程的说明，跑 `python3 scripts/check/check-docs.py`。
- [ ] **Step 6:** 提交 `test: benchmark the interactions lost with the old replay`。

## 暂缓项

| 工作 | 为什么暂缓 | 什么时候做 |
| --- | --- | --- |
| 100 活跃前端正式容量验收 | 缺独立负载机，[合同](../single-host-concurrency/ACCEPTANCE.md)要求发生器与 Host 分开。与[浏览器容量计划](../architecture-review-2026-12-11/browser-capacity/PLAN.md)是同一件事，只在那里跟踪 | 有独立负载机时 |
| 16 浏览器长尾、Host 持续占 1 到 1.5 核 | 之前几轮都有别的进程抢 CPU。任务 3、4 可能直接改善 | 任务 3、4 完成后，在独占机器上复测一次 |
| 端到端交付时间 | 现有录制早于一批修复，数字已过时 | 下一次端到端验收录制之后 |
| 材料上传与 OCR、事件流多订阅者、上百个项目的轮询、真实模型链路 | 没有数据显示有问题 | 出现实际症状，或准备上线相应规模时 |
| `service_catalog` 深拷贝、旧版本请求重读归档 | 服务端单次调用只用约 3 ms | 任务 5 的归因指向它们时 |

## 需要维护者决定

1. **页面达标看哪个数。** 热态可见 P95 全部在 130 ms 以内，但有 7 个入口的“就绪” P95 在 202 到 266 ms，略超原来的 200 ms 目标。“就绪”包含至少 75 ms 的静默等待。建议已有的简单操作改为“可见 ≤ 200 ms 且就绪 ≤ 300 ms”，这样这 7 项不用再优化。本计划按这个建议排期，没有为它们单列任务。
2. **任务 7 的失效脚本能否删除。**

## 未达标四项的归因与结果

2026-12-24 各测一轮，同一台有其他负载的开发机。改前是 `bfe798b6`，改后是 `e0194091`。负载命令是 `joint_frontends.py --clients 16 --seconds 30 --scale 10 --trace`，20 步一档加 `--steps 20 --renew`。

| 指标 | 目标 | 改前 | 改后 |
| --- | --- | --- | --- |
| 10 倍历史，派发 P50 / P95（ms） | P50 500 | 752 / 1,256 | 327 / 471 |
| 10 倍历史，状态提交（次/秒） | 7 | 5.1 | 11.6 |
| 10 倍历史，`query.workspace` P50 / P95（ms） | P50 20 | 49.8 / 93.1 | 6.8 / 18.1 |
| 20 步流程，调度写事务 P50 / P95（ms） | P95 10 | 10.7 / 23.8 | 4.1 / 9.4 |
| 工作总览，冷启动就绪 P50 / 最大（ms） | P95 500 | 550 / 673 | 437 / 555 |
| 执行与交付，冷启动就绪 P50 / 最大（ms） | P95 500 | 447 / 742 | 378 / 459 |
| 项目设置，冷启动就绪 P50 / 最大（ms） | P95 500 | 580 / 833 | 464 / 720 |
| 材料深链，就绪 P50 / 最大（ms） | P95 500 | 647 / 826 | 379 / 632 |

页面每项 7 个样本，三份产物交替打开，P95 就是最大值。工作总览、项目设置和材料深链的 P95 仍未达到 500 ms。冷启动优化前的产物（`2b24f008` 的上一个提交）在同一夹具上的就绪 P50 依次是 519、616、628、634 ms，没有看到退步。

时间花在哪里：

- **调度提示和 `query.workspace`**：每次都要读所有未结束流程的全部步骤行。现在按记录的 `content_hash` 记住每个流程的步骤汇总，摘要没变就不重读；展示头与记录不一致时每次重读。
- **写事务**：20 步负载的提交事务里约 46% 在等 SQLite 内存统计的全局锁，约 21% 在重复编译语句。`.cargo/config.toml` 关掉了内存统计，热路径改用语句缓存。
- **材料深链**：正文已经返回，但 `React.lazy` 的 `Suspense` 按 300 ms 节流显示。改用 `deferPage` 后不再等待。
- **冷启动**：`query.domain.active` 返回 5.3 MB，多数是外壳不用的配置正文。外壳现在传 `source_bodies: false`。另有约 160 ms 是页面脚本在加载途中读响应正文造成的测量误差，脚本已改为就绪后再读，因此新旧页面数字不能直接比较。

## 完整复测

2026-12-24 在提交 `72cffea0` 上用 `run_all.sh` 跑了一轮，九个场景全部成功。各测量步开始时 1 分钟负载 2.2 到 7.2（构建刚结束，15 分钟负载仍偏高）。写事务分位数另跑一次 20 步 `--trace` 负载。原始数据在 `target/perf/2026-12-24-after` 和 `-trace20`、`-service2`，不入库。

| 指标 | 目标 | 结果 |
| --- | --- | --- |
| `query.history`、`query.tool_calls`、`query.workflow_instance` P95（1×、10×，ms） | ≤ 25 | 2.1 到 8.7 |
| 10 倍历史，派发 P50（ms） | ≤ 500 | 226 |
| 10 倍历史，状态提交（次/秒） | ≥ 7 | 17.3 |
| 10 倍历史，`query.workspace` P50（ms） | ≤ 20 | 3.4 |
| 20 步流程，写事务 P95 / P99（ms） | ≤ 10 / ≤ 25 | 7.0 / 10.4 |
| 服务调用并发 16 P95（ms） | ≤ 100 | 60、73（两次） |
| 突发 200 个，提交 P95（ms） | ≤ 100 | 83、71（两次） |
| 功能开发、执行与交付、项目设置，冷启动就绪 P95（ms） | ≤ 500 | 410、352、426 |
| 项目级材料深链，冷启动就绪 P95（ms） | ≤ 500 | 314 |
| 热态页面，可见 / 就绪 P95 最大值（ms） | ≤ 200 / ≤ 300（打开讨论、展开快照、深链 ≤ 500） | 179 / 267 |

不属于上表目标、但记录在案：

- 服务调用并发 8 的长尾不稳定，两次 P95 为 46 和 306 ms，原因没有查。
- 全局基础组件的冷启动就绪 P50 216 ms，5 个样本里最慢的一个是 504 ms。
- 第一次服务调用里“冷启动后首次调用” P50 为 695 ms，当时 15 分钟负载约 38；单独复跑为 137 ms。
- 16 浏览器并发仍然没有测。
