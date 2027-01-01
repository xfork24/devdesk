# Repository Guidelines

## 开始工作

- 先运行 `git status --short`，保留已有改动。删除或重构代码前，优先用 `rg` 核对入口、引用和装载路径。
- 当前行为以源码、JSON Schema、SQLite 基线和发布 manifest 为准。使用专用测试数据目录；凭据、实际运行数据、日志和本地 `review/` 留在版本库外。
- 文档入口按职责分布在八个目录，[文档首页](docs/README.md)按任务给出阅读顺序。设计依据写在 `docs/design/`，操作步骤写在 `docs/runtime/`、`docs/onboard/` 或 `docs/sdk/`，同一件事只在一处写全：
  - [系统架构设计](docs/design/README.md)（`docs/design/`）：架构分层、领域服务与运行时架构、配置、工作流、Agent 运行时、数据存储与恢复、安全、开发 Host 运行指南与协议参考。
  - [领域服务运行时手册](docs/runtime/README.md)（`docs/runtime/`）：生产集群的部署、预检与发布、能力绑定、业务事务、恢复和日常运维。
  - [Rust Crates 手册](docs/crates/README.md)（`docs/crates/`）：七个 workspace crate 的实现导读、跨 crate 调用链、测试与 Rust 规范。
  - [领域插件上手指南](docs/onboard/README.md)（`docs/onboard/`）：从初始化到构建、调试、发布的领域开发实战，含[领域包复用 L0/L1 平台能力开发标准](docs/onboard/l0-l1-reuse-standard.md)。
  - [内核目录与权限资产](docs/kernel/README.md)（`docs/kernel/`）：`kernel/core`、`kernel/engineering` 与 `permissions/backends/`。
  - [领域开发 SDK](docs/sdk/README.md)（`docs/sdk/`）：`@devdesk/domain-sdk`、内核 SDK 契约、CLI、Worker 运行时与前端构建工具链。
  - [内置领域插件](docs/plugins/README.md)（`docs/plugins/`）：`software-development`、`pile-driving-report` 与 `domain-onboarding`。
  - [Web 工作台与前端套件](docs/web/README.md)（`docs/web/`）：`web/src/{core,sdk,kit}`、构建打包、边界守卫与前端规范。
  - 历史计划、合同与性能记录归档在 [docs/plans/](docs/plans/README.md) 和 [docs/benchmarks/](docs/benchmarks/README.md)。

## 仓库目录与边界

