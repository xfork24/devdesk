# 领域平台架构

DevDesk 将平台职责划分为 **L0 通用内核、L1 宿主能力扩展、L2 领域服务、L3 领域前端**。领域包是业务与发布单元，可以同时交付 L2 实现和自带的 L3 工作台。外部网站也可以作为 L3 独立交付。

## 四层职责与源码

| 运行时层 | 代码归属 | 前端归属 | 出厂配置与资源 |
|---|---|---|---|
| **L0 通用内核** | `crates/{domain,spi,core,adapters,host}/` 中的通用实现和装配。内核持有项目、配置与执行的权威状态，提供运行和持久化机制。 | `web/src/core` 是共享外壳，`web/src/sdk` 提供客户端运行时，`web/src/kit` 提供通用工作台组件。 | `kernel/core/` 发布模型、Harness、Sandbox、权限预设、通用工具和空领域自检。底层权限资产位于 `permissions/backends/`，共用契约和存储基线位于 `schemas/`、`sql/`。 |
| **L1 宿主能力扩展** | 内置通用工作区位于 `crates/adapters/src/extensions/core_workspace.rs`。工程扩展分别位于 `crates/engineering/` 和 `crates/engineering-adapters/`。外部 L1 可作为独立进程注册。 | 内置 L1 随 Host 提供 API、工具和钩子。仓库、PR 和测试配置等业务页面归 L3。 | `kernel/engineering/` 发布工程工具定义，`kernel/engineering-git/` 与 `kernel/engineering-tests/` 存放两个工程扩展的清单。通用工作区的清单和工具定义在 `kernel/core-workspace/`。 |
| **L2 领域服务** | `plugins/<id>/` 的 `domain.json`、`entity-types/`、`catalog/`、`runtime/` 定义业务对象、规则、流程、交付标准及 Worker 校验。 | 定义业务可读的状态、允许的操作、待决定事项和结果。业务判断由后台负责。 | 实体 Schema、默认绑定、角色、Workflow、Spec、Delivery、Worker 与集成模板随领域包发布。 |
| **L3 领域前端** | 自带工作台、内部验证页、外部网站和移动端实现业务交互。 | 负责导航、输入、进度、预览、复核、提交决定、取消和取件。共用的 Web Core、SDK 与 Kit 仍归 L0。 | 自带页面常位于 `plugins/<id>/web/`，由 `ui.targets` 声明，也可由脚本生成。外部前端独立部署，无需装入 ZIP。 |

