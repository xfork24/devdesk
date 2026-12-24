# 内核资源目录（`kernel/`）与权限后端

`kernel/` 保存随 Host 编译打包的内置配置目录，包括通用内核目录 `kernel/core/`、通用工作区目录 `kernel/core-workspace/` 与软件工程扩展目录 `kernel/engineering/`，以及各扩展组的 `extension.json` 清单；`permissions/backends/` 则保存各 Harness 与容器沙箱的底层执行后端资产。

## 1. `kernel/` 与领域包（`plugins/`）的分工

DevDesk 采用“通用内核 + 可选扩展组 + 运行时领域 ZIP”的三层供给模型：

| 目录 | 归属与前缀 | 装配方式 | 可用范围 |
|---|---|---|---|
| `kernel/core/` | 通用内核，标识前缀 `builtin-` | 由 `crates/adapters/build.rs` 编译嵌入 `TEMPLATE_FILES`，Host 启动时通过 `factory_bundle::initialize()` 全局安装一次 | 所有项目与空领域始终可用 |
| `kernel/core-workspace/` | `core.workspace/1`，标识前缀 `core-workspace-` | 由 `crates/adapters/build.rs` 嵌入 `CORE_WORKSPACE_FILES`，随通用适配器注册 | 按领域包在 `requires.extensions` 中声明的扩展组向项目开放 |
| `kernel/engineering/` | 工程扩展，标识前缀 `engineering-` | `crates/engineering/build.rs` 嵌入 `ENGINEERING_FILES`，由 `devdesk_engineering::configuration_bundle()` 解码并随工程扩展注册 | 按领域包在 `requires.extensions` 中声明的扩展组向项目开放 |
| `plugins/<id>/` | 独立领域包，标识前缀 `{id}.` | 经 `@devdesk/domain-sdk` 校验打包为独立 ZIP，在 Host 运行时导入并激活 | 仅在对应领域包激活后对其所属项目可用 |
| `permissions/backends/` | 执行后端与内核安全策略 | 由 `crates/adapters/src/security/permissions.rs` 编译嵌入并在编译策略前校验 SHA-256 | 运行时随 Harness 与 Docker 沙箱自动匹配 |

`kernel/core/` 只承载领域无关的底层运行定义（模型、模型服务、模型目录、Harness、Sandbox、权限预设、通用平台工具、原生工具占位）以及空领域自检所需的最小管理套件；任何具体行业词汇、业务对象与交付流程均放在独立领域 ZIP 中。

## 2. 编译期校验与嵌入链路

`adapters` 与 `engineering` 各有一个构建脚本，分别校验和嵌入自己的出厂目录。两者都监听相应目录与共用 `schemas/` 的变化。 [内核构建脚本](../../crates/adapters/build.rs) · [工程构建脚本](../../crates/engineering/build.rs)

```mermaid
flowchart LR
  Core["kernel/core/"] --> CoreBuild["crates/adapters/build.rs"]
  Eng["kernel/engineering/"] --> EngBuild["crates/engineering/build.rs"]
  Schemas["schemas/"] --> CoreBuild
  Schemas --> EngBuild
  CoreBuild -->|"清单与源定义校验"| Gen1["OUT_DIR/template_files.rs (TEMPLATE_FILES)"]
  EngBuild -->|"清单与源定义校验"| Gen2["OUT_DIR/engineering_files.rs (ENGINEERING_FILES)"]
  Gen1 --> Init["factory_bundle::initialize() → 全局配置目录"]
  Gen2 --> Gate["devdesk_engineering::register() → 按 requires.extensions 门控装配"]
```

具体流程如下：

