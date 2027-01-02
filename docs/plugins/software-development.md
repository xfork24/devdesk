# 软件开发领域插件（`software-development`）

`plugins/software-development` 是面向软件工程交付的内置领域包：需求分析、架构设计、任务拆解、独立 Red/Green 测试、评审、项目回归、GitHub Pull Request 合并和工作区同步。L2 负责研发规则、流程和交付，L3 是自带的研发工作台。

版本、服务和扩展以 [`domain.json`](../../plugins/software-development/domain.json) 为准，默认工作流、Standard、模型和岗位绑定以 [`catalog/defaults.json`](../../plugins/software-development/catalog/defaults.json) 为准。编写本页时包版本为 `0.6.109`，目录版本为 `software-development-31`。

本包使用 L1 扩展 `engineering.git/1` 和 `engineering.tests/1`，只由开发 Host 执行，见[内置领域插件总览](README.md#运行位置)。领域功能对应的平台接口与 Rust 实现见[能力与实现入口](../design/domain-platform.md#能力与实现入口)。

「功能开发」页的 Feature 工作队列同时显示本地 Feature 和待接单的跨项目需求。接单规则在全局「工作与待办」里该项目的「接单设置」中配置，跨项目回报也在那里查看。

### RSI 研发项目的调度设置

新建项目时勾选「用于 DevDesk RSI 研发」，首次设置会在当前浏览器标签页预填 Agent 全自动调度、30 分钟主管超时、Codex GPT‑6.3 Astra High 主管与管理员（`builtin-devdesk-role-administrator:2`），以及六个 Codex GPT‑6.2 Sol High 岗位。未填名称时默认使用 DevDesk RSI，手动填写同名项目不会触发预设。现有项目可点击「填入 RSI 调度和岗位」预览。目录缺少所需岗位时须先补齐配置；保存前仍需核对管理员、Harness 与沙箱权限。

点击「保存项目配置」后，核对接收策略是否授权了这一版。新交付读取该项目版本，已启动的实例不会重绑。

平台改进提案 Workflow v4 引用 Delivery v3，按修复范围区分 L0 通用内核、L1 宿主扩展、L2 领域服务和 L3 领域前端。选择 L3 不会授予外部网站的修改权限。改进反馈使用 `delivery-workflow-improvement-result:2` 以及 Workflow、测试方法两条反馈流程 v3，覆盖通过、拒绝、阻塞、不可归因和采用后失败。

## 服务受理和设计交付

在项目上发布 `software-development.intake` 版本 1。包按结构 v3 组织：每个服务的契约和处理器在 [services/<服务短名>/](../../plugins/software-development/services/)（`service.json`、`src/handler.mjs`），四个技术任务共用共享库 [technical-task](../../plugins/software-development/shared/technical-task/)，三个受托交付服务共用 [delivery-observer](../../plugins/software-development/shared/delivery-observer/)；没有服务契约的扩展钩子在 [runtime/worker.mjs](../../plugins/software-development/runtime/worker.mjs)。项目需先保存工作流、岗位绑定、仓库和测试配置。外部调用方只持有该项目与服务版本的授权。

1. 提交 `interaction_mode=interactive`、业务键、`input.title`、`input.request`，可附最多 16 份已封存的输入。发送前可用 `service.command` 保存 `resource=draft`，按调用方、目标键及原修订隔离。草稿保存和正式受理相互独立。
2. 在网站或「领域服务」页的「服务请求与交付」核实范围。复核人以 `confirm` 和 `answer.clarification` 受理后，服务以请求编号创建一个 Feature，保留原文、补充说明和输入文件，使用已保存配置启动。重复提交沿用原受理回执。
3. 进入 Feature 队列查看具体的设计、测试、执行和审批。服务只在当前 `design` 有交付、`design_review` 有匹配的人工签署时封存设计文档。网站可下载文件并单独签收。结果 `design_approved` 指设计阶段，后续 Task、测试、集成和代码交付仍以原工作流的真实记录为准。
4. 请求未终结时可取消。工作流停止前，页面显示取消中。设计交付后仍须在工作台核对后续工程执行的状态。

内置工作台的 `feature.list`、`feature.save`、`feature.start`、`verification.run` 等短操作沿用项目权限和原修订校验。通用组件在 Web SDK 的缓存边界之后转换为 `service.query` 或 `service.command`。外部服务凭据无法直接发起这些工作台命令。

## 内部研发服务

服务 ID 以 `software-development.` 开头，版本均为 1。项目按服务、版本、来源和目标分别绑定，业务网站只操作原接入请求。包内 L3 工作台继续使用项目授权。内部服务不能通过对外服务令牌创建。

| 服务 | 执行与边界 |
| --- | --- |
| `feasibility` | 对照公开能力和约束，列出尚未覆盖的层、未知项及输入冲突 |
| `solution-design` | 比较公开备选方案与兼容风险，业务取舍交回原问题 |
| `prototype` | 只在隔离 Worker 内执行有界试验，保留配方、样例摘要、反例、未执行数量和清理回执 |
| `verification` | 另行授权调用，核对原型摘要和问题修订，重算实际值并以独立参考实现复验 |
| `package-delivery` | 已签新建或增设，绑定正式工程委托 |
| `package-change` | 修改现有业务，核对原业务、活动包、源码目录和基线 |
| `package-repair` | 引用同一事项上一版的原票、回报摘要和缺陷，递增原请求修订 |

前四项按技术疑问选择，各自记录 `question_id`、`model_revision` 和 `clauses`。当前实验支持恒等、去首尾空白、求和和按键分组求和。最多执行 32 个获准的结构化样例，受 `stop_after` 限制。不能传脚本、文件或仓库。实验完成时可能得到反例，技术结论不授予 H1、验收或上线权限。

后三项沿用同一个 `sdk.domain-package.v2` 入口。接入项目先持当前 H1 和独立研发授权在原工作流发出委托。子服务凭来源项、原根、原票和 `{request_key,request_revision}` 绑定该票，才准创建受托 Feature。签署契约与原确认标识进入冻结的工程说明。研发主管拆分 Task，项目经理核对业务条件，开发者按授权实现服务与所需界面，测试和评审独立核查兼容、取消、权限与回退。追问通过原问题答复。改变业务口径需要停止旧路径、重新 H1 及递增修订。

合入后，Host 仅在私有导出树写入已验证的来源元数据，核验候选业务、服务、模式和源码提交。原项目按 `report_digest` 签收后，子服务才完成。接入项目还须试装并执行 H2、H3 和首单核对。已发生的合入不会随取消回滚，迟到的回报也不能替代当前交付。

## 插件清单与扩展声明

- 内核依赖（`requires`）：
  - `extensions` 声明 `engineering.git/1` 与 `engineering.tests/1`。`git.*`、`tests.*`、`workspace.*` 工具定义在 `kernel/engineering/`，本包在 Capability 与工作流中引用。
  - `rpc` 包含 `domain.entity.purge` 和 `query.archived_work_cache`，用于在满足清理条件时永久清理 Feature，以及打开 Feature 时查询项目内的归档缓存状态。隔离页面通过 `query.repository` 读取当前项目的仓库接入状态。
- 扩展钩子与资源（`extensions`）：
  - `engineering.git/1.handlers`：`worktree_branch` → `software-development.branch.plan`；`pull_request_creation` → `software-development.pull-request.create`。
  - `engineering.tests/1.handlers`：`test_discovery` → `software-development.tests.discover`。
  - `engineering.tests/1.resources`：
    - `authoring_guidance.independent_red`: `runtime/test-design-self-check.md`
    - `reporters`: `node_test` → `runtime/node-reporter.mjs`，`python_unittest` / `cargo_test` / `command` / `mixed` → `runtime/project-tests.py`
- 运行时入口：`runtime.entry = "runtime/worker.mjs"` 提供 6 个扩展钩子，`runtime.project_connection = "software-development.project.connect"`。另有 8 个服务处理器，各自的 `entry` 是 `services/<服务短名>/handler.mjs`，由 SDK 把 `src/` 和声明的共享库链接成单文件，每个服务一个 worker。
- Web 呈现目标：`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`、`style_prefix: "sd-"`，样式 `ui/web/workbench.css`，打包排除 `web/` 源码目录与 `build.py`。

## 领域对象模型

对象类型定义于 [`entity-types/engineering.json`](../../plugins/software-development/entity-types/engineering.json)，共 4 种：

| 对象类型 | 关系（Relations） | 关键字段 | 绑定工作流 |
| --- | --- | --- | --- |
| `software-development.repository:1` | 无 | `path`（仓库路径）、`revision`（40/64 位十六进制 SHA） | `repository-preflight:3`（只读发现）与 `project-test-preflight:6`（执行正式配方） |
| `software-development.test-configuration:1` | 无 | `revision`、`source`（`repository`/`unconfigured`）、`files`、`notes`、`configuration`（`language`、`independent_runner`、`regression` 配方及 `preparation`） | 无（作为预检产物持久化） |
| `software-development.feature:1` | `predecessor` → `feature:1`（`0..1`） | `title`（必填）、`initial_requirement`、`summary`、`target_branch`、`repository_ref` | `workflow-feature-development:45`（输入 `feature`），为运行中的工作保留 `:28`、`:29`、`:30` |
| `software-development.task:1` | `feature` → `feature:1`（`1..1`） | `key`、`title`、`instructions`、`dependencies`、`scope`、`order`、`dependency_reasons`、`acceptance`、`requires_files`、`creates_files` | `workflow-task-development:38`（输入 `item`），保留 `:23`、`:24` |

### Feature Request 与委托接单

软件开发包处理 `sdk.domain-package.v1` 和 `sdk.domain-package.v2` 委托时，在进入候选回归和审批前，自动在 `implementation_context.package_path` 对应的源码目录补齐可执行的 `build.sh` 与 `BUILD.md`，并在仓库根目录的 `.gitignore` 补充 `/dist/`。已有脚本、说明与其他忽略规则会保留。普通 Feature 不触发此操作。拉取合入后的源码，在领域包目录运行 `./build.sh` 即可生成 `dist/<id>-<version>.zip`。受管构建由 Host 直接调用 SDK，仓库脚本仅供开发者本地使用。

业务方可以在分支队列创建或编辑 Feature，填写标题、原始需求、目标、范围、决定、约束、样例、验收要求、交付物与工程上下文，并上传文件或图片。项目中的材料按项目、ID、版本和 SHA-256 引用。修改请求时递增 `request_revision`。启动后各岗位和子任务共享冻结的请求与材料，测试工程师还会收到已确认的 PRD 和设计文档。只读角色通过 `material.process` 检查材料。缺失和矛盾信息需通过工作流追问解决。

在软件项目发布 `sdk.domain-package.v1` 入口时，指定授权来源、Feature 对象、当前默认的 Feature 工作流、来源字段 `origin` 和结果端口 `result`。接单前须配置独立测试运行器。项目配置了回归时，配方中的镜像须使用固定摘要。仓库发现返回的配方可以不含镜像字段，执行时由 Sandbox 冻结镜像。回报须证明源版本与合入候选用同一配方和镜像通过回归。两者源码树不同时分别执行，相同时沿用同一次执行并附 `reuse` 记录。未配置回归的项目以有效的跳过回执代替。Host 写入委托来源并校验材料，手工提交不能自称受托、改进或关联修复。委托方只转交可公开的样例与验收规则。字段示例见[接入包的委托约定](../../plugins/domain-onboarding/DELEGATION.md)。

委托方已准备好目标仓库、而软件项目还没有接入仓库时，Host 在开始研发前自动把软件项目接入该仓库，不需要人工操作。软件项目已接入其他仓库时，预检和接单都会拒绝，并写明两边的仓库名。

全新仓库可以不配置项目回归。`baseline_regression`、源分支回归和候选回归此时返回 `reason: no_regression_configured`，步骤照常通过。配置了回归的项目，基线回归必须真实执行且退出码为 0。

通过 `sdk.domain-package.v2` 受托修复时，冻结的工程说明同时保留原签署口径 `contract.baseline_commit` 和实际修复起点 `service_baseline`。后者取自 `repair_of` 引用的已签收回报。对照工作区和本轮缺陷验证，从原交付提交继续。规划时每个开发任务要能独立验证产品改动。回归、合入后受管构建和接入方留验写入相应验收要求，分别由原有的验证环节执行。

交付完成后，工程扩展核验合入与同步提交、真实源和候选回归，从确切提交导出 `implementation_context.package_path` 指定的 SDK 工程。Host 执行 SDK 构建与审阅，配置 `DEVDESK_DOMAIN_SIGN_KEY` 时独立签名。回报含源项目可读的 ZIP 材料、摘要、构建版本、来源清单与回归证据。受信签名及上线确认仍须满足发布条件。修复委托使用同一请求键，递增修订并引用上一版委托、回报摘要及问题。旧版回报不能替代当前修订。

### 永久删除 Feature（`domain.entity.purge`）

从工作台列表移除项目只是隐藏，历史数据保留。需要彻底清理 Feature 时，分支队列携带 `expected_revision` 调用 `domain.entity.purge`，由内核原子清理。Feature 或其下属 Task 仍有活跃工作流或未决外部核对时，内核以 `domain_entity_busy` 拒绝并返回阻塞上下文。

## 岗位与 Agent

出厂目录提供 7 个 Role，以及 Capability、Agent、Skill、Spec 和 Delivery Type 的现存修订，条目以 [`catalog/manifest.json`](../../plugins/software-development/catalog/manifest.json) 为准。另有测试方法与工作流两套可选改进配置，使用 L0 自我改进协议。 [改进能力配置](../design/configuration.md#agent-自我改进-capability)

### 岗位与默认绑定

项目按岗位（Role）、Agent、Capability 三级绑定，Capability 引用 Harness、模型、工具与 Spec。新项目默认采用 `software-development.standard-engineering-delivery:43`。工作流启动时冻结本次采用的 Agent 修订和运行时。各岗位的默认 Agent 修订见 `catalog/defaults.json`。

| 岗位（Role） | 职责 | 默认 Harness 与模型 |
| --- | --- | --- |
| `role-analyst:2`（Requirements Analyst） | 需求澄清与 PRD 起草 | Codex · GPT 6.2 Sol High |
| `role-architect:2`（Software Architect） | 架构与接口设计、任务 DAG 规划、冲突影响评估 | Codex · GPT 6.2 Sol High |
| `role-developer:2`（Software Developer） | 按 Red 基线实现代码、维护正式回归测试 | Codex · GPT 6.2 Sol High |
| `role-tester:2`（Test Engineer） | 编写独立行为测试、自检有效 Red | Codex · GPT 6.2 Sol High |
| `role-reviewer:2`（Independent Reviewer） | 需求、设计、计划、Task 与 Feature 的独立只读评审 | Codex · GPT 6.2 Sol High |
| `role-team-manager:3`（Team Manager） | 调度根工作流与子工作流（`orchestrator_role_ref`） | Codex · GPT 6.2 Sol High |
| `role-product-project-manager:1`（Project Manager） | 合并前产品验收与发布意见（`ready` / `needs_attention` / `hold`） | Codex · GPT 6.2 Sol High |

管理员沿用内核的 `builtin-devdesk-agent-administrator:5`（Codex · GPT 6.2 Sol High）。

### 岗位职责与运行时选择

Host 受理申请时按 `scripts/check/role-coverage.json` 中的最低修订检查项目已绑定的技能。新包的默认组合还必须使用包内每项必需技能的最新未归档修订。`catalog-cascade.py --cover` 按此规则补齐组合。仅更新发布包时保留原有受理下限，确需停用旧技能时再显式提高下限。

每个岗位提供 31 个 Harness 与模型组合，每个组合都有独立的 Agent 和岗位 Capability。目录另提供 24 个通用工程 Capability。同一岗位的全部组合携带相同修订的必需技能和技能所需的平台工具，由 `scripts/check/role-coverage.json` 声明、`check-defaults.sh` 检查。可在「角色与代理」浏览这些条目，在项目岗位绑定或角色讨论中选择对应的 Agent。项目配置接口也支持用 `role_runtime_bindings` 覆盖岗位运行时。Host 在流程启动时冻结所选组合。 [运行时与外部接入](../design/reference/integrations.md)

### 权限分级与角色讨论/经验

- 工作区权限：分析、设计、规划、评审与产品验收使用只读权限（`builtin-permission-harness-read-only:2` / `builtin-permission-sandbox-read-only:1`），只有独立测试编写与代码实现使用完全访问权限。Git 操作与人工签署走平台门禁。已保存的权限绑定不会被覆盖，切换岗位组合时应一起核对项目与全局 Harness 授权。
- 角色讨论与经验：工作台的角色讨论（`RoleConversation`）按 Role 筛选并绑定对应 Agent，通过 `query.role_experience` 检索和引用岗位经验快照。

## 交付与仓库预检工作流

默认 Standard 将 `workflow-feature-development:45` 与 `workflow-task-development:38` 注册为根工作流，默认启动 Feature。仓库对象另有两个显式入口，分别用于只读识别和实际执行已保存的测试配方。

### 1. Feature Development（v30）

新项目默认启用 `agent-auto`。主管按授权阶段规划、并行派发与返工，默认并发上限为 8，超出的派发自动排队。启动方式依次采用显式选择、已保存的工作配置、项目配置和发行包默认值。也可选择 `manual`、`rust` 或工作流式 `agent-workflow`。全自动模式缺主管、规划工具或自主权限时会提示补齐。

SDK 把 `executor.type = phase` 编译为阶段派发契约和可核对的内部操作。主管按 4 个 Feature 阶段和 2 个 Task 阶段调度，Host 保留 21 和 15 个内部操作的依赖、权限、重试、回执及确认点。审批、补件或外部结果不明会中止连续推进。目录中的 Feature v28 只供在途工作继续使用。

| 调度阶段 | 工作内容 | 验收和门禁 |
| --- | --- | --- |
| `phase_requirements` 需求 | 分析师检查 Feature Request v3 与公开材料，必要时通过 `needs_input` 补件并提交 PRD | 独立评审 `requirements_review` 后人工确认 |
| `phase_design` 设计与计划 | 取得只读基线，架构师结合 PRD 与测试配置提交设计和无环任务计划 | `design_review` 和 `plan_review` 各自独立评审与人工确认 |
| `phase_integration` 实施与汇合 | 注册任务，按依赖并行运行 Task v28，汇合后封存工作区与差异，按子流程顺序汇总合入、红绿测试、代码评审、源和候选回归、交付评审原件 | `review` 独立评审并执行源分支回归 |
| `phase_delivery` PR 合入 | 发布源分支、核对目标、剔除临时验证目录、开 PR 并运行候选回归 | 产品经理出具 `product_acceptance`，人工确认当前候选一次，平台合入并同步 |

需求、设计和计划由软件团队分别签署。最终 PR 同一候选只需一次人工确认。新候选必须重新提交回归与确认。工程审批独立于业务方的需求、业务验收和上线确认。

### 2. Task Development（v24）

每个 Task 在独立 worktree 内运行。验收角色独立于作者，测试作者与实现者也必须分离。

| 调度阶段 | 工作内容 | 验收和门禁 |
| --- | --- | --- |
| `phase_tdd` 测试驱动开发 | 独立测试、封存测试、确认有效 Red、代码实现、保护测试并封存实现、同配方 Green | `review` 按核对表核对实现、差异及 Red/Green 回执 |
| `phase_integrate` 合入 Feature | 源分支回归、发布源、读取目标、创建 PR 与候选、执行候选回归 | `delivery_review` 独立验收两份回归与候选，通过后合入并同步 |

内核检查 Red 严格先于实现、测试与实现独立、实现与评审独立、远端已合入并且本地已同步。工程授权器在合入前另核对两份测试的操作身份及候选验收证据。

Task 验收时尚未合入，验收 Agent 通过本轮 `candidate_test_evidence.current` 索引读取自己的独立 Red 和 Green 回执，核对执行 ID、冻结配方、已发布的源提交与候选回归。Feature 的产品验收在各 Task 合入后执行，通过 `candidate_test_evidence.children` 追溯已合入子任务的原始测试回执，核对源提交是否包含每次合入，以及最终候选是否保留这些改动。两种索引都只允许当前验收轮次读取其授权范围内的原始回执。

### 3. Repository Preflight `v2`（1 阶段 / 1 步骤）

绑定在 `software-development.repository:1` 上，执行单步 `discover`（调用领域工具 `software-development.detect-test-entry:3` → Worker 处理器 `software-development.tests.discover`），在指定提交 SHA 的只读 Git 快照上生成并持久化 `software-development.test-configuration:1`。

### 4. Project Test Preflight `v4`（1 阶段 / 2 步骤）

`workspace` 核对项目主线是否仍指向选定提交，`regression` 使用 `engineering.tests/1` 提供的冻结配方执行。保留流程和测试回执，重复预检同一份项目配置与提交会复用原仓库版本对象。详见[项目回归与测试入口发现](#项目回归与测试入口发现)。

## 独立测试与项目回归

质量由两套测试保证：每个 Task 的封存 Red/Green 测试，以及项目回归测试。两者都由 `engineering.tests/1` 执行，自检指南与报告器随包发布。

### 独立测试设计自检与封存 Red/Green

1. 自检指南（`runtime/test-design-self-check.md`）：
   - 通过 `extensions["engineering.tests/1"].resources.authoring_guidance.independent_red` 注入给 `tests` 步骤。
   - 用例全部放在 `tests/.devdesk/<Task UUID>/` 下，只针对本 Task 新增或变更的可观察行为。缺失的新模块接口在 `interfaces` 字段声明，由平台在 `tests_snapshot` 预置。
   - 先验证测试设施，再验证业务行为。隔离本地被测服务请求与外部替身，例如拦截 `fetch` 时放行本地地址并在 `finally` 中恢复。
   - 逐条核对完整输出与退出码，不能用 `tail`、`grep` 或失败计数代替。语法错误、导入报错、环境或超时异常不算有效 Red。
   - 先按“验收条目 × 输入类别”填核对表 `coverage`，再写用例，见[核对表](#核对表)。
2. 封存执行（`engineering-tool-tests-run:3`）：
   - 平台先用 `engineering-tool-checkpoint:2` 封存测试文件与 `recipe`，在撤销写权限（`writer_revoked: true`）的隔离容器内分别执行 `red`（`expect_assertion_failure: true`）与 `green`（`expect_assertion_failure: false`）。
   - 实现阶段由 `implementation_snapshot` 的 `protected_paths: ["tests/.devdesk"]` 保护独立测试目录，Green 与 Red 使用同一套封存用例。
   - Red 在首轮对任务起点执行。评审驳回后重做测试时，改对被驳回的上一版候选执行，回执的 `baseline.kind` 为 `previous_candidate`，`baseline.revision` 是该候选的提交，见[返工的失败验证](#返工的失败验证)。
   - 向主干开 Feature PR 时，`publication` 步传入 `validation_paths: ["tests/.devdesk", "evidence/.devdesk"]`，剔除流程临时验证目录。原 Feature 与 Task 分支保留完整材料。
3. 随包报告器：
   - `runtime/node-reporter.mjs`（用于 `node_test`）：实现 `devdesk_test_report: 1` JSONL 协议。按错误链（最多 8 层 `cause`）把失败归为 `assertion`、`aggregate`（`subtestsFailed`）或 `environment`。子进程标准输出只作为 `diagnostic` 数据，不影响分类。
   - `runtime/project-tests.py`（用于 `python_unittest`、`cargo_test`、`command` 与 `mixed`）：`cwd` 与测试文件路径不得离开 `/work`，先执行 `preparation` 命令。对 `python_unittest`，`failures` 标为 `assertion`，`errors` 标为 `environment`，出现 `skipped`、`expectedFailures` 或 `unexpectedSuccesses` 时也按 `environment` 失败。
4. Rust 独立测试（`cargo_test`）：
   - 用例是 `tests/.devdesk/<Task UUID>/` 下的一个独立 Cargo 包，用相对路径依赖被测 crate。`recipe.files` 包含它的 `Cargo.toml` 和全部 `.rs` 文件。
   - 源码保持只读，报告器在运行目录里搭好这个包，先编译再运行。只有测试源码中的断言宏失败，或 `#[should_panic]` 没有发生，才记为 `assertion`。编译失败、`unwrap` 和被测代码的 panic 都记为 `environment`，带 `#[ignore]` 的结果不被接受。
   - Rust 接口带有类型，平台不能预置占位，`interfaces` 必须为空，测试只能调用基线中已有的接口。
   - 仓库须提交 `Cargo.lock`。源码只读，缺少它时 `cargo test` 回归按环境错误失败。
   - 项目须选用带 Rust 的 Sandbox 并准备离线依赖，见[工程扩展目录清单](../kernel/engineering-catalog.md#带-rust-的沙箱)。
5. 多语言独立测试（`mixed`）：
   - 一个任务可以同时有 JavaScript 或 TypeScript、Python 和 Rust 用例。报告器按扩展名把 `recipe.files` 分给 Node 测试运行器、unittest 和 Rust 测试包，依次执行，合并成一份回执。
   - 回执的 `parts` 逐部分记录运行器、文件和用例数。任一部分没有执行到用例，或出现编译、导入等环境失败，整份回执无效。Red 要求全部用例都执行到，且至少一条因业务断言失败。
   - 只写一种语言的用例时也可以用 `mixed`，这时只有一个部分。`timeout_seconds` 是各部分合计的上限。
   - Sandbox 须同时带有用到的全部运行器。带 Rust 的沙箱镜像含 Node 和 Python。

### 项目回归与测试入口发现

正式回归要求报告器核对实际用例数、失败数和跳过数。`command` 按冻结的入口识别 `cargo test`、`go test -v`、`python3 -m unittest`、`python3 -m pytest`、`pytest` 和 `node --test`。`npm test`、`pnpm test` 与 `yarn test` 仅接受直接运行 Node 测试且无前后置脚本的项目。保存设置时会核对命令，其他命令（包括 `sh -c`）不能保存。需要安装依赖时单列 `preparation`。任意脚本打印摘要、空文件占位、重复摘要和含跳过的结果均不能作为通过证据。

项目回归由 `engineering-tool-project-tests:3` 在源分支（`regression`）与合入候选（`merge_regression`）两个阶段执行。候选的源码树、配方、镜像和环境与源版本相同时，返回同一次执行的回执并附 `reuse` 记录（原执行、两个提交、相同的树摘要），否则单独执行。测试配方来源于仓库预检生成的 `test_configuration`：

- 显式配置优先。仓库根目录存在 `.devdesk/tests.json` 时，`software-development.tests.discover` 直接解析并作为 `source: "repository"` 生效。其中的 `regression.image` 只校验 `sha256:<64位hex>` 格式，返回前剥离，实际镜像由冻结的 Sandbox 决定。格式非法时以 `tests_json_invalid` 或 `tests_image_invalid` 拒绝。
- 没有显式配置时按以下顺序探测，只读取 `engineering.git.snapshot`，不执行仓库脚本：
  1. `package.json`（存在非空且非 `"no test specified"` 的 `scripts.test`；`packageManager` 以 `pnpm@` 或 `yarn@` 开头时对应改为 `pnpm test` / `yarn test`）→ `npm test` / `pnpm test` / `yarn test`
  2. `Cargo.toml`（命中 `rust_tests` 搜索或含 `[[test]]` 或 `tests/*.rs`）→ `cargo test --workspace`。独立测试使用 `cargo_test`
  3. `go.mod`（存在 `*_test.go`）→ `go test -v ./...`
  4. Python 仓库（`pytest.ini` / `pyproject.toml` 含 `[tool.pytest.ini_options]` / `setup.cfg` 含 `[tool:pytest]` → `python3 -m pytest`；否则登记根目录及 `tests/` 下的 `test*.py` → `python_unittest`）
  5. 若均未命中，返回 `source: "unconfigured"`、`regression: null`（除 Python 仓库外默认 `independent_runner: "node_test"`）。项目回归步骤随后返回 `no_regression_configured` 跳过回执，不阻止交付，需要回归把关的项目应在启动前补齐配方。已配置回归时，跳过用例、空套件与环境错误均不能通过交付验证。

仓库同时有两种以上语言的测试时，自动发现给出的 `independent_runner` 是 `mixed`，项目回归命令仍按上面的顺序取第一项。只有一种语言时使用该语言的运行器。

项目设置中保存的测试配置优先于自动发现。启动时从同一配置解析并冻结，之后修改项目设置仅影响新工作流。独立测试和独立评审始终必需。

在「项目设置 → 项目测试」保存正式配方后，点击「运行已保存配方预检」。系统按已登记的主线提交和配置版本复用仓库版本对象，启动 `software-development.project-test-preflight:6`。流程先核对主线提交，再调用 `tests.project` 在断网容器执行准备步骤和回归。项目没有配置回归时返回跳过回执，预检照常通过。它沿用项目权限，项目默认工作流保持不变。`node_test` 配方不能包含 `preparation`，需要准备依赖时请使用 `command` 和受支持的测试命令。

回到项目设置可查看提交、镜像摘要和通过数量。修改配方、切换提交或移除对应镜像后，旧结果失效。发生阻断时可选择「结束本次预检」，修复镜像、运行器、离线依赖或失败用例后重试。此操作只验证项目回归，独立测试、源分支和合入候选回归仍需各自核对。

#### 提交前离线预检

用以下命令验证本仓已保存的配方。预检在临时项目里通过正式 Git 导出和 Docker 测试执行器运行，检查本地已安装镜像、独立测试运行器、依赖准备、项目入口退出码与实际用例数。只读取当前检出的本地提交，不会推送或触发 PR。

```bash
# 取实际冻结的 Docker 镜像 ID 和项目配置保存回执。receipt.json 是 project.configuration.update 的 result。
export DEVDESK_TEST_CODEX_IMAGE='sha256:…'
export DEVDESK_PREFLIGHT_REVISION="$(git rev-parse HEAD)"
export DEVDESK_PREFLIGHT_CONFIGURATION="$(python3 -c 'import json;print(json.dumps(json.load(open("receipt.json"))["data"]["test_configuration"]))')"
cargo test --locked -p devdesk-engineering-adapters --features test-fixtures --test command_tests preflight_saved_project_recipe -- --ignored --nocapture
```

不传 `DEVDESK_PREFLIGHT_CONFIGURATION` 时，仅运行隔离样例和本仓最小 Node 回归。预检回执单独标记 `preflight`，后续交付仍要对实际源和合入候选核对回归。容器中缺少依赖或命令不受支持时应先修正配方或环境。

项目可在连接时指定与目标分支完全相同的 `branch_namespace`。例如目标为 `test/run-42` 时，仅允许该目标及其 `-features/`、`-tasks/`、`-candidates/` 前缀分支参与本项目交付。未设置时沿用默认命名。

## 交付证据链与受保护分支合并

Feature 与 Task 工作流都声明 `operation_evidence["git.delivery"]`，关键 Git 操作由领域验证器 `software-development.delivery.authorize` 放行。它是纯函数，只读取内核封存的 `context` 与 `facts`。

| 受控操作 | Feature 必需证据 | Task 必需证据 | 校验要点 |
| --- | --- | --- | --- |
| `workspace.target` | `review` | `review` | 独立评审结果存在且 `facts.review.workspace_revision === source_revision` |
| `git.source.publish` | `review`、`source_regression` | `review`、`source_regression`、`red`、`green` | 源版本具有真实、已停止（`writer_revoked: true`）且 `candidate === source_revision` 的 `tests.project` 通过回执，未配置回归时须是 `no_regression_configured` 跳过回执 |
| `git.delivery.open` | `review`、`source_publication`、`source_regression`、`children` | `review`、`source_publication`、`source_regression`、`red`、`green` | 源分支与提交精确匹配 `git.source.publish` 回执；主干交付（`destination: "mainline"`）还要求所有子 Task 汇合回执 `children` |
| `git.delivery.merge` | 上述全部 + `candidate_regression` + `candidate_advisory` + `approval` | 上述全部 + `candidate_regression` + `candidate_advisory` | 候选版本具备 `tests.project` 回归通过回执；主干合入必须有针对确切候选的真实人工确认（`facts.approval.human_confirmation`），或静默授权下主管的受托决定（`delegate_confirmation`，每个待关注事项须交由后续步骤核对）；Task 自动合入则要求同一源版本的独立 `green`（`tests.run`）回执 |
| `$completion` | `delivery_receipt` | `delivery_receipt` | 内核已见证真实的 `git.delivery.merge` 合并同步回执 |

`hold` 必须先处理和复评。报告在 `blocking` 里逐条写明缺什么、证据来源和本流程里产出它的步骤，来源只有改动、自动化测试、回归、远端 CI 和 Host 核验报告五种。合入以后才有的证据（签名后的受管构建包、办结历史、首单、生产环境）没有对应的来源，只能列为待关注事项。`needs_attention` 的待关注事项不阻止合入：受托交付时，它们成为委托方试装验收（H2）的必查项；没有委托方时，由签署人当场决定是否接受。产品意见、回归回执或候选变化后旧签署失效。例外不能代替独立评审、必需测试或人工签核。

### 远端 CI 证据

`publication` 推送候选并开 PR 后，`remote_ci` 步骤用 `engineering-tool-delivery-checks:2` 读取 PR 头提交在 GitHub Actions 上的全部工作流与作业结论，与 `merge_regression` 并行。Feature 把回执交给产品验收和人工批准，Task 交给 `delivery_review`。

- **分清测的是哪个提交**：GitHub 测的是 PR 头提交。平台比较它与合入候选的内容，写入 `covers_candidate`。目标分支已前移时候选是两边合并后的内容，这项为 `false`，结论最多是 `inconclusive`，`summary` 写明实际测的提交，候选以合入候选的回归回执为准。
- **只认确切提交**：运行记录的提交与 PR 头不符时拒绝使用。由 `workflow_run` 触发的后续工作流挂在默认分支下，平台按运行名称里的提交号认领。认不出来、但在本提交的工作流（包括重跑前的各次尝试）开始或结束前后两分钟内创建的列在 `unattributed`，其中有失败或未结束的，结论最多是 `inconclusive`。创建时间对不上的，只把失败或未结束的列在 `unmatched` 并计数，不影响结论：繁忙仓库里它们多半属于其他提交，计入会让回执永远不通过；GitHub 延迟触发的也会落在这里，所以由评审核对。本仓库的 `e2e.yml` 为此把提交号写进了 `run-name`。
- **未结束时等待**：执行详情的 `publication.waiting` 写明在等哪些工作流和作业，全部结束并稳定两分钟后步骤自动完成。读取在后台进行，GitHub 变慢不影响其他流程，连续十分钟没有得到任何回应时步骤报错并可重试，每个请求都有回应时整次读取可以更久。暂停流程不影响等待，暂停的时间不算进这十分钟。停止流程或单独停止这一步后不再读取。
- **失败是证据，不是步骤失败**：回执的 `conclusion` 可以是 `success`、`failure`、`inconclusive` 或 `none`。失败作业列出失败的步骤和日志末尾，由评审与验收判断影响。同一工作流的几次运行分别计入，较晚的成功不会抵消较早的失败，只有同一次运行的重跑以最后一次尝试为准。被取消的运行只让位给更新且有结果的运行。在 GitHub 重跑后，按返工策略 `remote_ci` 重新读取。
- **回执有上限**：运行、失败作业、`unattributed` 和 `unmatched` 各最多列 20 条，失败的或时间最近的在前，`totals` 是总数。GitHub 的过滤查询最多返回 1000 条，没有读到的部分按未核实处理，结论最多是 `inconclusive`。
- **只读**：平台不触发、重跑或取消作业。令牌只在 Host 内使用，日志按外部不可信内容处理并限制大小。

### 子流程成果的保留判断

候选测试证据中的 `candidate_matches_merged_changes` 按三方合并判断：把子流程的改动再次合入候选，结果不变就说明成果还在。目标分支或后续子流程也改过的文件分别列在 `candidate_changes` 的 `merged_with_target` 和 `changed_later`，不算不匹配。同一处内容又被改写的文件列在 `rewritten`，这时结果为 `null`，由评审读取最终内容判断。`differing` 中的文件已不含子流程的改动。

目标仓库主干开启 GitHub 分支保护时，平台通过 `engineering-tool-delivery-open:3` 与 `engineering-tool-delivery-merge:2` 创建 PR、试合并候选并在远端合并，再同步本地工作区，仓库保护规则照常生效。

### 核对表

测试设计和评审报告使用同一张表：每条验收条目一行，每种输入类别一格。七种类别是正常（`normal`）、缺失（`missing`）、类型错误（`wrong_type`）、重复（`duplicate`）、错误关联（`wrong_reference`）、多余字段（`extra_field`）和单项出错对其他项的影响（`item_isolation`）。

| 交付物 | 字段 | 每格写什么 |
| --- | --- | --- |
| 测试设计（`delivery-test-design`） | `coverage` | 验证这一格的用例 `id`，没有用例时写原因 |
| 评审报告（`delivery-review`） | `criteria[].cells` | `checked`、`defect` 或 `not_applicable`，附依据 |

- 行取自任务的验收条目。没有任务输入的评审取 PRD 中的 `AC-` 编号。返工后的报告还要包含上一轮的全部行。
- 缺行、重复的行、缺类别都会被 `spec.lint` 和提交同时拒绝，错误里一次列出全部缺项。
- 结论是 `not_reviewed` 的行可以不填格子，须写明缺什么、由哪一步核对。有 `defect` 的行结论必须是 `failed`。

规则由交付类型的 `coverage` 声明，写法见[建模与目录](../onboard/modeling-and-catalog.md#必须列全的行)。

## 返工与验证范围

### 评审拒绝与返工策略（`rework_policies` & `review_policies`）

Feature 和 Task 工作流为每个评审门禁配置了返工策略，上限均为 `max_reworks: 5`。常规评审可请求人工裁决。Task 的候选验收 `delivery_review` 必须由验收者通过。

- Feature：
  - `feature_requirements`（入口 `requirements`）、`feature_design`（入口 `design`）、`feature_planning`（入口 `planning`）：允许回退至 `producer_step` 或 `after_confirmed_checkpoint`；
  - `feature_delivery`（入口 `workspace`）：额外允许定位到 `child_workflow`（将缺陷下发至具体 Task 子工作流返工）。它声明了 `repair_steps`，Task 已合入后用追加修复代替返工。
- Task：
  - `task_implementation`（入口 `implementation`）：允许回退至 `producer_step`、`after_confirmed_checkpoint` 或 `child_workflow`。
- Task 的两处评审在报告中用 `tests_need_change` 写明返工从哪里开始。`false` 时从 `implementation` 开始，已封存的测试和 Red 回执保持有效。`true` 时从 `tests` 开始，测试和实现各重做一次，工作区等无关步骤不重跑。主管选了另一个入口时，预演会拒绝并写明应选的步骤。
- 返工的 Agent 先用 `workflow.outputs.read` 完整读取上一轮被拒输出与评审报告，保留已通过的部分，只做增量修复。

### 返工的失败验证

首轮 Red 以任务起点为基线。新用例在还没有接口的旧代码上失败，证明不了评审指出的缺陷，所以测试返工后的 Red 改以被驳回的候选为基线：

- 平台沿上一次 Green 的历史取得被驳回的候选，只把新的封存测试放上去执行。回执写明 `baseline`：`{"kind": "previous_candidate", "revision": "<提交>"}`。首轮为 `{"kind": "task_start", ...}`。
- 新用例在上一版候选上全部通过，说明评审只要求补用例、实现已经满足。这时 Red 以 `unexpected_pass` 结束，主管可以重试这一步，并在 `reason` 开头写 `repeat_on_start:` 加评审原文，改用任务起点重做一次失败验证（没有这个开头的重试会被拒绝，不会悄悄换基线），回执另写 `passes_on`，记下已经通过的那版候选。也可以把测试退回重写。
- 子流程整体重建后，新流程的起点就是被驳回的版本，首轮 Red 直接以它为基线。
- Green、交付验收和合入授权核对回执中的基线与冻结的计划一致。

### 已合入 Task 的增量修复

已合入的 Task 不能重做，直接返工或经上游节点间接重跑都会被 `protected_delivery` 拒绝。这时在原流程后追加一轮修复，由平台操作 `append_repair` 完成：

- 返工策略 `feature_delivery` 的 `repair_steps` 声明要复制的步骤：读取工作区、基线回归、任务规划、计划评审、登记任务、实施。新一轮的标识带前缀 `repair_<轮次>_`，接在上一轮实施之后，因此规划和评审读到的是已含前几轮合入的当前特性分支。
- 规划和评审另外收到 `repair_scope`（判断、验收要求和指出缺陷的原报告全文），以及 `completed_*`（此前各轮的任务计划和合入回执）。
- 整体评审、源与候选回归、产品意见、人工确认全部重新执行，并读到每一轮的计划和回执。原 Task 的合入回执不变，新一轮的计划评审沿用原门禁，不能签例外。
- 每追加一轮扣一次 `feature_delivery` 的返工额度。上一轮尚未交付时不能再追加。

agent-workflow 和 agent-auto 方式下由主管自行办理：整体评审被驳回，或之后的核验指出上游缺陷，且工作已合入时，`possible_actions` 给出 `append_repair` 的预演调用，预演回复的 `next` 是提交调用，不需要人批准：步骤和门禁都照抄原计划，主管只写判断和验收要求，所以按返工（`rework`）授权，不占用保留给人的 `apply`。其他计划变更仍按原规则须经人签署。人也可以在 Feature 的「采用的规范」中填写修复范围，选择「预演追加修复任务」。合入结果未知时先核对外部操作。

### `delivery_conflict`：架构师诊断与隔离 Git Rebase

`publication`（试合并候选）或 `merge`（最终合入）遇到 Git 证实的代码冲突时，Host 持久化 `delivery_conflict` 回执。

1. 冲突未修改前不能直接重试，也不能绕过回执覆盖。
2. Team Manager 对失败的 PR 步骤调用 `workflow.step.rework`（不带 `rework` 对象），由原冻结的 Software Architect 在独立会话中做只读影响评估（`delivery_conflict_assessment`）。上下文包含 `delivery_conflict_evidence`：源与目标分支的冻结 SHA、共同祖先、冲突文件路径与双方 diff，以及 PRD、设计和测试回执的只读入口。
   当原评估已明确取消，且没有外部会话、外部轮次、外部消息和输入消费记录时，可重新请求原架构师。每次保留独立会话、输入和评估记录。同一冲突最多发起三次，已消费或待核对的请求不能走此恢复路径。
3. 评估完成后，`workflow.inspect` 返回 `architect_assessment.verdict.plan`（策略、负责岗位、入口步骤与必跑测试范围）及授权的返工操作。在隔离 worktree 中消解冲突后，重新执行评审、源与候选回归和批准，不复用冲突前的审批或测试回执。

### 目标分支推进（`delivery_target_refresh`）

开 PR 后、合并前，目标分支有不冲突的新提交时，Host 识别为 `delivery_target_refresh`：

1. Team Manager 通过 `workflow.step.retry` 重新读取目标分支基线（`target`），在原 Pull Request 上更新试合并候选。
2. 对新候选重新执行 `merge_regression`。合入主干的 Feature 还要重新取得针对新候选的人工 `approval`。旧候选的测试回执和批准不再有效。

## 在途工作临时切换运行环境

只对独立根流程可用。

1. 接管当前主管，确认只剩未启动、已完成或已跳过的步骤。
2. 由人类用 `workflow.change.preview` 预演单条 `{"type":"set_runtime","harness_ref":"…","model_ref":"…"}`，核对计划版本、影响范围及委托。
3. 用相同的变更集和预演摘要执行 `workflow.change.apply`。原 Agent、技能、工具授权、输入、已完成交付与排队返工的检查点保留。预演不允许扩权，也不能混入结构修订。
4. 用 `orchestration.resume` 携带 `runtime: "frozen"` 交接主管，并核对实际会话的运行绑定。省略 `runtime` 会按项目当前配置恢复，替换这次临时切换，见[改项目配置后恢复](../design/workflow.md#改项目配置后恢复)。

新建流程仍使用项目默认配置。

## 扩展钩子处理器

`runtime/worker.mjs` 是无外部依赖的纯函数 ES 模块，不做文件或网络 I/O，拒绝时抛出带 `code` 属性的 `Error`。它包含 6 个钩子，服务处理器在 `services/` 下。

| 处理器名称 | 声明的核心快照（`core`） | 职责与拒绝码 |
| --- | --- | --- |
| `software-development.tests.discover` | `engineering.git.snapshot` | 读取 `.devdesk/tests.json` 与主流语言清单（含 `*.rs` 测试标记搜索），返回测试配置；拒绝码 `tests_json_invalid`、`tests_image_invalid` |
| `software-development.branch.plan` | 无 | 将 `kind`（`primary`/`feature` → `features`，`child`/`task` → `tasks`，`candidate` → `candidates`）与 `owner` 映射为 `devdesk/<dir>/<owner>`；拒绝码 `worktree_kind_unknown` |
| `software-development.project.connect` | 无 | 规范化 GitHub 仓库地址（支持 `https://github.com/owner/repo[.git]` 或 `owner/repo`）与默认主干分支（默认 `main`）；拒绝码 `repository_invalid`、`branch_invalid` |
| `software-development.pull-request.create` | 无 | 生成绑定 `marker`、源 SHA、交付 SHA、已验证目标 SHA 的 PR 标题与正文；区分 Feature 纯代码投影（标注剔除的 `validation_paths`）与 Task 源分支直提 |
| `software-development.delivery.authorize` | 无 | `operation_evidence["git.delivery"]` 验签函数，校验评审、源/候选回归、源分支发布、子 Task 汇合、独立 Red/Green、产品意见与逐条风险签署 |
| `software-development.branches.list` | `domain.entities` | 按 `feature_id` 读取目标，再用 `feature` 关系取最多 50 条 Task。续页把 `next_after` 传给 `after`，过期重读。分支、候选和 PR 只取同项目、归属和最近一次执行的发布回执。缺失时给出原因，PR 链接须与当前仓库一致 |

## 工作台前端

`ui/contributions.json` 声明 3 个项目级（`context: "project"`）页面贡献，都由 `web/entry.tsx` 导出并共享 `AppRoot`：

| Contribution ID | 标题 | 默认投影查询 | 导出组件 | 是否首页 |
| --- | --- | --- | --- | --- |
| `software-development.branches` | 分支队列 | `query.domain.entities` | `BranchQueue`（`initialTab="overview"`） | 是（`home: true`） |
| `software-development.delivery` | Pull Requests 与 Diff | `query.workflow_materials` | `DeliveryWorkbench`（`initialTab="execution"`） | 否 |
| `software-development.engineering-settings` | 工程设置 | `query.repository` | `EngineeringSettings`（`initialTab="settings"`） | 否 |

在隔离工作台中，包的 `requires.rpc` 声明目录、组件引用、项目测试配置和当前项目历史的读取接口。这些目录页在工作台外层，未打开项目时也可浏览（本包条目标记为 SD）。模型页显示已发布的模型目录，实时模型目录从内核刷新。领域设置显示本包的存储状态，运行环境与模板设置通过「打开内核设置」进入，历史记录在工作台外层，先选项目，默认显示全局。

创建和编辑 Feature 会读取项目选定的工作流及工作项配置。流程草稿、仓库同步与核对、工作流运行控制、材料与上下文修订、项目接入绑定按项目授权。全局配置的维护使用配置页上的「管理全局配置」入口。

`plugins/software-development/web/src/` 下的主要领域组件：

- 队列与范围：`FeatureBranchQueue.tsx`（Feature 队列、前置依赖、永久删除）、`workflow/WorkflowScope.tsx`
- 仓库与连接：`GitHubConnection.tsx`、`RepositorySettings.tsx`、`ProjectSettings.tsx`、`ProjectIntegrationBindings.tsx`、`WorkStandard.tsx`
- 执行监控与阅读位于 `workflow/records/`，流程材料位于 `workflow/materials/`。与领域接入工作台共用 [Web Kit](../web/kit.md) 的 `WorkflowReadingPane`、`WorkflowMaterials`、`WorkflowExecutionDirectory` 和 `useRetainedReading`。
- 团队主管与人工审批位于 `workflow/manager/`，由 `WorkflowTeamManager.tsx` 和 `WorkflowController.tsx` 装配主管操作、审批与反馈。各节按时间先后排列：
  - 主管自行规划的流程没有 Standard，不显示「采用的规范」和「执行者与授权」，步骤与执行者在「工作流程」页查看。
  - `PlanHistory.tsx` 列出规划理由、每次计划调整的原因和受影响步骤，以及返工前被替换的结果，没有内容时整节不显示。
  - 审批历史按审批的步骤命名（`decision-title.ts`），展开后显示当时的验收意见和理由。
  - `FeatureRequest.tsx` 在流程启动前显示在本页，启动后在「材料」页查看。写给 Agent 的约束、模型引用和实施上下文留在编辑表单里。
  - 编排轮次由 Web Kit 的 `WorkflowControllerRecords` 展示。

## 构建、校验与测试命令

```bash
# 1. 前端代码规范与类型检查
npm --prefix plugins/software-development/web run lint
npm --prefix plugins/software-development/web run typecheck

# 2. 构建开发/测试用 ZIP（写入 target/web/software-development.zip）
python3 plugins/software-development/build.py target/web/software-development.zip

# 3. 正式发布打包（写入 dist/software-development-<版本>.zip 及 .sha256）
./scripts/release/package.sh software-development

# 4. 运行交付证据与领域包入口测试
python3 tests/entrypoints/software_intake.py --archive target/web/software-development.zip
node --test tests/entrypoints/domain_delivery_evidence.mjs
# 下列独立领域包检查还需提供 Core Host、Core Web 路径和 Docker
node tests/entrypoints/domain_packages.mjs "$CORE_HOST" "$CORE_WEB" target/web/software-development.zip

# 5. 运行软件开发工作台浏览器 E2E 回归（需先构建 devdesk-host、web/dist/core 与 ZIP）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e -- tests/browser/software-development/
```

相关文档：[工程扩展目录](../kernel/engineering-catalog.md) · [领域平台架构](../design/domain-platform.md) · [工作流引擎设计](../design/workflow.md) · [Web Kit 组件参考](../web/kit.md)
