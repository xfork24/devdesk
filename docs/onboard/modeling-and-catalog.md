# 业务建模与配置目录

完成最小骨架后，真正的领域插件需要回答两个核心问题：**业务数据结构是什么**（对象类型与关系），以及**业务如何运转**（配置目录、角色、工具、规范与工作流）。

DevDesk 内置了两个典型参考插件，分别代表两档复杂度：

| 参考插件 | 依赖层级 | 核心特征 | 适合对照的场景 |
|---|---|---|---|
| **[电商出库 `ecommerce-outbound`](../plugins/ecommerce-outbound.md)** | 仅 L0 / L1（`extensions: []`） | 零工程扩展依赖；7 种业务对象、3 条串联工作流（下单 → 库房 → 物流）、13 个只读处理器与 3 道 `operation_evidence` 门禁 | 绝大多数行业业务插件（审批、履约、客服、财务、运维等）的**首选模板** |
| **[软件开发 `software-development`](../plugins/software-development.md)** | L0 / L1 + L2（`engineering.git/1`、`engineering.tests/1`） | 声明扩展钩子（`worktree_branch`、`pull_request_creation`、`test_discovery`）、`project_connection`、子流程编排与 `rework_policies` 评审返工 | 需要深度接入代码仓库、分支/PR 与自动化测试的工程类领域 |

建议优先研读 [`plugins/ecommerce-outbound/domain.json`](../../plugins/ecommerce-outbound/domain.json) 作为日常蓝本；需要工程扩展时再对照 [`plugins/software-development/domain.json`](../../plugins/software-development/domain.json)。

---

## 1. 领域包目录结构与源 → ZIP 映射

一个完整业务领域包的标准目录布局如下：

```text
my-domain/
├── domain.json                # 声明包标识、版本、依赖、处理器、UI、assets、exclude
├── entity-types/              # 领域对象类型与工作流绑定（经 assets 映射进包）
│   └── core.json
├── catalog/                   # 源定义目录（构建时编译为包内 configurations/）
│   ├── manifest.json          # 收录全部源定义清单
│   ├── defaults.json          # 领域默认绑定（含 role_agent_bindings）
│   ├── usage-index.json       # 可选：提交进仓库的引用索引（用 --write 刷新）
│   ├── roles/
│   ├── skills/                # 可含配套 .md 文件，由 body_file 内联
│   ├── capabilities/
│   ├── agents/
│   ├── tools/
│   ├── permissions/profiles/
│   ├── specs/
│   ├── deliveries/
│   ├── workflows/
│   └── standards/
├── runtime/
│   └── worker.mjs             # 纯 ESM 处理器入口
├── schemas/                   # 可选：供 domain.json 通过 {"$file": "..."} 引用的 Schema
├── ui/
│   ├── contributions.json     # 与渲染器无关的页面/投影声明
│   └── web/
│       └── my-domain.css      # 手写样式（全部选择器带 style_prefix）
├── web/                       # Web 源码（放入 exclude，不直接打入 ZIP）
└── build.py                   # 可选：一键构建前端 + 打包 ZIP 脚本
```

| 源目录维护内容 | 构建进 ZIP 后的位置与处理 |
|---|---|
| `domain.json` | 补全 `format`、`domain_protocol`、`requires.handlers`、`$file` 展开与逐文件 SHA-256，写出为根目录 `manifest.json` |
| `catalog/` | 编译为 `configurations/`（含内联后的各源修订、`manifest.json`、`defaults.json` 与 `usage.json`）；原始 `catalog/` 不直接拷贝 |
| `entity-types/` | 通过 `domain.json` 中的 `assets` 映射到 `configurations/entity-types/` |
| `schemas/` | 仅在打包时被 `{"$file": "..."}` 读取并内联到 `manifest.json`，不原样进入 ZIP |
| `web/`、`build.py` | 列入 `exclude`，跳过打包；Vite 构建产物通过 `--asset <dir>:ui/web` 合并到包内 `ui/web/` |

---

## 2. 设计领域对象（`entity-types/`）

### 路径约束与 `assets` 映射

`domain-package.schema.json` 规定 `manifest.entity_types` 必须匹配正则 `^configurations/entity-types/.+[.]json$`。

