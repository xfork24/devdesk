# 业务建模与服务契约

建模回答三个问题：对外提供什么服务，需要保存什么数据，过程由谁按什么步骤完成。多数领域包只需要第一项，按需再加后两项。

| 需要 | 使用 | 能否上集群 |
|---|---|---|
| 接收输入，返回结果或文件，中间可以等人 | 服务契约与处理器，第 2 节 | 能 |
| 按编号保存和读取数据 | `state_get`、`state_put`，第 2 节 | 能 |
| 在工作台浏览对象、关系和历史 | 领域对象，第 3 节 | 对象类型可随包发布，对象浏览只在开发 Host |
| 多角色、多步骤、带返工和签核的流程 | 配置目录与工作流，第 4、5 节 | 不能，工作流引擎只在开发 Host |

## 1. 包的目录

```text
my-domain/
├── domain.json                          # 包标识、版本、处理器、业务、依赖
├── services/<服务短名>/                  # 契约、源码、测试和样例
├── shared/<库名>/                        # 多个服务共用的代码
├── configurations/entity-types/*.json   # 可选：领域对象类型
├── catalog/                             # 可选：角色、工具、工作流等配置源
├── schemas/                             # 可选：供 {"$file": "..."} 引用
├── ui/、web/                             # 可选：自带页面
└── build.sh、tests/、.devdesk/           # 托管文件
```

ZIP 只含 `manifest.json`、链接后的处理器、`configurations/` 和 `ui/`。源码到 ZIP 的映射见 [CLI 与打包参考](../sdk/cli-and-packaging.md)。

## 2. 声明服务

`services/<服务短名>/service.json` 是对外的唯一契约，字段以 [`domain-service.schema.json`](../../schemas/domain-service.schema.json) 为准。`id` 为 `<包 id>.<服务短名>`，`version` 是整数，改变输入、输出或业务含义时递增。

### 输入、输出和文件

- `input_schema` 在受理时校验，`output_schema` 在完成时校验 `result`。字段写 `title`，平台页面用它作标签。
- 接收文件时声明 `max_files`，必须带文件时再写 `min_files`。产出文件不需要声明。
- `examples` 给出可直接提交的输入，`check` 会按 `input_schema` 校验。
- 对外的服务登记到 `domain.json` 的 `businesses[].services`。只供其他服务调用的写 `"internal": true`，不登记业务。

### 等人答复

`modes` 列出支持的模式：`none` 不等人，`interactive` 允许往返。调用方在提交时选择。可能发起的待办写在 `interactions`：

```json
{
  "modes": ["none", "interactive"],
  "interactions": [
    {
      "role": "requester",
      "actions": ["overwrite", "stop"],
      "answer_schema": {
        "type": "object",
        "required": ["note"],
        "additionalProperties": false,
        "properties": { "note": { "type": "string", "title": "说明", "minLength": 1 } }
      }
    }
  ]
}
```

`requester` 是提交人，`reviewer` 是复核人。需要多人会签时用 `approver`，并在 `execution_v1.max_quorum` 写明人数。开发 Host 另有 `developer_authorizer` 和 `release_approver` 两种签署角色。

### 跨请求的数据

先在对象类型文件里定义数据，再声明读写操作：

`configurations/entity-types/desk-demo.json`

```json
{
  "desk-demo.card:1": {
    "name": "台账卡片",
    "schema": {
      "type": "object",
      "required": ["title", "by"],
      "additionalProperties": false,
      "properties": { "title": { "type": "string" }, "by": { "type": "string" } }
    }
  }
}
```

`service.json` 中：

```json
{
  "operations": {
    "load": {
      "kind": "query",
      "target": "query.domain.entity",
      "effect": "state_get",
      "fixed": { "type_ref": "desk-demo.card:1" }
    },
    "save": {
      "kind": "command",
      "target": "domain.entity.put",
      "effect": "state_put",
      "fixed": { "type_ref": "desk-demo.card:1" }
    }
  }
}
```

`domain.json` 中：

```json
{
  "entity_types": "configurations/entity-types/desk-demo.json",
  "requires": { "rpc": ["query.domain.entity", "domain.entity.put"] }
}
```

`type_ref` 必须写带包名和修订的完整键。对应的处理器见[运行时处理器](runtime-handlers.md)。

### 材料与识别

