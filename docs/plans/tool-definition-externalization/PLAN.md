# L0/L1 工具定义全部外置计划

**状态：2026-12-21 待评审，未实施。** 本文是方案，不代表已实现。依据 `restore/cleanup-regressions`（`b33f2197`）的源码盘点编写，行号以该提交为准。

**评审决定（2026-12-21）**：
- **本期范围是 T0–T5。** T2（实现注册表重构）保留在本期：它的主要收益是代码整洁，去掉手写名单和按名称的 `match` 分发，这一点同样重要。
- **T6（运行时目录覆盖）本期不做。** 改描述或 schema 时，用 RPC 写入新修订即可。

## 0. 目标

**目标。** L0/L1 暴露的每一个工具，其"定义"都来自外部 JSON 文件，Rust 只保留"实现"。

- **属于定义的**：身份与修订、名称、描述、输入输出 schema、所属扩展组、分类（控制、经理、数据面）、行为语义、绑定到哪个实现。
- **属于实现的**：处理函数、回执核对器、与实现一一对应的安全事实。

**完成标准：**
1. 新增或修改工具的描述、schema、分类、语义时，只改 JSON，不改 Rust（新的实现除外）。
2. Rust 生产代码中不再出现按工具名写死的列表，也不再出现写死某个修订号的工具引用。
3. 构建期和安装期都会双向校验 JSON 与 Rust 实现注册表：有定义没实现，或有实现没定义，都会失败。
4. 已发布的旧修订照常可读。行为变化通过发布新修订实现，不修改旧修订。

**非目标：**
- MCP 集成工具。它们是运行时从外部服务发现的（`host/src/workspace/integrations/integrations.rs:660`），本来就不是 Host 的定义。
- RPC 方法清单。它已经在 `rpc_contracts.json` 中，本计划只把工具与 RPC 的映射写清楚。

## 1. 现状

### 1.1 已经外置的部分

| 类型 | 位置 | 加载方式 |
|---|---|---|
| 内核工具（57 个） | `kernel/core/tools/*.json` | 构建时由 `scripts/rust/catalog_build.rs` 生成常量 `TEMPLATE_FILES`，经 `include!` 嵌入（`crates/adapters/build.rs:7`），首次启动写入 `source_definitions` |
| 工程扩展工具（10 个） | `kernel/engineering/tools/*.json` | 同上，常量为 `ENGINEERING_FILES`（`crates/engineering/build.rs:5`），作为扩展包注册（`engineering/src/lib.rs:1327`） |
| 领域包工具 | `plugins/*/catalog/tools/*.json` | 运行时随 ZIP 安装，`implementation: domain` 绑定包内 handler |
| 外部签名扩展的工具 | 扩展清单 | 由清单生成记录（`external_extensions/tool_records.rs:131-176`） |
| 其他 identity（model、harness、sandbox、role、capability、agent、skill、spec、delivery、workflow、standard、权限预设） | `kernel/core/<类型>/*.json` 与 `plugins/*/catalog` | 与工具相同 |

**运行时无法覆盖内核文件。** 生产代码不会从磁盘读 `kernel/`，也没有环境变量指向目录。内核 JSON 改动后必须重新构建，或者通过 RPC 写入新修订。

### 1.2 仍然写死在 Rust 里的部分

