# 工程扩展目录清单（`kernel/engineering/`）

`kernel/engineering/` 是内置软件工程扩展模块的配置目录，当前清单为 `schema_version: 1`、`bundle_version: "engineering-v3"`，`defaults.json` 只含 `tool_selections`，配套引用索引 `reference-usage.json`。全目录仅发布 **13 条 `tool` 源定义**（其中 `git.candidate` / `git.advance` / `git.publish` 三条为 `categories: ["internal"]` 的内部定义；其余 14 个源分类均为空列表），统一使用 `engineering-` 标识前缀。

与 `kernel/core/` 不同，`kernel/engineering/` 不会自动对所有项目生效，而是通过扩展组按需门控；只有声明依赖相应扩展组的领域包（例如 `software-development`）才会获得这些工具与内核能力。

## 1. 对外工具与归属扩展组（10 条）

### 1.1 `engineering.git/1`（8 条发布工具 + 3 条内部定义）

`engineering.git/1` 提供 Git 仓库工作树、检查点、分支发布与拉取请求合并能力。其公开发布在 `kernel/engineering/tools/` 的 8 条 `platform` 工具如下：

| 源标识与修订 | `qualified_name` | 名称 | 核心语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-workspace-current:2` | `workspace.current` | Inspect Current Workspace | 只读（`read_only`） |
| `engineering-tool-checkpoint:2` | `workspace.checkpoint` | Create Workspace Checkpoint | 产出工作区快照并保留工作区续接（`produces_workspace_snapshot`、`preserves_workspace_continuation`） |
| `engineering-tool-target:2` | `workspace.target` | Inspect and Sync Target Branch | 标准 |
| `engineering-tool-source-publish:2` | `git.source.publish` | Publish Source Branch | 对账类型 `StatePublication`（序列化值 `source_publication`） |
| `engineering-tool-delivery-open:3` | `git.delivery.open` | Open or Update Pull Request | 对账类型 `DeliveryStart`（序列化值 `delivery_open`） |
| `engineering-tool-delivery-merge:2` | `git.delivery.merge` | Merge Pull Request and Sync Workspace | 对账类型 `DeliveryFinalize`（序列化值 `delivery_merge`） |
| `engineering-tool-trial-snapshot:1` | `workspace.snapshot` | Fork an Isolated Evaluation Snapshot | 产出工作区快照（`produces_workspace_snapshot`） |
| `engineering-tool-repository-prepare:1` | `github.repository.prepare` | Prepare Selected GitHub Repository | 需要联网（`requires_network`） |

除以上 8 条发布工具外，`engineering.git/1` 还提供以下能力面，扩展点清单在 [`kernel/engineering-git/extension.json`](../../kernel/engineering-git/extension.json)：

- **3 个内部处理器**（各有一条 `categories: ["internal"]` 的定义，只由引擎使用，不并入领域包）：
  - `git.candidate`（标准）
  - `git.advance`（标准）
  - `git.publish`（`requires_network: true`、`reconciliation: RemotePublish`）
- **2 个扩展级内核输入（`core_inputs`）**：
  - `engineering.git.head`：无附加选择声明，向领域处理器提供当前仓库头提交（`{"head": "<oid>"}`）。
  - `engineering.git.snapshot`：需在处理器上用 `core_selection` 声明选择条件，提供指定文件内容与代码搜索结果快照。
- **2 个扩展钩子（`hooks`）**：
  - `worktree_branch`（`core: None`）：规划工作树分支名称。
  - `pull_request_creation`（`core: None`）：构造 PR 创建载荷。
- **工作区受保护路径（`protected_workspace_paths`）**：`.git`。仅当项目所属领域包启用 `engineering.git/1` 时，`.git` 才并入工作区元数据保护列表。
- **项目接入解析辅助**：`devdesk_engineering::git_connection()` 负责从领域 `project_connection` 返回的不透明连接载荷中读取必填字段 `repository` 与 `mainline`。

### 1.2 `engineering.tests/1`（2 条发布工具）

`engineering.tests/1` 提供独立测试与项目回归测试执行能力，其公开发布的 2 条 `platform` 工具均在定义中固定了默认运行栈 `runtime: { harness_ref: "builtin-harness-codex-managed:2", sandbox_ref: "builtin-sandbox-docker:2" }`：

| 源标识与修订 | `qualified_name` | 名称 | 核心语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-tests-run:3` | `tests.run` | Run Independent Tests | `read_only_agent_call: true`、`requires_runtime_lease: true`、`emits_verification_report: true`、`supports_independent_check_authoring: true`，核对器 `REPORT` |
| `engineering-tool-project-tests:3` | `tests.project` | Run Project Regression Tests | `reports_external_verification_failure: true`、`optional_when_input_field_null: ("test_configuration", "regression")`，核对器 `REPORT` |

`engineering.tests/1` 同时提供以下扩展点，清单在 [`kernel/engineering-tests/extension.json`](../../kernel/engineering-tests/extension.json)：

