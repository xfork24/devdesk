# L0/L1 工具定义外置：执行记录

**状态：2026-12-21 实现了 T0–T5 的主体，仅做过初步验证（见 §3），未跑全量测试和端到端验收。** 计划见 [PLAN.md](PLAN.md)。T6 按评审决定不做。

## 1. 分阶段完成情况

### T0 基线与守卫

| 项 | 状态 | 说明 |
|---|---|---|
| T0.1 一致性检查 | 完成 | `crates/engineering-adapters/src/lib.rs` 的 `tool_definition_consistency` 测试：用内核注册表加全部内置扩展描述符构造完整注册表，读取 `kernel/{core,engineering,core-workspace}` 清单列出的全部工具定义。双向检查（每个定义绑定已注册实现、每个实现至少有一个定义），无白名单；声明了 `semantics` 的定义必须通过契约校验，且解析结果与实现默认值相等（计划 §5 的“迁移前后有效语义对照”）。另检查内置扩展清单与注册组一致 |
| T0.2 字面量守卫 | 完成 | `scripts/check/check-tool-definitions.py`，基线 `scripts/check/tool-definition-ratchet.json`：生产代码中 `"builtin-tool-…:<n>"` / `"engineering-tool-…:<n>"` 字面量 10 处、`match …qualified_name` 0 处，只减不增；同时检查 `categories` 格式与 `tool_selections` 指向的身份存在 |
| T0.3 文档 | 完成 | [内核目录文档](../../kernel/README.md) §4 记录定义与实现分界 |

### T1 schema 与绑定

| 项 | 状态 | 说明 |
|---|---|---|
| T1.1 schema | 完成 | `schemas/rpc.schema.json`：`NativeToolDefinition` 增加 `handler`、`categories`、`semantics`；`DomainToolDefinition` 增加 `categories`；新增 `ToolCategories`、`DeclaredToolSemantics`。`scripts/rust/catalog_build.rs` 在构建期对每个内核工具的 `data` 校验 `tool.schema.json`。`variants` 未加：T3.3 改用独立身份的变体定义，不需要该字段 |
| T1.2 绑定校验 | 完成（核心侧） | `core/src/entity/governance.rs` 对 platform 工具调用 `validate_platform_definition`：`handler`（缺省取 `qualified_name`）须已注册，`semantics` 须不宽于实现契约；非 platform 工具不得声明 `semantics`。`domain_packages/package.rs` 不归本任务，见 §4 |
| T1.3 解码 | 完成 | `ToolDefinition` 增加 `categories`、`semantics`（均可选），`handler_id()`、`primary_category()`；`tool_binding::resolve(contract, definition)` 得到实际语义（没有 `ResolvedTool` 结构体，调用方用 `definition_semantics(&definition)`） |

### T2 实现注册表

| 项 | 状态 | 说明 |
|---|---|---|
| T2.1 契约与宏 | 完成 | `spi/src/extensions/handler_registry.rs`：`SideEffect`、`HandlerContract`（副作用上限、默认分类、默认语义；联网、核对器、恢复类别、只读操作在语义中）、`HandlerRegistration`、`handler_registrations!`。不用 `inventory`/`linkme`（无 unsafe、无新依赖）：每个模块声明一个 `const`，由 crate 汇总 |
| T2.2 内核处理器 | 完成 | `KERNEL_HANDLERS` 删除。登记分布在实现模块：`agent_messages.rs`、`agent_context.rs`、`spec_lint.rs`、`manager_workspace.rs`、`controllers.rs`、`platform_facts.rs`；`core/src/extension_spi/kernel_handlers.rs` 汇总并在首次访问时装入 SPI 注册表（遮蔽 SPI 的全局访问函数，先 `ensure_kernel()`）。`agent.experience.{list,read}` 现在也是已注册的内核处理器 |
| T2.3 扩展处理器 | 完成 | `engineering.git/1` 登记在 `platform/platform_plan.rs`，`engineering.tests/1` 在 `testing/mod.rs`，`core.workspace/1` 在 `core_workspace.rs`；描述符的处理器列表来自这些登记 |
| T2.4 分发去 `match` | 完成（4 处） | `platform_facts.rs`（`KERNEL_PLANNERS`）、`agent_context.rs`（`CONTEXT_HANDLERS`）、`host/src/domains/mod.rs`（`PROJECT_SERVICES`）、`core_workspace.rs`（`RUNNERS`）改为按 `handler_id()` 查表调用。工程扩展内部的大 `match handler`（`platform_plan.rs`、`delivery/mod.rs`、`trial_workspaces.rs`）保留，但键已改为 `handler_id()` |

### T3 Rust 构造的定义搬进 JSON

