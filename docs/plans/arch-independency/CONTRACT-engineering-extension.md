# 工程扩展模块契约与迁移设计（P4 / M-0）

| 项 | 内容 |
|---|---|
| 状态 | **已确认（2026-11-29 按推荐方案拍板：双 crate、纯对象写入、M-5 同步提炼 `WorkflowInstanceView`、v64 不兼容旧 v63 项目库）** |
| 日期 | 2026-11-29 |
| 所属计划 | [架构独立性改造](PLAN.md) P4（WS8 + N-9） |
| 关联契约 | [目标内核 SDK 契约](../../design/kernel-sdk.md)、[目标 Web SDK 契约](../../design/web-sdk.md) |
| 基线版本 | `devdesk` `0.6.0`、全局库 v25、项目库 v63（门禁 0–3 均已通过） |

---

## 1. 目标与边界

P3 已通过第二个领域（`ecommerce-outbound`）验证协议核心、领域对象、通用证据门禁与目标 Web SDK 可以在零工程依赖下完整运行。P4 的目标是将当前仍留在内核 crate（`crates/domain`、`crates/core`、`crates/adapters`、`crates/host`）中的软件工程专有能力彻底迁出为**内置工程扩展模块**，完成架构独立性的最后一块核心拼图：

1. 内核 crate（`devdesk-domain`、`devdesk-core`、`devdesk-adapters`）的非测试代码不再包含工程概念、工程工具字面量、工程适配器实现及 `Feature`/`Task` 内核模型。
2. 工程能力（Git、GitHub PR、项目测试执行、代码工作区）通过通用扩展模块注册接口接入内核；未声明对应扩展组的领域包（如 `ecommerce-outbound`）无法调用工程处理器或工程 RPC。
3. `Feature`、`Task` 成为 `software-development` 领域包的对象类型；内核工作流归属收敛为 `project` 与 `domain_entity` 两种。
4. 新增内核通用平台工具 `entities.create`（`N-9`），取代 `tasks.create`。
5. 严格遵守 [PLAN.md](PLAN.md) 0.5 节与 Harness 扩展计划的 11 处交叠规则，不迁移 Harness 协议模块与 `jsonl.rs`。

---

## 2. Crate 划分（PLAN U8）

推荐沿既有四层架构（`domain` -> `core` -> `adapters` -> `host`）新增两个内置工程扩展 crate：

```mermaid
flowchart TD
    Host["crates/host（组合根）"]
    Core["crates/core（领域无关应用引擎）"]
    Domain["crates/domain（领域无关核心类型）"]
    Adapters["crates/adapters（SQLite / Artifact / Harness / DomainPackages）"]
    Eng["crates/engineering（工程扩展类型、规则、处理器编排）"]
    EngAdapters["crates/engineering-adapters（CliGit / GitHub PR / CommandTests）"]

    Host --> Core
    Host --> Adapters
    Host --> Eng
    Host --> EngAdapters
    EngAdapters --> Eng
    EngAdapters --> Core
    EngAdapters --> Domain
    Eng --> Core
    Eng --> Domain
    Adapters --> Core
    Adapters --> Domain
    Core --> Domain
```