| 位置 | 职责 |
|---|---|
| `crates/domain` | 纯业务类型、源合同、DAG、时间/失败语义与有界校验（`#![forbid(unsafe_code)]`，无 I/O、无时钟、无环境访问） |
| `crates/spi` | 领域和扩展登记、能力协商、RPC 清单与资源并发契约，供内核和宿主扩展共享 |
| `crates/core` | 配置编译、命令、查询、会话、调度、OCC 并发与领域/扩展注册表（`#![forbid(unsafe_code)]`），以及开发 Host 与生产集群共用的领域服务内核（`service_runtime`、`service_binding`、`service_transactions`）；通过 `ports.rs` 访问外部能力，裁定并提交权威终态 |
| `crates/engineering` | 工程扩展组（`engineering.git/1`、`engineering.tests/1`）的描述符、平台处理器语义与 `.git` 保护路径声明，以及仓库、交付和测试的编排与恢复；外部能力经端口访问；`build.rs` 编译嵌入 `kernel/engineering` |
| `crates/adapters` | SQLite 存储与分层归档、产物封存、Docker、七种 Harness 协议、凭据、权限后端、外部集成、经验投影及领域包运行端；`build.rs` 编译嵌入 `kernel/core` 与 `kernel/core-workspace` |
| `crates/engineering-adapters` | 工程扩展实现：`CliGit`、`CommandTests`（生产执行器位于 `src/execution/command_tests.rs`）、`GitHubPullRequests`、`CoreInputProvider`/`WorkspaceViewProvider` 及 `execution_adapters(root)` 装配入口 |
| `crates/host` | 唯一二进制 `devdesk-host`（`#![forbid(unsafe_code)]`）：44 条 HTTP/SSE 路由（40 个路径，含领域服务事件、领域服务 REST 绑定 `/v1/...`、材料分块上传与取回）、认证、项目作用域、领域代次、后台 9 阶段调度、CLI 子命令与端口装配。`src/cluster/` 是生产集群，由 `--role control`、`runtime`、`adapter`、`preflight`、`migrate`、`import-rsi` 进入 |
| `web/src/core/` | Web Core 入口、登录/初始化、`/domain-events` 与代次同步、空领域工作台、领域管理及动态领域模块装载 |
| `web/src/sdk/` | 浏览器运行时 `@devdesk/web-sdk`（编译至 `/assets/devdesk-ui.mjs`，`sdk: 1`）：React 共享实例、`DomainContext`、布局槽位、统一请求与 `QueryCache`；禁止依赖 `kit/` 和 `core/` |
| `web/src/kit/` | 可复用工作台组件库 `@devdesk/web-kit`（编译至 `/assets/devdesk-kit.mjs`，`kit: "0.6"`）：配置、工作流、角色讨论、运行设置、权限、集成与阅读器；禁止依赖 `core/` |
| `kernel/core` | 随 Host 编译内嵌的核心目录（`core-v30`，15 类共 541 条源定义，包含默认配置、平台助手、空领域管理员、Agent 自我改进、问题诊断、13 模型、7 Harness、1 Sandbox、16 Provider、5 Catalog、4 权限预设、93 工具） |
| `kernel/engineering` | 随 Host 编译内嵌、按需门控的工程扩展工具目录（`engineering-v4`，13 条平台工具和带 Rust 的沙箱），仅向声明对应扩展组的领域包开放 |
| `permissions/` | 9 个固定执行后端清单与 13 个不可变 SHA-256 资产（Docker seccomp/AppArmor、各 Harness 策略脚本），编译嵌入 Host |
| `plugins/software-development` | 软件开发领域包（默认 Standard 与 Feature v31，Task v25，14 个处理器，7 项内部研发服务，3 个 Web 贡献；版本以 `domain.json` 为准），声明 `engineering.git/1`、`engineering.tests/1` 与 `domain.entity.purge` |
| `plugins/domain-onboarding` | 领域接入包（默认 Standard v27，流程 v21；版本以 `domain.json` 为准），声明 `engineering.git/1`，接入主管和六个专业岗位共用四阶段主流程。新建和扩展复用同一入口，旧修订保持可查。H1、研发授权、H2、H3 和首单交接凭证须分别核实 |
| `scripts/domain/` | 生产集群的运维脚本与部署模板：健康与暂停、配置比较、证据同步、恢复清单、数据库交接、Agent 执行端示例 |
| `scripts/release/domains.json` | 领域发行清单，默认构建本仓两包。显式构建独立日报时，其仓库根目录配置在 `path` 字段（可用 `DEVDESK_REPORT_SOURCE` 覆盖），构建时从仓库 HEAD 读取版本与提交并记录内容摘要 |
| `sdk/domain` | 领域开发 SDK（`@devdesk/domain-sdk` `0.6.0`）：`devdesk-domain` CLI、`usage-index`、Worker 引导模块、材料解析与报表生成、隔离试装、Vite/ESLint/TS 配置；发版时汇入 Host `capabilities --describe` 快照、SDK 契约 Schema、`kernel/` 与 Web `.d.ts` |
| `sdk/service-client` | 领域服务接口的 JavaScript 客户端及类型声明，供外部前端在 Node 24 或浏览器使用 |
| `extensions/material-document` | 签名外部 L1 扩展 `material.document/1`，自带 Python 运行时，承接 `material.process` 的文档读写操作 |
| `schemas/`、`sql/` | 离线 Draft 2020-12 JSON Schema 契约（清单见 [schemas/README.md](schemas/README.md)），SQLite 全局库（v26）与项目库（v66）结构及全局库 v24→v25→v26 迁移脚本，`sql/runtime/` 是生产集群的 PostgreSQL 结构与运维脚本 |

内核编译期依赖严格遵循 `domain ← spi ← core ← engineering / adapters ← engineering-adapters ← host`（由 `scripts/check/check-architecture.sh` 守护，内核生产代码零领域包引用、零工程专有词泄漏）。Host 可独立于 Node、Web 产物与领域源码构建，并支持从空领域启动。

