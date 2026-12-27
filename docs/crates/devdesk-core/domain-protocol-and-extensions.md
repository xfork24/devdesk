# 领域协议、实体与动态扩展注册

内核不认识具体业务对象，靠协议协商、通用实体存储、扩展注册表和适配器能力登记来组合领域。本页说明这四部分。架构背景见[领域平台设计](../../design/domain-platform.md)。

## 1. 领域包协议协商（[domain_protocol.rs](../../../crates/spi/src/protocol/domain_protocol.rs)）

- **协议常量**：当前内核要求 `PACKAGE_FORMAT = 2` 与 `DOMAIN_PROTOCOL = 3`。
- **`Requires`**：领域包在构建期由 SDK 自动推导并写入 manifest 的内核依赖清单，包括 `host`（构建时记录的 Host 版本标签，不参与准入）、`handlers`（所需平台处理器）、`extensions`（所需扩展组引用，如 `engineering.git/1`）与 `rpc`（前端所需 RPC 方法）。
- **`Capabilities::current()`**：汇总 Host 版本、协议常数、已注册的 `platform_handlers`、内核级 `core_inputs`、`extensions` 能力详情以及内核、工程和外部扩展注册的 RPC。由 `/capabilities` 和 `devdesk-host capabilities --print` 输出。
- **两段准入校验**：
  - `Capabilities::admit(format, protocol)`：格式或协议号不匹配直接返回 `domain_protocol_unsupported`。
  - `Capabilities::negotiate(&Requires)`：逐项比较处理器、扩展组和 RPC 的缺失列表，分别返回 `handler_unsupported`、`extension_unavailable`、`rpc_unsupported` 并列出缺少的名称。Host 版本标签不阻止安装。
- **服务事务声明**：[service_binding.rs](../../../crates/spi/src/protocol/service_binding.rs) 定义领域服务包签名内的 `TransactionDeclaration`、`Compensation` 和 `SagaRule`，以及目标系统能力 `TargetCapabilities`。声明只含逻辑名，不含出站凭据。解析与账本见[领域服务执行内核](service-runtime.md)。

## 2. 领域实体与工作流绑定（[domain_entities.rs](../../../crates/core/src/entity/domain_entities.rs)）

所有领域工作项均以统一资源类型 `KIND = "domain_entity"` 持久化在项目作用域内，跨领域包版本保持项目归属：

- **关系与工作区归属**：`DomainRelation` 表达实体间关系，`workspace_parent` 与 `workspace_target_owner` 解析实体在工作副本/上下文中的父级归属。
- **工作流与输出绑定**：`DomainWorkflowBinding`、`DomainOutputBinding` 与 `workflow_binding_key` 将工作流根实例及其输出绑定到领域实体。
- **有界查询契约**：`EntitySelection`、`EntityQuery`、`EntityFilter`、`EntityWindow`、`EntitySearch` 与 `entity_page` / `handler_entities` 提供分页读取（每页上限 `MAX_ENTITY_PAGE = 100`），配合 `adapters` 的 `domain_entity_page.rs` 在 SQL 层完成筛选排序。

## 3. 动态平台注册表与工具语义（[handler_registry.rs](../../../crates/spi/src/extensions/handler_registry.rs)）

`handler_registry.rs` 提供进程级注册表 `PlatformRegistry`，工作流引擎据此判断处理器语义，不按工程工具名分支。注册表默认只含领域中立的内核处理器（由 [kernel_handlers.rs](../../../crates/core/src/extension_spi/kernel_handlers.rs) 汇总各模块的 `HANDLERS` 并安装，如 `spec.lint`、`project.*`、`configuration.*`、`workflow.*`、`entities.create`）：

