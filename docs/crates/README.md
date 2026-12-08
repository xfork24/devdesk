# DevDesk Rust Crates 代码手册

本手册面向 DevDesk 开发者，覆盖 Cargo Workspace 中的全部 6 个 Rust Crate：从模块边界、核心类型与 Port 契约、状态与数据流转，到测试与扩展检查清单。系统设计原则与原因请结合[架构文档](../design/README.md)阅读。

## 推荐阅读路径

1. [仓库地图与 Workspace 总览](overview.md)：理解 6 个 Crate 的依赖 DAG、构建期嵌入资产与 Release Profile。
2. [跨 Crate 端到端调用链](execution-flows.md)：沿 4 条核心主链路跟踪 HTTP 请求、Agent 派发、领域包激活与工程交付。
3. 进入对应 Crate 的 `overview.md` 与专题文档；查具体文件职责时查看该 Crate 的 `files.md`。
4. 修改或新增能力前对照[测试与扩展指南](testing-and-extension.md)与[Rust 开发规范](standards/rust.md)。

## 6 个 Workspace Crate

| Crate | 定位 | 概览入口 | 全量文件索引 |
|---|---|---|---|
| `devdesk-domain` | 纯领域模型、配置源合同与无 I/O 校验规则 | [overview.md](devdesk-domain/overview.md) | [files.md](devdesk-domain/files.md) |
| `devdesk-core` | 应用用例 `Engine`、端口定义、OCC 与领域/扩展内核 | [overview.md](devdesk-core/overview.md) | [files.md](devdesk-core/files.md) |
| `devdesk-engineering` | 零 I/O 工程扩展元数据（`engineering.git/1`、`engineering.tests/1`） | [overview.md](devdesk-engineering/overview.md) | [files.md](devdesk-engineering/files.md) |
| `devdesk-adapters` | SQLite 存储、产物与归档、Harness/Docker 协议、领域包与凭据权限 | [overview.md](devdesk-adapters/overview.md) | [files.md](devdesk-adapters/files.md) |
| `devdesk-engineering-adapters` | 工程执行适配器装配：`CliGit`、`CommandTests`、`GitHubPullRequests` | [overview.md](devdesk-engineering-adapters/overview.md) | [files.md](devdesk-engineering-adapters/files.md) |
| `devdesk-host` | 唯一可执行入口：HTTP/SSE/认证、工作区装配、领域目录与后台调度 | [overview.md](devdesk-host/overview.md) | [files.md](devdesk-host/files.md) |

## 相关文档入口

- [Web 前端代码手册](../web/README.md) 与 [Web 构建与规范](../web/build-and-standards.md)
- [Kernel 内核出厂配置](../kernel/README.md)
- [Domain SDK 与领域构建](../sdk/README.md)
- [Plugins 领域包手册](../plugins/README.md)
- [系统架构设计](../design/README.md)（[分层设计](../design/layers.md)、[领域平台](../design/domain-platform.md)、[RPC 参考](../design/reference/rpc.md)、[工具参考](../design/reference/tools-and-primitives.md)）
- [开发者上手指南](../onboard/README.md)

> 源码链接配合符号名定位，不依赖行号作为稳定接口；修改文件增删后需同步刷新各 Crate 的 `files.md` 清单。