前端通过 Rollup `output.paths` 将领域包的 `react`、`react-dom`、`react/jsx-runtime`、`@devdesk/web-sdk` 外部化到 `/assets/devdesk-ui.mjs`，将 `@devdesk/web-kit` 外部化到 `/assets/devdesk-kit.mjs`（不使用 HTML import map）。Web 边界由 `scripts/check/check-web-boundaries.mjs` 与 `sdk/domain/eslint.mjs` 守护（当前零越界）。部署时 Host 通过 `--web-dir` 提供独立 Web Core，领域页面和处理器按选定 ZIP 运行时装载。见 [制品依赖图](docs/design/domain-platform.md#构建与运行依赖)。

## 领域接入与架构演进

- 涉及 Agent、工作流或后台任务的变更，按[Agent 与工作流架构检查](docs/design/layers.md#agent-与工作流架构检查)逐项核对 A1 平台传递确定性事实、A2 每项操作的唯一执行方、A3 所有 Agent 的统一运行配置规则。把适用范围、证据与未通过项写入该变更的评审或验收记录。
- 先和业务人员核对对象与关系、职责、正常与异常流程、交付标准和人工决定，用实际场景确定验收。软件开发包是主要集成参考，通用内核回归使用 `tests/fixtures/intake/` 生成的中立来件登记测试包。逐个用真实业务检验公共抽象，记录每项需求可复用的能力及尚待讨论的缺口。
- L0 持有通用机制、权威状态及共享 Web 基础设施。L1 通过公开 SPI 提供可复用宿主原语。L2 是领域服务层，定义业务对象、规则、流程、处理器、交互和交付条件。L3 是领域前端层，包含自带工作台、内部验证页和外部前端。领域 ZIP 可同时承载 L2 和可选的自带 L3。内外前端共用 L2 业务契约，业务执行不依赖前端在线。新增或受托开发领域包必须遵循[领域包复用 L0/L1 平台能力开发标准](docs/onboard/l0-l1-reuse-standard.md)（岗位方法沉淀到 Skill 并显式绑定 `required_skill_refs`/`spec_refs`，输出走 Delivery+Spec，推理用 Agent、确定性操作复用 L0/L1 工具与扩展组，不重复造轮子）。参见[统一服务接口](docs/design/reference/domain-service-api.md)和[实施与验证范围](docs/plans/domain-services/EXECUTION.md)。Host 负责装配，各层按版本契约独立演进，冻结历史沿用原依据。
- [领域服务嵌套调用与外部接入全流程](docs/plans/domain-onboarding-service/PLAN.md)使用 `domain-onboarding.lifecycle` v1，原 `domain-onboarding.intake` v1 在 H1 交付定义。领域接入、软件开发两个核心包遵守通用 L2 契约。内部与外部按逻辑服务和版本解析，各自授权。建模可反复调用获准的技术探索，正式研发仍需已签定义与独立授权。保留参与者的[个人经验与三类改进](docs/design/agent-runtime.md#个人经验与递归自我改进)。开发 Host 上的嵌套调用限同一 Host，生产集群支持同包私有依赖的多层嵌套，业务契约不绑定执行位置。
- [组织归属与客户边界](docs/design/organization-boundaries.md)是目标设计。运营方团队协作与客户业务归属分开。核对客户数据、个人经验和 RSI 的授权与存放范围。按实际消耗来源归集嵌套用量，区分业务归属、执行方与成本承担方。现有项目分库不代表已实现企业隔离。
- 新增或变更公开能力时，明确所属层、标识、版本、输入输出、作用域、权限、适用环境及验证入口。有副作用的操作同时定义回执和核对语义。以现有发行快照和目标 Host 协商核对可用性，随能力目录的建设保持定义、实现和验证可相互追踪。
- 隐式 DSL 是演进目标。业务人员通过自然语言沟通并确认可读的规则与例子，领域分析师 Agent 在后台维护可校验描述。第一版用公共抽象和有类型的关系描述业务，编译到现有领域包与运行契约。新的领域概念先核对能否用现有契约表达，再根据实际缺口扩展相应层及 DSL 映射。参见 [领域分析与分层演进](docs/design/domain-platform.md#领域分析与分层演进)。
- RSI 先应用于 Agent。团队主管提出 Workflow 修订，专职角色提出 Skill 或工作指导修订，DevDesk Manager 为已证实的平台缺口提交 Feature/Task。计划先为指定 Agent 配齐 Model、Harness、证据读取及候选输出能力，再接入流程失败和从 Agent 经验发起的人机反馈。记录每轮确切候选、独立验证、正式采用及实际使用，把拒绝或后继结果送回负责的 Agent。Workflow 调度已授予的能力。权限、人工决定和历史冻结按各自契约执行。参见 [三类 Agent 的改进闭环](docs/plans/architecture-quality-governance/RSI.md)。
- Agent 自我改进是 L0 的可配置 Capability。Capability 声明支持的改进对象，绑定 GPT‑6.3 Astra High 与 Codex 作为默认组合，可通过新修订替换 Model、Harness、Skill、Tool 与 Spec。领域包编排候选及反馈 Delivery，项目策略授权具体资产、独立验证及采用范围。按每轮冻结的实际绑定验收。
- 按独立功能定位或组织模块，把规则、入口和专属验证集中在主要模块子目录，通过公开契约与其他模块交互。随变更维护功能到层、模块、接口、状态权威和独立验收入口的映射。先从地图和现有入口限定影响范围，再确定必要的跨模块集成、回归、关键性能和兼容验证。参见 [层内模块与变更验收](docs/design/layers.md#层内模块与变更验收)和 [Rust workspace 模块入口](docs/plans/architecture-quality-governance/ARCHITECTURE-FUNCTION-MAP.md#rust-workspace-模块入口)。
- 架构与模块度量、覆盖率及测试报告、Agent Teams 自动接入和递归自我改进（RSI）的实施及验收状态以 [架构与模块质量治理计划](docs/plans/architecture-quality-governance/PLAN.md) 为准，该计划以开发 Host 的单机部署为边界。生产集群的实施状态见[运行时计划](docs/plans/domain-service-runtime/PLAN.md)。

## 配置与执行

- 配置源按 `identity:revision` 引用，行为变化必须发布新修订。普通写入同修订只接受相同内容。历史维护走独立迁移。开发直装不强制逐文件摘要或必填审阅摘要，收紧前先确认。`domain.install` 收到 `approved_review_digest` 时必须比对。记录实际安装与启用依据，生产独立准入。领域包签名、计划变更的 `preview_hash` 与改进采用的 `preview_digest` 仍会核对。`source_definitions` 是唯一配置存储，不维护展开投影表。启动时冻结源闭包、模型配置摘要与包绑定，历史恢复继续读取原修订。
- Role 声明职责，Skill 记录方法，Step 指定任务与端口，Spec 校验内容，Delivery 约定产物结构与来源，Standard 固定规范闭包。
- Agent 组合 Role 与 Capability；Permission Profile 与 Binding 分别约束 Harness 和 Sandbox 两层边界，任一层无法落实即返回 `permission_unsupported` 并阻止启动。配方组合器生成 Dockerfile，按镜像、驱动与权限资产核验安装。
- `manual`、`rust`、`agent-workflow`、`agent-auto` 四种驱动共享派发、接纳与完成规则。简单且固定的业务采用 `rust`，需要动态规划和反复修订的业务采用 `agent-auto`。人工决定须核验真实人工来源，所有业务写入口以冻结输入校验操作与证明。
- 外部操作遵循**先记录意图（Intent-First）**协议：先持久化意图，再在事务外执行并核对回执；未知结果必须先核对，取消需要停止或撤销写权限的证据。
- 领域包可通过 `operation_evidence` 定义通用交付门禁（验证器纯函数执行、禁止声明 `core` 输入）；软件开发包结合工程扩展的 Git/托管/测试端口执行确切提交、独立 Red/Green、项目回归与同步核对。Feature 和 Task 是软件开发包的领域对象，通过领域对象 RPC 或已授权的 `entities.create` 创建。
- [内置团队协作与交付](docs/plans/onboarding-engineering-workflow/PLAN.md)共用文件 Delivery、冻结 Spec 和步骤会话。主管经 `workflow.service` 查询并调用授权服务。默认流程与 Standard 修订以两个包的 `catalog/defaults.json` 为准。受托入口取目标项目已绑定的流程，未绑定时用包的默认流程。
- 同一 Host 的跨项目、跨领域工作流与嵌套流程可通过 `workflow.delegation.offer` 委托。由目标项目发布入口并选择保存的配置。源项目核对精确结果摘要后签收，待签收期间根工作不能完成。
- 双表制表的规则、外部运行依赖和验证样例见[接入指南](docs/sdk/grouped-reports.md)。受管构建与试装核对需求签署，发布还要核对验收和上线两份签署、可信候选及受影响项目。首单交接须有真实执行、客户端接收和独立复算。
- 计划变更走 `preview → quiesce → apply`，保留旧执行、拒绝记录与迟到回执。调整业务路径时必须核对冻结历史的读取与恢复。

## Harness 与运行准备

- Codex（`0.167.0`）、DSH（`0.2.2-rc.1`）、Pi（`1.6.0`）、OpenCode（`2.4.1`）、MiniMax Code / mcode（`0.7.9`）、ZCode（`3.18.2`）和 Claude Code（`2.1.358`）均支持根经理编排、角色讨论和有授权的步骤执行。软件开发包的默认 Engineering Standard 为 7 个通用岗位提供默认 Agent 绑定，支持按项目或工作覆盖。见 [岗位与 Agent](docs/plugins/software-development.md#岗位与-agent)。
- 驱动能力、配方、出厂源和权限后端必须保持一致：Pi 使用受管扩展，OpenCode / mcode / ZCode 的宿主 MCP 桥按当前轮次和冻结工具锁准入，ZCode 随 Host 发布固定官方源码的本地构建配方，Claude Code 的平台工具经同一条标准输入输出应答，权限由冻结钩子执行。见 [协议与工具回执](docs/crates/devdesk-adapters/harness-and-protocols.md) · [模型与运行准备](docs/design/run-binary.md#模型与运行准备)。
- 凭据按数据集、Harness、服务商隔离。macOS 由证书签名的 `devdesk-host` 直接访问钥匙串（无独立助手进程）；Linux 使用 `secret-tool` 与 Secret Service；Codex OAuth 使用数据集内私有认证文件；Claude Code 的登录由执行镜像内的官方 CLI 完成，同一账户的会话共用一个凭据目录，DevDesk 不解析令牌。运行绑定固定凭据引用、安装与权限；修改受管驱动时须核对会话接纳、工具回执、权限、取消和恢复。

## 数据、分层存储与并发

- [领域服务运行时架构](docs/design/domain-service-runtime.md)说明开发 Host 与生产 Control、Runtime、Adapter 的分工。步骤、能力和事务规则写在 `crates/core`，两边宿主只适配事实、执行权和提交，改动后用同包对照测试核对。集群按调用领取，旧租约不得写入，外部结果未知先核对。涉及业务写入时核对[业务事务](docs/runtime/transactions.md)，多服务共享商户须统一仲裁，数据库换主按[存储与恢复](docs/runtime/storage-and-recovery.md#数据库换主)操作。实施与验收记录见[运行时计划](docs/plans/domain-service-runtime/PLAN.md)和[增强计划](docs/plans/domain-service-runtime-enhancement/PLAN.md)。
- 以下各条描述开发 Host。一个数据集由一个 Host 独占锁定，全局库、领域包登记库、项目工程库与全局讨论库严格分库。生产全局布局为 `single-host-domain-packages-v1`，数据标记文件 `core/.devdesk-dataset` 的内容为 `devdesk-profile-runtime-v2`，SQLite 基线为 **global 26 / project 66**。`devdesk-host storage migrate --data PATH` 离线迁移 v64 项目与讨论及 v24、v25 全局库。更早项目库使用只读导出。`DEVDESK_SQLITE_OWNER_WAL=1` 让新建项目使用试点的 v68 布局，这类项目不支持 `storage plan`、`migrate` 和 `backup`。见 [数据、并发与恢复](docs/design/data-and-recovery.md) · [数据与退出](docs/design/run-binary.md#数据与退出)。
- 项目库支持四种布局合同（`single-host-resource-v2`、`-cold-history`、`-feature-packs`、`-feature-projection`）与完整分层存储链路：`payloads/` 内容寻址外置正文、冷历史块归档（`history_archive`）、终态工作包（`feature_pack`）、7 天只读缓存（`feature_cache`）、一次性投影（`feature_projection`）以及永久清除（`domain.entity.purge`）。
- 同一 Host 可同时启用多个领域。每个标签页独立选择领域与项目，也可打开空领域工作台。客户端按目标领域的 `epoch` / `domain_epoch` 访问，过期代次由 Host 拒绝。项目按领域 ID 归属并支持外部领域数据目录。
- 普通读使用已提交快照或有界版本视图；业务写携带 `command_id` 与原版本，由 `resource_versions` 短事务原子核对并提交。SQLite 物理竞争允许有界重试，副作用重发必须先核对，编辑冲突保留草稿与原版本。
- 浏览器共享失效尾流，HTTP/1 按浏览器连接池预留两条普通请求通道。Host 分别限制认证会话、进程和旧式精确回放。100 活跃前端容量目标与门禁见 [并发验收合同](docs/plans/single-host-concurrency/ACCEPTANCE.md)。

## 构建与验证

```bash
./scripts/dev/dev.sh --data ./data --port 4317
./scripts/check/check-style.sh
./scripts/check/check-architecture.sh
node scripts/check/check-web-boundaries.mjs
./scripts/check/check-defaults.sh
./scripts/check/check-permissions.sh
cargo test --workspace --locked
python3 scripts/check/check-docs.py
node --test sdk/domain/tests/*.test.mjs
python3 scripts/check/runtime-suites.py --list
```

- 运行完整 `./scripts/check/check.sh` 前，在 Python 3.13 虚拟环境（与 CI 一致）安装 `scripts/check/requirements.txt`，执行 `npm --prefix web ci` 并安装 Chromium（`npx playwright install chromium`）。
- 生产集群的回归由 `scripts/check/runtime-suites.py` 按组运行，需要 Docker、MinIO 和已构建的 Host。`commit` 组对应每次变更的 CI，`nightly` 组覆盖换主、容量和存储。
- 构建脚本和 SDK 测试会采用环境变量 `DEVDESK_SDK`。它指向其他检出目录时，测到的是那一份 SDK，运行前把它设为 `$PWD/sdk/domain` 或取消设置。
- 正式制品通过 `./scripts/release/package.sh` 按 `host`、`web`、`sdk`、`software-development`、`pile-driving-report`、`domain-onboarding` 六个目标独立构建，产出及 `.sha256` 写入 `dist/`。
- 浏览器与 HTTP 合同回归统一运行正式 `devdesk-host`、`web/dist/core` 与 `target/web/` 中的领域 ZIP；用例与夹具位于 `tests/`，生成物写入被忽略的 `target/web/`。跨端验收以正式制品为输入，见 [测试索引](tests/README.md)。
- Rust 遵循 rustfmt、clippy `-D warnings` 与 [Rust 规范](docs/crates/standards/rust.md)；Web 遵循 ESLint（`--max-warnings 0`）、TypeScript strict、Prettier 与 [Web 构建与规范](docs/web/build-and-standards.md)。
- 调整行为时同步更新 Schema 合同和对应文档。移动 Rust 文件时核对公开模块路径、`include_*`、架构守卫和源码指纹的引用。增删或移动 `crates/` 源码后运行 `python3 scripts/check/check-docs.py --write` 刷新 `docs/crates/devdesk-*/files.md` 索引。
- 模板随附一份 SDK 压缩包。修改 `sdk/domain`、`sdk/service-client`、`kernel/`、RPC 清单或随 SDK 发布的 Schema 后，运行 `./scripts/release/package.sh sdk-template` 重新生成。
- 修改 `sdk/domain/rules/authoring.md` 后，用 `node sdk/domain/cli/devdesk-domain.mjs template refresh-sdk` 刷新模板，并给软件开发包的编写技能发布新修订，规则区块由 `rules --write` 写入。
- 目录配置发布新修订后，用 `scripts/release/catalog-cascade.py` 让引用它的记录一并升修订，用 `scripts/release/catalog-prune.py plugins/<包>` 删除不再被引用的旧修订，再用 `node sdk/domain/cli/usage-index.mjs --write` 重建使用索引，并提升包的 `version`。
- 修改领域边界时核对架构守卫、Web 边界守卫及三个领域 ZIP 的独立构建与安装。修改 Harness 时按协议夹具、正式镜像、实际模型与交付分别记录验证结果，见 [测试与扩展](docs/crates/testing-and-extension.md)。
- 默认回归使用隔离数据集和显式测试端口；真实模型与 GitHub 仅在已授权的专用账号、仓库与数据集中验收。验收报告须写明命令、制品版本、实际结果与未验证范围。
