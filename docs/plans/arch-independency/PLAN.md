# 架构独立性改造计划：领域无关内核、第二个领域与 SDK

日期 2026-11-26（更新于 2026-11-30）。P0–P5 已合入 `main`。P4 的工程扩展和项目库 v64 已通过本地复验，P5 的 SDK 文档和五件套已通过发行验收。当前主线实测见[架构与 Harness 复验](../arch-harness-merge/MAIN-FEATURE-ACCEPTANCE.md)。各阶段的设计差异与验证范围见[执行报告](EXECUTION.md)和[进度总览](PROGRESS.md)。

## 0. 结论与范围

### 0.1 什么算完成

| 目标 | 完成的标志 |
|---|---|
| 内核领域无关 | 通用概念留在内核；工程能力是内置扩展模块，领域包声明依赖时才启用；Feature、Task 成为软件开发包的对象类型。内核 crate 的非测试代码里没有工程词汇和任何领域包标识 |
| 第二个领域 | `ecommerce-outbound` 的三个流程可端到端运行，只使用协议核心与内核资源，在未安装软件开发包的 Host 上通过 |
| 消除源码级耦合 | 内核不引用领域目录；领域不引用 `web/src` 和内核内部文件；Web Core 不包含领域代码 |
| 版本协商 | 领域包声明依赖，Host 暴露能力目录，安装期逐项核对，失败时指明缺什么 |
| 脚手架 | 一条命令生成领域骨架；检查、构建、对运行中的 Host 核对依赖都由同一个工具完成 |
| 构建独立 | 领域包只凭 SDK 制品、自身目录、Node 和 Python 就能构建出 ZIP，并由 CI 的独立作业证明 |

### 0.2 已定决策

| 决策 | 结论 |
|---|---|
| 内核定位 | 领域无关。`model`、`harness`、`sandbox`、`skill`、`tool`、`permission`、`workflow`、`delivery`、`spec`、`standard`、`role`、`capability`、`agent` 等通用概念由内核定义，领域相关的必须迁移 |
| 工程能力去向 | 内置扩展模块。Rust 实现移出通用 crate，经通用扩展点注册；Feature、Task 改为软件开发包的对象类型 |
| 兼容范围 | 不兼容。软件开发包随内核重发，旧数据集归档后重建，不写兼容层。本计划实际改动的是领域包格式与项目库；全局库由 Harness 计划负责，是否一并重建见 U10 |
| 单体测试模式 | 移除并改造测试 |
| 第二个领域 | 电商出库，下单、库房操作、物流配送三个完整流程，纯文档与纯函数 |

决策的来由见[报告](REPORT.md)第 5 节。

### 0.3 非目标

- 不做不可信领域的隔离。领域包被视为可信代码，与内核同源同权限。
- 不放开处理器能力。处理器保持只读、短时、断网。
- 不为电商领域接入真实的电商平台或物流商。
- 不在首版做阶段之间的自动串联。
- 不解决处理器每次调用启动一个新容器的延迟。

### 0.4 文档与阅读顺序

| 文档 | 作用 |
|---|---|
| [报告](REPORT.md) | 审阅结论、发现、应当保留的设计、决策记录 |
| [审计清单](AUDIT.md) | 32 条问题，工作项用它来追溯 |
| [架构基线](BASELINE-architecture.md)、[内核 SDK 基线](BASELINE-kernel-sdk.md)、[Web 嵌入基线](BASELINE-web-embedding.md) | 改造前的事实 |
| [内核 SDK 契约](../../design/kernel-sdk.md) | 清单格式 2、能力目录、扩展组、通用证据门禁、处理器运行时、SDK 制品 |
| [Web SDK 契约](../../design/web-sdk.md) | 两个入口、契约条目、插槽、领域 UI 的构建 |
| [电商出库领域设计](DOMAIN-ecommerce-outbound.md) | 对象、三个流程、角色与交付物、处理器、页面、验证矩阵 |

先读报告，再读两份契约，最后读领域设计。本文的工作项用“审计项”指 [AUDIT](AUDIT.md) 的编号，用“K 节”指[内核 SDK 契约](../../design/kernel-sdk.md)的节号，用“W 节”指[Web SDK 契约](../../design/web-sdk.md)的节号。

### 0.5 与 Harness 扩展计划的关系

