# `devdesk-host`：唯一可执行入口、服务装配与调度

`devdesk-host` 是 Workspace 中唯一的二进制 crate。它装配 L0 内核并提供 HTTP 服务与离线运维 CLI。默认构建装配内置工程扩展，禁用默认 feature 可构建无工程依赖的 Host。外部 L1 由 Host 独立审阅和登记。

## 4 篇专题地图

| 专题 | 核心模块与内容 |
|---|---|
| [HTTP、认证、SSE 与 CLI 入口](http-and-security.md) | `main.rs`（HTTP 路由、来源与会话校验、CLI）、`domain_sandbox.rs`（能力桥授权）、`event_hub.rs`（事件流与浏览器连接预算） |
| [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) | `workspace/`（项目装配、全局讨论与调度）、`lifecycle.rs`、`governance.rs`、`configuration_read.rs` 与其他功能模块 |
| [领域包目录、模板编排与性能回归](domains-and-templates.md) | `domains.rs`（领域安装、启停、查询、事件与资源路由）、`templates.rs` 及测试与性能夹具 |
| [后台调度与跨项目协调](background-scheduling.md) | `background.rs`（`Background` 调度循环、9 个 `SchedulingStage` 公平推进与停机排空） |

## 架构不变量

- **项目显式隔离**：Host 不维护所有浏览器共享的“当前活动项目”；每个工程 RPC、产物下载或 SSE 流必须显式携带项目 ID。
- **应用边界不直接篡改状态**：`devdesk-host` 不绕过 `devdesk-core` 直接向业务状态集合写数据（由 `check-architecture.sh` 强制检查）；所有状态变更均经 `Engine` + OCC 提交完成。

源码入口：[main.rs](../../../crates/host/src/main.rs) · 全量文件索引：[files.md](files.md) · 运行二进制说明：[运行与部署设计](../../design/run-binary.md)。
