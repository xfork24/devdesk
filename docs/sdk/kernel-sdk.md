# 内核 SDK 契约

本页是内核与领域 ZIP 之间的契约参考，对应 Host `0.6.0`、清单格式 `2`、领域协议 `3`。字段以 [`domain-package.schema.json`](../../schemas/domain-package.schema.json)、[`domain-service.schema.json`](../../schemas/domain-service.schema.json)、[`domain-entity-types.schema.json`](../../schemas/domain-entity-types.schema.json) 和 [`domain_protocol.rs`](../../crates/spi/src/protocol/domain_protocol.rs) 为准。

## 1. L0 / L1 / L2 / L3 分层

| 分层 | 对领域包意味着什么 | 版本轴 |
|---|---|---|
| L0 通用内核 | Host 与 Web Core 提供包加载、配置源、对象与关系、工作流、证据门禁、服务运行、Worker 协议和通用工具 | Host 版本、包格式 `2`、领域协议 `3`、Web SDK `1`、Web Kit `0.6` |
| L1 宿主扩展 | 额外的工具、内核输入、钩子和工作流输入。内置 `core.workspace/1`、`engineering.git/1`、`engineering.tests/1`、`ocr.local/1`、`ocr.lighton/1`，也可由 Host 注册外部扩展 | 各扩展的 `<id>/<version>` |
| L2 领域服务 | 由领域包声明业务对象、配置、服务契约、交付规则和处理器，在 `requires` 中写明依赖 | 包 `id`、`version` 与内容摘要，服务另有整数 `version` |
| L3 领域前端 | 自带页面用 `ui.targets` 声明并随包发布。外部前端独立部署，按服务契约接入 | 自带页面按包版本、渲染器和 Web SDK 协商 |

