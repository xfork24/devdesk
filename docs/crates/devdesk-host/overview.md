# `devdesk-host`：唯一可执行入口、服务装配与调度

`devdesk-host` 是 Workspace 中唯一的二进制 crate。它装配 L0 内核并提供 HTTP 服务与离线运维 CLI。默认构建装配内置工程扩展，禁用默认 feature 可构建无工程依赖的 Host。外部 L1 由 Host 独立审阅和登记。

## 4 篇专题地图

| 专题 | 核心模块与内容 |
|---|---|
| [HTTP、认证、SSE 与 CLI 入口](http-and-security.md) | `main.rs` 装配入口，`transport/` 管会话、事件和材料传输，`services/` 提供领域服务与 REST 接口，`domains/sandbox.rs` 发放能力桥授权 |
| [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) | `workspace/` 路由项目和全局请求。`workspace/configuration/`、`workspace/records/`、`workspace/runtime/` 处理对应功能，`lifecycle/authority.rs` 管实例围栏和生命周期 |
| [领域包目录、模板编排与性能回归](domains-and-templates.md) | `domains/` 负责领域安装、启停、查询、资源路由、跨项目委托、交接与发布，`workspace/configuration/templates.rs` 编排模板，`diagnostics/` 保存性能夹具 |
| [后台调度与跨项目协调](background-scheduling.md) | `workspace/scheduler.rs` 装配调度，`workspace/runtime/background.rs` 推进 9 个 `SchedulingStage` 并在停机时排空 |

## 架构不变量

- **项目显式隔离**：Host 不维护所有浏览器共享的“当前活动项目”；每个工程 RPC、产物下载或 SSE 流必须显式携带项目 ID。
- **应用边界不直接篡改状态**：`devdesk-host` 不绕过 `devdesk-core` 直接向业务状态集合写数据（由 `check-architecture.sh` 强制检查）；所有状态变更均经 `Engine` + OCC 提交完成。

源码入口：[main.rs](../../../crates/host/src/main.rs) · 全量文件索引：[files.md](files.md) · 运行二进制说明：[运行与部署设计](../../design/run-binary.md)。
