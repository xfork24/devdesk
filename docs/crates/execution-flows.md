# 跨 Crate 调用链

本页按 6 条调用链说明各 crate 如何协作。链路 1 至 4 在开发 Host 内完成，异步阶段靠已持久化的资源记录、意图和事件游标衔接。链路 5、6 是领域服务的执行与外部业务操作，集群和开发 Host 共用同一个执行内核。

## 链路 1：HTTP `/rpc` 命令提交、OCC 写入与 SSE 广播

从客户端发出 JSON-RPC 写命令，到 SQLite 短事务提交并通知监听者。

1. **HTTP 接入与来源认证（`devdesk-host`）**：[main.rs](../../crates/host/src/main.rs) 的 `rpc` 处理器验证 Host/Origin、Cookie/Bearer 会话与连接策略，解码 JSON-RPC 请求并校验 `id` 和对象参数。
2. **作用域路由与可信上下文（`devdesk-host`）**：请求进入 [workspace/mod.rs](../../crates/host/src/workspace/mod.rs)（或按方法前缀分流至 [domains/mod.rs](../../crates/host/src/domains/mod.rs)、[governance.rs](../../crates/host/src/workspace/records/governance.rs) 等功能路由），根据明确的项目 ID 取得缓存的 `project_engine`（或全局配置/讨论 Engine），并在应用边界构造 `InvocationContext`（见 [invocation.rs](../../crates/core/src/application/invocation.rs)）。客户端提交的 actor 字段不作为身份依据。
3. **规则校验与 ReadSet 收集（`devdesk-core` + `devdesk-domain`）**：`Engine` 按 [rpc_contracts.rs](../../crates/spi/src/protocol/rpc_contracts.rs) 核对方法合同后进入具体用例（如 [workspace_commands.rs](../../crates/core/src/entity/workspace_commands.rs)、[workflow_dispatch.rs](../../crates/core/src/workflow/execution/workflow_dispatch.rs) 或 [workflow_review.rs](../../crates/core/src/workflow/planning/workflow_review.rs)）。用例先通过 `store.replay_commit` 检查幂等回执，再收集读到的所有资源版本形成 `ReadSet`（[concurrency.rs](../../crates/spi/src/resources/concurrency.rs)），调用 `devdesk-domain` 纯规则检查状态与输入合法性，生成 `PreparedChangeSet`（含待写资源变更、事件与回执）。产物封存等外部 I/O 在事务外完成。
4. **OCC 原子提交与变更推送（`devdesk-adapters`）**：`Engine` 调用 `ResourceCommitStore::commit_changes`（`ProjectStore` 的组成端口之一），进入 [resource_commits/mod.rs](../../crates/adapters/src/storage/resource_commits/mod.rs)。SQLite 在短事务内逐条比对 `ReadSet` 中的 `ResourceVersion`（含“对象必须不存在”的缺席守卫）及集合版本令牌。版本漂移时返回 `revision_conflict`，通过则写入资源表、事件表与命令回执表，并由 [store_changes.rs](../../crates/adapters/src/performance/store_changes.rs) 发出变更通知。
5. **有界 SSE 推送（`devdesk-host`）**：[event_hub.rs](../../crates/host/src/transport/event_hub.rs) 的 `EventHub` 接收存储变更后，按项目/全局作用域写入有界失效尾流，经 `/events` 推送给前端订阅者。[event_admission.rs](../../crates/host/src/transport/event_admission.rs) 的 `EventAdmission` 限制并发流，HTTP/1 浏览器连接池最多 4 条。客户端收到失效提示后按查询方法拉取更新。

## 链路 2：Agent 步骤派发、后台调度、协议桥与结构化输出接纳

从工作流派发一个 Agent 步骤，到容器内模型完成执行并产出冻结产物。

