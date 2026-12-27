# 软件开发领域插件（`software-development`）

`plugins/software-development`（当前版本 `0.6.105`，出厂目录版本 `software-development-31`）是 DevDesk 面向软件工程交付的内置领域包。L2 负责研发规则、流程和交付，L3 提供完整研发工作台。它使用 L0 编排能力、L1 工程扩展组 `engineering.git/1` 和 `engineering.tests/1`，以及工作台所需的 RPC，将需求分析、架构设计、任务拆解、独立 Red/Green 测试、代码评审、项目回归、GitHub Pull Request 合并和工作区同步串成可执行流程。

查找从领域功能到平台接口及 Rust 实现的对应关系，见[分层能力与实现入口](../design/domain-platform.md#能力与实现入口)。

「功能开发」页的 Feature 工作队列同时显示本地 Feature 和待接单的跨项目需求。接单后，同一条委托进入 Feature 的规划与执行，队列保留来源事项入口。接单规则在全局「工作与待办」里该项目的「接单设置」中配置，跨项目回报也在那里查看。

---

### RSI 研发项目的调度设置

新建项目时勾选「用于 DevDesk RSI 研发」，未填名称时使用 DevDesk RSI。首次设置会在当前浏览器标签页预填 Agent 全自动调度、30 分钟主管超时、Codex GPT‑6.3 Astra High 主管和六个 Codex GPT‑6.2 Sol High 岗位。现有项目可以点击「填入 RSI 调度和岗位」预览，再按需要更换。填写同名项目不会触发预设。目录缺少所需岗位时先补齐配置。管理员、Harness 和沙箱权限仍需核对。

点击「保存项目配置」后，核对接收策略是否授权了这一版。新交付读取该项目版本。人工控制需手动派发，Rust 和工作流式 Agent 使用固定流程，Agent 全自动调度先登记主管规划。改进详情显示本次采用的模式、项目版本和岗位。更改默认值不会重绑已启动的实例。

平台改进提案 Workflow v4 引用 Delivery v3，按修复范围区分 L0 通用内核、L1 宿主扩展、L2 领域服务和 L3 领域前端。已有项目按策略绑定的修订运行。选择 L3 不会授予外部网站的修改权限。

配对改进反馈使用 `delivery-workflow-improvement-result:2` 以及 Workflow、Skill 反馈流程 v3，覆盖通过、拒绝、阻塞、不可归因和采用后失败。在途请求按原冻结版本读取。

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

插件根清单位于 `plugins/software-development/domain.json`，核心边界如下：

- **标识与版本**：`id: "software-development"`，当前版本见 `version`
- **内核依赖（`requires`）**：
  - `extensions`: `["engineering.git/1", "engineering.tests/1"]` —— 插件不自带 `git.*`、`tests.*`、`workspace.*` 工具定义（这些定义位于 `kernel/engineering/`），而是通过扩展声明复用并在 Capability 与工作流中引用。
  - `rpc` 包含 `domain.entity.purge` 和 `query.archived_work_cache`，用于在满足清理条件时永久清理 Feature，以及打开 Feature 时查询项目内的归档缓存状态。隔离页面通过 `query.repository` 读取当前项目的仓库接入状态。
- **扩展钩子与资源（`extensions`）**：
  - `engineering.git/1.handlers`：`worktree_branch` → `software-development.branch.plan`；`pull_request_creation` → `software-development.pull-request.create`。
  - `engineering.tests/1.handlers`：`test_discovery` → `software-development.tests.discover`。
  - `engineering.tests/1.resources`：
    - `authoring_guidance.independent_red`: `runtime/test-design-self-check.md`
    - `reporters`: `node_test` → `runtime/node-reporter.mjs`，`python_unittest` / `command` → `runtime/project-tests.py`
- **运行时入口**：`runtime.entry = "runtime/worker.mjs"`（6 个扩展钩子），`runtime.project_connection = "software-development.project.connect"`，共注册 14 个处理器；8 个服务处理器各自的 `entry` 是 `services/<服务短名>/handler.mjs`，由 SDK 把 `src/` 和声明的共享库链接成单文件，每个服务一个 worker。
- **Web 呈现目标**：`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`、`style_prefix: "sd-"`，样式 `ui/web/workbench.css`，打包排除 `web/` 源码目录与 `build.py`。

---

## 领域对象模型

对象类型定义于 `plugins/software-development/entity-types/engineering.json`（打包后位于 `configurations/entity-types/engineering.json`），共 4 种：

| 对象类型 | 关系（Relations） | 关键字段 | 绑定工作流 |
| --- | --- | --- | --- |
| `software-development.repository:1` | 无 | `path`（仓库路径）、`revision`（40/64 位十六进制 SHA） | `repository-preflight:2`（只读发现）与 `project-test-preflight:3`（执行正式配方） |
| `software-development.test-configuration:1` | 无 | `revision`、`source`（`repository`/`unconfigured`）、`files`、`notes`、`configuration`（`language`、`independent_runner`、`regression` 配方及 `preparation`） | 无（作为预检产物持久化） |
| `software-development.feature:1` | `predecessor` → `feature:1`（`0..1`） | `title`（必填）、`initial_requirement`、`summary`、`target_branch`、`repository_ref` | `workflow-feature-development:30`（输入 `feature`），为运行中的工作保留 `:28`、`:29` |
| `software-development.task:1` | `feature` → `feature:1`（`1..1`） | `key`、`title`、`instructions`、`dependencies`、`scope`、`order`、`dependency_reasons`、`acceptance` | `workflow-task-development:24`（输入 `item`），保留 `:23` |

### Feature Request 与委托接单

软件开发包处理 `sdk.domain-package.v1` 和 `sdk.domain-package.v2` 委托时，在进入候选回归和审批前，自动在 `implementation_context.package_path` 对应的源码目录补齐可执行的 `build.sh` 与 `BUILD.md`，并在仓库根目录的 `.gitignore` 补充 `/dist/`。已有脚本、说明与其他忽略规则会保留。普通 Feature 不触发此操作。拉取合入后的源码，在领域包目录运行 `./build.sh` 即可生成 `dist/<id>-<version>.zip`。受管构建由 Host 直接调用 SDK，仓库脚本仅供开发者本地使用。

业务方可以在分支队列创建或编辑 Feature，填写标题、原始需求、目标、范围、决定、约束、样例、验收要求、交付物与工程上下文，并上传文件或图片。项目中的材料按项目、ID、版本和 SHA-256 引用。修改请求时递增 `request_revision`。启动后各岗位和子任务共享冻结的请求与材料，测试工程师还会收到已确认的 PRD 和设计文档。只读角色通过 `material.process` 检查材料。缺失和矛盾信息需通过工作流追问解决。

在软件项目发布 `sdk.domain-package.v1` 入口时，指定授权来源、Feature 对象、当前默认的 Feature 工作流、来源字段 `origin` 和结果端口 `result`。接单前须配置独立测试运行器。项目配置了回归时，配方中的镜像须使用固定摘要。仓库发现返回的配方可以不含镜像字段，执行时由 Sandbox 冻结镜像。回报须证明源版本与合入候选用同一配方和镜像通过回归。两者源码树不同时分别执行，相同时沿用同一次执行并附 `reuse` 记录。未配置回归的项目以有效的跳过回执代替。Host 写入委托来源并校验材料，手工提交不能自称受托、改进或关联修复。委托方只转交可公开的样例与验收规则。字段示例见[接入包的委托约定](../../plugins/domain-onboarding/DELEGATION.md)。

委托方已准备好目标仓库、而软件项目还没有接入仓库时，Host 在开始研发前自动把软件项目接入该仓库，不需要人工操作。软件项目已接入其他仓库时，预检和接单都会拒绝，并写明两边的仓库名。

全新仓库可以不配置项目回归。`baseline_regression`、源分支回归和候选回归此时返回 `reason: no_regression_configured`，步骤照常通过。配置了回归的项目，基线回归必须真实执行且退出码为 0。

通过 `sdk.domain-package.v2` 受托修复时，冻结的工程说明同时保留原签署口径 `contract.baseline_commit` 和实际修复起点 `service_baseline`。后者取自 `repair_of` 引用的已签收回报。对照工作区和本轮缺陷验证，从原交付提交继续。规划时每个开发任务要能独立验证产品改动。回归、合入后受管构建和接入方留验写入相应验收要求，分别由原有的验证环节执行。

交付完成后，工程扩展核验合入与同步提交、真实源和候选回归，从确切提交导出 `implementation_context.package_path` 指定的 SDK 工程。Host 执行 SDK 构建与审阅，配置 `DEVDESK_DOMAIN_SIGN_KEY` 时独立签名。回报含源项目可读的 ZIP 材料、摘要、构建版本、来源清单与回归证据。受信签名及上线确认仍须满足发布条件。修复委托使用同一请求键，递增修订并引用上一版委托、回报摘要及问题。旧版回报不能替代当前修订。

### 永久删除 Feature（`domain.entity.purge`）

常规项目移除仅从工作台列表隐藏而保留历史数据。对于需要彻底清理的 Feature，前端分支队列通过 `domain.entity.purge`（需在 `domain.json` 的 `requires.rpc` 中显式声明并携带 `expected_revision`）请求内核执行原子清理；若目标 Feature 或其下属 Task 仍存在活跃工作流或未决外部核对操作，内核会以 `domain_entity_busy` 拒绝并返回阻塞上下文。

---

## 岗位与 Agent

出厂目录提供 7 个 Role，以及 Capability、Agent、Skill、Spec 和 Delivery Type 的现存修订，条目以 [`catalog/manifest.json`](../../plugins/software-development/catalog/manifest.json) 为准。其中团队主管与测试工程师各有一套可选改进配置，使用 L0 自我改进协议并保留各自的业务工作流。 [改进能力配置](../design/configuration.md#agent-自我改进-capability)

### 7 个核心岗位与出厂默认绑定

项目按「岗位（Role）→ Agent → Capability」绑定。Capability 引用默认 Harness、Model、Tools 与 Spec。新项目默认启用 **Engineering Standard `v30`**（`software-development.standard-engineering-delivery:30`），出厂岗位绑定见 `catalog/defaults.json`。工作流启动时冻结本次采用的 Agent 修订和运行时。

| 岗位（Role） | 核心职责 | 出厂默认绑定 Agent | 默认 Harness + 模型 |
| --- | --- | --- | --- |
| `role-analyst:2`（Requirements Analyst） | 需求澄清与 PRD 起草 | `agent-analyst-pi-glm-5-3-flash:5` | Pi · GLM 5.3 Flash |
| `role-architect:2`（Software Architect） | 架构/接口设计、任务 DAG 规划、冲突影响评估 | `agent-architect-pi-glm-5-3-flash:7` | Pi · GLM 5.3 Flash |
| `role-developer:2`（Software Developer） | 按 Red 基线实现代码、维护正式回归测试 | `agent-developer-dsh-glm-5-3-flash:17` | DSH · GLM 5.3 Flash |
| `role-tester:2`（Test Engineer） | 编写独立行为测试、自检有效 Red | `agent-tester-pi-glm-5-3-flash:5` | Pi · GLM 5.3 Flash |
| `role-reviewer:2`（Independent Reviewer） | 需求/设计/计划/Task/Feature 独立只读评审 | `agent-reviewer-opencode-glm-5-3-flash:8` | OpenCode · GLM 5.3 Flash |
| `role-team-manager:2`（Team Manager） | 根工作流与子工作流调度者（`orchestrator_role_ref`） | `agent-team-manager-pi-glm-5-3-flash:26` | Pi · GLM 5.3 Flash |
| `role-product-project-manager:1`（Project Manager） | 合并前产品验收与发布意见（`ready` / `needs_attention` / `hold`） | `agent-product-project-manager-zcode-glm-5-3-flash:4` | ZCode · GLM 5.3 Flash |

软件开发包与平台全局讨论共用管理员 `builtin-devdesk-agent-administrator-pi-glm-5-3-flash:1`，默认使用 Pi 与 GLM 5.3 Flash。

### 岗位职责与运行时选择

每个岗位提供 23 个出厂支持的 Harness 与模型组合，每个组合都有独立的 Agent 和岗位 Capability。目录另提供 23 个通用工程 Capability。同一岗位的全部组合携带相同修订的必需技能和技能所需的平台工具，由 `scripts/check/role-coverage.json` 声明、`check-defaults.sh` 检查，换组合不会缺技能。可在「角色与代理」浏览这些条目，在项目岗位绑定或角色讨论中选择对应的 Agent。项目配置接口也支持用 `role_runtime_bindings` 覆盖岗位运行时。Host 在流程启动时冻结所选组合。 [运行时与外部接入](../design/reference/integrations.md)

### 权限分级与角色讨论/经验

- **工作区权限**。分析、设计、规划、评审与产品验收均使用只读权限（`builtin-permission-harness-read-only:2` / `builtin-permission-sandbox-read-only:1`）。仅独立测试编写与代码实现使用完全访问权限（`builtin-permission-harness-full-access:2` / `builtin-permission-sandbox-full-access:2`）。Git 操作与人工签署仍走平台门禁。已有项目和已保存的权限绑定不会被静默覆盖，切换岗位组合时应一起核对项目与全局 Harness 授权。

- **角色讨论与经验沉淀**：工作台中的角色讨论（`RoleConversation`）按 Role 筛选并绑定对应 Agent（兼容旧 `builtin-role-*` 别名映射），并通过内核的 `query.role_experience` 检索和引用历史沉淀的岗位经验快照。

---

## 交付与仓库预检工作流

Engineering Standard `v30` 将 `workflow-feature-development:30` 与 `workflow-task-development:24` 注册为根工作流，默认启动 Feature `v30`。仓库对象另有两个显式入口，分别用于只读识别和实际执行已保存的测试配方。

### 1. Feature Development v30

新项目默认启用 `agent_auto`。主管按授权阶段规划、并行派发与返工，默认并发上限为 4。显式启动方式优先，其次采用已保存的工作配置、项目配置及发行包默认值。也可选择 `manual`、`rust` 或工作流式 `agent`。全自动模式缺主管、规划工具或自主权限时会提示补齐。

SDK 把 `executor.type = phase` 编译为阶段派发契约和可核对的内部操作。主管按 4 个 Feature 阶段和 2 个 Task 阶段调度。Host 保留 21 和 15 个内部操作的依赖、权限、重试、回执及确认点。审批、补件或外部结果不明会中止连续推进。较早的修订仍可供历史工作读取与恢复。

| 调度阶段 | 工作内容 | 验收和门禁 |
| --- | --- | --- |
| `phase_requirements` 需求 | 分析师检查 Feature Request v3 与公开材料，必要时通过 `needs_input` 补件并提交 PRD | 独立评审 `requirements_review` 后人工确认 |
| `phase_design` 设计与计划 | 取得只读基线，架构师结合 PRD 与测试配置提交设计和无环任务计划 | `design_review` 和 `plan_review` 各自独立评审与人工确认 |
| `phase_integration` 实施与汇合 | 注册任务，按依赖并行运行 Task v24，汇合后封存工作区与差异，按子流程顺序汇总合入、红绿测试、代码评审、源和候选回归、交付评审原件 | `review` 独立评审并执行源分支回归 |
| `phase_delivery` PR 合入 | 发布源分支、核对目标、剔除临时验证目录、开 PR 并运行候选回归 | 产品经理出具 `product_acceptance`，人工确认当前候选一次，平台合入并同步 |

需求、设计和计划由软件团队分别签署。最终 PR 同一候选只需一次人工确认。新候选必须重新提交回归与确认。工程审批独立于业务方的需求、业务验收和上线确认。

### 2. Task Development v24

每个 Task 在独立 worktree 内运行。验收角色独立于作者，测试作者与实现者也必须分离。

| 调度阶段 | 工作内容 | 验收和门禁 |
| --- | --- | --- |
| `phase_tdd` 测试驱动开发 | 独立测试、封存测试、确认有效 Red、代码实现、保护测试并封存实现、同配方 Green | `review` 核对实现、差异及 Red/Green 回执 |
| `phase_integrate` 合入 Feature | 源分支回归、发布源、读取目标、创建 PR 与候选、执行候选回归 | `delivery_review` 独立验收两份回归与候选，通过后合入并同步 |

内核检查 Red 严格先于实现、测试与实现独立、实现与评审独立、远端已合入并且本地已同步。工程授权器在合入前另核对两份测试的操作身份及候选验收证据。

Task 验收时尚未合入，验收 Agent 通过本轮 `candidate_test_evidence.current` 索引读取自己的独立 Red 和 Green 回执，核对执行 ID、冻结配方、已发布的源提交与候选回归。Feature 的产品验收在各 Task 合入后执行，通过 `candidate_test_evidence.children` 追溯已合入子任务的原始测试回执，核对源提交是否包含每次合入，以及最终候选是否保留这些改动。两种索引都只允许当前验收轮次读取其授权范围内的原始回执。

### 3. Repository Preflight `v2`（1 阶段 / 1 步骤）

绑定在 `software-development.repository:1` 上，执行单步 `discover`（调用领域工具 `software-development.detect-test-entry:2` → Worker 处理器 `software-development.tests.discover`），在指定提交 SHA 的只读 Git 快照上生成并持久化 `software-development.test-configuration:1`。

### 4. Project Test Preflight `v2`（1 阶段 / 2 步骤）

`workspace` 核对项目主线是否仍指向选定提交，`regression` 使用 `engineering.tests/1` 提供的冻结配方执行。保留流程和测试回执，重复预检同一份项目配置与提交会复用原仓库版本对象。详见[项目回归与测试入口发现](#项目回归与测试入口发现)。

---

## 独立测试与项目回归

软件开发插件通过「**封存独立 Red/Green 测试**」与「**项目回归测试**」两套互补机制保证质量，由 `engineering.tests/1` 扩展执行并由插件随包发布的自检指南与可信报告器提供支撑。

### 独立测试设计自检与封存 Red/Green

1. **自检指南（`runtime/test-design-self-check.md`）**：
   - 通过 `extensions["engineering.tests/1"].resources.authoring_guidance.independent_red` 注入给 `tests` 步骤。
   - 要求用例全部置于 `tests/.devdesk/<Task UUID>/` 下，仅针对本 Task 新增或变更的可观察行为编写；缺失的新模块接口通过 `interfaces` 字段声明供平台在 `tests_snapshot` 预置。
   - 强调「先验证测试设施，再验证业务行为」：隔离本地被测服务请求与外部替身（如拦截 `fetch` 时必须放行本地地址并在 `finally` 中恢复）。
   - 要求逐条核对完整输出与退出码，**禁止用 `tail`/`grep` 或仅看失败计数替代检查**；语法错误、导入报错、环境/超时异常均不算有效 Red。
2. **封存执行（`engineering-tool-tests-run:3`）**：
   - 平台先用 `checkpoint:2` 封存测试文件与 `recipe`，在撤销写权限（`writer_revoked: true`）的隔离容器内分别执行 `red`（`expect_assertion_failure: true`）与 `green`（`expect_assertion_failure: false`）。
   - 实现阶段由 `implementation_snapshot` 的 `protected_paths: ["tests/.devdesk"]` 保护独立测试目录不被篡改，确保 Green 跑的与 Red 是同一套封存用例。
   - 最终向主干开 Feature PR 时，`publication` 步传入 `validation_paths: ["tests/.devdesk", "evidence/.devdesk"]`，自动剔除流程临时验证目录，保持主干代码 PR 洁净，而原 Feature/Task 分支继续保留完整材料。
3. **随包可信报告器（Reporters）**：
   - **`runtime/node-reporter.mjs`**（用于 `node_test`）：实现 `devdesk_test_report: 1` JSONL 协议，安全序列化不可枚举的 `Error` 属性且不触发 getter；根据错误链（最多 8 层 `cause`）将失败精确归类为 `assertion`（含 `ERR_ASSERTION` / `AssertionError`）、`aggregate`（`subtestsFailed`）或 `environment`，所有子进程标准输出仅作为 `diagnostic` 数据，无法伪造分类。
   - **`runtime/project-tests.py`**（用于 `python_unittest` 与 `command`）：校验 `cwd` 与测试文件路径不得逃逸 `/work` 冻结根目录；依次执行 `preparation` 前置命令；对于 `python_unittest`，将 `failures` 标为 `assertion`、将 `errors` 标为 `environment`，且任何 `skipped` / `expectedFailures` / `unexpectedSuccesses` 都会触发 `environment` 失败（防止通过跳过用例伪装通过）。

### 项目回归与测试入口发现

正式回归要求报告器核对实际用例数、失败数和跳过数。`command` 按冻结的入口识别 `cargo test`、`go test -v`、`python3 -m unittest`、`python3 -m pytest`、`pytest` 和 `node --test`。`npm test` 仅接受直接运行 Node 测试且无前后置脚本的项目。需要安装依赖时单列 `preparation`。任意脚本打印摘要、空文件占位、重复摘要和含跳过的结果均不能作为通过证据。

项目回归由 `engineering-tool-project-tests:3` 在「源分支（`regression`）」与「合入候选（`merge_regression`）」两个阶段核对。候选的源码树、配方、镜像和环境与源版本相同时，返回同一次执行的回执并附 `reuse` 记录（原执行、两个提交、相同的树摘要），否则单独执行。测试配方来源于仓库预检生成的 `test_configuration`：

- **显式配置优先（`.devdesk/tests.json`）**：若仓库根目录存在 `.devdesk/tests.json`，`software-development.tests.discover` 直接解析并作为 `source: "repository"` 生效；若包含 `regression.image` 会校验 `sha256:<64位hex>` 格式并在返回前剥离（实际执行镜像由冻结的 Sandbox 决定）；格式非法则分别以 `tests_json_invalid` / `tests_image_invalid` 拒绝。
- **自动探测降级顺序**（不执行仓库任何脚本，完全在内核提供的 `engineering.git.snapshot` 上纯函数判断）：
  1. `package.json`（存在非空且非 `"no test specified"` 的 `scripts.test`）→ `npm test`
  2. `Cargo.toml`（命中 `rust_tests` 搜索或含 `[[test]]` 或 `tests/*.rs`）→ `cargo test --workspace`
  3. `go.mod`（存在 `*_test.go`）→ `go test -v ./...`
  4. Python 仓库（`pytest.ini` / `pyproject.toml` 含 `[tool.pytest.ini_options]` / `setup.cfg` 含 `[tool:pytest]` → `python3 -m pytest`；否则登记根目录及 `tests/` 下的 `test*.py` → `python_unittest`）
  5. 若均未命中，返回 `source: "unconfigured"`、`regression: null`（除 Python 仓库外默认 `independent_runner: "node_test"`）。项目回归步骤随后返回 `no_regression_configured` 跳过回执，不阻止交付，需要回归把关的项目应在启动前补齐配方。已配置回归时，跳过用例、空套件与环境错误均不能通过交付验证。

项目设置中保存的测试配置优先于自动发现。启动时从同一配置解析并冻结，之后修改项目设置仅影响新工作流。独立测试和独立评审始终必需。

在「项目设置 → 项目测试」保存正式配方后，点击「运行已保存配方预检」。系统按已登记的主线提交和配置版本复用仓库版本对象，启动 `software-development.project-test-preflight:3`。流程先核对主线提交，再调用 `tests.project` 在断网容器执行准备步骤和回归。项目没有配置回归时，平台如实返回“未配置，已跳过”，预检照常通过。它沿用项目权限，项目默认工作流保持不变。`node_test` 配方不能包含 `preparation`，需要准备依赖时请使用 `command` 和受支持的测试命令。

回到项目设置可查看提交、镜像摘要和通过数量。修改配方、切换提交或移除对应镜像后，旧结果失效。发生阻断时可选择「结束本次预检」，修复镜像、运行器、离线依赖或失败用例后重试。此操作只验证项目回归，独立测试、源分支和合入候选回归仍需各自核对。

**提交前离线预检**。仓库发现只读取清单，不执行项目内容。对本仓使用以下显式命令验证已保存的配方。预检在临时项目里通过正式 Git 导出和 Docker 测试执行器运行，检查本地已安装镜像、独立测试运行器、依赖准备、项目入口退出码与实际用例数。只读取当前检出的本地提交，不会推送或触发 PR。

```bash
# 取实际冻结的 Docker 镜像 ID 和项目配置保存回执。receipt.json 是 project.configuration.update 的 result。
export DEVDESK_TEST_CODEX_IMAGE='sha256:…'
export DEVDESK_PREFLIGHT_REVISION="$(git rev-parse HEAD)"
export DEVDESK_PREFLIGHT_CONFIGURATION="$(python3 -c 'import json;print(json.dumps(json.load(open("receipt.json"))["data"]["test_configuration"]))')"
cargo test --locked -p devdesk-engineering-adapters --features test-fixtures --test command_tests preflight_saved_project_recipe -- --ignored --nocapture
```

不传 `DEVDESK_PREFLIGHT_CONFIGURATION` 时，仅运行隔离样例和本仓最小 Node 回归。预检回执单独标记 `preflight`，后续交付仍要对实际源和合入候选核对回归。容器中缺少依赖或命令不受支持时应先修正配方或环境。

项目可在连接时指定与目标分支完全相同的 `branch_namespace`。例如目标为 `test/run-42` 时，仅允许该目标及其 `-features/`、`-tasks/`、`-candidates/` 前缀分支参与本项目交付。未设置时沿用原有命名。

---

## 交付证据链与受保护分支合并

Feature `v30` 与 Task `v24` 均在工作流中声明 `operation_evidence["git.delivery"]`，将关键 Git/交付操作的放行权交由领域验证器 **`software-development.delivery.authorize`**（纯函数，读取内核封存的 `context` 与 `facts`）：

| 受控操作 | Feature `v30` 必需证据 | Task `v24` 必需证据 | 验证器校验要点 |
| --- | --- | --- | --- |
| `workspace.target` | `review` | `review` | 独立评审结果存在且 `facts.review.workspace_revision === source_revision` |
| `git.source.publish` | `review`、`source_regression` | `review`、`source_regression`、`red`、`green` | 源版本具有真实、已停止（`writer_revoked: true`）且 `candidate === source_revision` 的 `tests.project` 通过回执，未配置回归时须是 `no_regression_configured` 跳过回执 |
| `git.delivery.open` | `review`、`source_publication`、`source_regression`、`children` | `review`、`source_publication`、`source_regression`、`red`、`green` | 源分支与提交精确匹配 `git.source.publish` 回执；主干交付（`destination: "mainline"`）还要求所有子 Task 汇合回执 `children` |
| `git.delivery.merge` | 上述全部 + `candidate_regression` + `candidate_advisory` + `approval` | 上述全部 + `candidate_regression` + `candidate_advisory` | 候选版本具备 `tests.project` 回归通过回执；主干合入必须有针对确切候选的真实人工确认（`facts.approval.human_confirmation`），或静默授权下主管的受托决定（`delegate_confirmation`，每个待关注事项须交由后续步骤核对）；Task 自动合入则要求同一源版本的独立 `green`（`tests.run`）回执 |
| `$completion` | `delivery_receipt` | `delivery_receipt` | 内核已见证真实的 `git.delivery.merge` 合并同步回执 |

`hold` 必须先处理和复评。`needs_attention` 的待关注事项不阻止合入：受托交付时，它们成为委托方试装验收（H2）的必查项；没有委托方时，由签署人当场决定是否接受。产品意见、回归回执或候选变化后旧签署失效。例外不能代替独立评审、必需测试或人工签核。

当目标仓库主干开启 GitHub 分支保护规则（如要求线性历史或 PR Rebase Merge）时，平台通过 `engineering-tool-delivery-open:3` 与 `engineering-tool-delivery-merge:2` 驱动真实的 PR 创建、候选试合并与远端合并，并在合并后同步本地工作区，确保既有仓库保护规则与 DevDesk 证据链同时生效。

---

## 返工与验证范围

### 评审拒绝与返工策略（`rework_policies` & `review_policies`）

Feature 和 Task 交付工作流均为每个评审门禁配置了受控返工策略，统一上限 **`max_reworks: 5`**。常规评审可请求人工裁决。Task 的候选验收 `delivery_review` 必须由验收者通过。

- **Feature `v30`**：
  - `feature_requirements`（入口 `requirements`）、`feature_design`（入口 `design`）、`feature_planning`（入口 `planning`）：允许回退至 `producer_step` 或 `after_confirmed_checkpoint`；
  - `feature_delivery`（入口 `workspace`）：额外允许定位到 `child_workflow`（将缺陷下发至具体 Task 子工作流返工）。
- **Task `v24`**：
  - `task_implementation`（入口 `implementation`）：允许回退至 `producer_step`、`after_confirmed_checkpoint` 或 `child_workflow`。
- **增量修订约束**：返工轮次的 Agent 必须先通过 `workflow.outputs.read` 完整读取上一轮被拒输出与评审报告，在保留已通过部分的基础上做增量修复，严禁重写丢弃已有共识。

### 已合入 Task 的增量修复

在 Feature 的「采用的规范」中填写新授权的修复范围，选择「预演追加修复任务」。Host 保留每个已合入 Task 的汇合记录，阻止直接返工或通过上游节点间接重跑已经合入的工作。若合入结果未知，先核对外部操作。预演会列出待重跑的交付节点，确认后使用当前工作区重新规划、独立评审并人工签署，再登记额外任务。修复汇合后，重新读取工作区、评审、执行源与候选回归、取得产品意见与人工确认。每次追加都引用上一组已完成的结果。旧计划和旧签署不能用于新候选。

### `delivery_conflict`：架构师诊断与隔离 Git Rebase

当 `publication`（试合并候选）或 `merge`（最终合入）阶段遭遇 Git 证实的源分支与目标分支代码冲突时，Host 会持久化 `delivery_conflict` 冲突回执：

1. **禁止盲目重试**：控制循环严格禁止对未修改的冲突直接重试，也不允许绕过冲突回执强行覆盖。
2. **原冻结架构师只读诊断**：Team Manager 对失败的 PR 步骤调用 `workflow.step.rework`（不带 `rework` 对象），触发原冻结的 **Software Architect** 开启独立会话进行只读影响评估（`delivery_conflict_assessment`）。评估上下文自动挂载冲突证据（`delivery_conflict_evidence`：源/目标分支与冻结 SHA、共同祖先、冲突文件路径与双方 diff，以及 PRD、设计、测试设计与已有测试回执的只读入口）。
   当原评估已明确取消，且没有外部会话、外部轮次、外部消息和输入消费记录时，可重新请求原架构师。每次保留独立会话、输入和评估记录。同一冲突最多发起三次，已消费或待核对的请求不能走此恢复路径。
3. **按诊断方案受控返工**：评估完成后，`workflow.inspect` 返回 `architect_assessment.verdict.plan`（策略、负责岗位、入口步骤与必跑测试范围）及授权的返工操作。执行返工并在隔离 worktree 中完成 Git rebase / 冲突消解后，仍须重新走完对应的代码评审、源/候选回归测试与批准门禁，绝不复用冲突前的旧审批或旧测试回执。

### 目标分支推进（`delivery_target_refresh`）

若在开 PR 后、合并前目标分支（如 `main` 或父 Feature 分支）发生无冲突的新提交推进：

1. Host 识别为 `delivery_target_refresh`（而非代码冲突）；
2. Team Manager 通过 `workflow.step.retry` 重新读取目标分支最新基线（`target`），**复用已归属当前工作流的同一个 Pull Request** 更新试合并候选版本；
3. 对新的合并候选重新执行完整的 `merge_regression` 项目回归测试，并在 Feature 主干合入场景下重新获取针对新候选 SHA 的人工 `approval` 确认，绝不沿用旧候选的测试回执或旧人工批准。

---

## Worker 运行时处理器一览

`plugins/software-development/runtime/worker.mjs` 是零外部依赖的纯函数 ES 模块（不做任何文件系统或网络 I/O，拒绝时抛出带 `code` 属性的 `Error`），只放没有服务契约的 6 个扩展钩子（服务处理器在 `services/` 下）：

| 处理器名称 | 声明的核心快照（`core`） | 职责与拒绝码 |
| --- | --- | --- |
| `software-development.tests.discover` | `engineering.git.snapshot` | 读取 `.devdesk/tests.json` 与主流语言清单（含 `*.rs` 测试标记搜索），返回测试配置；拒绝码 `tests_json_invalid`、`tests_image_invalid` |
| `software-development.branch.plan` | 无 | 将 `kind`（`primary`/`feature` → `features`，`child`/`task` → `tasks`，`candidate` → `candidates`）与 `owner` 映射为 `devdesk/<dir>/<owner>`；拒绝码 `worktree_kind_unknown` |
| `software-development.project.connect` | 无 | 将 GitHub 短名、HTTPS 或 SSH 克隆地址在本地规范化为 `owner/repo`，目标分支默认 `main`。拒绝码为 `repository_invalid`、`branch_invalid` |
| `software-development.pull-request.create` | 无 | 生成绑定 `marker`、源 SHA、交付 SHA、已验证目标 SHA 的 PR 标题与正文；区分 Feature 纯代码投影（标注剔除的 `validation_paths`）与 Task 源分支直提 |
| `software-development.delivery.authorize` | 无 | `operation_evidence["git.delivery"]` 验签函数，校验评审、源/候选回归、源分支发布、子 Task 汇合、独立 Red/Green、产品意见与逐条风险签署 |
| `software-development.branches.list` | `domain.entities` | 按 `feature_id` 读取目标，再用 `feature` 关系取最多 50 条 Task。续页把 `next_after` 传给 `after`，过期重读。分支、候选和 PR 只取同项目、归属和最近一次执行的发布回执。缺失时给出原因，PR 链接须与当前仓库一致 |

项目连接的 `repository` 支持 `owner/repo`、`https://github.com/owner/repo`、`git@github.com:owner/repo` 和 `ssh://git@github.com/owner/repo`，末尾的 `.git` 可省略。SSH 地址仅接受 `github.com` 上的 `git` 账号，路径必须恰好包含所有者和仓库名两段，且不得指定端口或带尾斜杠。规范化保留仓库标识的大小写。显式传入的 `branch_namespace` 必须与去除首尾空白后的 `mainline` 相同，省略时沿用默认命名规则。

---

## Web UI 架构与核心组件

`plugins/software-development/ui/contributions.json` 声明 3 个项目级（`context: "project"`）页面贡献，均由 `web/entry.tsx` 导出并共享 `AppRoot`（复用 `@devdesk/web-sdk` 与 `@devdesk/web-kit`，领域样式前缀 `sd-`）：

| Contribution ID | 标题 | 默认投影查询 | 导出组件 | 是否首页 |
| --- | --- | --- | --- | --- |
| `software-development.branches` | 分支队列 | `query.domain.entities` | `BranchQueue`（`initialTab="overview"`） | 是（`home: true`） |
| `software-development.delivery` | Pull Requests 与 Diff | `query.workflow_materials` | `DeliveryWorkbench`（`initialTab="execution"`） | 否 |
| `software-development.engineering-settings` | 工程设置 | `query.repository` | `EngineeringSettings`（`initialTab="settings"`） | 否 |

在隔离工作台中，包的 `requires.rpc` 声明目录、组件引用、项目测试配置和当前项目历史的读取接口。这些目录页在工作台外层，未打开项目时也可浏览（本包条目标记为 SD）。模型页显示已发布的模型目录，实时模型目录从内核刷新。领域设置显示本包的存储状态，运行环境与模板设置通过「打开内核设置」进入，历史记录在工作台外层，先选项目，默认显示全局。

创建和编辑 Feature 会读取项目选定的工作流及工作项配置。流程草稿、仓库同步与核对、工作流运行控制、材料与上下文修订、项目接入绑定按项目授权。全局配置的维护使用配置页上的「管理全局配置」入口。

`plugins/software-development/web/src/` 下的主要领域组件：

- **队列与范围**：`FeatureBranchQueue.tsx`（Feature 队列、前置依赖、永久删除）、`workflow/WorkflowScope.tsx`
- **仓库与连接**：`GitHubConnection.tsx`、`RepositorySettings.tsx`、`ProjectSettings.tsx`、`ProjectIntegrationBindings.tsx`、`WorkStandard.tsx`
- **执行监控与阅读**位于 `workflow/records/`，流程材料位于 `workflow/materials/`。与领域接入工作台共用 [Web Kit](../web/kit.md) 的 `WorkflowReadingPane`、`WorkflowMaterials`、`WorkflowExecutionDirectory` 和 `useRetainedReading`。
- **团队主管与人工审批**位于 `workflow/manager/`，由 `WorkflowTeamManager.tsx` 和 `WorkflowController.tsx` 装配主管操作、审批与反馈。主管自行规划的流程没有 Standard，也不在配置目录里，所以不显示「采用的规范」和「执行者与授权」，步骤与执行者在「工作流程」页查看。`PlanHistory.tsx` 只列规划理由、每次计划调整的原因和受影响步骤，以及返工前被替换的结果，没有这些内容时整节不显示。页面先是当前状态和要处理的事，再按时间先后列出采用的规范、计划说明与调整、审批历史和主管日志，各节内部也从早到晚排列。审批历史按审批的步骤命名，没有标题的受托决定取步骤名称（`decision-title.ts`），展开后显示当时的验收意见和理由。「需求」一节（`FeatureRequest.tsx`）在流程启动前显示在本页，启动后在「材料」页查看，只列需求原文、期望结果、范围、验收条件、交付内容和材料，写给 Agent 的约束、模型引用和实施上下文留在编辑表单里。已记录的编排轮次由 Web Kit 的 `WorkflowControllerRecords` 展示。

---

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

### 在途工作临时切换运行环境

对独立根流程，先接管当前主管并确认只剩未启动、已完成或已跳过的步骤。由人类使用 `workflow.change.preview` 预演单条 `{"type":"set_runtime","harness_ref":"…","model_ref":"…"}`，核对计划版本、影响范围及委托后，用相同的变更集和预演摘要执行 `workflow.change.apply`。转换保留原 Agent、技能、工具授权、输入、已完成交付与排队返工的检查点。预演不允许扩权或混入结构修订。确认新计划生效后用 `orchestration.resume` 携带 `runtime: "frozen"` 交接主管，并以实际会话的运行绑定验证。省略 `runtime` 会按项目当前配置恢复，替换这次临时切换，见[改项目配置后恢复](../design/workflow.md#改项目配置后恢复)。新建流程仍使用项目默认配置。
