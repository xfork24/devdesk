# 执行进度报告

本文件是[改造计划](PLAN.md)实施至今的进度总览，按阶段列出已完成与待做的工作项。每项的详细验收命令与结果见[执行报告](EXECUTION.md)；两份文件的结论对应提交时的工作区。

状态截至 2026-11-29，分支 `arch-independency`，起点 `main@e84e2218`。

## 总览

计划的 61 个工作项中，**39 个已完成并验收提交**，22 个待做。P0 与 P1 两个阶段的门禁已通过；P2 提交了 9 个工作项，测试改造进行中，工作区另有一批未提交的改动（见 P2 一节）。**本轮的范围是做完 P2**；P3、P4、P5 共 20 个工作项暂缓，清单见下文对应各节，本轮不实施。

| 阶段 | 工作项 | 已完成 | 待做 | 门禁 |
|---|---|---|---|---|
| P0 守卫与基线 | G-1、G-2、G-4、G-5 | 4/4 | 0 | 门禁 0 通过 |
| P1 协议核心 | G-3、K-1~K-7、N-1~N-8、S-1~S-5、W-5、D-1 | 21/21 | 0 | 门禁 1 通过 |
| P2 Web SDK、UI 迁出与测试改造 | W-1~W-4、W-6~W-9、T-1~T-6、S-6、D-1 | 9/17 | 8 | 未运行，暂停 |
| P3 第二个领域 | E-1~E-9、D-1 | 0/10 | 10 | 未运行，暂缓 |
| P4 工程扩展模块迁移 | M-0~M-6、N-9、D-1 | 0/8 | 8 | 未运行，暂缓 |
| P5 收尾 | D-2、D-3 | 0/2 | 2 | 未运行，暂缓 |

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

每项各自跑过初步验收（typecheck、lint、三个构建、合同、完整 workspace 测试、Docker/浏览器端到端）。

**P1 阶段门禁**（`check.sh`）：60 个套件 808 通过、0 失败；debug 浏览器 159 通过、release 160 通过；release 夹具 Host 六组合同通过。唯一例外是 `docker pull` 连不上 Docker Hub（与 P0 相同），镜像本地已有，剩余步骤补跑全部通过。

## P2 Web SDK、UI 迁出与测试改造 — 进行中（暂停于 2026-11-29）

P2 的 17 个工作项中 9 个已提交，测试改造与 `App` 双模式删除未完成；门禁 2 未运行。暂停时工作区有一批**未提交、未通过完整验收**的改动，见下面的“进行中”。

### 已完成并提交

| 工作项 | 提交 | 内容 |
|---|---|---|
| W-1 | `de719983` + `8c6c6659` | `web/src` 分成 `sdk/`、`kit/`、`core/`；ESLint 边界错误级 |
| W-2 | `b2090176` | kit 入口输出 `assets/devdesk-kit.mjs`，类型声明覆盖两个入口 |
| W-3 | `a61978ae` | `useDomain()` 具备契约成员（`contribution`、`project`、`route`、`request`、`invoke`、`navigate`）；领域页面与核心页面共用一条请求边界；移除 `query.agent_revision`、`project.open_github` 与投影贡献三处特判。领域包只 import 两个入口，不再重复编译 52 个共享模块（ZIP 299KB → 171KB）。顺带修正 W-1 遗留的两处问题：核心页面构建路径错位、`configuration_query_cache.mjs` 的旧 import |
| W-4 + W-6 | `b46146db` | SDK 插槽组件 `DomainStorageSection`、`DomainProjectActions`、`ProjectSelector`、`CoreLinks`；`DomainLayout` 不再探测领域 DOM，`MutationObserver` 删除。首批 `--devdesk-` 设计令牌（13 个颜色、5 个圆角、4 个字号、9 个间距）写入契约第 5 节 |
| W-7a/W-7d | `6ebc292f` | 28 个只被软件开发使用的文件迁入 `plugins/software-development/web/src/`，按包名 import 两个入口；`KernelConnection` 归入 kit；`web-boundaries.json` 基线清零（0/0） |
| W-8 | `6ebc292f` | 领域 UI 自带 `package.json`、`vite.config.ts`、`tsconfig.json`；SDK 制品新增 `vite.mjs`（`createDomainConfig`）与 `tsconfig.web.json`；`build.py` 自己驱动 Web 构建；`web/` 删除 `vite.software.config.ts` 与 `build:software`。**未做**：SDK 提供的 ESLint 配置尚未接入包的 lint |
| W-9 | `b4807565` | 核心样式表只保留 Web Core 与 kit 渲染的规则（66.7KB → 35KB，按选择器拆分混合规则）；领域选择器全部带 `sd-` 前缀，`domain.json` 以 `ui.style_prefix` 声明，`devdesk-domain check` 拒绝不带前缀的选择器，内核 `Ui` 结构体认识该字段 |
| 文档 | `496976ab`、`22acfeda` | `docs/crates/web-integration.md` 链接更新 |

