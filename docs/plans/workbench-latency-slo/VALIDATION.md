# 工作台 P95 阶段验收

基线日期为 2026-12-07。P0 基线验收通过，进入 P1。原始报告与重放数据保存在本机忽略目录 `target/workbench-latency-slo/`，当前实现的性能目标见 [计划](PLAN.md)。

## P0 发布制品和复跑入口

基线源码为 `130bfb49`。使用 `scripts/release/package.sh` 生成 macOS arm64 Release Host、Web Core、SDK 和领域 ZIP。两个领域包用解包后的发布 SDK 构建。软件开发包 0.6.40 的 SHA-256 为 `6994b3b281bf317673eababb254e0f829afb8105c717bb1dfc767789041dd5ee`，与 12 月 7 日报告使用的包相同。

下面的变量指向已解包或已归档的制品。默认浏览器只读重放。通过 `--write-only --write-samples 30` 单独测 Feature 创建和逐修订更新，从提交到查询回读都在隔离拷贝内执行。

```bash
DEVDESK_BENCHMARK_TRACE=1 \
DEVDESK_BROWSER_SAMPLES=10 \
DEVDESK_LINK_SAMPLES=1 \
DEVDESK_COLD_SAMPLES=5 \
.venv/bin/python tests/performance/workbench_release.py \
  --host "$release_host" --web "$release_web" --domain "$release_domain" \
  --fixture target/benchmark-2026-12-07-r2/browser-data \
  --baseline docs/benchmarks/workbench-workflow-2026-12-07-rerun.json \
  --output "$run"

.venv/bin/python tests/performance/workbench_slo.py "$run" > "$run/slo.json"
```

`identity.json` 固定制品哈希、基准协议和 6 个数据库的逻辑摘要。`inventory.json` 保留冻结引用以及本次出现的引用。`samples.jsonl` 保留目标路由、独立的浏览器和 Host 错误、请求范围摘要及请求 ID。诊断模式采集模块资源、加载占位、长任务和页面 JSON 读取，按请求 ID 关联 Host 的线程队列、派发、存储与序列化 span。浏览器取消会单列，同场景同范围后继读取成功时标出可疑的重复请求。诊断模式用于定位，关闭该开关的回放用于延迟验收。

### 首轮浏览器基线

证据位于 `p0/replay-2`。Chromium 158.0.8127.18，Node v24.13.0，视窗 1440 × 1000。450 次热态操作和 55 次冷上下文操作都取得有效样本。原始清单 248 个引用，200 个首次读取成功，48 个失败发生在还原来源编辑器时。只读重放前后的 6 个数据库摘要一致。引用在独立重放中固定精确来源修订，首次失败保留。

| 场景 | 样本数 | 完整就绪 P95 |
| --- | ---: | ---: |
| 正向 / 反向项目切换 | 各 10 | 856.9 / 873.6 ms |
| 冷上下文工作总览 | 5 | 961.9 ms |
| 领域管理冷启动后点击 / 冷直达 | 各 5 | 259.3 / 219.3 ms |
| 角色经验展开 / 输入筛选 | 各 10 | 395.3 / 337.2 ms |
| Standard / 执行记录 | 各 10 | 436.8 / 215.2 ms |
| 打开 Agent 讨论 | 10 | 297.5 ms |

正向项目切换最慢例在点击后约 7 ms 提交领域加载占位，308 ms 移除占位。首条工作台 RPC 在约 308 ms 发出。反向最慢例占位区间约 8–310 ms。后续 P1 需同时核对首屏动作和重复读取的变化。

### P0 验收结果

`p0/replay-3` 重新点击了 48 个首次来源复位失败的引用，48 个全部有效。两次合计覆盖全部 248 个原目标，来源复位失败记录继续保留。

首次写入探针沿着领域注册表内的绝对路径打开了历史基准副本。保留写入后的 SQLite 备份 `p0/fixture-before-repair.sqlite3` 后，使用写入前的完整数据库备份恢复了这份历史基准。恢复后 SQLite 完整性检查和原 6 个数据库逻辑摘要均通过。P0 的浏览器采样在探针写入之前完成。

复跑工具已重定位副本内项目根，并在测量前核验 Host 返回的项目数据库路径。用新副本重跑 1 次 Feature 新建及 29 次逐修订更新，均通过回读的身份、标题、修订断言。更新提交 P95 为 10.48 ms，提交到回读 P95 为 14.21 ms。首次新建提交到回读为 19.55 ms。原基准摘要经复核保持一致，探针对象只出现在临时副本。该探针测量 Release Host 的本地写入，工作台操作另有端到端门槛。

主管唤醒沿用原真实 Feature 的 8 条持久记录，排队 P50 为 464.5 ms、P95 为 772 ms。P0 的浏览器重放使用静止副本，新的交接阶段样本和正式同机混合负载由后续阶段采集。