| 项 | 状态 | 说明 |
|---|---|---|
| T3.1 `core.workspace.*` | 完成 | `kernel/core-workspace/`（清单、4 个工具、空 defaults、引用索引、`extension.json`），`adapters/build.rs` 嵌入为 `CORE_WORKSPACE_FILES`；身份与修订保持 `core-workspace-*:1`，内容与原 `json!` 相同，只补了描述（与 `4ab9f206` 补描述的先例一致） |
| T3.2 `agent.experience.*` | 完成 | `kernel/core/tools/builtin-tool-agent-experience-{list,read}-v1.json`，并列入 `kernel/core` 清单。`agent_context_tools()` 移到 core（`session/agent_context.rs`），读取已安装出厂目录中 `tool_selections.agent_context.v1` 选定的两个修订：上下文协议 `devdesk-agent-context/v1` 固定这两个修订，后续修订需要新协议版本 |
| T3.3 `spec.lint` 工作流变体 | 完成 | `builtin-tool-workflow-spec-lint:1`（`handler: spec.lint`，`qualified_name` 不变），由 `tool_selections.spec.lint.workflow_step` 选定。`workflow_lint_schema` 不再改写 schema，工作流场景下从已安装出厂目录选用该修订的 schema；单测断言它与原运行时改写结果逐字相同 |
| T3.4 合成定义 | 未做 | `host/src/transport/material_delegate.rs:73` 仍构造 `material.document.<op>` 的临时定义：外部扩展清单可以不发布 `tools`，没有正式定义可引用。`publication_retry.rs:333` 在 `#[cfg(test)]` 中，属于测试夹具 |
| T3.5 内部处理器 | 完成 | `kernel/engineering/tools/engineering-tool-git-{candidate,advance,publish}-v1.json`，`categories: ["internal"]`。内部工具不能编入 Agent 组合（`adoption/configuration.rs`）或工作流步骤（`configured_workflows.rs`），也不可从自由规划节点到达 |

### T4 分类、语义与修订引用

| 项 | 状态 | 说明 |
|---|---|---|
| T4.1 分类 | 完成（不发新修订） | 分类在实现契约中有默认值，旧修订没有 `categories` 时回退到它，行为与改造前相同。`CONTROL_TOOLS`/`MANAGER_TOOLS` 删除，改为 `control_tools()`/`manager_tools()`/`is_control_tool()` 由分类派生（顺序与原名单一致）；`control_query` 由“control 分类 + `pure`”派生。`platform_observations.rs`、`configuration_publication.rs`、`configured_workflows.rs` 读工具定义的分类。`DATA_PLANE_TOOLS` 测试改为“每个工具有主分类，且规划可达当且仅当含 `data_plane`”；`auto_planning` 改用 `plan_tool_definition_allowed`（有分类按分类，无分类按原命名空间前缀）。分类在计划的四种之外增加了 `agent`（Agent 自身的通信与上下文）和 `workflow_step`（只能由工作流步骤显式使用的管理面工具），否则 `agent.message`、`package.*` 等无处安放 |
| T4.2 语义 | 完成（不发新修订） | 语义查询改为按定义解析：`definition_semantics`、`stored_definition_semantics`（约 20 处）。只有本次新发布的定义声明了 `semantics`，且一致性测试断言其解析结果等于实现默认值。没有给 67 个既有工具批量发新修订：计划 §5 要求“只给有实际变化的工具发新修订”，批量升级会牵动 `plugins/` 中的引用 |
| T4.3 写死的修订 | 大部分完成 | 新增 `tool_selections`（`kernel/core/defaults.json`、`kernel/engineering/defaults.json`），`devdesk_core::tool_selected` / `devdesk_engineering::tool_selected` 按用途查询：`material_processor.rs` 3 处、`release/lifecycle.rs` 2 处、`release/holdout.rs`、`trial_workspaces.rs`。`agent-message:1` 的 4 处（`agent_messages.rs`、`rules.rs`、`operational_reads.rs`）改为“绑定 `agent.message` 处理器的任一修订”。剩余字面量见 §2 |
| T4.4 外部扩展读写分类 | 未做 | `material_delegate.rs` 的 `READERS`/`PRODUCERS` 保留。它们表达的是 Host 材料管线对哪些操作有结果复核（生产类要回读复核），不是工具定义；改为读扩展清单需要先在外部清单里表达“该操作的复核方式”，本期没有设计 |

### T5 L1 扩展描述符外置

| 项 | 状态 | 说明 |
|---|---|---|
| T5.1 扩展清单 | 完成 | `kernel/engineering-git/extension.json`、`kernel/engineering-tests/extension.json`、`kernel/core-workspace/extension.json`、`kernel/local-ocr/extension.json`：id、版本、说明、`privileged`、`requires_network`、`requires_docker`、环境变量说明、内核输入、钩子、资源、提供的输入、保护路径。放在 `kernel/engineering/` 之外，因为 `check-defaults` 拒绝目录中未收录的文件 |
| T5.2 描述符生成 | 完成 | `BuiltinExtensionManifest::embedded_descriptor(清单, 处理器登记)`；清单未声明联网而处理器可能联网时拒绝 |
| T5.3 与外部扩展同构 | 部分 | 共用格式号与身份规则（`validate_extension_identity`），但外部扩展加载路径 `external_extensions/mod.rs` 仍用自己的校验，未改为调用共享函数；外部清单还有可执行文件、签名等内置扩展没有的字段，所以不是同一个 serde 类型 |

