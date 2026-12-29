# 内核资源目录（`kernel/`）与权限后端

`kernel/` 保存随 Host 编译的内置配置：通用内核目录 `core/`、通用工作区目录 `core-workspace/`、软件工程扩展目录 `engineering/`，以及各扩展组的 `extension.json`。`permissions/backends/` 保存各 Harness 与容器沙箱的执行后端资产。

这些目录供开发 Host 使用。集群入口（`devdesk-host --role …`）只注册通用扩展组，不注册工程扩展组，见[领域服务运行时手册](../runtime/README.md)。

## 1. `kernel/` 与领域包（`plugins/`）的分工

| 目录 | 归属与前缀 | 装配方式 | 可用范围 |
|---|---|---|---|
| `kernel/core/` | 通用内核，标识前缀 `builtin-` | 由 `crates/adapters/build.rs` 编译嵌入 `TEMPLATE_FILES`，Host 启动时通过 `factory_bundle::initialize()` 全局安装一次 | 所有项目与空领域始终可用 |
| `kernel/core-workspace/` | `core.workspace/1`，标识前缀 `core-workspace-` | 由 `crates/adapters/build.rs` 嵌入 `CORE_WORKSPACE_FILES`，随通用适配器注册 | 领域包在 `requires.extensions` 中声明该组后，它的项目才能使用 |
| `kernel/engineering/` | 工程扩展，标识前缀 `engineering-` | `crates/engineering/build.rs` 嵌入 `ENGINEERING_FILES`，由 `devdesk_engineering::configuration_bundle()` 解码并随工程扩展注册 | 同上，对应 `engineering.git/1` 与 `engineering.tests/1` |
| `plugins/<id>/` | 独立领域包，标识前缀 `{id}.` | 经 `@devdesk/domain-sdk` 校验打包为独立 ZIP，在 Host 运行时导入并激活 | 仅在对应领域包激活后对其所属项目可用 |
| `permissions/backends/` | 执行后端与内核安全策略 | 由 `crates/adapters/src/security/permissions.rs` 嵌入，编译策略前校验 SHA-256 | 按 Harness 与 Docker 沙箱选定 |

`kernel/core/` 只放与领域无关的定义：模型、模型服务、模型目录、Harness、Sandbox、权限预设、平台工具、原生工具占位，以及没有领域包时也可用的管理员、平台助手和问题诊断。行业词汇、业务对象和交付流程放在领域 ZIP 中。

`kernel/engineering-git/`、`kernel/engineering-tests/`、`kernel/local-ocr/` 和 `kernel/lighton-ocr/` 只有扩展清单，没有自己的源目录。两个 OCR 扩展组不提供工具，见 [OCR 说明](../sdk/ocr.md)。

## 2. 编译期校验与嵌入链路

`adapters` 与 `engineering` 各有一个构建脚本，共用 [`catalog_build.rs`](../../scripts/rust/catalog_build.rs) 校验并嵌入自己的目录，都监听相应目录与 `schemas/` 的变化。 [内核构建脚本](../../crates/adapters/build.rs) · [工程构建脚本](../../crates/engineering/build.rs)

```mermaid
flowchart LR
  Core["kernel/core/、core-workspace/"] --> CoreBuild["crates/adapters/build.rs"]
  Eng["kernel/engineering/"] --> EngBuild["crates/engineering/build.rs"]
  Schemas["schemas/"] --> CoreBuild
  Schemas --> EngBuild
  CoreBuild -->|"清单与源定义校验"| Gen1["TEMPLATE_FILES、CORE_WORKSPACE_FILES"]
  EngBuild -->|"清单与源定义校验"| Gen2["ENGINEERING_FILES"]
  Gen1 --> Init["factory_bundle::initialize() → 全局配置目录"]
  Gen2 --> Gate["devdesk_engineering::register() → 按 requires.extensions 门控装配"]
```

