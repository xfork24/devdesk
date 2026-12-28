# 性能基准

- [P0–P5 SQLite 连接与工作流提交压测（2026-12-26）](sqlite-connections-2026-12-26/README.md) 对照 10、50、100 项目的连接回收、读锁、工作流吞吐与尾延迟，附逐轮明细。
- [S0–S5 工作流调度压测（2026-12-26）](scheduling-2026-12-26.md) 对比 v67、v68 和新版，覆盖十项目三轮、跨领域服务及 50、100 项目失败样本。
- [压测结果（2026-12-24）](performance-2026-12-24.md)：最近一次完整结果，含与 2026-12-23 的对比。
- [性能测试报告（2026-12-23）](performance-2026-12-23.md)：改进前的基线，含与 2026-12-07 的对比。
- [目录与工作流延迟改进计划（2026-12-27）](../plans/catalog-and-workflow-latency/PLAN.md)：P0–P5 优化已合并，待复测更新基线。
- [性能改进整合计划（2026-12-24）](../plans/performance-consolidated/PLAN.md)：已完成合并，全部数值目标达标。
- [性能提升计划（2026-12-23）](../plans/performance-2026-12-23/PLAN.md)：主要任务已实施。

更早的报告和图表已删除，需要时从 git 历史读取（提交 `f34bcaf3` 仍包含它们）。

## 运行

在空闲机器上从仓库根目录执行，需要 Docker 和装有 `jsonschema` 的 Python：

```bash
PYTHON=.venv/bin/python tests/performance/run_all.sh target/perf/<名称>
```

| 环境变量 | 作用 |
| --- | --- |
| `SMOKE=1` | 极小样本，只验证脚本能跑通，数值无意义 |
| `SKIP_BUILD=1` | 复用已构建的 Host、Web 和测试二进制 |
| `MAX_LOAD` | 开始每一步前等待 1 分钟负载低于该值，缺省 9；`0` 表示不等 |
| `GATE=0` | 结束时不与基线比较，用于生成基线的那几轮；`SMOKE=1` 同样跳过 |

脚本在发现其他编译或测试进程时会等待。每一步的日志和原始样本写在输出目录，不入库。

## 回归门禁

`run_all.sh` 最后把本轮结果与 [baseline.json](baseline.json) 比较，也可以单独执行：

```bash
python3 tests/performance/check_thresholds.py target/perf/<名称>
```

任一指标超过基线 1.5 倍，或缺结果文件、缺指标、没有基线时，打印指标名并以 1 退出。入门禁的指标：服务调用并发 1、4 的 P50 和 P95，请求列表并行 P50，本地交接 P95，三档混合负载的读 P95 和依赖接纳到派发 P50，各热态页面的就绪 P95。写 P95 和 `legacy_*` 波动大或只作对比，不入门禁。服务调用的客户端每 10 ms 查一次结果，约 15 ms 的 P50 已接近测量下限，该项只用来防回退。

现有的 `baseline.json` 只来自 2026-12-24 在提交 `72cffea0` 上的一轮（同一目录传了三次），没能剔除波动大的指标，门禁可能误报。生成或更新基线时，在空闲机器上跑三轮，每个指标取中位数；三轮最大值超过中位数 1.5 倍的指标不收，脚本会列出它们。`run.log` 末行不是 `finished failed=0` 的目录会被拒绝：

```bash
for n in 1 2 3; do GATE=0 PYTHON=.venv/bin/python tests/performance/run_all.sh target/perf/baseline-$n; done
python3 tests/performance/check_thresholds.py --make-baseline target/perf/baseline-{1,2,3}
```

基线只对生成它的机器有效。

## 定位慢请求

混合负载加 `--trace` 后 Host 记录每个请求、调度阶段和写事务的分段耗时：

```bash
.venv/bin/python -B tests/performance/joint_frontends.py --test-binary <release 测试二进制> \
  --output target/perf/trace --clients 16 --seconds 30 --scale 10 \
  --package target/web/software-development.zip --trace
python3 tests/performance/trace_report.py target/perf/trace
```

