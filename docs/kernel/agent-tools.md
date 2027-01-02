# L0/L1 Agent 工具：位置、注册、暴露与调用

本页说明 L0（内核）和 L1（Host 扩展）提供给 Agent 的平台工具放在哪里、如何注册、Agent 如何看到它们，以及一次调用如何执行。内容只适用于开发 Host。集群运行时不启动 Harness，Agent 步骤由外部执行端领取，可用工具由部署配置绑定，见[能力绑定](../runtime/capabilities.md)。

逐条工具的说明见[通用内核目录清单](core-catalog.md)、[工程扩展目录清单](engineering-catalog.md)和[工具与原语参考](../design/reference/tools-and-primitives.md)。领域包自己的工具（`implementation: "domain"`）使用同一条暴露和调用链路，由包内处理器执行，本页不展开。

## 1. 一个工具由两半组成

| 部分 | 内容 | 位置 |
|---|---|---|
| 定义（JSON 源记录） | `qualified_name`、`description`、`input_schema`、`output_schema`、`implementation: "platform"`，以及可选的 `handler`、`categories`、`semantics` | `kernel/` 下的目录，按 `identity:revision` 发布 |
| 实现（Rust 处理器） | 处理函数和实现契约 `HandlerContract`：副作用上限、是否联网、只读操作、回执核对器、恢复类别 | 各 crate 里实现它的模块 |

