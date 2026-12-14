# 通用内核目录清单（`kernel/core/`）

`kernel/core/` 是 DevDesk 内核的出厂配置目录，当前清单为 `schema_version: 1`、`bundle_version: "core-v10"`，配套 `defaults.json` 与反向引用索引 `reference-usage.json`。全目录共涵盖 **15 个源分类、118 条源定义**，全部使用 `scope: "global"` 与 `builtin-` 标识前缀。

## 1. 出厂默认选择（`defaults.json`）

`kernel/core/defaults.json` 规定未显式覆写时的默认运行栈与编排预算：

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `model_ref` | `builtin-model-gpt-6-2-sol-high:1` | 默认模型 |
| `harness_ref` | `builtin-harness-codex-managed:2` | 默认 Harness |
| `sandbox_ref` | `builtin-sandbox-docker:2` | 默认容器沙箱 |
| `harness_permission_ref` | `builtin-permission-harness-workspace:1` | 默认 Harness 权限预设 |
| `sandbox_permission_ref` | `builtin-permission-sandbox-workspace:1` | 默认 Sandbox 权限预设 |
| `authoring.execution_budget` | `{ "max_turns": 8, "timeout_seconds": 300, "retry_limit": 5 }` | 默认执行轮次、单次超时（秒）与重试上限 |

## 2. 分类总览（15 类 / 118 条）

| 源分类（`type`） | 数量 | 用途概述 |
|---|---:|---|
| `role` | 2 | 管理员与领域业务分析师 |
| `skill` | 3 | 基础流程验收与基于证据的 Agent 自我改进 |
| `spec` | 2 | 基础测试回执、目标交付文档规范 |
| `standard` | 1 | 基础维护标准 |
| `workflow` | 1 | 空领域基础自检流程 |
| `delivery_type` | 2 | 基础测试回执、目标交付文档 |
| `capability` | 4 | 管理员、领域业务分析师和 Agent 自我改进的能力装配 |
| `agent` | 3 | 管理员的两个修订和领域业务分析师绑定 |
| `model` | 7 | 内置预置模型定义 |
| `harness` | 7 | 六种受管 Harness 与保留的 DSH 修订 |
| `sandbox` | 1 | 受管 Docker 沙箱镜像配方 |
| `model_provider` | 15 | 按 Harness 归属的模型服务路由 |
| `model_catalog` | 6 | 非 Codex Harness 的固定模型目录与保留修订 |
| `permission_profile` | 8 | v2 不可变权限预设（Harness 5 条 + Sandbox 3 条） |
| `tool` | 56 | 6 条 `harness.native` 原生工具 + 50 条通用 `platform` 平台工具 |
| **合计** | **118** | |

