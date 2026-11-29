# 执行进度报告

本文件是[改造计划](PLAN.md)实施至今的进度总览，按阶段列出已完成与待做的工作项。每项的详细验收命令与结果见[执行报告](EXECUTION.md)；两份文件的结论对应提交时的工作区。

状态截至 2026-11-29，分支 `main`（合流基线 `96284da4`，详见[双分支合入执行报告](../arch-harness-merge/EXECUTION.md)）。

## 总览

按各阶段逐项清点，计划共 64 个工作项，**53 个已完成（P0、P1、P2、P3 全部完成，门禁 0–3 均已通过；E-8 真实模型验收因无模型凭据单独标记未运行，按计划 R5 不阻塞门禁 3）**，11 个待做（P4 M-0 契约已起草待确认，M-1~M-6/N-9/D-1 与 P5 待实施）。

| 阶段 | 工作项 | 已完成 | 待做 | 门禁 |
|---|---|---|---|---|
| P0 守卫与基线 | G-1、G-2、G-4、G-5 | 4/4 | 0 | 门禁 0 通过 |
| P1 协议核心 | G-3、K-1~K-7、N-1~N-8、S-1~S-5、W-5、D-1 | 23/23 | 0 | 门禁 1 通过 |
| P2 Web SDK、UI 迁出与测试改造 | W-1~W-4、W-6~W-9、T-1~T-6、S-6、D-1 | 16/16 | 0 | 门禁 2 通过 |
| P3 第二个领域 | E-1~E-9、D-1 | 10/10（E-8 无模型凭据单列未运行） | 0 | 门禁 3 通过 |
| P4 工程扩展模块迁移 | M-0~M-6、N-9、D-1 | 0/9（M-0 契约草案待确认） | 9 | 待确认启动 |
| P5 收尾 | D-2、D-3 | 0/2 | 2 | 待 P4 完成 |

## P0 守卫与基线 — 已完成

| 工作项 | 提交 | 内容 |
|---|---|---|
| G-4 | `ec2221a6` | 内核测试执行器改用 `tests/fixtures/reporters/` 的冻结报告器 |
| G-1 | `116dd939` | `check-architecture.py` 增加内核与领域包的边界守卫 |
| G-2 | `6fee45bc` | `check-web-boundaries.mjs` 对照基线检查 Web import 边界 |
| G-5 | `a335547f` | 平台处理器数量修订与文档对齐 |

门禁 0 通过。完整检查通过，唯一例外是 `prepare_browser_runtime.py` 的 Docker Hub 拉取（网络限制，镜像本地已有，剩余步骤补跑通过）。

## P1 协议核心 — 已完成

| 工作项 | 提交 | 内容 |
|---|---|---|
| G-3 | `a338bfe0` | 移除 core 对六个单体时代角色标识的归档逻辑；架构检查例外清空 |
| N-8 | `2d4d54ca` | 验证结论：无仓库项目的 Agent 步骤可直接运行 |
| K-5 | `7778ac9a` | 工程钩子移入 `extensions`，按内核登记的扩展组绑定 |
| K-1~K-3 | `3dcf5e3f` | 清单格式 2：`domain_protocol`、`requires`；能力目录；安装期协商 |
| K-4 | `dd90f4ab` | 领域包的配置包清单在安装时套用出厂 Schema |
| W-5 | `5cc4a703` | 呈现目标 `sdk`/`kit`/`home`；Web Core 版本校验 |
| N-6 第一部分 | `f8d4a8f0` | 内核输入更名为 `engineering.git.head`/`engineering.git.snapshot` |
| N-3 + N-6 第二部分 | `ea7fbd35` | `query.domain.entities` 对象列举；内核输入 `domain.entities` |
| N-5 | `d98707a8` | 处理器入口改为纯模块 + 内核引导模块；结构化错误传回 |
| N-1 | `daebdb7c` | 领域工具一等化（`implementation: "domain"`）；移除 `domain.read` |
| N-7 | `bd2e40d4` | 工作流输入声明 `provided_by`（扩展组提供） |
| N-4 | `97fcceaa` | 项目接入信息对内核不透明；`domain.project.remove` 通用化；工程库 v63 |
| K-7 | `efe9d88f` | 版本 0.6.0；兼容矩阵更新 |
| N-2 | `20f2a9bf` | 通用证据门禁：按操作名守护、合同声明 context、完成前询问验证器 |
| K-6a | `ab0b839e` | `plugins/core` 改名为 `kernel/core` |
| K-6b | `68ec9041` | 工具定义随提供者发布：`kernel/core/tools` 43 个 + `kernel/engineering/tools` 8 个 |
| S-1~S-5 | `057b655a` | SDK 制品 `sdk/domain/`、`devdesk-domain` CLI（init/check/build/verify）、声明式软件包、CI 独立构建作业 |
| D-1 | `9c4f1bd7`、`34f31ec5`、`302f2303` | P1 执行报告与门禁 1 结论 |