1. **派发与意图持久化（`devdesk-core`）**：经理 Agent（经 [provider_tools.rs](../../crates/core/src/session/provider_tools.rs) / [controller_calls.rs](../../crates/core/src/workflow/controller/controller_calls.rs)）或确定性驱动调用 [workflow_dispatch.rs](../../crates/core/src/workflow/execution/workflow_dispatch.rs) 的 `dispatch_step`。函数检查控制权、前置依赖、预算、冻结计划与权限后，在同一次原子提交中创建 `StepExecution`，并通过 `runtime_intent` 持久化 `session.open` 意图（绑定 `configured_execution_id`）。此时尚未启动容器。
2. **跨项目后台调度（`devdesk-host`）**：[background.rs](../../crates/host/src/workspace/runtime/background.rs) 的 `Background` 与 [workspace/scheduler.rs](../../crates/host/src/workspace/scheduler.rs) 的 `Workspace::tick` 分阶段驱动各项目 Engine。`Extensions` 阶段推进通用扩展账本中的待执行操作。阶段列表见[后台调度](devdesk-host/background-scheduling.md)。
3. **会话装配与启动（`devdesk-core` → `devdesk-adapters`）**：
   - `Workflows` 阶段经 [workflow_runtime.rs](../../crates/core/src/workflow/execution/workflow_runtime.rs) 读取待处理意图并核对资格，转入 [session_commands.rs](../../crates/core/src/session/session_commands.rs)、[session_assembly.rs](../../crates/core/src/session/session_assembly.rs) 与 [formal_sessions.rs](../../crates/core/src/session/formal_sessions.rs) 解析冻结运行资源（通过 `SessionResources` 端口）。
   - `Conversations` 阶段在 [conversation_runtime.rs](../../crates/core/src/session/conversation/conversation_runtime.rs) 中通过 `ports::Harness` 调用 [harness/mod.rs](../../crates/adapters/src/harness/mod.rs) 的 `RoutingHarness`。
4. **Docker 沙箱与协议桥（`devdesk-adapters`）**：[workspace.rs](../../crates/adapters/src/harness/workspace.rs) 物化只读或独占工作区租约（由已注册的 `WorkspaceLeaseProvider` 导出修订），[startup.rs](../../crates/adapters/src/harness/startup.rs) 与 [docker.rs](../../crates/adapters/src/harness/docker.rs) 启动无 Docker socket 的容器，[jsonl.rs](../../crates/adapters/src/harness/jsonl.rs) / [pi.rs](../../crates/adapters/src/harness/pi.rs) / [acp.rs](../../crates/adapters/src/harness/acp.rs) 维护 JSON-RPC/ACP 帧通信；OpenCode/mcode/ZCode 的宿主工具调用经 [bridge.rs](../../crates/adapters/src/harness/bridge.rs) 的单轮认证 MCP 桥回流到 `Engine`。
5. **观察入库与输出接纳（`devdesk-core` + `devdesk-domain`）**：`poll_session` 将供应商消息、交互和终态转为 `ConversationObservation`，由 [conversation_observations.rs](../../crates/core/src/session/conversation/conversation_observations.rs) 持久化。轮次终结后，[agent_output.rs](../../crates/core/src/session/agent_output.rs) 解析回复正文，[workflow_outputs.rs](../../crates/core/src/workflow/evidence/workflow_outputs.rs) 的 `prepare_native_outputs` 携带 `WorkflowOutputProof` 校验端口、交付结构、`spec_checks` 与来源，在 SQL 事务外通过 `FileArtifacts` 落盘 `ArtifactSeal`，随后短事务提交 `workflow_output`。最终 [workflow_evaluation.rs](../../crates/core/src/workflow/execution/workflow_evaluation.rs) 采集 `WorkflowFacts` 调用 `CompletionRule::evaluate`（[workflow/mod.rs](../../crates/domain/src/workflow/mod.rs)），将步骤推进至 `awaiting_acceptance` 或 `waiting_confirmation`。

## 链路 3：领域包安装、激活、沙箱 Worker 执行与 `DomainReader`

从上传领域 ZIP 包，到 Host 切换活动代次并在沙箱内执行领域处理器。

1. **审阅、安装与协议协商**：客户端调用 `domain.review` 和 `domain.install`，由 [domains/mod.rs](../../crates/host/src/domains/mod.rs) 分发给 [DomainPackages](../../crates/adapters/src/domain_packages/mod.rs)。适配器校验归档、清单、配置源和包内签名，不逐个比对清单中的文件摘要。[SPI 协议](../../crates/spi/src/protocol/domain_protocol.rs)要求格式 2 和领域协议 3，并协商处理器、扩展及 RPC。Host 版本只作展示，不参与准入。
2. **握手与激活切换**：Host 在激活有处理器的包前，通过 [领域 Worker](../../crates/adapters/src/domain_packages/worker.rs) 使用 Docker ESM 或受限 [WASM 运行时](../../crates/adapters/src/domain_packages/wasm_worker.rs)校验握手。激活提交目标领域的新代次，并通过 `/domain-events` 发布目录变化。Web Core 为新页面申请对应版本的 iframe 能力。其他领域保留自身代次。
3. **运行期 `DomainReader` 回调**：工作流或扩展需要执行 L2 钩子或读取其资源时，[扩展 SPI](../../crates/core/src/extension_spi/extensions.rs)通过 `ports::DomainReader` 调用 [ProjectReader](../../crates/host/src/domains/mod.rs) 读取项目绑定的包。处理器若声明了 `core_inputs`，先由提供者收集只读事实，再调用声明的 Worker。业务拒绝和 Worker 故障分别映射为 `domain_handler_rejected` 与 `domain_worker_failed`。