1. **清单与源定义校验**：构建脚本用 `schemas/template-manifest.schema.json` 校验 `manifest.json`，用 `schemas/source-definition.schema.json` 校验每条源记录，并核对记录的 `type` 与清单分类一致。`tool` 类型的 `data` 另用 `schemas/tool.schema.json` 校验。
2. **`*_file` 正文收集**：`data` 中以 `_file` 结尾的字段指向正文文件，构建脚本一并嵌入。运行时读取配置包时，把它内联为去掉后缀的字段，并把源文本、默认值和引用索引计入内容哈希。
3. **静态表**：
   - `CORE_WORKSPACE_FILES` 由通用工作区扩展读取。 [工具源](../../crates/adapters/src/extensions/core_workspace.rs)
   - `TEMPLATE_FILES` 供 `factory_bundle::initialize()` 使用，通过 `OnceLock` 保证只安装一次，同时注册驱动能力表（`install_driver_capabilities`）并写入内置配置包（`install_configuration_bundle`）。
   - `ENGINEERING_FILES` 由 `configuration_bundle()` 惰性解码，随 `devdesk_engineering::register()` 注册。领域包装载时按 `requires.extensions` 与处理器归属筛选，并入可见源目录。 [注册入口](../../crates/engineering/src/lib.rs) · [领域包源装配](../../crates/adapters/src/domain_packages/package.rs)
4. **直接读取出厂默认**：`factory_bundle.rs` 提供 `packaged_harness()`、`packaged_runtime()` 与 `packaged_permission_presets()`，项目数据集初始化之前也能读到内置 Harness、默认执行配方和权限预设。 [内核配置读取](../../crates/adapters/src/configuration/factory_bundle.rs)
5. **旧数据集补发**：数据集的目录只在首次初始化时写入。之后每次打开，`Engine::bootstrap()` 补发数据集缺少的 `tool`、`skill`、`sandbox` 与 `capability` 修订，以及数据集从未有过的其他标识，归档源除外。跟随“最新修订”的默认 Sandbox 会指向新修订，项目已保存的选择不变。已有标识的模型、Harness、Agent 等新修订仍通过模板更新或重置进入数据集。 [补发实现](../../crates/core/src/configuration/adoption/templates.rs)

## 3. 校验与维护命令

修改 `kernel/`、`permissions/` 或 `schemas/` 后运行以下离线校验：

| 命令 | 检查范围 |
|---|---|
| `./scripts/check/check-defaults.sh` | `kernel/core`、`kernel/engineering` 及两个内置领域包目录的标识归属、修订唯一性、引用闭合与未登记文件 |
| `./scripts/check/check-permissions.sh` | `permissions/backends/manifest.json` 登记的资产摘要，内置权限预设与后端清单的 JSON Schema。需要先安装 `scripts/check/requirements.txt` |
| `python3 scripts/check/configuration_usage.py` | 同样四个目录的引用索引是否最新，传 `--write` 可刷新 |
| `cargo test -p devdesk-adapters --features test-fixtures --test schema_contracts --locked` | Rust 侧的内嵌配置、工具、权限与 Schema 契约 |
| `python3 scripts/check/check-tool-definitions.py` | 生产代码中写死的工具修订与按 `qualified_name` 分发的 `match` 只减不增（基线 `scripts/check/tool-definition-ratchet.json`），`categories` 格式，`tool_selections` 指向的工具存在 |
| `python3 scripts/check/catalog-audit.py` | 列出 `kernel/core` 与两个内置领域包每个默认岗位的完整选择，并报告引用闭合但选得不对的情况：没有 Spec、默认工具修订不存在、原生工具与 Harness 不匹配、默认能力与岗位绑定不一致、旧的工具修订、技能要求调用没有的工具。有意为之的写进 `catalog-audit-exceptions.json` 并说明理由 |
| `cargo test -p devdesk-engineering-adapters --lib tool_definition_consistency --locked` | 实现注册表、内核工具定义与内置扩展清单三方一致，无白名单 |