[Harness 扩展共享地基](../harness-shared-foundation/PLAN.md)及其四条接入线（pi、mcode、opencode、zcode）与本计划在 main 合流，涉及十一处交叠。Harness 是内核定义的通用概念，两份计划在定位上一致：它们向内核增加 Harness，本计划不改 Harness 的归属。交叠在路径、测试基建和工具种类上，规则见下表。同一张表也写在共享地基的第 8 章。两处不一致时，以先落地的一方当时写入的为准，并由后落地的一方同步另一处。

| 交叠点 | Harness 计划 | 本计划 | 规则 |
|---|---|---|---|
| 出厂资源目录 | 在 `plugins/core/` 下新增源并登记清单 | K-6 改名为 `kernel/core` | 先落地的一方按当时的路径写。K-6 落地后，Harness 计划里的 `plugins/core/...` 一律读作 `kernel/core/...` |
| 引用索引 | 用 `scripts/check/configuration_usage.py --write` 重生成 | S-3 把算法迁入 `devdesk-domain` | S-3 保留等价的 `--write` 入口，Harness 计划的命令随之更新 |
| 测试夹具 | 向工程目录夹具同步新源；`native_acceptance.py` 以 `fixture-catalog` 运行适配器套件 | T-4、T-6 移除 `fixture-catalog` 与工程目录夹具 | Harness 先落地时，T-4、T-6 把新增的源带进新夹具；本计划先落地时，Harness 改为同步内核夹具目录并使用新的测试引导 |
| 前端文件 | 修改 `App.tsx`、`RoleConversation.tsx` 等七个文件 | P2 重排 `web/src` 并迁出领域界面 | P2 之后这七个文件分属组件套件与软件开发领域界面，Harness 的修改在新位置进行并遵守 import 边界 |
| 工具种类 | 桥与隧道按 `qualified_name` 或 `call_name()` 分派 | N-1 新增领域工具 | 见契约第 8 节。后落地的一方负责把领域工具纳入 `dynamic_tools`、桥的注册表与按名分派 |
| 会话工作目录 | 各 Harness 的 cwd 固定 `/work`，恢复时必须不变 | N-8 文档工作区 | 文档工作区是稳定的 `/work` 挂载，恢复时路径不变。这是 Harness 计划对本计划的约束 |
| 工作区受保护路径 | 向三处硬编码的白名单追加各 Harness 的项目级配置路径，现为 `.git`、`.codex`、`.agents` | M-3 把 `.git` 归为工程扩展，白名单改为按来源登记 | 接口不变。Harness 的条目留在内核并按 provider 登记，`.git` 由工程扩展提供。谁后落地谁合并 |
| 适配器身份 | 新增协议模块进入 `managed_adapter_identity` 的哈希输入 | M-3 可能迁移其中的文件 | M-3 迁移其中任何文件时同步更新该函数的路径。`schemas/rpc.schema.json` 也在输入之列，两份计划对它的修改都会改变全部 provider 的驱动身份，这是既有行为 |
| 全局库 | 其第 3 章：v24 升 v25，带升级命令 | 不改 | 全局库版本只由 Harness 计划决定 |
| RPC Schema | 扩六处 provider 枚举 | 加领域工具的实现方式等 | 后落地的一方合并，并重跑 `schema_contracts` 与 `rpc_contract_inventory` |
| 数据集 | 升级并保留现有数据 | 领域包格式与项目库不兼容 | 本计划 P4 之后既有项目库归档重建；Harness 的升级流程对全局库部分仍然适用 |

本计划提升项目库版本（工作项 M-4），取值在实施时按 [SQL 说明](../../../sql/README.md)的当时值递增。

P0–P2 与 Harness 扩展已合流。全局库沿用 Harness 的 v25 基线与独立升级路径，项目库在 P4 升至 v64。
## 1. 改造前的基线

三者的独立性只在运行期与制品层成立。内核生产代码有两处字面引用软件开发包；领域包协议、内核端口和 Host 的领域 RPC 按首个领域的形状编写；领域 UI 约 96% 的源码在 `web/src`，48 个核心模块被重复编译进领域包；边界没有机器守卫。完整情况见[报告](REPORT.md)。

有两处现状对计划有直接影响：