运行时层描述职责，crate 依赖描述编译边界，制品描述如何交付。例如，`core.workspace/1` 按 L1 扩展契约注册，关闭默认 `builtin-engineering` feature 后仍随纯 L0 Host 装配。纯 L0 Host 可以从空领域启动。默认 Host 还装配两个工程扩展。外部扩展的加载、隔离和回调机制属于 L0。 [Host features](../../crates/host/Cargo.toml#L7) · [Rust 依赖图](layers.md#编译期依赖-dag)

出厂目录提供初始配置。运行时，全局或项目数据库的 `source_definitions` 保存已发布的配置修订。项目采用配置后，新执行在启动时解析并冻结所选修订，历史执行按原冻结依据读取和恢复。 [配置生命周期](configuration.md#不可变修订生命周期) · [内核目录编译链路](../kernel/README.md#2-编译期校验与嵌入链路)

## 领域服务的目标分工

L0 定义 Model、Harness、Sandbox、Role、Capability、Agent、Skill、Tool、Delivery、Workflow 和 Standard 等通用概念及其组合、版本、执行和恢复规则，提供可选用的出厂实现。L1 补充文档解析、OCR、Git、工程测试等通用能力。领域对象的含义、岗位分工、验收标准和具体业务流程由 L2 定义。层次表达责任，同一制品可以承载多个层次。

| L2 的产品职责 | 对服务调用方的承诺 | L3 的典型形态 |
|---|---|---|
| 核心包 · 领域接入 | 让业务人员从调研、建模、技术探索、委托、试用、验收到热上线和后续变更持续参与。接入主管协调跨包工作 | 成熟内置工作台及获授权的外部网站 |
| 核心包 · 软件开发 | 分别提供可行性、方案、原型、开发、修改、修复和验证能力。软件主管负责如何执行、独立测试及工程审批 | 完整内部研发工作台。细粒度服务默认只向获授权项目开放 |
| 客户业务包 · 日报等 | 在客户的业务范围内注册服务，独立声明静默或交互交付条件、输入输出和访问范围 | 可完全无界面、附带验证页或提供完整前端 |

领域包是软件交付单元。接入和研发是运营方内部的协作职责，客户归属由实际服务实例及项目的受信绑定确定。一个包可以服务多家企业，同一企业也可以使用多个包。无论 L3 由哪一方部署，都要分别核对当前身份代表的组织、业务数据的归属和本次授权。详见[组织边界](organization-boundaries.md)。

“核心包”描述产品职责。Host 可以空领域启动。通用机制不得依赖两个包的名称、阶段或业务对象。新增领域应能使用同一[服务注册与调用机制](domain-services.md#服务注册与调用范围)，并在授权范围内成为其他服务的调用方。业务包的安装和热激活与授予外部访问权分别记录。

目标业务调用关系为 **L3 → L2 → L0 与按需声明的 L1**。L3 可组合多个领域服务。一个 L2 服务可有零个、一个或多个前端。批处理、其他领域服务等非界面调用方也可直接消费受权的 L2 契约。L2 的运行、恢复、取消和交付不依赖特定页面。

实际接入由 L0 Host 鉴权、路由和持久化。按 [Domain Service 设计](domain-services.md#统一入口与分层)，内置 L3 经 SDK 与父桥接入，外部 L3 可经网站后端接入。项目按调用方授予范围，两端对同一请求共享状态、待办与交付记录。使用相同契约不意味着拥有相同权限。

**迁移现状。** 三个包都声明服务。自带工作台通过 SDK 映射清单中声明的业务操作，Host 按服务解析后执行原有授权与版本检查。日报新请求的识别、制表、签署与交付可脱离页面运行，原工作台保留历史批次入口。范围见[执行记录](../plans/domain-services/EXECUTION.md)。

设计新服务时，领域分析师与业务人员分别确认直接交付的最低可用结果、需由谁事前批准的动作、可以留给接收方事后处理的异常，以及取消时已经产生的影响。服务声明与操作示例见[领域服务接入参考](reference/domain-service-api.md)。

## 能力与实现入口

### L0 通用平台能力

| 能力 | 对外用途 | 主要实现 |
|---|---|---|
| Host 接入与隔离 | HTTP、JSON-RPC、SSE、会话认证、项目作用域、领域代次及事件重连 | [Host 入口](../../crates/host/src/main.rs)、[RPC 分派](../../crates/host/src/workspace/rpc_dispatch.rs)、[会话准入](../../crates/host/src/transport/sessions.rs)、[事件流](../../crates/host/src/transport/event_hub.rs) |
| 项目、实体和配置 | 按领域 Schema 管理实体及关系，发布、预览、采用配置，启动时冻结配置闭包 | [实体用例](../../crates/core/src/entity/)、[配置用例](../../crates/core/src/configuration/)、[配置存储与投影](../../crates/adapters/src/configuration/) |
| 工作流、材料和证据 | 编译 DAG，运行人工、Rust、Agent 三类驱动，管理派发、接纳、审批、重试、恢复与产物 | [纯规则和类型](../../crates/domain/src/workflow/mod.rs)、[应用编排](../../crates/core/src/workflow/)、[平台操作](../../crates/core/src/platform/)、[后台调度](../../crates/host/src/workspace/scheduler.rs) |
| Agent、运行环境和外部工具 | 管理会话与 Turn，解析模型和 Harness/Sandbox，冻结执行权限，编排 HTTP/MCP/OAuth 接入 | [会话用例](../../crates/core/src/session/)、[Harness 适配](../../crates/adapters/src/harness/)、[权限与凭据](../../crates/adapters/src/security/)、[外部集成](../../crates/adapters/src/integrations/) |
| 持久化与恢复 | 按资源版本原子提交，重放原命令回执，封存产物，归档历史并迁移或恢复数据 | [SQLite 资源提交](../../crates/adapters/src/storage/resource_commits/)、[存储生命周期](../../crates/adapters/src/lifecycle/)、[数据库基线](../../sql/README.md) |
| 扩展登记与领域运行 | 协商能力，装载 L1、安装和激活领域包，运行 L2 Worker，提供 `domain.entities` 等受限输入和页面隔离 | [通用 SPI](../../crates/spi/src/protocol/domain_protocol.rs)、[扩展运行机制](../../crates/core/src/extension_spi/extension_spi.rs)、[领域包运行端](../../crates/adapters/src/domain_packages/)、[外部 L1 桥接](../../crates/adapters/src/extensions/external_extensions/)、[领域 SDK](../../sdk/domain/) |
| 共享 Web 平台 | 登录、领域与项目切换、页面装载、事件和查询缓存、通用工作流与配置界面 | [Web 外壳](../../web/src/core/)、[浏览器 SDK](../../web/src/sdk/)、[工作台组件库](../../web/src/kit/) |

### L1 宿主扩展能力

| 扩展组 | 暴露能力 | 主要实现 |
|---|---|---|
| `core.workspace/1` | `core.workspace.prepare`、`.write`、`.snapshot`、`.export` 四个处理器，另提供工作区租约和有界快照输入。 | [描述符与操作实现](../../crates/adapters/src/extensions/core_workspace.rs)、[清单与工具定义](../../kernel/core-workspace/) |
| `engineering.git/1` | 工作区读取、快照、检查点、目标解析、候选提交、分支发布及 GitHub PR 操作。向领域 Worker 提供 `engineering.git.head`、`engineering.git.snapshot`，从 L2 回调分支命名和 PR 内容策略。 | [描述符与注册](../../crates/engineering/src/lib.rs#L95)、[操作计划](../../crates/engineering/src/platform/platform_plan.rs)、[交付恢复](../../crates/engineering/src/delivery_recovery/recovery.rs)、[Git/GitHub 适配](../crates/devdesk-engineering-adapters/git-and-github.md) |
| `engineering.tests/1` | `tests.run` 执行独立测试，`tests.project` 执行项目回归。提供工作流输入 `test_configuration`，接收测试发现钩子、报告器和测试编写指导。 | [测试扩展描述符](../../crates/engineering/src/lib.rs#L103)、[测试配置求解](../../crates/engineering/src/testing/mod.rs)、[真实测试执行器](../../crates/engineering-adapters/src/execution/command_tests.rs) |

材料处理也属于 L1 的可复用能力，包括 OCR、表单定位和工作簿生成。其入口 `material.process` 是 L0 的通用材料通道，不要求新增 `requires.extensions` 组。字段的业务含义与复核条件归 L2，用户在 L3 查看原图和更正。参见[材料修订 4](../sdk/material-v4.md)。

`engineering` 定义上述工程端口、操作计划、回执校验和恢复规则。`engineering-adapters` 提供真实的 Git、GitHub 和 Docker 测试实现，并将它们注入 Host 的扩展服务。L0 管理扩展注册、作用域与扩展账本。 [工程扩展手册](../crates/devdesk-engineering/overview.md) · [工程适配器手册](../crates/devdesk-engineering-adapters/overview.md) · [外部 L1 契约](../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)

### 软件开发包如何使用平台

- **产品模型与执行规则**。软件开发包定义仓库、测试配置、Feature 和 Task 实体，提供仓库预检、Feature/Task 工作流以及岗位、Standard、Spec 和 Delivery。L0 按声明存储实体、冻结配置和执行流程。 [软件开发领域对象与流程](../plugins/software-development.md#领域对象模型)
- **领域处理器与工程钩子**。L2 Worker 实现项目连接规范化、分支规划、PR 内容、测试发现、分支列表和交付授权。测试发现使用 L1 的 Git 快照，分支列表使用 L0 的有界领域实体输入。包还提供报告器供 L1 的容器测试运行使用。 [清单和钩子](../../plugins/software-development/domain.json) · [Worker 处理器](../../plugins/software-development/runtime/worker.mjs)
- **交付与工作台**。L2 声明源回归、候选回归、独立 Green 或人工决定等通过条件。L1 产生测试和 GitHub 回执，L0 核对版本、权限与证据后提交终态。分支、交付和工程设置页面归 L3，通过共享 Web SDK 调用 Host。 [交付证据链](../plugins/software-development.md#交付证据链与受保护分支合并) · [Web 贡献声明](../../plugins/software-development/ui/contributions.json)

## 接入新领域时改哪一层

1. **L0**。选择兼容的 Host 和 Web Core，用 `devdesk-host capabilities --print` 查看发行能力，用目标 Host 的 `/capabilities` 核对实际启用的能力。常规领域接入无需修改内核。项目、调度、权限、证据和持久化沿用内核。
2. **L1**。继续使用 Git、Worktree、测试和 GitHub PR 时，在 L2 清单声明 `requires.extensions: ["engineering.git/1", "engineering.tests/1"]`，并从流程或 Capability 引用现有工具。分支命名、PR 文案和测试入口识别可在 L2 绑定已有钩子。需要新的宿主原语或租约提供者时，开发并登记外部 L1 扩展。参见[外部 L1 契约](../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。
3. **L2**。实现业务对象、流程与证据规则，按需添加 Worker。HTTP、OpenAPI 与 MCP 对接可通过包内集成模板声明，由 Host 建立绑定和管理凭据。用领域 SDK 校验、测试、构建和签名，再到 Host 审阅和激活。参见[上手指南](../onboard/README.md)及[内核 SDK 契约](../sdk/kernel-sdk.md)。
4. **L3**。根据用户需要交付完整工作台、验证页或对接独立网站。自带页面按现有 Web SDK 和父桥权限运行。设计新业务时，把访问和交付条件放在 L2，同一业务允许多个前端使用。

以「需求 → 实现 → 独立验证 → PR」为例，L2 定义每步的角色、输入和通过标准，L3 展示进展并收集审批意见，L1 执行仓库、测试和 PR 操作，L0 冻结执行配置、核对回执并持久化状态。相关演进见[领域无关平台](../plans/domain-agnostic-platform/PLAN.md)、[残余耦合清理](../plans/domain-agnostic-residual-cleanup/PLAN.md)与[平台加固验收记录](../plans/platform-hardening-and-ecosystem/EXECUTION.md)。

## 领域分析与分层演进

软件开发是当前的主要集成参考，不依赖工程扩展的[来件登记夹具](../../tests/fixtures/intake/build.py)用于验证平台通用性。后续以实际接入的业务为依据校准平台能力和领域描述。每次接入先与业务人员核对概念及关系、角色职责、正常和异常流程、交付物、通过条件及需人工决定的事项，整理可复现的场景，再讨论现有能力能否满足这些场景。

| 业务分析的结论 | 变更归属 |
|---|---|
| 现有平台契约可表达业务 | L2 定义领域对象、实体关系、岗位、规则、流程、交付、Worker 或集成模板，按公开契约组合 L0 和已声明的 L1 能力 |
| 调整业务页面、交互或接入新的展示渠道 | L3 消费已有服务契约。缺少业务视图或动作时，先扩展 L2。跨领域共享组件归 L0 |
| 缺少可复用的宿主操作 | 在 L1 用公开 SPI 注册宿主能力，记录操作输入输出、权限、副作用和核对方式，由 L2 显式声明依赖，业务政策留在 L2 |
| 缺少领域中立的核心语义或执行机制 | 在 L0 补足满足场景所需的通用契约，以可复核的场景说明共性和必要性。共享概念或关系按适用的端点类型、方向、基数、约束与生命周期定义 |

把业务依据、拟复用的能力、能力缺口、所属层与模块、公开契约变化、验收证据记录在同一接入方案中。以现有 `capabilities --print` 和目标 Host 的能力协商为起点。能力目录的演进目标是让外部集成方和 Agent 发现版本、输入输出、权限和使用条件，并判断目标环境是否可用。

领域中立性要求 L0 持有公开的通用机制和运行权威，L1 依赖 L0 的公开 SPI，L2 依赖 L0 的公开契约与已声明的 L1 能力。L3 面向 L2 业务契约，自带客户端还可复用 L0 提供的导航、会话和渲染等基础能力。Host 在装配处注册实现，核心通过通用端口和钩子调用。各层在声明的兼容范围内独立演进。领域包升级使用兼容且摘要固定的 Host、Web 和扩展制品验证，平台或可独立装配的扩展升级使用未改动的兼容领域包验证。随 Host 交付的内置 L1 在 Host 候选上验证。历史执行继续按原冻结修订和包绑定读回与恢复。 [分层和依赖](layers.md) · [现有能力协商](../sdk/kernel-sdk.md#3-capabilities-能力快照与协商规则)

### 隐式领域描述语言

DSL 是逐步实现的领域接入方式。SDK 已能用 `compile-model` 把[领域模型 v1](../../schemas/domain-model-v1.schema.json) 编译成角色、实体、交付和流程的配置源（见 [CLI 与打包](../sdk/cli-and-packaging.md)），下文是完整目标。业务人员用自然语言和实际材料说明业务，通过可读的流程、规则和例子确认语义。领域分析师 Agent 将确认后的内容生成并维护为精确、可版本化的领域描述。文档正文和操作指导可保留自然语言，类型、关系、状态转换、输入输出、权限和通过条件采用可校验结构。领域描述保留到业务依据和验收场景的关联。

第一版以现有 DevDesk 公共抽象为基础，组合 Model、Harness、Role、Agent、Skill、Capability、Tool、MCP 等定义，使用 Workflow、Delivery、Spec 和 Standard 描述推进过程与验收。领域自己的实体和关系由 L2 定义，例如一个订单包含多条质检记录。公共概念之间可声明可校验的引用，例如 Workflow 步骤输出一个 Delivery，Delivery 引用 Spec 验证内容。未来遇到现有契约无法表达的通用语义或平台尚未提供的动作，按上面的分层原则扩展契约和能力，再补充 DSL 映射。

生成的描述经引用、权限和版本校验，编译为现有领域包清单、配置源、Schema 与资源，由现有 SDK 构建并由 Host 安装与执行。遇到缺失能力或表达缺口，返回能追溯到业务场景的诊断，供业务与平台团队一起决定变更。长期目标是由 Agent Teams 按角色和证据规则调度多个领域的工作。当前项目的执行、状态和提交由单 Host 管理。 [治理计划与验收路线](../plans/architecture-quality-governance/PLAN.md)

### 由 Agent 生成和改进工作流

领域定义可提供角色、能力、业务约束及验收例子，由团队主管在授权项目内补齐尚未预置的 Workflow。领域分析师负责将业务约束表达准确，团队主管负责把约束和可用角色编排成可执行流程。生成的流程沿用 Host 的 Workflow 发布、采用和运行冻结契约。有 Standard 管理项目入口时，采用与流程匹配的 Standard 修订。

每轮建模、验证和返工都能为参与者积累经验。业务需求变更回到原事项，通用改进按[个人经验与递归自我改进](agent-runtime.md#个人经验与递归自我改进)分别进入 Agent、Workflow 或平台的改进路径。候选要有来源、比较基线、独立验证、采用决定及后继使用证据。生成的新包也要声明实际岗位和可改进范围，由使用项目授权。参见[RSI 试点与验收](../plans/architecture-quality-governance/PLAN.md#rsi-的改进对象)。

## 构建与运行依赖

DevDesk 分别构建 Host、Web Core、领域 SDK 和各领域 ZIP。运行时，Host 装载领域包，Web Core 按需挂载自带 L3。外部 L3 由接入方发布。

| 发行制品 | 源码位置 | 核心职责 |
|---|---|---|
| **Core Host** (`0.6.0`) | `crates/host/` 及 Workspace Crate | 持有数据与执行状态，安装、激活并运行领域包，暴露 HTTP / JSON-RPC / SSE；支持无前端纯 API 模式 |
| **Web Core** (`0.6.0`) | `web/` | 浏览器外壳及 `@devdesk/web-sdk`、`@devdesk/web-kit` 共享运行时，由 Host 通过 `--web-dir` 提供静态资源 |
| **Domain SDK** (`0.6.0`) | `sdk/domain/` | `@devdesk/domain-sdk` 开发工具集，内置 CLI、JSON Schema、Host 能力快照（`catalog.json`）、Worker 引导模块与 Web `.d.ts` 类型声明 |
| **software-development ZIP** | `plugins/software-development/` | 软件开发领域的实体、配置、证据验证器与页面，声明依赖 `engineering.git/1` 与 `engineering.tests/1` |
| **domain-onboarding ZIP** | `plugins/domain-onboarding/` | L2 接入流程、岗位和交接规则与 L3 接入工作台，由 SDK 生成制品 |
| **pile-driving-report ZIP** | [独立仓库锁定提交](../../scripts/release/domains.json) | 业务字段与审批规则归 L2，通用 OCR 与工作簿能力归 L1，自带 L3 用于验证 |

```mermaid
flowchart TB
    subgraph Build["构建与发行期"]
        HS["devdesk-host"] -->|"capabilities --describe 生成 catalog.json"| SDK["Domain SDK (@devdesk/domain-sdk)"]
        WS["Web Core 源码"] -->|"导出 Web SDK/Kit .d.ts"| SDK
        SDK -->|"校验契约并打包"| SD["software-development.zip"]
        SDK -->|"校验契约并打包"| ON["domain-onboarding.zip"]
        SDK -->|"校验契约并打包"| PR["pile-driving-report.zip"]
    end
    subgraph Run["安装与运行期"]
        H["L0 · devdesk-host"]
        W["L0 · 浏览器 Web Core"]
        EX["L1 · 内置或外部宿主扩展"]
        UI["L3 · 自带领域页面 (iframe)"]
        WK["L2 · Docker ESM 或 WASM Worker"]
        H -->|"--web-dir 提供静态资产"| W
        W -->|"JSON-RPC / SSE"| H
        H -->|"按领域依赖调用"| EX
        W -->|"MessageChannel 能力桥"| UI
        H -->|"受限的页面与资源令牌"| UI
        H -->|"按需调用领域处理器"| WK
    end
    SD -->|"安装、校验并激活"| H
    ON -->|"安装、校验并激活"| H
    PR -->|"安装、校验并激活"| H
```

领域 ZIP 的 `manifest.json` 记录包身份、版本、协议、依赖、文件摘要与绑定。按声明装入 L2 的 `configurations/`（配置源、实体 Schema、默认绑定与索引）、`runtime/`（ESM 或 WASM 处理器）及可选的 L3 `ui/`（贡献声明与页面资源）。打包流程见 [`scripts/release/package.sh`](../../scripts/release/package.sh) 与 [`.github/workflows/domain-release.yml`](../../.github/workflows/domain-release.yml)。

## 能力协商与扩展模型

### 清单格式 2 与协议 3 协商

领域包使用清单 `format: 2` 与 `domain_protocol: 3`。`requires` 声明平台处理器 (`handlers`)、所需扩展组 (`extensions`) 和可选的 RPC 方法 (`rpc`)。旧包可能带有 `host`，仅作构建信息，不参与协商。SDK 从引用推导平台处理器。Host 通过 `GET /capabilities` 发布对等的能力目录及 `worker` 沙箱规格。

安装时 Host 逐项比对，不满足即拒绝并给出精确错误码：

| 错误码 | 触发原因 |
|---|---|
| `domain_protocol_unsupported` | 包清单格式或领域协议版本不被当前 Host 接受 |
| `handler_unsupported` | Host 缺少所声明的平台处理器，或处理器引用了未知的 `core_inputs` |
| `extension_unavailable` | Host 未提供所需扩展组，或包使用了某扩展组的工具、内核输入、钩子或资源却未在 `requires.extensions` 声明 |
| `rpc_unsupported` | 包依赖了当前 Host 不支持的 RPC 方法 |

浏览器端另按呈现目标（`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`）协商版本兼容性；前端版本不匹配时 Web Core 阻止加载不兼容页面，但仍允许用户操作领域管理页进行切换或升级。非浏览器客户端通过 `query.domain.active` 与 `/domain-events` 消费同一贡献目录，无需加载 Web 资产。

### 领域页面隔离

领域页面默认在 sandboxed iframe 中运行。Host 为当前领域代次、包摘要和页面贡献签发只读资产令牌，并将独立的 RPC 凭证交给 Web Core。页面经专用 `MessagePort` 访问 `DomainContext`，Host 对照 `requires.rpc` 和项目归属校验请求。事件订阅随页面能力释放或包版本切换结束。

目标可声明 `isolation: "inline"`。Host 仅对当前受信任签名启用该选项。`DEVDESK_FORCE_DOMAIN_IFRAME=1` 统一使用 iframe。审阅安装包时，领域管理页展示清单申报的 RPC。

`query.domain.active` 返回的 `trust_sensitive` 表示已启用的目标中有申请内联加载且未强制隔离的页面。实际加载方式以 Host 回传的 `targets[].isolation` 为准。信任变更不推进领域代次。工作台在目录读取后接通事件流时，对这类页面重新核对一次生效的隔离方式，覆盖订阅前授予或撤销信任的情况。

领域页面可声明角色讨论所需的 RPC。项目讨论继续校验项目归属。无项目的讨论使用共享讨论库，Host 按当前领域包中的 Role 核对 Agent、会话、轮次和角色经验。会话列表按确切 Agent 修订限域。新版本保留该 Role 时，升级后仍可读取原会话。隔离页面的 Role 修订也只适用于包拥有的 Role，指定项目可见性时继续校验项目归属。

### 扩展组与 `core_inputs`

- **通用内核输入（`core_inputs`）** 面向所有领域包开放。`domain.entities` 按包声明的类型和范围从项目库读取，处理器只能收到只读结果。`max_items` 默认 100，不设上限，实体 JSON 数组不设总载荷上限。列表按最后一条已返回对象续读。见 [SDK 范围查询](../sdk/kernel-sdk.md#领域对象范围与续读)。
- **通用工作区扩展 `core.workspace/1`** 提供通用文件工作区的准备、快照和租约。领域包在使用该扩展时声明依赖，Host 按作用域核对租约。
- **工程扩展组**：
  - `engineering.git/1`：提供 Git 处理器工具、内核输入 `engineering.git.head` 与 `engineering.git.snapshot`，以及 `worktree_branch`、`pull_request_creation` 钩子。
  - `engineering.tests/1`：提供测试处理器工具、工作流输入提供者 `provided_by`（自动填充 `test_configuration`），以及 `test_discovery` 钩子、`reporters` 与 `authoring_guidance`（如独立 Red 测试编写自检指导）资源集合。

### 领域工具与 `operation_evidence` 门禁

- **领域工具（`implementation: "domain"`）**：位于领域包命名空间下，`handler` 指向包内注册的处理器，输入 Schema 与处理器对齐。既可作为工作流 `tool` 步骤执行，也可被 Capability 采纳后以 `devdesk_<qualified_name>` 暴露给 Agent 调用（在冻结工具锁中独立成类，经与平台只读工具相同的准入后在沙箱 Worker 中运行）。
- **工具预检与回执解释**。平台准备记录项目、包摘要与激活代次、工具及角色授权。派发和外部操作授权前重查。会话另核验镜像与凭据。失败上下文 `execution_preflight` 给出缺口、责任方、修复动作与本次诊断有效期，诊断本身不授予任何权限。扩展通过 [ReceiptVerifier](../../crates/spi/src/extensions/handler_registry.rs) 解释本扩展组确切版本的回执。L0 核对执行、调用和不可变产物，L1 的[工程验证器](../../crates/engineering/src/testing/report.rs) 解释候选版本、容器、报告摘要、计数和恢复建议，L2 声明目标、断言与签署要求。
- **操作证据门禁（`operation_evidence`）**：工作流可为受守护工具的 `qualified_name` 或 `$completion` 绑定本包注册的 `verifier` 处理器。执行前或完成前，内核组装 `{contract, operation, context, facts}`（其中 `facts` 由内核从封存步骤产物构建，并按配置核对 `platform_operation` 或 `human_confirmation` 记录；`context` 支持从 `owner`、`input`、`arguments`、`platform` 按 JSON Pointer 取值）交给 `verifier` 求值。返回 `{allowed: false, reason}` 时阻止操作并保留原因；回答按事实摘要缓存，事实未变时不重复调用。

## 沙箱化领域 Worker 隔离

领域包可使用进程内 WASM Worker，也可使用常驻 Docker ESM Worker 池。ESM 入口为纯单文件，只导出处理器映射表 `export const handlers = { "<pkg>.<handler>": (input, core) => result }`，自身不接触标准输入输出、本地模块导入或第三方 npm 依赖。容器内由内核引导模块负责协议握手、请求路由与结果写回，并按以下硬隔离边界运行（公开在 `GET /capabilities` 的 `worker` 字段）：

| 隔离维度 | 约束值 |
|---|---|
| **网络** | 完全禁网（no network） |
| **文件系统** | 根文件系统只读，仅挂载引导模块与单文件入口 |
| **计算与进程配额** | 内存上限 `128 MiB`、CPU 上限 `1` 核、进程数上限 `48` PIDs |
| **执行超时** | 宿主侧硬超时 `15s` |
| **输入输出校验** | 调用前后由 Host 按处理器 Schema 强校验；带规范 `code` 的 Error 映射为 `domain_handler_rejected`，无代码异常记为 `handler_failed`，引导或传输故障记为 `domain_worker_failed` |

WASM Worker 使用 ABI v1，受到线性内存与执行燃料限制，模块没有 WASI 或宿主导入。领域 SDK 提供 `init --runtime wasm` 脚手架及本地握手测试。详见 [Worker 运行时规范](../sdk/worker-runtime.md)。

## 安装激活和版本

1. **审阅与安装（`domain.review`、`domain.install`）**。领域管理页展示包的签名、权限和风险，由操作员确认安装。Host 校验 Schema、能力依赖和引用，不核对清单中的逐文件 SHA-256，也不比对审阅摘要。包内带签名时校验 Ed25519 签名，不符报 `domain_signature_invalid`；请求、`DEVDESK_REQUIRE_SIGNED_DOMAINS` 或发行信任配置要求可信签名时，缺签名或签名不受信任分别报 `domain_signature_required`、`domain_signature_untrusted`。包按内容摘要识别，相同内容重复安装保持幂等。
2. **激活与代次切换（`domain.activate`）**：同一 Host 可以同时启用多个领域，每个领域同一时刻启用一个版本。激活或停用更新目录时钟和目标领域代次，通过 `/domain-events` 通知客户端。目标领域上一代的项目 SSE 流终止，其他领域可以继续运行。
3. **停用（`domain.deactivate`）与删除（`domain.uninstall`）**：停用停止当前领域但保留安装包与项目数据；删除移除包记录与 ZIP 但仍保留项目数据。默认状态下，停用会检查在途工作流与待核对仓库操作（已确认取消且仅剩待核对历史记录的流程允许停用，重新激活后仍可核对），删除活动包检查正在执行的工作流，删除任何版本都检查依赖该版本的在途服务请求；受阻时返回包含项目名称的 `domain_busy`。
4. **强制模式（`force: true`）**：跳过项目活动阻塞检查（仍核对 `epoch` 与包校验），保留所有项目数据、工作流修订与仓库操作记录，原工作流状态不变，重新激活同一领域包后可继续打开原项目。
5. **同领域就地更新**：激活同一领域的另一版本不检查在途流程，也不比较两个版本的运行文件与源文件是否兼容，兼容性由发布方负责。同一领域的不同版本共享项目目录、实体与历史记录。

## 不透明项目接入与外部领域存储

- **不透明 `project_connection`**。调用 `domain.project.create` 传入 `connection` 时，由领域包的处理器校验和规范化。L0 将结果保存为 JSON 对象，项目可读回。当包采用 `engineering.git/1` 时，该扩展解析仓库和主分支，执行仓库登记与 `reuse_connection` 复用。
- **通用扩展账本**。项目库 v65 引入的 `extension_operations`、`extension_resources` 和 `extension_state` 由 L0 按扩展与项目作用域持久化，并按工作归属归档与清理。工程扩展通过通用端口记录仓库操作、Worktree 和代码版本。外部 L1 可通过限定作用域的回调读写自身扩展状态。旧版项目和全局讨论库在写入前被拒绝，需离线迁移或导出。参见 [存储与恢复](data-and-recovery.md)。
- **独立领域存储目录（`domain_storage`）与项目独占锁**：
  - 默认布局下，Core 数据位于 `./data/core/`，各领域项目位于 `./data/<domain-id>/projects/<project-id>/`。
  - 通过 `domain.storage.configure` 可为指定领域配置自定义父目录（Host 仍在其下分配 `<domain-id>` 子目录，并通过目录标记文件 `.devdesk-domain-storage` 校验归属，拒绝把 Core、领域或项目自身目录误配为父目录）。
  - 变更存储目录后，新项目写入新位置，既有项目保留原绑定路径；Host 启动、激活或保存目录时会扫描并自动接回归属相符且兼容的未登记项目，同时跳过被其他独立 Host 持有项目库独占锁的项目。
  - 同一台宿主机上，单个 Host 管理的项目可被多个 Web 前端并发访问；多个独立 Host 可指向同一领域外部数据目录，各自维护独立的全局设置与凭据，通过单项目独占锁避免并发写冲突。

延伸阅读：[内核 SDK 契约](../sdk/kernel-sdk.md) · [Web 构建工具](../sdk/web-tooling.md) · [领域包 RPC 参考](reference/rpc.md#领域包接口)。
