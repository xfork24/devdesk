# 跨 Crate 端到端调用链

本页通过 4 条贯穿 Workspace 6 个 Crate 的核心主链路展示代码如何协作。异步阶段之间通过已持久化的资源记录、意图（intent）与事件游标衔接，而非在单一同步调用栈里穿透外部 I/O。

---

## 链路 1：HTTP `/rpc` 命令提交、OCC 写入与 SSE 广播

从客户端发出 JSON-RPC 写命令，到 SQLite 短事务原子提交并通知所有监听者：

1. **HTTP 接入与来源认证（`devdesk-host`）**：[main.rs](../../crates/host/src/main.rs) 的 `rpc` 处理器验证 Host/Origin、Cookie/Bearer 会话与连接策略，解码 JSON-RPC 请求并校验 `id` 和对象参数，拒绝非授权来源。
2. **作用域路由与可信上下文（`devdesk-host`）**：请求进入 [workspace/mod.rs](../../crates/host/src/workspace/mod.rs)（或按方法前缀分流至 [domains.rs](../../crates/host/src/domains.rs)、[governance.rs](../../crates/host/src/governance.rs) 等功能路由），根据明确的项目 ID 取得缓存的 `project_engine`（或全局配置/讨论 Engine），并在应用边界构造 `InvocationContext`（见 [invocation.rs](../../crates/core/src/invocation.rs)），绝不信任客户端伪造的 actor 字段。
3. **规则校验与 ReadSet 收集（`devdesk-core` + `devdesk-domain`）**：`Engine` 按 [rpc_contracts.rs](../../crates/spi/src/rpc_contracts.rs) 核对方法合同后进入具体用例（如 [workspace_commands.rs](../../crates/core/src/entity/workspace_commands.rs)、[workflow_dispatch.rs](../../crates/core/src/workflow/workflow_dispatch.rs) 或 [workflow_review.rs](../../crates/core/src/workflow/workflow_review.rs)）。用例先通过 `store.replay_commit` 检查幂等回执，再收集读到的所有资源版本形成 `ReadSet`（[concurrency.rs](../../crates/spi/src/concurrency.rs)），调用 `devdesk-domain` 纯规则检查状态与输入合法性，生成 `PreparedChangeSet`（含待写资源变更、事件与回执）。外部 I/O（如产物文件封存 `ArtifactSeal`）必须在事务外完成。
4. **OCC 原子提交与变更推送（`devdesk-adapters`）**：`Engine` 调用 `ProjectStore::commit_resources`，进入 [resource_commits/mod.rs](../../crates/adapters/src/storage/resource_commits/mod.rs)。SQLite 在短事务内逐条比对 `ReadSet` 中的 `ResourceVersion`（含“对象必须不存在”的缺席守卫）及集合版本令牌；若版本漂移返回 `revision_conflict`，若通过则原子写入资源表、事件表与命令回执表，并通过 [store_changes.rs](../../crates/adapters/src/performance/store_changes.rs) 发出变更通知。
5. **有界 SSE 推送（`devdesk-host`）**：[event_hub.rs](../../crates/host/src/event_hub.rs) 的 `EventHub` 接收存储变更后，按项目/全局作用域写入有界失效尾流，经 `/events` 推送给受 `BrowserEventBudget`（每浏览器源最多 4 条 SSE）约束的前端订阅者；客户端再按明确查询方法拉取更新。

---

## 链路 2：Agent 步骤派发、后台调度、协议桥与结构化输出接纳

从工作流派发一个 Agent 步骤，到容器内模型完成执行并产出可审计的冻结产物：

1. **派发与意图持久化（`devdesk-core`）**：经理 Agent（经 [provider_tools.rs](../../crates/core/src/session/provider_tools.rs) / [controller_calls.rs](../../crates/core/src/workflow/controller_calls.rs)）或确定性驱动调用 [workflow_dispatch.rs](../../crates/core/src/workflow/workflow_dispatch.rs) 的 `dispatch_step`。函数检查控制权、前置依赖、预算、冻结计划与权限后，在同一次原子提交中创建 `StepExecution`，并通过 `runtime_intent` 持久化 `session.open` 意图（绑定 `configured_execution_id`）。此时尚未启动容器。
2. **跨项目后台调度（`devdesk-host`）**：[background.rs](../../crates/host/src/background.rs) 的 `Background` 与 [workspace/mod.rs](../../crates/host/src/workspace/mod.rs) 的 `Workspace::tick` 按 9 个 `SchedulingStage`（`Controllers`、`Tools`、`Platform`、`Repositories`、`Conversations`、`Workflows`、`PlanChanges`、`Segments`、`Drivers`）驱动各项目 Engine，公平分配运行并发配额并防止单项目异常阻塞其他项目。
3. **会话装配与启动（`devdesk-core` → `devdesk-adapters`）**：
   - `Workflows` 阶段经 [workflow_runtime.rs](../../crates/core/src/workflow/workflow_runtime.rs) 读取待处理意图并核对资格，转入 [session_commands.rs](../../crates/core/src/session/session_commands.rs)、[session_assembly.rs](../../crates/core/src/session/session_assembly.rs) 与 [formal_sessions.rs](../../crates/core/src/session/formal_sessions.rs) 解析冻结运行资源（通过 `SessionResources` 端口）。
   - `Conversations` 阶段在 [conversation_runtime.rs](../../crates/core/src/session/conversation_runtime.rs) 中通过 `ports::Harness` 调用 [harness/mod.rs](../../crates/adapters/src/harness/mod.rs) 的 `RoutingHarness`。