因此有两种写法，**推荐第二种**（与两个内置插件一致，保持源目录清晰）：

1. 直接在源码中创建 `configurations/entity-types/my-domain.json`。
2. 在源码中放到 `entity-types/my-domain.json`，同时在 `domain.json` 中声明 `assets` 映射：

```json
{
  "entity_types": "configurations/entity-types/my-domain.json",
  "assets": [
    {
      "directory": "entity-types",
      "prefix": "configurations/entity-types"
    }
  ]
}
```

> 若只写了 `"entity_types": "entity-types/my-domain.json"`，`devdesk-domain check` 会直接报 Schema 路径不匹配错误。

### 对象 Schema、关系与 `owner_relations`

对象类型文件顶层以 `<domain-id>.<type>:<revision>` 为键（最多 32 个类型），每个类型包含四部分：

- **`name`**：中文或业务可读名称。
- **`schema`**：`type: "object"` 的 JSON Schema，由 Host 在 `domain.entity.put` 与工作流交付提交时强制校验。
- **`relations`**（可选）：声明指向本项目内其他对象的关系（键名、目标类型 `target`、`min_items`、`max_items`）。Host 强制校验类型、基数与**全图无环**；被引用的对象受删除保护。
- **`workflows`**（可选）：声明该对象可启动的**确切 Workflow 修订**、对象数据喂给哪个 `input` 端口、工作流完成时哪些 `outputs` 端口自动提交为新的领域对象，以及 `owner_relations`。

以电商出库的「订单 → 销售订单」为例：

```json
{
  "ecommerce-outbound.order:1": {
    "name": "订单",
    "schema": { "type": "object", "required": ["order_number"], "properties": {} },
    "workflows": {
      "ecommerce-outbound.workflow-order-placement:2": {
        "input": "order",
        "outputs": {
          "sales_order": "ecommerce-outbound.sales-order:1"
        },
        "owner_relations": {
          "sales_order": ["order"]
        }
      }
    }
  },
  "ecommerce-outbound.sales-order:1": {
    "name": "销售订单",
    "relations": {
      "order": {
        "target": "ecommerce-outbound.order:1",
        "min_items": 1,
        "max_items": 1
      }
    },
    "schema": { "type": "object", "required": ["sales_order_no"], "properties": {} }
  }
}
```

**`owner_relations` 的作用**：当 `workflow-order-placement:2` 完成时，Host 会在同一数据库事务中用已接纳的 `sales_order` 产物创建新的 `ecommerce-outbound.sales-order:1` 对象，并自动把它的 `order` 关系指向触发本次流程的原 `order` 对象 ID。安装时 Host 会严格核对：
- `owner_relations` 的每个键必须存在于 `outputs` 中；
- 声明的每个关系名必须在目标对象类型的 `relations` 中存在，且其 `target` 等于当前归属对象类型、`min_items <= 1`。

工作流提交产出的对象受内核保护，不能被人工调用 `domain.entity.put` 覆盖或直接 `domain.entity.delete`，确保审计链完整。

---

## 3. 组织配置目录（`catalog/`）

配置源体系采用**不可变修订 + 显式引用**模型：所有引用均写作 `identity:revision`（如 `my-domain.role-reviewer:1`），工作流启动时冻结整棵配置依赖树。概念详述见 [配置与冻结](../design/configuration.md)。

### 源类型全景与命名空间规则

| 源类型 | 职责 | 推荐来源 |
|---|---|---|
| `role` | 声明岗位职责与行为准则 | 领域包以 `{id}.` 命名空间发布 |
| `skill` | 沉淀岗位作业指导书与约束清单（常用 `body_file` 外置 `.md`） | 领域包发布 |
| `tool` | 声明平台工具采用关系或本包 `implementation: "domain"` 工具 | 内核 `builtin-` / 工程 `engineering-` 直接采用；自有工具由领域包发布 |
| `permission_profile` | 约束 Agent/步骤的读写与工具权限范围 | 领域包发布（如只读、起草、审核）或采用 `builtin-` |
| `capability` | 组合 Model、Harness、Sandbox、Skills 与允许采用的 Tools | 领域包发布 |
| `agent` | 把确切 Role 修订与确切 Capability 修订绑定 | 领域包发布 |
| `spec` | 定义产物格式与内容检查规则（支持 `spec.lint`） | 领域包发布 |
| `delivery_type` | 定义工作流输入/输出端口的产物类型、允许来源与绑定的 `spec_refs` | 领域包发布 |
| `workflow` | 编排阶段、步骤、端口连线、条件、人工确认、返工与证据门禁 | 领域包发布 |
| `standard` | 固定入口工作流集合（`root_workflow_refs`）及其规范基线 | 领域包发布 |
| `model` / `harness` / `sandbox` / `model_provider` / `model_catalog` | 模型与运行环境基础设施 | 通常留空 `[]`，直接采用内核 `builtin-*` 源 |

