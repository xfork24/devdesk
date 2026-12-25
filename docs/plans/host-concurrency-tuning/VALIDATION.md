# Host 并发设置功能验收

2026-12-25，基于 main 的 33acac5c 和本轮工作区变更。使用临时数据集、随机回环端口、Debug Host、生产模式 Web Core。未运行负载发生器、容量或延迟验收。调优参数与复测方案见[计划](PLAN.md)。

## 验收环境

- 未操作在用的 Host 或数据集。隔离目录位于 `target/host-tuning/`，运行时数据用例结束后清理。没有覆盖 `web/dist`。
- 最终验收 Host 的 SHA-256 为 `52b5a3008eba38722e883ea5cac6562a915bd33c6180e87dd5e59bcd60c0ff4f`。浏览器测试使用相同摘要的 `target/debug/devdesk-host` 和独立构建的 Web Core，入口 HTML 摘要为 `212b52c69eb5ae9e9067eaa3ad3d00b4c8a7a9211bf9a19de093b033399a28b4`。

## 功能结果

| 链路 | 结果与证据 |
| --- | --- |
| 设置页 | Playwright 单用例通过。13 项齐全，非法组合阻止保存，可以填入推荐值。保存后刷新仍提示待重启。另一客户端提交同一份配置后，旧草稿保留且不能覆盖新版本。重新载入取到新值。390 px 视口内面板无横向溢出 |
| 真实进程 | 私有数据集启动三次。无已存值时继承环境并发 7。在线保存并发 12 等 13 个非默认值，当前进程的配置和 Worker 限制不变。分别用 --data 和 --setup 重开，查询与工作台启动快照的全部字段一致，已存配置优先于环境变量 |
| 实际资源 | 重启后两个入口都成功创建项目，SQLite 连接记录显示读 7、提交 3、Host 预算 88、等锁 31 ms、语句缓存 80。Worker 能力报告为总保留 18、每入口 5、空闲 66 s、最多 350 次。这些是验证参数，推荐值见计划 |
| 设置和契约 | 4 项设置用例和 1 项 RPC Schema 用例通过。覆盖资源版本、独立字段、过期写入、参数约束、命令幂等和配置命名空间。Schema 测试依赖 test-fixtures，首次未启用时编译失败，补齐后通过 |
| 项目提交 | 4 项定向用例通过。覆盖 SQL 失败整批回滚、重放不推进事件、旧读集阻止部分提交、持有写锁时仍可读取 |
| 复用策略 | 4 项定向用例通过。覆盖总并发与保留数解耦、能力发布、不同入口隔离、本地 Node Worker 复用、LRU 淘汰和超时恢复。未进行真实 Docker 冷热启动计时或容量验收 |
| 调度与账本 | 一个包的积压不会挡住后续包，空闲名额可复用，运行中和未到期请求被跳过。服务阻塞期间 HTTP 单线程池可执行另一任务，两个任务使用不同的运行时。独立调度器接手到期交互，更新一次后正常停止。持锁时状态轮询只看到已提交记录。首次试点回执写入后再次读取无需写锁。旧库升级到 v4 保留原记录和既有索引，并新增调度索引 |

首轮服务用例中有一项沿用账本 v3 的断言。对照迁移逻辑修正为 v4，增加索引与旧数据检查。隔离线程池后服务测试 153 项通过，另加 1 项调度器恢复用例单独执行通过，合计 154 项。没有运行时间敏感的抢锁测试、并发建库测试、百线程竞争、混合负载、吞吐、长稳或浏览器集群测试。生产路径 Clippy 通过。适配器单测默认特性下有既有测试辅助代码未使用警告。

## 复现

在仓库根目录使用已安装的开发依赖运行。先构建，后执行浏览器用例，避免覆盖其他会话使用的 Web 制品。

```bash
export CARGO_BUILD_JOBS=2
export DEVDESK_QUALITY_COVERAGE="$PWD/target/host-tuning"
mkdir -p "$DEVDESK_QUALITY_COVERAGE"
cargo build --locked -p devdesk-host
cp target/debug/devdesk-host "$DEVDESK_QUALITY_COVERAGE/devdesk-host"
.venv/bin/python -B tests/entrypoints/host_tuning.py "$DEVDESK_QUALITY_COVERAGE/devdesk-host"
(cd web && node_modules/.bin/tsc --noEmit -p tsconfig.core.json && node_modules/.bin/vite build --config vite.core.config.ts --outDir "$DEVDESK_QUALITY_COVERAGE/coverage/core")
web/node_modules/.bin/playwright test --config tests/browser/playwright.config.ts kernel/host-tuning.spec.ts --output "$DEVDESK_QUALITY_COVERAGE/browser-isolated"
cargo test --locked -p devdesk-host services:: -- --test-threads=1 --skip a_waiting_writer_takes_the_lock_soon_after_release --skip concurrent_first_request_lists_share_the_ledger
cargo test --locked -p devdesk-adapters --test settings_concurrency -- --test-threads=1
cargo test --locked -p devdesk-adapters --features test-fixtures --test schema_contracts settings_request_requires_an_explicit_resource_version_envelope
cargo test --locked -p devdesk-adapters --test resource_commits -- --test-threads=1 a_sql_failure_rolls_back replay_does_not_publish stale_read_dependencies sqlite_writer_contention_is_bounded
cargo test --locked -p devdesk-adapters --lib -- --test-threads=1 host_tuning:: the_pool_publishes_its_retention_limit each_service_module_of_one_package_runs_in_its_own_worker persistent_pool_reuses_workers_evicts_lru_and_recovers_from_timeout
cargo clippy --locked -p devdesk-host -p devdesk-adapters -p devdesk-core --lib --bins -- -D warnings
cargo fmt --all -- --check
python3 scripts/check/check-docs.py
git diff --check
```

本轮结论仅覆盖以上功能。尚无新版本项目内、同领域多项目或跨领域负载的性能数据，不能据此推断 1000 并发可用、连接数增加能提升吞吐，或瓶颈已经转移到某项硬件。
