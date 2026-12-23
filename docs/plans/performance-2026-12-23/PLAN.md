# 性能提升计划（2026-12-23）

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 领域服务单次调用从约 100 ms 降到 25 ms 以内，并发下不再反复重建容器，请求列表耗时不随历史量增长，全局页面首次打开不再多等 300 ms。

**Architecture:** 调度器保留 100 ms 兜底轮询，另加事件唤醒；执行并发数和容器池上限取同一个值；请求列表让索引直接给出倒序，不再临时排序。

**Tech Stack:** Rust（tokio、rusqlite）、Docker 领域 worker。

本计划的行号对应 `main` 的 `ea3a5a81`；性能数字测于 `f34bcaf3`。

**Spec:** [性能测试报告](../../benchmarks/performance-2026-12-23.md)。基线数字都出自该报告。

## Global Constraints

- 公共契约（`schemas/`、`rpc_contracts.json`）不变。
- `domain-services.sqlite3` 只做增量迁移（当前 `user_version=2`），已有数据不能丢。
- 每个任务改完后用同一台空闲机器跑 `tests/performance/run_all.sh`，和报告基线对比。

## Review Focus

- 调度器正忙时到达的唤醒不能丢。
- 多个领域包同时高并发时，容器总数仍受 `POOL_MAX_TOTAL` 约束。
- 迁移旧账本后，列表分页游标仍按 rowid 倒序、不重不漏。
- `requester` 只能看到自己的请求，拆分查询后不能放宽。
- Docker 不可用时唤醒不能变成忙循环。

## 排期

| 任务 | 优先级 | 依据 | 目标 |
| --- | --- | --- | --- |
| 1 事件唤醒调度器 | P0 | 串行调用 102 ms 里 87 ms 在排队，执行只占 3 ms | 排队 P50 ≤ 15 ms |
| 2 并发数与容器池对齐 | P0 | 并发 4 时 P95 从 116 跳到 330 ms，新建 8 个容器；突发 200 个排队 P95 5.9 s | 并发 4 的 P95 ≤ 150 ms，新建容器 ≤ 4 |
| 3 请求列表去掉临时排序 | P0 | 2,336 条时 16 并发 P50 422 ms、38 次/秒 | 大小历史量的 P50 之比 ≤ 1.2 |
| 4 定位写延迟长尾 | P2 | 同机对照：超过 100 ms 的写请求旧代码 0/288，当前 7/288；写 P95 两者相当 | 找到这些请求在等什么 |
| 5 全局页面不等占位节流 | P1 | 首次打开约 370 ms 可见，其中约 300 ms 是 React 节流 | 可见 P50 ≤ 150 ms |
| 6 性能回归门禁 | P1 | 旧页面脚本已失效很久没人发现 | 一条命令给出通过或失败 |

---

### Task 1: 事件唤醒调度器

**Files:**
- Modify: `crates/host/src/main.rs:53-66`（`App` 增加字段）
- Modify: `crates/host/src/services/runner.rs:15-20`（`schedule` 的等待和任务收尾）
- Modify: `crates/host/src/services/mod.rs:314`（`dispatch`，本地、HTTP、REST、试点都经过它）

**Interfaces:**
- Produces: `App::service_wake: tokio::sync::Notify`；`async fn next_tick(wake: &Notify, period: Duration)`（`runner.rs`）。

- [ ] **Step 1: 写失败测试**（`runner.rs` 的测试模块）

```rust
#[tokio::test(start_paused = true)]
async fn a_wake_sent_before_the_wait_is_not_lost() {
    let wake = tokio::sync::Notify::new();
    wake.notify_one();
    let began = tokio::time::Instant::now();
    next_tick(&wake, Duration::from_secs(60)).await;
    assert_eq!(began.elapsed(), Duration::ZERO);
}
```

- [ ] **Step 2:** `cargo test -p devdesk-host --locked a_wake_sent_before_the_wait_is_not_lost`，预期编译失败（`next_tick` 未定义）。
- [ ] **Step 3:** 实现 `next_tick`（`tokio::select!` 等 `sleep(period)` 或 `wake.notified()`），`schedule` 里用它替换固定 `sleep`。`dispatch` 在 `service.submit`、`service.respond`、`service.cancel` 成功返回后调 `notify_one()`；`spawn_blocking` 的执行任务结束时也调一次，让空出的槽立即接下一个。执行失败的请求仍按 `retry_delay_ms` 推后，不会因唤醒而忙循环。
- [ ] **Step 4:** 重跑测试，预期通过。
- [ ] **Step 5:** 跑 `domain_service_calls.py --concurrency 1`，预期 `closed_loop.1.server.queue.p50_ms` ≤ 15。
- [ ] **Step 6:** 提交 `perf: wake the service scheduler on new work instead of waiting for the tick`。

