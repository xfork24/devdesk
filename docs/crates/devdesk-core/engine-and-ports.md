# Engine、端口与资源提交

本专题说明 `Engine` 的装配结构、9 个后台调度阶段、全部端口 trait 清单、OCC 并发控制协议、RPC 入口合同以及全局设置与在线停机控制。

## `Engine` 与 9 个 `SchedulingStage`（[lib.rs](../../../crates/core/src/lib.rs)）

`Engine` 持有所有端口句柄以及按阶段隔离的进程内分页游标（`workflow_intent_cursor`、`provider_tool_cursor`、`provider_poll_cursor`、`conversation_*_cursor`、`context_call_cursor`、`tool_cursor`、`experience_cursor`、`runtime_callback_cursors`）和进程内防重入表 `effect_in_flight`（[in_flight.rs](../../../crates/core/src/in_flight.rs)）。

`SchedulingStage` 将后台推进拆为 9 个独立阶段，由 `devdesk-host` 的调度器按项目公平调度：

| 阶段 | 职责 |
|---|---|
| `Controllers` | 投递经理控制事件与唤醒受托控制会话 |
| `Tools` | 推进外部集成工具（HTTP/MCP）的派发、轮询与核对 |
| `Platform` | 推进平台工具步骤的准备、执行、观察、核对与回执回复 |
| `Repositories` | 推进仓库异步操作与工作副本/远端状态投影 |
| `Conversations` | 推进会话启动、轮次派发、协议轮询与 worker 回收 |
| `Workflows` | 读取待处理工作流意图、求值完成规则与接纳输出 |
| `PlanChanges` | 推进等待停止条件的计划变更提交与恢复 |
| `Segments` | 推进已授权工作流分段委托（`workflow.segment.dispatch`）动作 |
| `Drivers` | 驱动确定性 Rust 工作流驱动器 |

## 完整端口清单（15 个 `ports.rs` trait + 2 个扩展提供者 trait）

核心端口声明于 [ports.rs](../../../crates/core/src/ports.rs)，扩展回调提供者声明于 [handler_registry.rs](../../../crates/core/src/extension_spi/handler_registry.rs)：

| 端口 trait | 定义位置 | 核心职责 | 生产实现位置 |
|---|---|---|---|
| `EngineeringStore` | `ports.rs` | 有界资源读取、OCC 原子提交、幂等回执重放与专用查询 | `devdesk-adapters` (`SqliteStore`) |
| `ArtifactStore` | `ports.rs` | 事务外产物封存写入、SHA-256 校验与按身份读取 | `devdesk-adapters` (`FileArtifacts`) |
| `Harness` | `ports.rs` | 会话启动/轮询、轮次派发、观察拉取、工具回执、停止证明与清理 | `devdesk-adapters` (`RoutingHarness`) |
| `Git` | `ports.rs` | 固定修订的仓库检查、工作树快照、候选提交与推进 | `devdesk-engineering-adapters` (`CliGit`) |
| `Tests` | `ports.rs` | 无凭据隔离测试容器执行、轮询、停止、清理与核对 | `devdesk-engineering-adapters` (`CommandTests`) |
| `PullRequests` | `ports.rs` | 远端分支/PR 规则观察、带 marker 的 PR 发布与合入核对 | `devdesk-engineering-adapters` (`GitHubPullRequests`) |
| `ToolExecutor` | `ports.rs` | HTTP/OpenAPI/MCP 外部工具的受管启动、轮询、核对与取消 | `devdesk-adapters` (`NativeTools`) |
| `AgentContextReader` | `ports.rs` | 无副作用读取项目知识、经验条目与跨步工作流输出 | `devdesk-adapters` (`experience::Reader`) / `host` |
| `DomainReader` | `ports.rs` | 调用活动领域包只读 handler、扩展 hook、资源集合与实体类型规范 | `devdesk-host` (`domains::ProjectReader`) |
| `SessionResources` | `ports.rs` | 解析并核验本次会话的 Harness/Sandbox 安装、权限资产与凭据引用 | `devdesk-adapters` (`SessionResourceAdapter`) |
| `CredentialCandidates` | `ports.rs` | 不可变凭据候选身份的核验与写入（不直接发布权威绑定） | `devdesk-adapters` (`credentials`) |
| `ConfigurationBackend` | `ports.rs` | 配置目录后端能力检查与底层源校验 | `devdesk-adapters` (`configuration_backend`) |
| `ProjectInventory` | `ports.rs` | 跨项目列表与目录元信息只读查询（供经理工作台使用） | `devdesk-host` (`workspace`) |
| `ApplicationEnvironment` | `ports.rs` | 注入 UUID 分配与单调/墙钟时间（[environment.rs](../../../crates/core/src/environment.rs)） | 默认生产环境 / 测试确定性环境 |
| `QueryObservation` | `ports.rs` | 查询边界的性能/读取观测钩子 | `devdesk-adapters` (`performance`) |
| `CoreInputProvider` | `handler_registry.rs` | 为领域 handler 声明的 `core_inputs`（如 `engineering.git.head`/`snapshot`）采集只读内核事实 | `devdesk-engineering-adapters` |
| `WorkspaceViewProvider` | `handler_registry.rs` | 为受管 Harness 会话导出固定修订工作区、准备隔离 rebase 材料及修复搬迁工作树 | `devdesk-engineering-adapters` (`CliGitWorkspaceViewProvider`) |

## OCC 资源提交（[concurrency.rs](../../../crates/core/src/concurrency.rs)）

`concurrency.rs` 定义 `StoreNamespace`、`ResourceKey`、`ResourceVersion`、`ReadSet`、`ResourceChange` 与 `PreparedChangeSet`：

1. 命令准备阶段通过专用读取方法取得最小必要资源，并将所有参与决策的资源版本（含“目标必须不存在”的缺席版本）记录进 `ReadSet`。
2. `ReadSet::merge` 若发现同一 `ResourceKey` 在同一次准备中出现不同版本，立即返回冲突，绝不静默覆盖。
3. 外部 I/O（如写产物文件）在提交前完成；`EngineeringStore::commit_resources` 在 SQLite 短事务内原子校验整个 `ReadSet` 及集合版本令牌，写入变更、事件与 `command_id` 回执。

## RPC 合同、全局设置与在线停机

- **[rpc_contracts.rs](../../../crates/core/src/rpc_contracts.rs) / [rpc_contracts.json](../../../crates/core/src/rpc_contracts.json)**：单一事实来源的 RPC 入口清单，声明每个方法的访问级别（含 `Retired` 过滤）、作用域与准入前提，同时被 `Capabilities::current()` 发布用于领域包协议协商。
- **[settings.rs](../../../crates/core/src/configuration/settings.rs)**：数据集级全局偏好设置，拥有独立资源版本，不与任何项目版本耦合。
- **[live_runs.rs](../../../crates/core/src/session/live_runs.rs)**：`stop_owned_runtime` 与 `stop_owned_external_tools` 在 Host 关机或项目静止切换前，逐一停止并核对当前进程归属的活跃 Harness worker 与外部工具容器。

相关验证：[resource_commits.rs](../../../crates/adapters/tests/resource_commits.rs)、[collection_versions.rs](../../../crates/adapters/tests/collection_versions.rs)、[settings_concurrency.rs](../../../crates/adapters/tests/settings_concurrency.rs)。