**P1 阶段门禁**（`check.sh`）：60 个套件 808 通过、0 失败；debug 浏览器 159 通过、release 160 通过；release 夹具 Host 六组合同通过。唯一例外是 `docker pull` 连不上 Docker Hub（与 P0 相同），镜像本地已有，剩余步骤补跑全部通过。

## P2 Web SDK、UI 迁出与测试改造 — 已完成

P2 的全部 16 个工作项已完成、验收并提交，门禁 2 六条标准逐项核对通过。

| 工作项 | 提交 | 内容 |
|---|---|---|
| W-1 | `de719983`、`8c6c6659` | `web/src` 分成 `sdk/`、`kit/`、`core/`；ESLint 边界错误级 |
| W-2 | `b2090176` | kit 入口输出 `assets/devdesk-kit.mjs`，类型声明覆盖 `@devdesk/web-sdk` 与 `@devdesk/web-kit` |
| W-3 | `a61978ae`、`cf20ca93` | `useDomain()` 具备全部契约成员（含 `shutdown`）；统一请求边界；移除 `query.agent_revision`、`project.open_github` 与投影贡献三处特判；领域包不再重复编译 52 个共享模块（ZIP 299KB → 171KB） |
| W-4 + W-6 | `b46146db` | SDK 插槽组件 `DomainStorageSection`、`DomainProjectActions`、`ProjectSelector`、`CoreLinks`；移除 DOM 探测与 `MutationObserver`；首批 `--devdesk-` 设计令牌写入核心样式表与契约第 5 节 |
| W-7 | `6ebc292f`、`cf20ca93` | 28 个软件开发专有文件迁入 `plugins/software-development/web/src/`；`web-boundaries.json` 清零（0/0）；删除 `App.tsx` 单体模式分支与直接 `fetch`/`EventSource`/`location` 调用，全面遵守契约 W1/W2/W5 |
| W-8 | `6ebc292f`、`cf20ca93` | 领域 UI 自带 `package.json`、`vite.config.ts`、`tsconfig.json`、`eslint.config.js`；SDK 提供 `vite.mjs`、`eslint.mjs`、`tsconfig.web.json` 与 `.d.ts`（接入 `package.sh sdk` 与 `check-style.sh`）；清理 `web/` 下的领域构建配置 |
| W-9 | `b4807565` | 核心样式表移出领域专有选择器（66.7KB → 35KB）；软件开发样式统一带 `sd-` 前缀并在 `domain.json` 声明 `ui.style_prefix`；`devdesk-domain check` 校验前缀 |
| 内核与外壳修正 | `5beb0a08`、`2891371f`、`84449d80` | 全局目录变更 RPC 延迟采用活动领域源并在停用后过滤隐藏副本；挂载前隐藏外壳回退导航；修复 `configuration.change.preview` 摘要对齐、`observeConfigurationResponse` 初始加载失效、`WorkflowManager` 反馈竞态、`AgentCatalog` 异步选行覆写草稿、`popstate` 前进历史、`DomainToolDefinition` Schema 与全局讨论跨项目经验可见性 |
| T-1 + T-2 + T-3 + T-5 | `2891371f` | 35 个浏览器用例（160 条）按归属拆入 `tests/browser/kernel/` 与 `tests/browser/software-development/`，全面运行在正式 Host + 正式 Web Core + 安装 ZIP 上；6 组 entrypoint 合同测试迁移到正式 Host；`tests/fixtures/domain-packages/build.py` 改由 `devdesk-domain build` 驱动 |
| S-6 | `2891371f` | `.github/workflows/domain-release.yml` 独立构建作业覆盖完整领域包与领域 UI；本地隔离目录演练（仅 SDK 制品 + `plugins/software-development`）产出 120 文件、176,403 字节 ZIP，与仓内构建逐字节一致 |
| T-4 + T-6 | `cf20ca93`、`c707d173` | 删除 `fixture-catalog` feature、`tests/fixtures/configuration/engineering-catalog.json`、`tests/fixtures/workbench/*` 与 `build:fixture`；`retired-engineering.json` 自包含保留待 M-4 处理；Rust 适配器与 Host 集成测试改由夹具领域包提供工程内容；`check.sh`、`e2e.yml`、`native_acceptance.py`、指南文档全面切到正式制品 |
| D-1 | 本次提交 | 回写 `CONTRACT-web-sdk.md`、`EXECUTION.md`、`PROGRESS.md`、`PLAN.md`，记录门禁 2 完整验收结果与偏差 |