## 链路 4：工程交付（Git / 测试 / GitHub PR）与 `operation_evidence` 门禁

从工作流执行工程平台工具，到通过 Git、Docker 测试和 GitHub 适配器形成可核对的交付证据。

1. **装配与语义登记**：启用工程扩展时，Host 经 `composition.rs` 调用 `execution_adapters()` 装配 `EngineeringServices`。注册入口登记工程描述符、Git 输入与工作区租约，具体执行器为 `CliGit`、`CommandTests` 和 `GitHubPullRequests`。 [Host 装配](../../crates/host/src/composition.rs) · [注册与工厂](../../crates/engineering-adapters/src/lib.rs)
2. **证据门禁与请求准备**：L1 准备工程操作计划。L0 按冻结的 `operation_evidence` 组装独立测试、评审、候选版本等规定事实，并调用 L2 校验器。适用的证据通过后，平台按持久化意图和操作身份推进执行。 [L1 操作计划](../../crates/engineering/src/platform/platform_plan.rs) · [L0 证据准备](../../crates/core/src/workflow/evidence/operation_evidence.rs) · [软件开发交付验证器](../../plugins/software-development/runtime/worker.mjs)
3. **无凭据测试与隔离 Git 交付（`devdesk-engineering-adapters`）**：
   - **测试**：[execution/command_tests.rs](../../crates/engineering-adapters/src/execution/command_tests.rs) 的 `CommandTests`（生产代码）导出固定修订源码，在无凭据、受管 Docker 容器内运行冻结测试配方，提供 `poll`、`stop`、`cleanup`、`reconcile` 语义。测试结论只来自容器退出码和报告器产物。
   - **Git 与代码投影**：[git/mod.rs](../../crates/engineering-adapters/src/git/mod.rs) 的 `CliGit` 与 [git/delivery_projection.rs](../../crates/engineering-adapters/src/git/delivery_projection.rs) 在协调器侧执行工作树快照、候选提交与纯代码投影提交，不改动源工作分支或主线。候选与推进使用确定性标识，回执丢失后可从 Git 对象核对。
   - **GitHub PR 与远端门禁**：[github/mod.rs](../../crates/engineering-adapters/src/github/mod.rs) 与 [github/delivery.rs](../../crates/engineering-adapters/src/github/delivery.rs) 的 `GitHubPullRequests` 只读取目标仓库的分支保护规则，不修改策略。未受保护分支使用精确远端 CAS，受保护分支走带唯一 marker 的 PR。断线后按原 marker 查回已有 PR。
4. **结果核对与幂等重试（`devdesk-core`）**：[platform_observations.rs](../../crates/core/src/platform/platform_observations.rs)、[platform_reconciliation.rs](../../crates/core/src/platform/platform_reconciliation.rs) 与 [publication_retry.rs](../../crates/engineering/src/delivery_recovery/publication_retry.rs) 区分“确认未发生”“已发生”与“结果未知”。带 `ReconciliationKind` 标记的写操作在超时或重启后先只读核对远端或本地事实，再决定是否重试。

## 链路 5：一次领域服务调用

### 集群：从受理到归档

1. **受理（Control）**：`POST /rpc` 进入 [cluster/api.rs](../../crates/host/src/cluster/api.rs) 的 `handle`，按令牌找到调用者后进入 `Cluster::rpc`。`service.submit` 调用 `admit`：先按调用者和 `request_key` 查重放回执，再检查队列上限、配额和暂停状态，用 `DomainPackages::validate_service` 校验输入，核对交互模式和已上传文件，由 [admission.rs](../../crates/host/src/cluster/admission.rs) 核对能力授权。受管发布模式下还会为请求固定发布版本。
2. **落库（Control）**：`Cluster::save` 在一个 [`service_cluster`](../../crates/adapters/src/storage/service_cluster.rs) 事务里写入请求、`request.accepted` 事件、待投递的 Webhook 和提交回执。事务先锁定本作用域的 `runtime_authority` 行并核对世代，再取数据库时钟。
3. **领取（Runtime）**：[scheduling.rs](../../crates/host/src/cluster/scheduling.rs) 的循环调用 [worker.rs](../../crates/host/src/cluster/worker.rs) 的 `claim`。它检查并发名额和包是否就绪，选出到期的请求，给 `epoch` 加一，写入节点身份和租约截止时间。
4. **执行（Runtime）**：`execute` 启动续租线程，`drive` 循环推进步骤：
   - `decision::restore` 核对检查点，`admission::recheck` 重查授权。
   - `ServiceBundle::advance`（[invocation.rs](../../crates/adapters/src/domain_packages/invocation.rs)）在沙箱里运行包内处理器，得到下一个效果，`service_runtime::prepare` 校验它。
   - 材料和文件效果先以 `effect.prepared` 保存意图，再由 `admission::run_external` 在事务外执行，并把回执存成 `external_fact`。