### Task 2: 执行并发数与容器池对齐

现在执行槽固定 4 个（`runner.rs:49`），每个领域包只保留 2 个空闲容器（`worker.rs:38`），所以并发 4 时每批结束都销毁 2 个、下一批再新建。两个值都是平台自己设的上限，改为同一个可配置值。

**Files:**
- Modify: `crates/adapters/src/domain_packages/worker.rs:36-40,81-91`
- Modify: `crates/host/src/services/runner.rs:49`
- Modify: `crates/host/src/services/store.rs:182`（`runnable` 的 `LIMIT 16`）

**Interfaces:**
- Produces: `pub fn service_concurrency() -> usize`（`worker.rs`）：读环境变量 `DEVDESK_SERVICE_CONCURRENCY`，缺省取 `std::thread::available_parallelism()`。`PoolConfig::default().max_per_package` 和调度器都用它。

- [ ] **Step 1: 写失败测试**（`worker.rs` 测试模块）

```rust
#[test]
fn the_pool_keeps_one_idle_worker_per_execution_slot() {
    assert_eq!(PoolConfig::default().max_per_package, service_concurrency());
    assert!(service_concurrency() <= POOL_MAX_TOTAL);
}
```

- [ ] **Step 2:** `cargo test -p devdesk-adapters --locked the_pool_keeps_one_idle_worker_per_execution_slot`，预期失败。
- [ ] **Step 3:** 实现 `service_concurrency`（结果限制在 1..=`POOL_MAX_TOTAL`）并接到两处。`runnable` 的取数上限改为不小于并发数。
- [ ] **Step 4:** 重跑测试，预期通过。
- [ ] **Step 5:** 跑 `domain_service_calls.py`，预期并发 4 的客户端 P95 ≤ 150 ms、`containers_created` ≤ 4；同时记录 `docker stats` 里空闲 worker 的内存占用，写进报告。
- [ ] **Step 6:** 提交 `perf: keep as many idle domain workers as the scheduler runs`。

### Task 3: 请求列表去掉临时排序

当前语句带 `(?2 IS NULL OR owner=?2)`，查询计划是 `USE TEMP B-TREE FOR ORDER BY`，每次都要把该范围下全部请求的正文复制出来排序。

**Files:**
- Modify: `crates/host/src/services/store.rs:78-90`（迁移到 `user_version=3`）
- Modify: `crates/host/src/services/store.rs:226-245`（`list`）

**Interfaces:**
- Produces: 索引 `visibility_scope ON requests(scope)`（SQLite 索引自带 rowid）；`list` 签名不变，内部按 `owner` 有无分成两条语句 `LIST_ALL`、`LIST_OWNED`。

- [ ] **Step 1: 写失败测试**：建账本后对两条语句执行 `EXPLAIN QUERY PLAN`，断言结果不含 `TEMP B-TREE`。
- [ ] **Step 2:** `cargo test -p devdesk-host --locked list_statements_read_the_index_in_order`，预期失败。
- [ ] **Step 3:** 加迁移和两条语句。`LIST_ALL` 写 `FROM requests INDEXED BY visibility_scope WHERE scope=?1 AND rowid<?2 ORDER BY rowid DESC LIMIT ?3`，否则规划器仍可能选 `visibility`。`LIST_OWNED` 用 `visibility(scope,owner)`。
- [ ] **Step 4:** 重跑测试，再跑 `cargo test -p devdesk-host --locked composition_tests`，预期都通过。
- [ ] **Step 5:** 跑 `domain_service_calls.py`，比较 `reads_small_history` 和 `reads_large_history` 的 `service.list_requests.parallel.p50_ms`，预期比值 ≤ 1.2。若仍超，说明还有别的线性开销，先用采样分析定位。
- [ ] **Step 6:** 提交 `perf: list service requests in index order`。

### Task 4: 定位写延迟长尾

同机交替运行 12-07 的 `dfdeec43` 和当前代码（1×，各 3 轮）：写 P95 旧 46 到 68 ms，当前 45 到 63 ms，所以 12-07 报告里的 33 ms 不是退步的证据。差别只在最尾部：当前代码 288 次写里有 7 次超过 100 ms，最大 174 ms；旧代码最大 77 ms。

- [ ] **Step 1:** 用 `joint_frontends.py --clients 16 --seconds 30 --read-rps 32 --write-rps 3.2 --scale 1 --trace` 跑到出现超过 100 ms 的写请求。
- [ ] **Step 2:** 按 `sqlite.busy_wait`、`resource.sql_transaction` 分段，写出这些请求在等什么。
- [ ] **Step 3:** 若等待来自代码新增的写事务或后台任务，另开任务；否则在报告里记为已知长尾。

