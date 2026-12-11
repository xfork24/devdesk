# DevDesk 架构与质量管理实施计划

状态为待评审。架构盘点基于本地 `main` 的 `41560f6c`。本计划让开发者和 agent 在变更前找到功能权威、消费者和必验场景，在合入前取得可复核的正确性、兼容性和性能证据，再用这套流程改进 DevDesk 本身。

## 管理范围

| 范围 | 纳管内容 | 制品与验收边界 |
|---|---|---|
| L0 Core Platform | `domain`、`spi`、`core`、通用 `adapters`、Host 装配，内核目录、Schema、SQLite 基线、权限资产、Web Core 与共享 Web SDK/Kit，以及领域开发 SDK | 纯 L0 Host、默认 Host 的通用行为、Web Core、领域 SDK。纳管外部 L1 登记、隔离、回调与升级契约 |
| L1 Host Extensions | 内置 `core.workspace/1`、`engineering.git/1`、`engineering.tests/1`，及其处理器、输入提供者、工作区租约、钩子、工程目录与测试资源 | 通用工作区随纯 L0 Host 装配。工程扩展随默认 Host 装配，按领域声明和项目作用域开放。外部扩展实现的产品质量由其发布方负责 |
| L2 Software Development | `plugins/software-development` 的清单、实体、工作流、岗位与默认绑定、Spec、Delivery、Worker、测试报告器和工作台 | 独立签名 ZIP。覆盖仓库预检、Feature/Task、工程交付、历史兼容和包级升级 |
| 其他 L2 | 电商等可用作测试展示或隔离夹具 | 按它们所证明的 L0/L1 场景归档，例如无工程依赖装载、跨领域隔离。其产品功能、覆盖率、性能和发布验收均在本计划范围外 |

