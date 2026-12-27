# Engine、端口与资源提交

本页说明 `Engine` 的装配结构、9 个后台调度阶段、端口清单、OCC 提交协议、RPC 合同和停机。领域服务的步骤推进在独立模块里，见[领域服务执行内核](service-runtime.md)。

## `Engine` 与 9 个 `SchedulingStage`（[lib.rs](../../../crates/core/src/lib.rs)）

`Engine` 持有所有端口句柄以及按阶段隔离的进程内分页游标（`workflow_intent_cursor`、`provider_tool_cursor`、`provider_poll_cursor`、`conversation_capture_cursor`、`peer_cursor`、`context_call_cursor`、`tool_cursor`、`experience_cursor`、`runtime_callback_cursors`）、进程内防重入表 `effect_in_flight`（[in_flight.rs](../../../crates/core/src/runtime/in_flight.rs)）和服务商限流后的放行次序 `provider_gate`（[provider_gate.rs](../../../crates/core/src/runtime/provider_gate.rs)）。L1 服务通过 `extension_services` 按类型注入。

`SchedulingStage` 将后台推进拆为 9 个独立阶段，由 `devdesk-host` 的调度器按项目公平调度。下表按职责排列，调度次序以 `SchedulingStage::ALL` 为准：

| 阶段 | 职责 |
|---|---|
| `Controllers` | 投递经理控制事件与唤醒受托控制会话 |
| `Tools` | 推进外部集成工具（HTTP/MCP）的派发、轮询与核对 |
| `Platform` | 推进平台工具步骤的准备、执行、观察、核对与回执回复 |
| `Extensions` | 推进通用扩展账本中的操作与回执核对，包括工程扩展的仓库与工作区操作 |
| `Conversations` | 推进会话启动、轮次派发、协议轮询与 worker 回收 |
| `Workflows` | 读取待处理工作流意图、求值完成规则与接纳输出 |
| `PlanChanges` | 推进等待停止条件的计划变更提交与恢复 |
| `Segments` | 推进已授权工作流分段委托（`workflow.segment.dispatch`）动作 |
| `Drivers` | 驱动确定性 Rust 工作流驱动器 |

## 主要端口与扩展提供者

表中依次列出 L0 通用端口、L1 工程端口和扩展提供者。 [L0 端口](../../../crates/core/src/application/ports.rs) · [工程端口](../../../crates/engineering/src/extension/ports.rs)