分层的设计说明见[领域平台架构](../design/domain-platform.md#四层职责与源码)。

## 包格式与限制

领域包是单个确定性 ZIP。压缩包体积、解压体积和条目数没有平台上限，上传通道另有限制，见[测试与发布](../onboard/testing-and-release.md)。

| 约束 | 要求 |
|---|---|
| 路径 | 每段匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$`，全路径不超过 256 字符。拒绝符号链接、绝对路径、`..`、重复路径和文件与目录同名 |
| 归档 | 按文件名排序，Deflate 等级 9，DOS 时间固定，由 [`zip.mjs`](../../sdk/domain/lib/zip.mjs) 生成 |
| 清单格式与协议 | `format: 2`、`domain_protocol: 3`，在 Schema 校验之前核对 |
| 命名空间 | 包 ID 匹配上述路径段规则，不能是 `core`（不区分大小写）。处理器、对象类型、领域工具、贡献、服务和源定义都以 `{id}.` 开头 |
| 文件清单 | `manifest.files` 记录每个文件的 SHA-256。Host 不逐项核对，也不因多余文件拒绝；清单引用的文件缺失时拒绝 |
| 签名 | 包内带 Ed25519 签名时，被签内容有改动即以 `domain_signature_invalid` 拒绝。集群部署按公钥或授权摘要决定是否信任 |

## 2. `domain.json` 与生成的 `manifest.json`

作者维护源码根目录的 `domain.json`，`devdesk-domain build` 装配出包内 `manifest.json`。

| 字段 | 说明 |
|---|---|
| `id`、`version` | 领域标识与版本。同一 `id` 和 `version` 的不同构建可以并存，由包摘要区分，发布时应递增版本 |
| `services`、`businesses` | 公开与内部服务的契约，以及业务到服务的登记。v3 包把契约写在 `services/<短名>/service.json`，见[第 9 节](#9-服务契约services) |
| `runtime` | `runtime/` 下的 `.mjs` 或 `.wasm` 入口、处理器表 `handlers` 与可选的 `project_connection`。处理器可用 `entry` 指定 `services/<服务>/<文件>.mjs` |
| `requires.handlers` | 由构建工具从配置引用推导，与手工条目合并去重，最多 256 项 |
| `requires.extensions` | 依赖的 L1 扩展组，最多 16 项。非空的包不能在集群运行 |
| `requires.rpc` | 依赖的 RPC，最多 256 项。页面和服务操作按它申请能力，Host 同时核对方法策略与项目归属 |
| `entity_types` | 对象类型文件，路径匹配 `^configurations/entity-types/.+[.]json$` |
| `integration_templates` | 集成模板文件，路径匹配 `^configurations/integration-templates/.+[.]json$` |
| `extensions` | 绑定到扩展组的 `handlers`（钩子）与 `resources`（`runtime/` 下非空 UTF-8 文件，单个不超过 64 KiB） |
| `ui` | 贡献文件 `contributions`、`style_prefix` 与呈现目标 `targets`，见 [Web 工具链](web-tooling.md) |
| `assets`、`exclude`、`template`、`workbench` | 只用于构建，不原样写入清单 |
| `format`、`domain_protocol`、`files` | 构建自动填写 |
| `requires.host` | 旧包兼容字段，不参与准入 |

`catalog/` 在打包时转换为 `configurations/`，安装时套用与出厂包相同的 [`template-manifest.schema.json`](../../schemas/template-manifest.schema.json)。

## 3. `/capabilities` 能力快照与协商规则

建立会话后，`GET /capabilities` 返回开发 Host 的能力目录。`devdesk-host capabilities --print` 输出同一基础集合，`capabilities --describe` 与 `/capabilities?detail=1` 另含 [discovery v1](../../schemas/domain-capability-discovery.schema.json) 详情。发行 SDK 的 `catalog.json` 由 `--describe` 生成。能力快照只描述 Host 装配了什么，能否调用仍由领域声明、项目授权和会话权限决定。

| 字段 | 当前值 |
|---|---|
| `host_version`（HTTP 为 `version`） | `"0.6.0"` |
| `package_format` / `domain_protocol` | `2` / `3` |
| `core_inputs` | `["domain.entities"]` |
| `extensions` | 每组含 `id`、`version`、`satisfies`、`handlers`、`core_inputs`、`hooks`、`provided_inputs`。默认构建包含第 1 节列出的五组 |
| `platform_handlers`、`rpc` | Host 提供的平台处理器与 RPC 清单 |
| `worker`（仅 HTTP） | 沙箱边界、容器池上限与 WASM 限制，见 [Worker 运行时](worker-runtime.md) |

SDK 的 `check` 和 `build` 用随包的[工作流 Schema](../../schemas/workflow.schema.json) 检查每个工作流修订。Host 在安装与运行时继续核对引用和执行语义，两端共用[正反样本](../../tests/fixtures/configuration/workflow-contract.json)。

安装时按下列顺序核对：

| 检查项 | 错误码 | 触发条件 |
|---|---|---|
| 格式与协议 | `domain_protocol_unsupported` | `format` 不为 2 或 `domain_protocol` 不为 3 |
| 平台处理器与内核输入 | `handler_unsupported` | Host 缺少 `requires.handlers` 中的处理器，包发布了未知平台处理器的工具，或处理器声明了未知的 `core` |
| 扩展组 | `extension_unavailable` | Host 缺少该组，或包使用了某组的钩子、资源、内核输入、工具却未声明依赖 |
| RPC | `rpc_unsupported` | Host 缺少 `requires.rpc` 中的方法 |

集群不走这套协商。它在预检和启动时核对服务契约与部署授权，见[第 9 节](#9-服务契约services)和[发布与升级](../runtime/releases.md)。

## 4. 内核输入（`core_inputs`）

处理器可在 `runtime.handlers.<name>.core` 声明最多一个内核输入。Host 调用 Worker 前在可信侧采集数据，写入请求的 `params.core`。

| 名称 | 提供者 | 选择声明 | 返回 |
|---|---|---|---|
| `domain.entities` | L0 | `entities: { types, max_items?, scope? }`，`max_items` 默认 100 | 当前项目的对象与 `workflow` 摘要，按 `max_items` 分页 |
| `engineering.git.head` | `engineering.git/1` | 不带选择字段 | `{"head": "<oid>"}` |
| `engineering.git.snapshot` | `engineering.git/1` | `core_selection: { files, searches? }`。`files` 最多 16 项，`searches` 最多 8 组，每组 `needles` 1–8 项 | 提交标识、文件内容与检索命中 |

未声明 `core` 的处理器不能带 `entities` 或 `core_selection`。服务处理器不要声明 `core`：集群执行时没有项目库，`domain.entities` 会被拒绝，跨请求数据改用 [`state_get` 与 `state_put`](../onboard/runtime-handlers.md)。

### 领域对象范围与续读

处理器可在 `entities` 声明 `"scope": {"key":"/owner","relation":"owner"}`，`key` 是取自调用输入的 JSON Pointer。

| 声明 | 读取方式 |
|---|---|
| 只有 `key` | 按对象 ID 读取，接受一个 ID 或非空 UUID 数组 |
| `relation` | 按该关系的目标 ID 读取，输入同上 |
| `index` | 按索引精确匹配单个值。不能与 `relation` 同时声明 |
| `target_type` | 与 `relation` 同用，须等于关系的目标类型，只接受单个 ID。目标从 `core.target` 取得，缺少时返回 `not_found` |
| `workflow_receipts: true` | 附带扩展为当前对象和最近执行提供的交付摘要，只供展示 |

- 每个所选类型都必须声明用到的索引或关系。
- 有 `scope` 且未指定 `page_after` 时，内核只提交完整结果，数量不够返回 `evidence_incomplete`。
- 声明 `"page_after":"/after"` 后，首轮省略输入中的 `after`，后续原样传回 `next_after`，直到 `truncated` 为假。
- 未声明范围的处理器收到有界列表，不能从截断的列表推断对象不存在。

`query.domain.entities` 使用同样的不透明游标。切换项目、包摘要、代次、类型、筛选条件或项目事件版本后返回 `entity_cursor_stale`，应从头读取。展示独立窗口时传 `filter.window.offset`，连续阅读时在 `filter.window.snapshot` 附上首次响应的 `window_snapshot`。依据结果写入时，把 `event_cursor` 传入 `expected_event_cursor`，同时保留对象的 `expected_revision`，两者在同一写事务中核对。

## 5. 领域工具（`implementation: "domain"`）

领域包可在 `catalog/tools/` 发布由自身处理器实现的工具：

```json
{
  "type": "tool",
  "identity": "my-domain.tool-order-validate",
  "revision": 1,
  "scope": "global",
  "name": "Validate Order",
  "data": {
    "qualified_name": "my-domain.order-validate",
    "implementation": "domain",
    "handler": "my-domain.order.validate",
    "capabilities": [],
    "input_schema": {},
    "output_schema": {}
  }
}
```

- `qualified_name` 位于 `{id}.` 命名空间，`handler` 是本包 `runtime.handlers` 中的处理器。
- 工作流步骤用 `executor.type = "tool"` 调用。加入 `capability` 后，Agent 也能调用，工具名为 `devdesk_` 加上把 `.` 换成 `_` 的 `qualified_name`。
- 调用在 Worker 沙箱中执行，前后按处理器 Schema 校验。

## 6. 业务证据门禁（`operation_evidence`）

工作流用 `operation_evidence` 为关键工具步骤或整个流程的完成动作（`$completion`）声明门禁：

```json
{
  "operation_evidence": {
    "order-acceptance": {
      "verifier": "my-domain.order.authorize",
      "context": {
        "order_number": { "from": "input", "port": "order", "pointer": "/order_number" }
      },
      "sources": {
        "order_check": { "source": { "step": "validate", "port": "order_check", "pointer": "" } },
        "order_review": { "source": { "step": "review", "port": "order_review", "pointer": "" }, "human_confirmation": true }
      },
      "checks": {
        "my-domain.order-accept": ["order_check", "order_review"],
        "$completion": ["order_check", "order_review"]
      }
    }
  }
}
```

- `verifier` 由同一领域包注册，不能声明 `core`，判定只依据内核传入的封存事实。
- 内核在派发目标工具前和 `$completion` 前传入 `{ contract, operation, context, facts }`，验证器返回 `{ allowed, reason? }`。
- `allowed: false` 是正常的业务拒绝，步骤阻塞并保留原因。事实摘要不变时沿用上次裁决。
- `sources` 指向带条件且已合法跳过的步骤时，内核从 `facts` 中省略该项，由验证器按业务规则裁决。

写法与示例见[处理器指南](../onboard/runtime-handlers.md)。

## 7. 领域对象、关系与批量创建（`entity_types` & `entities.create`）

- 类型键形如 `{id}.<type>:<revision>`，数量不设上限。每种类型含非空 `name`、顶层 `type: "object"` 的 `schema`，可选 `indexes`、`artifact_fields`、`relations` 与 `workflows`。
- 关系基数满足 `0 <= min_items <= max_items` 且 `max_items >= 1`，目标类型在本包声明，运行时关系图无环。
- `workflows` 把工作流的输入端口、`outputs` 与 `owner_relations` 绑定到对象类型。
- 只被对象工作流引用、未被普通源或默认值引用的源定义归入私有闭包，日常配置目录不展示。

平台工具 `builtin-tool-entities-create:1`（`entities.create`）供获授权的步骤或 Agent 批量创建对象与关系，每次 1 至 64 条，关系目标可用 `$owner` 指向当前工作流的归属对象。对象类型、Schema、关系类型与基数由内核校验。

`domain.entity.put` 不能改变已有对象的类型，也不能覆盖工作流提交的产物。`query.domain.entities` 每页最多 100 条。

## 8. 项目接入处理器（`runtime.project_connection`）

- 必须是同包注册的处理器，不声明 `core`，同时声明 `input_schema` 与 `output_schema`。
- `domain.project.create` 带 `connection` 时，Host 先调用它校验并规范化参数，再把结果原样保存为项目的 `connection`。
- 内核不解析 `connection` 内部字段。包声明了 `engineering.git/1` 时，工程模块读取其中的 `repository` 与 `mainline`。

## 9. 服务契约（`services[]`）

服务是领域包对外承诺的业务操作。必填字段为 `id`、整数 `version` 和 `title`，单包最多 64 个。

| 字段 | 说明 |
|---|---|
| `handler` | 执行该服务的处理器。没有处理器的服务不能对外发布，也不能在集群运行 |
| `internal` | `true` 表示只供其他服务调用 |
| `modes` | `none`（不等人）与 `interactive`（允许往返）中的一项或两项 |
| `input_schema`、`output_schema` | 受理时校验输入，完成时校验 `result` |
| `min_files`、`max_files` | 输入文件数量。`max_files` 大于 0 才接受上传 |
| `interactions` | 可能发起的待办：`role`、`actions` 与可选的 `answer_schema` |
| `materials` | 获准使用的材料操作，见[文档、图像与 Excel](office-materials.md) |
| `ocr` | `recognize` 可用的引擎，按顺序尝试，见 [OCR](ocr.md) |
| `recognition` | 集群选择识别提供方时必须满足的条件，`contract` 固定为 `ocr/1` |
| `operations` | 平台操作绑定：`kind`、`target`、`effect` 与 `fixed`。`effect` 可取 `state_get`、`state_put`、`workflow` 等 |
| `transactions` | 外部业务操作的声明，见[业务事务](../runtime/transactions.md) |
| `dependencies` | 调用的其他服务：`{service, version}`，最多 64 项 |
| `resources` | 命名的 JSON 对象，供 `operations` 引用。保留键 `execution_v1` 声明执行能力 |
| `delegation_entry`、`delegation_kind` | 工作流委托的入口与类型，两者一起声明 |
| `slo`、`examples`、`ui`、`description` | 展示用信息。`examples` 由 SDK 按 `input_schema` 校验，`slo` 不强制执行 |
| `uses`、`owns`、`limits` | 只在源码中，不写入清单 |

### `resources.execution_v1`

这份声明列出服务会用到的全部执行能力。声明后，预检和每一步执行都逐项核对，未声明的效果在执行时以 `capability_denied`（`reason: undeclared_effect`）拒绝。

| 字段 | 内容 |
|---|---|
| `version` | 固定为 `1` |
| `effects` | 非空，列出处理器会返回的全部 `effect.kind` |
| `roles`、`agents`、`models`、`tools`、`skills` | Agent 岗位、执行主体、模型、工具与技能摘要 |
| `capabilities` | 使用的提供方契约，如 `agent/1`、`ocr/1` |
| `provider_requirements` | 按 `agent`、`ocr` 写明选择条件，其 `contract` 必须列在 `capabilities` 中。`ocr` 的内容须与 `recognition` 相同 |
| `max_quorum` | 会签人数，1–25。`approver` 待办的 `quorum` 必须等于它，其他角色不能带 `quorum` |
| `external_services` | 跨包依赖及版本：`{"<服务>": <版本>}` |

- 各列表最多 128 项，每项不超过 180 个字符，不能含通配符。出现未知字段时返回 `unknown_requirement`。
- 声明后，`operations` 只能绑定 `workflow.step.dispatch`、`domain.entity.put`（`state_put`）和 `query.domain.entity`（`state_get`）。
- `workflow.step.dispatch` 必须是 `command`，带 `input_schema`，用 `fixed.role` 指定已声明的岗位，用 `fixed.spec` 指向 `resources` 中的交付 Schema，并且 `roles`、`agents`、`models` 都非空。
- 同包的每个内部依赖都要声明 `execution_v1`，且只能使用 `interaction`、`complete`、`fail`、`continue`、`wait`、`call`、`observe`、`forward`、`adopt`、`cancel_call`（不支持 `answer`、文件产出或外部事务）。
- 状态、效果和回执中不能出现凭据字段、Bearer 令牌、临时目录路径或进程句柄，否则返回 `incompatible_checkpoint`。

没有这份声明的服务仍可安装，也可部署到没有启用能力快照、没有配置跨包依赖的集群。新服务建议一开始就声明，`preflight --inventory` 会列出需要授予的能力。

开发 Host 对带声明的公开服务同样强制核对。安装前须把环境变量 `DEVDESK_EXECUTION_PROFILE` 指向能力配置，否则 `domain.install` 返回 `capability_denied`，做法见[快速上手](../onboard/quickstart.md)。

### 能否在集群运行

加载器 [`ServiceBundle::open`](../../crates/adapters/src/domain_packages/invocation.rs) 按服务检查：摘要与部署一致，存在该 `id` 与 `version` 的公开服务，契约有 `handler`，并且包的 `requires.extensions` 为空。任一项不满足就拒绝加载。

加载之后，集群对效果的支持范围比开发 Host 窄。声明了 `execution_v1` 的包在预检时就会发现大部分不支持的用法，没有声明的包要到执行时才失败。下表列出需要在写契约和处理器时避开的差异，部署侧的完整范围见[运行时手册](../runtime/README.md)。

| 方面 | 开发 Host | 集群 |
|---|---|---|
| 材料操作 | 契约 `materials` 授权的全部操作 | 只有 `recognize` 与 `sheet_write` |
| `business` | 全部已声明的平台操作 | 只有 `state_get` 与 `state_put` |
| `complete` 带 `state` | 支持，子请求也可以 | 支持，同包的内部服务和受托处理的请求除外 |
| `file` | `content` 可为文本或 JSON 对象，也可用 `content_base64` | `content` 必须是文本，或用 `content_base64`，单个不超过 16 MiB |
| `interaction` | 五种角色 | `requester`、`reviewer`，以及声明了 `execution_v1` 并带 `quorum` 的 `approver` |
| `cancel_call` | 支持 | 只用于同包的内部服务 |
| `answer` | 支持 | 不支持 |
| `workflow` | 启动或跟踪项目工作流 | 转为一次受控的 Agent 轮次 |
| `transaction` | 停在 `transaction_authorization_required`，本地库存原子组除外 | 登记后由受信适配器执行 |
| 跨包依赖 | 由操作员用 `service.bind` 绑定 | 只读计算一层，双方部署互相授权 |

## 相关文档

- [CLI 与打包参考](cli-and-packaging.md) · [Worker 运行时](worker-runtime.md) · [Web 工具链](web-tooling.md)
- [领域平台架构](../design/domain-platform.md) · [领域服务运行时架构](../design/domain-service-runtime.md)
- [服务接入参考](../design/reference/domain-service-api.md) · [RPC 协议](../design/reference/rpc.md) · [数据与契约参考](../design/reference/contracts.md)