`builtin-capability-agent-improvement:1` 预置 Codex Harness、GPT‑6.2 Sol High、通用改进 Skill 及证据读取工具，声明支持 Workflow 和 Skill 改进。项目可给指定 Agent 绑定此定义或派生配置，再显式启用改进策略。 [自我改进 Capability 配置](../design/configuration.md#agent-自我改进-capability)

## 3. 空领域管理员与基础自检套件（8 类，各 1 条）

Host 在未激活任何领域 ZIP 时仍可工作，内置 1 套由 `builtin-devdesk-*` 组成的管理与自检闭环，支持在无外部模型凭据的前提下验证调度、回执与人工确认链路：

| 分类 | 源标识与修订 | 名称 | 核心定义 |
|---|---|---|---|
| `role` | `builtin-devdesk-role-administrator:1` | DevDesk Manager | 维护 DevDesk 工作台与配置，先核对记录再在用户授权后操作 |
| `skill` | `builtin-devdesk-skill-workflow-smoke:1` | DevDesk 基础流程验收 | 指导核对基础测试回执中的 `probe`、采集时间与执行 ID |
| `spec` | `builtin-devdesk-spec-text:1` | 目标交付文档规范 | 核对目标、资料和待确认事项 |
| `delivery_type` | `builtin-devdesk-delivery-text:1` | 目标交付文档 | 由 Agent 根据输入资料交付 Markdown |
| `spec` | `builtin-devdesk-spec-workflow-smoke:1` | DevDesk 基础测试回执规范 | `schema_version: 3`，包含检查项 `capture-receipt`（`evidence_required: true`） |
| `standard` | `builtin-devdesk-standard-maintenance:1` | DevDesk 基础维护标准 | `schema_version: 4`，挂载基础测试流程作为入口标准 |
| `workflow` | `builtin-devdesk-workflow-smoke:1` | DevDesk 基础测试流程 | `schema_version: 6`，单阶段 `check`、单步骤 `capture`，以工具执行器调用 `builtin-tool-materials-capture:2`（`probe = "devdesk-smoke"`），`confirmation: "human"` |
| `delivery_type` | `builtin-devdesk-delivery-workflow-smoke:1` | DevDesk 基础测试回执 | `format: "json"`，生产者为平台工具 `materials.capture`，Schema 要求 `inputs.probe === "devdesk-smoke"`、`captured_at`、`operation_id` |
| `capability` | `builtin-devdesk-capability-administrator:1` | DevDesk Manager Capability | 装配管理员所需的模型、Harness、技能与工具集合 |
| `agent` | `builtin-devdesk-agent-administrator:1` | DevDesk Manager | 将 `builtin-devdesk-role-administrator:1` 绑定至 `builtin-devdesk-capability-administrator:1` |

未装领域包时，工作台也可直接发起「领域业务分析师」讨论。出厂 Agent、Role 和 Capability 分别为 `builtin-devdesk-agent-domain-analyst:1`、`builtin-devdesk-role-domain-analyst:1` 和 `builtin-devdesk-capability-domain-analyst:1`。可替换模型与绑定，讨论限只读、无业务工具。业务规则须由人工核对原文和摘要后确认，确认不授予执行或发布权限。

## 4. 模型定义（`model`，7 条）

全部内置模型均声明支持 `["structured-output", "tool-calling"]` 能力：

| 源标识与修订 | 名称 | 服务（`provider`） | 模型名（`model`） | 上下文窗口 | 最大输出 Token | 附加参数 |
|---|---|---|---|---:|---:|---|
| `builtin-model-gpt-6-2-sol-high:1` | GPT-6.2 Sol High | `openai` | `gpt-6.2-sol` | 未覆写（由服务决定） | 未覆写（由服务决定） | `reasoning_effort: "high"` |
| `builtin-model-minimax-m3-1-flash:1` | MiniMax M3.1 Flash | `minimax-cn` | `MiniMax-M3.1-Flash` | `1,000,000` | `524,288` | `{}` |
| `builtin-model-minimax-m3:1` | MiniMax M3 | `minimax-cn` | `MiniMax-M3` | `1,000,000` | `524,288` | `{}` |
| `builtin-model-glm-5-3:1` | GLM 5.3 | `zai-coding-cn` | `glm-5.3` | `1,000,000` | `131,072` | `{}` |
| `builtin-model-glm-5-3-flash:1` | GLM 5.3 Flash | `zai-coding-cn` | `glm-5.3-flash` | `1,000,000` | `131,072` | `{}` |
| `builtin-model-deepseek-pro:1` | DeepSeek Pro | `deepseek` | `deepseek-v4-pro` | `1,048,576` | `393,216` | `{}` |
| `builtin-model-deepseek-flash:1` | DeepSeek Flash | `deepseek` | `deepseek-flash` | `1,048,576` | `393,216` | `{}` |

## 5. Harness 定义（`harness`，6 条）

每个内置 Harness 固定其供应商、运行时版本、入口命令、安装源及支持能力：

| 源标识与修订 | 名称 | `provider` | `runtime_version` | 入口命令（`entrypoint`） | 安装来源与备注 | 能力标签（`capabilities`） |
|---|---|---|---|---|---|---|
| `builtin-harness-codex-managed:2` | Codex Harness | `codex` | `0.167.0` | `["codex", "app-server"]` | `@openai/codex`（Apache-2.0），附 macOS/Linux 四平台原生 release SHA-256，`CODEX_HOME=/state/codex` | `structured-output`, `tool-calling`, `cancel`, `poll` |
| `builtin-harness-dsh-multi-provider:3` | DeepSeek Harness | `dsh` | `0.2.2-rc.1` | `["dsh", "--profile", "sdk"]` | `@deepseek-ai/dsh`（MIT），从 `permissions/backends/dsh/` 装配镜像与只读策略，`DSH_HOME=/state/dsh` | `structured-output`, `tool-calling`, `cancel`, `poll` |
| `builtin-harness-zcode-managed:3` | ZCode Harness | `zcode` | `3.18.2` | `["zcode", "app-server"]` | 固定提交 `fec975905a2a...` 的本地源码构建 | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-mcode-managed:2` | MiniMax Code Harness | `mcode` | `0.7.9` | `["mcode", "acp"]` | `@minimax-ai/code`（MIT，npm `11.16.0`） | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-opencode-managed:2` | OpenCode Harness | `opencode` | `2.4.1` | `["opencode", "acp"]` | Linux arm64/amd64 容器二进制 release SHA-256（MIT） | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |
| `builtin-harness-pi-managed:2` | Pi Harness | `pi` | `1.6.0` | `["pi", "--mode", "rpc"]` | `@earendil-works/pi-coding-agent`（MIT），`PI_CODING_AGENT_DIR=/state/pi`、`PI_OFFLINE=1` | 上述 4 项 + `dynamic-tools`, `external-tools`, `platform-tools`, `orchestration` |

DSH v2 的源、配方与镜像身份仍用于核对已冻结记录。新 v3 配方引用受版本控制的资产，执行用只读挂载中的规范策略与 runner。Runner 前缀的 `--allow-network` 由冻结的 DevDesk 权限提供，其余参数由 DSH 负责。

## 6. Sandbox 定义（`sandbox`，1 条）

| 字段 | 取值 |
|---|---|
| 源标识与修订 | `builtin-sandbox-docker:2`（Docker Sandbox） |
| `provider` / `runtime_version` | `docker` / `"1"` |
| `enforcement` | `docker-worker/v1` |
| `platforms` | `["linux/aarch64", "linux/x86_64"]` |
| `build.base_image` | `node:24.13.0-bookworm-slim@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f` |
| `build.packages` | `["ca-certificates", "bubblewrap", "python3"]` |

容器镜像构建时由选定的 Harness 与 Sandbox 源定义组合生成 Dockerfile，并在独立临时构建目录中执行，不复制仓库根目录上下文。

## 7. 模型服务（`model_provider`，15 条）与模型目录（`model_catalog`，6 条）

### 7.1 `model_provider`（15 条）

模型服务按所属 Harness 分组登记认证类型、协议、端点与凭据账户前缀：

| 源标识与修订 | `harness` | `id` | `kind` | `protocol` | 端点（`endpoint`） | API Key 环境变量 / 要求 |
|---|---|---|---|---|---|---|
| `builtin-model-provider-openai:1` | `codex` | `openai` | `oauth_managed` | （原生托管） | （原生托管） | OAuth 托管，`requires_key: false` |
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

每条 `model_catalog` 通过 `recipe_digest` 锚定固定运行时配方，并列出其覆盖的 `provider_ref` 及已验证模型的上下文/输出窗口（Codex 使用其原生 OAuth 模型目录，无需静态 `model_catalog`）：

| 源标识与修订 | 名称 | 涵盖服务与固定模型 |
|---|---|---|
| `builtin-model-catalog-dsh:1` | DSH 已验证模型目录 | 为历史 DSH 配方保留的目录修订 |
| `builtin-model-catalog-dsh:2` | DSH v3 模型目录 | `deepseek`（动态）、`zai-coding-cn`（`glm-4.6v`、`glm-5.3`、`glm-5.3-flash`、`glm-5.3-highspeed`）、`minimax-cn`（`MiniMax-M2.7`、`MiniMax-M2.7-highspeed`、`MiniMax-M3`、`MiniMax-M3.1-Flash`）、`ollama`（动态） |
| `builtin-model-catalog-zcode:2` | ZCode Model Catalog | `zcode-zai-coding-cn`（`glm-5.3`、`glm-5.3-flash`） |
| `builtin-model-catalog-mcode:2` | MCode Model Catalog | `mcode-minimax-cn`（`MiniMax-M2.7`、`MiniMax-M2.7-highspeed`、`MiniMax-M3`、`MiniMax-M3.1-Flash`） |
| `builtin-model-catalog-opencode:2` | OpenCode Model Catalog | `opencode-deepseek`（`deepseek-flash`、`deepseek-v4-pro`）、`opencode-zai-coding-cn`（4 款 GLM）、`opencode-minimax-cn`（4 款 MiniMax）、`opencode-ollama`（动态） |
| `builtin-model-catalog-pi:2` | Pi 固定模型目录 | `pi-deepseek`（`deepseek-flash`、`deepseek-v4-pro`）、`pi-zai-coding-cn`（4 款 GLM）、`pi-minimax-cn`（4 款 MiniMax）、`pi-ollama`（动态） |

## 8. 权限预设（`permission_profile`，8 条）

全部内置权限预设均使用 `schema_version: 2`，详见[权限预设与执行后端](permissions-and-backends.md)：

| 源标识与修订 | 名称 | `target_kind` | 核心策略 |
|---|---|---|---|
| `builtin-permission-harness-workspace:1` | Harness Workspace | `harness` | 仅工作区可写，普通工具禁网，保留平台编排授权 |
| `builtin-permission-harness-network-workspace:1` | Harness Networked Workspace | `harness` | 工作区可写，允许联网。默认绑定 Pi、OpenCode 和 ZCode |
| `builtin-permission-harness-confined-read:1` | Harness Confined Read | `harness` | 只读，普通工具禁网 |
| `builtin-permission-sandbox-workspace:1` | Sandbox Workspace | `sandbox` | 容器根只读，限定工作区写入，受管模型通道 |
| `builtin-permission-harness-full-access:2` | Harness Full Access | `harness` | `filesystem: full_access`、`network: enabled`、`tools: all_available`、`approval: never`；`platform` 允许 22 类编排/配置操作（其中 `apply` 为人工操作，`allow_task_revision: true`） |
| `builtin-permission-harness-read-only:2` | Harness Read-Only | `harness` | `filesystem: read_only`、`network: enabled`、`tools: all_available`、`approval: never` |
| `builtin-permission-sandbox-full-access:2` | Sandbox Full Access | `sandbox` | `filesystem: full_access`、`network: enabled` |
| `builtin-permission-sandbox-read-only:1` | Sandbox Read-Only | `sandbox` | `filesystem: read_only`、`network: enabled` |

## 9. 工具定义（`tool`，56 条）

`kernel/core/tools/` 发布 6 条 `harness.native` 占位工具和 50 条通用 `platform` 平台工具。各平台工具的输入参数与详细语义请参见[工具与原语参考](../design/reference/tools-and-primitives.md)。

### 9.1 Harness 原生工具（`implementation: "harness.native"`，6 条）

| 源标识与修订 | `qualified_name` | 绑定 `harness_provider` |
|---|---|---|
| `builtin-tool-codex-native:2` | `harness.native` | （Codex 默认原生通道） |
| `builtin-tool-dsh-native:2` | `dsh.native` | `dsh` |
| `builtin-tool-mcode-native:2` | `mcode.native` | `mcode` |
| `builtin-tool-opencode-native:2` | `opencode.native` | `opencode` |
| `builtin-tool-pi-native:2` | `pi.native` | `pi` |
| `builtin-tool-zcode-native:2` | `zcode.native` | `zcode` |

### 9.2 通用平台工具（`implementation: "platform"`，49 条）

#### 同一 Host 内的讨论通信（1 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `agent.message` | `builtin-tool-agent-message:1` | Agent Message |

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

#### 项目、领域对象、输入材料与规范（9 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `project.overview` | `builtin-tool-project-overview:2` | Project Overview |
| `project.records.list` | `builtin-tool-project-records-list:2` | List Project Records |
| `project.record.read` | `builtin-tool-project-record-read:2` | Read Project Record |
| `project.artifact.read` | `builtin-tool-project-artifact-read:2` | Read Project Artifact |
| `project.resources` | `builtin-tool-project-resources:2` | Inspect Project Resources |
| `entities.create` | `builtin-tool-entities-create:1` | Create Entities |
| `entities.patch` | `builtin-tool-entities-patch:1` | Patch Entities |
| `materials.capture` | `builtin-tool-materials-capture:2` | Capture Input Artifacts |
| `spec.lint` | `builtin-tool-spec-lint:2` | Validate Specification |

#### 材料处理、工作流委托与领域发布（6 条）

| `qualified_name` | 源标识与修订 | 能力边界 |
|---|---|---|
| `material.process` | `builtin-tool-material-inspect:1` | 只允许分析，最多 8 项已授权材料 |
| `material.process` | `builtin-tool-material-process:1` | 分析、试算和生成制品，按项目核对材料摘要 |
| `workflow.delegation.offer` | `builtin-tool-workflow-delegation-offer:1` | 从正在运行的步骤向同一 Host 的另一项目发起委托 |
| `query.workflow_delegation` | `builtin-tool-workflow-delegation-inspect:1` | 读取本次根工作所属的委托、追问和结果摘要 |
| `workflow.delegation.adopt` | `builtin-tool-workflow-delegation-adopt:1` | 仅已授权的当前主管核对本根回报后使用。须匹配 `delegation_id`、`expected_revision` 和 `report_digest`，不授予业务签署权限 |
| `package.prepare` | `builtin-tool-package-prepare:1` | 根据确认过的需求进行受管构建与独立试装 |
| `package.release` | `builtin-tool-package-release:1` | 核对三份人工签署、可信签名和候选身份，提交发布意图 |

两种材料工具共享处理器，授权取决于冻结的 Tool 引用及其输入契约。仅授权分析时使用 `builtin-tool-material-inspect:1`。发布工具只接受具名工作流操作。详细约束见[双表日报接入指南](../sdk/grouped-reports.md)。

#### 工作流执行与编排控制（24 条）

| `qualified_name` | 源标识与修订 | 名称 |
|---|---|---|
| `workflow.start` | `builtin-tool-workflow-start:4` | Start Workflow |
| `workflow.inspect` | `builtin-tool-workflow-inspect:3` | Inspect Workflow |
| `workflow.events.read` | `builtin-tool-workflow-events-read:2` | Read Workflow Events |
| `workflow.outputs.read` | `builtin-tool-workflow-outputs-read:3` | Read Workflow Outputs |
| `workflow.execution.inspect` | `builtin-tool-workflow-execution-inspect:2` | Inspect Workflow Execution |
| `workflow.execution.reconcile` | `builtin-tool-workflow-execution-reconcile:3` | Reconcile Workflow Execution |
| `workflow.execution.stop` | `builtin-tool-workflow-execution-stop:3` | Stop Workflow Execution |
| `workflow.step.dispatch` | `builtin-tool-workflow-step-dispatch:3` | Dispatch Workflow Step |
| `workflow.step.accept` | `builtin-tool-workflow-step-accept:3` | Accept Step Outputs |
| `workflow.step.input` | `builtin-tool-workflow-step-input:3` | Provide Step Input |
| `workflow.step.retry` | `builtin-tool-workflow-step-retry:3` | Retry Failed Step |
| `workflow.step.rework` | `builtin-tool-workflow-step-rework:4` | Rework Workflow Step |
| `workflow.rework.preview` | `builtin-tool-workflow-rework-preview:2` | Preview Workflow Rework |
| `workflow.pause` | `builtin-tool-workflow-pause:3` | Pause Workflow Dispatch |
| `workflow.resume` | `builtin-tool-workflow-resume:3` | Resume Workflow |
| `workflow.cancel` | `builtin-tool-workflow-cancel:3` | Cancel Workflow |
| `workflow.complete` | `builtin-tool-workflow-complete:3` | Complete Workflow |
| `workflow.change.preview` | `builtin-tool-workflow-change-preview:4` | Preview Workflow Changes |
| `workflow.change.apply` | `builtin-tool-workflow-change-apply:5` | Apply Workflow Changes |
| `workflow.materials.import` | `builtin-tool-workflow-materials-import:3` | Import Workflow Artifacts |
| `workflow.decision.request` | `builtin-tool-workflow-decision-request:5` | Request Human Decision |
| `workflow.segment.dispatch` | `builtin-tool-workflow-segment-dispatch:5` | Dispatch Workflow Segment |
| `workflow.controller.wait` | `builtin-tool-workflow-controller-wait:2` | Wait for Workflow Events |
| `workflow.controller.notify` | `builtin-tool-workflow-controller-notify:2` | Notify Workflow Operators |