> **软约定**：建议每个业务领域都在包内提供自己的 Role、Capability、Agent、Delivery、Spec、Workflow 和 Standard，并在前端提供角色讨论与配置页。

### `catalog/manifest.json` 的三条硬规则

1. **禁止未收录文件**：`catalog/` 目录下**不能有任何未登记的孤儿文件**。目录内每个文件都必须是 `manifest.json` 自身、`defaults`、`usage_index`、`types.*` 列出的源 JSON，或某个源 JSON 通过 `*_file` 引用的正文文件。哪怕多放一个临时 `.md` 或 `.bak`，`devdesk-domain check` 都会报 `catalog/<path> 没有被 manifest.json 收录`。
2. **`*_file` 正文自动内联**：在任意源定义的 `data` 中，凡是以 `_file` 结尾的字段（如 `"body_file": "order-review.md"` 或 `"schema_file": "order-schema.json"`），SDK 打包时会按**相对该源 JSON 文件的路径**读取正文，删除 `*_file` 键并写回去掉后缀的字段名（`body` / `schema`）。若正文去空白后以 `{` 开头，会自动 `JSON.parse` 为对象，否则以纯字符串内联。
3. **`usage_index` 保持同步**：若在 `catalog/manifest.json` 中声明了 `"usage_index": "usage-index.json"`，每次增删改配置引用后都需执行：

```bash
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" check "$DEMO_DOMAIN" --write
```

该命令会按统一算法重新计算引用索引并写回源文件，确保 `check` 和 CI 校验一致。

### `catalog/defaults.json` 与 `role_agent_bindings`

`catalog/defaults.json` 为项目提供开箱即用的默认绑定（项目或单次工作配置优先，包默认值补齐）：

```json
{
  "workflow_ref": "ecommerce-outbound.workflow-order-placement:2",
  "standard_ref": "ecommerce-outbound.standard-outbound-fulfillment:3",
  "model_ref": "builtin-model-gpt-6-2-sol-high:1",
  "harness_ref": "builtin-harness-codex-managed:2",
  "sandbox_ref": "builtin-sandbox-docker:2",
  "capability_ref": "ecommerce-outbound.capability-order-reviewer:3",
  "role_agent_bindings": {
    "ecommerce-outbound.role-order-reviewer:1": "ecommerce-outbound.agent-order-reviewer:3",
    "ecommerce-outbound.role-outbound-manager:2": "ecommerce-outbound.agent-outbound-manager:4"
  },
  "harness_permission_ref": "ecommerce-outbound.permission-read:1",
  "sandbox_permission_ref": "builtin-permission-sandbox-full-access:2",
  "orchestration": { "mode": "agent" },
  "orchestrator_role_ref": "ecommerce-outbound.role-outbound-manager:2"
}
```

**调度模式选择**：
- **`rust` 调度**：纯确定性推进，不依赖经理 Agent；适合前期联调、无模型环境或完全固定的流程。
- **`agent` 调度**：需要工作流声明 `orchestrator_role_ref`、`role_agent_bindings` 绑定到具体 Agent，且所选 Harness 支持原生编排工具。

---

## 4. 编排工作流（`workflow`）

DevDesk 工作流采用 `schema_version: 6`，通过 `stages` 分组、`steps` 声明有向无环图（DAG）、`inputs`/`outputs` 强类型绑定 `delivery_ref`，并以 `completion` 定义完成条件。完整执行语义见 [工作流与确认](../design/workflow.md)。