- **`HandlerContract`**：声明处理器的副作用类别（`pure`、`workspace_write`、`project_write`、`external`）与工具类别，并携带 `ToolSemantics`。
- **`ToolSemantics`**：用领域中立的语义位描述每个平台 handler 的行为特征：
  - `read_only_agent_call`：只读文件系统权限下是否允许 Agent 调用；
  - `requires_network`：是否要求有效权限 Profile 开放网络；
  - `requires_runtime_lease`：是否要求工作流计划冻结执行运行时（Harness + Sandbox）；
  - `produces_workspace_snapshot` / `preserves_workspace_continuation`：是否产出工作区快照，或在返工、补充输入时保留现场；
  - `emits_verification_report` / `reports_external_verification_failure` / `supports_independent_check_authoring`：是否产出可供恢复分析的结构化验证报告、是否报告外部验证失败、是否支持独立检查编写说明；
  - `verifier`：解释本处理器回执的 `ReceiptVerifier`；
  - `read_only_operations` / `effectful_when_argument` / `replayed_by_receipt`：多操作处理器的只读操作、使操作产生副作用的参数，以及重复请求是否返回首个回执；
  - `optional_when_input_field_null`：指定输入端口字段为 `null` 时按未配置跳过；
  - `reconciliation: ReconciliationKind`：标记持久副作用核对类别（`None`、`StatePublication`、`DeliveryStart`、`DeliveryFinalize`、`RemotePublish`）。能力目录中的序列化值沿用 `source_publication`、`delivery_open`、`delivery_merge`、`remote_publish`。
- **`ExtensionDescriptor`**：扩展组（如 `devdesk-engineering` 注册的 `engineering.git/1`、`engineering.tests/1`）通过 `register_extension` 一次性登记其 `handlers`、`core_inputs`、`core_input_selections`、`hooks`、`resources`、`provided_inputs` 与 `protected_workspace_paths`（仅当项目所属领域包声明依赖该扩展组时，对应受保护路径与 handler 才生效）。
- 内置扩展可调用 `register_core_input_provider` 和 `register_workspace_lease_provider` 安装提供者。外部扩展的处理器、RPC 与提供者随扩展版本一起发布。

## 4. 扩展 Hook 与资源消费

SPI 定义 `Hook` 与 `ProvidedInput`。工程扩展通过 L0 的 `DomainReader` 调用领域包绑定的钩子和资源。 [SPI 类型](../../../crates/spi/src/extensions/extensions.rs) · [领域读取端口](../../../crates/core/src/application/ports.rs) · [工程回调](../../../crates/engineering/src/extension/runtime_support.rs)

- `worktree_branch`：调用绑定到 `worktree_branch` hook 的领域策略计算分支名，并校验归属不变与分支名安全（≤240 字节、不以 `-` 开头、无控制字符）。
- `pull_request_creation`：调用 `pull_request_creation` hook 生成 PR 标题与正文，并校验原始 `ChangeRequestParams` marker 完整保留。
- `project_test_discovery`：结合 `ports::Git::registered_revision` 与 `test_discovery` hook 发现固定修订上的测试入口，拒绝篡改原修订号。
- `test_reporter` / `test_authoring_guidance`：读取领域包在 `reporters` 与 `authoring_guidance` 集合中发布的资源。

## 5. 外部 L1 扩展

外部 L1 扩展由本机目录中的 `extension.json`、可执行文件和可选的 `extension.sig.json` 组成。清单使用 `format: 1`，声明扩展 `id`、整数 `version`、相对可执行路径 `executable`、`executable_sha256`，以及位于扩展命名空间下的 `handlers`、`rpc_methods` 和 `core_inputs`。Host 默认要求 `domain.trust.*` 管理的可信 Ed25519 签名（登记时可显式传 `require_trusted_signature: false`），核对可执行文件摘要，并通过标准输入输出上的 JSON-RPC 2.0 NDJSON 执行 `extension.describe` 握手。[外部扩展实现](../../../crates/adapters/src/extensions/external_extensions/mod.rs)

