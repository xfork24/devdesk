# 术语表

本页汇总 DevDesk 文档中的高频术语。代码保留英文命名，文档按下表的含义使用。

## 核心架构与工作流

| 术语 | 含义 | 详见 |
|---|---|---|
| **Host** | 可执行文件 `devdesk-host`。单独使用时指开发 Host：独占一个数据集、暴露协议接口并驱动后台调度的进程 | [系统总览](overview.md) |
| **Engine** | `devdesk-core` 中承载应用用例与状态机、持有外部端口 trait 的核心对象 | [分层与依赖](layers.md) |
| **Port / Adapter** | `core` 声明的外部能力 trait（Port）及其在 `adapters` / `engineering-adapters` 中的具体实现（Adapter） | [分层与依赖](layers.md) |
| **Source Revision（源修订）** | 15 类配置源的已发布修订，以 `identity:revision` 精确引用 | [配置生命周期](configuration.md) |
| **Freeze（冻结）** | 执行或会话启动时，将解析后的配置、权限、输入与凭据引用固化到运行记录的过程 | [配置生命周期](configuration.md) |
| **Delivery / Spec** | 输出端口的结构与来源要求（Delivery）以及内容质量检查规则（Spec） | [领域中立数据模型](domain-model.md) |
| **Standard** | 将一组工作流、交付、规范与角色配置打包为固定基线的配置源 | [配置生命周期](configuration.md) |
| **Acceptance（接纳）** | 内核核对输出、证据与人工确认条件后，使步骤结果正式生效并解锁下游的动作 | [工作流执行模型](workflow.md) |
| **Controller** | 驱动工作流推进的编排 Agent（经理/团队主管）运行实例及其控制状态 | [工作流执行模型](workflow.md) |
| **Human** | 经可信宿主用户会话记录的人工决定来源，任何自动化驱动均不可伪造 | [权限与凭据](security.md) |

## 领域平台与扩展