| Crate | 归属内容 | 依赖方向 |
|---|---|---|
| `crates/domain` | 纯领域无关核心类型：配置源、会话、回合、工作流、权限、对象、证据门禁、错误与通用端口值类型 | 无工程类型 |
| `crates/core` | 领域无关应用引擎：工作流状态机、配置发布、权限编译、领域对象、通用证据门禁、`ExtensionModule` 注册表、`entities.create` | 无工程依赖，无工程词表 |
| `crates/adapters` | 通用基础设施：SQLite 存储（全局库 v25 + 项目库 v64）、文件 Artifact、DomainPackages 运行时、Docker 通用沙箱、**全部 Harness 协议模块与 `jsonl.rs`** | 无工程依赖 |
| `crates/engineering`（新增） | 工程类型（`GitContext`、`Workspace`、`CodeLocation`、`RepositoryOperation`、`RepositoryReceipt`、`TestRecipe`、`TestRunner`、`ProjectTestDiscovery`、`PullRequest*`、`AdvanceObservation`、`WorktreeKind`）、`engineering.git/1` 与 `engineering.tests/1` 扩展组定义、工程平台处理器业务规则、受保护路径 `.git` 声明 | 依赖 `devdesk-domain`、`devdesk-core` |
| `crates/engineering-adapters`（新增） | `CliGit`、GitHub PR 适配器、`CommandTests`、工程工作区同步/预检、工程扩展模块工厂 | 依赖 `devdesk-domain`、`devdesk-core`、`devdesk-engineering`（按需复用 `devdesk-adapters` 通用基础工具） |
| `crates/host` | 组合根：启动时装配内核 + 注册内置 `devdesk-engineering` 扩展模块；按项目所属领域包声明的 `requires.extensions` 开放对应工程路由与处理器 | 组装全部 crate |

### 明确留在内核的文件（遵守 PLAN 0.5）

- `crates/adapters/src/harness/`（Codex、DSH、Pi 等全部 Harness 协议实现）与 `jsonl.rs` **绝不迁移**。
- `managed_adapter_identity` 的哈希输入文件集合：若 M-3 移动了其中任何属于工程适配器的文件，必须同步更新其路径；未移动的 Harness 协议与 `schemas/rpc.schema.json` 路径保持不变。

---

## 3. 模块注册接口与扩展点（M-1 & M-3）

### 3.1 取代常量表的 `ExtensionRegistry`（M-1）

当前 `crates/core/src/platform_tools.rs` 维护静态常量数组 `PLATFORM_HANDLERS`（55 项），`crates/core/src/extensions.rs` 硬编码 `EXTENSION_GROUPS`（`engineering.git/1`、`engineering.tests/1`）。M-1 将二者统一改为**模块注册机制**：

```rust
pub trait ExtensionModule: Send + Sync {
    fn descriptor(&self) -> ExtensionDescriptor;
    fn execute_handler(
        &self,
        ctx: &ExtensionContext<'_>,
        handler: &str,
        request: &PlatformToolRequest,
    ) -> Result<PlatformPlan>;
    fn provide_core_input(
        &self,
        ctx: &ExtensionContext<'_>,
        input_name: &str,
        selection: Option<&Value>,
    ) -> Result<Value>;
    fn provide_workflow_input(
        &self,
        ctx: &ExtensionContext<'_>,
        input_name: &str,
    ) -> Result<Value>;
    fn reconcile_execution(
        &self,
        ctx: &ExtensionContext<'_>,
        strategy: &str,
        execution: &StepExecution,
    ) -> Result<ReconciliationOutcome>;
}
```

`ExtensionDescriptor` 声明该模块的全部契约元数据：

| 字段 | 说明 |
|---|---|
| `id`、`version` | 如 `engineering.git` / `1`、`engineering.tests` / `1` |
| `handlers: Vec<RegisteredHandler>` | 处理器名、输入/输出 Schema、语义属性 `ToolSemantics`（见第 4 节） |
| `core_inputs: Vec<&'static str>` | 如 `engineering.git.head`、`engineering.git.snapshot` |
| `hooks: Vec<Hook>` | 如 `worktree_branch`、`pull_request_creation`、`test_discovery` |
| `resources: Vec<&'static str>` | 如 `reporters` |
| `provided_inputs: Vec<&'static str>` | 如 `test_configuration` |
| `protected_workspace_paths: Vec<&'static str>` | 受保护元数据路径，工程扩展登记 `[".git"]` |
| `catalog_sources` | 随扩展发布的源定义目录（对应 `kernel/engineering/`） |

- 内核核心处理器（`spec.lint`、`project.*`、`configuration.*`、`workflow.*`、`materials.capture`、`entities.create`）由 `devdesk-core` 内置注册；
- `Capabilities::current()`（供 `/capabilities` 与安装期协商使用）改为从 `ExtensionRegistry` 汇总内核处理器与已注册扩展组，彻底消除硬编码常量表。