1. 调用 `extension.external.review`，在 `dir` 参数中提供 Host 本机目录。响应包含签名状态、权限、风险标记和 `review_digest`。
2. 调用 `extension.external.register` 或 `extension.external.upgrade`，提交同一 `dir` 和 `approved_review_digest`。升级要求更高版本号。Host 在候选进程完成握手并提交 SQLite 后发布新版本。已开始的调用继续使用原进程。工作流会检查冻结的扩展摘要，避免将旧版本的方案交给升级后的进程。
3. `extension.external.list` 返回登记项及 `active`、`disabled` 或 `degraded` 状态。`extension.external.unregister` 按 `id` 禁用该扩展，并撤回处理器、动态 RPC 和提供者。登记记录保存在数据集的 `domain-packages.sqlite3`，状态数据按扩展 ID 保留。Host 重启会复验启用项的目录、签名和已审阅摘要。损坏或失去信任的扩展进入降级状态，Host 在启动时暂缓激活依赖它的领域包。[登记与恢复](../../../crates/adapters/src/extensions/external_extensions/registry.rs)

清单还可以声明处理器语义和工具记录。`handlers[]` 的每项除 `name`、`read_only`、`requires_network` 外，可写 `requires_runtime_lease`（步骤需要冻结的执行运行时）、`reconciliation`（`none`、`state_publication`、`open_delivery`、`finalize_delivery`、`remote_publish`，决定结果未知时引擎如何恢复）和 `optional_when_input_field_null`（`[输入端口, 字段]`，字段为 `null` 时跳过该步骤）。`tools[]` 为处理器发布工具记录：`identity` 必须以扩展 id（点换成连字符）加连字符开头，`handler` 必须是已声明的处理器，`input_schema` 与 `output_schema` 为对象模式。这些记录随扩展注册为配置包，领域包经 `requires.extensions` 依赖该扩展即可引用，扩展被替换或卸载时一并撤回。这两部分都在签名覆盖的清单里。[清单语义与工具记录](../../../crates/adapters/src/extensions/external_extensions/tool_records.rs) · [工作流端到端用例](../../../crates/engineering-adapters/tests/external_tool_workflow.rs)

`concurrency`（1–8，默认 1）声明同时可运行的调用数，每个调用独占一个进程，进程按需启动并在空闲时复用，超时或失败的进程不再复用。默认 1 时扩展只有一个进程，所有调用依次执行，适合在内存里保存状态的扩展。大于 1 时各进程内存独立，不能同时声明 `tick_stage`、`workspace_leases` 或 `on_entity_purge`。排队等待空闲进程不占用调用自己的执行时间：等待上限和执行上限各是该处理器的超时。声明并发会出现在审阅的 `concurrency` 里。

扩展描述符的 `satisfies`（外部清单同名字段）声明新主版本兼容的旧主版本：精确版本不存在时，请求旧版本的调用方由满足它的最高版本回答；包的 `requires.extensions`、协议协商、项目启用事实都按“自身版本加兼容版本”判断。不兼容的主版本仍以各自的处理器名并存。限制：外部扩展登记表按 id 为键，同一 id 的两个外部主版本不能同时登记。

交付物格式还包括 `file`（材料引用列表）和扩展格式 `x.<扩展>/<名字>`。

随 Host 发布的扩展（`extensions/` 目录，与 Host 可执行文件同级，或由 `DEVDESK_BUILTIN_EXTENSIONS` 指定）在 Host 启动时自动启用，不需要运营者审阅：发布密钥在编译时通过 `DEVDESK_BUILTIN_EXTENSION_KEYS` 写进 Host，只有该密钥签名且通过校验的扩展会启用，审阅摘要由 Host 自己按该包计算并视为已批准。缺失、被改动、签名不符或握手失败的包被跳过并在 `extension.external.list` 中以 `builtin: true`、`degraded` 列出，Host 照常启动。`extension.external.unregister` 关闭内置扩展且重启后仍然关闭；运营者手动登记同 id 的扩展始终优先，手动登记也会解除关闭。[内置扩展](../../../crates/adapters/src/extensions/external_extensions/builtin.rs) · [测试](../../../crates/adapters/tests/builtin_extensions.rs)

