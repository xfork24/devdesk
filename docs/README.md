# DevDesk 文档

DevDesk 把行业业务做成领域服务：在开发 Host 上建模、开发和验收，签名后部署到生产集群运行。项目介绍见[中文 README](../README.zh-CN.md)或[英文 README](../README.md)。

## 从哪里开始

| 你要做的事 | 先读 | 再读 |
|---|---|---|
| 了解 DevDesk 是什么 | [系统总览](design/overview.md) | [领域平台架构](design/domain-platform.md) · [术语表](design/glossary.md) |
| 开发一个领域服务 | [上手指南](onboard/README.md) | [快速开始](onboard/quickstart.md) · [复用平台能力的标准](onboard/l0-l1-reuse-standard.md) · [SDK](sdk/README.md) |
| 把服务部署到生产 | [运行时手册](runtime/README.md) | [部署](runtime/deployment.md) · [发布与升级](runtime/releases.md) |
| 接入扣款、库存等外部系统 | [业务事务](runtime/transactions.md) | [接入目标系统](sdk/target-adapter.md) · [运行时架构](design/domain-service-runtime.md) |
| 维护生产环境 | [日常运维](runtime/operations.md) | [存储与恢复](runtime/storage-and-recovery.md) |
| 从外部网站调用服务 | [领域服务接入参考](design/reference/domain-service-api.md) | [HTTP、RPC 与事件](design/reference/rpc.md) |
| 安装和维护开发 Host | [运行指南](design/run-binary.md) | [权限与凭据](design/security.md) |
| 使用内置的接入与研发流程 | [领域接入](plugins/domain-onboarding.md) | [软件开发](plugins/software-development.md) |
| 配置工作流、Agent 与模型 | [配置生命周期](design/configuration.md) | [工作流](design/workflow.md) · [Agent 运行](design/agent-runtime.md) · [内核目录](kernel/core-catalog.md) |
| 新增 L1 能力 | [接入新领域时改哪一层](design/domain-platform.md#接入新领域时改哪一层) | [外部 L1 契约](crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展) |
| 修改 Rust 内核 | [Crates 手册](crates/README.md) | [分层与依赖](design/layers.md) · [跨模块调用链](crates/execution-flows.md) |
| 修改 Web 工作台 | [Web 总览](web/README.md) | [Web SDK](web/sdk.md) · [Kit](web/kit.md) |

## 目录

| 目录 | 内容 |
|---|---|
| [design/](design/README.md) | 架构与设计依据，以及协议参考（`design/reference/`） |
| [onboard/](onboard/README.md) | 领域包开发教程，从初始化到发布 |
| [sdk/](sdk/README.md) | 领域 SDK 参考：包契约、CLI、Worker、材料与 OCR、前端构建 |
| [runtime/](runtime/README.md) | 生产集群手册：部署、发布、能力绑定、事务、恢复、运维 |
| [plugins/](plugins/README.md) | 内置领域包：领域接入、软件开发，以及外部仓库的打桩日报 |
| [kernel/](kernel/README.md) | 内置配置目录、工程扩展目录和权限资产 |
| [crates/](crates/README.md) | 七个 Rust crate 的实现导读 |
| [web/](web/README.md) | Web Core、Web SDK 与 Kit |

相关说明也在仓库其他位置：[仓库指南](../AGENT.md) · [数据库结构](../sql/README.md) · [JSON Schema](../schemas/README.md) · [权限资产](../permissions/README.md) · [测试](../tests/README.md) · [脚本](../scripts/README.md)。

## 历史记录

下列内容记录当时的计划和结论，不描述当前行为。

- [计划与验收归档](plans/README.md)
- [性能基准](benchmarks/README.md)
- 审计快照：[代码瘦身审计](cleanup-audit.md) · [调度与版本审查](audit-orchestration-versioning.md) · [架构差距计划](architecture-gap-plan.md) · [架构差距进度](architecture-gap-progress.md)

## 维护约定

- 当前行为以源码、`schemas/`、`sql/` 和发布清单为准。文档与代码不一致时改文档。
- 设计依据写在 `design/`，操作步骤写在 `runtime/`、`onboard/` 或 `sdk/`，同一件事只在一处写全，其他地方链接过去。
- 计划、验收报告和带日期的结论放在 `plans/`。
- 改动后运行 `python3 scripts/check/check-docs.py` 检查链接、锚点和源文件清单。增删源文件时加 `--write` 刷新清单。