### 3.2 工作区受保护路径按来源登记（PLAN 0.5 交叠点）

当前三处硬编码 `[".git", ".codex", ".agents"]`：
- `crates/domain/src/permission.rs:256`
- `crates/adapters/src/docker.rs:1067`
- `crates/adapters/src/permissions.rs:119`

M-3 统一改为单一汇聚入口 `protected_workspace_paths(harness_provider, active_extensions)`：
- 内核 Harness 层按 provider 登记自身受保护目录（如 `.codex`、`.agents` 及 Harness 计划后续新增目录）；
- 扩展模块通过 `ExtensionDescriptor::protected_workspace_paths` 登记自身目录（`engineering.git/1` 登记 `.git`）；
- 未启用 `engineering.git/1` 的领域项目（如 `ecommerce-outbound`）仅保护激活 Harness 的目录，不携带 `.git` 工程假设。

---

## 4. 工具语义属性化（M-2）

当前 `crates/core/src/` 中存在多处对工具/处理器名称字面量的分支判断（`workspace.current`、`workspace.snapshot`、`workspace.checkpoint`、`workspace.target`、`tests.run`、`tests.project`、`git.source.publish`、`git.delivery.open`、`git.delivery.merge`、`git.candidate`、`git.advance`、`git.publish`、`tasks.create`、`tasks.complete`）。

M-2 将这些分支全部抽象为正交的 `ToolSemantics`（由处理器注册表提供并在冻结工具锁中保留）：

| 属性 | 取值 | 替代的硬编码判断 |
|---|---|---|
| `effect_class` | `ReadOnly` / `LocalState` / `ExternalEffect` / `IdempotentPublish` | 区分只读观测、本地提交与外部不可逆副作用（决定是否写入 `platform_effect_intent` 与强制对账） |
| `runtime_lease` | `None` / `IsolatedContainer` | 替代对 `tests.run`、`tests.project` 需要沙箱实例与租约的硬编码检查 |
| `workspace_mode` | `None` / `Read` / `Write` / `Checkpoint` | 替代对 `workspace.current`、`workspace.snapshot`、`workspace.checkpoint`、`workspace.target` 的名字判断 |
| `reconciliation_handler` | `Option<&'static str>` | 替代对 `git.source.publish` / `git.delivery.*` / `tests.*` 恢复路径的 `match name` 分派，转交对应 `ExtensionModule::reconcile_execution` |
| `checkpoint_preservation` | `bool` | 替代返工时对 `workspace.checkpoint` 保留物理工作区检查点的特判 |

核心工作流引擎（`crates/core`）在 M-2 完成后不再出现任何工程工具名字面量。

---

## 5. `Feature` / `Task` 对象化与 `entities.create`（M-4 & N-9）

### 5.1 内核归属收敛

- 内核只保留两种工作归属：`project`（项目根）与 `domain_entity`（领域对象）。
- 删除 `crates/domain` 中的 `Feature`、`Task` 结构体及 `EngineeringState.features` / `EngineeringState.tasks` 集合；`Session`、`WorkflowInstance`、`ConversationTurn` 统一用 `owner_id` + `project_id` 标识归属，移除 `feature_id` / `task_id` 专有字段。

### 5.2 软件开发包对象类型定义（M-5）

在 `plugins/software-development/entity-types/engineering.json` 中定义两类核心领域对象：

| 对象类型 | 关系 | 绑定工作流与交付 |
|---|---|---|
| `software-development.feature:1` | 无 | 绑定需求/特性交付工作流（输入 port `feature`，承载原 Feature 的 `title`、`summary`、`target_branch`、`repository_ref` 等结构化摘要） |
| `software-development.task:1` | `feature` -> `software-development.feature:1`（基数 `1..1`） | 绑定任务实现/验收子工作流（输入 port `task`，承载原 Task 的 `title`、`scope`、`acceptance_criteria`、`order` 等字段） |

