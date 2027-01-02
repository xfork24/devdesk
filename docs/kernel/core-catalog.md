# 通用内核目录清单（`kernel/core/`）

`kernel/core/` 是内核的出厂配置目录，当前为 `schema_version: 1`、`bundle_version: "core-v31"`，共 15 个源分类、546 条源定义，其中 4 条是归档。所有源使用 `scope: "global"` 与 `builtin-` 标识前缀。条目以 [`manifest.json`](../../kernel/core/manifest.json) 为准，配套文件是 [`defaults.json`](../../kernel/core/defaults.json) 与反向引用索引 `reference-usage.json`。

## 1. 出厂默认选择（`defaults.json`）

未显式覆写时采用以下默认值：

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `model_ref` | `builtin-model-gpt-6-2-sol-high:1` | 默认模型 |
| `harness_ref` | `builtin-harness-codex-managed:2` | 默认 Harness |
| `role_agent_bindings`（管理员） | `builtin-devdesk-role-administrator:2` → `builtin-devdesk-agent-administrator:5` | Codex 与 GPT 6.2 Sol High |
| `role_agent_bindings`（平台助手） | `builtin-devdesk-role-assistant:1` → `builtin-devdesk-agent-assistant-codex-gpt-6-2-sol:4` | Codex 与 GPT 6.2 Sol High |
| `sandbox_ref` | `builtin-sandbox-docker:5` | 默认容器沙箱 |
| `harness_permission_ref` | `builtin-permission-harness-full-access:2` | 默认 Harness 权限预设 |
| `sandbox_permission_ref` | `builtin-permission-sandbox-full-access:2` | 默认 Sandbox 权限预设 |
| `authoring.execution_budget` | `{ "max_turns": 8, "timeout_seconds": 300, "retry_limit": 5 }` | 默认执行轮次、单次超时（秒）与重试上限 |

