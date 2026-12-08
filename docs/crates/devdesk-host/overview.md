# `devdesk-host`：唯一可执行入口、服务装配与调度

`devdesk-host` 是 Workspace 中唯一的二进制 Crate（分层秩 4），向下装配全部 5 个库 Crate（`devdesk-domain`、`devdesk-core`、`devdesk-engineering`、`devdesk-adapters`、`devdesk-engineering-adapters`），既提供本地/远程 HTTP 服务，也承担离线存储维护、能力打印、Linux 沙箱策略与 macOS 钥匙串授权等 CLI 子命令。

## 4 篇专题地图

| 专题 | 核心模块与内容 |
|---|---|
| [HTTP、认证、SSE 与 CLI 入口](http-and-security.md) | `main.rs`（全部 11 条 HTTP 路由、来源与 Bearer/Cookie 认证、全量 CLI 子命令）、`event_hub.rs`（`EventHub` 与 4 流浏览器预算） |
| [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) | `workspace.rs`（`Workspace`、`execution_adapters`、`ProjectReader`）、`lifecycle.rs`（`Lifecycle`/`Ticket`/`Admission`）、`governance.rs`、`configuration_read.rs`、`runtime_*.rs`、`permission_resources.rs`、`model_providers.rs`、`integrations.rs`、`github_projects.rs` |
| [领域包目录、模板编排与性能回归](domains-and-templates.md) | `domains.rs`（`ProjectReader`、`domain.*`/`query.domain.*`/`query.core.git.*`、`/domain-events`、`/domain-assets/`）、`templates.rs`、以及测试与性能夹具模块 |
| [后台调度与跨项目协调](background-scheduling.md) | `background.rs`（`Background` 调度循环、9 个 `SchedulingStage` 公平推进与停机排空） |

## 架构不变量

- **项目显式隔离**：Host 不维护所有浏览器共享的“当前活动项目”；每个工程 RPC、产物下载或 SSE 流必须显式携带项目 ID。
- **应用边界不直接篡改状态**：`devdesk-host` 不绕过 `devdesk-core` 直接向业务状态集合写数据（由 `check-architecture.sh` 强制检查）；所有状态变更均经 `Engine` + OCC 提交完成。

源码入口：[main.rs](../../../crates/host/src/main.rs) · 全量文件索引：[files.md](files.md) · 运行二进制说明：[运行与部署设计](../../design/run-binary.md)。