### 5.3 通用平台工具 `entities.create`（N-9）

为替代原 `tasks.create` 并惠及所有领域（如电商或其他多对象分解场景），内核新增通用平台处理器 `entities.create`（`kernel/core/tools/builtin-tool-entities-create-v1.json`，`implementation: "platform"`）：

- **输入 Schema**：
  ```json
  {
    "type": "object",
    "additionalProperties": false,
    "required": ["items"],
    "properties": {
      "items": {
        "type": "array",
        "minItems": 1,
        "maxItems": 64,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["type_ref", "data"],
          "properties": {
            "key": { "type": "string", "minLength": 1, "maxLength": 64 },
            "type_ref": { "type": "string", "minLength": 1, "maxLength": 128 },
            "data": { "type": "object" },
            "relations": {
              "type": "object",
              "additionalProperties": {
                "type": "array",
                "items": { "type": "string" }
              }
            }
          }
        }
      }
    }
  }
  ```
- **关系占位符**：`relations` 值中允许使用 `"$owner"` 指向当前工作流的归属对象 ID（内核在提交前自动展开并按目标对象类型的 `relations` 规则校验类型、基数与无环性）。
- **权限与约束**：
  - `type_ref` 必须属于当前项目活动领域包已声明的对象类型；
  - 单条 `data` 经该对象类型的 JSON Schema 校验且序列化体积 `<= 16 KiB`；
  - 工作流步骤必须在 `harness_permission_ref` / 工具授权中显式包含 `builtin-tool-entities-create:1`，且可选通过策略限定允许创建的 `type_ref` 白名单；
  - 写入的对象自动携带 `origin` 溯源元数据（`root_id`、`execution_id`、`tool_call_id`、`owner_id`），不可被后续 `domain.entity.put` 覆写。
- **幂等与原子性**：
  - 每条对象的 ID 由 `uuid_v5(namespace, (execution_id, tool_call_id, item.key_or_index))` 确定性派生；
  - 全部 `items` 在同一 SQLite 事务中与 `platform_call` 回执原子提交；重试或重放返回完全一致的 `{ created: [{ id, key, type_ref, revision }] }`。

### 5.4 旧接口替代对照（不保留兼容层）

| 移除的内核接口 / 表 | 替代方案 | 迁移方式 |
|---|---|---|
| `feature.create` / `feature.update` / `features` 表 | `domain.entity.put`（`software-development.feature:1`） | 纯对象写入与分支/worktree 初始化解耦；worktree 由工作流首步在 `engineering.git/1` 下按需准备 |
| `tasks.create` / `tasks` 表 | 内核平台工具 `entities.create`（`software-development.task:1` + `relations: { feature: ["$owner"] }`） | 规划 Agent 或工具步骤直接调用 `entities.create` 批量创建任务对象 |
| `tasks.complete` | 工作流完成交付 + `query.domain.entities` 的 `workflow` 状态摘要 | 任务完成事实即对应工作流实例完成及其封存交付 |
| `query.feature_branches` | `query.domain.entities` + `software-development` 领域只读处理器（声明 `core: "domain.entities"` 与 `engineering.git.head`） | 分支队列页作为标准软件开发领域页经 SDK `request` / `invoke` 读取 |

### 5.5 项目库版本升级与冻结历史恢复

- **项目库版本**：`PROJECT_SCHEMA_VERSION` 由当前 **63 提升至 64**（`sql/project/schema.sql` 移除 `features`、`tasks` 表及 `feature_id`/`task_id` 专有列/索引）。
- **全局库版本**：保持 **25** 不变（遵循 [PLAN.md](PLAN.md) U10）。
- **旧数据集策略**：按不兼容决策，v64 Host 拒绝打开 v63 及更旧的项目库并提示归档重建，不编写旧项目库迁移代码；同时移除 P2 T-6 暂留的 `tests/fixtures/configuration/retired-engineering.json` 中依赖旧 `Feature`/`Task` 表的夹具。
- **v64 在途执行恢复保证**：新项目库上基于 `domain_entity` 启动的工作流，在 Host 重启、进程中断、人工取消、步骤返工与对账恢复路径上，均完全依赖 `governance_records` 中的 `domain_workflow_binding`、`workflow_instance` 与 `platform_effect_intent` 恢复；M-4 必须附带覆盖“重启恢复 + 返工 + 并发提交”的端到端测试。