- 单体模式嵌得很深。`fixture-catalog` 和 `build:fixture` 不只服务于浏览器用例，[check.sh](../../../scripts/check/check.sh) 第 16–37 行里的 6 个 entrypoint 测试也都跑在带工程目录的 Host 上。
- 仓库已有 ZIP 模式的测试基础。[tests/entrypoints/domain_packages.mjs](../../../tests/entrypoints/domain_packages.mjs) 对正式 Host 与正式 Web 运行，[tests/fixtures/domain-packages](../../../tests/fixtures/domain-packages/build.py) 能构建确定性的最小领域包。测试改造以它为基础，而不是从零开始。

## 2. 目标架构

| 归属 | 内容 | 位置 |
|---|---|---|
| 内核 | 配置模型、会话、工作流引擎、权限、存储、对象、证据门禁、处理器运行时、客户端协议，以及这些处理器的工具定义 | `crates/*`、`kernel/core/` |
| 工程扩展模块 | Git、GitHub、测试、代码工作区，以及它们的工具定义 | 工程 crate、`kernel/engineering/` |
| Web Core | 工作台外壳 | `web/src/core/` |
| Web SDK 与组件套件 | 外壳契约；内核概念的通用界面 | `web/src/sdk/`、`web/src/kit/` |
| SDK 制品 | Schema、处理器引导模块、命令行工具、Web 的类型与构建配置 | `@devdesk/domain-sdk` |
| 领域包 | 配置、对象类型、处理器、页面、领域工具 | `plugins/<id>/` |

三个形态决定了计划的形状：

1. **扩展通过同一套接入点。** 工程模块注册自己的处理器、钩子和内核输入；领域包在清单的 `extensions` 里声明依赖。内核按组查找，不认识具体的钩子名。
2. **Web 分两个入口。** 外壳契约很少变化，是领域稳定的目标；配置编辑器和工作流视图随内核演进，与 Web Core 同版本。
3. **领域作者只面对一个包。** `@devdesk/domain-sdk` 同时提供 Schema、命令行工具、处理器类型、Web 类型和构建配置。

## 3. 工作项

规模是相对值，只用于比较各项工作项，不是工期估计：S 最小，M 中等，L 大，XL 需要单独排期。

### WS1 守卫与清理

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| G-1 | 架构检查增加规则：`crates/` 的非测试代码不得出现 `plugins/` 路径和已登记的领域包标识。先以“已知例外清单”运行，清单随清理清空 | G1 | S |
| G-2 | Web 的 import 边界 lint：核心不得引用领域目录，领域不得引用 `web/src`。先以警告运行并列出全部违规 | G2 | M |
| G-3 | 删除两处角色标识兼容逻辑。不兼容决策下没有需要保留的数据 | A1、A2 | S |
| G-4 | 内核测试夹具不再引用领域运行时文件，报告器复制到测试夹具目录 | B1、B3 | S |
| G-5 | 修正文档中处理器的数量与归属表述 | G3、G5 | S |

### WS2 协议核心与版本协商

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| K-1 | 清单格式 2：`domain_protocol`、`requires`；更新 Schema；格式 1 被拒绝并说明原因 | K 节 3 | M |
| K-2 | `/capabilities` 暴露能力目录：处理器、内核输入、扩展组、RPC、worker 运行时 | K 节 4 | S |
| K-3 | 安装期协商：六种检查、五类错误码 | K 节 4 | M |
| K-4 | 领域包的配置包清单在安装时套用 Schema | G4 | S |
| K-5 | 工程钩子移入 `extensions`；core 的 `DomainReader` 端口泛化为 `read`、`invoke_hook`、`core_input`；现有工程钩子改为按组注册。Rust 实现此时留在原 crate | C1、C3、C4、E5 | L |
| K-6 | `plugins/core` 改名为 `kernel/core`；内核处理器的工具定义迁入 `kernel/core/tools/`，工程处理器的迁入 `kernel/engineering/tools/` 并改用 `engineering-` 前缀；更新软件开发包里的引用 | E1、D7 | M |
| K-7 | 版本号：工作区升到 0.6.0，`domain_protocol` 为 2 | — | S |

### WS3 内核泛化

