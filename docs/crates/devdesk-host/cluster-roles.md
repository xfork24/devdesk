# 集群角色

`devdesk-host --role <角色>` 不打开数据集，也不启动开发 Host 的路由和调度。[main.rs](../../../crates/host/src/main.rs) 看到 `--role` 后直接调用 [cluster/mod.rs](../../../crates/host/src/cluster/mod.rs) 的 `run`。配置、启动命令和网关要求见[部署](../../runtime/deployment.md)。

| 角色 | 入口 | 职责 |
|---|---|---|
| `control` | [api.rs](../../../crates/host/src/cluster/api.rs) `serve` | 监听 `127.0.0.1:<--port>`，鉴权、受理、交互、事务命令、发布命令，以及归档、Webhook、对象清理和跨包委托后台任务 |
| `runtime` | [dispatch.rs](../../../crates/host/src/cluster/dispatch.rs) `run` | 领取调用、运行包内处理器、提交步骤 |
| `adapter` | [saga/driver.rs](../../../crates/host/src/cluster/saga/driver.rs) `run` | 派发 Saga 操作、查单、收取签名回执、推进补偿 |
| `agent` | [executor.rs](../../../crates/host/src/cluster/executor.rs) `run` | 执行 Agent 轮次。不打开数据库与对象存储，只使用 Control 的公开接口 |
| `preflight` | [admission.rs](../../../crates/host/src/cluster/admission.rs) `preflight` | 离线核对包与目标的能力，或用 [replay.rs](../../../crates/host/src/cluster/replay.rs) 重算一个请求的历史。带 `--config` 时由 [check.rs](../../../crates/host/src/cluster/check.rs) 列出一份配置的全部问题，各角色启动时做同样的检查 |
| `migrate` | [schema.rs](../../../crates/host/src/cluster/schema.rs) `migrate` | 数据库所有者离线升级运行时表结构后退出 |
| `import-rsi` | [release/feedback.rs](../../../crates/host/src/cluster/release/feedback.rs) `import` | 把生产证据页导入开发数据集后退出 |

配置里 `recovery_only` 为真时只有 `control` 和 `adapter` 能启动，且不运行后台任务。

一个 `Cluster` 对应一个作用域（环境、租户、项目与公开服务），持有 PostgreSQL 存储、对象存储、已校验的服务包与节点身份；当主配置通过 `catalog` 或 `runtime_pool` 承载多个服务时，由 [members.rs](../../../crates/host/src/cluster/members.rs) 与 [deployment.rs](../../../crates/host/src/cluster/deployment.rs) 在同一进程内管理多个 `Cluster` 实例。存储实现见[存储层](../devdesk-adapters/storage-and-source-codecs.md)，步骤内核见[领域服务执行内核](../devdesk-core/service-runtime.md)。

## 受理与接口（Control）

