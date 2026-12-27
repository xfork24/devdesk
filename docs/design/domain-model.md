# 领域中立数据模型

DevDesk 内核不内置软件开发或任何特定行业的业务实体。模型分为五组对象：归属与业务实体、工作流定义与执行实例、Agent 与会话、交付与材料，以及领域服务与请求。同一业务工作项可以经历多次执行与返工，每次尝试都有独立记录，旧产物不会被覆写。

前四组对象存在于开发 Host。生产集群只保存第五组以及服务自己的业务实体，见[生产集群中的对应对象](#生产集群中的对应对象)。

## 核心实体关系

```mermaid
flowchart TD
    P["Project (项目)"] --> DE["DomainEntity (领域实体)"]
    DE <-->|"Typed Relation"| DE
    P --> WI["WorkflowInstance (工作流实例)"]
    DE -->|"归属 WorkOwner"| WI
    WD["WorkflowDefinition (配置修订)"] -.->|"启动时冻结采用"| WI
    WI --> SE["StepExecution (步骤执行)"]
    SD["StepDefinition"] -.->|"定义端口与执行器"| SE
    SE --> WO["WorkflowOutput & Artifact"]
    SE --> S["Session (会话)"]
    AI["AgentInstance"] --> S
    S --> T["Turn (交互轮次)"]
    P --> M["Material (输入材料)"]
    G["Global Scope"] -.->|"MaterialOwner::Global"| M
```

## 1. 项目、领域实体与关系

| 概念 | 内核职责 | 说明 |
|---|---|---|
| **Project** | 工作空间、隔离存储与并发额度的归属边界 | 每个项目拥有独立的 SQLite 工程库、产物存储与可选的不透明 `connection` 载荷 |
| **DomainEntity** | 领域包声明的业务工作对象（UUID 标识） | 内核按包声明的 JSON Schema 校验其 `data`，并维护修订号与工作流关联 |
| **Relation** | 领域实体间的有向强类型关系 | 关系类型与基数由领域包 `entity_types` 声明，删除实体前内核核对传入关系与工作流归属 |
| **MaterialOwner** | 材料的归属作用域 | 内核枚举严格限定为两类：`MaterialOwner::Global`（全局讨论与跨项目材料）与 `MaterialOwner::Project { id }`（项目内材料） |

> **关键边界**：`Feature` 与 `Task` **不是**内核内置类型，而是 `software-development` 领域包通过 `entity_types` 声明的 `software-development.feature:1` 与 `software-development.task:1`，并通过 `feature` 关系关联。[来件登记夹具](../../tests/fixtures/intake/build.py)通过同一契约声明来件与回执的关系。详见[内核 SDK 契约](../sdk/kernel-sdk.md)。

## 2. 工作流定义与执行实例

| 概念 | 性质 | 含义 |
|---|---|---|
| **WorkflowDefinition** | 按修订发布的配置源 | 声明步骤 DAG、输入输出端口、`orchestrator_role_ref`、预算、`operation_evidence` 门禁、`rework_policies`、`review_policies` 与 `CompletionRule` |
| **WorkflowInstance** | 运行时实例 | 为某个 Project 或 DomainEntity 启动的一次具体流程。启动时冻结选定的配置闭包与计划修订（`plan_revision_id`），支持嵌套子工作流（深度和单实例步数不设平台上限） |
| **StepDefinition** | 计划中的步骤规格 | 声明执行器类型（`agent` / `tool` / `workflow` / `control`）、输入绑定、输出端口、访问权限、预算与人工确认策略 |
| **StepExecution** | 某一步的单次尝试 | 记录本次执行的序号、输入摘要、关联会话或外部操作、状态变迁、产出与核对回执。重试或返工会创建新的 `StepExecution`，保留旧记录 |

一个 `WorkflowInstance` 归属于单个 `WorkOwner`（项目或某条领域实体）。子工作流（例如通过 `foreach` 扇出）拥有独立的子 `WorkflowInstance`，但由根流程统一协调其生命周期与异常恢复。

## 3. Agent、Role、Capability、Session 与 Turn

配置层面将“职责”“技术能力”与“运行时实例”彻底拆分：

- **Role**：定义岗位职责、工作边界与指令背景。角色名称本身不授予任何隐藏的工具或特权。
- **Capability**：组合具体的 Model、Harness、工具列表（内核工具、领域工具、外部接入工具或原生工具组）与 Skill 包，并可通过 `role_refs` 声明适用岗位。
- **Agent**：将确定的 `Role` 修订与 `Capability` 修订绑定为可复用配置。
- **AgentInstance**：运行时解析并实例化的具体 Agent 实体，与历史执行、经验目录直接绑定，确保可追溯到确切配置修订。
- **Session**：一次持续对话的逻辑边界，保存运行绑定（Sandbox、Harness、模型连接、权限 Profile、工具锁与经验作用域）。支持工作流步骤会话与独立角色讨论会话两类；普通讨论不具备改变工作流终态的权限。
- **Turn**：Session 内的一轮“输入 → 工具调用与观察 → 响应”交互单元，按序递增并保存原始事件流与交付回执。

## 4. 交付、规范、标准、产物与材料

步骤之间的数据流动基于**显式命名端口**而非对话历史猜测：

| 概念 | 职责 |
|---|---|
| **Delivery（DeliveryType）** | 规定端口输出的数据结构（JSON Schema 或文本格式）与允许的生产者来源 |
| **Spec** | 规定交付物内容须满足的领域校验规则或结构化检查条款 |
| **Standard** | 将一组工作流、交付、规范、角色绑定与依赖规则打包为固定基线（项目冻结为 `StandardSnapshot`） |
| **Artifact** | 封存在产物存储中的不可变内容对象，带唯一 ID、归属、字节大小与 SHA-256 摘要，读取时强制校验 |
| **WorkflowOutput** | 将一次 `StepExecution` 的命名端口输出、输入摘要、检查结果与 `Artifact` 绑定，回答“谁基于什么输入在哪次执行中产出” |
| **Material** | 供工作项、工作流或讨论引用的外部/前置输入材料，记录真实来源（用户导入、提案采用或历史执行），不可将外部文本伪造为工程验证证据 |

## 5. 领域服务与请求

领域服务让外部系统不必了解项目内部的工作流和步骤。

| 概念 | 职责 |
|---|---|
| **服务契约** | 随领域包发布，写明服务标识、整数版本、输入输出 Schema、交互模式、可用操作、依赖和事务。字段见 [`domain-service.schema.json`](../../schemas/domain-service.schema.json) |
| **ServiceRequest** | 一次受理。按 `request_key` 去重，冻结包摘要、契约和输入，保存进度、待办、文件和唯一终态 |
| **步骤与效果** | 处理器每次返回 `state` 和一个 `effect`，由宿主执行后推进步号。简单业务只用效果就能完成，需要岗位协作时用 `workflow` 效果启动工作流 |
| **Interaction** | 请求中的一项待办，绑定修订和有权答复的角色 |
| **事务账本** | 外部业务操作的计划、审批、许可、派发、证据和补偿记录，以业务键为唯一身份 |

一次服务请求可以关联多个领域实体、工作流和委托。请求状态说明这笔业务办到哪里，业务事实仍以实体、执行记录和交付回执为准。设计见[领域服务](domain-services.md)。

### 生产集群中的对应对象

| 开发 Host | 生产集群 |
|---|---|
| Project 与它的 SQLite 库 | 作用域（`namespace` 加 `tenant`），绑定一个项目标识和一项公开服务 |
| DomainEntity | 集群自己的业务实体记录，由 `state_get`、`state_put` 按修订读写 |
| WorkflowInstance、StepExecution | 没有通用工作流引擎。`workflow` 效果转成一次受控的 Agent 轮次 |
| Artifact、Material | 对象存储中的文件，由请求引用 |
| 已采用的配置修订 | 包摘要与部署配置 |

## 6. 配置源修订与运行时修订

DevDesk 中有两类经常同时出现但语义完全不同的“版本”：

| 维度 | 配置源修订（Source Revision） | 运行时修订（Runtime Revision） |
|---|---|---|
| **标识形式** | `identity:revision`（如 `builtin-sandbox-docker:4`） | 整数单调计数器（如实体 `revision`、`control_version`、`step_revision`、`plan_revision_id`） |
| **作用对象** | 15 类配置源定义 | Project、DomainEntity、WorkflowInstance、StepExecution、Session、Setting 等可变状态 |
| **核心目的** | **可追溯性与冻结隔离**：编辑产生新修订，既有执行继续使用启动时冻结的旧修订 | **乐观并发控制（OCC/CAS）**：写入时比对 `expected_revision` / `preconditions`，防止并发覆盖 |

详细 Schema 与字段定义见[数据格式与契约](reference/contracts.md)，纯类型实现见 [domain 手册](../crates/devdesk-domain/overview.md)。