| 编号 | 写死的内容 | 位置 |
|---|---|---|
| H1 | **按名称绑定。** `platform` 工具没有 `handler` 字段，靠 `qualified_name` 与已注册的处理器名相等来绑定 | `crates/core/src/entity/governance.rs:66-77` |
| H2 | **处理器注册表。** `KERNEL_HANDLERS` 共 48 项，是手写常量 | `crates/spi/src/extensions/handler_registry.rs:262` |
| H3 | **处理器语义。** `ToolSemantics` 包含只读、联网、运行时租约、快照、核对器、恢复类别、只读操作列表等，都在 Rust 中逐项设置 | `handler_registry.rs:118-190` 及各扩展描述符 |
| H4 | **按名称分发。** 用 `match qualified_name` 选择实现 | `core/src/platform/platform_facts.rs:193-262`、`core/src/session/agent_context.rs:267-332`、`host/src/domains/mod.rs:157-197`、`adapters/src/extensions/core_workspace.rs:358` |
| H5 | **分类名单。** `CONTROL_TOOLS`、`MANAGER_TOOLS`、`DATA_PLANE_TOOLS`（最后一个只在测试中） | `core/src/workflow/controller/controllers.rs:4`、`manager_workspace.rs:4`、`planning/plan_scope.rs:140` |
| H6 | **整个定义在 Rust 中构造。** `core.workspace.{prepare,write,snapshot,export}` 用 `json!` 生成 schema，没有描述 | `adapters/src/extensions/core_workspace.rs:171-318` |
| H7 | **整个定义在 Rust 中构造。** `agent.experience.{list,read}` 的 schema 与描述 | `domain/src/agent_context.rs:7-39`，由 `adapters/src/harness/protocol.rs:110` 下发 |
| H8 | **运行时改写。** 工作流场景下改写 `spec.lint` 的 schema 和说明 | `core/src/platform/workflow_lint.rs:10-36` |
| H9 | **一次性的合成定义** | `host/src/transport/material_delegate.rs:73`、`engineering/src/delivery_recovery/publication_retry.rs:333` |
| H10 | **写死的修订引用**：`material-process:1/:4`、`package-prepare:1/:2`、`agent-message:1`、`trial-snapshot:1`、`outputs-read:3` | `host/src/transport/material_processor.rs:43-46`、`host/src/domains/release/lifecycle.rs:12,1395`、`holdout.rs:26`、`core/src/session/agent_messages.rs:22`、`adapters/src/workflow/operational_reads.rs:88`、`engineering/src/workspace/trial_workspaces.rs:136` |
| H11 | **L1 扩展描述符。** 扩展 id、版本和处理器分组只在 Rust 中：`core.workspace/1` 4 个、`engineering.git/1` 10 个、`engineering.tests/1` 2 个、`ocr.local/1` 0 个 | `adapters/src/extensions/core_workspace.rs:17-18,201-236`、`engineering/src/lib.rs:85-226`、`adapters/src/extensions/local_ocr.rs` |
| H12 | **外部扩展的读写分类。** `material.document.*` 的 `READERS`/`PRODUCERS` | `host/src/transport/material_delegate.rs:40-58` |
| H13 | **有实现、没有定义的内部处理器**：`git.candidate`、`git.advance`、`git.publish` | `engineering/src/lib.rs` |

**量级。** 生产代码中按身份引用的字面量约 30 处。处理器名字面量（如 `"workflow.start"`）约 1050 处，含内联测试。

## 2. 设计原则

### 2.1 定义与实现的分界

不能把 `ToolSemantics` 原样搬进 JSON。其中一部分是**关于代码的事实**，例如"这个实现会写盘""会联网""用哪个核对器恢复"。如果改 JSON 就能声明"只读"，管理员或领域包就能借此把有副作用的工具放进只读权限，形成越权。因此做如下拆分：

| 归 JSON（定义，可演进） | 归 Rust（实现契约，与代码同改） |
|---|---|
| 名称、描述、输入输出 schema、示例 | 处理函数 |
| 分类：`control` / `manager` / `data_plane` / `internal` | **副作用上限**：`pure`、`workspace_write`、`project_write`、`external` |
| 行为语义：`requires_runtime_lease`、`produces_workspace_snapshot`、`preserves_workspace_continuation`、`emits_verification_report`、`supports_independent_check_authoring`、`optional_when_input_field_null` | 是否**可能**联网 |
| 声明的只读操作和使操作产生副作用的参数（`read_only_operations`、`effectful_when_argument`） | 核对器实现（`ReceiptVerifier`），按 id 引用 |
| 绑定：`handler`（实现 id）、所属扩展组 | 恢复类别（`ReconciliationKind`），与核对器配套 |

**校验规则：JSON 只能比实现契约更严格，不能更宽松。**
- 声明 `read_only` 时，实现的副作用上限必须是 `pure`；`read_only_operations` 中的每个操作必须在实现契约允许的只读操作集合内。
- 实现可能联网时，JSON 必须声明 `requires_network: true`。实现不联网时，JSON 也可以声明联网（更严格）。
- `verifier` 和 `reconciliation` 必须与实现契约**相等**，因为恢复路径由代码决定。

### 2.2 绑定显式化

- `platform` 工具新增 `data.handler` 字段（实现 id），不再依赖 `qualified_name` 相等。`qualified_name` 只作为对 Agent 暴露的名称。
- 旧修订没有 `handler` 字段时，按 `handler = qualified_name` 读取。这是旧修订唯一的兼容规则，写在 `governance.rs` 的解码里。
- 这样同一个实现可以被多个工具定义复用（不同 schema 或说明的变体），H8 可以由此消除。

### 2.3 实现注册表由宏收集，不再手写名单