**P2 阶段门禁（门禁 2）通过**：
- 边界与守卫：`check-web-boundaries.mjs`（`0 / 0`）、`check-architecture.sh`、`check-defaults.sh`、`check-permissions.sh`、`check-docs.py`、`rpc_contract_inventory.py`（308 条合同）、`check-style.sh`（含软件开发包 SDK ESLint 与 tsc）全部通过；`web/src/` 无 `MutationObserver`；仓内无 `fixture-catalog` / `build:fixture` / `engineering-catalog.json` 残留。
- 单元测试：Node 单元测试 5 组 26/26 通过；Python live 单元测试 86/86 通过；`cargo test --workspace --locked` 60 个套件 810 通过、0 失败、39 忽略（其中 `tool_integrations` 首轮并发压测偶发一次 SQLite `storage_busy`，单套件重跑 37/37 稳定通过，详见[执行报告](EXECUTION.md)）。
- 正式制品合同与端到端：debug 与 release 正式 Host 的 6 组 entrypoint 合同（共 12 组，含 release `--standalone`）全部通过；`domain_packages.mjs` 在 release 正式制品上退出码 0；浏览器全量 35 个 spec（160 例）在正式 Host + 正式 Web Core + 安装 ZIP 上 debug 轮 **160/160 通过**、release 轮 **160/160 通过**。
- 独立构建演练：在仅含解压 `devdesk-domain-sdk-0.6.0.tar.gz` 与 `plugins/software-development` 的 `/tmp` 隔离目录中，`eslint`、`tsc`、`build.py` 全部通过，产出 ZIP 逐字节一致（176,403 字节）。

## P3 第二个领域 — 已完成

P3 的 10 个工作项已全部收口（其中 E-8 真实模型验收按计划 R5 单独记录未运行，不阻塞门禁 3），门禁 3 全部自动化验收项通过。

| 工作项 | 状态 | 内容 |
|---|---|---|
| E-1 | 完成 | `devdesk-domain init ecommerce-outbound plugins/ecommerce-outbound` 生成声明式格式 2 骨架，零 `requires.extensions`，零 `project_connection` |
| E-2 | 完成 | `entity-types/outbound.json` 定义 7 种对象类型（`order`/`sales-order`/`shipment`/`delivery-receipt`/`warehouse`/`carrier`/`stock-item`）、基数关系与 3 条工作流交付绑定 |
| E-3 | 完成 | `runtime/worker.mjs` 实现 13 个零依赖纯函数处理器与 3 个证据门禁验证器，`catalog/tools/` 发布 10 个 `implementation: "domain"` 工具定义；`tests/entrypoints/ecommerce_outbound_handlers.mjs` 覆盖 13 处理器全部正常与错误分支（5/5 通过） |
| E-4 | 完成 | `catalog/` 完整声明 6 角色 + 职责正文、7 技能 + 正文、19 规范与 19 交付物、3 权限预设（`permission-read`/`permission-order-review`/`permission-draft`）、6 能力与 6 Agent（零 `engineering-tool-*`）、1 规范快照与 `defaults.json`/`usage-index.json`，合计 80 个源定义 |
| E-5 | 完成 | 3 个工作流（`workflow-order-placement:1`、`workflow-warehouse-operations:1`、`workflow-logistics-delivery:1`）与 3 个通用证据合同（`order-acceptance`/`warehouse-handover`/`logistics-delivery`），涵盖人工补充、人工确认、条件步骤 `exception-review` 与门禁放行 |
| E-6 | 完成 | 3 个页面（`OrdersQueue`、`FulfillmentWorkbench`、`OutboundSettings`）与 `eo-` 前缀样式表，严格遵守 `@devdesk/web-sdk` + `@devdesk/web-kit` 边界（`check-web-boundaries.mjs` 0/0，ESLint 0 警告，tsc 0 错误） |
| E-7 | 完成 | `crates/adapters/tests/ecommerce_outbound.rs`（安装与能力协商拒绝、三流程端到端含 `needs_input`、Agent 调用领域工具、人工确认、短拣/异常门禁拒绝、返工恢复、条件步骤 `skipped` 与反向验证）+ `tests/browser/ecommerce-outbound/outbound.spec.ts`（正式 Host + Web Core + 仅装电商 ZIP 三页面与反向验证）；接入 `package.sh`、`check-defaults.py`、`check-style.sh`、`check.sh`、`e2e.yml`、`web.yml`、`domain-release.yml` |
| E-8 | 未运行（单列） | 真实模型验收需商业模型凭据与 Docker 实弹，本环境无模型凭据，按 PLAN R5 单独记录于[执行报告](EXECUTION.md)未验证范围 |
| E-9 | 完成 | 修复内核两处条件步骤合法 `skipped` 阻塞证据门禁的真实缺陷（`platform_delivery.rs` 与 `workflow_controls.rs`）；将三项待演进缺口回写至 `CONTRACT-kernel-sdk.md`、`CONTRACT-web-sdk.md` 与 `PLAN.md` §7（U11–U13） |
| D-1 | 完成 | 回写 `DOMAIN-ecommerce-outbound.md`、`EXECUTION.md`、`PROGRESS.md`、`PLAN.md` |

