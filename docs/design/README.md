# 系统架构设计

本目录说明 DevDesk 为什么这样设计，以及各部分怎样协作。操作步骤在别处：开发领域包看[上手指南](../onboard/README.md)，部署生产环境看[运行时手册](../runtime/README.md)，改内核代码看 [Crates 手册](../crates/README.md)。

第一次阅读，按这个顺序：[系统总览](overview.md) → [领域平台架构](domain-platform.md) → [领域服务](domain-services.md) → [领域服务运行时架构](domain-service-runtime.md)。

## 平台与领域

| 文档 | 内容 |
|---|---|
| [系统总览](overview.md) | 定位、一项服务从想法到生产的过程、核心概念、两种运行拓扑、架构取舍 |
| [领域平台架构](domain-platform.md) | L0 至 L3 的职责与源码、接入新领域时改哪一层、能力协商、Worker 隔离、安装与激活 |
| [领域服务](domain-services.md) | 服务契约、受理、交互与审批、取消、文件、嵌套调用 |
| [领域服务运行时架构](domain-service-runtime.md) | 开发与生产共用的执行内核、检查点、执行权、外部业务操作、版本与限制 |
| [能力全景图](capability-map.md) | 按层查找现有能力和实现入口，生产集群支持哪些 |
| [组织归属与客户数据](organization-boundaries.md) | 运营方与客户的边界、数据与经验归属、用量核算（主要是目标设计） |

## 执行机制

| 文档 | 内容 |
|---|---|
| [领域中立数据模型](domain-model.md) | 项目、实体、工作流、会话、交付、材料、服务请求，以及两类版本号 |
| [配置生命周期](configuration.md) | 15 类配置源、修订、采用与冻结、模型路由 |
| [工作流执行模型](workflow.md) | 步骤执行器、四种驱动、重试与返工、计划变更、恢复 |
| [Agent 运行与通信](agent-runtime.md) | Harness、Sandbox、经理调度、个人经验与递归自我改进 |
| [工具与调用面](interfaces.md) | 客户端协议、Agent 工具和内部端口的区别 |

## 工程与运维

| 文档 | 内容 |
|---|---|
| [分层与依赖](layers.md) | 七个 Rust crate、端口与适配器、架构检查、变更定位 |
| [存储、并发与恢复](data-and-recovery.md) | 开发 Host 的 SQLite 布局、并发控制、归档、升级与恢复 |
| [权限与凭据](security.md) | 信任边界、双层权限、凭据库、远程认证 |
| [开发 Host 运行指南](run-binary.md) | 安装启动、模型与镜像准备、远程连接、数据维护、排障 |
| [质量与边界](quality-and-limits.md) | 测试分层、支持范围、诊断顺序 |
| [发布与合入门禁](release-integrity.md) | 分支检查、可复建归档、签名 |
| [术语表](glossary.md) | 名词解释 |

## 协议参考

| 文档 | 内容 |
|---|---|
| [HTTP、RPC 与事件](reference/rpc.md) | 路由、事件流、领域包接口、JSON-RPC 方法和错误码 |
| [领域服务接入参考](reference/domain-service-api.md) | 发布、授权、JSON-RPC 与 REST 调用、事件、文件 |
| [领域服务规范 v1](reference/domain-service-spec.md) | 契约字段、代码目录、版本演进和验收约定 |
| [统一服务页面](reference/service-page.md) | 平台按契约生成的标准页面 |
| [Agent 工具与调度原语](reference/tools-and-primitives.md) | 平台工具、工程工具、外部工具和内部端口 |
| [Harness、模型与外部接入](reference/integrations.md) | 六种 Harness、模型矩阵、HTTP / OpenAPI / MCP / OAuth |
| [数据格式与契约](reference/contracts.md) | JSON Schema 索引、引用规则、版本轴 |
| [软件开发委托的验收标准](service-package-acceptance.md) | 委托双方共用的验收规则 |