Rust 侧只保留"实现 id → 函数 + 实现契约"。用一个宏在实现旁边就地注册，例如：

```rust
register_handler!(id = "workflow.start", contract = HandlerContract::project_write(), run = workflow_start);
```

通过 `inventory`/`linkme` 或 build 生成的表汇总。`KERNEL_HANDLERS`、扩展描述符中的处理器列表和 H5 的三个名单都由此派生或删除。

## 3. 分阶段实施

### T0 基线与守卫（先加锁，再迁移）

| 工作项 | 内容 |
|---|---|
| T0.1 一致性检查 | 新增 `scripts/check/check-tool-definitions.py`，或写成 `crates/adapters/tests/` 下的测试，列出三方集合：Rust 注册的处理器、`kernel/*/tools` 中的定义、扩展清单中的处理器。打印差异；迁移期用白名单逐项清零 |
| T0.2 字面量守卫 | 用 `rg` 扫描生产代码中的 `"builtin-tool-…:<n>"`、`"engineering-tool-…:<n>"` 修订字面量，数量只减不增（ratchet） |
| T0.3 文档 | 在 [内核目录文档](../../kernel/README.md) 中记录"定义与实现分界"（§2.1） |

### T1 schema 与绑定

| 工作项 | 内容 |
|---|---|
| T1.1 扩展工具 schema | `schemas/tool.schema.json` 及其引用的定义新增可选字段：`handler`、`categories[]`、`semantics{…}`、`variants`（见 T3.3）。全部可选，保证旧修订可读 |
| T1.2 绑定校验 | `governance.rs:66-77` 改为校验 `handler`（缺省时取 `qualified_name`）是否在实现注册表中；`domain_packages/package.rs:853-860,963-969` 对 platform 类型的领域工具做同样校验 |
| T1.3 解码 | `ToolDefinition`（`domain/src/configuration/governance.rs:244-266`）增加字段；解码后得到 `ResolvedTool { definition, contract }` 供调用方使用 |

### T2 实现注册表重构

| 工作项 | 内容 |
|---|---|
| T2.1 注册宏 | 在 `crates/spi` 中定义 `HandlerContract`（副作用上限、可能联网、核对器 id、恢复类别、允许的只读操作集合）和注册宏 |
| T2.2 迁移内核处理器 | 把 `KERNEL_HANDLERS` 的 48 项逐个改为就地注册，删除手写常量 |
| T2.3 迁移扩展处理器 | `engineering.git/1`、`engineering.tests/1`、`core.workspace/1` 的处理器同样改为就地注册，并标注所属扩展 |
| T2.4 分发去 `match` | H4 的四处 `match qualified_name` 改为查注册表并调用。保留 `match` 的地方只能是同一实现内部按 `operation` 参数的二级分发 |

### T3 把 Rust 中构造的定义搬进 JSON

| 工作项 | 内容 |
|---|---|
| T3.1 `core.workspace.*` | 新建 `kernel/core-workspace/`（manifest + 4 个工具 JSON，补齐描述），用 `catalog_build::embed` 嵌入；`core_workspace.rs` 的 `json!` 定义删除，`configuration_bundle()` 改为读取嵌入文件 |
| T3.2 `agent.experience.*` | 迁到 `kernel/core/tools/builtin-tool-agent-experience-{list,read}-v1.json`；`agent_context_tools()` 从已安装的源中读取 |
| T3.3 `spec.lint` 工作流变体 | 新建工具定义 `builtin-tool-workflow-spec-lint`，`handler: "spec.lint"`，带上工作流场景的 schema 和 `USAGE` 文本；`workflow_lint.rs` 不再改写 schema，只在工作流场景下选择这个工具 |
| T3.4 合成定义 | `material_delegate.rs:73` 和 `publication_retry.rs:333` 改为引用正式工具定义（如不对 Agent 暴露，则 `categories: ["internal"]`） |
| T3.5 内部处理器 | 为 `git.candidate/advance/publish` 补齐 `categories: ["internal"]` 的定义，让 T0.1 的检查做到双向无例外 |

### T4 分类、语义与修订引用