## 2. 留下的写死内容

| 位置 | 内容 | 原因 |
|---|---|---|
| `host/src/domains/release/batches.rs:330`、`candidates.rs:30` | `material-process:4`、`package-prepare:1/:2` | 文件不在本任务范围内；可直接改用 `tool_selected("material.process.plan_render" / "package.prepare.holdout", …)` |
| `host/src/diagnostics/active_frontend_performance.rs:199-202`、`host/src/workspace/runtime/workflow_live.rs:146-150` | 探测工作流的 `tool_ref` | 这是诊断用的合成工作流，步骤必须引用精确修订；可改为“按 handler 取已绑定最高修订”，本期未做 |
| `core/src/session/conversation/rules.rs:924` | `workflow-outputs-read:3` | 位于测试函数中，守卫的测试截断没有识别 |
| `material_delegate.rs:20-41` | `READERS`/`PRODUCERS` | 见 T4.4 |
| `core/src/workflow/planning/plan_scope.rs:12` | `MANAGEMENT_TOOL_PREFIXES` | 作为无分类定义（旧修订、领域工具）的回退保留 |
| `engineering/src/platform/platform_plan.rs:465` 起、`delivery/mod.rs:249`、`trial_workspaces.rs:221` | 工程扩展内部 `match handler` | 已按 `handler_id()` 分发，未拆表 |
| `platform_facts.rs` `KERNEL_PLANNERS` 等 4 张表 | 处理器 id → 函数 | 这是实现注册表本身（实现侧），不是定义名单；一个测试可补充断言表中 id 都已登记 |

## 3. 验证

- `cargo check --workspace --locked --all-targets`：通过。
- `cargo test -p devdesk-spi --locked --lib`：通过。
- `cargo test -p devdesk-domain --locked --lib protocol_v1`：通过。
- `cargo test -p devdesk-core --locked --lib -- plan_scope workflow_lint tool_selections`：通过。
- `cargo test -p devdesk-engineering --locked --lib`：通过。
- `cargo test -p devdesk-adapters --locked --lib -- local_ocr core_workspace harness`：通过。
- `cargo test -p devdesk-engineering-adapters --locked --lib tool_definition_consistency`：通过。
- `./scripts/check/check-defaults.sh`、`python3 scripts/check/check-tool-definitions.py`：通过。
- `cargo test -p devdesk-adapters --features test-fixtures --locked --test schema_contracts tool_definition_schema`，以及 `--test phase4_l2_capabilities --test extension_spi --test wave2_wasm_and_external_l1`（覆盖 `core.workspace` 执行与外部扩展）：通过。
- `cargo test -p devdesk-host --locked --bin devdesk-host -- material_recovery agent_message holdout material_seam material_package bilateral`、`cargo test -p devdesk-core --locked --lib -- rules controller manager`：通过。
- `cargo clippy --workspace --locked --all-targets -- -D warnings`：通过。
- `cargo build --locked --no-default-features -p devdesk-host`（A7）：通过。

**出厂目录只由加载器嵌入。** `domain`、`core` 的生产代码不编入 `kernel/` 文件（`check-architecture.sh` 的规则）：`tool_selections`、协议 v1 工具和 `spec.lint` 变体都从 `install_configuration_bundle` 安装的出厂目录读取（`devdesk_core::{tool_selected, tool_selection, selected_tools}`）。未安装时读取**显式失败**（`configuration_required`），不会当作“未选定”。打开任一存储（`SqliteStore::open`）或 `factory_bundle::initialize()` 时都会安装，所以在有 `Engine` 的路径上不会出现；只能返回 `bool`/`Option` 的几处调用（`release/lifecycle.rs` 与 `holdout.rs` 的受管流程判定、`material_processor::recovery_fingerprint`、`workflow_lint::invalid_call` 的提前收敛）在这种情况下取保守结果，并在代码中注明。

内核处理器在首次经 core 访问注册表时装入。SPI 内部直接读注册表的路径（`domain_protocol::Capabilities::current()`、`extensions::group_of_handler`）不经过 core 的访问函数，因此 `Engine::new` 与 `factory_bundle::initialize()` 也会先调用 `ensure_kernel()`。

## 4. 需要其他文件负责人跟进

- `crates/adapters/src/domain_packages/package.rs:853-860,963-969`（T1.2）：领域包中 `implementation: platform` 的工具应改用 `handler_id()` 并调用 `devdesk_core::validate_platform_definition`。
- `crates/host/src/domains/release/batches.rs`、`candidates.rs`：改用 `tool_selected`（§2）。
- `web/`（Extended Tools 页面的 `extended-tools.descriptions.zh-CN.json`）：可改为读取工具定义的 `description`，不再单独维护描述。
- 为接入新字段，改动了两个不属于任何一方的测试文件中的 `ToolDefinition` 字面量（加 `..Default::default()`）：`crates/adapters/tests/phase4_l2_capabilities.rs`、`crates/adapters/tests/wave2_wasm_and_external_l1.rs`。