清单的 `files` 把进程运行所需的附加文件（库、模型、脚本）按相对路径固定到 SHA-256，随可执行文件一起落入私有目录，并在每次启动进程前重新核对，文件在磁盘上被改动就拒绝运行。文件数量和大小没有平台上限。处理器的 `timeout_secs`（1 到 600，默认 30）限定单次调用的时长，超时的进程会被终止，下一次调用重新启动。调用的参数里点名的材料（`MaterialRef`）可由扩展通过宿主回调 `host.material.read` 分块读取，参数为 `material_id`、`sha256`、`offset` 和可选的 `max_bytes`（单块最多 1 MiB），返回 `content_base64`、`size` 和 `eof`。参数里没有点名的材料即使在同一项目内也会被拒绝（`permission_denied`），读取经过内核的授权和摘要核对。

处理器声明 `writes_materials: true`（不能同时是 `read_only`）后，扩展可以用 `host.material.put` 分块写出自己生成的文件：参数为 `upload_id`、`name`、`purpose`、`offset`（必须等于已收到的字节数，按顺序）、`content_base64` 和 `last`。最后一块到达时，宿主在 `extension:<扩展 id>` 隔离键下封存为项目材料并返回引用，相同字节重试得到同一个材料。一次调用可同时写多个文件，数量和总大小没有平台上限，调用结束时未封存的内容丢弃。审阅摘要会标出 `writes_project_materials` 风险标记。文件内容是否合法由扩展负责，宿主只核对封存时的容器类型和摘要。

默认的 `sandbox_profile: "restricted"` 在 macOS 使用 Seatbelt，在 Linux 使用 Bubblewrap。Host 从私有目录运行经摘要验证的可执行文件，清理子进程环境，提供单独的临时目录，并默认隔离网络。扩展需要将私有运行资源打包进可执行文件。清单或处理器的 `requires_network` 会进入审阅摘要并开启进程级网络权限。沙箱启动失败会拒绝加载。选择 `"unsandboxed"` 会在审阅中标为高风险，须显式审批对应摘要。[进程隔离](../../../crates/adapters/src/extensions/external_extensions/process_bridge.rs)

`host.state.get`、`put`、`delete` 和 `list` 回调使用当前调用的作用域与扩展命名空间。写入和删除核对 OCC 版本，单个状态值最多 256 KiB。`list` 支持 `prefix`，单次最多返回 7 条。在清单中声明 `core_inputs`、`workspace_leases`、`tick_stage` 或 `on_entity_purge` 可接入相应的宿主入口。工作区挂载须返回授权目录内的路径，可写挂载要求独占租约。项目作用域的处理器、动态 RPC 和生命周期钩子按项目绑定的领域包及其扩展依赖授权。[提供者桥接](../../../crates/adapters/src/extensions/external_extensions/providers.rs) · [外部 L1 验收用例](../../../crates/adapters/tests/wave2_wasm_and_external_l1.rs)

## 6. 适配器运行能力登记（[driver_capabilities.rs](../../../crates/spi/src/extensions/driver_capabilities.rs)）

已安装的适配器在启动时通过 `install_driver_capabilities` 注册 `DriverCapabilities`。工作流与会话层用 `driver_supports(provider, feature)` 查询驱动能力，不采信配置源 JSON 里的声明。

相关验证：[domain_protocol.rs](../../../crates/spi/src/protocol/domain_protocol.rs) 内联测试、[entities_create.rs](../../../crates/adapters/tests/entities_create.rs)、[v65_entity_recovery.rs](../../../crates/adapters/tests/v65_entity_recovery.rs)、[configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs)。