这一组由电商领域的需要直接驱动，多数在[领域设计](DOMAIN-ecommerce-outbound.md)第 11 节的验证矩阵里有对应的元素。

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| N-1 | 工具定义支持 `implementation: "domain"`，带领域命名空间下的名称和处理器；移除 `domain.read`。明确它在 Agent 调用路径上的分类：冻结锁、`dynamic_tools`、按名分派，以及宿主 MCP 桥与 pi 隧道的工具名注册表（见 0.5 节） | K 节 8、0.5 节 | M |
| N-2 | 通用证据门禁：按操作名守护，输入由合同的 `context` 声明，支持 `$completion`；为 `facts` 补 Schema 并与 Rust 类型做一致性测试；软件开发的交付证据改写成通用合同 | D1、D2、D3 | L |
| N-3 | 新增 `query.domain.entities`：按类型分页列出对象，附带工作流摘要 | K 节 9 | M |
| N-4 | 项目接入信息对内核不透明；`domain.project.remove` 对任何领域项目可用 | C5 | M |
| N-5 | 处理器入口改为纯模块，内核提供引导模块；结构化错误传回调用者 | K 节 7 | M |
| N-6 | 内核输入 `domain.entities`；`git_head`、`git_snapshot` 更名为 `engineering.git.*` | C2 | M |
| N-7 | 工作流输入声明 `provided_by`，取代按名字自动填充 | D5 | M |
| N-8 | 验证无仓库项目的 Agent 步骤能否运行。不能则增加通用的文档工作区。它必须是稳定的 `/work` 挂载，会话恢复时 cwd 不变，这是全部 Harness 的既有约束 | 第 6 节 V1、0.5 节 | S 或 M |
| N-9 | 通用平台工具 `entities.create`：Agent 在归属对象下创建声明类型的对象并建立关系。随 P4 落地 | K 节 8 | M |

### WS4 SDK 制品、脚手架与构建独立

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| S-1 | 组装 `@devdesk/domain-sdk`：Schema、处理器引导模块、命令行工具、Web 的模块与类型、构建配置 | K 节 10 | M |
| S-2 | `devdesk-domain` 的 `init`、`check`、`build`、`verify` | K 节 10 | L |
| S-3 | 引用索引算法迁入命令行工具，只保留一份实现；内核的 Python 检查脚本改为调用它；`scripts/check/configuration_usage.py --write` 保留等价入口 | F1、F4 | M |
| S-4 | 软件开发包改为声明式的 `domain.json`；`build.py` 在代码里生成的配置源改为目录文件 | F1 | M |
| S-5 | 打包脚本增加 `sdk` 入口；领域入口改为调用命令行工具 | — | S |
| S-6 | CI 增加独立构建作业：只有 SDK 制品和领域目录 | — | S |

### WS5 Web SDK 与领域 UI 迁出

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| W-1 | `web/src` 分成 `sdk/`、`kit/`、`core/`，边界 lint 转为错误 | W 节 6、G2 | M |
| W-2 | 构建两个入口及类型声明 | W 节 2 | M |
| W-3 | `useDomain()` 的目标能力；统一请求边界；移除方法名特判和投影贡献对领域请求的拦截 | W 节 4、C8、C9 | M |
| W-4 | 插槽组件：数据目录设置、项目操作、项目选择、核心导航项；删除 DOM 探测与 `MutationObserver` | W 节 4、C12、C13 | M |
| W-5 | 清单的 `sdk`、`kit`、`home`；Web Core 的版本校验 | W 节 3、C6、C15 | S |
| W-6 | 设计令牌首批 | W 节 5 | S |
| W-7 | 28 个领域文件迁入领域目录；48 个共享模块归入 SDK 或组件套件；`App` 的双模式删除 | E2、E3、B2 | L |
| W-8 | 领域 UI 自带 `package.json`、Vite、TypeScript、ESLint 配置；清理 `web/` 中的领域配置 | F2 | M |
| W-9 | 核心样式表移出领域选择器；领域样式加前缀 | E3、C11 | M |

### WS6 第二个领域

按[领域设计](DOMAIN-ecommerce-outbound.md)。E-2 到 E-5 是纯内容，可以在 P2 期间并行开始。

| 编号 | 工作项 | 规模 |
|---|---|---|
| E-1 | 用 `devdesk-domain init` 生成骨架，安装、激活、页面冒烟 | S |
| E-2 | 7 种对象类型与关系，设置页的数据录入 | M |
| E-3 | 13 个处理器与对应的工具定义 | M |
| E-4 | 角色、能力、Agent、技能、交付物、规范、权限预设、规范快照 | L |
| E-5 | 三个流程的步骤编排与三个证据合同 | L |
| E-6 | 三个页面 | M |
| E-7 | 自动化契约测试：构建、协商、处理器、流程、页面 | L |
| E-8 | 真实模型验收：一个订单从下单走到签收 | M |
| E-9 | 把实施中发现的抽象缺口回写到契约，或在本文第 7 节登记 | S |