| 端口 trait | 定义位置 | 核心职责 | 生产实现位置 |
|---|---|---|---|
| `ProjectStore` | `ports.rs` | 组合端口，由 `ResourceCommitStore`（有界资源读取、OCC 原子提交、幂等重放）、`CatalogStore`（配置目录与源编解码）、`EntityStore`（领域实体与清除）、`WorkflowReadStore`、`RuntimeQueueStore` 与 `ExtensionStateStore` 组成 | `devdesk-adapters` (`SqliteStore`) |
| `ArtifactStore` | `ports.rs` | 事务外产物封存写入、SHA-256 校验与按身份读取 | `devdesk-adapters` (`FileArtifacts`) |
| `Harness` | `ports.rs` | 会话启动/轮询、轮次派发、观察拉取、工具回执、停止证明与清理 | `devdesk-adapters` (`RoutingHarness`) |
| `Git` | `engineering/src/extension/ports.rs` | 固定修订的仓库检查、工作树快照、候选提交与推进 | `devdesk-engineering-adapters` (`CliGit`) |
| `Tests` | `engineering/src/extension/ports.rs` | 无凭据隔离测试容器执行、轮询、停止、清理与核对 | `devdesk-engineering-adapters` (`CommandTests`) |
| `PullRequests` | `engineering/src/extension/ports.rs` | 远端分支/PR 规则观察、带 marker 的 PR 发布与合入核对 | `devdesk-engineering-adapters` (`GitHubPullRequests`) |
| `ToolExecutor` | `ports.rs` | HTTP/OpenAPI/MCP 外部工具的受管启动、轮询、核对与取消 | `devdesk-adapters` (`NativeTools`) |
| `AgentContextReader` | `ports.rs` | 无副作用读取项目知识、经验条目与跨步工作流输出 | `devdesk-adapters` (`experience::Reader`) |
| `DomainReader` | `ports.rs` | 调用活动领域包只读 handler、扩展 hook、资源集合与实体类型规范 | `devdesk-host` (`domains::ProjectReader`) |
| `SessionResources` | `ports.rs` | 解析并核验本次会话的 Harness/Sandbox 安装、权限资产与凭据引用 | `devdesk-adapters` (`SessionResourceAdapter`) |
| `CredentialCandidates` | `ports.rs` | 不可变凭据候选身份的核验与写入（不直接发布权威绑定） | `devdesk-adapters` (`credentials`) |
| `ConfigurationBackend` | `ports.rs` | 配置目录后端能力检查与底层源校验 | `devdesk-adapters` (`configuration_backend`) |
| `ProjectInventory` | `ports.rs` | 跨项目列表与目录元信息只读查询（供经理工作台使用） | `devdesk-adapters` (`GlobalStore`) |
| `MaterialProjects` | `ports.rs` | 解析材料引用所属的项目与领域，打开对应项目的 `Engine` | `devdesk-host` (`workspace/projects.rs`) |
| `ApplicationEnvironment` | `ports.rs` | 注入 UUID 分配与单调/墙钟时间（[environment.rs](../../../crates/core/src/application/environment.rs)） | 默认生产环境 / 测试确定性环境 |
| `QueryObservation` | `ports.rs` | 查询边界的性能/读取观测钩子 | `devdesk-adapters` (`performance`) |
| `CoreInputProvider` | [`spi/src/extensions/handler_registry.rs`](../../../crates/spi/src/extensions/handler_registry.rs) | 为领域处理器声明的输入采集只读事实，如通用工作区快照或 Git 快照 | 通用工作区、工程适配器及外部扩展桥 |
| `ReceiptVerifier` | [`spi/src/extensions/handler_registry.rs`](../../../crates/spi/src/extensions/handler_registry.rs) | 解释本扩展处理器的回执，给出结论与恢复建议 | 工程扩展 (`testing/`) |
| `PeerTransport` | [`spi/src/extensions/peer_transport.rs`](../../../crates/spi/src/extensions/peer_transport.rs) | 两个 Host 之间双向认证的通信链路 | `devdesk-adapters` (`integrations/peer_link.rs`)；同一 Host 内用 `devdesk-host` 的 `InProcess` |
| `WorkspaceLeaseProvider` | [`core/src/extension_spi/extension_spi.rs`](../../../crates/core/src/extension_spi/extension_spi.rs) | 为受管会话提供受作用域约束的工作区租约 | 通用工作区、工程适配器及外部扩展桥 |
| `PlatformExtension` | 同上 | L1 扩展的描述符、处理器执行与动态提供者 | 通用工作区、本机 OCR、工程扩展及外部扩展进程 |
| `EngineExtension` | 同上 | 扩展自己的后台阶段、命令、停机与恢复，沿用内核的 OCC 提交 | `devdesk-engineering` |
| `MaterialAccess` | 同上 | 按授权与摘要读取封存材料，或以隔离键封存新材料 | `Engine` |

## OCC 资源提交（[concurrency.rs](../../../crates/spi/src/resources/concurrency.rs)）

`concurrency.rs` 定义 `StoreNamespace`、`ResourceKey`、`ResourceVersion`、`ReadSet`、`ResourceChange` 与 `PreparedChangeSet`：

1. 命令准备阶段通过专用读取方法取得最小必要资源，并将所有参与决策的资源版本（含“目标必须不存在”的缺席版本）记录进 `ReadSet`。
2. `ReadSet::merge` 若发现同一 `ResourceKey` 在同一次准备中出现不同版本，立即返回冲突。
3. 外部 I/O（如写产物文件）在提交前完成；`ResourceCommitStore::commit_changes` 在 SQLite 短事务内原子校验整个 `ReadSet` 及集合版本令牌，写入变更、事件与 `command_id` 回执。

## RPC 合同、全局设置与在线停机

- **RPC 合同**。L0 与工程扩展分别声明访问级别、作用域和准入前提，由 `rpc_contracts::inventory()` 汇总。能力入口再合并外部扩展注册的 RPC，供领域包协议协商。 [L0 清单](../../../crates/spi/src/rpc_contracts.json) · [工程清单](../../../crates/engineering/src/rpc_contracts.json) · [能力汇总](../../../crates/spi/src/protocol/domain_protocol.rs)
- **[settings.rs](../../../crates/core/src/configuration/runtime/settings.rs)**：数据集级全局偏好设置，拥有独立资源版本，不与任何项目版本耦合。
- **[live_runs.rs](../../../crates/core/src/session/live_runs.rs)**：Host 关机或项目静止切换前调用 `Engine::stop_owned_runtime`，逐页结束本项目的活跃会话，再停止外部工具与平台测试，并续做未完成的 worker 清理。单项失败不中断其余清理，最后返回第一个错误。

相关验证：[resource_commits.rs](../../../crates/adapters/tests/resource_commits.rs)、[collection_versions.rs](../../../crates/adapters/tests/collection_versions.rs)、[settings_concurrency.rs](../../../crates/adapters/tests/settings_concurrency.rs)。