---

## 6. 软件开发包重发、组件提炼与守卫收紧（M-5 & M-6）

1. **软件开发包重发（M-5）**：
   - 更新 `plugins/software-development/entity-types/engineering.json`、配置源工作流与工具引用（`tasks.create` -> `entities.create`）；
   - 将分支队列与特性/任务工作台改接 `query.domain.entities` 与 `domain.entity.put`；
   - 顺势解决 P3（E-9）登记的 [U11](PLAN.md#7-未决问题)：去除 `WorkflowInstanceView` 中残留的 `feature_id` / `sd-` 耦合，提炼至 `@devdesk/web-kit`，供 `software-development` 与 `ecommerce-outbound` 共用。
2. **内核工程词表守卫（M-6）**：
   - 在 `scripts/check/check-architecture.py` 新增规则：扫描 `crates/domain/src`、`crates/core/src`、`crates/adapters/src` 的非测试代码，禁止命中人工维护的工程词表（如 `Feature`、`Task`、`GitContext`、`PullRequest`、`Worktree`、`TestRecipe`、`feature_branches`、`engineering.git`、`engineering.tests` 等），以零例外通过。
   - 门禁 4 验证：`ecommerce-outbound` 在未声明工程扩展组时完整通过门禁 3，且尝试调用任何 `engineering.*` 处理器会被安装期与运行期双重拒绝；`software-development` 完整通过既有真实交付验收与全量浏览器测试。

---

## 7. 分步实施顺序

1. **M-0（当前）**：本契约评审确认。
2. **M-1**：落地 `ExtensionRegistry` / `ExtensionModule` 与动态能力目录（行为等价，先保留现有实现挂载）。
3. **M-2**：引入 `ToolSemantics`，清空 `crates/core` 中的工程工具名字面量。
4. **M-3**：新建 `crates/engineering` 与 `crates/engineering-adapters`，迁出工程类型、业务编排与适配器；收敛受保护路径白名单；核对 `managed_adapter_identity`。
5. **M-4 + N-9**：落地 `entities.create`；移除内核 `Feature`/`Task` 类型、表与旧 RPC；项目库升至 v64；验证在途冻结执行恢复。
6. **M-5**：重发 `software-development` 领域包（对象化 `feature`/`task`、更新流程与领域页面，提炼 `WorkflowInstanceView` 至 `@devdesk/web-kit`）。
7. **M-6 + D-1**：启用内核工程词表守卫（零命中），执行门禁 4 全量回归并出具 P4 执行报告。

---

## 8. 需确认的关键决策点

在开始 M-1 编码前，请确认以下四项设计选择（括号内为本草案推荐方案）：

1. **工程 Crate 划分**：新增 `crates/engineering` + `crates/engineering-adapters` 两个 crate（推荐，对齐现有分层并保证 `crates/engineering` 纯业务逻辑不依赖外部 CLI/HTTP），还是合并为单个 `crates/engineering`？
2. **`feature.create` 的 worktree 初始化时机**：改为 `domain.entity.put` 纯写入对象，分支与 worktree 由工作流首步在 `engineering.git/1` 下初始化（推荐，对象写入零副作用），还是希望在扩展中增加对象创建后钩子？
3. **`WorkflowInstanceView` 提炼至 `@devdesk/web-kit`**：随 M-5 一并完成（推荐，直接关闭 P3 E-9 登记的 U11，让电商出库与软件开发共用标准工作流视图），还是延后至 P5？
4. **v63 项目库不兼容策略**：按 PLAN 0.2/U10 既定决策，项目库升至 v64 后拒绝打开 v63 项目库并提示归档重建、不写兼容层（推荐），是否维持不变？