| 工作项 | 内容 |
|---|---|
| T4.1 分类字段 | 给所有内核工具的新修订补上 `categories`；`CONTROL_TOOLS`/`MANAGER_TOOLS` 的使用点（`controller_calls.rs:888,907`、`platform_observations.rs:180-184`、`configuration_publication.rs:887`）改为读工具定义；`DATA_PLANE_TOOLS` 测试改为检查"每个工具恰有一个主分类" |
| T4.2 语义字段 | 把 `ToolSemantics` 中归 JSON 的部分写进新修订的 `semantics`；按 §2.1 的规则校验 JSON 与实现契约。旧修订没有该字段时，回退到实现契约中的默认语义（与今天行为一致） |
| T4.3 去掉写死的修订 | H10 的 7 处改为两种方式之一：在 `kernel/core/defaults.json` 中新增 `tool_selections: { "<用途>": "<identity>:<revision>" }` 由默认选择决定；或者按 `handler` 查"当前绑定的最高修订"。规则与 `release/lifecycle.rs` 已采用的"最高已绑定修订，其次包默认值"保持一致 |
| T4.4 外部扩展读写分类 | `material_delegate.rs:40-58` 的 `READERS`/`PRODUCERS` 改为读取扩展清单中工具的 `semantics` 和实现契约 |

### T5 L1 扩展描述符外置

| 工作项 | 内容 |
|---|---|
| T5.1 扩展清单 | 每个内置 L1 扩展新建 `kernel/<extension>/extension.json`，包含扩展 id、SPI 版本、提供的工具组、需要的能力（如 Docker、联网）、依赖的环境变量说明（如 `ocr.local/1` 的 `DEVDESK_LOCAL_OCR_MODEL`） |
| T5.2 描述符生成 | `engineering/src/lib.rs:85-226` 与 `core_workspace.rs:201-236` 的描述符改为"读取嵌入的清单 + 按扩展 id 过滤注册表"，不再手写处理器列表 |
| T5.3 与外部扩展同构 | 内置扩展清单使用与 `extensions/material-document` 签名扩展相同的清单 schema（不要求签名），内置与外部两条加载路径共用一个校验器 |

### T6 运行时目录覆盖（本期不做）

| 工作项 | 内容 |
|---|---|
| T6.1 覆盖目录 | 新增 `devdesk-host --catalog-overlay <dir>`：启动时读取目录中的 identity JSON，走标准的新修订写入路径（`source_definitions` 只增）和 T1.2 的校验，不替换嵌入内容 |
| T6.2 权限 | 只允许运营者在启动参数中指定；记录审计事件；目录中的工具只能绑定已注册的实现 |

这一项能让"改描述或 schema"不必重新构建 Host。但现在用 RPC 写入新修订已经能达到同样效果，所以本期不做。

## 4. 测试与验收

| 编号 | 验证 | 通过条件 |
|---|---|---|
| A1 | 一致性检查 | 注册表、内核工具定义、扩展清单三方双向一致，白名单为空 |
| A2 | 字面量守卫 | 生产代码中写死修订的工具引用为 0；`match qualified_name` 分发为 0 |
| A3 | 只改 JSON | 修改一个内核工具的描述和 schema 并发布新修订，不改 Rust，Agent 看到的工具定义随之变化，旧修订的运行记录照常可读 |
| A4 | 复用实现 | 两个工具定义绑定同一个 `handler`，各自 schema 不同，均可执行 |
| A5 | 越权拒绝 | 把有写副作用的工具声明为只读，或漏声明联网，安装和构建都被拒绝，错误信息指出具体字段与实现契约 |
| A6 | 旧修订兼容 | 用 `fa02dc44` 时期的数据目录启动，旧工具修订（无 `handler`、无 `semantics`）解析出的行为与改造前相同 |
| A7 | 纯 L0 构建 | `cargo build --no-default-features -p devdesk-host` 通过，工程扩展的定义和实现都不出现 |
| A8 | 全量门禁 | `cargo test --workspace`、`check-style.sh`、`check-defaults.sh`、`check-architecture.sh` 全绿 |

## 5. 风险

| 风险 | 对策 |
|---|---|
| 语义迁移时漏掉或误设标志，改变调度或权限行为 | T4.2 先生成"迁移前后每个工具的有效语义"对照表并断言一致，再删除 Rust 侧的设置 |
| 约 1050 处处理器名字面量 | 不追求清零。只清理分发和名单；测试中的名称保持不变 |
| 新修订大量产生，用户项目需要升级绑定 | 只给有实际变化的工具发新修订；`categories`/`semantics` 缺省时从实现契约回退，旧修订不强制升级 |
| 注册宏依赖链接期收集（`inventory`/`linkme`） | 若与 `forbid(unsafe_code)` 或平台冲突，退回 build.rs 扫描生成 |

## 6. 工作量粗估

本期：T0–T1 约 1 周；T2 约 2 周；T3 约 1 周；T4 约 1.5 周；T5 约 1 周。
不在本期：T6 约 0.5 周。