| 术语 | 含义 | 详见 |
|---|---|---|
| **L0 通用内核** | Host 与 Web Core 提供的项目、配置、工作流、权限、持久化与客户端基础能力 | [四层职责](domain-platform.md#四层职责与源码) |
| **L1 宿主扩展** | Host 装配或独立登记的附加能力，例如通用工作区、Git 与测试执行 | [四层职责](domain-platform.md#四层职责与源码) |
| **L2 领域服务层** | 集中定义领域对象、规则、流程、可执行操作与交付条件，按需使用 L1，由 L0 执行与记录 | [四层职责](domain-platform.md#四层职责与源码) |
| **L3 领域前端层（Domain UI）** | 自带工作台、内部验证页或独立外部前端，承担业务展示和用户交互 | [前端边界](domain-platform.md#领域服务的目标分工) |
| **领域包（Domain Package）** | 业务与版本化发布单元。格式 2 / 协议 3 的 ZIP 可交付 L2 配置、实体 Schema、沙箱处理器和集成模板，也可附带 L3 页面 | [领域平台架构](domain-platform.md) |
| **Domain Service（领域服务）** | L2 声明、项目授权发布、L0 统一接入的一项有版本的业务服务 | [领域服务](domain-services.md#三个公开概念) |
| **ServiceRequest（服务请求）** | 一次已受理的业务请求，关联执行、待办和文件，可跨连接恢复，未结束时可以取消 | [领域服务](domain-services.md#未结束的请求均可外部取消) |
| **Interaction（交互请求）** | 服务执行中需要答复的具体待办，例如补件、复核或审批。直接交付无需等待答复 | [领域服务](domain-services.md#交互模式与审批要求) |
| **Domain Entity（领域实体）** | 领域包通过 `entity_types` 声明的业务对象（如 Feature、Task、订单），由内核按 Schema 持久化 | [领域中立数据模型](domain-model.md) |
| **Extension Group（扩展组）** | Host 提供的可选平台能力集合（如 `engineering.git/1`、`engineering.tests/1`），由领域包按需声明启用 | [领域平台架构](domain-platform.md) |
| **Domain Epoch（领域代次）** | 开发 Host 上已启用领域的运行版本标识，用于约束项目、SSE 与页面资源访问。`/domain-events` 同时报告目录时钟和各领域代次 | [领域平台架构](domain-platform.md) |
| **Operation Evidence** | 绑定在受守护工具或 `$completion` 上的领域验证器门禁，基于封存事实返回允许或拒绝 | [领域平台架构](domain-platform.md) |
| **Web Core** | 独立发行的浏览器核心外壳，负责认证、核心页面及按 `epoch` 动态加载活动领域前端模块 | [分层与依赖](layers.md) |

## 领域服务运行时

| 术语 | 含义 | 详见 |
|---|---|---|
| **共享执行内核** | `devdesk-core` 中判断步骤、检查点、能力和事务的规则，开发 Host 与生产集群共用 | [运行时架构](domain-service-runtime.md#共享执行内核) |
| **Control / Runtime / Adapter / Agent** | 生产集群的四个常驻角色，分别负责请求受理与运维、步骤执行、外部事务出站派发、无网容器内的受控 Agent 轮次执行 | [运行时手册](../runtime/README.md) |
| **Effect（效果）** | 处理器在一步结束时提出的下一个动作，由宿主决定是否执行 | [运行时架构](domain-service-runtime.md#效果) |
| **Checkpoint（检查点）** | 最近一次提交后，继续执行所需的全部事实 | [存储与恢复](../runtime/storage-and-recovery.md#检查点) |
| **Scope（作用域）** | `namespace` 加 `tenant`，对应一个项目的一项公开服务，是生产集群的写入边界 | [部署](../runtime/deployment.md) |
| **Generation（写入世代）** | 作用域的写权标识，恢复备份或人工交接数据库后换新，旧世代拒写 | [运行时架构](domain-service-runtime.md#执行权与并发) |
| **Lease / Epoch（租约与执行代次）** | 一个请求当前的执行权及其序号。接管时代次加一 | [存储与恢复](../runtime/storage-and-recovery.md#租约与接管) |
| **Business Key（业务键）** | 一笔外部业务操作的唯一身份，由领域包从输入中取值 | [业务事务](../runtime/transactions.md#声明一个操作) |
| **Saga** | 多个外部操作的依赖、预留和逆向关系，由 Adapter 按内核裁定推进 | [业务事务](../runtime/transactions.md#saga) |
| **Preflight（预检）** | 用目标环境的能力快照核对签名包能否部署 | [发布与升级](../runtime/releases.md#预检) |

## Agent 运行时与安全

| 术语 | 含义 | 详见 |
|---|---|---|
| **Harness** | 与模型服务通信并驱动原生/动态工具的模型程序及协议适配（Codex、DSH、Pi、OpenCode、mcode、ZCode、Claude Code） | [Agent 运行与通信](agent-runtime.md) |
| **Sandbox** | 运行 Harness 或工具 Worker 的容器隔离环境（`builtin-sandbox-docker:4`） | [Agent 运行与通信](agent-runtime.md) |
| **Recipe（执行配方）** | 将选定 Harness 与 Sandbox 组合后用于镜像构建、校验与协议探针的完整定义 | [Agent 运行与通信](agent-runtime.md) |
| **Session / Turn** | 一次持续交互会话及其内部的一轮输入、工具调用与响应 | [领域中立数据模型](domain-model.md) |
| **Permission Profile / Binding** | 权限规则集（Profile）与目标 Harness/Sandbox 的绑定关系（Binding），双层强制落地 | [权限与凭据](security.md) |
| **Experience（经验）** | Agent/角色在历史讨论与执行中沉淀的只读跨项目知识快照，经 `agent.experience.list/read` 按需检索 | [Agent 运行与通信](agent-runtime.md) |

## 存储、并发与恢复

| 术语 | 含义 | 详见 |
|---|---|---|
| **Artifact** | 封存在产物存储中的不可变内容对象，带唯一 ID、归属与 SHA-256 摘要 | [存储、并发与恢复](data-and-recovery.md) |
| **Intent / Receipt** | 外部动作前持久化的操作意图（Intent）与执行后采集的物理/协议回执（Receipt） | [存储、并发与恢复](data-and-recovery.md) |
| **Reconcile（核对）** | 外部操作结果不明或崩溃重启后，查证真实容器、文件或远端状态再决定后续推进的过程 | [存储、并发与恢复](data-and-recovery.md) |
| **OCC / CAS** | 基于 `resource_versions` 与 `expected_revision`/`preconditions` 的乐观并发控制，冲突返回 `revision_conflict` | [存储、并发与恢复](data-and-recovery.md) |
| **Work Pack（`.pack`）** | 终态工作项及其完整工作流树打包生成的不可变归档文件（`devdesk-feature-pack/v1`） | [存储、并发与恢复](data-and-recovery.md) |
| **Projection（投影）** | 面向展示与高频查询的可丢弃派生视图，不可替代主存储业务事实 | [存储、并发与恢复](data-and-recovery.md) |