`materials` 列出可用的材料操作。集群只支持 `recognize` 和 `sheet_write`，完整清单见[文档、图像与 Excel](../sdk/office-materials.md)。识别引擎写在 `ocr`，集群选择提供方的条件写在 `recognition`：

```json
{
  "max_files": 4,
  "materials": ["recognize"],
  "ocr": ["ocr.local/1"],
  "recognition": {
    "contract": "ocr/1",
    "capabilities": ["image-input"],
    "regions": ["local"],
    "allow_external": false
  }
}
```

### 调用其他服务

`dependencies` 列出会调用的服务和版本。开发 Host 由操作员用 `service.bind` 绑定。集群区分两种：

- 同包的内部服务：部署配置用 `internal_services` 授权。
- 其他包的公开服务：另在 `execution_v1.external_services` 写明版本，只支持只读计算。

### 外部业务操作

扣款、库存、发货等操作写在 `transactions`，每个操作一项：

```json
{
  "transactions": {
    "charge": {
      "target": "bank",
      "currency": "CNY",
      "key_namespace": "pay-demo.charge",
      "mode": "compensatable",
      "batch": "single",
      "max_attempts": 3,
      "business_key": { "input_pointer": "/order", "payload_pointer": "/order" },
      "payload_schema": {
        "type": "object",
        "required": ["action", "order", "amount"],
        "additionalProperties": false,
        "properties": {
          "action": { "const": "charge" },
          "order": { "type": "string" },
          "amount": { "type": "integer", "minimum": 1 }
        }
      },
      "compensation": {
        "payload_schema": {
          "type": "object",
          "required": ["action", "order", "amount"],
          "additionalProperties": false,
          "properties": {
            "action": { "const": "refund" },
            "order": { "type": "string" },
            "amount": { "type": "integer", "minimum": 1 }
          }
        },
        "copy_fields": ["order"],
        "units_field": "amount"
      }
    }
  }
}
```

- `target` 是逻辑名称。真实地址和凭据由部署方配置，不写进包。
- `business_key` 指出业务键在输入和载荷中的位置，平台据此防重。`key_namespace` 跨包版本保持不变，否则同一笔业务会被当成两笔。
- `mode` 为 `compensatable` 时必须写 `compensation`：退回时照抄哪些字段，金额放在哪个字段。不可逆的操作写 `irreversible`。
- `batch` 选择单笔、互相独立的多笔或整组提交。多个目标之间有先后和补偿关系时使用 `saga`。

各字段的取值、审批和补偿过程见[业务事务](../runtime/transactions.md)。

### Agent 岗位

让 Agent 完成一步工作时，声明一个 `effect: "workflow"` 的操作，并用 Spec 约束交付：

```json
{
  "operations": {
    "check": {
      "kind": "command",
      "target": "workflow.step.dispatch",
      "effect": "workflow",
      "input_schema": {
        "type": "object",
        "required": ["text"],
        "additionalProperties": false,
        "properties": { "text": { "type": "string" } }
      },
      "fixed": { "role": "reviewer", "spec": "opinion" }
    }
  },
  "resources": {
    "opinion": {
      "type": "object",
      "required": ["approve"],
      "additionalProperties": false,
      "properties": { "approve": { "type": "boolean" } }
    }
  }
}
```

同时在 `requires.rpc` 写 `workflow.step.dispatch`，在 `execution_v1` 列出 `roles`、`agents` 和 `models`。执行主体、模型和工具由部署方绑定，见[能力绑定](../runtime/capabilities.md)。

### 执行能力

`resources.execution_v1` 汇总这个服务会用到的全部能力，部署方逐项授权：

```json
{
  "resources": {
    "execution_v1": {
      "version": 1,
      "effects": ["material", "workflow", "interaction", "call", "complete"],
      "roles": ["reviewer"],
      "agents": ["review-bot"],
      "models": ["review-model"],
      "capabilities": ["ocr/1"],
      "provider_requirements": {
        "ocr": {
          "contract": "ocr/1",
          "capabilities": ["image-input"],
          "regions": ["local"],
          "allow_external": false
        }
      },
      "max_quorum": 2,
      "external_services": { "price-demo.quote": 1 }
    }
  }
}
```

