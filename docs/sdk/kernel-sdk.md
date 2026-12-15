# 内核 SDK 契约

本文档定义 DevDesk 通用内核与领域 ZIP 之间的权威契约，对应当前发行基线 **Host `0.6.0`、清单格式 `2`、领域协议 `3`**。契约的机器校验源为 `schemas/domain-package.schema.json`、`schemas/domain-entity-types.schema.json`、`schemas/domain-contributions.schema.json` 与 `crates/spi/src/protocol/domain_protocol.rs`。

## 1. L0 / L1 / L2 / L3 分层扩展模型

| 分层 | SDK 面向的契约 | 版本轴 |
|---|---|---|
| **L0 通用内核** | Host 与 Web Core 提供包加载、配置源、对象与关系、工作流执行、证据门禁、Worker 协议、客户端贡献和通用工具。 | Host 版本、包格式 `2`、领域协议 `3`、Web SDK `1`、Web Kit `0.6` |
| **L1 宿主扩展** | 提供额外工具、内核输入、钩子、资源和工作流输入提供者。内置组包括 `core.workspace/1`、`engineering.git/1` 和 `engineering.tests/1`。Host 可注册经过审阅的外部扩展。 | 扩展各自的 `<id>/<version>` |
| **L2 领域服务** | 通过领域包提供业务对象、配置、工作流、交付规则与处理器。在 `requires` 中声明需要的 L0 接口和 L1 扩展。 | 领域包 `id`、`version` 与内容摘要 |
| **L3 领域前端** | 自带页面通过 `ui.targets` 声明，随包发布。外部前端独立部署，无需声明为包内页面。 | 自带页面按包版本、渲染器和 Web SDK 协商。外部前端按所用的公开业务契约适配 |

L2、L3 是业务职责。`domain-capability-discovery` 的 `layer` 只描述 Host 提供的 L0/L1 能力。统一业务接口和服务版本发现见[领域服务草案](../design/domain-services.md)，尚未加入当前协议。