| 模块 | 职责 |
|---|---|
| [api.rs](../../../crates/host/src/cluster/api.rs) | 路由、令牌鉴权、`service.*` 与 `agent.*` 方法。`/catalog` 与 `/services/{alias}` 让一个入口承载多个服务 |
| [accept.rs](../../../crates/host/src/cluster/accept.rs) | 受理新请求，冻结契约、文件与提交人信息 |
| [resolve.rs](../../../crates/host/src/cluster/resolve.rs) | 管理员恢复或取消停住的请求 |
| [archive.rs](../../../crates/host/src/cluster/archive.rs) | 终态历史按 8 MiB 分段归档与读取。一个 Control 先取得任务再写，失败的任务推迟重试 |
| [retention.rs](../../../crates/host/src/cluster/retention.rs) | 按部署声明的策略把结束的请求压缩为归档，回收无人引用的文件。没有策略时不运行 |
| [transport.rs](../../../crates/host/src/cluster/transport.rs) | 分块上传、下载、单请求事件和作用域变更流 |
| [transactions.rs](../../../crates/host/src/cluster/transactions.rs) | `/transactions/{request}` 命令：核对角色与租约后在账本上执行，并生成 OpenAPI 描述 |
| [admission.rs](../../../crates/host/src/cluster/admission.rs) | 核对包的授权摘要或签名、撤回清单与能力快照。`run_external` 记录外部事实 |
| [offer.rs](../../../crates/host/src/cluster/offer.rs) | 比较包声明的需要与部署提供的能力，把缺少的一次全部列出。预检和上传新包时使用 |
| [web.rs](../../../crates/host/src/cluster/web.rs) | 提供集群工作台页面和构建后的资源 |
| [webhook.rs](../../../crates/host/src/cluster/webhook.rs)、[deliveries.rs](../../../crates/host/src/cluster/deliveries.rs) | 从发件箱投递公开事件、失败重试，以及死信回调的查询、重发与放弃 |
| [desk.rs](../../../crates/host/src/cluster/desk.rs)、[decision.rs](../../../crates/host/src/cluster/decision.rs) | 审批与运维台的只读查询视图（`approvals`/`requests`/`review`）及共享的账本前置动作检查 |
| [policy.rs](../../../crates/host/src/cluster/policy.rs)、[access.rs](../../../crates/host/src/cluster/access.rs)、[caller.rs](../../../crates/host/src/cluster/caller.rs)、[places.rs](../../../crates/host/src/cluster/places.rs) | 在线现行规则与配置漂移处置、撤权与受理暂停、读请求体前鉴权以及按租户分配的事件流槽位 |
| [alerts.rs](../../../crates/host/src/cluster/alerts.rs)、[audit.rs](../../../crates/host/src/cluster/audit.rs)、[durability.rs](../../../crates/host/src/cluster/durability.rs)、[refusals.rs](../../../crates/host/src/cluster/refusals.rs)、[scrape.rs](../../../crates/host/src/cluster/scrape.rs) | 阈值告警与推送、统一审计日志、主库持久化/Patroni 状态、外部拒绝聚合计量以及各角色共用的 `/metrics` 指标端点 |
| [check.rs](../../../crates/host/src/cluster/check.rs) | 离线 `--role preflight --config` 与各角色启动自检（子模块 `shape`/`reads`/`files`/`packages`/`together`） |

没有到期任务时，领取、归档、Webhook、委托、对象清理和 Saga 发件箱都不写数据库。[background.rs](../../../crates/host/src/cluster/background.rs) 的 `serve` 先只读查询最近的到期时间，再等待通知或到期。节点心跳仍按固定间隔写入。

`/health` 核对数据库可写和写入世代，不等待业务事务，`/live` 只表示进程存活。查询类接口读一个快照，不加锁。

所有状态变更都经过 `Cluster::save`。它在同一事务里完成事务结清门禁、Saga 排队、事件追加、Webhook 入队，并在请求首次进入终态时登记归档任务。

## 领取与执行（Runtime）

