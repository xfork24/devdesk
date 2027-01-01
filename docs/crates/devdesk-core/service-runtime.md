# 领域服务执行内核

领域服务的处理器每次只返回一个效果，由宿主执行后再调用下一步。开发 Host 和集群的步骤推进、检查点、能力核对与事务判断都在 `devdesk-core` 的三个模块里：`service_runtime`、`service_binding`、`service_transactions`。它们只处理 JSON 状态，不持有工作区、连接、凭据或进程句柄。

步骤类型 `ServiceOperation`、`ServiceStepPlan`、`ServiceWait` 定义在 [service_step.rs](../../../crates/domain/src/execution/service_step.rs)，事务声明类型定义在 [service_binding.rs（SPI）](../../../crates/spi/src/protocol/service_binding.rs)。

## 模块职责

| [continuation.rs](../../../crates/core/src/service_runtime/continuation.rs)、[transition.rs](../../../crates/core/src/service_runtime/transition.rs) | `ExecutionScope` 绑定调用不可变字段，`reduce` 应用效果推进检查点；`transition` 集中处理 `blocked`/`cancelling`/`cancelled`/`failed` 状态迁移 |
| [decision.rs](../../../crates/core/src/service_runtime/decision.rs)、[deadline.rs](../../../crates/core/src/service_runtime/deadline.rs) | 失败裁定、检查点封存与核对、外部事实过期判断，以及扣除人工等待后的请求期限计算 |
| [completion.rs](../../../crates/core/src/service_runtime/completion.rs) | 随办结一起提交的业务写入：写法与授权的核对、回执、提交点之后的取消。多对象的原子写入在 [entity_batches.rs](../../../crates/core/src/entity/entity_batches.rs) |
| [replay.rs](../../../crates/core/src/service_runtime/replay.rs) | 用当前规则重算一段历史，逐个事件与记录比较（含 `family.rs`/`rules.rs`） |
| [failure.rs](../../../crates/core/src/service_runtime/failure.rs)、[failure/codes.rs](../../../crates/core/src/service_runtime/failure/codes.rs) | 错误码分类表、重试间隔、可公开的原因，以及调用方能否重试 |
| [handling.rs](../../../crates/core/src/service_runtime/handling.rs)、[alerts.rs](../../../crates/core/src/service_runtime/alerts.rs)、[events.rs](../../../crates/core/src/service_runtime/events.rs)、[policy.rs](../../../crates/core/src/service_runtime/policy.rs) | 停滞/阻断请求的责任方与处置记录（含 `business.rs`/`turn.rs`）、跨 Control 告警状态机、标准事件名表以及运行时现行规则 |
| [tool.rs](../../../crates/core/src/service_runtime/tool.rs)、[turn.rs](../../../crates/core/src/service_runtime/turn.rs) | 运维方定义的受控 Agent 写工具及审批生命周期（含 `tool/calls.rs`）、Agent 轮次模型调用登记与丢失轮次续接裁定 |
| [children.rs](../../../crates/core/src/service_runtime/children.rs)、[children/private.rs](../../../crates/core/src/service_runtime/children/private.rs) | 一步并发发起多个子请求、聚合条件与完成规则；`private` 管理保存在父请求记录中的同包私有子请求 |
| [capability.rs](../../../crates/core/src/service_runtime/capability.rs)、[provider.rs](../../../crates/core/src/service_runtime/provider.rs) | 从签名契约的 `resources.execution_v1` 推导能力清单并与目标环境比对；按质量、延迟或成本在授权候选中择优选择 OCR 或模型 |
| [planted.rs](../../../crates/core/src/service_runtime/planted.rs) | 仅调试构建（`planted-rules` 特性）启用的反例错误规则，用于验证 `runtime_parity.py` 期望表能检出差异 |
| [service_binding.rs](../../../crates/core/src/service_binding.rs)、[service_binding/saga.rs](../../../crates/core/src/service_binding/saga.rs) | 解析事务声明，核对目标能力，把效果展开成整批计划。Saga 子模块校验依赖图与逆向动作，生成业务键 |
| [service_transactions/mod.rs](../../../crates/core/src/service_transactions/mod.rs)、[outlook.rs](../../../crates/core/src/service_transactions/outlook.rs) | 事务账本命令入口 `apply`/`apply_late`（按 `Permission` 区分角色），以及非 Saga 推进情形的 `outlook` 下一动作视图 |
| [effects.rs](../../../crates/core/src/service_transactions/effects.rs)、[reconciliation.rs](../../../crates/core/src/service_transactions/effects/reconciliation.rs) | 外部操作的计划、批准、许可、派发与核对，以及尝试记录、证据收件箱与审批台视图（同目录含 `balance.rs`/`closing.rs`/`probing.rs`/`desk.rs`） |
| [resources.rs](../../../crates/core/src/service_transactions/resources.rs) | 库存修订、带期限的预留、原子调整组 |
| [children.rs](../../../crates/core/src/service_transactions/children.rs) | 父子调用与跨部署委托的结清证明。只有规则与单测，目前没有宿主调用 |
| [service_transactions/saga.rs](../../../crates/core/src/service_transactions/saga.rs) | `decision` 根据账本算出唯一的下一动作 |

## 步骤推进：`reduce`

宿主在持有提交锁时调用 `reduce`，慢操作要先做完：

1. `ExecutionScope::check` 核对请求、项目、包摘要、契约、`epoch`、节点、步号和输入没有变化。
2. `prepare` 再次校验效果。它核对能力声明，拒绝携带临时路径或凭据的效果，并限制步数：扣除定时等待后最多 20000 步。`wait` 的时长限制在 1 至 600 秒。
3. 在副本上应用效果。文件和材料效果必须带可信回执，业务、工作流、事务、提问、调用类效果交给宿主传入的端口。端口的写入与本次提交在同一个事务里。
4. 步号加一，写出检查点，再替换原状态。任何一步出错，原状态都不变。

