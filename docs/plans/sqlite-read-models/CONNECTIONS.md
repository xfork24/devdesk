# 多项目工作台、调度与 SQLite 连接回收

2026-12-26 · main 基线 `7a1777bd7` · 接续[工作流调度](SCHEDULING.md)和[十至一百项目对照](../../benchmarks/scheduling-2026-12-26.md)。本轮只做功能验收与既有日志离线复核。保留 global 25、默认 project 66 和新 UUID 项目显式启用的 project 68。无迁移、无生产数据修改、无并发参数变更。

## 实施与边界

| 阶段 | 变更 | 正确性约束 |
|---|---|---|
| P0 定位 | [连接观测](../../../crates/adapters/src/performance/connections.rs)记录文件哈希、角色、连接编号、借还、实际关闭、最后受管句柄、重开间隔。按请求区分本地排队、许可、候选、回收、打开、首条 PRAGMA、挂载和原生查询。在原有 RPC 或调度跟踪中嵌入 trace_id、SQLite 错误与回调累计。 | 生命周期每条跟踪最多保留 64 个样本，另记省略数。错误与生命周期分开保留。事务状态为最近一次借用时的观测值。回调中不查 SQLite。不记录语句、绑定值和原始路径。进程外句柄不可见。 |
| P1 工作台 | [目录与时钟](../../../crates/host/src/workspace/configuration/configuration_read.rs)由全局目录按可见范围筛选、排序、分页，再以当前引擎的[已提交事实](../../../crates/adapters/src/storage/connection_pool/facts.rs)覆盖。两个工作台都复用当前项目的主查询结果。时钟表与哈希依旧按可见项目有序组装。 | 只缓存原生表中的项目、配置时钟和写者数。工程库写连接的更新钩子在行变化时标记失效，包括触发器产生的时钟更新。租约释放时先回滚未完成事务，再复读受影响项。并发读不能发布跨代值。配置与目录复核可见范围、引擎身份和代次，变化时重新组装一次。重开替换全部缓存。配置保存、授权、归档与工作流历史仍走各自权威路径。 |
| P2 调度 | [就绪判断](../../../crates/host/src/workspace/runtime/ready.rs)复用变化代次、缓冲提示与到期时间，刷新队列按项目去重并轮转，已派发工作由原有后台注册表去重。完整快照也计算下一次步骤、提供方或控制器到期时间。维护轮次最多标记 4 个超过 10 秒的项目对账，委托检查也按 4 个项目轮转。 | 保留内存中的逐项目可见性和配额核对。已确认写者与在途预留单独计数，待复核且未知时不给新增授权。提示查询失败时保守计入项目上限，元数据也未知时禁止新增。全局讨论无项目行，使用全局上限。明确要求精确计数时读当前已提交行。 |
| P3 连接回收 | [空闲索引与等待队列](../../../crates/adapters/src/storage/connection_pool/budget.rs)只登记可回收的读、提交和归档句柄。按归还时间、复用次数、近期重开排序，保护加权最多 32 ms。控制面与写入、普通读两组分别 FIFO，持续争用时交替交接。每项目缓存至多 64 个可淘汰对象池描述符，正在使用的描述符可暂时超出。 | 等待预算前释放本地名额。全局锁内取候选，释放后按池、通道、唯一空闲代次复核。物理关闭在锁外进行，随后才释放许可。候选已借出或已重新归还时跳过。描述符与实际句柄分开计数，无永久固定连接。 |
| P4 读冲突 | [只读重试](../../../crates/adapters/src/storage/connection_pool/retry.rs)仅允许原生事实和两个工作台的只读快照。两个工作台 RPC 共用 2 秒连接等待截止时间和一次重试机会。 | 仅对原生 BUSY、BUSY_RECOVERY、BUSY_SNAPSHOT、BUSY_TIMEOUT 释放语句与快照后抖动重读。LOCKED、预算超时、其他错误和写事务不重放。该截止时间约束借用和忙等，不强行中断正在执行的 SQL。未改变 WAL、同步、关闭检查点或 busy 默认值。 |
| P5 验收 | 两种新建布局分别检查配置、项目隔离、工作台、会话、归档、存储、调度与恢复。 | 不把功能断言、离线重放或代码检查当成性能结果。 |

### 诊断口径

[离线统计](../../../tests/performance/joint_frontends.py)按请求编号去重。分开统计出现冲突、重试、重试成功和最终失败。没有原生码的历史错误保留 unknown。连接预算错误单列。重新读取旧的 `server.log` 和 `rpc.jsonl`，没有启动 Host 或发送请求。

| 原始样本 | 最终读失败 | 普通工作台 | 执行工作台 | 其他读取 | 原生扩展码未知 |
|---|---:|---:|---:|---:|---:|
| after-p50-a2-r2-c100-n1 | 159 | 62 | 90 | 7 | 159 |
| after-p100-a10-r4-c100-n1 | 368 | 125 | 228 | 15 | 368 |

