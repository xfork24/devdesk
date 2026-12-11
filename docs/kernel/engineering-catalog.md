# 工程扩展目录清单（`kernel/engineering/`）

`kernel/engineering/` 是内置软件工程扩展模块的配置目录，当前清单为 `schema_version: 1`、`bundle_version: "engineering-v1"`，`defaults.json` 为空对象 `{}`，配套引用索引 `reference-usage.json`。全目录仅发布 **8 条 `tool` 源定义**（其余 14 个源分类均为空列表），统一使用 `engineering-` 标识前缀。

与 `kernel/core/` 不同，`kernel/engineering/` 不会自动对所有项目生效，而是通过扩展组按需门控；只有声明依赖相应扩展组的领域包（例如 `software-development`）才会获得这些工具与内核能力。

## 1. 已发布工具与归属扩展组（8 条）

### 1.1 `engineering.git/1`（6 条发布工具 + 4 个内部处理器）

`engineering.git/1` 提供 Git 仓库工作树、检查点、分支发布与拉取请求合并能力。其公开发布在 `kernel/engineering/tools/` 的 6 条 `platform` 工具如下：

| 源标识与修订 | `qualified_name` | 名称 | 核心语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-workspace-current:2` | `workspace.current` | Inspect Current Workspace | 只读（`read_only`） |
| `engineering-tool-checkpoint:2` | `workspace.checkpoint` | Create Workspace Checkpoint | 产出工作区快照且为检查点（`produces_workspace_snapshot`、`is_workspace_checkpoint`） |
| `engineering-tool-target:2` | `workspace.target` | Inspect and Sync Target Branch | 标准 |
| `engineering-tool-source-publish:2` | `git.source.publish` | Publish Source Branch | 对账类型 `SourcePublication` |
| `engineering-tool-delivery-open:3` | `git.delivery.open` | Open or Update Pull Request | 对账类型 `DeliveryOpen` |
| `engineering-tool-delivery-merge:2` | `git.delivery.merge` | Merge Pull Request and Sync Workspace | 对账类型 `DeliveryMerge` |

除以上 6 条发布工具外，`crates/engineering/src/lib.rs` 在 `engineering.git/1` 中还注册了以下能力面：

- **4 个内部/未独立发布工具定义的处理器**：
  - `workspace.snapshot`（`produces_workspace_snapshot: true`）
  - `git.candidate`（标准）
  - `git.advance`（标准）
  - `git.publish`（`requires_network: true`、`reconciliation: RemotePublish`）
- **2 个扩展级内核输入（`core_inputs`）**：
  - `engineering.git.head`：无附加选择声明，向领域处理器提供当前仓库头提交（`{"head": "<oid>"}`）。
  - `engineering.git.snapshot`：需声明 `git_snapshot` 选择条件（`core_input_selections`），提供指定文件内容与代码搜索结果快照。
- **2 个扩展钩子（`hooks`）**：
  - `worktree_branch`（`core: None`）：规划工作树分支名称。
  - `pull_request_creation`（`core: None`）：构造 PR 创建载荷。
- **工作区受保护路径（`protected_workspace_paths`）**：`.git`。仅当项目所属领域包启用 `engineering.git/1` 时，`.git` 才并入工作区元数据保护列表。
- **项目接入解析辅助**：`devdesk_engineering::git_connection()` 负责从领域 `project_connection` 返回的不透明连接载荷中读取必填字段 `repository` 与 `mainline`。

### 1.2 `engineering.tests/1`（2 条发布工具）

`engineering.tests/1` 提供独立测试与项目回归测试执行能力，其公开发布的 2 条 `platform` 工具均在定义中固定了默认运行栈 `runtime: { harness_ref: "builtin-harness-codex-managed:2", sandbox_ref: "builtin-sandbox-docker:2" }`：

| 源标识与修订 | `qualified_name` | 名称 | 核心语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-tests-run:3` | `tests.run` | Run Independent Tests | `read_only_agent_call: true`、`requires_runtime_lease: true`、`supports_test_recovery: true` |
| `engineering-tool-project-tests:3` | `tests.project` | Run Project Regression Tests | `optional_when_input_field_null: ("test_configuration", "regression")` |