| 模块 | 职责 |
|---|---|
| [scheduling.rs](../../../crates/host/src/cluster/scheduling.rs) | 并发、队列和重试上限来自 `Policy`，另负责信号与等待条件 |
| [dispatch.rs](../../../crates/host/src/cluster/dispatch.rs) | 一个线程在租户、项目、服务之间轮转领取，没有到期的请求时等待通知。领到的请求交给 `parallel_requests` 个执行线程，没有空位时不领取 |
| [worker.rs](../../../crates/host/src/cluster/worker.rs) | `claim` 领取、`execute` 与 `drive` 推进步骤，按 core 的裁定提交失败 |
| [effects.rs](../../../crates/host/src/cluster/effects.rs) | `advance` 调用 `reduce`，写入实体与文件效果 |
| [lease.rs](../../../crates/host/src/cluster/lease.rs) | 续租、失去执行权时终止处理器、停机时交还请求 |
| [node.rs](../../../crates/host/src/cluster/node.rs) | 检查容器运行时、处理器镜像和隔离限制，不可用时停止领取并上报 |
| [startup.rs](../../../crates/host/src/cluster/startup.rs) | Control 的监听地址、Runtime 的 `containers` 配置、识别 systemd 注入的凭据文件，以及向 systemd 报告启动完成 |
| [coordination.rs](../../../crates/host/src/cluster/coordination.rs) | 业务键占用、部署配额、进度超时，以及在有限时间内优先交给原节点 |
| [nested.rs](../../../crates/host/src/cluster/nested.rs) | 同包私有子调用。子状态保存在父请求的检查点里，共用一个租约 |
| [worker/children.rs](../../../crates/host/src/cluster/worker/children.rs) | 父请求等待期间，让几个子请求的处理器同时运行，各自提交 |
| [delegation.rs](../../../crates/host/src/cluster/delegation.rs) | 把只读计算委托给另一个部署的服务，业务写入仍归调用方 |
| [material.rs](../../../crates/host/src/cluster/material.rs)、[material/gateway.rs](../../../crates/host/src/cluster/material/gateway.rs)、[material/reconcile.rs](../../../crates/host/src/cluster/material/reconcile.rs) | OCR 与表格效果、识别引擎授权与配额、付费识别的回执核对 |
| [object_generation.rs](../../../crates/host/src/cluster/object_generation.rs) | 对象先登记、再写入，引用提交时固定。未固定的对象由 Control 清理 |

执行权由三项共同确定：租约截止时间、每次领取加一的 `epoch`、每次启动生成的节点身份。续租线程按三分之一租期续约，存储没有结果时重试到租约截止，确认失去执行权后终止处理器。租约过期或被其他节点接管后，原执行者的提交会被 `current` 拒绝。

## Agent 步骤

Runtime 不启动模型。工作流效果把请求转为 `waiting_agent`，由持有令牌的执行端通过 `service.agent.*` 方法领取和交付。平台自带的执行端是角色 `agent`，用法见[Agent 执行端](../../runtime/agent-executor.md)。模型调用怎样登记、丢失的一轮由谁继续，规则在 [turn.rs](../../../crates/core/src/service_runtime/turn.rs)。

| 模块 | 职责 |
|---|---|
| [agent.rs](../../../crates/host/src/cluster/agent.rs) | 轮次的创建、领取、检查点、交还、交付与核对 |
| [agent/calls.rs](../../../crates/host/src/cluster/agent/calls.rs) | 登记模型调用与结果，退回没有花费的一轮，按证明接续丢失的一轮 |
| [agent/desk.rs](../../../crates/host/src/cluster/agent/desk.rs) | 列出可领取的轮次，回答一轮是否仍有效，汇总健康信息 |
| [agent_provider.rs](../../../crates/host/src/cluster/agent_provider.rs) | 选择模型候选，预留预算与并发，与网关的计数核对 |
| [bridge.rs](../../../crates/host/src/cluster/bridge.rs) | 把冻结的工具名映射到读取或经审批的原子调整 |
| [rollback.rs](../../../crates/host/src/cluster/rollback.rs) | 撤销已提交的本地调整，发现后续修订时拒绝覆盖 |

执行端自己的模块在 `executor/` 下：

| 模块 | 职责 |
|---|---|
| [config.rs](../../../crates/host/src/cluster/executor/config.rs) | 私有配置：Control 地址、令牌、模型的地址、凭据与价格 |
| [control.rs](../../../crates/host/src/cluster/executor/control.rs) | 用 `curl` 调用 Control，在多个地址之间切换，长轮询变更流 |
| [turn.rs](../../../crates/host/src/cluster/executor/turn.rs) | 一轮从领取到交付或移交。每次调用前登记，失去轮次时删除容器 |
| [gateway.rs](../../../crates/host/src/cluster/executor/gateway.rs)、[answer.rs](../../../crates/host/src/cluster/executor/answer.rs) | 核对并发送模型请求，按传输结果判断是否可能计费，读取用量 |
| [brief.rs](../../../crates/host/src/cluster/executor/brief.rs) | 交给模型的说明和工具，以及留给下一轮的进展 |

## 外部业务操作（Adapter）

