# `devdesk-host`：可执行入口、服务装配与调度

`devdesk-host` 是 Workspace 中唯一的二进制 crate，有两类入口：

- 默认启动开发 Host。它独占一个数据集，提供 HTTP、RPC、SSE、后台调度和离线运维命令，状态保存在 SQLite 与本地文件。默认构建装配内置工程扩展，禁用默认 feature 可构建无工程依赖的 Host。外部 L1 扩展由 Host 单独审阅和登记。
- 带 `--role` 时进入集群角色、包预检或证据导入，见[集群角色](cluster-roles.md)。

## 专题

| 专题 | 核心模块与内容 |
|---|---|
| [HTTP、认证、SSE 与 CLI 入口](http-and-security.md) | `main.rs` 解析命令行并装配路由，`transport/` 管理会话、事件和材料传输，`domains/sandbox.rs` 发放页面能力授权 |
| [工作区装配、生命周期与功能路由](workspace-and-lifecycle.md) | `workspace/` 路由项目和全局请求，`lifecycle/authority.rs` 管理实例围栏，`drain.rs` 与 `startup.rs` 处理排空和启动参数 |
| [领域包目录、领域服务与模板](domains-and-templates.md) | `domains/` 负责领域安装、启停、委托、交接与发布，`services/` 执行领域服务请求，`workspace/configuration/templates.rs` 编排模板 |
| [后台调度与跨项目协调](background-scheduling.md) | `workspace/scheduler.rs` 与 `workspace/runtime/background.rs` 推进 9 个 `SchedulingStage`，停机时排空 |
| [集群角色](cluster-roles.md) | `cluster/` 中的 Control、Runtime、Adapter，以及包预检和证据导入 |

## 不变量

- Host 不维护“当前活动项目”。工程 RPC、产物下载和 SSE 流都要显式给出项目 ID。
- 开发 Host 的状态变更经过 `Engine` 与 OCC 提交，领域服务请求写入独立的服务账本。`check-architecture.sh` 检查 Host 不直接修改业务状态集合。

源码入口：[main.rs](../../../crates/host/src/main.rs) · 文件索引：[files.md](files.md) · 运行说明：[开发 Host](../../design/run-binary.md)、[集群运行时](../../runtime/README.md)。