运行时层、Rust crate 和发行制品分别记录。例如 `core.workspace/1` 的代码在 `adapters`，随纯 L0 Host 交付，运行时通过 L1 描述符注册。共享 Web SDK/Kit 随 Web Core 交付，领域 SDK 独立发行。 [现有运行时分层](../../design/domain-platform.md) · [编译依赖](../../design/layers.md) · [Host features](../../../crates/host/Cargo.toml#L7)

## 当前能力与实现地图

本轮构建的默认 Host 通过 `capabilities --print` 公布 312 个 RPC 方法、58 个已注册平台处理器和 3 个内置扩展组。源码清单将 RPC 分为 289 个内核合同和 23 个工程扩展合同。处理器注册、发布为工具、被领域清单引用、获当前会话授权是各自独立的事实。运行时再按当前 Host 能力、项目、领域代次、身份和冻结权限验证。 [Host 能力入口](../../../crates/host/src/main.rs#L913) · [RPC 清单检查](../../../tests/entrypoints/rpc_contract_inventory.py) · [工具发布与准入](../../design/reference/tools-and-primitives.md)

### L0 Core Platform

| 对外能力 | 权威与实现入口 | 软件开发包如何使用 |
|---|---|---|
| Host 连接、认证、项目作用域与事件。HTTP、JSON-RPC、SSE、领域管理、静态资源与页面会话 | `host/src/{main,sessions,lifecycle,domains,domain_sandbox,event_hub,event_admission}.rs`、`host/src/workspace/rpc_dispatch.rs`。Host 核对会话身份、项目归属与领域代次 | 工作台声明 RPC，借 `DomainContext` 请求和订阅。项目切换、重连和跨页显示由共享入口协调 |
| 通用项目、领域对象、关系、配置与冻结。项目连接、对象读写、配置修订、引用、预览与采用 | `domain` 定义数据与规则，`spi` 定义合同，`core/src/{entity,configuration}` 决定行为，`adapters/src/storage` 持久化，Host 处理对外入口 | 项目挂接仓库时提交连接数据。Feature、Task 和测试配置按包的实体 Schema 保存。启动解析采用当时的配置，历史按原执行的冻结依据读取 |
| 工作流与材料。编译 DAG、三种驱动、派发、接纳、暂停、决策、重试、返工、恢复及证据门禁 | `domain` 提供纯规则，`core/src/{workflow,platform}` 决定执行和证据接纳，`host/src/workspace/scheduler.rs` 驱动后台，`adapters` 提供提交及产物。内核按 `operation_evidence` 组装事实并调用领域校验器 | 运行 Feature/Task 和仓库预检，沿冻结计划传递 PRD、设计、测试与回执。工作台读取步骤和确切产物，人工决定经 Host 准入 |
| Agent 执行、讨论、凭据、权限与外部工具。会话、Turn、Harness/Sandbox、Capability、HTTP/MCP/OAuth | `core/src/{session,integration}`、`core/src/ports.rs`，以及 `adapters/src/{harness,security,integrations}`、`permissions/backends` 与 `kernel/core`。正式调用依据冻结的工具、权限与会话绑定 | 包定义岗位、Agent、Capability 和默认绑定，引用平台工具并使用受管会话。开发、独立测试、评审、团队调度、产品验收各走自己的绑定 |
| 包、扩展与数据生命周期。能力协商、安装激活、Worker 与页面桥、扩展 SPI、扩展账本、归档及迁移 | `spi/src/{domain_protocol,extensions,rpc_contracts}.rs`、`core/src/extension_spi`、`adapters/src/domain_packages`、`adapters/src/extensions`、`sql`、`sdk/domain`，由 Host 装配 | 用领域 SDK 独立构建 ZIP。Host 检查依赖、签名和权限，装载 Worker 和工作台，按原冻结依据读回历史。分支列表消费有界的 `domain.entities` 输入 |
| 浏览器共享运行时与组件。认证、动态装载、项目和路由、RPC、事件、查询缓存及通用工作台组件 | `web/src/core` 负责壳与事件传输，`web/src/sdk` 提供客户端契约和缓存，`web/src/kit` 提供配置、工作流、讨论、权限与集成组件 | 领域 Web 装配分支、交付、工程设置视图并复用共享组件。领域专属呈现和路由消费位于包内 |

内核出厂目录发布 48 个工具定义，包含内核处理能力和 Harness 原生能力声明。完整方法、参数和权限按 RPC 清单、内核工具源与 SDK 快照追索。 [RPC 参考](../../design/reference/rpc.md) · [数据与恢复](../../design/data-and-recovery.md) · [SDK 合同](../../sdk/kernel-sdk.md)

### L1 Host Extensions

| 扩展组 | 暴露的能力 | 实现与软件开发包的消费方式 |
|---|---|---|
| `core.workspace/1` | `core.workspace.prepare/write/snapshot/export`，文件工作区租约和有界快照输入 | `adapters/src/extensions/core_workspace.rs` 定义描述符、实现、工具源和输入提供者。软件开发包当前只声明两个工程扩展。纯 L0 的通用工作区场景单独验证 |
| `engineering.git/1` | 10 个处理器，覆盖当前工作区、快照、检查点、目标解析、源发布、PR 开启/合并、候选、推进和发布，以及受作用域约束的工程 RPC。提供 `engineering.git.head`、`engineering.git.snapshot`，并接收 `worktree_branch`、`pull_request_creation` 钩子 | `engineering/src/lib.rs` 注册描述符，`repository_runtime.rs`、`platform_*.rs` 和 `delivery_recovery.rs` 处理工程计划、状态和核对，`engineering-adapters/src/{git,github,github_delivery}.rs` 执行 Git/GitHub。Feature/Task 引用工程工具，包提供分支命名、PR 文案及结构化语义 |
| `engineering.tests/1` | `tests.run` 执行独立测试，`tests.project` 执行项目回归。提供冻结的 `test_configuration`，接收 `test_discovery` 钩子、报告器和编写指导 | `engineering/src/testing.rs` 与扩展注册定义行为，`engineering-adapters/src/{tests,git_test_configuration}.rs` 准备、运行、封存及核对。包从限定的 Git 快照判断测试入口，提供 Node/Python/命令报告器及 Red 自检指导。Task 使用独立 Red/Green，Feature 和 Task 都使用源版本与合并候选回归 |

工程扩展内置目录提供 8 条工具定义。工程 RPC 还覆盖仓库查询/核对、GitHub 认证检查和测试配置读取。外部 L1 加载和隔离由 L0 实现，可注册处理器、动态 RPC、输入、租约及生命周期钩子，状态回调按扩展和项目限域。 [内置工程描述符](../../../crates/engineering/src/lib.rs#L74) · [工程 RPC 清单](../../../crates/engineering/src/rpc_contracts.json) · [通用工作区描述符](../../../crates/adapters/src/extensions/core_workspace.rs#L217) · [外部 L1 契约](../../crates/devdesk-core/domain-protocol-and-extensions.md)

### L2 Software Development 的自有能力

| 功能 | 自有实现及使用的上层能力 |
|---|---|
| 软件工程对象与政策 | `entity-types/engineering.json` 定义 Repository、Test Configuration、Feature、Task 及关系。当前包为 `0.6.51`，`catalog` 定义 Engineering Standard v17、Feature v17、Task v14、仓库预检 v1，以及岗位、Skills、Spec、Delivery 和默认 Agent 绑定。L0 按声明运行，L1 提供工程工具 |
| 六个 Worker 处理器 | `runtime/worker.mjs` 实现项目连接规范化、分支策略、PR 文案和结构、测试入口发现、分支列表及交付授权。测试发现消费 L1 的 Git 快照，分支列表消费 L0 的领域实体，授权使用 L0 组装的封存事实与可信证明 |
| 独立验证和交付规则 | 将需求、设计、任务、独立评审、Red/Green、源和候选回归、产品验收与人工决定编排为通过条件。主干合并核对精确候选的真实人工确认，Task 合并核对同一源版本的独立 Green。真实外部执行和回执由 L1 提供并经 L0 接纳 |
| 软件开发工作台与测试资产 | `ui/contributions.json`、`web/src` 提供分支队列、Pull Requests/Diff、工程设置及 Feature/Task 操作。清单声明 102 个 RPC 方法与两个工程扩展。包内维护报告器、测试发现与指导，供 L1 执行时使用 |

以 Feature 主干合入为例，L2 决定哪些证明齐备才可推进，L1 以 Git/GitHub 和测试容器产生原始结果，L0 核对请求身份、冻结版本和证据来源，再提交终态。目标分支变化后，候选重新计算，相关测试和人工决定随候选身份重新核对。 [包清单](../../../plugins/software-development/domain.json) · [领域处理器](../../../plugins/software-development/runtime/worker.mjs) · [工程流程及证据](../../plugins/software-development.md)

```mermaid
flowchart LR
    UI["L2 软件开发工作台"] -->|"DomainContext RPC"| Host["L0 Host 准入与 Core 编排"]
    Plan["L2 已冻结的流程与证据规则"] -->|"定义步骤和通过条件"| Host
    Host -->|"封存事实"| Verify["L2 Worker 交付授权"]
    Verify -->|"核验结果"| Host
    Host -->|"授权后派发工程操作"| Run["L1 Git、GitHub 与测试适配器"]
    Run -->|"执行回执"| Host
    Host -->|"核对并提交"| Record["L0 项目状态与材料"]
    Record -->|"查询与事件"| UI
```

## 要补齐的基础能力

| 优先级 | 当前缺口 | 第一版交付 |
|---|---|---|
| 首要 | 能力分布在 RPC 清单、处理器注册、工具目录、包清单、配置引用和 UI。缺少从用户功能到权威、消费者、测试和预算的可校验关系 | 版本化的能力与场景清单。自动采集已有权威数据，人维护职责、不变量和适用场景。指定维护责任、合同来源、主要实现与消费方 |
| 首要 | 现有守卫已验证依赖和准入规则。公开入参/响应、错误码、权限、钩子、配置引用与历史兼容仍缺统一的差异判定。Web 共享 RPC 边界仍有宽泛类型 | 比对运行时能力、描述符、Schema、Web 类型和版本化配置闭包。先为高风险写入 RPC、测试回执和交付证明建立可执行合同 |
| 首要 | 测试分层已具备，部分本地用例尚未持续进入 CI，覆盖率尚无统一基线。验收记录跨作业与报告，缺少按候选归集的结果 | 用场景索引选择测试，接入分模块覆盖率和回归报告。记录跳过和环境缺口，将源码、候选、制品与结果绑定 |
| 次要 | 有性能探针、工作台 SLO、容量合同和联合验收，缺少常态的基线对照、发布组合兼容和上线后核验 | 冻结 Release 制品与夹具，按同场景比较绝对门槛和相对退化。补发布组合、旧数据迁移和回滚。独立 100 浏览器正式容量仍按原合同推进 |
| 后置 | DevDesk 已能执行软件交付，尚需可复测的自我改进评价与控制权分离 | 通过现有软件交付流程维护自身。独立评估反例和留出的历史问题，规则改动走独立评审与版本化发布 |

首批按层验证不同的失败方式。

- L0 重点检查旧调用和旧冻结历史、项目及会话隔离、状态转换和持久化。Host 与 Web 的兼容变化同时核对协议和页面结果。
- L1 重点检查描述符、声明、授权和实际行为的一致性。复测写入前的意图、外部结果未知时的核对、撤销及凭回执恢复，用固定本地 Git 和测试容器验证实际执行。
- 软件开发 L2 重点检查 Workflow、Role、Spec、Delivery 与工具引用的闭包，把配置修订、Worker、UI 和测试资产纳入与代码相同的变更控制。用发布 ZIP 验证政策生效以及旧实例可读。

当前主线已修复上轮盘点中的 Host 会话密钥夹具，定向复跑通过。联合验收记录 940 项 Rust 测试通过及 41 项默认跳过，汇总采用两组修复后复跑结果。P0 以此为输入收集新的完整基线。正式容量、旧版成套制品交叉升级以及正式发布来源证明各有待验证项。 [联合验收](../architecture-review-2026-12-11/INTEGRATION.md#联合验收) · [工作台 SLO](../workbench-latency-slo/PLAN.md#目标和计时)

## 实施顺序与退出条件

| 阶段 | 工作与交付 | 退出条件 |
|---|---|---|
| P0 建立事实基线 | 生成纯 L0 和默认 Host 的能力差异，关联编译图、RPC/工具/扩展目录、软件开发 ZIP 与配置闭包。登记工作流重试、配置采用与冻结、通用工作区、工程候选回归与合并四个场景 | 模块能反查其场景和消费者。每个试点能查到入口、正确性不变量、可执行用例和已有预算。纯 L0 能运行自检和通用工作区，对缺少工程扩展的包给出预期拒绝 |
| P1 固化边界与兼容规则 | 在现有 Rust/Web 守卫上增加跨层合同和配置资产检查。选高风险写入 RPC 做类型与兼容差异试点。为破坏性修改登记迁移策略和历史读取合同 | 用受控样例证明新增越界依赖、删除 RPC、修改权限或切断历史引用会触发相应检查。复核默认制品独立构建与 L2 未声明能力的拒绝路径 |
| P2 接通验证与合入证据 | 将场景映射到现有 Rust、Node、HTTP、Playwright、Docker 和真实交付入口。接入缓存与讨论事件的已有用例，采覆盖率基线。为每个候选归集版本、制品、测试输入和原始回执 | 用真实变更生成影响报告并跑完试点。重试验证两个入口、版本冲突、重复和未知外部结果。工程回归识别源版通过而候选失败、必跑测试跳过和候选回执过期 |
| P3 加入性能、升级与发布核验 | 复用现有发布、SLO、W1/W2、旧库迁移和签名验收。建立短时 PR 对照及独立环境的容量验收。验证 Host/Web/SDK/软件开发 ZIP 的代表性版本组合 | 能用固定基线和候选复测动作到正确可用的延迟、错误率、吞吐、资源与持久化结果。能用受支持的旧数据和制品重演升级、历史读取及回退。正式容量按原合同保留实际结果 |
| P4 用现有流程改进 DevDesk | 复用软件开发 Feature/Task 和团队主管调度。由 agent 提出和实施小改进，由独立验证者用冻结的评价规则与反例复测。通过后采用新地图、测试、工具或流程修订 | 完成一次 DevDesk 自身的真实小变更，能从问题追到确切源码、测试、审批、合入和复验。下一轮实际重用改进，并记录误报、漏检、验证耗时与恢复效果 |

P0 至 P2 构成首批交付。第一版使用仓库文件、现有检查脚本和 CI 表达规则。P3 独立执行需要固定环境的验收，P4 在合入证据可复核后开始。已有容量与发布专项沿用各自的合同和证据。

能力记录使用已有 RPC 方法名、扩展引用、工具名或包内源 ID 关联权威，包含层、实现入口、消费者、版本或摘要与准入方式。场景记录包含可观察结果、需保持的不变量、能力依赖、测试入口、支持范围和性能预算。由这些记录生成 agent 可读地图及 CI 影响清单。新检查先报告影响和候选结果，再以试点证据确定哪些条件进入合入门禁。

## 变更控制

1. 提案附影响说明，列出功能场景、权威或调用链变化、公开合同和存储兼容、验证方法及已知范围。CI 从文件与合同差异推导必验项，评审者可扩大范围。新增能力明确归属已有模块或登记新增职责与依赖。
2. 普通局部改动执行已有静态检查、目标单元和相关集成。跨层、公开接口、数据、权限、调度或发布变更加跑对应的负向、兼容、恢复或性能场景，并由相关责任方评审。
3. 报告绑定目标基线、源码、确切合并候选、适用的 Host/Web/SDK/领域包摘要、配置修订和测试输入。区分通过、失败、未运行与证据不足。候选身份变化后重新取得受影响证据。必需回归缺席时不得计作通过。
4. 例外记录范围、原因、责任、到期和批准。能力准入、权限、发布、人工门禁和评价规则由受保护的版本控制。负责产出候选的 agent 使用已批准的规则，独立审批者决定是否采用规则修订。历史实例继续保留原规则版本和依据。

首轮评审聚焦 P0 的四个场景和 P2 的必验结果。它们覆盖纯 L0、内置 L1、软件开发 L2 及跨层调用，也能把待补的合同与证据定位到具体模块。