| 模块 | 职责 |
|---|---|
| [binding.rs](../../../crates/host/src/cluster/binding.rs) | 核对事务声明与目标授权，登记整批计划，结清后恢复调用 |
| [saga.rs](../../../crates/host/src/cluster/saga.rs) | 把计划绑定到签名的 Saga 契约，维护 `saga_outbox`，处理人工审查 |
| [saga/driver.rs](../../../crates/host/src/cluster/saga/driver.rs) | 取任务，提交许可、查单和逆向操作的登记 |
| [saga/call.rs](../../../crates/host/src/cluster/saga/call.rs)、[saga/lane.rs](../../../crates/host/src/cluster/saga/lane.rs) | 每次出站调用一个线程，每个目标一条通道 |
| [saga/inbox.rs](../../../crates/host/src/cluster/saga/inbox.rs) | 回执先入库再判断 |
| [saga/settle.rs](../../../crates/host/src/cluster/saga/settle.rs)、[saga/refund.rs](../../../crates/host/src/cluster/saga/refund.rs)、[saga/attempts.rs](../../../crates/host/src/cluster/saga/attempts.rs) | 管理员的结案决定，完成后的退款，再次尝试 |
| [saga/wire.rs](../../../crates/host/src/cluster/saga/wire.rs) | 唯一接触目标凭据的模块。发送一次请求，核对目标证书与签名回执 |

Adapter 的配置必须带 `adapter_identity` 和目标密钥，不能带访问令牌。目标密钥只配置给 Adapter。派发次序见[跨 Crate 调用链](../execution-flows.md)链路 6，声明与操作方法见[业务事务](../../runtime/transactions.md)。

## 受管发布

[release.rs](../../../crates/host/src/cluster/release.rs) 维护一个作用域的发布登记，请求在受理时固定版本，切换和回退不改变它，只有经批准的迁移可以改变。

| 模块 | 职责 |
|---|---|
| [distribution.rs](../../../crates/host/src/cluster/release/distribution.rs) | 按内容摘要登记候选包，各节点从对象存储取包并校验 |
| [rollout.rs](../../../crates/host/src/cluster/release/rollout.rs) | 灰度、切换、排空、退役与协议门槛 |
| [migration.rs](../../../crates/host/src/cluster/release/migration.rs) | 把等待交互的旧请求迁到仅协议变化的新版本 |
| [improvement.rs](../../../crates/host/src/cluster/release/improvement.rs) | 改进候选的使用记录与放行条件 |
| [feedback.rs](../../../crates/host/src/cluster/release/feedback.rs) | 导出脱敏的事实页，以及 `import-rsi` 的导入端 |

导入后的处理见[发现问题与归类](../devdesk-core/improvement-findings.md)。发布步骤见[发布与升级](../../runtime/releases.md)。

## 测试

- 单元测试：`cargo test -p devdesk-host --locked cluster::`。除内联测试外，还包括 [release/tests.rs](../../../crates/host/src/cluster/release/tests.rs)、[check/tests.rs](../../../crates/host/src/cluster/check/tests.rs)、[executor/gateway/tests.rs](../../../crates/host/src/cluster/executor/gateway/tests.rs)、[saga/contract_tests.rs](../../../crates/host/src/cluster/saga/contract_tests.rs)、[event_tests.rs](../../../crates/host/src/cluster/event_tests.rs)、[failure_tests.rs](../../../crates/host/src/cluster/failure_tests.rs) 与 [state_tests.rs](../../../crates/host/src/cluster/state_tests.rs)。`worker.rs` 与 `webhook.rs` 各有一个 `#[ignore]` 用例，分别需要 `runtime_scheduler.py` 准备的数据库和对象存储、本地 PostgreSQL 与回调夹具。
- 进程级场景：统一入口为 `scripts/check/runtime-suites.py`（底层调用 `tests/entrypoints/domain_runtime.py` 与各 `runtime_*.py`），需要 Docker、PostgreSQL 和 MinIO；已接入 `.github/workflows/runtime.yml` CI 自动执行，不在本地 `check.sh` 中。