### WS7 测试改造

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| T-1 | 测试引导：正式 Host、正式 Web Core、运行时安装领域 ZIP 的公共步骤 | — | M |
| T-2 | 6 个 entrypoint 测试改为对正式 Host 加夹具领域包运行 | B2 | M |
| T-3 | 34 个浏览器用例按归属拆到 `kernel/` 与 `software-development/` | B2 | L |
| T-4 | 移除 `fixture-catalog` feature、`build:fixture` 与单体工作台夹具；更新 `check.sh` 与 CI。两份工程目录夹具的去留见 T-6 | B2 | M |
| T-6 | 适配器与 Host 集成测试的配置来源。这些测试现在靠 `fixture-catalog` 把工程目录夹具当作出厂资源，`tests/support/defaults.rs` 还从它读默认绑定。改为出厂资源只来自 `kernel/core`，测试需要的工程内容改由夹具领域包提供；`retired-engineering.json` 的去留随 M-4 确定。Harness 计划的 `native_acceptance.py` 现以 `fixture-catalog` 运行，改造后用新的测试引导 | B2、0.5 节 | L |
| T-5 | 最小领域包的夹具构建器改为使用 `devdesk-domain` | — | S |

### WS8 工程扩展模块迁移

这是改动面最大的一组。按关键词粗估，含工程概念的文件在四个 crate 中合计约六万行，这是上界，不是要移动的行数。确切范围由 M-0 给出。

| 编号 | 工作项 | 对应 | 规模 |
|---|---|---|---|
| M-0 | 设计步骤：确定 crate 划分、模块注册接口、工具语义属性、Feature 与 Task 的对象化方案，以及 `tasks.create`、`feature.create`、`query.feature_branches` 的替代。产出一份工程扩展模块的契约文档 | D4、D6 | M |
| M-1 | 平台处理器从常量列表改为模块注册 | D7 | M |
| M-2 | 工具语义改为定义属性，引擎移除工具名字面量 | D4 | L |
| M-3 | 工程的 Rust 代码迁入工程 crate：适配器、应用逻辑、类型、Host 入口。Harness 协议模块与 `jsonl.rs` 不迁；`managed_adapter_identity` 哈希输入里的文件若被迁移，同步更新该函数的路径；工作区受保护路径白名单里的 `.git` 改由工程扩展登记 | C、D 类剩余项、0.5 节 | XL |
| M-4 | Feature、Task 成为软件开发包的对象类型；内核的归属只剩项目和领域对象；移除对应的表并提升项目库版本；通用工具 `entities.create` | D6 | XL |
| M-5 | 软件开发包重发：对象类型、流程、工具引用，分支队列等改为领域页面 | D6、E2 | L |
| M-6 | 守卫收紧：内核 crate 不得命中工程词表。词表由人工维护，以棘轮方式运行 | — | S |

### WS9 文档与发布

| 编号 | 工作项 | 规模 |
|---|---|---|
| D-1 | 每个阶段结束写执行报告：运行的命令、实际结果、未验证的范围 | S |
| D-2 | 实现落地后，两份契约迁入设计文档并按当前实现定稿，成为 SDK 的正式文档 | M |
| D-3 | 更新设计文档：领域包、分层、配置、总览、Web 工作台、RPC、工具参考；更新仓库指南与 README | M |

## 4. 分阶段交付

每个阶段以门禁结束。门禁不过不进入下一阶段。

### P0 守卫与基线

不改行为。工作项：G-1、G-2、G-4、G-5。基线文档与审计清单已随本计划入库。已完成，结果见[执行报告](EXECUTION.md)。

**门禁 0**

- 两条守卫进入 `check.sh` 与 CI。架构检查的已知例外清单恰好覆盖审计项 A1、A2。
- 完整检查通过。

### P1 协议核心

工作项：G-3，WS2 全部，WS3 的 N-1 到 N-8，WS4 的 S-1 到 S-5，W-5，D-1。内核侧的泛化、协商、SDK 制品和命令行工具都在这一阶段落地，软件开发包第一个迁到新格式上。

**门禁 1**

