# Workflow 性能基准与时序

这里保存工作台与真实工作流的计时、验收结果和图表。工作流净耗时排除审批请求创建后的外部响应、有系统电源日志佐证的主机休眠和完成后的观察延迟。审批准备、接纳、测试、Git、模型服务和真实收尾均计入。

## 工作台延迟

- [工作台与 Feature 工作流性能复测（2026-12-07）](workbench-workflow-2026-12-07-rerun.md) · 复测逐次样本与完整工作流计时（原始文件已移出仓库，用 `git show 336ea08b:docs/benchmarks/workbench-workflow-2026-12-07-rerun.json` 读取）
- [工作台与 Feature 工作流性能基准（2026-12-07）](workbench-workflow-2026-12-07.md) · 场景清单、原始样本和计时数据（原始文件已移出仓库，用 `git show 336ea08b:docs/benchmarks/workbench-workflow-2026-12-07.json` 读取）
- [页面延迟、模板重置与存储选型评估](workbench-latency-2026-11-23.md)

## 优化前后

- [工作台与工作流修复前后性能对比（2026-12-07）](workbench-workflow-2026-12-07-optimization.md)
- [优化实现、完整回归与效果分析](workflow-optimization-2026-11-20.md)
- [完整交互对比图](workflow-comparison-2026-11-20.html)：离线可用，可切换原始/净口径及前后两轮；点击阶段或步骤查看时间戳与三类组件分配。
- 优化后完整 SVG：[净流程](workflow-timeline-2026-11-20-optimized-net.svg) · [原始墙钟](workflow-timeline-2026-11-20-optimized-raw.svg)
- 同一格式的优化前完整 SVG：[净流程](workflow-timeline-2026-11-20-before-net.svg) · [原始墙钟](workflow-timeline-2026-11-20-before-raw.svg)
- 可重算数据：[优化后基准](workflow-benchmark-2026-11-20-optimized.json) · [优化后组件账本](workflow-cost-breakdown-2026-11-20-optimized.json) · [前后对比及源文件摘要](workflow-comparison-2026-11-20.json)

## 原有基准与图表

- [原完整回归与基准报告](workflow-benchmark-2026-11-20.md) · [原始数据](workflow-benchmark-2026-11-20.json)
- [原 15 分钟组件拆解](workflow-cost-breakdown-2026-11-20.md) · [组件数据](workflow-cost-breakdown-2026-11-20.json)
- 原有交互图：[原始墙钟](workflow-timeline-2026-11-20-raw.html) · [净流程](workflow-timeline-2026-11-20-net.html)
- 原有 SVG：[原始墙钟](workflow-timeline-2026-11-20.svg) · [净流程](workflow-timeline-2026-11-20-net.svg)

原有八份文件从 `docs/design/` 迁入本目录。原基准和组件 JSON、HTML、SVG 保持原始字节；Markdown 仅调整相对链接及复核命令。旧 JSON 内的历史来源路径保留不改，新对比数据记录当前文件名和 SHA-256。

图中的阶段、Feature 实施和 Task 子流程包含后代，不能把各行持续时间相加。三类互斥组件账本才可相加为净流程总时长；阶段窗口是从另一个角度观察同一份时间。

## 重建图表

从仓库根目录执行下列命令，只读取已保存 JSON，不启动模型、创建容器或推进流程。重新抽取原始基准和组件账本还需对应的本地持久化数据库，方法见各报告。

```bash
python3 tests/live/workflow_performance.py \
  --before docs/benchmarks/workflow-benchmark-2026-11-20.json \
  --before-costs docs/benchmarks/workflow-cost-breakdown-2026-11-20.json \
  --after docs/benchmarks/workflow-benchmark-2026-11-20-optimized.json \
  --after-costs docs/benchmarks/workflow-cost-breakdown-2026-11-20-optimized.json \
  --directory docs/benchmarks
```