4. **Docker 沙箱与协议桥（`devdesk-adapters`）**：[workspace.rs](../../crates/adapters/src/harness/workspace.rs) 物化只读或独占工作区租约（由已注册的 `WorkspaceViewProvider` 导出修订），[startup.rs](../../crates/adapters/src/harness/startup.rs) 与 [docker.rs](../../crates/adapters/src/harness/docker.rs) 启动无 Docker socket 的容器，[jsonl.rs](../../crates/adapters/src/harness/jsonl.rs) / [pi.rs](../../crates/adapters/src/harness/pi.rs) / [acp.rs](../../crates/adapters/src/harness/acp.rs) 维护 JSON-RPC/ACP 帧通信；OpenCode/mcode/ZCode 的宿主工具调用经 [bridge.rs](../../crates/adapters/src/harness/bridge.rs) 的单轮认证 MCP 桥回流到 `Engine`。
5. **观察入库与输出接纳（`devdesk-core` + `devdesk-domain`）**：`poll_session` 将供应商消息、交互和终态转为 `ConversationObservation`，由 [conversation_observations.rs](../../crates/core/src/session/conversation_observations.rs) 持久化。轮次终结后，[agent_output.rs](../../crates/core/src/session/agent_output.rs) 解析回复正文，[workflow_outputs.rs](../../crates/core/src/workflow/workflow_outputs.rs) 的 `prepare_native_outputs` 携带 `WorkflowOutputProof` 校验端口、交付结构、`spec_checks` 与来源，在 SQL 事务外通过 `FileArtifacts` 落盘 `ArtifactSeal`，随后短事务提交 `workflow_output`。最终 [workflow_evaluation.rs](../../crates/core/src/workflow/workflow_evaluation.rs) 采集 `WorkflowFacts` 调用 `CompletionRule::evaluate`（[workflow.rs](../../crates/domain/src/workflow.rs)），将步骤推进至 `awaiting_acceptance` 或 `waiting_confirmation`。

---

## 链路 3：领域包安装、激活、沙箱 Worker 执行与 `DomainReader`

从上传领域 ZIP 包，到 Host 切换活动代次并在隔离沙箱内执行领域只读 handler：

1. **安装与协议协商（`devdesk-host` → `devdesk-adapters` → `devdesk-core`）**：前端经 `/rpc` 调用 `domain.*` 命令，由 [domains.rs](../../crates/host/src/domains.rs) 分发至 [domain_packages/mod.rs](../../crates/adapters/src/domain_packages/mod.rs) 的 `DomainPackages`。适配器校验归档体积（`MAX_ARCHIVE = 2 MiB`）、路径安全与 manifest，调用 [domain_protocol.rs](../../crates/spi/src/domain_protocol.rs) 的 `Capabilities::admit`（要求 `PACKAGE_FORMAT = 2`、`DOMAIN_PROTOCOL = 2`）与 `Capabilities::negotiate`（逐项核对 `host` 版本、`handlers`、`extensions`、`rpc`）。
2. **握手校验与激活切换（`devdesk-adapters` + `devdesk-host`）**：激活前，[domain_packages/worker.rs](../../crates/adapters/src/domain_packages/worker.rs) 启动有界无网只读 Docker 容器（镜像固定 digest、`TIMEOUT = 15s`），挂载内核引导脚本 [domain-worker.mjs](../../crates/adapters/runtime/domain-worker.mjs) 与包入口执行 `describe` 握手，确认导出 handler 集合与契约匹配。激活切换在当前代次校验和项目静止条件下提交新 epoch，并通过 `/domain-events` SSE 广播代次变更，前端按 `/domain-assets/{epoch}/{digest}/{*path}` 拉取新包静态资源。
3. **运行期 `DomainReader` 回调（`devdesk-core` → `devdesk-host` → `devdesk-adapters`）**：当工作流或扩展逻辑需要执行领域 hook（如 `worktree_branch`、`pull_request_creation`、`test_discovery`）或读取扩展资源（如 `reporters`、`authoring_guidance`）时，[extensions.rs](../../crates/core/src/extension_spi/extensions.rs) 通过 `ports::DomainReader` 调用 [domains.rs](../../crates/host/src/domains.rs) 的 `ProjectReader`。`ProjectReader` 按项目冻结的包摘要解析已安装归档，若handler声明了 `core_inputs`（如 `engineering.git.head`、`engineering.git.snapshot`），则先经 `PlatformRegistry` 中的 `CoreInputProvider` 采集只读内核事实，再经 `domain-worker.mjs` 在隔离容器内执行对应 handler，将业务拒绝映射为 `domain_handler_rejected`、运行时故障映射为 `domain_worker_failed`。

