# 工程扩展目录清单（`kernel/engineering/`）

`kernel/engineering/` 是内置软件工程扩展的配置目录，当前为 `schema_version: 1`、`bundle_version: "engineering-v4"`，发布 13 条 `tool` 和 1 条 `sandbox` 源定义，标识前缀为 `engineering-`。条目以 [`manifest.json`](../../kernel/engineering/manifest.json) 为准。`defaults.json` 只含 `tool_selections`。

这些工具不会自动对所有项目生效。领域包在 `requires.extensions` 中声明对应扩展组后，它的项目才得到工具和相关内核能力。工程扩展只在开发 Host 中注册，集群运行时不加载声明了它的包，见[哪些包能在生产运行](../runtime/README.md)。

## 1. 工具与归属扩展组

各发布工具的 JSON 没有写 `semantics`，下表的语义取自 Rust 实现契约。

### 1.1 `engineering.git/1`（8 条发布工具 + 3 条内部定义）

该组提供 Git 工作树、检查点、分支发布与拉取请求合并，清单在 [`kernel/engineering-git/extension.json`](../../kernel/engineering-git/extension.json)，声明为特权扩展并需要联网。

| 源标识与修订 | `qualified_name` | 名称 | 语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-workspace-current:2` | `workspace.current` | Inspect Current Workspace | `read_only_agent_call`（只读） |
| `engineering-tool-checkpoint:2` | `workspace.checkpoint` | Create Workspace Checkpoint | `produces_workspace_snapshot`、`preserves_workspace_continuation`（产出快照并保留工作区续接） |
| `engineering-tool-target:2` | `workspace.target` | Inspect and Sync Target Branch | 标准 |
| `engineering-tool-source-publish:2` | `git.source.publish` | Publish Source Branch | 核对类别 `source_publication` |
| `engineering-tool-delivery-open:3` | `git.delivery.open` | Open or Update Pull Request | 核对类别 `delivery_open` |
| `engineering-tool-delivery-checks:2` | `git.delivery.checks` | Read Remote CI of a Pull Request Head | `requires_network`（需要联网，只读） |
| `engineering-tool-delivery-merge:2` | `git.delivery.merge` | Merge Pull Request and Sync Workspace | 核对类别 `delivery_merge` |
| `engineering-tool-trial-snapshot:1` | `workspace.snapshot` | Fork an Isolated Evaluation Snapshot | `produces_workspace_snapshot`（产出工作区快照） |
| `engineering-tool-repository-prepare:1` | `github.repository.prepare` | Prepare Selected GitHub Repository | `requires_network`（需要联网） |

内部定义 `git.candidate`、`git.advance` 和 `git.publish` 标为 `categories: ["internal"]`，只由引擎使用，不并入领域包。`git.publish` 需要联网，核对类别为 `remote_publish`。

该组还提供：

- 内核输入（`core_inputs`）：`engineering.git.head` 返回当前仓库头提交 `{"head": "<oid>"}`，不需要选择条件。`engineering.git.snapshot` 返回指定文件内容与代码搜索结果，处理器须用 `core_selection` 声明选择条件。
- 钩子（`hooks`）：`worktree_branch` 规划工作树分支名，`pull_request_creation` 构造 PR 创建载荷。
- 受保护路径（`protected_workspace_paths`）：`.git`。只有项目所属领域包启用该组时才生效。
- 项目接入解析：`devdesk_engineering::git_connection()` 从领域 `project_connection` 返回的载荷中读取必填字段 `repository` 与 `mainline`。

### 1.2 `engineering.tests/1`（2 条发布工具）

该组执行独立测试与项目回归，清单在 [`kernel/engineering-tests/extension.json`](../../kernel/engineering-tests/extension.json)，声明为特权扩展并需要 Docker。两条工具的定义都给出运行栈 `{ harness_ref: "builtin-harness-codex-managed:2", sandbox_ref: "builtin-sandbox-docker:4" }`，其中 Sandbox 只是缺省值：启动工作流时，运行项目测试的工具改用项目选定的 Sandbox，并把它冻结进运行计划。测试因此和 Agent 使用同一套工具链。

| 源标识与修订 | `qualified_name` | 名称 | 语义（`ToolSemantics`） |
|---|---|---|---|
| `engineering-tool-tests-run:3` | `tests.run` | Run Independent Tests | `read_only_agent_call`、`requires_runtime_lease`、`emits_verification_report`、`supports_independent_check_authoring`，核对器 `REPORT` |
| `engineering-tool-project-tests:3` | `tests.project` | Run Project Regression Tests | `reports_external_verification_failure`、`optional_when_input_field_null: ("test_configuration", "regression")`，核对器 `REPORT` |

#### 带 Rust 的沙箱

`engineering-sandbox-docker-rust:1`（Docker Sandbox with Rust）在通用沙箱上加装固定版本的 Rust 工具链（与仓库的 `rust-toolchain.toml` 相同，含 clippy 与 rustfmt）和链接所需的 C 编译器，通用层与 `builtin-sandbox-docker:4` 共用，镜像解压后多约 1.1 GB。测试 Rust 项目前在项目设置中把 Sandbox 改为它。测试镜像由它和 `builtin-harness-codex-managed:2` 组成，与项目使用的 Harness 无关，首次使用时自动构建，需要联网。

- 配方字段 `build.rust` 写完整版本号，以及 amd64、arm64 两个 rustup 安装程序的地址和 SHA-256。项目的 `rust-toolchain.toml` 要求其他版本时，离线安装失败，测试按环境错误结束。
- 容器断网。Cargo 的 crates.io 源固定替换为预制共享缓存中的本地仓库，准备方法见[运行环境准备与验证](../crates/devdesk-adapters/runtime-preparation.md#rust-离线依赖)。
- 运行 `cargo` 的测试和该沙箱中的 Agent 得到 4 GB 内存、4 个 CPU、512 个进程和 512 MB 的 `/tmp`，其他测试仍为 1 GB 和 2 个 CPU。访问权限不变。

该组还提供：

- 钩子 `test_discovery`，绑定的处理器必须声明 `core: "engineering.git.snapshot"`。
- 资源集合 `reporters`（测试报告器脚本）与 `authoring_guidance`（例如独立 Red 测试的自检指引）。资源须是包内 `runtime/` 下的非空 UTF-8 文本文件，单文件不超过 64 KiB。
- 工作流输入 `test_configuration`，提供者键为 `verification_configuration`。输入端口声明 `provided_by: "engineering.tests/1"` 后，由工程扩展解析项目测试配置，内核在启动时把它纳入冻结输入。

## 2. 注册

启用 `builtin-engineering` 的 Host 由工程适配器调用 `devdesk_engineering::register()`，幂等登记扩展组、工具配置包、工程 RPC 和运行编排。扩展组与处理器分别出现在 `/capabilities` 的 `extensions` 和 `platform_handlers` 中。 [注册实现](../../crates/engineering/src/lib.rs) · [调用面及处理器清单](../design/reference/tools-and-primitives.md#发布目录与授权层次)

## 3. 扩展门控

[领域包运行端](../../crates/adapters/src/domain_packages/package.rs)与内核在安装期和运行期复核扩展依赖，缺少声明时返回 `extension_unavailable`。

安装时检查：

1. 领域源定义引用了已注册的扩展工具，`requires.extensions` 必须包含其所属组（`check_extension_references`）。
2. 以下任一情形也要求声明对应扩展组（`gate_extensions`）：
   - 清单 `extensions` 块为某扩展组绑定了钩子或资源；
   - 处理器声明了某扩展组提供的 `core` 内核输入；
   - 领域包发布了绑定某扩展组处理器的 `tool` 定义；
   - `delivery_type` 在 `producer.tools` 中引用了扩展组处理器。

`provided_sources()` 与 `Package::execution_sources()` 通过 `extension_tools()` 把已声明扩展组的工具并入项目可见目录。工作流启动与工具派发前，内核按项目所属领域包的 `requires.extensions` 再复核处理器与 `provided_by` 输入资格，历史配置中残留的工具引用不能绕过声明。

## 4. 仓库准备

`github.repository.prepare({})` 由 `crates/engineering` 校验冻结输入，`crates/engineering-adapters` 执行 GitHub I/O。它不要求项目已有 Git 工作区，领域接入包用它准备开发仓库。

工具没有可写参数。工作流须绑定名为 `repository_request` 的输入，值为 `{mode: "create" | "reuse", repository: "owner/name", private: true | false}`，或包含该字段的原始接入申请。Agent 只能处理已提交的选择，也拿不到凭据。

新建使用 Host 已连接的 GitHub 账号创建并初始化仓库，复用只查询现有仓库。回执包含操作编号、仓库数字 ID、地址、实际可见性、默认分支和确切提交。默认分支从 GitHub 读取。

Host 持久化请求意图和回执，相同操作重放返回原回执。写入结果未知时只核对，不重新创建。已有同名仓库不会被新建请求当作自己的结果。GitHub 明确拒绝的建仓请求保存未应用证明，修正权限后可重新尝试。

## 5. 功能说明的存放位置

- 工具的功能说明写在源定义的 `data.description`（`kernel/core/tools/*.json`、`kernel/engineering/tools/*.json`），显示在设置页 Internal Tools 与 Tools 的工具详情中，不属于执行合同。
- L1 扩展的处理器、扩展点、内核输入与 RPC 的说明写在 `web/src/kit/extended-tools.descriptions.zh-CN.json`，键与同目录 `extended-tools.zh-CN.json` 的显示名相同，显示在 Extended Tools 页。新增处理器时两处一起补。
- 处理器在代码里注册：`crates/engineering/src/platform/platform_plan.rs`、`crates/engineering/src/testing/mod.rs`、`crates/spi/src/extensions/handler_registry.rs`。已有数据目录里的同修订内置源不会自动刷新，须在 `bundle_version` 变更后到设置页升级内置目录。

## 相关文档

- [工程扩展模块架构](../crates/devdesk-engineering/overview.md)
- [内核目录总览](README.md)
- [内核 SDK 契约](../sdk/kernel-sdk.md)
- [软件开发领域包](../plugins/software-development.md)