### Task 5: 全局页面首次打开不等占位节流

`CorePages` 用 `React.lazy` 加 `Suspense`。React 19 显示占位后至少过 300 ms 才换成内容，即使代码块几十毫秒就到了。仓库里的 `deferPage`（`web/src/sdk/deferred-page.tsx`）不走 Suspense，`preload()` 完成后首次渲染就是内容。

**Files:**
- Modify: `web/src/core/DomainWorkbench.tsx:70-72,1000-1007`
- Test: `tests/browser/kernel/core-workbench.spec.ts`

**Interfaces:**
- Produces: `const { Page: CorePages, preload: preloadCorePages } = deferPage(...)`（`DomainWorkbench.tsx` 内部）。

- [ ] **Step 1: 写失败测试**：工作台载入完成后，用 `MutationObserver` 记录“正在读取工作台…”和“正在载入页面…”是否出现过；点“全局设置”，等“设置”标题，断言两句都没出现。
- [ ] **Step 2:** 按 `tests/browser/playwright.config.ts` 跑这条用例，预期失败。
- [ ] **Step 3:** 用 `deferPage` 替换这处 `lazy`，工作台首次渲染后空闲时调用 `preloadCorePages()`；预载失败时保留 `deferPage` 已有的错误提示。
- [ ] **Step 4:** 重跑测试和 `npm --prefix web run typecheck`，预期通过。
- [ ] **Step 5:** 跑导航基准，预期四个全局页面的 `first` P50 ≤ 150 ms。
- [ ] **Step 6:** 提交 `perf: open global pages without the Suspense placeholder delay`。

### Task 6: 性能回归门禁

**Files:**
- Create: `tests/performance/check_thresholds.py`
- Create: `docs/benchmarks/baseline.json`

**Interfaces:**
- Produces: `python3 tests/performance/check_thresholds.py <run_all 输出目录>`，读各步骤的 `summary.json`，超过基线的 1.5 倍就打印指标名并以 1 退出。

- [ ] **Step 1:** 测试：给一份把写 P95 放大 2 倍的假结果目录，断言退出码为 1、输出含该指标名。
- [ ] **Step 2:** 实现脚本；基线取本次报告的数值，只收会稳定复现的指标（服务调用 P50/P95、列表 P50、交接 P95、页面就绪 P95、混合负载读 P95）。写 P95 在同机三轮里相差 15 到 22 ms，不进门禁。页面指标取短间隔轮询的值，不取 `legacy_*`。
- [ ] **Step 3:** `run_all.sh` 结束时调用它。
- [ ] **Step 4:** 删除或重写已失效的 `workbench-baseline.mjs`、`workbench-browser.mjs`、`seed_workbench.py` 及依赖它们的 `workbench.py` 链路。删除前需维护者确认。

## 观察项（暂不排期）

- **端到端交付时间。** 一次完整的接入加开发记录共 447 分钟，步骤之间空转 139 分钟。这份记录早于 plan2 的一批修复，先重新录一次再决定。可做的方向是把“等人”和“模型执行”分开计时，以及评估确定性平台步骤是否还需要主管逐个验收（约 90 秒一次，涉及治理规则，需维护者决定）。
- **大 DAG 的提交耗时。** 320 步时单步提交从 3.7 ms 升到 28.9 ms。当前默认流程远小于这个规模。
- **`service.get` 走写事务**（`services/mod.rs:545-562`）。16 并发仍有 2,200 次/秒，暂无压力。
- **代码里看到、尚未测出影响的点：** `service_catalog` 每次调用深拷贝整个清单（`domain_packages/invocation.rs:4-13`）；旧版本请求每步重读一次归档（同文件 27-35 行）；账本每次操作新开连接（`store.rs:47`）。
- **“角色讨论”页的 `permission_denied`（功能缺陷，不是性能问题）。** 软件开发领域的这个页面带 `project_id: "global"` 读 `service.query` 和 `query.configuration_index`，被沙箱拒绝，页面显示红色错误。应单独修。
- **16 浏览器下的长尾。** 三轮就绪 P95 在 558 到 1,036 ms，12-07 约 320 到 400 ms。机器上有其他负载，先在独占的机器上重测，仍偏高再立任务。
- **Host 的 CPU 开销。** 16 个浏览器、约每秒 56 个请求时 Host 占约 1 到 1.5 核。还没区分空闲开销和每请求开销，值得采样分析。
- **还没有压测的场景：** 材料上传下载和 OCR、服务事件流的多订阅者、上百个项目时的发布与委派轮询、真实模型链路。