两者通过 `handler` 名对应。定义没有写 `handler` 时，按 `qualified_name` 绑定。同一个处理器可以被多个定义绑定，例如 `spec.lint` 和它在工作流步骤中的变体 `builtin-tool-workflow-spec-lint:1`。字段分工和“JSON 只能比实现契约更严格”的规则见[内核目录说明第 4 节](README.md#4-工具定义与实现的分界)。

## 2. 代码在哪里

| 层 | 扩展组 | 工具定义 | 处理器实现 |
|---|---|---|---|
| L0 | 无（随 Host） | [`kernel/core/tools/`](../../kernel/core/tools/)：平台工具和 7 个 Harness 原生工具占位 | `crates/core` 中用 `handler_registrations!` 登记的模块，汇总在 [`kernel_handlers.rs`](../../crates/core/src/extension_spi/kernel_handlers.rs) 的 `KERNEL_HANDLER_GROUPS`：`agent_messages`、`agent_context`、`spec_lint`、`manager_workspace`、`controllers`、`platform_facts`。`material.process` 的执行在 Host 的 [`material_processor.rs`](../../crates/host/src/transport/material_processor.rs) |
| L1 | `core.workspace/1` | [`kernel/core-workspace/`](../../kernel/core-workspace/)：清单 `extension.json` 和 `tools/` | [`crates/adapters/src/extensions/core_workspace.rs`](../../crates/adapters/src/extensions/core_workspace.rs) |
| L1 | `engineering.git/1` | 清单 [`kernel/engineering-git/extension.json`](../../kernel/engineering-git/extension.json)，工具在 [`kernel/engineering/tools/`](../../kernel/engineering/tools/) | [`crates/engineering/src/platform/platform_plan.rs`](../../crates/engineering/src/platform/platform_plan.rs)，端口实现在 `crates/engineering-adapters` |
| L1 | `engineering.tests/1` | 清单 [`kernel/engineering-tests/extension.json`](../../kernel/engineering-tests/extension.json)，工具在 [`kernel/engineering/tools/`](../../kernel/engineering/tools/) | [`crates/engineering/src/testing/mod.rs`](../../crates/engineering/src/testing/mod.rs) |
| L1 | `ocr.local/1` | 清单 [`kernel/local-ocr/extension.json`](../../kernel/local-ocr/extension.json)，不提供工具 | [`crates/adapters/src/extensions/local_ocr.rs`](../../crates/adapters/src/extensions/local_ocr.rs)，只作为 `material.process` 的 `recognize` 后端（见 [OCR 说明](../sdk/ocr.md)） |
| L1 | `ocr.lighton/1` | 清单 [`kernel/lighton-ocr/extension.json`](../../kernel/lighton-ocr/extension.json)，不提供工具 | 同上，使用 LightOnOCR-3 模型 |
| L1 | 外部扩展 | 签名清单中的 `tools[]` | 独立进程，见[外部 L1 扩展](../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展) |

### L1 工具清单

| 扩展组 | `qualified_name` | 定义 |
|---|---|---|
| `core.workspace/1` | `core.workspace.prepare` | `core-workspace-prepare:1` |
| | `core.workspace.write` | `core-workspace-write:1` |
| | `core.workspace.snapshot` | `core-workspace-snapshot:1` |
| | `core.workspace.export` | `core-workspace-export:1` |
| `engineering.git/1` | `workspace.current` | `engineering-tool-workspace-current:2` |
| | `workspace.snapshot` | `engineering-tool-trial-snapshot:1` |
| | `workspace.checkpoint` | `engineering-tool-checkpoint:2` |
| | `workspace.target` | `engineering-tool-target:2` |
| | `git.source.publish` | `engineering-tool-source-publish:2` |
| | `git.delivery.open` | `engineering-tool-delivery-open:3` |
| | `git.delivery.checks` | `engineering-tool-delivery-checks:2` |
| | `git.delivery.merge` | `engineering-tool-delivery-merge:2` |
| | `github.repository.prepare` | `engineering-tool-repository-prepare:1` |
| | `git.candidate`、`git.advance`、`git.publish` | `categories: ["internal"]`，只由引擎使用，不进入领域包 |
| `engineering.tests/1` | `tests.run` | `engineering-tool-tests-run:4` |
| | `tests.project` | `engineering-tool-project-tests:4` |

L0 工具按用途分组的清单见[通用内核目录清单第 9 节](core-catalog.md#9-工具定义tool95-条)。

## 3. 注册

注册分三步，都在 Host 启动时完成。

```mermaid
flowchart LR
  subgraph Build["构建时"]
    J["kernel/*/tools/*.json"] -->|"build.rs: catalog_build::embed"| T["内嵌静态表"]
  end
  subgraph Start["Host 启动"]
    T --> B["配置包：source_definitions 中的 identity:revision 记录"]
    H["handler_registrations!"] --> K["KERNEL_HANDLER_GROUPS"] -->|"install_kernel_handlers"| R["PlatformRegistry"]
    M["extension.json + 模块 HANDLERS"] -->|"ExtensionDescriptor / register_extension"| R
    X["PlatformExtension / EngineExtension"] -->|"register_platform_extension / register_engine_extension"| E["执行者表"]
  end
```

1. **定义进入配置目录。** [`crates/adapters/build.rs`](../../crates/adapters/build.rs) 内嵌 `kernel/core` 和 `kernel/core-workspace`，[`crates/engineering/build.rs`](../../crates/engineering/build.rs) 内嵌 `kernel/engineering`。启动后它们成为按 `identity:revision` 引用的配置源。L1 的定义还会登记为扩展配置包（`register_extension_bundle`）。
2. **处理器进入注册表。** 每个实现模块在代码旁用 `handler_registrations!` 声明处理器名和 `HandlerContract`。L0 的模块由 `KERNEL_HANDLER_GROUPS` 汇总，经 `install_kernel_handlers` 装入 SPI 的 [`PlatformRegistry`](../../crates/spi/src/extensions/handler_registry.rs)。L1 把 `extension.json` 和模块的 `HANDLERS` 组成 `ExtensionDescriptor`，调用 `register_extension`。处理器名重复或契约自相矛盾时，注册失败。
3. **执行者登记。** `core.workspace`、`ocr.local` 和 `ocr.lighton` 登记为 `PlatformExtension`；工程扩展登记为 `EngineExtension`（[`devdesk_engineering::register()`](../../crates/engineering/src/lib.rs)）。Host 在 [`composition.rs`](../../crates/host/src/composition.rs) 里调用各扩展的 `register()`，工程扩展受默认 feature `builtin-engineering` 控制。

L1 的引用格式是 `id/version`，例如 `engineering.git/1`。`version` 是扩展接口的大版本。不兼容的新版本使用新的处理器名，可以和旧版本同时注册；兼容的新版本在 `satisfies` 中列出它能替代的旧版本。L0 没有总版本号：领域包用 `requires.rpc` 逐个声明所需的 RPC，工具和其他配置各自带 `revision`。

可以用 `devdesk-host capabilities --print` 查看当前 Host 注册的处理器、核心输入和扩展组。

## 4. Agent 如何看到工具

Agent 不查询全局注册表。它能看到的工具由以下几层逐步收窄。

1. **领域包声明扩展组。** 包在 `domain.json` 的 `requires.extensions` 里写所需的扩展组。安装时，[`extension_tools`](../../crates/adapters/src/domain_packages/package.rs) 只把这些组中非 `internal` 的工具并入包可引用的配置源。`core.workspace/1` 也一样：Host 总是注册它，但包仍要声明。
2. **Capability 列出工具引用。** Capability 记录的 `tools` 字段列出 `identity:revision`，例如管理员能力列出 `builtin-tool-configuration-read:2`、`builtin-tool-workflow-inspect:3` 等。
3. **会话或执行开始时冻结。** [`freeze_agent_integrations`](../../crates/core/src/integration/integrations.rs) 把 Capability 的工具按 `implementation` 分进 `IntegrationLock`：`platform` 进 `platform_tools`，`domain` 进 `domain_tools`，带 `integration_ref` 的进外部接入工具。调用名冲突时拒绝。之后本次会话只使用这份冻结结果，配置再改也不影响它。
4. **按冻结的权限 Profile 过滤。** [`dynamic_tools`](../../crates/adapters/src/harness/protocol.rs) 只保留权限 Profile 的 `tool_refs` 允许的工具，不展示本次执行用不了的工具。Agent 使用上下文协议时，再追加 `agent.experience.list` 和 `agent.experience.read`。
5. **交给 Harness。** 调用名由 `ToolDefinition::call_name()` 生成：`devdesk_` 前缀加上点号换成下划线的 `qualified_name`，例如 `material.process` 变成 `devdesk_material_process`。不同 Harness 的注入方式如下：

| Harness | 注入方式 |
|---|---|
| Codex | `thread/start` 或 `thread/resume` 参数中的 `dynamicTools` |
| DSH | `profile.yaml` 中 `devdesk-tool-boundary` 的 `dynamicTools` |
| Pi | 写入 `dynamic-tools.json`，由 Pi 扩展回调 |
| Claude Code | `initialize` 声明进程内 MCP 服务，工具清单与调用经 `mcp_message` 在同一条标准输入输出上应答 |
| OpenCode、mcode、ZCode（ACP） | 每轮启动一个本机 MCP 桥（[`bridge.rs`](../../crates/adapters/src/harness/bridge.rs)，路径 `/mcp`，Bearer 令牌绑定到该轮），通过 `tools/list` 提供；提供方可能再加自己的命名空间前缀，例如 mcode 的 `mcp__devdesk__` |

Harness 自带的 `read`、`bash`、`edit`、`write` 不走这条链路。`builtin-tool-*-native` 只在配置中登记这些原生能力，由 Harness 和 Sandbox 两层权限后端约束。

## 5. 一次调用如何执行

以 Agent 调用 `devdesk_material_process`、`operation: "pdf_read"` 为例。

1. **接收。** Agent 发出工具调用。MCP 桥只接受该轮冻结清单中的工具，否则返回 `tool_not_authorized`。被接受的调用进入该轮队列，桥唤醒调度器。其他 Harness 的工具请求由各自协议适配器接收。适配器把调用映射为 `ConversationObservation` 的 `ToolCall`。
2. **记录意图。** core 先持久化一条 `platform_call` 记录，再准备 `workflow.tool.execute` 命令（[`platform_observations.rs`](../../crates/core/src/platform/platform_observations.rs)）。结果未知时先核对，不直接重试。
3. **预检。** 检查处理器已注册、调用者的会话和轮次仍然有效、权限满足（[`platform_preflight.rs`](../../crates/core/src/platform/platform_preflight.rs)）。是否只读由 `HandlerContract` 决定：`pdf_read` 在 `material.process` 的 `read_only_operations` 中，所以只读 Agent 也能调用。
4. **计划和分派。** 按 `PlatformAction` 分派（[`platform_runtime.rs`](../../crates/core/src/platform/platform_runtime.rs)）：

| `PlatformAction` | 执行者 | 例子 |
|---|---|---|
| `Value` | 计划时已确定结果，core 直接返回 | `materials.capture` |
| `ProjectService` / `DomainRead` | Host 项目服务或领域运行端 | `material.process`、领域读取 |
| `Extension` | 处理器所属的 `PlatformExtension`，核对扩展版本与计划时一致 | `core.workspace.*`、外部扩展 |
| `EngineExtension` | 处理器所属的 `EngineExtension` | `tests.run`、`git.delivery.open` |

讨论中的 `agent.experience.list`、`agent.experience.read` 和 `capability.*` 等已注册的上下文操作记为 `agent_context_call`，由会话层的 `drive_agent_context_calls` 处理，见[上下文分派](../../crates/core/src/session/agent_context.rs)。

5. **回执和回复。** 回执按定义的 `output_schema` 和对应的 `ReceiptVerifier` 校验后入库，再通过 `answer_tool_call` 回到 Harness。MCP 桥把它作为 `tools/call` 的响应返回给 Agent。

### 平台助手的调用

全局讨论中的平台助手通过五个 `capability.*` 工具发现并调用平台能力：`capability.search` 分页查询现场目录，`capability.describe` 读取当前契约，`capability.prepare` 校验操作并生成操作号，`capability.execute` 执行，`capability.result` 跟踪结果。

- 操作号只对原操作员、会话及 Agent 实例有效，15 分钟后过期。目标修订或绑定变化时须重新准备。
- 需要批准时，界面显示 Host 从原记录生成的参数预览，操作员点击「填入批准指令」后发送。
- 执行前发现目标已消失或内容变化，操作以 `stale` 结束。目录临时读取失败不等于撤权。
- 出现 `needs_reconciliation` 时先查原服务或发布日志，不要用新操作号重放结果不明的写入。

[动态目录](../../crates/host/src/assistant/catalog.rs)取自当前注册表。签名可信、无特权、只读，且不需要联网、额外授权或运行租约的外部 L1 工具可以直接调用。公开 L2 服务经原项目契约和服务账本受理，内部服务由绑定的上游委托发起。需要上传项目文件的服务、人工裁决和正式工作流在对应工作台办理。

平台自动发现的问题也由助手查看和推进，入口是目录中的 `improvement:*`：

| 引用 | 作用 | 批准 |
|---|---|---|
| `improvement:overview` | 按项目列出等人决定、诊断中和修复中的问题 | 不需要 |
| `improvement:inspect` | 查看问题证据、诊断结论、修复请求、教训和改进设置 | 不需要 |
| `improvement:preferences` | 修改项目的自动发现、诊断和采用设置 | 需要 |
| `improvement:decide` | 判断归类、重新诊断、保存教训、标记修复上线或结束观察 | 需要 |
| `improvement:hand_over` | 把平台或流程问题交给源码项目修复 | 需要 |

发现、诊断和已授权的自动修复仍由 Host 与诊断岗位完成，不依赖助手会话。[实现](../../crates/host/src/assistant/improvement.rs)

助手可通过[软件开发项目授权](../plans/host-assistant/DELIVERY.md)登记 Feature 草稿（`work:drafts`），或在取得研发授权后启动单项工作（`work:delivery`），两者都要批准具体操作。助手不能直接修改源码或切换 Host。

普通轮次派发时会附上目录快照摘要和各层调用方式计数，作为发现提示。派发记录保留当时的摘要。

自定义助手组合时，为 `builtin-devdesk-role-assistant` 创建 Capability，保留默认助手的工具、Skill 与 Spec 引用，选择兼容的 Harness 和 Model，再创建引用它的 Agent 并开始新会话。实际绑定见 `query.session` 的 `current_runtime_binding.agent_configuration`。

## 6. 新增一个 L0/L1 工具

1. 在实现模块中实现处理器，并在同一模块的 `handler_registrations!` 中登记契约。新模块要加入 `KERNEL_HANDLER_GROUPS`（L0）或扩展的 `HANDLERS`（L1）。
2. 在对应 `kernel/<目录>/tools/` 下新增定义文件，并在该目录的 `manifest.json` 中登记；修改已有工具的行为时发布新修订，不改旧修订。
3. 需要它的 Capability 在 `tools` 中引用新定义；如果某个权限 Profile 列了 `tool_refs`，也要加上。
4. L1 工具要求使用它的领域包在 `requires.extensions` 中声明扩展组。
5. 运行检查：

```bash
./scripts/check/check-defaults.sh
python3 scripts/check/check-tool-definitions.py
cargo test -p devdesk-engineering-adapters --lib tool_definition_consistency --locked
cargo test -p devdesk-adapters --test schema_contracts --locked
```