`check-defaults.sh` 与 `configuration_usage.py` 不检查 `kernel/core-workspace/`，它由构建脚本和 Rust 测试覆盖。

## 4. 工具定义与实现的分界

L0/L1 的每个平台工具分两半：定义在 `kernel/` 的 JSON 里，实现在 Rust 里。

| 归 JSON（定义，发布新修订演进） | 归 Rust（实现契约，与代码同改） |
|---|---|
| `qualified_name`、`description`、输入输出 schema | 处理函数 |
| `handler`：绑定的实现 id。旧修订没有该字段时按 `qualified_name` 绑定 | 副作用上限 `SideEffect`：`pure` / `workspace_write` / `project_write` / `external` |
| `categories`：`control` / `manager` / `data_plane` / `agent` / `workflow_step` / `internal`，第一个为主分类 | 是否可能联网 |
| `semantics`：只读、联网、运行时租约、快照、核验报告、按输入字段跳过、只读操作等 | 回执核对器（`verifier`，按扩展组引用）与核对类别（`reconciliation`） |
| 扩展身份、所需能力与环境变量：`kernel/<扩展>/extension.json` | 处理器在实现旁用 `handler_registrations!` 登记（`HandlerContract`） |

JSON 只能比实现契约更严格。安装时（`governance.rs` 调用 `validate_platform_definition`）和测试中都会拒绝：给 `pure` 以外的实现声明 `read_only`；实现可能联网却没有声明 `requires_network`；`verifier`、`reconciliation` 与实现不相等；`read_only_operations` 既不为空也不等于实现允许的集合。错误信息指出字段与实现契约。即使绕过校验，运行时也取两者中更严格的一方（`tool_binding::resolve`）。

旧修订照常可读。没有 `handler` 的修订按 `qualified_name` 绑定，没有 `categories` 或 `semantics` 的修订使用实现契约中的默认值。只有行为变化时才发布新修订。

少数行为只属于某些已发布修订，例如 `material.process:4` 的渲染计划、托管的 `package.prepare:2`。这些修订写在 `kernel/core/defaults.json` 与 `kernel/engineering/defaults.json` 的 `tool_selections` 中，代码按用途名查询（`devdesk_core::tool_selected`）。

同一 `handler` 可以由多个定义绑定。例如 `builtin-tool-workflow-spec-lint:1` 是 `spec.lint` 在工作流步骤中的变体，有自己的 schema 与说明。

内核处理器在各自实现模块中登记，由 `devdesk-core` 汇总后装入 SPI 注册表（`extension_spi/kernel_handlers.rs`）；控制器与主管的工具集合由 `categories` 派生（`control_tools()`、`manager_tools()`）。

## 5. 文档导航

### 本目录

- [L0/L1 Agent 工具（`agent-tools.md`）](agent-tools.md)：工具定义与处理器的位置、注册、Agent 如何看到工具、一次调用如何执行，以及新增工具的步骤。
- [通用内核目录清单（`core-catalog.md`）](core-catalog.md)：`kernel/core/` 的全部源定义与默认设置。
- [工程扩展目录清单（`engineering-catalog.md`）](engineering-catalog.md)：`kernel/engineering/` 的工程工具、扩展组、钩子与门控。
- [权限预设与执行后端（`permissions-and-backends.md`）](permissions-and-backends.md)：权限预设与后端的分工、8 个执行后端、Linux AppArmor 策略安装。

### 相关设计及源码文档

- [配置源与冻结机制](../design/configuration.md)
- [适配器出厂资源与配置加载](../crates/devdesk-adapters/factory-and-configuration.md)
- [工程扩展模块总览](../crates/devdesk-engineering/overview.md)
- [安全与权限设计](../design/security.md)
- [工具与原语参考](../design/reference/tools-and-primitives.md)
- [集群运行时的能力绑定](../runtime/capabilities.md)