- 软件开发包以格式 2 构建，清单来自 `domain.json`，构建只调用 `devdesk-domain build`。
- 格式 1 的包被拒绝，错误指明包与 Host 各自支持的协议版本。
- 缺处理器、缺扩展组的包分别被拒，错误指明缺失项。
- 软件开发的交付证据经通用证据门禁生效，既有的领域证据用例通过。
- 内核 crate 中领域包标识为零，已知例外清单清空。
- 出厂 Host 上发布的平台工具定义覆盖全部内核处理器。
- N-8 的结论已记录：无仓库项目的 Agent 步骤可直接运行，或已补上文档工作区。
- 完整检查通过。

### P2 Web SDK、UI 迁出与测试改造

工作项：WS5，WS7，S-6，D-1。软件开发 UI 迁到自己的目录，单体模式在这一阶段移除。

**门禁 2**

- Web Core 制品的 import 图不含领域目录。
- 软件开发 UI 从 `plugins/software-development/web` 构建，只依赖 SDK 制品；独立构建作业通过。
- Web Core 源码中没有 DOM 探测和 `MutationObserver` 插槽；边界 lint 为错误级别。
- 单体模式移除：没有 `fixture-catalog`、`build:fixture` 和单体工作台夹具；`cargo test --workspace` 与 `native_acceptance.py` 不再依赖 `fixture-catalog`。
- 全部浏览器用例在“正式 Host、正式 Web Core、安装的 ZIP”上通过，debug 与 release 各一遍。
- 完整检查通过。

### P3 第二个领域

工作项：WS6 全部，D-1。

**门禁 3**

- 电商出库 ZIP 在独立作业中只凭 SDK 制品构建成功。
- 在未安装软件开发包的 Host 上安装并激活，三个页面可用，项目可凭标题创建和移除。
- 13 个处理器的正常分支与错误分支都有测试。
- 三个流程在协议夹具驱动下走完，覆盖人工补充、人工确认、门禁拒绝和返工。
- 反向验证通过：全程不出现仓库接入、测试配置、分支和 PR。
- 真实模型验收单独记录：一个订单从下单走到签收。
- 实施中发现的每个抽象缺口都有结论：已回写契约，或登记到第 7 节。
- 完整检查通过。

### P4 工程扩展模块迁移

工作项：WS8 全部，N-9，D-1。M-0 先行，其产出的契约经确认后再开始 M-1 之后的各项。

**门禁 4**

- 内核 crate 的工程词表命中为零。
- Feature、Task 在内核中没有类型、没有表、没有 RPC。
- 未声明工程扩展组的领域不能使用工程处理器，电商出库仍通过门禁 3。
- 软件开发包重发后通过既有的真实交付验收。
- 完整检查通过。

### P5 收尾

工作项：D-2，D-3。

**门禁 5**

- 设计文档、仓库指南和 README 与实现一致，文档检查通过。
- 发布流水线产出五种制品：Host、Web Core、SDK、软件开发、电商出库。

## 5. 总体验收

计划完成的条件是门禁 1 到 5 全部满足，并且以下六条同时成立：

1. 在 `crates/` 的非测试代码中搜索两个领域包的标识和工程词表，结果为空，由检查保证。
2. `plugins/` 下的任何领域都能在只有 SDK 制品的目录里构建，由 CI 的独立作业保证。
3. 两个领域包的清单都声明依赖，安装期核对有正向和反向的测试。
4. 电商出库不声明任何扩展组即可完整运行；软件开发包声明 `engineering.git/1` 与 `engineering.tests/1`。
5. Web Core 的源码与制品都不包含领域代码，领域 UI 只依赖两个入口。
6. 文档与实现一致。

## 6. 风险与待验证点

