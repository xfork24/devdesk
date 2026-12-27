# DevDesk 系统架构设计

DevDesk 以领域包为业务单元，以 Agent 和 Workflow 为执行机制。L0 通用内核管理状态、权限与执行，L1 提供可复用宿主能力，L2 领域服务负责业务规则与交付，L3 领域前端包含自带工作台和外部网站。外部请求协议、统一服务注册和同 Host 嵌套调用已有实现，组织隔离仍属于目标设计。

## 阅读路径

- **了解运营方与客户的边界**。阅读[组织归属、客户数据与调用成本](organization-boundaries.md)，了解内部团队如何协作、客户之间怎样隔离，以及经验和用量如何归属。
- **按业务查能力**。[L0–L3 能力全景图](capability-map.md)覆盖领域包、宿主扩展、材料处理和通用内核，包含实际调用路径与源码入口。
- **了解领域服务的设计**。从[系统定位与两包协作](overview.md#平台如何扩充业务能力)看业务怎样接入。再读[注册与嵌套调用](domain-services.md#服务注册与调用范围)、[个人经验与递归自我改进](agent-runtime.md#个人经验与递归自我改进)。已发布的服务以[接入参考](reference/domain-service-api.md)为准。
- **初次理解系统**：[系统总览](overview.md) → [分层与依赖](layers.md) → [领域中立数据模型](domain-model.md) → [配置生命周期](configuration.md) → [工作流执行模型](workflow.md)。
- **理解 Agent 与工具协作**：[Agent 运行与通信](agent-runtime.md) → [工具与调用面](interfaces.md) → [权限与凭据](security.md)。
- **理解扩展与持久化**：[领域平台架构](domain-platform.md) → [存储、并发与恢复](data-and-recovery.md) → [质量与边界](quality-and-limits.md)。
- 分析新领域与架构变更时，依次查阅[领域分析与分层演进](domain-platform.md#领域分析与分层演进)、[层内模块与变更验收](layers.md#层内模块与变更验收)和[架构与模块质量治理计划](../plans/architecture-quality-governance/PLAN.md)。
- **部署与运维**：直接查看[运行指南](run-binary.md)。

## 架构文档索引

| 主题 | 核心内容 |
|---|---|
| [系统总览](overview.md) | 解决的问题、单 Host + SQLite + Docker 拓扑、本地/远程/纯 API 模式与核心取舍 |
| [组织归属、客户数据与调用成本](organization-boundaries.md) | 运营方与客户的责任、存储和访问边界、个人经验、改进与成本归属 |
| [发布与合入门禁](release-integrity.md) | 分支必过检查、可复建归档、官方签名和工程 PR 身份 |
| [L0–L3 能力全景图](capability-map.md) | 领域功能、宿主操作、通用运行机制和跨层依赖 |
| [领域服务架构与使用说明书](domain-service-runtime.md) | 开发与生产的共享内核、部署、ZIP 分发、模型选择、持久化、节点接管、事务与故障处置 |
| [Domain Service 领域服务与外部请求](domain-services.md) | 统一注册与发现、内部嵌套调用、静默与交互交付、请求事件、文件和取消 |
| [分层与依赖](layers.md) | 7 个 Rust Workspace Crate 的依赖图、SPI、端口装配与 Web 隔离 |
| [领域中立数据模型](domain-model.md) | Project、领域对象与关系、Workflow/Step、Agent/Session/Turn、Delivery/Artifact/Material 及版本轴 |
| [配置生命周期](configuration.md) | 15 类配置源、目录归属、修订生命周期、模型服务商路由、停用与多库模板重置 |
| [工作流执行模型](workflow.md) | 4 种步骤执行器、4 种驱动、状态机、预算与显式时间上限、重试草稿、返工、计划变更与恢复升级 |
| [Agent 运行与通信](agent-runtime.md) | 受管 Harness、Docker Sandbox、经理调度、协议桥接、结构化输出、个人经验与 Agent、Workflow、平台的递归自我改进 |
| [领域平台架构](domain-platform.md) | L0/L1/L2/L3 的实现、制品与调用关系，领域分析、隐式 DSL 和平台与领域包的独立演进 |
| [工具与调用面](interfaces.md) | HTTP/JSON-RPC/SSE、Agent 工具面与 Rust 内部端口的职责边界及同步/异步执行模型 |
| [存储、并发与恢复](data-and-recovery.md) | SQLite 版本基线、通用扩展账本、旧库兼容门禁、冷历史、Work Pack、OCC 与重启恢复 |
| [权限与凭据](security.md) | 6 条信任边界、双层权限模型与 8 个执行后端、系统凭据库、OAuth/外呼限制与远程认证 |
| [运行指南](run-binary.md) | 独立发行与启动、模型与运行时准备、数据维护与退出、Linux AppArmor 策略、远程连接与故障排查 |
| [质量与边界](quality-and-limits.md) | 五层测试金字塔、架构取舍、支持矩阵与百并发前端容量目标、诊断与性能观测顺序 |
| [术语表](glossary.md) | 内核、领域平台、存储与运行时的核心术语索引 |

## 协议与契约参考

| 参考文档 | 内容范围 |
|---|---|
| [HTTP、RPC 与事件参考](reference/rpc.md) | HTTP 路由、SSE 流与连接配额、领域包接口、JSON-RPC 2.0 方法族、并发设置与错误码 |
| [Agent 工具与 Host 调度原语](reference/tools-and-primitives.md) | 内核平台工具、工程扩展工具、领域/原生/外部/经验工具与 Host 内部 Rust 端口原语 |
| [领域服务接入参考](reference/domain-service-api.md) | 服务发布与授权、JSON-RPC 与 REST 绑定、请求、事件、文件和取消 |
| [领域服务规范 v1](reference/domain-service-spec.md) | 服务契约、代码目录、版本演进、验收与反馈的约定 |
| [统一服务页面](reference/service-page.md) | 平台按服务契约生成的标准页面 |
| [软件开发委托的验收标准](service-package-acceptance.md) | 委托双方共用的验收规则登记表 |
| [Harness、模型与外部接入](reference/integrations.md) | 6 种受管 Harness 协议与模型目录矩阵、Ollama 容器路由、HTTP/OpenAPI/MCP/OAuth 与 Skill 边界 |
| [数据格式与契约](reference/contracts.md) | JSON Schema 地图、根引用规范、输出与内容检查规则、五类版本轴区分 |

## 跨目录文档入口

- **Rust 代码手册**：[crates 文档索引](../crates/README.md) · [模块总览](../crates/overview.md) · [跨模块调用链](../crates/execution-flows.md) · [测试与扩展](../crates/testing-and-extension.md)
- **内置目录与权限资产**：[kernel 文档索引](../kernel/README.md) · [核心目录](../kernel/core-catalog.md) · [工程扩展目录](../kernel/engineering-catalog.md) · [权限与后端](../kernel/permissions-and-backends.md)
- **领域 SDK**：[SDK 文档索引](../sdk/README.md) · [内核 SDK 契约](../sdk/kernel-sdk.md) · [CLI 与打包](../sdk/cli-and-packaging.md) · [Worker 运行时](../sdk/worker-runtime.md) · [Web 构建工具](../sdk/web-tooling.md)
- **官方领域包**：[领域插件索引](../plugins/README.md) · [软件开发工作台](../plugins/software-development.md) · [领域接入工作台](../plugins/domain-onboarding.md)
- **Web 前端架构**：[Web 文档索引](../web/README.md) · [Web Core 工作台](../web/core-workbench.md) · [Web SDK](../web/sdk.md) · [组件套件 Kit](../web/kit.md)
- **快速上手**：[开发者上手索引](../onboard/README.md) · [快速开始](../onboard/quickstart.md)
- **历史方案与基准**：[方案索引](../plans/README.md) · [性能基准](../benchmarks/README.md)