### 进行中（工作区未提交，接续时从这里开始）

分支 `arch-independency`，HEAD `b4807565`。三组改动都在工作区里，**不要 reset**。

| 组 | 文件 | 状态 |
|---|---|---|
| 内核修正：领域激活时全局作用域的写入看不到包的源 | `crates/adapters/src/domain_packages.rs`、`crates/core/src/configuration_catalog.rs`、`crates/host/src/{workspace,configuration_read,templates}.rs` | 已实现并构建。带 `domain_epoch` 的全局 RPC 先把活动包的源采用进全局目录（与项目同一机制，按代次与目录代次只做一次）；目录视图只在该领域提供这些源时显示副本，引用了被隐藏记录的定义一并隐藏。探针验证：全局新建 Agent、Delivery、Standard 引用包的记录成功；停用后目录只剩 64 条内核记录且不报错；重新激活恢复。**`cargo test --workspace` 的结果：50 个套件 627 通过、1 失败、34 忽略**，在失败处中止，其后的套件没有运行。失败的是 `crates/adapters/tests/workflow_progress.rs` 的 `one_hundred_reads_see_committed_progress_while_sql_writer_holds_uncommitted_update`（第 122 行，100 个并发读应看到已提交的修订 7），单独复跑两次仍失败。被测的存储代码不在本组改动范围内，但没有在 HEAD 上验证过它是否原本就失败。单元测试尚未补 |
| 外壳修正：绑定页面的贡献在挂载前不显示核心回退导航 | `web/src/core/DomainWorkbench.tsx`、`web/src/sdk/workbench-layout.tsx` | 修复“用例在页面挂载前点到核心的‘设置’”的竞态，`settings-concurrency` 在正式制品上通过 |
| 测试改造 T-1/T-3/T-2 | `tests/browser/**`（35 个 spec 移入 `software-development/` 与 `kernel/`，新增 `support/artifacts.ts`、`support/domain.ts`、`software-development/fixtures.ts`）、`tests/entrypoints/template_reset.py`、`tests/entrypoints/http_contract.py` | T-1 引导可用：每个用例启动正式 Host + 正式 Web Core，安装并激活 ZIP；`workbenchCall` 给直接 RPC 补 `domain_epoch`，把 `project.create` 翻译成 `domain.project.create`。**最近一轮全量 112 过 / 48 败（在内核修正之前跑的）**；`template_reset.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`dataset_protocol.py` 已在正式 Host 通过；`http_contract.py` 未通过 |

接续顺序：

1. **收尾内核修正**：先查清 `workflow_progress` 的失败是否与这组改动有关（暂存改动后在 HEAD 上复跑；若原本就失败，它是存储层的既有问题，单独记录），再用 `--no-fail-fast` 跑完整个 workspace；补单元测试（全局命令采用活动源；停用后副本与悬空依赖不出现在目录里）；跑 clippy 与格式检查；提交。
2. **T-3 完成**：用新 Host 复跑 `tests/browser`。上次失败里“配置不存在 / 缺少源修订”一类应随内核修正消失；已知仍需处理的类别：
   - `workbench.spec.ts` 4 例：打开 GitHub 项目的流程改为 `domain.project.create`，用例仍拦截 `project.open_github`，且期望的错误文案是旧的；`ProjectSelector` 列出全部领域项目（含未接入仓库的）。
   - `settings-interactions` “清理项目后旧链接返回可用工作台”：带已删除项目 ID 的 URL 没有被清理，属于产品行为差异。
   - `kernel/kernel-connection.spec.ts` 3 例：按 Web Core 外壳重写（“设置”是核心页 `view=settings`，没有 `tab` 参数）。
   - URL 字面量缺 `view=`（`feature-human-confirmation`）；`project_required`、`默认配置已准备好` 提示、`Skill 修订不存在`、`流程已发布`、`workflow-read-isolation` 与 `workspace-refresh` 的事件刷新类用例待逐个核对。
   - 判定原则：用例假设只对单体成立就改用例；正式制品上的真实缺陷就改产品并记录。
   - 随 spec 移动断开的 6 处文档链接（`check-docs.py` 报出：`web-integration.md`、`http-and-security.md`、`workflow-changes.md`）在 T-3 提交前修正。
3. **W-7c**：`plugins/software-development/web/src/App.tsx` 删除单体分支（`domain` 必填；去掉自己的项目选择器、`WorkbenchLayout`、`project.open_github`、认证与数据集屏幕、独立 `EventSource`）；`/capabilities`、`/shutdown` 这类生命周期请求经上下文由核心提供，页面不再直接 `fetch`；SDK 提供 ESLint 配置（import 边界、入口形态、禁止 `location`/`fetch`）并接入 `check-style.sh`。领域仍直接读写 `location` 管理 URL 参数，契约 W5 的“只经 `route`”尚未实现，若本轮不做须登记到 PLAN 第 7 节。
4. **T-4**：删除 `tests/fixtures/workbench/*`、`build:fixture`，`check.sh` 与 `e2e.yml` 改为构建正式 Host（debug 与 release）+ 正式 Web Core + ZIP；浏览器套件 debug、release 各跑一遍。
5. **T-2/T-5/T-6**：`http_contract.py` 在激活夹具包时需要 worker（测试的 PATH 里是假的 `docker`，报 `domain_worker_failed`）；`runtime_preparation.py` 改到正式 Host；移除 `fixture-catalog` feature（`crates/adapters/build.rs`、两个 `Cargo.toml`、`crates/adapters/src/tests.rs` 的报告器、`check.sh`、`e2e.yml`、`native_acceptance.py`、`AGENT.md`、`tests/README.md`）；Rust 测试需要的工程内容改由夹具领域包提供（`tests/support/defaults.rs`）；最小领域包夹具构建器改用 `devdesk-domain`。
6. **S-6**：确认 `.github/workflows/domain-release.yml` 的独立构建作业在包自带 Vite 配置后仍能构建。
7. **文档（D-1）**：`EXECUTION.md` 补 P2 一节（每个工作项的验收命令与结果、发现：全局作用域采用、回退导航闪烁、链式类名正则漏判、模板索引路径）；`CONTRACT-web-sdk.md` 回写（上下文成员、插槽、`style_prefix`、生命周期辅助）；`AGENT.md`、`README`、`tests/README.md` 的命令同步。
8. **门禁 2**：完整 `check.sh`，逐条核对六条标准，更新本文件与 `EXECUTION.md`。

**门禁 2 要求**：Web Core 产物 import 图不含领域目录；领域 UI 只依赖 SDK 制品；无 DOM 探测与 `MutationObserver`；单体模式移除；浏览器用例在正式制品上 debug 与 release 各通过一遍；完整检查通过。

### 执行报告记录的教训

- 机械批量改写 import 经历四轮才收敛：按文件名（含扩展名）建立旧→新映射，逐条重写后统一剥离扩展名。迁移领域文件时改用“按原相对含义”的逐文件改写后一次通过。
- 改样式选择器要用真正的 CSS 解析器：正则切分丢过 `}`，类选择器正则漏过链式类（`.a.b` 只认第一个）。
- 每条 shell 命令都以 `cd <worktree>` 开头：有一次漏掉，提交和一处编辑落到了主仓库（已回退，主仓库干净）。

## P3 第二个领域 — 暂缓

按 2026-11-28 的决定，本轮只做 P2。P3、P4、P5 三个阶段**暂缓，本轮不实施**；下面保留各自的完整清单与前置条件，供 P2 门禁通过后直接接续。

10 个工作项（E-1~E-9、D-1）：按[电商出库领域设计](DOMAIN-ecommerce-outbound.md)用 `devdesk-domain init` 创建第二个领域包，7 种对象类型、13 个处理器、3 个流程、3 个页面，验证内核抽象的完备性。`devdesk-domain` CLI 和 SDK 制品（P1 S-1~S-5）已就绪。

| 工作项 | 内容 | 规模 | 备注 |
|---|---|---|---|
| E-1 | 用 `devdesk-domain init` 生成骨架，安装、激活、页面冒烟 | S | 起步项，先于其余各项 |
| E-2 | 7 种对象类型与关系，设置页的数据录入 | M | 纯内容，可提前编写 |
| E-3 | 13 个处理器与对应的工具定义 | M | 纯内容，可提前编写 |
| E-4 | 角色、能力、Agent、技能、交付物、规范、权限预设、规范快照 | L | 纯内容，可提前编写 |
| E-5 | 三个流程的步骤编排与三个证据合同 | L | 纯内容，可提前编写 |
| E-6 | 三个页面 | M | 页面建立在 P2 的目标 Web SDK 上，所以 P3 排在 P2 之后 |
| E-7 | 自动化契约测试：构建、协商、处理器、流程、页面 | L | — |
| E-8 | 真实模型验收：一个订单从下单走到签收 | M | 依赖模型凭据与 Docker；单独记录，不阻塞门禁 3 的其余各项 |
| E-9 | 把实施中发现的抽象缺口回写到契约，或在 PLAN 第 7 节登记 | S | 逐页核对组件套件是否带有工程假设 |
| D-1 | P3 执行报告 | S | — |

## P4 工程扩展模块迁移 — 暂缓

8 个工作项（M-0~M-6、N-9）：把工程扩展（`tests.*`、`git.*`、`workspace.*` 处理器）从内核 crate 迁到独立扩展模块，Feature、Task 从内核类型变为软件开发包的对象类型，新增通用平台工具 `entities.create`。

| 工作项 | 内容 | 规模 | 备注 |
|---|---|---|---|
| M-0 | 设计步骤：crate 划分、模块注册接口、工具语义属性、Feature 与 Task 的对象化方案、`tasks.create`/`feature.create`/`query.feature_branches` 的替代；产出工程扩展模块的契约文档 | M | **必须先行**，契约经确认后才开始 M-1 之后的各项 |
| M-1 | 平台处理器从常量列表改为模块注册 | M | — |
| M-2 | 工具语义改为定义属性，引擎移除工具名字面量 | L | — |
| M-3 | 工程的 Rust 代码迁入工程 crate；Harness 协议模块与 `jsonl.rs` 不迁；同步 `managed_adapter_identity` 的哈希输入；`.git` 改由工程扩展登记 | XL | 与 Harness 计划有三处语义交叠，按 PLAN 0.5 节 |
| M-4 | Feature、Task 成为软件开发包的对象类型；移除对应的表并提升项目库版本；通用工具 `entities.create`（N-9） | XL | 改动冻结执行的恢复语义，须核对在途执行仍能恢复 |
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
| `b0b249c9` | P0 | 门禁 0 |
| `ec2221a6`~`a335547f` | P0 | G-4、G-1、G-2、G-5 |
| `a338bfe0` | P1 | G-3 |
| `2d4d54ca` | P1 | N-8 |
| `7778ac9a` | P1 | K-5 |
| `3dcf5e3f` | P1 | K-1~K-3 |
| `dd90f4ab` | P1 | K-4 |
| `5cc4a703` | P1 | W-5 |
| `f8d4a8f0` | P1 | N-6 第一部分 |
| `ea7fbd35` | P1 | N-3 + N-6 第二部分 |
| `d98707a8` | P1 | N-5 |
| `daebdb7c` | P1 | N-1 |
| `bd2e40d4` | P1 | N-7 |
| `97fcceaa` | P1 | N-4 |
| `efe9d88f` | P1 | K-7（0.6.0） |
| `20f2a9bf` | P1 | N-2 |
| `ab0b839e` | P1 | K-6a |
| `68ec9041` | P1 | K-6b |
| `057b655a` | P1 | WS4（S-1~S-5） |
| `753e4b6f` | — | 合并 main（双语 README 0.6.0） |
| `de719983` | P2 | W-1 |
| `8c6c6659` | P2 | W-1 基线记录 |
| `b2090176` | P2 | W-2 |
| `496976ab`、`22acfeda` | P2 | 文档链接 |
| `01ff6c2d` | P2 | 执行报告 |
| `a61978ae` | P2 | W-3 |
| `b46146db` | P2 | W-4、W-6 |
| `6ebc292f` | P2 | W-7a、W-7d、W-8 |
| `b4807565` | P2 | W-9 |
| `9c4f1bd7`、`302f2303`、`34f31ec5` | P1 | 门禁结果与状态 |