## P4 工程扩展模块迁移 — M-0 契约待确认

9 个工作项（M-0~M-6、N-9、D-1）：把工程扩展（`tests.*`、`git.*`、`workspace.*` 处理器）从内核 crate 迁到独立扩展模块，Feature、Task 从内核类型变为软件开发包的对象类型，新增通用平台工具 `entities.create`。

| 工作项 | 内容 | 规模 | 备注 |
|---|---|---|---|
| M-0 | 设计步骤：crate 划分、模块注册接口、工具语义属性、Feature 与 Task 的对象化方案、`tasks.create`/`feature.create`/`query.feature_branches` 的替代；产出工程扩展模块的契约文档 | M | **必须先行**，契约经确认后才开始 M-1 之后的各项 |
| M-1 | 平台处理器从常量列表改为模块注册 | M | — |
| M-2 | 工具语义改为定义属性，引擎移除工具名字面量 | L | — |
| M-3 | 工程的 Rust 代码迁入工程 crate；Harness 协议模块与 `jsonl.rs` 不迁；同步 `managed_adapter_identity` 的哈希输入；`.git` 改由工程扩展登记 | XL | 与 Harness 计划有三处语义交叠，按 PLAN 0.5 节 |
| M-4 | Feature、Task 成为软件开发包的对象类型；移除对应的表并提升项目库版本 | XL | 改动冻结执行的恢复语义，须核对在途执行仍能恢复 |
| N-9 | 通用平台工具 `entities.create`：Agent 在归属对象下创建声明类型的对象并建立关系 | M | 随 M-4 一起落地 |
| M-5 | 软件开发包重发：对象类型、流程、工具引用，分支队列等改为领域页面 | L | 在 M-4 之后 |
| M-6 | 守卫收紧：内核 crate 不得命中工程词表，词表人工维护、棘轮运行 | S | 收尾项 |
| D-1 | P4 执行报告 | S | — |

## P5 收尾 — 暂缓

2 个工作项（D-2、D-3）：设计文档与实现一致；发布流水线产出五种制品。

| 工作项 | 内容 | 规模 |
|---|---|---|
| D-2 | 两份契约从计划目录迁入设计文档，成为 SDK 的正式文档 | M |
| D-3 | 更新设计文档（领域包、分层、配置、总览、Web 工作台、RPC、工具参考）与仓库指南、README | M |

P5 只在 P3、P4 完成后才有意义：契约的最终形态取决于 M-0 的产出与 E-9 登记的缺口。

## 关键提交索引

| 提交 | 阶段 | 工作项 |
|---|---|---|
| `ec2221a6`~`a335547f` | P0 | G-4、G-1、G-2、G-5 |
| `b0b249c9` | P0 | 门禁 0 |
| `a338bfe0`~`057b655a` | P1 | G-3、N-8、K-5、K-1~K-4、W-5、N-6、N-3、N-5、N-1、N-7、N-4、K-7、N-2、K-6、S-1~S-5 |
| `753e4b6f` | — | 合并 main（双语 README 0.6.0） |
| `9c4f1bd7`、`34f31ec5`、`302f2303` | P1 | 门禁 1 结论与状态 |
| `de719983`、`8c6c6659` | P2 | W-1 |
| `b2090176` | P2 | W-2 |
| `496976ab`、`22acfeda`、`01ff6c2d` | P2 | 文档链接与 W-1/W-2 执行记录 |
| `a61978ae` | P2 | W-3 |
| `b46146db` | P2 | W-4、W-6 |
| `6ebc292f` | P2 | W-7a/d、W-8 |
| `b4807565` | P2 | W-9 |
| `5beb0a08` | P2 | 全局目录采用活动领域源、隐藏挂载前外壳回退导航 |
| `cf20ca93` | P2 | W-7c、W-8（SDK ESLint + `.d.ts` 打包）、T-4（清理前端夹具）、跨领域同步隔离 |
| `2891371f` | P2 | T-1、T-2、T-3、T-5、S-6 及暴露的内核/Web 缺陷修复 |
| `c707d173` | P2 | T-6、T-4（移除 `fixture-catalog` 与 `engineering-catalog.json`，切换 `check.sh`/CI 至正式制品） |
| `84449d80` | P2 | 修复 `AgentCatalog` 异步选行覆写用户草稿竞态 |
