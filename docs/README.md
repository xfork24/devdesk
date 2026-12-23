# DevDesk 0.6 文档中心

DevDesk 的 L0 通用内核负责项目、权限、流程和持久化，L1 提供工作区、Git、测试等宿主扩展，L2 领域服务定义业务规则、执行和交付，L3 领域前端可以是自带工作台，也可以是外部网站。同一 Host 可同时启用多个领域。查看[四层职责与源码](design/domain-platform.md#四层职责与源码)或[接入新领域时改哪一层](design/domain-platform.md#接入新领域时改哪一层)。

## 文档目录总览

| 目录 | 定位 | 适用读者 |
|---|---|---|
| [系统架构设计](design/README.md) | 领域无关的整体架构、分层依赖、配置、工作流、Agent 运行时、数据存储与恢复、安全、运维与协议参考 | 架构师、核心开发者、系统集成方 |
| [Rust Crates 代码手册](crates/README.md) | Workspace 七个 Rust crate 的模块职责、SPI、端口实现、跨 crate 调用链与测试 | Rust 内核与扩展开发者 |
| [领域插件上手指南](onboard/README.md) | 从零初始化、建模、编写 Worker 处理器、构建 Web 页面到调试发布的完整实战教程 | 领域插件开发者 |
| [内核目录与权限资产](kernel/README.md) | `kernel/core` 通用配置、`kernel/engineering` 工程扩展工具及 `permissions/backends/` | 平台维护者、安全与运行环境维护者 |
| [领域开发 SDK](sdk/README.md) | `@devdesk/domain-sdk`、内核 SDK 契约、`devdesk-domain` CLI、Worker 运行时协议与前端构建工具链 | 领域插件与构建工具开发者 |
| [内置领域插件](plugins/README.md) | 软件开发、领域接入和打桩日报包的 L2 业务模型、流程与 L3 工作台 | 领域用户、参考实现阅读者 |
| [Web 工作台与前端套件](web/README.md) | `web/src/core/` 工作台外壳、`@devdesk/web-sdk`、`@devdesk/web-kit` API 及前端构建与规范 | 前端与工作台开发者 |

## 按目标查找文档

| 要完成的事 | 阅读入口 |
|---|---|
| 安装、启动、远程部署与故障排查 | [运行与部署指南](design/run-binary.md) · [安全与凭据](design/security.md) |
| 理解整体架构、分层与领域模型 | [系统总览](design/overview.md) · [分层与依赖](design/layers.md) · [核心概念](design/domain-model.md) |
| 理解领域包平台与制品依赖 | [领域包平台架构](design/domain-platform.md) · [构建与运行依赖](design/domain-platform.md#构建与运行依赖) |
| 分析新领域、评估能力缺口与治理架构变更 | [领域分析与分层演进](design/domain-platform.md#领域分析与分层演进) · [层内模块与变更验收](design/layers.md#层内模块与变更验收) · [治理计划](plans/architecture-quality-governance/PLAN.md) |
| 从零开发、调试并发布一个领域插件 | [上手导览](onboard/README.md) · [15 分钟快速上手](onboard/quickstart.md) · [SDK 总览](sdk/README.md) |
| 查阅领域包格式、CLI、Worker 与 Web 构建契约 | [内核 SDK 契约](sdk/kernel-sdk.md) · [CLI 与打包](sdk/cli-and-packaging.md) · [Worker 运行时](sdk/worker-runtime.md) · [Web 工具链](sdk/web-tooling.md) |
| 配置工作流、Agent、Model、Harness 与权限 | [配置如何生效](design/configuration.md) · [工作流](design/workflow.md) · [Agent 运行与通信](design/agent-runtime.md) · [内核核心目录](kernel/core-catalog.md) |
| 准备 Harness、模型服务与外部 HTTP/MCP 接入 | [模型与运行准备](design/run-binary.md#模型与运行准备) · [外部接入与 Harness 矩阵](design/reference/integrations.md#harness-与模型服务) |
| 了解权限预设与 8 个执行后端 | [权限与执行后端](kernel/permissions-and-backends.md) · [安全边界与凭据](design/security.md) · [macOS 签名与钥匙串](crates/devdesk-adapters/signing-and-keychain.md) |
| 运行软件开发交付流程 | [软件开发插件](plugins/software-development.md) · [岗位与 Agent](plugins/software-development.md#岗位与-agent) · [独立测试与项目回归](plugins/software-development.md#独立测试与项目回归) · [返工与验证范围](plugins/software-development.md#返工与验证范围) |
| 构建三包发行制品 | [内置领域与发行说明](plugins/README.md) |
| 接入非浏览器客户端或调用平台工具 | [工具与接口](design/interfaces.md) · [HTTP/JSON-RPC/SSE 参考](design/reference/rpc.md) · [平台工具与内部原语](design/reference/tools-and-primitives.md) |
| 理解 SQLite 分层存储、归档、并发与恢复 | [数据、并发与恢复](design/data-and-recovery.md) · [SQLite 基线](../sql/README.md) · [JSON Schema 契约](design/reference/contracts.md) |
| 开发或修改 Web Core / SDK / Kit | [Web 总览](web/README.md) · [Core 工作台](web/core-workbench.md) · [`@devdesk/web-sdk`](web/sdk.md) · [`@devdesk/web-kit`](web/kit.md) · [构建与规范](web/build-and-standards.md) |
| 阅读或修改 Rust 内核与工程扩展实现 | [Crates 手册](crates/README.md) · [跨模块调用链](crates/execution-flows.md) · [测试与扩展](crates/testing-and-extension.md) · [Rust 规范](crates/standards/rust.md) |

## 仓库级索引与历史归档

- **项目介绍与仓库指南**：[README.md](../README.md)（English）· [README.zh-CN.md](../README.zh-CN.md)（简体中文）· [AGENT.md](../AGENT.md)
- **基础契约与工程资产**：[SQLite 结构](../sql/README.md) · [JSON Schema](../schemas/README.md) · [权限目录](../permissions/README.md) · [测试索引](../tests/README.md) · [脚本索引](../scripts/README.md)
- **阶段性审计与差距记录**（带日期的快照，不代表当前行为）：[代码瘦身审计](cleanup-audit.md) · [调度与版本审查](audit-orchestration-versioning.md) · [架构差距计划](architecture-gap-plan.md)及[进度](architecture-gap-progress.md)
- **历史方案与性能记录**：[计划与验收归档](plans/README.md) · [性能基准归档](benchmarks/README.md) · [术语表](design/glossary.md)