### 四类步骤执行器与常见模式

1. **`tool` 步骤**：调用平台工具或本包 `implementation: "domain"` 领域工具，通过 `arguments` 绑定上游端口，通过 `output_mapping`（JSON Pointer，空串 `""` 表示整个返回值）映射到输出端口。适合确定性校验、计算、数据组装与状态产出。
2. **`agent` 步骤**：绑定 `role_ref`、`harness_permission_ref`、`required_skill_refs`、`spec_refs`、`task_instructions` 与 `budget`（`max_turns`、`timeout_seconds`、`retry_limit`）。
   - **向人工请求补充信息（`needs_input`）**：在 `task_instructions` 中约定当缺少人工事实（例如修正地址或录入物流扫描事件）时返回 `needs_input`，流程会暂停在等待输入状态，人工提交后再续跑。
   - **人工确认门（`"confirmation": "human"`）**：加在步骤上（`agent` 或 `tool` 步骤均可），步骤产出后必须经人工确认签署才会放行下游步骤，且签署记录会进入 `operation_evidence` 供验证器查验。
3. **条件步骤（`condition`）**：例如物流配送流程中的异常处置步骤，仅在 `track` 输出的 `/has_exception` 等于 `true` 时执行，否则合法进入 `skipped`：

```json
"condition": {
  "op": "equals",
  "source": {
    "step": "track",
    "port": "tracking_timeline",
    "pointer": "/has_exception"
  },
  "value": true
}
```

4. **`workflow`（子流程）与 `control` 步骤**：复杂分层任务（如软件开发中的 Feature 拆分多个 Task）可通过子流程执行器嵌套；控制步骤用于汇合与控制流。

### 返工策略（`rework_policies` & `review_policies`）

当你的流程包含“实施 → 独立评审 → 不通过打回重写”闭环时，可在工作流顶层声明 `rework_policies` 与 `review_policies`（参考 `software-development` 的任务开发流程）：

```json
"rework_policies": {
  "task_implementation": {
    "entry_step": "implementation",
    "allowed_targets": [
      "producer_step",
      "after_confirmed_checkpoint",
      "child_workflow"
    ],
    "max_reworks": 5
  }
},
"review_policies": {
  "review": {
    "review_step": "review",
    "rejected_when": {
      "op": "equals",
      "source": { "step": "review", "port": "result", "pointer": "/approve" },
      "value": false
    },
    "rework_policy": "task_implementation",
    "allow_human_approval": true
  }
}
```

- 声明策略后，带结构化评审结果的驳回可经 `workflow.rework.preview` 预览影响范围再执行返工，并受 `max_reworks` 上限保护。
- 未声明评审策略的简单流程，操作者仍可通过 `workflow.step.rework` 手动打回指定步骤。

### 证据门禁（`operation_evidence`）

任何关键写入工具步骤或工作流 `$completion` 之前，都可以声明 `operation_evidence` 合同，将内核封存的上游步骤产物与人工确认记录交给本包 `verifier` 处理器裁决。详细写法与约束见下一篇 **[处理器、工具与证据门禁](./runtime-handlers.md)**。

### L2 扩展工作流输入（`provided_by`）

若领域包依赖 `engineering.tests/1`，可在工作流输入端口声明 `"provided_by": "engineering.tests/1"`（例如 `test_configuration`），由 Host 在启动时自动注入项目测试配置，调用方无需也无法伪造该输入。普通业务包（L0/L1）不需要此字段。

---

## 建模自检清单

- [ ] `entity_types` 包内路径是否符合 `configurations/entity-types/*.json`（已通过 `assets` 映射或直接放置）？
- [ ] 每个对象类型的名称、关系和 `owner_relations` 是否完整无环？
- [ ] `catalog/` 下是否无任何未收录文件？所有 `*_file` 路径是否相对各自源 JSON 正确？
- [ ] 修改引用后是否已运行 `devdesk-domain check <dir> --write` 刷新 `usage_index`？
- [ ] `defaults.json` 的 `role_agent_bindings` 是否覆盖了流程中用到的全部 Role 修订？

接下来进入 **[处理器、工具与证据门禁](./runtime-handlers.md)**，编写并测试你的领域逻辑代码。