`crates/engineering/src/lib.rs` 在 `engineering.tests/1` 中同时注册了以下扩展点：

- **1 个扩展钩子（`hooks`）**：`test_discovery`，且要求绑定处理器必须声明 `core: "engineering.git.snapshot"`。
- **2 个资源集合（`resources`）**：`reporters`（测试报告器脚本）与 `authoring_guidance`（如独立 Red 测试编写自检指引），要求指向包内 `runtime/` 下的非空 UTF-8 文本文件（单文件不超过 64 KiB）。
- **1 个工作流自动提供输入（`provided_inputs`）**：`test_configuration`（来源 `ProvidedSource::VerificationConfiguration`），当工作流输入端口声明 `provided_by: "engineering.tests/1"` 时，由内核在启动时自动填充项目的测试配置。

## 2. 注册机制（`crates/engineering/src/lib.rs`）

Host 进程启动时调用 `devdesk_engineering::register()`（幂等，受 `OnceLock` 保护），将 `git_extension()` 与 `tests_extension()` 返回的 `ExtensionDescriptor` 写入 `devdesk-core` 的动态平台注册表（`devdesk_core::register_extension`）：

- 注册后的扩展组会自动出现在 `GET /capabilities` 与 `devdesk-host capabilities --print` 的 `extensions` 字段中，其处理器同时进入 `platform_handlers`（共 54 个平台处理器中，42 个属于通用内核，10 个属于 `engineering.git/1`，2 个属于 `engineering.tests/1`）。
- 仅启动通用内核的单元测试（`PlatformRegistry::kernel_only()`）不含任何工程处理器，确保内核代码对工程词汇保持零硬编码依赖。

## 3. 扩展门控与 `extension_unavailable` 拒绝规则

`crates/adapters/src/domain_packages.rs` 与内核执行路径在安装期与运行期实施双重门控：

1. **包安装期引用门控（`check_engineering_references`）**：读取领域包的 `configurations/` 后，若任一源定义通过边引用了 `kernel/engineering/` 中的工具修订，而清单 `requires.extensions` 未列出其所属扩展组，则直接返回 `extension_unavailable` 并指明缺失的扩展组。
2. **包安装期使用面门控（`gate_extensions`）**：以下任一情形若未在 `requires.extensions` 中声明对应扩展组，一律返回 `extension_unavailable`：
   - 清单 `extensions` 块下为某扩展组绑定了钩子或资源；
   - 处理器声明了某个扩展组提供的 `core` 内核输入（如 `engineering.git.head`、`engineering.git.snapshot`）；
   - 领域包发布了某个扩展组平台处理器上的 `tool` 定义；
   - 领域包的 `delivery_type` 在 `producer.tools` 中引用了扩展组处理器。
3. **项目目录注入与运行期复核**：
   - `provided_sources()` 与 `Package::execution_sources()` 仅调用 `engineering_tools(&manifest.requires.extensions)`，把领域包已声明依赖的扩展组工具并入项目可见配置目录；未声明依赖的领域（如 `ecommerce-outbound`）完全看不到 `engineering-*` 工具。
   - 工作流启动与工具派发前，内核仍会按当前项目所属领域包的 `requires.extensions` 复核处理器与 `provided_by` 输入资格；即使历史配置中残留了工具引用，未声明扩展组仍会被 `extension_unavailable` 拦截。

## 相关文档

- [工程扩展模块架构](../crates/devdesk-engineering/overview.md)
- [内核目录总览](README.md)
- [内核 SDK 契约](../sdk/kernel-sdk.md)
- [软件开发领域包](../plugins/software-development.md)