`tool_selections` 列出各内核行为接受的工具修订，见[内核目录说明第 4 节](README.md#4-工具定义与实现的分界)。

## 2. 分类总览（15 类 / 546 条）

| 源分类（`type`） | 数量 | 用途概述 |
|---|---:|---|
| `role` | 2 | 管理员与平台助手 |
| `skill` | 5 | 平台发现、执行与恢复、Agent 自我改进、平台改进、问题诊断 |
| `spec` | 7 | 平台操作、基础测试回执、问题诊断、目标交付文档、文件、归档及源码规范 |
| `standard` | 1 | 旧基础维护标准归档 |
| `workflow` | 2 | 问题诊断流程，旧基础测试流程归档 |
| `delivery_type` | 7 | 问题证据与诊断结论、基础测试回执、目标交付文档、文件、归档及源码 |
| `capability` | 191 | 平台助手、管理员、Agent 自我改进和问题诊断的能力装配，含已发布领域包仍引用的 2 条旧修订 |
| `agent` | 189 | 平台助手、管理员和只读问题诊断各有 31 种 Harness 和模型组合，含已发布领域包仍引用的 2 条旧修订 |
| `model` | 13 | 内置预置模型定义 |
| `harness` | 7 | 七种受管 Harness |
| `sandbox` | 2 | 受管 Docker 沙箱镜像配方 |
| `model_provider` | 16 | 按 Harness 归属的模型服务路由 |
| `model_catalog` | 5 | 五种 Harness 的固定模型目录，Codex 与 Claude Code 使用自身目录 |
| `permission_profile` | 4 | v2 不可变权限预设（Harness 2 条 + Sandbox 2 条，Full Access / Read-Only） |
| `tool` | 95 | 7 条 `harness.native` 原生工具 + 88 条通用 `platform` 平台工具 |
| **合计** | **546** | |

每个岗位的 Capability 都选定它所交付内容的 Spec，讨论会话只加载这一份选择，流程步骤另按步骤声明。各岗位应选的 Skill、Tool 与 Spec 写在 [`role-coverage.json`](../../scripts/check/role-coverage.json)，由 `check-defaults.sh` 检查。

平台助手 `builtin-devdesk-role-assistant:1` 的 Capability 引用两个 Skill、一份 Spec 和五个 `capability.*` 工具，另带配置读取与规范预检工具。管理员和平台助手的角色、工具范围与默认绑定相互独立。

`builtin-capability-agent-improvement:2` 预置 Codex Harness、GPT‑6.3 Astra High、通用改进 Skill 及证据读取工具，声明支持 Workflow 和 Skill 改进。项目可给指定 Agent 绑定此定义或派生配置，再显式启用改进策略。 [自我改进 Capability 配置](../design/configuration.md#agent-自我改进-capability)

`builtin-devdesk-workflow-finding-diagnosis:2` 是[问题诊断](../crates/devdesk-core/improvement-findings.md)使用的单步只读流程，默认使用平台固定的 Codex 诊断 Agent，项目可以显式另选。诊断 Agent 只有原生工具和配置读取工具，不能读取业务交付和会话。

## 3. 空领域管理员与交付配置（5 类）

没有激活领域 ZIP 时，仍可使用管理员 DevDesk Manager。它可选 31 种组合：Codex 2 种，Claude Code 3 种，DSH、Pi 各 6 种，OpenCode 8 种，mcode、ZCode 各 3 种。各组合的管理技能与平台工具相同，原生工具随 Harness 选择。下表列出默认管理员及其交付配置。

| 分类 | 源标识与修订 | 名称 | 核心定义 |
|---|---|---|---|
| `role` | `builtin-devdesk-role-administrator:2` | DevDesk Manager | 核对记录，在用户授权后操作 |
| `spec` | `builtin-devdesk-spec-text:1` | 目标交付文档规范 | 核对目标、资料和待确认事项 |
| `delivery_type` | `builtin-devdesk-delivery-text:1` | 目标交付文档 | 由 Agent 根据输入资料交付 Markdown |
| `capability` | `builtin-devdesk-capability-administrator-pi-glm-5-3-flash:2` | DevDesk Manager · Platform Improvement · Pi · GLM 5.3 Flash | 管理员的模型、Harness、技能和工具 |
| `agent` | `builtin-devdesk-agent-administrator-pi-glm-5-3-flash:3` | DevDesk Manager · Platform Improvement · Pi · GLM 5.3 Flash | 绑定当前 Role 与 Capability |

4 条归档源（`builtin-devdesk-workflow-smoke:1`、`builtin-devdesk-standard-maintenance:1` 及其 Spec 与 Delivery）只用于读取历史执行，不提供给新配置选择。

领域业务分析师的 Role、Capability、Agent 和访谈 Skill 随[领域接入包](../plugins/domain-onboarding.md)提供。旧数据集中的同名出厂修订仅供历史会话和签署追溯。

## 4. 模型定义（`model`，13 条）

全部内置模型均声明支持 `["structured-output", "tool-calling"]` 能力：

| 源标识与修订 | 名称 | 服务（`provider`） | 模型名（`model`） | 上下文窗口 | 最大输出 Token | 附加参数 |
|---|---|---|---|---:|---:|---|
| `builtin-model-gpt-6-3-astra-high:1` | GPT-6.3 Astra High | `openai` | `gpt-6.3-astra` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-gpt-6-2-sol-high:1` | GPT-6.2 Sol High | `openai` | `gpt-6.2-sol` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-claude-opus-5-6-high:1` | Claude Opus 5.6 High | `anthropic` | `claude-opus-5-6` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-claude-sonnet-5-6-high:1` | Claude Sonnet 5.6 High | `anthropic` | `claude-sonnet-5-6` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-claude-fable-5-2-high:1` | Claude Fable 5.2 High | `anthropic` | `claude-fable-5-2` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-minimax-m4:1` | MiniMax M4 | `minimax-cn` | `MiniMax-M4` | `1,000,000` | `262,144` | `{}` |
| `builtin-model-minimax-m3-1-flash:1` | MiniMax M3.1 Flash | `minimax-cn` | `MiniMax-M3.1-Flash` | `1,000,000` | `524,288` | `{}` |
| `builtin-model-minimax-m3:1` | MiniMax M3 | `minimax-cn` | `MiniMax-M3` | `1,000,000` | `524,288` | `{}` |
| `builtin-model-glm-5-4:1` | GLM 5.4 | `zai-coding-cn` | `glm-5.4` | `1,000,000` | `131,072` | `{}` |
| `builtin-model-glm-5-3:1` | GLM 5.3 | `zai-coding-cn` | `glm-5.3` | `1,000,000` | `131,072` | `{}` |
| `builtin-model-glm-5-3-flash:1` | GLM 5.3 Flash | `zai-coding-cn` | `glm-5.3-flash` | `1,000,000` | `131,072` | `{}` |
| `builtin-model-deepseek-pro:1` | DeepSeek Pro | `deepseek` | `deepseek-v4-pro` | `1,048,576` | `393,216` | `{}` |
| `builtin-model-deepseek-flash:1` | DeepSeek Flash | `deepseek` | `deepseek-flash` | `1,048,576` | `393,216` | `{}` |

GLM 5.4 与 MiniMax M4 始终思考，思考深度取服务商默认值，思考内容计入最大输出。

## 5. Harness 定义（`harness`，7 条）

每个内置 Harness 固定其供应商、运行时版本、入口命令、安装源及支持能力：

| 源标识与修订 | 名称 | `provider` | `runtime_version` | 入口命令（`entrypoint`） | 安装来源与备注 | 能力标签（`capabilities`） |
|---|---|---|---|---|---|---|
| `builtin-harness-codex-managed:2` | Codex Harness | `codex` | `0.167.0` | `["codex", "app-server"]` | `@openai/codex`（Apache-2.0），附 macOS/Linux 四平台原生 release SHA-256，`CODEX_HOME=/state/codex` | `structured-output`, `tool-calling`, `cancel`, `poll` |
| `builtin-harness-dsh-multi-provider:3` | DeepSeek Harness | `dsh` | `0.2.2-rc.1` | `["dsh", "--profile", "sdk"]` | `@deepseek-ai/dsh`（MIT），从 `permissions/backends/dsh/` 装配镜像与只读策略，`DSH_HOME=/state/dsh` | `structured-output`, `tool-calling`, `cancel`, `poll` |
| `builtin-harness-zcode-managed:3` | ZCode Harness | `zcode` | `3.18.2` | `["zcode", "app-server"]` | 固定提交 `fec975905a2a...` 的本地源码构建 | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-mcode-managed:2` | MiniMax Code Harness | `mcode` | `0.7.9` | `["mcode", "acp"]` | `@minimax-ai/code`（MIT，npm `11.16.0`） | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-opencode-managed:2` | OpenCode Harness | `opencode` | `2.4.1` | `["opencode", "acp"]` | Linux arm64/amd64 容器二进制 release SHA-256（MIT） | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-pi-managed:2` | Pi Harness | `pi` | `1.6.0` | `["pi", "--mode", "rpc"]` | `@earendil-works/pi-coding-agent`（MIT），`PI_CODING_AGENT_DIR=/state/pi`、`PI_OFFLINE=1` | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-claude-code-managed:1` | Claude Code Harness | `claude_code` | `2.1.358` | `["claude"]` | `@anthropic-ai/claude-code`（npm `11.16.0`，专有许可，需登录 Claude 订阅），`CLAUDE_CONFIG_DIR=/state/claude`，关闭自动更新与非必要外联 | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |

DSH v3 配方引用受版本控制的资产，执行时使用只读挂载中的策略与 runner。Runner 前缀的 `--allow-network` 由冻结的 DevDesk 权限提供，其余参数由 DSH 负责。

## 6. Sandbox 定义（`sandbox`，2 条）

当前默认使用 `builtin-sandbox-docker:5`，目录同时保留 `builtin-sandbox-docker:4`。

| 字段 | 取值 |
|---|---|
| 源标识与修订 | `builtin-sandbox-docker:5`（Docker Sandbox） |
| `provider` / `runtime_version` | `docker` / `"1"` |
| `enforcement` | `docker-worker/v1` |
| `platforms` | `["linux/aarch64", "linux/x86_64"]` |
| `build.base_image` | `node:24.13.0-bookworm-slim@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f` |
| `build.packages` | `["ca-certificates", "bubblewrap", "python3", "git", "ripgrep"]` |
| `build.python_packages` | 固定版本的 `jsonschema`、`defusedxml` 及其依赖 |

构建镜像时，由选定的 Harness 与 Sandbox 源定义生成 Dockerfile，在独立临时目录中执行，不复制仓库根目录。

## 7. 模型服务（`model_provider`，16 条）与模型目录（`model_catalog`，5 条）

### 7.1 `model_provider`（16 条）

模型服务按所属 Harness 分组，登记认证类型、协议、端点与凭据变量：

| 源标识与修订 | `harness` | `id` | `kind` | `protocol` | 端点（`endpoint`） | API Key 环境变量 / 要求 |
|---|---|---|---|---|---|---|
| `builtin-model-provider-openai:1` | `codex` | `openai` | `oauth_managed` | （原生托管） | （原生托管） | OAuth 托管，`requires_key: false` |
| `builtin-model-provider-anthropic:1` | `claude_code` | `anthropic` | `oauth_managed` | （原生托管） | （原生托管） | OAuth 托管，`requires_key: false` |
| `builtin-model-provider-deepseek:1` | `dsh` | `deepseek` | `cloud_subscription` | `deepseek-native` | `https://api.deepseek.com` | `DEEPSEEK_API_KEY`（必需） |
| `builtin-model-provider-zai-coding-cn:1` | `dsh` | `zai-coding-cn` | `cloud_subscription` | `openai-completions` | `https://open.bigmodel.cn/api/coding/paas/v4` | `ZAI_CODING_CN_API_KEY`（必需） |
| `builtin-model-provider-minimax-cn:1` | `dsh` | `minimax-cn` | `cloud_subscription` | `anthropic-messages` | `https://api.minimax.cn/anthropic` | `MINIMAX_CN_API_KEY`（必需） |
| `builtin-model-provider-ollama:1` | `dsh` | `ollama` | `local_server` | `openai-completions` | `http://127.0.0.1:11434/v1` | 无需密钥 |
| `builtin-model-provider-pi-deepseek:1` | `pi` | `pi-deepseek` | `cloud_subscription` | `openai-completions` | `https://api.deepseek.com` | `DEEPSEEK_API_KEY`（必需） |
| `builtin-model-provider-pi-zai-coding-cn:1` | `pi` | `pi-zai-coding-cn` | `cloud_subscription` | `openai-completions` | `https://open.bigmodel.cn/api/coding/paas/v4` | `ZAI_CODING_CN_API_KEY`（必需） |
| `builtin-model-provider-pi-minimax-cn:1` | `pi` | `pi-minimax-cn` | `cloud_subscription` | `anthropic-messages` | `https://api.minimax.cn/anthropic` | `MINIMAX_CN_API_KEY`（必需） |
| `builtin-model-provider-pi-ollama:1` | `pi` | `pi-ollama` | `local_server` | `openai-completions` | `http://127.0.0.1:11434/v1` | 无需密钥 |
| `builtin-model-provider-opencode-deepseek:1` | `opencode` | `opencode-deepseek` | `cloud_subscription` | `openai-completions` | `https://api.deepseek.com` | `OPENCODE_DEEPSEEK_API_KEY`（必需） |
| `builtin-model-provider-opencode-zai-coding-cn:1` | `opencode` | `opencode-zai-coding-cn` | `cloud_subscription` | `openai-completions` | `https://open.bigmodel.cn/api/coding/paas/v4` | `OPENCODE_ZAI_CODING_CN_API_KEY`（必需） |
| `builtin-model-provider-opencode-minimax-cn:1` | `opencode` | `opencode-minimax-cn` | `cloud_subscription` | `anthropic-messages` | `https://api.minimax.cn/anthropic` | `OPENCODE_MINIMAX_CN_API_KEY`（必需） |
| `builtin-model-provider-opencode-ollama:1` | `opencode` | `opencode-ollama` | `local_server` | `openai-completions` | `http://127.0.0.1:11434/v1` | 无需密钥 |
| `builtin-model-provider-mcode-minimax-cn:1` | `mcode` | `mcode-minimax-cn` | `cloud_subscription` | `anthropic-messages` | `https://api.minimax.cn/anthropic` | `MCODE_MINIMAX_CN_API_KEY`（必需） |
| `builtin-model-provider-zcode-zai-coding-cn:1` | `zcode` | `zcode-zai-coding-cn` | `cloud_subscription` | `openai-completions` | `https://open.bigmodel.cn/api/coding/paas/v4` | `ZCODE_ZAI_CODING_CN_API_KEY`（必需） |

### 7.2 `model_catalog`（5 条）

每条 `model_catalog` 用 `recipe_digest` 绑定固定运行时配方，列出覆盖的 `provider_ref` 及模型的上下文与输出窗口。Codex 使用原生 OAuth 模型目录，Claude Code 使用所装版本自带的目录，两者没有静态 `model_catalog`。GLM 5.4 与 MiniMax M4 的容量写在模型记录里，不在这些目录中。

| 源标识与修订 | 名称 | 涵盖服务与固定模型 |
|---|---|---|
| `builtin-model-catalog-dsh:2` | DSH Model Catalog | `deepseek`（账号目录）、`zai-coding-cn`（`glm-4.6v`、`glm-5.3`、`glm-5.3-flash`、`glm-5.3-highspeed`）、`minimax-cn`（`MiniMax-M2.7`、`MiniMax-M2.7-highspeed`、`MiniMax-M3`、`MiniMax-M3.1-Flash`）、`ollama`（动态） |
| `builtin-model-catalog-zcode:2` | ZCode Model Catalog | `zcode-zai-coding-cn`（`glm-5.3`、`glm-5.3-flash`） |
| `builtin-model-catalog-mcode:2` | MCode Model Catalog | `mcode-minimax-cn`（`MiniMax-M2.7`、`MiniMax-M2.7-highspeed`、`MiniMax-M3`、`MiniMax-M3.1-Flash`） |
| `builtin-model-catalog-opencode:2` | OpenCode Model Catalog | `opencode-deepseek`（`deepseek-flash`、`deepseek-v4-pro`）、`opencode-zai-coding-cn`（4 款 GLM）、`opencode-minimax-cn`（4 款 MiniMax）、`opencode-ollama`（动态） |
| `builtin-model-catalog-pi:2` | Pi Model Catalog | `pi-deepseek`（`deepseek-flash`、`deepseek-v4-pro`）、`pi-zai-coding-cn`（4 款 GLM）、`pi-minimax-cn`（4 款 MiniMax）、`pi-ollama`（动态） |

## 8. 权限预设（`permission_profile`，4 条）

内置权限预设都使用 `schema_version: 2`，只有 Full Access 与 Read-Only 两类，见[权限预设与执行后端](permissions-and-backends.md)：

| 源标识与修订 | 名称 | `target_kind` | 核心策略 |
|---|---|---|---|
| `builtin-permission-harness-full-access:2` | Harness Full Access | `harness` | `filesystem: full_access`、`network: enabled`、`tools: all_available`、`approval: never`；`platform` 允许 22 类编排/配置操作（其中 `apply` 为人工操作，`allow_task_revision: true`） |
| `builtin-permission-harness-read-only:2` | Harness Read-Only | `harness` | `filesystem: read_only`、`network: enabled`、`tools: all_available`、`approval: never` |
| `builtin-permission-sandbox-full-access:2` | Sandbox Full Access | `sandbox` | `filesystem: full_access`、`network: enabled` |
| `builtin-permission-sandbox-read-only:1` | Sandbox Read-Only | `sandbox` | `filesystem: read_only`、`network: enabled` |

## 9. 工具定义（`tool`，95 条）

`kernel/core/tools/` 发布 7 条 `harness.native` 占位工具和 88 条通用 `platform` 平台工具。输入参数与语义见[工具与原语参考](../design/reference/tools-and-primitives.md)。

### 9.1 Harness 原生工具（`implementation: "harness.native"`，7 条）

| 源标识与修订 | `qualified_name` | 绑定 `harness_provider` |
|---|---|---|
| `builtin-tool-codex-native:2` | `harness.native` | （Codex 默认原生通道） |
| `builtin-tool-dsh-native:2` | `dsh.native` | `dsh` |
| `builtin-tool-mcode-native:2` | `mcode.native` | `mcode` |
| `builtin-tool-opencode-native:2` | `opencode.native` | `opencode` |
| `builtin-tool-pi-native:2` | `pi.native` | `pi` |
| `builtin-tool-zcode-native:2` | `zcode.native` | `zcode` |
| `builtin-tool-claude-code-native:1` | `claude_code.native` | `claude_code` |

### 9.2 通用平台工具（`implementation: "platform"`，88 条）

#### 平台助手（5 条）

| `qualified_name` | 源标识与修订 | 用途 |
|---|---|---|
| `capability.search` | `builtin-devdesk-tool-assistant-search:1` | 查询当前目录 |
| `capability.describe` | `builtin-devdesk-tool-assistant-describe:1` | 查看契约和调用限制 |
| `capability.prepare` | `builtin-devdesk-tool-assistant-prepare:1` | 预检并生成操作号 |
| `capability.execute` | `builtin-devdesk-tool-assistant-execute:1` | 按操作号检查授权并执行 |
| `capability.result` | `builtin-devdesk-tool-assistant-result:1` | 核对操作与回执 |

#### Agent 讨论与经验（3 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `agent.message` | `builtin-tool-agent-message:1` | Agent Message |
| `agent.experience.list` | `builtin-tool-agent-experience-list:1` | List Agent Experience |
| `agent.experience.read` | `builtin-tool-agent-experience-read:1` | Read Agent Experience |

#### 配置目录与迁移（9 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `configuration.catalog` | `builtin-tool-configuration-catalog:2` | Configuration Catalog |
| `configuration.read` | `builtin-tool-configuration-read:2` | Read Configuration Revision |
| `configuration.usage` | `builtin-tool-configuration-usage:2` | Find Configuration References |
| `configuration.change.preview` | `builtin-tool-configuration-change-preview:2` | Preview Configuration Changes |
| `configuration.change.apply` | `builtin-tool-configuration-change-apply:2` | Apply Configuration Changes |
| `configuration.transfer.stage` | `builtin-tool-configuration-transfer-stage:2` | Stage Configuration Transfer |
| `configuration.transfer.apply` | `builtin-tool-configuration-transfer-apply:3` | Apply Configuration Transfer |
| `configuration.transfer.cancel` | `builtin-tool-configuration-transfer-cancel:3` | Cancel Configuration Transfer |
| `configuration.transfer.status` | `builtin-tool-configuration-transfer-status:2` | Check Configuration Transfer Status |

#### 项目、领域对象、输入材料与规范（13 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `project.overview` | `builtin-tool-project-overview:3` | Project Overview |
| `project.records.list` | `builtin-tool-project-records-list:3` | List Project Records |
| `project.record.read` | `builtin-tool-project-record-read:2` | Read Project Record |
| `project.artifact.read` | `builtin-tool-project-artifact-read:2` | Read Project Artifact |
| `project.resources` | `builtin-tool-project-resources:2` | Inspect Project Resources |
| `entities.create` | `builtin-tool-entities-create:1` | Create Entities |
| `entities.patch` | `builtin-tool-entities-patch:1` | Patch Entities |
| `materials.capture` | `builtin-tool-materials-capture:2` | Capture Input Artifacts |
| `spec.lint` | `builtin-tool-spec-lint:2`、`builtin-tool-spec-lint:4`、`builtin-tool-spec-lint:5` | Validate Specification |
| `spec.lint` | `builtin-tool-workflow-spec-lint:1`、`builtin-tool-workflow-spec-lint:2` | Validate Step Delivery |

#### 材料处理、工作流委托与领域发布（11 条）

| `qualified_name` | 源标识与修订 | 能力边界 |
|---|---|---|
| `material.process` | `builtin-tool-material-inspect:1`、`builtin-tool-material-inspect:2` | 只允许分析，最多 8 项已授权材料 |
| `material.process` | `builtin-tool-material-process:4`、`builtin-tool-material-process:7` | 分析、试算和生成制品：OCR、PDF、DOCX、XLSX 与图片处理见[材料接口](../sdk/office-materials.md)，固定表单、结构化提取与命名多表报表见 [`material-v4.md`](../sdk/material-v4.md) |
| `workflow.service` | `builtin-tool-workflow-service:1` | 主管在获准工作范围内发现、调用、答复或取消服务 |
| `workflow.delegation.offer` | `builtin-tool-workflow-delegation-offer:2` | 从正在运行的步骤向同一 Host 的另一项目发起委托 |
| `query.workflow_delegation` | `builtin-tool-workflow-delegation-inspect:1` | 读取本次根工作所属的委托、追问和结果摘要 |
| `workflow.delegation.adopt` | `builtin-tool-workflow-delegation-adopt:1` | 由已授权的当前主管在核对本根回报后使用。须匹配 `delegation_id`、`expected_revision` 和 `report_digest`，不授予业务签署权限 |
| `workflow.delegation.withdraw` | `builtin-tool-workflow-delegation-withdraw:1` | 撤回本根工作发出、尚在受理/等待中的委托；重复调用按原撤回幂等 |
| `package.prepare` | `builtin-tool-package-prepare:2` | 在同一接入事项中核实签署、候选来源和实际隔离试装结果，支持记录及文件交付，兼容旧双表制表输入 |
| `package.release` | `builtin-tool-package-release:1` | 核对三份人工签署、可信签名和候选身份，提交发布意图 |

各材料工具修订共用一个处理器，权限取决于冻结的工具引用及其输入契约。只授权分析时使用 `builtin-tool-material-inspect`。发布工具只接受具名工作流操作。

#### 工作流执行与编排控制（26 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `workflow.start` | `builtin-tool-workflow-start:5` | Start Workflow |
| `workflow.inspect` | `builtin-tool-workflow-inspect:3` | Inspect Workflow |
| `workflow.inspect` | `builtin-tool-workflow-inspect:4` | Inspect Workflow |
| `workflow.events.read` | `builtin-tool-workflow-events-read:2` | Read Workflow Events |
| `workflow.outputs.read` | `builtin-tool-workflow-outputs-read:4` | Read Workflow Outputs |
| `workflow.execution.inspect` | `builtin-tool-workflow-execution-inspect:2` | Inspect Workflow Execution |
| `workflow.execution.reconcile` | `builtin-tool-workflow-execution-reconcile:3` | Reconcile Workflow Execution |
| `workflow.execution.stop` | `builtin-tool-workflow-execution-stop:3` | Stop Workflow Execution |
| `workflow.step.dispatch` | `builtin-tool-workflow-step-dispatch:4` | Dispatch Workflow Step |
| `workflow.step.accept` | `builtin-tool-workflow-step-accept:4` | Accept Step Outputs |
| `workflow.step.input` | `builtin-tool-workflow-step-input:4` | Provide Step Input |
| `workflow.step.retry` | `builtin-tool-workflow-step-retry:3` | Retry Failed Step |
| `workflow.step.rework` | `builtin-tool-workflow-step-rework:4` | Rework Workflow Step |
| `workflow.rework.preview` | `builtin-tool-workflow-rework-preview:3` | Preview Workflow Rework |
| `workflow.pause` | `builtin-tool-workflow-pause:3` | Pause Workflow Dispatch |
| `workflow.resume` | `builtin-tool-workflow-resume:3` | Resume Workflow |
| `workflow.cancel` | `builtin-tool-workflow-cancel:3` | Cancel Workflow |
| `workflow.complete` | `builtin-tool-workflow-complete:3` | Complete Workflow |
| `workflow.change.preview` | `builtin-tool-workflow-change-preview:7` | Preview Workflow Changes |
| `workflow.change.apply` | `builtin-tool-workflow-change-apply:8` | Apply Workflow Changes |
| `workflow.materials.import` | `builtin-tool-workflow-materials-import:3` | Import Workflow Artifacts |
| `workflow.decision.accept` | `builtin-tool-workflow-decision-accept:1` | Decide Under a Silent Grant |
| `workflow.decision.request` | `builtin-tool-workflow-decision-request:6` | Request Human Decision |
| `workflow.segment.dispatch` | `builtin-tool-workflow-segment-dispatch:5` | Dispatch Workflow Segment |
| `workflow.controller.wait` | `builtin-tool-workflow-controller-wait:3` | Wait for Workflow Events |
| `workflow.controller.notify` | `builtin-tool-workflow-controller-notify:3` | Notify Workflow Operators |