1. **Manifest 与源定义校验**：`read_catalog()` 读取目录中的 `manifest.json`，先用 `schemas/template-manifest.schema.json` 校验清单结构，再依次读取 `defaults`、`usage_index` 以及 `types` 下列出的每一个源定义文件，并用 `schemas/source-definition.schema.json` 校验每一条源记录，同时断言 `source["type"]` 与清单分类一致。
2. **`*_file` 正文收集**：若源定义 `data` 对象中存在以 `_file` 结尾的字段（指向同级或相对路径正文文件），构建脚本一并读取并写入静态表；运行时 `factory_bundle::read_bundle()` 将 `*_file` 内联为去掉后缀的字段，并把所有源文本、默认值和引用索引纳入内容哈希计算。
3. **独立静态表**：
   - `CORE_WORKSPACE_FILES` 供通用工作区扩展使用。
   - `TEMPLATE_FILES` 供 `factory_bundle::initialize()` 使用，通过 `OnceLock` 保证只安装一次，同时注册驱动能力表（`install_driver_capabilities`）并写入内置配置包（`install_configuration_bundle`）。
   - `ENGINEERING_FILES` 由 `configuration_bundle()` 惰性解码，随 `devdesk_engineering::register()` 注册。领域包装载时按 `requires.extensions` 与处理器归属筛选并并入可见源目录。 [注册入口](../../crates/engineering/src/lib.rs#L1224) · [领域包源装配](../../crates/adapters/src/domain_packages/package.rs#L886)
4. **出厂默认快捷读取**：`factory_bundle.rs` 同时提供 `packaged_harness()`、`packaged_runtime()` 与 `packaged_permission_presets()`，使 Host 在尚未初始化项目数据集之前也能直接读取内置 Harness、默认执行配方和权限预设。通用工作区扩展的工具源由 `CoreWorkspaceExtension::configuration_bundle()` 提供，随通用适配器注册。 [内核配置读取](../../crates/adapters/src/configuration/factory_bundle.rs) · [通用工作区工具源](../../crates/adapters/src/extensions/core_workspace.rs#L234)
5. **旧数据集补发**：数据集的目录只在首次初始化时写入一次。之后每次打开，`Engine::bootstrap()` 会补发当前内核新增、而数据集缺少的工具、技能与 Sandbox 修订，因为领域包和 L1 工具按确切修订引用它们。跟随“最新修订”的默认 Sandbox 会随之指向新修订，项目已保存的选择不变。模型、Harness 等其他类型仍通过模板更新或重置进入数据集。 [补发实现](../../crates/core/src/configuration/adoption/templates.rs)

## 3. 校验与维护命令

修改 `kernel/`、`permissions/` 或 `schemas/` 后，使用以下命令完成离线校验与引用索引同步：

| 命令 | 检查范围 |
|---|---|
| `./scripts/check/check-defaults.sh` | 校验 `kernel/core`、`kernel/engineering` 及内置插件目录的命名空间归属、修订唯一性、引用闭合与未收录孤立文件 |
| `./scripts/check/check-permissions.sh` | 校验 `permissions/backends/manifest.json` 全部 12 个资产的 SHA-256 摘要，并用 Draft 2020-12 JSON Schema 校验全部内置权限预设与后端清单 |
| `python3 scripts/check/configuration_usage.py` | 调用 SDK 统一的 `usage-index.mjs` 核对 `kernel/core`、`kernel/engineering` 及两个内置领域包目录的引用索引是否最新（传 `--write` 可刷新） |
| `cargo test -p devdesk-adapters --test schema_contracts --locked` | 在 Rust 侧回归验证所有内嵌配置、工具、权限与 Schema 契约 |
| `python3 scripts/check/check-tool-definitions.py` | 工具定义守卫：生产代码中写死的工具修订字面量与按 `qualified_name` 的 `match` 分发只减不增（基线 `scripts/check/tool-definition-ratchet.json`）；`categories` 格式、`tool_selections` 指向的工具身份存在 |
| `cargo test -p devdesk-engineering-adapters --lib tool_definition_consistency --locked` | 实现注册表、内核工具定义与内置扩展清单三方双向一致，无白名单 |

## 4. 工具定义与实现的分界

L0/L1 的每个平台工具分两半：**定义**在 `kernel/` 的 JSON 里，**实现**在 Rust 里，各管各的。

| 归 JSON（定义，发布新修订演进） | 归 Rust（实现契约，与代码同改） |
|---|---|
| `qualified_name`、`description`、输入输出 schema | 处理函数 |
| `handler`：绑定的实现 id。旧修订没有该字段时按 `qualified_name` 绑定 | 副作用上限 `SideEffect`：`pure` / `workspace_write` / `project_write` / `external` |
| `categories`：`control` / `manager` / `data_plane` / `agent` / `workflow_step` / `internal`，第一个为主分类 | 是否**可能**联网 |
| `semantics`：只读、联网、运行时租约、快照、核验报告、按输入字段跳过、只读操作等 | 回执核对器（`verifier`，按扩展组引用）与恢复类别（`reconciliation`） |
| 扩展身份、所需能力与环境变量：`kernel/<扩展>/extension.json` | 处理器在实现旁用 `handler_registrations!` 登记（`HandlerContract`） |

**JSON 只能比实现契约更严格。** 安装时（`governance.rs` 调用 `validate_platform_definition`）和测试中都会拒绝：给 `pure` 以外的实现声明 `read_only`；实现可能联网却没有声明 `requires_network`；`verifier`、`reconciliation` 与实现不相等；`read_only_operations` 既不为空也不等于实现允许的集合。错误信息指出字段与实现契约。即使绕过校验，运行时也取两者中更严格的一方（`tool_binding::resolve`）。

**旧修订照常可读。** 没有 `handler` 的修订按 `qualified_name` 绑定；没有 `categories` / `semantics` 的修订使用实现契约中的默认值，即改造前的行为。只有行为确实变化时才发布新修订。

**按用途接受的修订。** 少数行为只属于某些已发布修订（如 `material.process:4` 的渲染计划、托管的 `package.prepare:2`）。这些修订写在 `kernel/core/defaults.json` 与 `kernel/engineering/defaults.json` 的 `tool_selections` 中，代码按用途名查询（`devdesk_core::tool_selected`），不再写死修订号。

**一个实现，多个定义。** 同一 `handler` 可以由多个定义绑定，例如 `builtin-tool-workflow-spec-lint:1` 是 `spec.lint` 在工作流步骤中的变体：工作流场景下选择它的 schema 与说明，不再在运行时改写 `spec.lint` 的 schema。

内核处理器在各自实现模块中登记，由 `devdesk-core` 汇总后装入 SPI 注册表（`extension_spi/kernel_handlers.rs`）；控制器、经理工具集合由 `categories` 派生（`control_tools()`、`manager_tools()`），不再有手写名单。

## 5. 文档导航

### 本目录

- [L0/L1 Agent 工具（`agent-tools.md`）](agent-tools.md)：工具定义与处理器的位置、注册、Agent 如何看到工具、一次调用如何执行，以及新增工具的步骤。
- [通用内核目录清单（`core-catalog.md`）](core-catalog.md) 收录 `kernel/core/`（`core-v20`）全部 15 类、164 条源定义及默认设置。
- [工程扩展目录清单（`engineering-catalog.md`）](engineering-catalog.md)：`kernel/engineering/`（`engineering-v3`）全部工程工具（含 3 条 `internal` 定义）、扩展组描述符、钩子与门控机制。
- [权限预设与执行后端（`permissions-and-backends.md`）](permissions-and-backends.md)：`kernel/core/permissions/profiles/` 与 `permissions/backends/` 的职责划分、8 个执行后端及 Linux AppArmor 策略安装。

### 相关设计及源码文档

- [配置源与冻结机制](../design/configuration.md)
- [适配器出厂资源与配置加载](../crates/devdesk-adapters/factory-and-configuration.md)
- [工程扩展模块总览](../crates/devdesk-engineering/overview.md)
- [安全与权限设计](../design/security.md)
- [工具与原语参考](../design/reference/tools-and-primitives.md)