`/capabilities` 汇总当前 Host 提供的 L0 接口、注册的 L1 扩展和运行时边界。SDK 以能力快照做构建期协商，Host 在安装与运行期继续校验。参见 [领域平台架构](../design/domain-platform.md#四层职责与源码)。

## 包格式与限制

领域包分发为单个确定性 ZIP 压缩包。`crates/adapters/src/domain_packages/` 在安装解析阶段执行以下硬性边界检查：

| 约束项 | 限制 | 说明 |
|---|---|---|
| ZIP 压缩包体积 | 最大 **2 MiB**（`2,097,152` 字节） | 超出返回 `invalid_domain_package` |
| 解压后总体积 | 最大 **8 MiB**（`8,388,608` 字节） | 流式累计校验，防止 ZIP 炸弹 |
| ZIP 条目总数 | 最多 **512** 个条目（`manifest.json` + 最多 511 个声明文件） | 超出拒绝安装 |
| 路径与文件类型 | 仅允许普通文件或目录；拒绝符号链接、绝对路径、`..`、重复路径及文件/目录同名冲突 | 每段路径须匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$`，全路径不超过 256 字符 |
| 确定性归档 | 按文件名排序、Deflate level 9 压缩、固定 DOS 时间戳 `1980-01-01 00:00:00` | 由 `sdk/domain/lib/zip.mjs` 生成，保证同输入产生一致 SHA-256 |
| 清单格式与协议 | `format: 2`、`domain_protocol: 3` | 在 Schema 校验前优先核对，版本不符直接报错 |
| 包 ID 命名空间 | 匹配 `^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$`，禁止保留名 `core`（大小写无关） | 处理器名、对象类型、领域工具 `qualified_name`、贡献 ID 及源定义 `identity` 均须以 `{id}.` 开头 |
| 逐文件完整性 | `manifest.files` 列出除 `manifest.json` 外每个文件的 64 位小写 hex SHA-256 | 多余、缺失或摘要不符一律拒绝 |

## 2. `domain.json`（源码声明）与生成的 `manifest.json`

领域作者在源码根目录维护声明式的 `domain.json`，由 `devdesk-domain build` 自动装配并写出包内 `manifest.json`：

| 字段 | 维护位置 | 说明 |
|---|---|---|
| `id`、`version` | `domain.json` | 领域标识与版本号；同 `id` 同 `version` 已安装时，Host 要求内容摘要一致 |
| `format`、`domain_protocol` | 构建自动填充 | 取自 SDK 能力快照，当前分别为 `2` 和 `3` |
| `requires.host` | `domain.json` 可选，默认填当前 SDK 的 `host_version` | 最低 Host 版本（按数值 `major.minor.patch` 比较） |
| `requires.handlers` | 自动推导 + 手工补充 | 构建工具扫描包内配置对平台工具的引用自动推导，并与 `domain.json` 中显式列出的条目合并去重 |
| `requires.extensions` | `domain.json` | 依赖的 L1 扩展组（如 `["engineering.git/1", "engineering.tests/1"]`），最多 16 项 |
| `requires.rpc` | `domain.json` 可选 | 领域依赖的 RPC，最多 256 项。隔离页面使用这些声明申请能力，Host 同时核对方法策略与项目归属 |
| `entity_types` | `domain.json` 可选 | 对象类型声明路径，必须匹配 `^configurations/entity-types/.+[.]json$` |
| `integration_templates` | `domain.json` 可选 | 包内接入模板目录的 JSON 引用，路径匹配 `^configurations/integration-templates/.+[.]json$`，由 Host 实例化并管理绑定 |
| `extensions` | `domain.json` 可选 | 绑定到各扩展组的 `handlers`（钩子）与 `resources`（`runtime/` 下非空 UTF-8 文件，单文件 <= 64 KiB） |
| `runtime` | `domain.json` 可选 | `runtime/` 下的 `.mjs` 或 `.wasm` 入口、处理器表 `handlers` 与可选 `project_connection` |
| `ui` | `domain.json` 可选 | 贡献目录路径 `contributions`、`style_prefix` 与呈现目标 `targets` |
| `assets`、`exclude` | 仅存于 `domain.json` | 构建期资产引入与顶层目录排除指令，不写入最终 `manifest.json` |
| `files` | 构建自动计算 | ZIP 内全部非清单文件的 SHA-256 映射 |

此外，领域配置目录（`catalog/`）会在打包时转换为 `configurations/`，其 `configurations/manifest.json` 在安装期直接套用与出厂包相同的 `schemas/template-manifest.schema.json`。

## 3. `/capabilities` 能力快照与协商规则

建立会话后，`GET /capabilities` 返回当前 Host 能力目录，包括已注册的外部扩展。命令 `devdesk-host capabilities --print` 输出同一基础能力集合。HTTP 的 `version` 对应 CLI 的 `host_version`，另含生命周期、执行模式与 Worker 限制等运行信息。同一构建的 SDK `catalog.json` 去掉 `discovery` 后须与轻量 CLI 完全相同。处理器、RPC 的登记列表不得重复，详情的键集合须逐项一致。

SDK 的 `check` 和 `build` 使用随包提供的 [工作流结构](../../schemas/workflow.schema.json) 及离线引用检查每个工作流修订，包括嵌套字段和枚举。`delivery_policy` 已移除，交付门禁通过 `operation_evidence` 声明。Host 继续验证实际引用和执行语义。两端共用[正反样本](../../tests/fixtures/configuration/workflow-contract.json)。

新发行 SDK 的离线快照由 `devdesk-host capabilities --describe` 生成，在线版本可从 `GET /capabilities?detail=1` 获取。在简版快照的基础上，两者都包含 [discovery v1](../../schemas/domain-capability-discovery.schema.json)。能力详情从当前登记的处理器和 RPC 契约导出。动态 RPC 缺少静态契约时，其访问类型、作用域和版本前置条件为 `null`。详情仅描述 Host 装配的能力。领域、项目和会话的实际调用仍依声明和权限判定。

| 字段 | 当前 `0.6.0` 值 / 结构 | 说明 |
|---|---|---|
| `host_version`（HTTP 端点中含 `version`） | `"0.6.0"` | Host 版本号 |
| `package_format` | `2` | 支持的清单格式版本 |
| `domain_protocol` | `3` | 支持的领域协议主版本 |
| `core_inputs` | `["domain.entities"]` | 所有领域包均可用的通用内核输入 |
| `extensions` | `core.workspace/1`，默认构建另含 `engineering.git/1` 与 `engineering.tests/1` | 每个扩展组的 `id`、`version`、`handlers`、`core_inputs`、`hooks`、`provided_inputs` |
| `platform_handlers` | Host 提供的处理器列表 | 包含通用内核及已注册扩展提供的处理器 |
| `rpc` | Host 提供的 RPC 方法列表 | 用于核对 `requires.rpc` |
| `worker`（HTTP `/capabilities` 返回） | `{ api: 2, image, runtime: "node-24", timeout_seconds: 15, memory_mb: 128, cpus: 1, pids: 48, network: "none", filesystem: "read-only" }` | 领域 Worker 沙箱边界 |

### 安装期协商顺序与错误码

`crates/spi/src/protocol/domain_protocol.rs` 与 `crates/adapters/src/domain_packages/` 按以下规则逐项核对并在失败时返回明确的机器错误码：

| 检查项 | 失败错误码 | 触发条件 |
|---|---|---|
| `format` 与 `domain_protocol` | `domain_protocol_unsupported` | 包清单的 `format != 2` 或 `domain_protocol != 3`（在 Schema 校验之前先行检查） |
| `requires.host` | `host_version_unsupported` | 当前 Host 数值版本低于 `requires.host`，或版本号格式无法比较 |
| `requires.handlers` / 未知平台处理器或内核输入 | `handler_unsupported` | Host 缺少列出的平台处理器；或包发布了未知平台处理器的工具；或处理器声明了未知的 `core` 内核输入 |
| `requires.extensions` / 未声明扩展依赖 | `extension_unavailable` | Host 缺少列出的扩展组；或包在 `extensions` 绑定钩子/资源、使用扩展内核输入、引用工程工具或将其列为交付生产者，却未在 `requires.extensions` 中声明该组 |
| `requires.rpc` | `rpc_unsupported` | Host 缺少列出的 RPC 方法 |

## 4. 内核输入（`core_inputs`）

处理器可在 `runtime.handlers.<name>.core` 中声明最多一个内核输入，Host 在调用 Worker 前于可信侧采集数据，并注入请求的 `params.core` 参数：

| 内核输入名 | 提供者 | 必填选择声明 | 返回数据与预算限制 |
|---|---|---|---|
| `domain.entities` | L0 查询与 L1 输入装配 | `entities: { types: [...], max_items?: 1..200, scope?: {...} }`。`types` 为本包声明的 1–32 个不重复类型，默认 `max_items: 100` | 当前项目的对象与 `workflow` 摘要。实体数组上限 **512 KiB**，列表显式标记截断，要求完整的查询超限则拒绝 |
| `engineering.git.head` | `engineering.git/1`（L1 提供，L2 使用） | 无（禁止附带 `git_snapshot` 或 `entities`） | `{"head": "<oid>"}` |
| `engineering.git.snapshot` | `engineering.git/1`（L1 提供，L2 使用） | `git_snapshot: { files: [...], searches?: { ... } }`（`files` 最多 16 项，`searches` 最多 8 组、每组 `needles` 1–8 项） | 仓库提交标识、指定文件读取结果与代码检索命中 |

未声明 `core` 的处理器为纯函数处理器，禁止附带 `entities` 或 `git_snapshot` 字段。

### 领域对象范围与续读

处理器可在 `entities` 里声明 `"scope": {"key":"/owner","relation":"owner"}`。`key` 是取自调用输入的 JSON Pointer。省略 `index` 与 `relation` 时按对象 ID 读取。`relation` 指定已声明的关系，按目标 ID 读取。两种方式都接受一个 ID 或 1–100 个规范 UUID。按 `index` 查询则提供单个精确值。每个所选类型都必须声明相应索引或关系。

有 `scope` 且未指定 `page_after` 时，内核只提交完整结果。数量或字节不够会返回 `evidence_incomplete`。列表声明 `"page_after":"/after"` 后，首轮省略输入中的 `after`，后续原样传回 `next_after`，直到 `truncated` 为假。单条无法容纳会返回 `entity_too_large`。未声明范围的旧处理器仍接收有界列表，不能从截断列表推断对象不存在。

`query.domain.entities` 的 ID 分页同样使用不透明的 `next_after`。切换项目、包摘要、激活代次、类型、筛选条件或项目事件版本会收到 `entity_cursor_stale`，应从头读取。按创建顺序展示独立窗口时，首次请求传 `filter.window.offset` 和可选的 `activity`。连续阅读时，后续窗口须在 `filter.window.snapshot` 中附上首次响应的 `window_snapshot`，仅改变偏移。不带快照的随机定位会重新取数，各次结果不可拼接为完整证据。索引和指定关系均须在查询的每个类型中声明。依据结果做 `domain.entity.put` 或 `domain.entity.delete` 时，将 `event_cursor` 原样传入 `expected_event_cursor`，同时保留对象 `expected_revision`。两者在同一写事务中核对。项目日志变化会保守拒绝写入，调用方需重新读取并作决定。

关系查询可在 `scope` 增加 `target_type`，须等于该关系声明的目标类型。输入键此时仅接受单个 ID，缺少目标返回 `not_found`。处理器从 `core.target` 取得目标，关联记录从 `core.entities` 取得，二者共用输入字节上限。显式声明 `workflow_receipts: true` 时可读取扩展为当前项目、对象和最近执行提供的交付摘要。目标、列表和回执的读取版本必须一致。该摘要只供展示，写入仍由正式命令的权限与版本门禁核对。

## 5. 领域工具（`implementation: "domain"`）

领域包可在 `catalog/tools/` 中发布由自身 Worker 处理器实现的一等工具：

```json
{
  "type": "tool",
  "identity": "ecommerce-outbound.tool-order-validate",
  "revision": 1,
  "scope": "global",
  "name": "Validate Order",
  "data": {
    "qualified_name": "ecommerce-outbound.order-validate",
    "implementation": "domain",
    "handler": "ecommerce-outbound.order.validate",
    "capabilities": [],
    "input_schema": {},
    "output_schema": {}
  }
}
```

规则与执行路径：

- `qualified_name` 必须位于 `{id}.` 命名空间下，`handler` 必须是同一包 `runtime.handlers` 中已注册的处理器名称。
- 既可作为工作流 `executor.type = "tool"` 的执行步骤，也可被 `capability` 采用供 Agent 直接调用（工具桥调用名将 `.` 转为 `_` 并加 `devdesk_` 前缀）。
- 在 Agent 冻结工具锁中，`domain` 工具独立归类，走与平台只读工具相同的准入校验（需工作流执行归属或 controller 授权），实际调用在只读禁网的 Docker Worker 沙箱中运行，调用前后均按处理器 Schema 校验输入与输出。

## 6. 业务证据门禁（`operation_evidence`）

工作流可通过 `operation_evidence` 为关键工具步骤或整条工作流的完成动作（`$completion`）声明可复验的业务门禁：

```json
"operation_evidence": {
  "order-acceptance": {
    "verifier": "ecommerce-outbound.order.authorize",
    "context": {
      "order_number": { "from": "input", "port": "order", "pointer": "/order_number" }
    },
    "sources": {
      "order_check": { "source": { "step": "validate", "port": "order_check", "pointer": "" } },
      "order_review": { "source": { "step": "review", "port": "order_review", "pointer": "" }, "human_confirmation": true }
    },
    "checks": {
      "ecommerce-outbound.order-accept": ["order_check", "order_review"],
      "$completion": ["order_check", "order_review"]
    }
  }
}
```

契约要点：

- **验证器约束**：`verifier` 必须以 `{id}.` 开头，由同一领域包注册，且**严禁声明 `core` 内核输入**（`handler.core == None`），确保判定结果完全由内核传入的封存事实决定。
- **调用签名**：在目标工具派发前及工作流 `$completion` 前，内核向验证器传入 `{ contract, operation, context, facts }`；验证器必须返回 `{ allowed: boolean, reason?: string }`。
- **结果语义**：返回 `{ allowed: false, reason }` 属于正常业务拒绝（不是 Worker 异常），步骤进入阻塞并保留原因；内核按事实摘要缓存裁决，事实未变化时不重复调用。
- **条件跳过步骤**：若 `sources` 指向带执行条件（`condition != Always`）且已合法 `skipped` 的步骤，内核在派发与 `$completion` 校验中跳过该来源的必需性检查并从 `facts` 中省略，由领域验证器按业务规则裁决。

## 7. 领域对象、关系与批量创建（`entity_types` & `entities.create`）

### 7.1 `entity_types` 声明

- 路径约束：清单 `entity_types` 字段必须匹配 `^configurations/entity-types/.+[.]json$`，由 `schemas/domain-entity-types.schema.json` 校验。
- 规模与命名：单包最多声明 **32** 种对象类型，键形如 `{id}.<type>:<revision>`，均须在 `{id}.` 命名空间下；每种类型包含 `name`（1–140 字符）、顶层 `type: "object"` 的 JSON `schema`、可选 `relations`（最多 16 条，基数 `0 <= min_items <= max_items <= 16`，目标类型须在本包声明且运行期关系图无环）与可选 `workflows`（最多 32 条，将工作流输入端口、`outputs` 与 `owner_relations` 绑定至对象类型）。
- 作用域可见性：仅被对象工作流闭包引用、未被普通源或默认值引用的源定义归入自动化私有闭包，日常配置目录仅展示可编辑源。

### 7.2 平台工具 `entities.create`

授权工作流步骤或 Agent 可调用内置平台工具 `builtin-tool-entities-create:1`（`entities.create`）批量创建领域对象与关系：

- **批量上限**：单次调用接受 **1 至 64** 个对象条目。
- **单项大小**：每条对象 `data` 序列化后不超过 **16 KiB**（`16,384` 字节）；可选 `key` 为 1–64 字符字符串。
- **校验与归属**：对象类型必须由当前活动领域包声明，内核校验对象 JSON Schema 及关系类型/基数；关系目标支持 `$owner` 指向当前工作流归属对象。
- **人工读写限制**：`domain.entity.put` 同样执行 16 KiB 单项上限与类型不可变检查，禁止覆盖工作流已提交的产物对象；`query.domain.entities` 单页最多返回 100 条。

## 8. 项目接入处理器（`runtime.project_connection`）

任何领域均可在 `runtime.project_connection` 声明一个接入解析处理器：

- **处理器约束**：必须是同一包内注册的纯处理器——**不能声明 `core`**，且必须同时声明 `input_schema` 与 `output_schema`。
- **调用与存储**：调用 `domain.project.create` 传入 `connection` 时，Host 先通过该处理器校验并规范化接入参数，再将结果原样保存为项目的不透明 `connection` 载荷（大小上限 **64 KiB**，`MAX_PROJECT_CONNECTION = 65,536` 字节）。
- **扩展解释**：通用内核不解析 `connection` 内部字段；仅当包声明了 `engineering.git/1` 时，工程模块才通过 `git_connection()` 读取其中的 `repository` 与 `mainline`。

## 相关文档

- [CLI 与打包参考](cli-and-packaging.md)
- [Worker 运行时与沙箱契约](worker-runtime.md)
- [Web 工具链与 UI 契约](web-tooling.md)
- [领域包与架构设计](../design/domain-platform.md) · [RPC 协议参考](../design/reference/rpc.md) · [数据与契约参考](../design/reference/contracts.md)
