# 分层与依赖

DevDesk 的 Rust Workspace 有 7 个 crate。本页说明它们的编译边界、端口与适配器的分工，以及守护这些边界的检查。L0 至 L3 描述的是平台与领域的职责，见[领域平台架构](domain-platform.md#四层职责与源码)。

## Workspace Crate 职责划分

| Crate | 层级 | 核心职责 | 典型示例 |
|---|---|---|---|
| `devdesk-domain` | 领域规则层 | 纯数据结构、配置源定义、工作流 DAG 与完成规则求值；零外部 I/O | `WorkflowDefinition`、`CompletionRule::evaluate`、`ExecutionBudget`、`MaterialOwner` |
| `devdesk-spi` | 通用平台契约 | 领域协议、RPC 访问规则、扩展与处理器描述符、驱动能力和并发契约 | `Requires`、`ExtensionDescriptor`、`DriverCapabilities` |
| `devdesk-core` | 应用编排层 | 应用用例（`Engine`）、授权检查、版本并发校验、状态机迁移、外部端口 trait 声明，以及开发与生产共用的领域服务执行内核 | 派发步骤、接纳输出、计算重试/返工、声明 `Harness`/`ProjectStore` 端口、`service_runtime` 与 `service_transactions` |
| `devdesk-adapters` | 通用适配器层 | 实现 SQLite、PostgreSQL 与对象存储、Docker、Harness、权限、凭据与外部集成。承载 L0 外部扩展桥、扩展账本及内置 L1 通用工作区 | `RoutingHarness`、`SqliteStore`、`CoreWorkspaceExtension`、`storage/service_cluster` |
| `devdesk-engineering` | L1 工程扩展应用层 | 注册 `engineering.git/1` 与 `engineering.tests/1`，定义工程端口、工具语义、操作计划、回执校验及恢复 | 工程扩展声明、仓库操作、测试配置提供者、重试和核对 |
| `devdesk-engineering-adapters` | 工程适配器层 | 实现 Git 工作树、仓库同步、GitHub PR 交付与独立/回归测试容器端口 | `Git`、`Tests`、`PullRequests` 端口的具体实现 |
| `devdesk-host` | 宿主服务层 | 唯一二进制。默认入口提供开发 Host 的路由、认证、领域管理、页面授权与后台调度，`--role` 进入生产集群的 Control、Runtime、Adapter、Agent 执行端及离线运维命令（`preflight`、`migrate`、`import-rsi`） | `main.rs`、`workspace/`、`domains/`、`services/`、`transport/`、`cluster/` |

## 编译期依赖 DAG

```mermaid
flowchart TD
    H["devdesk-host"] --> EA["devdesk-engineering-adapters"]
    H --> A["devdesk-adapters"]
    H --> E["devdesk-engineering"]
    H --> C["devdesk-core"]
    H --> D["devdesk-domain"]
    EA --> E
    EA --> A
    EA --> C
    EA --> D
    E --> C
    E --> D
    A --> C
    A --> D
    C --> SPI["devdesk-spi"]
    C --> D
    SPI --> D
```

依赖方向无环：

1. **`domain` 零下游依赖**：不引入数据库、网络或进程库，规则函数纯内存求值。
2. **`core` 依赖 `domain` 与 `spi`**。通用协议和扩展描述符在 SPI 定义，应用层通过端口委托具体 I/O。
3. **工程扩展与核心隔离**：`engineering` 与 `engineering-adapters` 处于外围，只有领域包在 `requires.extensions` 中显式声明依赖时，Host 才向对应项目开放工程工具与钩子。

## Ports & Adapters 依赖倒置

应用层定义端口，适配器依赖对应的应用层并实现端口。Host 在启动与项目装配时注入具体实现。

- L0 的 `ProjectStore`、`ArtifactStore`、`Harness`、`SessionResources` 和 `ToolExecutor` 在 `core` 定义，生产实现主要在通用适配器。 [L0 端口](../../crates/core/src/application/ports.rs) · [通用适配器](../crates/devdesk-adapters/overview.md)
- L1 的 `Git`、`Tests`、`PullRequests` 在 `engineering` 定义，由 `engineering-adapters` 实现。启用工程扩展时，Host 将这些实现作为 `EngineeringServices` 注入 L0 的通用扩展服务集合。 [工程端口](../../crates/engineering/src/extension/ports.rs) · [装配工厂](../../crates/engineering-adapters/src/lib.rs#L492) · [Host 装配](../../crates/host/src/composition.rs)

### 两套宿主共用一个内核

领域服务的步骤规则放在 `core`，开发 Host 与生产集群各自提供存储和执行权。

| 职责 | 开发 Host | 生产集群 |
|---|---|---|
| 推进步骤 | [`services/runner.rs`](../../crates/host/src/services/runner.rs) | [`cluster/worker.rs`](../../crates/host/src/cluster/worker.rs)、[`cluster/nested.rs`](../../crates/host/src/cluster/nested.rs) |
| 状态存储 | SQLite，数据集独占 | [`storage/service_cluster.rs`](../../crates/adapters/src/storage/service_cluster.rs)，PostgreSQL 与对象存储 |
| 共用规则 | `core` 的 `service_runtime`、`service_binding`、`service_transactions` | 同左 |

新的执行规则写进 `core`，两边只适配事实、执行权和提交。只在一边修改判断逻辑，会让同一个包在两种环境中行为不同。见[领域服务运行时架构](domain-service-runtime.md#共享执行内核)。

### 一次派发怎样穿过各层

以派发一轮 Agent 执行为例：`core` 在事务中校验步骤依赖、额度与版本后，生成持久化的外部操作记录；`host` 后台调度读取待执行操作，经 `Harness::dispatch_turn` 进入 `RoutingHarness`；适配器将通用请求翻译为 Codex 的 `turn/start`、DSH 的 `session/prompt` 或 ACP 的协议帧；收到响应后，适配器将其规整为统一的 `ConversationObservation` 回传 `core`，再由 `core` 执行输出校验与状态提交。

同理，`domain` 提供纯计算（如 `CompletionRule::evaluate`），而数据库事实采集、权限身份核对与版本提交由 `core` 负责，避免规则对象隐式访问外部状态。

## Web Core 与领域 ZIP 边界

浏览器中共享基础设施与领域前端分属两个层次。

- **L0 Web Core（`web/`）**。提供应用外壳、认证会话、项目管理、核心配置与领域管理页面，并向浏览器暴露 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 共享运行时模块（`/assets/devdesk-ui.mjs`、`/assets/devdesk-kit.mjs`）。
- **L3 自带领域页面（领域 ZIP `ui/`）**。构建时将 React 和 Web SDK/Kit 标记为外部依赖。运行时默认由隔离 iframe 装载，Web Core 按领域代次、包摘要及页面贡献建立能力桥。受信任签名的包可显式请求内联，由 Web Core 按目标领域从 `/domain-assets/{domain_id}/{epoch}/{digest}/{*path}` 装载。
- **L3 外部领域前端**。由接入方独立部署。按[服务设计](domain-services.md)，外部和自带 L3 经 Host 访问同一 L2 业务契约。外部前端不依赖 iframe、Web Core 或包内资源。
- **跨层隔离**。Web Core 源码禁止硬编码任何特定领域的实体类型、流程 ID 或页面路径；领域包页面只能通过 Web SDK 提供的上下文、RPC 与事件订阅与 Host 交互。详见 [Web Core 工作台](../web/core-workbench.md) 与 [Web SDK](../web/sdk.md)。

## 架构护栏与静态检查

分层边界由检查脚本守护：

| 护栏脚本 | 检查范围 |
|---|---|
| [`scripts/check/check-architecture.sh`](../../scripts/check/check-architecture.sh) | 校验 Crate 依赖方向、`core`/`domain` 禁止引入基础设施依赖、内核与领域边界隔离及内置目录引用一致性 |
| [`scripts/check/check-web-boundaries.mjs`](../../scripts/check/check-web-boundaries.mjs) | 检查 L0 与领域包的源码边界，以及仓内 L2 `runtime/` 与 L3 `web/`、`ui/`、`web.mjs` 之间的直接相对导入。服务权限、动态调用及生成制品还要按[三包验收方案](../plans/domain-services/ACCEPTANCE.md)验证 |

### Agent 与工作流架构检查

设计评审、实现检查和验收都要检查以下三条原则。覆盖 L0–L3、内置与外部领域包，以及前台和后台任务。对每个受影响的入口，沿一次真实调用追到权威记录和最终回执，再检查失败、并发或恢复时是否仍成立。

| 编号与原则 | 评审必须回答的问题 | 通过证据 | 应拒绝的设计 |
|---|---|---|---|
| **A1　平台管理和传递已掌握的确定性事实** | 材料身份、已保存的交付正文、执行版本、验证回执分别由谁产生、保存和校验？跨步骤传递时如何绑定原作用域与版本？ | 从输入到产物可以按引用追溯，平台负责解析和复核。工具声明、任务合同、权限检查和实际验收一致。越权、过期、内容变化的引用均被拒绝 | 让模型重新抄写平台已有的摘要或整篇正文、猜测版本、从自然语言重建验收结论，或在依据变化后仍复用旧回执 |
| **A2　每个操作只有一个明确的执行方** | 对同一对象、操作和版本，谁有权决定，谁负责执行？授权、暂停、撤回或换任后，责任如何转移？ | 明确区分人工或受托决定与步骤接纳。主管负责获授权的判断，平台执行已委托的确定性操作。动作清单、Skill、写入口和审计记录一致。并发或重放只产生一次有效副作用 | 主管和自动调度同时接纳同一步，或为消除冲突而忽略版本、越过审批、重复发送效果未知的写调用 |
| **A3　所有 Agent 遵循统一的运行配置规则** | 业务岗位、主管、后台诊断、反思、改进提议和独立验证分别从哪里取得有效配置？运行前如何确认许可、凭据和可用性？ | 使用同一套授权和配置解析规则，按职责保留独立的 Skill、Spec、工具及最小权限。保存的配置、启动解析结果、冻结绑定与实际会话可核对。无可用组合时给出原因与恢复条件 | 后台路径写死 Agent、Harness 或模型，绕开项目限制、自动换模型、借用主管写权限，或用新默认值改写历史执行 |

**检查记录**　沿用本次变更的设计、评审或验收记录，逐项写明「编号、入口、事实来源或执行方、正常与异常用例、证据位置、结论」。结论可为通过、未通过、证据不足、不适用。不适用要写明边界；适用项缺少证据时不得判为通过。发现存量问题时保留复现和整改入口，新变更不得扩大缺口。

**检查方式**　静态检查负责可判定的依赖和声明约束。对动作竞争、权限隔离、回执一致性和真实模型选择，必须结合行为测试或运行记录判断。[架构检查器](../../scripts/check/check-architecture.py)检查任务与工具声明、接纳写入口、主管公共规则及诊断供给与启动边界。[反例测试](../../tests/entrypoints/test_architecture_checker.py)随统一检查和 CI 执行。实测证据要求见[第三阶段计划](../plans/domain-onboarding-autonomy/PLAN-3.md#架构检查自动化)。

## 变更定位指南

| 变更目标 | 主要修改层 |
|---|---|
| 新增工作流完成条件或预算语义 | `domain` 类型与求值逻辑 + `core` 事实采集与调用 |
| 新增行业实体、业务流程或验证器 | L2 领域服务的配置、工作流、`runtime/` 处理器 |
| 增加或调整用户界面 | L3 自带页面或外部网站。通用外壳和共享 Web 组件归 L0 |
| 接入现有 HTTP/OpenAPI/MCP 服务 | L2 集成模板与 Host 项目绑定 |
| 增加可复用的宿主原语 | 使用扩展 SPI 交付 L1，按需要选择随 Host 构建或外部注册 |
| 接入新的 Harness 协议或模型路由 | `adapters` 驱动实现 + `kernel/core` 内置定义（必要时扩展 `core` 端口能力） |
| 调整领域服务的步骤、效果或事务规则 | `core` 的 `service_runtime`、`service_transactions`，再核对开发 Host 与集群两侧的宿主代码 |
| 调整生产部署、领取、发布或恢复 | `host` 的 `cluster/`、`adapters` 的 `storage/service_cluster`、`sql/runtime/` |
| 新增 HTTP/RPC 入口或事件类型 | `host` 路由与 [`rpc_contracts.json`](../../crates/spi/src/rpc_contracts.json) + `schemas/rpc.schema.json` |
| 扩展工程 Git/测试能力 | `engineering` 扩展组契约 + `engineering-adapters` 实现 + `kernel/engineering` 工具定义 |

### 层内模块与变更验收

每层按独立功能组织模块，在主要模块子目录内集中策略、行为和专属验证。跨模块调用走公开入口；通用授权、存储、事件及调度保留各自的职责和状态权威，装配放在应用入口。一个用户场景可穿过多个模块，各模块只负责自己能独立说明和验收的行为。

架构与功能地图按功能或接口关联所属层、源码目录、公开契约、直接依赖、状态权威和独立验收入口。开始变更时先从地图和现有调用入口定位主要模块，再沿公开契约确定相邻影响范围。新增或调整模块时同步维护这些信息，使后续 Agent 能从场景直接定位相关模块和测试。当前可从本页、能力实现入口和 crates 手册定位，机器可查的模块地图和自动化度量按治理计划实施。

模块改动对应独立测试。跨边界行为用集成与回归验证，关键路径与性能基线对照，公开契约变更另验证受支持的版本组合、缺失能力与旧冻结历史。证据按确切候选记录覆盖率、运行结果和关键性能数据，标记未运行和证据不足的范围。依赖方向、私有面越界和重复状态权威由静态检查或评审把关。 [能力和实现入口](domain-platform.md#能力与实现入口) · [治理度量与证据要求](../plans/architecture-quality-governance/PLAN.md)

延伸阅读：[Rust 代码总览](../crates/overview.md) · [Engine 与端口](../crates/devdesk-core/engine-and-ports.md) · [Host 装配](../crates/devdesk-host/workspace-and-lifecycle.md) · [领域平台制品依赖](domain-platform.md#构建与运行依赖)。