返回值 `Next` 告诉宿主继续推进、产生了文件、定时唤醒，或者挂起等待。

步骤的命令号由请求 ID、步号和效果类型算出，恢复后重做同一步会得到相同的命令号，存储和外部目标据此去重。

## 效果分类与外部事实

`decision::boundary` 把效果分为三类：

| 类别 | 效果 | 宿主的处理 |
|---|---|---|
| `Pure` | `wait`、`continue`、`fail` | 直接提交 |
| `Atomic` | 其余效果，如提问、事务登记、子调用、完成 | 与步骤在同一个事务里提交 |
| `External` | `business`、`workflow`、`file`、`material` | 先保存意图，执行后把回执存成外部事实，再提交步骤 |

表中是内核的归类。集群的业务实体写入在步骤事务内完成，所以只有文件和材料走外部事实。

外部执行返回后，`revalidate` 核对执行权、步骤、授权和截止时间。不再匹配的回执标记为过期。下一个执行者用 `reverify` 核对，所依据的事实没有变化时采用，否则返回 `external_fact_stale`，只供核对。

## 检查点

`checkpoint` 记录步骤、包与契约摘要、状态与回执摘要、冻结字段、等待时间和判定，并以自身哈希 `seal` 封存。格式版本 `FORMAT = 1`，解释器 `devdesk.service/1`。声明 `execution_v1` 的服务，检查点里出现令牌、口令、进程号或临时目录时拒绝写入。

`restore` 在恢复前核对这些字段，不匹配时返回 `incompatible_checkpoint`。`decision::replay` 只核对一个检查点中的事实和判定。[replay.rs](../../../crates/core/src/service_runtime/replay.rs) 的 `history` 从每个事件之前的状态重新归约，比较裁定、状态和事件，供 `preflight --replay` 使用。检查点为此保存 `asked`（处理器给出的效果），`decision` 保存 `entry`（由哪条规则裁定）。没有这些字段的旧记录报告为不可比。`repin` 用于经过批准的发布迁移，只接受处于等待交互状态的请求。

## 失败判定

每个错误码在 `failure/codes.rs` 中归入一类，`decide` 按类别给出动作。新错误码要先登记，否则 Host 的测试失败，运行时则停下等待核对。

| 动作 | 场景 |
|---|---|
| `Defer` | 存储没有结果、资源被占用、Docker 等依赖不可用、处理器被中断。按次数加长间隔，没有次数上限 |
| `Reconcile` | 回执未知或外部事实过期，请求停下等待核对 |
| `Stop` | 能力被拒、检查点不兼容、缺少包、未登记的错误码（停住），或处理器拒绝（失败） |
| `Compensate` | 请求已有事务或本地调整，失败后先结清 |
| `Wait`、`Continue`、`Close` | 正常推进、等待与完成 |

## 事务账本

账本是单一可串行化冲突域上的纯状态机。宿主负责持锁、取数据库时钟、核对身份和提交，`Authority` 的全部字段都由宿主给出。

- 每次外部派发要先取得许可，消费许可后才能发送。已消费但没有结论的许可按“可能已生效”处理。
- `saga::decision` 的动作有 `permit`、`close_permit`、`probe`、`inverse`、`approve`、`review`、`abort`、`settle` 和 `resume`。`close_unsent` 结束没有发出的操作。`saga::never_sent` 记下已消费许可的进程在发送前放弃的尝试，目标证明其未生效后不计入 `max_attempts`。结果不明时持续查单，快速查询用完后转为低频并通知责任人。证据冲突转人工。账本不由 Saga 推进的情形（处理器停住、等待回答等）由 `outlook` 给出下一动作和责任人。
- 调用失败或取消后按登记的逆序逐项给出逆向动作。不可逆或超过可逆期限的操作转为人工处理。

操作员看到的状态与处理方法见[业务事务](../../runtime/transactions.md)。

## 谁在调用

| 调用方 | 位置 |
|---|---|
| 开发 Host 的服务调度 | [services/runner.rs](../../../crates/host/src/services/runner.rs)、[services/operations.rs](../../../crates/host/src/services/operations.rs) |
| 集群执行端与同包子调用 | [cluster/worker.rs](../../../crates/host/src/cluster/worker.rs)、[cluster/nested.rs](../../../crates/host/src/cluster/nested.rs) |
| 集群准入与绑定 | [cluster/admission.rs](../../../crates/host/src/cluster/admission.rs)、[cluster/binding.rs](../../../crates/host/src/cluster/binding.rs) |
| 集群事务与 Saga | [cluster/transactions.rs](../../../crates/host/src/cluster/transactions.rs)、[cluster/saga/driver.rs](../../../crates/host/src/cluster/saga/driver.rs) |
| 包安装时的能力清单校验 | [domain_packages/package.rs](../../../crates/adapters/src/domain_packages/package.rs) |

调用次序见[跨 Crate 调用链](../execution-flows.md)的链路 5 和 6。设计依据见[领域服务运行时架构](../../design/domain-service-runtime.md)。

## 测试

三个模块的单元测试与源码同目录，事务账本的用例在 [tests.rs](../../../crates/core/src/service_transactions/tests.rs) 和 [recovery_tests.rs](../../../crates/core/src/service_transactions/recovery_tests.rs)：

```bash
cargo test -p devdesk-core --locked service_runtime
cargo test -p devdesk-core --locked service_binding
cargo test -p devdesk-core --locked service_transactions
```

跨进程场景见[测试与扩展指南](../testing-and-extension.md)。