只写用得到的字段。`effects` 必须覆盖处理器会返回的全部 `effect.kind`，漏写会在执行时返回 `capability_denied`（`reason: undeclared_effect`）。`provider_requirements.ocr` 与 `recognition` 保持一致。字段规则见[内核 SDK 契约](../sdk/kernel-sdk.md)。

### 集群能运行的条件

- 服务是公开的，声明了 `handler`。
- 包的 `requires.extensions` 为空。依赖 Git、测试等工程扩展的包只能在开发 Host 运行。
- 处理器只使用集群支持的 effect 和材料操作，见[运行时处理器](runtime-handlers.md)。

用 `devdesk-domain preflight` 核对。同一个包里既有服务又有工作流时，集群只执行服务。

## 3. 领域对象

对象类型文件以 `<包 id>.<类型>:<修订>` 为键。路径必须匹配 `^configurations/entity-types/.+[.]json$`。源码想放在 `entity-types/` 时，用 `assets` 映射：

```json
{
  "entity_types": "configurations/entity-types/my-domain.json",
  "assets": [{ "directory": "entity-types", "prefix": "configurations/entity-types" }]
}
```

| 字段 | 说明 |
|---|---|
| `name` | 显示名称 |
| `schema` | 顶层 `type: "object"` 的 JSON Schema，写入和流程交付时校验 |
| `indexes` | 可筛选的字段 |
| `relations` | 指向本项目其他对象的关系：`target`、`min_items`、`max_items`。关系图不能有环，被引用的对象不能删除 |
| `workflows` | 该对象可启动的工作流修订：`input` 端口、`outputs` 端口对应的对象类型和 `owner_relations` |

[来件登记测试包](../../tests/fixtures/domain-models/intake-register.json)的流程完成后，把回执关联到原来件：

```json
{
  "intake-register.letter:1": {
    "name": "待登记来件",
    "relations": {},
    "workflows": {
      "intake-register.register:1": {
        "input": "letter",
        "outputs": { "result": "intake-register.receipt:1" },
        "owner_relations": { "result": ["original"] }
      }
    }
  },
  "intake-register.receipt:1": {
    "name": "登记记录",
    "relations": {
      "original": { "target": "intake-register.letter:1", "min_items": 1, "max_items": 1 }
    },
    "workflows": {}
  }
}
```

示例省略了字段 Schema。`owner_relations` 的键必须出现在 `outputs`，关系的 `target` 必须是当前对象类型，并且目标类型没有其他必填关系。工作流提交的对象不能被 `domain.entity.put` 覆盖，也不能直接删除。

## 4. 配置目录

`catalog/` 保存角色、技能、工具、工作流等配置源，构建时转换为 `configurations/`。引用一律写 `identity:revision`。改变行为时发布新修订，不改写已发布的修订。存储层只禁止删除，这条约定由发布者遵守。流程启动时冻结全部引用，见[配置与冻结](../design/configuration.md)。

| 源类型 | 内容 |
|---|---|
| `role`、`skill` | 岗位职责、作业指导。正文常用 `body_file` 放在 `.md` 中 |
| `tool` | 平台工具的采用关系，或 `implementation: "domain"` 的本包工具 |
| `permission_profile` | Agent 或步骤的读写与工具权限 |
| `capability`、`agent` | 模型、Harness、沙箱、技能和工具的组合，以及它与角色的绑定 |
| `spec`、`delivery_type` | 产物格式与检查规则，工作流端口的产物类型 |
| `workflow`、`standard` | 流程定义，入口流程的集合及其规范基线 |
| `model`、`harness`、`sandbox` 等 | 运行环境，通常直接采用内核的 `builtin-` 源 |

`catalog/manifest.json` 的规则：

1. 目录里的每个文件都要被收录：写在 `types.*`、`defaults`、`usage_index` 里，或被某个源用 `*_file` 引用。多余的文件会让 `check` 失败。
2. `*_file` 的路径相对该源文件。正文以 `{` 开头时按 JSON 对象内联，其他按字符串内联。
3. 声明了 `usage_index` 时，改动引用后运行 `devdesk-domain check <包目录> --write` 刷新。

`catalog/defaults.json` 给项目提供默认绑定：

```json
{
  "role_agent_bindings": {
    "intake-register.plan.coordinator:1": "intake-register.agent.plan.coordinator:1",
    "intake-register.role.registrar:1": "intake-register.agent.role.registrar:1"
  },
  "orchestration": { "mode": "rust" },
  "orchestrator_role_ref": "intake-register.plan.coordinator:1",
  "standard_ref": "intake-register.standard:1",
  "workflow_ref": "intake-register.register:1"
}
```