- **1 个扩展钩子（`hooks`）**：`test_discovery`，且要求绑定处理器必须声明 `core: "engineering.git.snapshot"`。
- **2 个资源集合（`resources`）**：`reporters`（测试报告器脚本）与 `authoring_guidance`（如独立 Red 测试编写自检指引），要求指向包内 `runtime/` 下的非空 UTF-8 文本文件（单文件不超过 64 KiB）。
- **工作流输入**。扩展登记 `test_configuration`，提供者键为 `verification_configuration`。工作流输入端口声明 `provided_by: "engineering.tests/1"` 后，由工程扩展解析项目测试配置，内核在启动时将其纳入冻结输入。

## 2. 注册机制（`crates/engineering/src/lib.rs`）

启用 `builtin-engineering` 的 Host 由工程适配器调用 `devdesk_engineering::register()`，幂等登记扩展组、工具配置包、工程 RPC 和运行编排。组与处理器分别出现在 `/capabilities` 的 `extensions` 和 `platform_handlers` 中。 [注册实现](../../crates/engineering/src/lib.rs#L1224) · [调用面及处理器清单](../design/reference/tools-and-primitives.md#发布目录与授权层次)

## 3. 扩展门控与 `extension_unavailable` 拒绝规则

[领域包运行端](../../crates/adapters/src/domain_packages/package.rs)与内核执行路径在安装期和运行期复核扩展依赖。

1. **包安装期引用门控（`check_extension_references`）**。领域源定义引用已注册的扩展工具时，清单 `requires.extensions` 必须包含其所属组。缺失时返回 `extension_unavailable`。
2. **包安装期使用面门控（`gate_extensions`）**：以下任一情形若未在 `requires.extensions` 中声明对应扩展组，一律返回 `extension_unavailable`：
   - 清单 `extensions` 块下为某扩展组绑定了钩子或资源；
   - 处理器声明了某个扩展组提供的 `core` 内核输入（如 `engineering.git.head`、`engineering.git.snapshot`）；
   - 领域包发布了某个扩展组平台处理器上的 `tool` 定义；
   - 领域包的 `delivery_type` 在 `producer.tools` 中引用了扩展组处理器。
3. **项目目录注入与运行期复核**：
   - `provided_sources()` 与 `Package::execution_sources()` 使用 `extension_tools()`，将已声明扩展组的工具并入项目可见配置目录。
   - 工作流启动与工具派发前，内核仍会按当前项目所属领域包的 `requires.extensions` 复核处理器与 `provided_by` 输入资格；即使历史配置中残留了工具引用，未声明扩展组仍会被 `extension_unavailable` 拦截。

## 相关文档

- [工程扩展模块架构](../crates/devdesk-engineering/overview.md)
- [内核目录总览](README.md)
- [内核 SDK 契约](../sdk/kernel-sdk.md)
- [软件开发领域包](../plugins/software-development.md)

## 仓库准备

L1 工具 `engineering-tool-repository-prepare:1` 对应 `github.repository.prepare({})`，属于 `engineering.git/1`，由 `crates/engineering` 校验冻结输入、`crates/engineering-adapters` 执行 GitHub I/O。它不要求项目已有 Git 工作区，因此领域接入岗位也能使用。工具不接受可写参数；工作流须绑定名为 `repository_request` 的输入，值为 `{mode: "create" | "reuse", repository: "owner/name", private: true | false}`，或包含该字段的原始接入申请。

角色只能处理已提交的选择。新建使用宿主已连接的 GitHub 账号创建并初始化仓库；复用仅查询现有仓库。回执包含操作编号、仓库数字 ID、地址、实际可见性、默认分支和确切提交。默认分支从 GitHub 读取，不固定为 main。角色拿不到凭据。宿主持久化请求意图和回执；相同操作重放返回原回执。未知写入结果只核对，不重新创建；已有同名仓库不能被新建请求自动当作自己的结果。GitHub 明确拒绝的建仓请求保存未应用证明，修正权限后可重新尝试。

## 4. 功能说明的存放位置

- 内核与工程工具的功能说明写在各工具源定义的 `data.description`（`kernel/core/tools/*.json`、`kernel/engineering/tools/*.json`）。设置页 Internal Tools 与 Tools 的工具详情会把它显示在“工具输入与输出合同”之上。`description` 只用于说明，不属于执行合同。
- L1 扩展的处理器、扩展点、内核输入与 RPC 的功能说明写在 `web/src/kit/extended-tools.descriptions.zh-CN.json`（键与同目录 `extended-tools.zh-CN.json` 的显示名相同），Extended Tools 页在“处理器”等列表的每一项下显示。新增处理器时两处一起补。
- 处理器本身在代码里注册（`crates/engineering/src/platform/platform_plan.rs`、`crates/engineering/src/testing/mod.rs`、`crates/spi/src/extensions/handler_registry.rs`），不是配置；已有数据目录里的同修订内置源不会自动刷新，须按 `bundle_version` 变更在设置页升级内置目录。
