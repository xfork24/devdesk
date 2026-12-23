# 领域包复用 L0 / L1 平台能力开发标准

本文规定在 DevDesk 上新建或迭代**业务领域包（L2）**与自带前端（L3）时，必须如何复用平台的 **L0 核心抽象**与 **L1 扩展能力**。该标准同时适用于人工开发者、内置团队（领域接入包与软件开发包），以及由软件开发包受托开发的外部业务领域包。

---

## 1. 分层职责与总体原则

| 层级 | 平台已提供的能力 | 新增领域包（L2 / L3）的职责 |
|---|---|---|
| **L0 平台核心** | 通用概念与权威状态机：`model`、`harness`、`sandbox`、`role`、`capability`、`agent`、`skill`、`tool`、`delivery_type`、`spec`、`workflow`、`standard`、步骤 Session / Round、Delivery 单份正文按引用传递、服务注册与跨包委托（`workflow.service` / `workflow.delegation.*`）、权限边界与冻结历史、个人经验与 RSI | **只声明与组合，不重写调度/状态机/权限/会话引擎**。业务流程通过 `workflow` + `standard` 表达，业务能力通过 `services` + `businesses` 注册 |
| **L1 能力扩展** | 可复用宿主原语与内置平台工具：文档解析与检查（`material.process`、`materials.capture`）、对象存储（`entities.create`、`entities.patch`）、规范预检（`spec.lint`）、工程扩展组（`engineering.git/1`、`engineering.tests/1`）、工作区扩展组（`core.workspace/1`）、OCR 等 | **按需在 `requires.extensions` 与权限声明中复用，不在 L2 重新实现文件解析、Git、测试运行器或基础工作区管理** |
| **L2 业务领域包** | 业务对象（`entity-types/`）、业务配置目录（`catalog/`）、受限领域处理器（`runtime/`）与领域服务契约（`domain.json`） | **仅实现该业务专有的领域模型、校验规则、业务计算与服务编排** |
| **L3 交互层** | 可选自带工作台页面（基于 `@devdesk/web-sdk` 与 `@devdesk/web-kit`），或外部业务平台经 L2 服务接口接入（静默或交互式） | **前后端分离、共用 L2 服务契约**；无 UI 服务声明 `workbench: false` |

**核心原则**：先查当前 Host 的 `capabilities --print/--describe` 与已签 `blueprint` 复用分工，能靠配置、Skill、Workflow、L0 工具和 L1 扩展解决的能力一律复用；确属通用底层缺口时上报平台（`method: "platform"`），**严禁在单个 L2 领域包中硬造或复制平台基础能力**。

---

## 2. 必须复用的七项 L0 / L1 规范

### 2.1 用版本化 Skill 管理岗位方法论（禁止在步骤内联冗长提示词）
- 角色职责写入 `role`，岗位方法论、输出约定、自检流程和领域规则沉淀为版本化 `skill`（推荐声明式 `.md` + `.json`）。
- 工作流中的**每一个 `agent` 步骤**必须显式声明 `required_skill_refs`，并在 `capability.skills` 中保持配套；`task_instructions` 保持精简（聚焦当前步骤的输入输出、范围与衔接条件），使 RSI 可以独立修订 Skill 而无需重写整条工作流。

### 2.2 所有可验收产物通过 Delivery + Spec 管理
- 步骤的每个输入/输出端口都必须绑定版本化 `delivery_type`（带确定 `content_schema` 与 `spec_refs`），并在 `agent` 步骤显式声明步骤级 `spec_refs`。
- 遵循**文件只保存一次、跨步骤/跨包按引用传递**：复用平台 `material.process`、`workflow.outputs.read` 与 Delivery 引用，不得在步骤消息、审批快照或接收项目中复制正文。
- 机器可判定规则进入 `content_schema`、`spec` 与 `operation_evidence`，避免只在自然语言提示词或测试脚本中写判据。

### 2.3 核心推理用 Agent，确定性操作用 L0/L1 工具与受限处理器
- 需求分析、建模、设计、开发、独立复核、验收判断等需要推理与业务权衡的步骤使用 `executor.type = "agent"` 并绑定明确 `role_ref`、`harness_permission_ref` 与 `sandbox_permission_ref`。
- 确定性动作（文件读取与解析、对象创建、规范预检、快照/Git/测试执行、包构建与发布）优先使用 L0 平台工具（`builtin-tool-*`）或声明的 L1 扩展工具，或写成零外部依赖的确定性领域处理器。

