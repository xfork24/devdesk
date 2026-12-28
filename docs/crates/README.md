# DevDesk Rust Crates 代码手册

本手册面向 DevDesk 开发者，说明 7 个 Rust crate 的模块职责、端口、调用链和测试位置。L0/L1/L2 的运行时职责见[领域平台架构](../design/domain-platform.md)。生产运行时的部署和使用见[领域服务运行时手册](../runtime/README.md)。

## 阅读顺序

1. [仓库地图与 Workspace 总览](overview.md)：源码分组、依赖图、嵌入资产和构建配置。
2. [跨 Crate 调用链](execution-flows.md)：RPC 写入、Agent 派发、领域包激活、工程交付、领域服务调用和 Saga 出站。
3. 对应 crate 的 `overview.md` 与专题页。查单个文件时看该 crate 的 `files.md`。
4. 修改前对照[测试与扩展指南](testing-and-extension.md)和[Rust 开发规范](standards/rust.md)。

## Crate 入口

| Crate | 定位 | 概览 | 文件索引 |
|---|---|---|---|
| `devdesk-domain` | 纯领域模型、配置源合同与无 I/O 校验规则 | [overview.md](devdesk-domain/overview.md) | [files.md](devdesk-domain/files.md) |
| `devdesk-spi` | 领域协议、扩展描述符、RPC 合同、事务声明类型、驱动能力与并发契约 | [领域协议与扩展](devdesk-core/domain-protocol-and-extensions.md) | [files.md](devdesk-spi/files.md) |
| `devdesk-core` | 应用用例 `Engine`、端口、OCC、扩展内核和领域服务执行内核 | [overview.md](devdesk-core/overview.md) | [files.md](devdesk-core/files.md) |
| `devdesk-engineering` | L1 工程扩展（`engineering.git/1`、`engineering.tests/1`）的描述符、端口、编排与恢复 | [overview.md](devdesk-engineering/overview.md) | [files.md](devdesk-engineering/files.md) |
| `devdesk-adapters` | SQLite 与 PostgreSQL 存储、产物与归档、Harness/Docker 协议、领域包、凭据与权限 | [overview.md](devdesk-adapters/overview.md) | [files.md](devdesk-adapters/files.md) |
| `devdesk-engineering-adapters` | 工程执行适配器：`CliGit`、`CommandTests`、`GitHubPullRequests` | [overview.md](devdesk-engineering-adapters/overview.md) | [files.md](devdesk-engineering-adapters/files.md) |
| `devdesk-host` | 唯一的可执行入口：开发 Host 与集群角色 | [overview.md](devdesk-host/overview.md) | [files.md](devdesk-host/files.md) |

## 相关文档

- [领域服务运行时架构](../design/domain-service-runtime.md)与[系统架构设计](../design/README.md)
- [RPC 参考](../design/reference/rpc.md)、[工具参考](../design/reference/tools-and-primitives.md)
- [Web 前端](../web/README.md)、[Kernel 出厂配置](../kernel/README.md)、[Domain SDK](../sdk/README.md)、[领域包手册](../plugins/README.md)
- [开发者上手指南](../onboard/README.md)

增删或移动 Rust 源码后，运行 `python3 scripts/check/check-docs.py --write` 刷新各 crate 的 `files.md`，再核对专题页中的路径和测试入口。