这 527 次说明旧口径遗漏了 storage 路径的锁错误。不能据此断定均由最后一个连接关闭、WAL 恢复或跨库写冲突引起。关闭策略的调整仍需新证据。新写入仍受数据集单 Host 独占约束，绕过 Host 直接改业务表不属于缓存一致性协议。

## 功能验收

两项首轮失败已修复。独立 SQLite 连接更新会话时，精确计数必须重新查询，不能由调度缓存代答。全局讨论没有项目记录，应使用全局限额，工程项目读取上限失败仍禁止新增授权。保留原断言，单项复验均通过。新增确定性用例覆盖独立读者持有旧快照时回收与重开、过期候选、最小 16 句柄下的等待交接、真实排他锁的两次 BUSY、另一文件可读、超时与不可重试错误、提交和回滚、项目更名后立即读与重启、空闲项目及计时唤醒。

使用新建临时数据目录。两种布局分别取消设置和设置 `DEVDESK_SQLITE_OWNER_WAL=1`。只运行常规功能测试，排除百客户端、计时和增长画像。开发和测试 profile 关闭调试信息，构建并行度 4，测试线程数 2。主要命令见下。

```sh
cargo test --offline --locked -p devdesk-adapters --features test-fixtures --lib --test workflow_resource_concurrency --test resource_commits --test workflows --test workflow_progress --test project_creation --test runtime_resources --test schema_contracts --test workflow_storage_scaling --test dataset_preflight --test read_models --no-fail-fast -- --test-threads=2 --skip one_hundred --skip transaction_observation_profile --skip workflow_storage_growth_profile
cargo test --offline --locked -p devdesk-host -- workspace::background:: workspace::ready:: event_hub:: scheduler_ service_scheduler_resumes workspace::adapter_injection_tests:: workspace::drain:: four_domains_run_concurrently workspace::tests:: workspace::configuration --test-threads=2 --skip one_hundred
cargo test --offline --locked -p devdesk-core --lib -- --test-threads=2 --skip one_hundred
python3 -B -m unittest discover -s tests/performance -p 'test_*.py'
cargo clippy --offline --locked --workspace --all-targets --features devdesk-adapters/test-fixtures -- -D warnings
cargo fmt --all -- --check
./scripts/check/check-architecture.sh
python3 -B scripts/check/check-docs.py
git diff --check
```

### 结果

| 功能范围 | 默认 v66 | 显式 v68 |
|---|---:|---:|
| Host 工作台、配置、域隔离、会话调度与排空 | 51 通过 | 51 通过 |
| 适配器库及所列 10 组集成用例 | 439 通过 | 436 通过，后续新增 3 项在专项中通过 |
| 收尾复验，连接池、定时器、归档缓存、对象库和配置时钟 | 39 通过 | 39 通过 |
| 收尾复验，读模型、资源提交、工作流资源并发和进度 | 44 通过 | 44 通过 |
| 收尾复验，Host 目录、调度、共享配额、排空与恢复 | 9 通过 | 9 通过 |

各组有重叠，不能相加。适配器两次大组各有 8 项显式忽略和 7 项过滤。核心库单测 251 项通过、1 项忽略。离线分析 32 项通过。格式、全工作区 Clippy、架构、文档索引和差异检查通过。未运行真实 Docker、真实模型、浏览器容量测试、百路并发或性能画像。

## 后续压测门禁

等待明确通知。固定 Host 96 连接、每项目 6 读 2 提交、25 ms busy、8 个后台任务及 8 个服务名额。[场景清单](../../../tests/performance/scheduling_evidence.py)的 `--connections` 只输出固定活跃数的 12 个组合。打开 10、50、100 项目，分别固定 2 × 2、10 × 4，前台取 0 或 100 客户端。保留同负载的旧方案基线。RPC 驱动可用 `--read-mix workspace`、`--read-mix exclude-workspace` 和默认 mixed，`--boundary-observation` 去掉窗口中的跨库采样。后续再做阶段消融与 96、192、384 单因素预算比较。各组保留到达、排队、错误、最慢根、CPU、RSS、文件描述符、磁盘、WAL 和实际开关连接计数。

零丢失、零锁错误、零错误回读、零越额、每根持续推进为硬门禁。在同活跃根和前台负载下，50 和 100 项目吞吐分别对照十项目，目标至少 80%，每请求读池累计等待 P95 不超过 10 ms。十项目原场景继续看状态提交 22 次/秒与进阶 28 次/秒，工作台读写 P95 各不超过 6.5 ms，派发 P95 不超过 200 ms。发压端明显排队时不能判定通过。本轮均未测。