5. **提交（Runtime）**：新事务用 `current` 核对节点、`epoch` 和租约，`advance` 调用 `service_runtime::reduce` 应用效果，推进步号并写出检查点，最后由 `Cluster::save` 提交。请求仍为 `running` 时继续下一步，等待交互、定时、Agent 或事务结清时退出循环并释放名额。
6. **归档（Control）**：请求进入终态时 `save` 写入 `archive` 任务。后台 `archive` 读出全部事件，写入对象存储，再在事务里固定对象并登记摘要。

### 开发 Host：同一个 `reduce`

`service.submit` 或 `/v1` 提交把请求写入数据集的 `domain-services.sqlite3`。[services/runner.rs](../../crates/host/src/services/runner.rs) 的调度线程挑出可运行的请求，每次最多推进 16 步：

1. `decision::restore` 核对检查点，处理器返回效果，`prepare` 校验。
2. 意图写入服务账本。材料、业务、工作流和文件效果在账本事务外执行，回执存成 `external_fact.v1`。
3. 账本写事务里调用 `service_runtime::reduce`。[runner/local.rs](../../crates/host/src/services/runner/local.rs) 提供端口：业务写入走项目 `Engine`，工作流步骤走链路 2。

两端的差别在存储、执行权和端口。开发 Host 由进程内的 `Claim` 保证一个请求同时只有一个执行者，集群用数据库中的租约。内核职责见[领域服务执行内核](devdesk-core/service-runtime.md)，角色细节见[集群角色](devdesk-host/cluster-roles.md)。

## 链路 6：一次 Saga 出站

处理器只提出业务事实，外部调用由持有目标凭据的 Adapter 进程发出。

1. **登记（Runtime）**：处理器返回 `transaction` 效果。[cluster/binding.rs](../../crates/host/src/cluster/binding.rs) 的 `transaction_effect` 用 [`service_binding::plans`](../../crates/core/src/service_binding.rs) 按签名声明解析出整批计划，[cluster/saga.rs](../../crates/host/src/cluster/saga.rs) 的 `bind` 把操作写进事务账本。请求转为 `blocked`，执行名额释放。
2. **排队**：每次 `Cluster::save` 都调用 `saga::schedule`，由 [`service_transactions::saga::decision`](../../crates/core/src/service_transactions/saga.rs) 算出下一动作并写入 `saga_outbox`。
3. **许可与派发（Adapter）**：[saga/driver.rs](../../crates/host/src/cluster/saga/driver.rs) 的 `run` 循环取出到期任务。动作为 `permit` 时先在目标通道（[saga/lane.rs](../../crates/host/src/cluster/saga/lane.rs)）占一个位置并提交一张短时许可。随后 [saga/call.rs](../../crates/host/src/cluster/saga/call.rs) 在独立线程中由 `consume` 消费许可、把操作记为已派发并排好查单任务，发送前 `recheck` 再核对一次请求修订、授权和截止时间。
4. **发送**：[saga/wire.rs](../../crates/host/src/cluster/saga/wire.rs) 的 `exchange` 发出一次 POST，不跟随重定向，也不重试。
5. **收证（Adapter）**：[saga/inbox.rs](../../crates/host/src/cluster/saga/inbox.rs) 的 `ingest` 用目标密钥链核对 Ed25519 回执，先存入 `saga_inbox`，再由 `judge` 判断并经 `apply_late` 写入账本。没收到回执时，已排好的查单任务按原业务键查询。
6. **继续**：[`binding::next`](../../crates/host/src/cluster/binding.rs) 确认整批足额生效后合成可信回执，请求重新排队，回到链路 5。失败或取消时，`decision` 给出逆向动作，由同一循环执行补偿。

审批、人工核对与补偿的操作方法见[业务事务](../runtime/transactions.md)。开发 Host 没有出站角色，外部操作停在待授权状态，见[领域包目录与服务](devdesk-host/domains-and-templates.md)。
