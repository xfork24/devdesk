# 性能基准

- [压测结果（2026-12-24）](performance-2026-12-24.md)：最近一次完整结果，含与 2026-12-23 的对比。
- [性能测试报告（2026-12-23）](performance-2026-12-23.md)：改进前的基线，含与 2026-12-07 的对比。
- [性能改进整合计划](../plans/performance-consolidated/PLAN.md)：当前待做的性能工作。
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

脚本在发现其他编译或测试进程时会等待。每一步的日志和原始样本写在输出目录，不入库。

## 场景

| 步骤 | 脚本 | 测什么 |
| --- | --- | --- |
| 服务调用 | `domain_service_calls.py` | 领域服务上线路径、并发与突发调用、读接口随历史量变化、重启 |
| 交接 | `workflow_handoffs.py` | 本地持久依赖交接 |
| 混合负载 | `joint_frontends.py` | 1× 和 10× 历史下的 HTTP/SSE 读写 |
| 页面 | `workbench_fixture.py --browser`（调用 `workbench-navigation.mjs`） | 左侧入口、顶部标签、项目切换、冷启动 |
| 组件 | `crates/adapters/tests/workflow_performance.rs` | 调度评估 |
| 存储扩展 | `crates/adapters/tests/workflow_storage_scaling.rs` | 步骤数、实例数、尝试次数放大后的读写 |
| 读取保护 | `crates/adapters/tests/advisory_read_bounds.rs` | 超限记录的回退读取 |
| 端到端时间 | `lifecycle_timing.py` | 从录制结果分解接入和开发的墙钟 |

16 浏览器并发不在 `run_all.sh` 里，单独运行：

```bash
DEVDESK_CONCURRENT_BROWSERS=16 .venv/bin/python -B tests/performance/workbench_fixture.py --host target/release/devdesk-host --web-dir web/dist/core --package target/web/software-development.zip --output target/perf/concurrency16 --history 20 --browser
```

角色讨论、流程与规范、角色与代理、基础组件、历史记录在 `2c3d1286` 之后是外层公共页面。页面脚本里它们记在「全局入口」下；2026-12-23 报告里同名的「左侧入口」和顶部标签样本测的是领域包 iframe 页面，不能直接对比。

页面脚本有任何一个样本失败就以 1 退出。`first_ms`、`loaded_ms` 按每 8 ms 查一次可见性计时；`legacy_first_ms`、`legacy_loaded_ms` 用 Playwright 的 `waitFor`，只用于和 2026-12-07 的数字对比（`waitFor` 超过约 270 ms 后每 500 ms 才重试一次）。

`tests/performance/` 里的 `workbench-baseline.mjs`、`workbench-browser.mjs`、`seed_workbench.py` 和依赖它们的 `workbench.py` 链路针对改版前的界面，目前跑不通。