---

## 链路 4：工程交付（Git / 测试 / GitHub PR）与 `operation_evidence` 门禁

从工作流执行工程平台工具，到通过受管 Git/Docker 测试/GitHub 适配器形成可验证的交付门禁：

1. **装配与语义登记（`devdesk-host` + `devdesk-engineering-adapters` + `devdesk-engineering`）**：[workspace/mod.rs](../../crates/host/src/workspace/mod.rs) 调用 [`devdesk_engineering_adapters::execution_adapters`](../../crates/engineering-adapters/src/lib.rs)，后者幂等调用 `register()` 向 `devdesk-core` 的 `PlatformRegistry` 登记 `devdesk_engineering` 的两组扩展描述符（`engineering.git/1`、`engineering.tests/1`）及 `GitHeadInputProvider`、`GitSnapshotInputProvider`、`CliGitWorkspaceViewProvider`，并返回具体实现：`CliGit`、`CommandTests`、`GitHubPullRequests`。
2. **证据门禁与请求准备（`devdesk-core`）**：当步骤触发 `git.source.publish`、`git.delivery.open`、`git.delivery.merge`、`git.publish` 或 `tests.run` 时，[platform_preparation.rs](../../crates/core/src/platform/platform_preparation.rs) 与 [platform_facts.rs](../../crates/core/src/platform/platform_facts.rs) 按冻结计划中的 `operation_evidence` 声明调用 [platform_delivery.rs](../../crates/engineering/src/platform_delivery.rs) 的 `prepare_operation_evidence`，核验前置源门禁（独立测试回执、评审批准、代码投影基线等），生成携带唯一 `operation_id` 的固定请求并持久化。
3. **无凭据测试与隔离 Git 交付（`devdesk-engineering-adapters`）**：
   - **测试**：[tests.rs](../../crates/engineering-adapters/src/tests.rs) 的 `CommandTests`（生产代码）导出固定修订源码，在无凭据、受管 Docker 容器内运行冻结测试配方，提供 `poll`/`stop`/`cleanup`/`reconcile` 语义，绝不采信模型文本声称的“测试通过”。
   - **Git 与代码投影**：[git.rs](../../crates/engineering-adapters/src/git.rs) 的 `CliGit` 与 [git_delivery_projection.rs](../../crates/engineering-adapters/src/git_delivery_projection.rs) 在协调器侧执行工作树快照、候选提交与纯代码投影提交（不改动源工作流分支或主线），保留跨丢失回执可恢复的确定性标识。
   - **GitHub PR 与远端门禁**：[github.rs](../../crates/engineering-adapters/src/github.rs) 与 [github_delivery.rs](../../crates/engineering-adapters/src/github_delivery.rs) 的 `GitHubPullRequests` 观察目标仓库既有分支保护规则而不篡改策略：未受保护分支使用精确远端 CAS，受保护分支走带唯一 marker 的 PR 门禁，支持断线后通过原 marker 核对恢复而不重复创建 PR。
4. **结果核对与幂等重试（`devdesk-core`）**：[platform_observations.rs](../../crates/core/src/platform/platform_observations.rs)、[platform_reconciliation.rs](../../crates/core/src/platform/platform_reconciliation.rs) 与 [publication_retry.rs](../../crates/engineering/src/publication_retry.rs) 区分“确认未发生”“已发生”与“结果未知”；对 `ReconciliationKind` 标记的写操作在超时或重启后先只读核对远端/本地事实，绝不盲目重复发射外部副作用。