### 2.4 通过 L0 服务注册暴露和复用跨包能力
- 对外或跨包复用的业务能力统一在 `domain.json` 的 `services` 与 `businesses` 中声明输入/输出 Schema、交付模式（`none` / `interactive`）、文件规则与处理器绑定。
- 跨包协作统一经 L0 `workflow.service` / `workflow.delegation.*` 调用已授权服务，不硬编码特定包的内部状态或私有表。

### 2.5 最小权限声明与客户边界隔离
- 严格遵循最小权限原则：未使用的 `requires.rpc`、`requires.extensions` 与处理器权限一律不声明；只读步骤使用受限只读 Harness/Sandbox 权限，禁止无依据放开网络或写权。
- 外部客户领域包的业务数据、文件、个人经验、RSI 上下文与成本归属必须与运营团队（领域接入包、软件开发包等内置核心包）隔离，不得在共享提示词、公开错误码或跨客户产物中泄漏原始文件、内部编号或留验答案。

### 2.6 面向未来多进程 / 多机部署的位置无关契约
- 服务输入/输出、文件引用、回调与取消均通过逻辑服务标识、版本号、Delivery/文件引用与内容摘要传递，不依赖本机绝对路径、进程内对象或共享本地目录。

### 2.7 L3 前端复用 Web SDK / Web Kit 契约
- 自带工作台页面统一通过 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 接入，遵守 `scripts/check/check-web-boundaries.mjs` 与 `sdk/domain/eslint.mjs` 边界守卫；无需内置页面的领域服务不强制提供前端入口。

---

## 3. 受托研发（领域接入包 → 软件开发包）的强制传递要求

当领域接入包通过 `sdk.domain-package.v2` 委托软件开发包开发或升级业务领域包时，必须自动并显式传递上述复用要求：

1. **接入侧（`domain-onboarding`）**：在 `blueprint`（D01–D12）中区分复用项（`reference` / `configuration` / `skill` / `workflow`）、L2 领域开发增量（`domain`）与平台缺口（`platform`）；发单时在 `scope`、`constraints` 中明确复用边界。
2. **平台投影（Host `contract.rs`）**：向受托 Feature 的 `implementation_context` 自动注入实时 `platform` 能力摘要（`domain_protocol`、`package_format`、L0 通用概念、已注册 L1 扩展组、可复用平台处理器）与脱敏后的 `blueprint_scope`（`reused` / `domain` / `platform_gaps`），并附带显式复用指导。
3. **研发侧（`software-development` 当前功能开发工作流）**：
   - **需求分析（PRD）**：对照 `platform` 与 `blueprint_scope` 明确哪些能力直接复用 L0/L1/SDK、哪些由 L2 新建，发现 L0/L1 缺口须回传确认；
   - **架构设计**：优先组合 L0 概念（Skill / Delivery / Spec / Workflow / Role / Service Registry）与 L1 扩展/平台工具及 `@devdesk/domain-sdk` 声明式契约，最小权限声明；
   - **任务规划**：只为 `blueprint_scope.domain` 增量与声明式接入拆建 Task，禁止拆出重复实现 L0/L1 平台能力的任务。

---

## 4. 新领域包上线前自查清单

- [ ] 是否核对过目标 Host 的 `capabilities --describe`，未在 L2 重复实现已有 L0/L1 能力？
- [ ] 所有 `agent` 步骤是否显式绑定了 `role_ref`、`required_skill_refs`、`spec_refs`、`harness_permission_ref` 与 `sandbox_permission_ref`，且步骤 `task_instructions` 保持精简？
- [ ] 所有可验收输出是否使用版本化 `delivery_type` + `spec_refs`，文件均按引用传递？
- [ ] `domain.json` 中的 `requires.rpc`、`requires.extensions` 与 `runtime.handlers` 是否满足最小权限？
- [ ] 若包含对外/跨包能力，是否通过 `services` / `businesses` 标准服务契约注册，且与运营方数据、经验及成本边界隔离？
- [ ] 是否通过 `devdesk-domain check`、`./scripts/check/check-defaults.sh`、`node scripts/check/check-web-boundaries.mjs` 与 `./scripts/check/check-architecture.sh`？
