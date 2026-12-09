# 工作区装配、生命周期与功能路由

本专题说明 `Workspace` 如何装配全部底层 Crate、把 `Engine` 按作用域隔离管理、`Lifecycle` 如何保护 `/setup` 与 `/shutdown` 的并发一致性，以及各功能 RPC 模块的职责边界。

## 1. `Workspace` 装配与多作用域隔离（[workspace.rs](../../../crates/host/src/workspace.rs)）

`Workspace::open`（以及供测试显式注入适配器的 `open_with_adapters`）负责一次完整的数据集启动装配：

1. **初始化出厂包与注册扩展**：装载 `devdesk_adapters::factory_bundle::initialize()`，调用 [`devdesk_engineering_adapters::register()`](../../../crates/engineering-adapters/src/lib.rs) 与 [`devdesk_engineering_adapters::execution_adapters(root)`](../../../crates/engineering-adapters/src/lib.rs) 构造 `RoutingHarness`、`CliGit`、`CommandTests` 与 `GitHubPullRequests`。
2. **打开全局与领域存储**：打开 `GlobalStore`（持数据集独占锁），初始化 `DomainPackages`、运行准备服务、`EventHub` 与 `Background` 调度器。
3. **构造 `Engine`**：为全局配置、全局讨论与每个明确项目分别构造并缓存独立 `Engine`，注入 `SqliteStore`、`FileArtifacts`、`NativeTools`、`experience::Reader`、`ConfigurationBackend`、执行适配器以及 [`domains::ProjectReader`](../../../crates/host/src/domains.rs)（实现 `ports::DomainReader`）。一旦进入具体 `project_engine`，就不会受其他浏览器标签页切换项目的影响。

## 2. 进程生命周期与准入控制（[lifecycle.rs](../../../crates/host/src/lifecycle.rs)）

`Lifecycle` 维护当前 Host 进程的 `instance` UUID、单调 `revision` 与运行态，与数据库中的业务状态严格分层：

- **`Admission` 与 `Ticket`**：`/setup` 与 `/shutdown` 调用 `begin` 核对调用方携带的 `instance`、`revision` 与 `command_id`：
  - 若同 `command_id` 已完成，直接幂等重放原结果；
  - 若已有操作进行中，返回明确进行中状态；
  - 通过准入后颁发 `Ticket`，耗时加载或停机排空在锁外执行，即便发起请求的前端断开连接，正在进行的初始化或停机也不会中途丢失。
- **停机路径**：`/shutdown` 先阻断新调度与新写命令进入，关闭 SSE 流，调用 `Background::stop_and_drain` 排空后台阶段，再通过 `core::live_runs::stop_owned_runtime` 与 `stop_owned_external_tools` 核验所有归属本进程的 worker 与工具容器已安全停止。Host 重启后 `instance` 改变，旧页面无法误操作新进程。

## 3. 功能 RPC 分发模块

`/rpc` 按方法前缀与作用域将请求分发到职责单一的 Host 路由模块，由它们构造可信 `InvocationContext` 后调用 `core` 或专用只读服务：

| 模块 | 职责边界 |
|---|---|
| [governance.rs](../../../crates/host/src/governance.rs) | 配置定义、变更预览/发布与治理写入口 |
| [configuration_read.rs](../../../crates/host/src/configuration_read.rs) | 配置目录、正文、引用关系与项目配置上下文只读查询（绝不隐式写库） |
| [runtime_reads.rs](../../../crates/host/src/runtime_reads.rs) | 运行安装列表、工作流/对话历史与工具调用观测读取 |
| [runtime_setup.rs](../../../crates/host/src/runtime_setup.rs) | 显式触发的 Harness/Sandbox 镜像准备与协议验证入口 |
| [permission_resources.rs](../../../crates/host/src/permission_resources.rs) | 版本化 Permission Profile 管理与目标安全切换 |
| [model_providers.rs](../../../crates/host/src/model_providers.rs) | 模型服务商目录查询、连接路由与凭据授权/配置 |
| [integrations.rs](../../../crates/host/src/integrations.rs) | 外部 HTTP/MCP 发现、Skill 导入与 OAuth 发起/回调绑定 |
| [domains.rs](../../../crates/host/src/domains.rs) | 领域包生命周期、领域项目接入（`domain.project.create`）与 L1 扩展 RPC 委派 |

相关验证：`tests/entrypoints/lifecycle_contract.py`、`tests/entrypoints/dataset_protocol.py`，以及 `workspace.rs` 与 `lifecycle.rs` 内联单元测试。