报告按方法列出客户端超过 40 ms 的请求的分段平均值、各调度阶段的分段，以及写事务的 P50/P95/P99。分段是含子段的时间，嵌套的段会重叠。`rpc.jsonl` 里有请求找不到 Host 记录时以 1 退出。

## 场景

| 步骤 | 脚本 | 测什么 |
| --- | --- | --- |
| 服务调用 | `domain_service_calls.py` | 领域服务上线路径、并发与突发调用、读接口随历史量变化、重启 |
| 交接 | `workflow_handoffs.py` | 本地持久依赖交接 |
| 混合负载 | `joint_frontends.py` | 1× 与 10× 历史规模下的 HTTP/SSE 读写压测（256 步长工作流，以及 `--steps 20 --renew` 的 20 步短工作流滚动续压） |
| 页面 | `workbench_fixture.py --browser`（调用 `workbench-navigation.mjs`） | 左侧入口、顶部标签、项目切换、冷启动、角色经验筛选与展开快照、打开 Agent 讨论、切换执行轮次、项目级材料深链 |
| 组件 | `crates/adapters/tests/workflow_performance.rs` | 调度评估 |
| 存储扩展 | `crates/adapters/tests/workflow_storage_scaling.rs` | 步骤数、实例数、尝试次数放大后的读写 |
| 读取保护 | `crates/adapters/tests/advisory_read_bounds.rs` | 超限记录的回退读取 |
| 端到端时间 | `lifecycle_timing.py` | 从录制结果分解接入和开发的墙钟 |

角色经验、Agent 讨论、执行轮次和材料深链这五项基准使用第三个项目里的一条已完成工作流作为夹具（`workbench_history.py`）。夹具需要 Docker 与托管 Pi Harness 镜像（缺少镜像时自动构建，需联网），模型由脚本内的本地桩服务应答；整轮页面基准会安装一份附带基准工作流、交付类型和规范的领域包副本，且每个场景都会校验页面实际渲染了目标记录。页面目标：筛选和切换轮次首现不超过 200 ms、加载完成不超过 300 ms；打开讨论、展开快照和深链加载完成不超过 500 ms。门禁按与基线的倍数判断，不按这组目标；生成基线前这些场景不受门禁约束。

> 混合负载中短工作流的滚动续压规则（`--steps 20 --renew`）：当剩余步数不超过 `max(4, 总步数 // 32)` 时，脚本会从夹具中已启动但尚未驱动的工作流补入新链，以保持约四条活跃链并发推进。

多出的项目、已完成的工作流和领域包副本也改变了原有全局页面场景测的内容：「工作与待办」的请求数热态从 9 变为 12、冷启动从 10 变为 13；「基础组件」「角色与代理」「流程与规范」「历史记录」也会读到多出的记录。这些场景不能与 [2026-12-24 结果](performance-2026-12-24.md)或更早的报告直接对比。

16 浏览器并发不在 `run_all.sh` 里，单独运行：

```bash
DEVDESK_CONCURRENT_BROWSERS=16 .venv/bin/python -B tests/performance/workbench_fixture.py --host target/release/devdesk-host --web-dir web/dist/core --package target/web/software-development.zip --output target/perf/concurrency16 --history 20 --browser
```

角色讨论、流程与规范、角色与代理、基础组件、历史记录在 `2c3d1286` 之后是外层公共页面。页面脚本里它们记在「全局入口」下；2026-12-23 报告里同名的「左侧入口」和顶部标签样本测的是领域包 iframe 页面，不能直接对比。

页面脚本有任何一个样本失败就以 1 退出。RPC 响应正文在页面就绪之后才读取；`e0194091` 之前的脚本在加载途中读，冷启动数字会偏大约 160 ms，不能与现在的直接比较。`first_ms`、`loaded_ms` 按每 8 ms 查一次可见性计时；`legacy_first_ms`、`legacy_loaded_ms` 用 Playwright 的 `waitFor`，只用于和 2026-12-07 的数字对比（`waitFor` 超过约 270 ms 后每 500 ms 才重试一次）。

针对改版前界面的旧重放脚本已删除，需要时从 git 历史读取（提交 `bfe798b6` 仍包含它们）。页面交互用上面 `run_all.sh` 的页面场景。