| 编号 | 风险或待验证点 | 应对 |
|---|---|---|
| V1 | 无仓库项目的 Agent 步骤可能无法运行。现有领域的 Agent 步骤都运行在已接入仓库的项目上，没有仓库的项目尚未验证过 | N-8 在 P1 内尽早验证。不成立则增加通用的文档工作区，这本身就是一个由第二个领域暴露出来的内核假设 |
| R1 | P4 规模大，且涉及冻结执行的恢复语义 | 排在第二个领域验证之后；M-0 先出契约；用模块注册做切面，不一次性重写 |
| R2 | 测试改造比预想的大：34 个浏览器用例和 6 个 entrypoint 测试依赖单体模式 | T-1 先做公共引导；内核用例改用自建的最小领域包，不再依赖软件开发的配置内容 |
| R3 | 工具定义归属的调整会改动软件开发包里大量引用 | 不写兼容层，一次切换；`devdesk-domain check` 负责找出断开的引用 |
| R4 | 与 Harness 计划并行时的路径和 Schema 冲突 | 按 0.5 节的约定 |
| R5 | 电商领域的真实模型验收依赖模型凭据和 Docker | 与自动化测试分开记录，不阻塞门禁 3 的其余各项 |
| R6 | 组件套件的配置编辑器可能仍带有工程假设，例如要求仓库就绪 | P3 中逐页核对，发现的假设登记为抽象缺口 |
| R7 | 与 Harness 扩展计划并行：十一处交叠，其中测试夹具、工具种类与工作区受保护路径是语义交叠 | 按 0.5 节的规则；先落地的一方不留临时路径，后落地的一方负责同步另一份计划 |

## 7. 未决问题

以下各项在计划里取了默认值，可以在评审时更改。

| 编号 | 问题 | 默认值 |
|---|---|---|
| U1 | 出厂资源目录的名字 | `kernel/core`，工程扩展为 `kernel/engineering` |
| U2 | 工程扩展提供的源的标识前缀 | `engineering-`，内核的保持 `builtin-` |
| U3 | 版本号 | 工作区 0.6.0，`domain_protocol` 2，清单格式 2，Web SDK 主版本 1 |
| U4 | P2 与 P3 的先后 | 先 P2。电商领域的 UI 必须建立在目标 Web SDK 上才有验证意义；它的配置与处理器内容可以在 P2 期间并行编写 |
| U5 | 电商领域的样本数据 | 首版用一组手工构造的仓库、承运商和库存商品。如果你有更贴近真实业务的样例，可以替换 |
| U6 | 电商领域 Agent 的模型绑定 | 首版沿用内核出厂的默认 Model 与 Harness，每个角色一套 |
| U7 | 组件套件是否对外承诺稳定 | 首版只承诺给仓库内的领域使用 |
| U8 | 工程 crate 的划分 | 已确定。拆为 `devdesk-engineering` 与 `devdesk-engineering-adapters` |
| U9 | 与 Harness 扩展计划的落地先后 | **已拍板并合流**：P0–P2 与 `harness-integration` 已在 `main` 完成合流（见[双分支合入执行报告](../arch-harness-merge/EXECUTION.md)），后续在合流基线上继续推进 P3–P5 |
| U10 | “不兼容”是否包括全局库 | 全局库沿用 Harness 的 v25 升级路径。P4 的 v64 项目库启用归档重建 |
| U11 | `WorkflowInstanceView` 归入 `@devdesk/web-kit` 的时机（P3 E-9 登记） | 共享视图已由 `@devdesk/web-kit` 导出，软件开发传入运行与交付回调。电商出库继续使用自己的履约界面 |
| U12 | `rework_policies` 是否支持由证据门禁拒绝直接触发（P3 E-9 登记） | 当前 `workflow_retries.rs` 要求声明 `rework_policies` 的流程必须通过带 `content_checks` 评审报告的 `workflow.rework.preview` 返工；非评审报告触发的返工采用直接 `workflow.step.rework`。若需门禁触发策略返工，后续单独扩展返工来源协议 |
| U13 | `devdesk-domain check` 提前镜像 Host 安装校验（P3 E-9 登记） | 在 `devdesk-domain check` 补齐三项当前仅在 `domain.install` 检查的规则：`contributions.json` `query.*` 需 `projection: true`、`permission_profile` `access` 枚举值、步骤 `harness_permission_ref.policy.tool_refs` 为 Agent `capability.tools` 子集 |

## 8. 实施约束

- 沿用[仓库指南](../../../AGENT.md)的全部约定：保留已有改动、先核对引用再删除、专用测试数据目录、报告写明命令与未验证范围。
- 不写兼容层。遇到“要不要保留旧路径”的选择，一律不保留，把行为变化写进当时的执行报告。
- 改变业务路径时核对冻结历史的读取与恢复。新数据集上的在途执行仍须能恢复。
- 调整 crate 文件后运行文档索引的更新命令。修改行为时同步更新设计与当前文档。
- 每个阶段的执行报告放在本目录，只保留 Markdown。
- 与 Harness 扩展计划交叠的改动按 0.5 节处理。