`rust` 按依赖确定性推进，不需要模型，适合固定流程和联调。`agent-workflow` 由经理岗位调度，要求工作流声明 `orchestrator_role_ref` 并绑定具体 Agent。固定流程不想手写这些文件时，可以用 [`compile-model`](../sdk/cli-and-packaging.md) 从领域模型生成。

## 5. 工作流

工作流使用 `schema_version: 6`：`stages` 分组，`steps` 组成有向无环图，`inputs` 与 `outputs` 用 `delivery_ref` 标明类型，`completion` 定义完成条件。执行语义见[工作流与确认](../design/workflow.md)。

| 步骤类型 | 用途 |
|---|---|
| `tool` | 调用平台工具或本包工具。`arguments` 绑定上游端口，`output_mapping` 用 JSON Pointer 取返回值，空串表示整个返回值 |
| `agent` | 由绑定的岗位执行，声明技能、Spec、说明和 `budget`。缺少事实时返回 `needs_input`，流程等待人工补充 |
| `workflow` | 嵌套子流程 |
| `control` | 汇合与控制流 |

步骤加 `"confirmation": "human"` 时，产出须经人工确认才放行下游。步骤加 `condition` 时，条件不成立即跳过：

```json
{
  "condition": {
    "op": "equals",
    "source": { "step": "track", "port": "tracking_timeline", "pointer": "/has_exception" },
    "value": true
  }
}
```

需要“实施、独立评审、不通过退回”的闭环时，声明返工与评审策略。操作者用 `workflow.rework.preview` 预览影响范围后再执行，次数受 `max_reworks` 限制：

```json
{
  "rework_policies": {
    "task_implementation": {
      "entry_step": "implementation",
      "allowed_targets": ["producer_step", "after_confirmed_checkpoint", "child_workflow"],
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
}
```

评审报告能说明从哪一步改起时，在评审策略里加 `rework_from`。平台依次核对，取第一条成立的步骤，都不成立时用返工策略的 `entry_step`。步骤必须在评审的依赖链中，并且由 Agent 或子流程产出内容：

```json
{
  "rework_from": [
    {
      "step": "tests",
      "when": {
        "op": "equals",
        "source": { "step": "review", "port": "result", "pointer": "/tests_need_change" },
        "value": true
      }
    }
  ]
}
```

### 必须列全的行

交付物里有一张逐条核对的表时，在 `delivery_type` 的 `data.coverage` 中声明哪些行必须出现。自检（`spec.lint`）和提交按产出步骤实际收到的输入核对，缺行或编号重复时一起拒绝：

```json
{
  "coverage": [
    {
      "rows": "/criteria/*/id",
      "covers": [
        { "from": "input", "delivery": "intake-register.request", "path": "/items/*/id" },
        { "from": "previous" }
      ]
    }
  ]
}
```

| `from` | 取哪些编号 |
|---|---|
| `input` | 步骤输入中这种交付类型的编号。`delivery` 不带修订号，用 `path` 取字段，或用 `prefix` 从正文取 `AC-1` 这样的编号。步骤没有这种输入时改用 `otherwise` |
| `value` | 同一份交付里的另一处，例如用例表要包含核对表引用的每个用例 |
| `previous` | 上一轮返工前，本步骤提交的同一份交付 |

每行内部的必填项（例如各种输入类别）用 `content_schema` 约束。

关键工具步骤和流程完成前的门禁用 `operation_evidence`，见[运行时处理器](runtime-handlers.md)。依赖 `engineering.tests/1` 的包可在输入端口声明 `"provided_by": "engineering.tests/1"`，由 Host 按扩展配置填充。完整例子见[软件开发包](../plugins/software-development.md)。

## 自检

- 每个公开服务都登记到业务，输入输出字段都有 `title`。
- `effects` 与处理器实际返回的种类一致。
- `type_ref` 使用完整键，读取和写入引用同一个键。
- 事务的 `key_namespace` 和业务键不随包版本变化。
- `catalog/` 没有未收录的文件，`role_agent_bindings` 覆盖流程用到的全部角色。

下一步：[运行时处理器](runtime-handlers.md)。
