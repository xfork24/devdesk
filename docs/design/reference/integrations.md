# Harness、模型与外部接入

本页列出 DevDesk 0.6.0 开发 Host 内置的 7 种受管 Harness、模型服务商与路由、外部 HTTP/OpenAPI/MCP/OAuth 接入和 Skill 包的边界。实际服务商端点以所采用的源修订为准。集群不使用这些 Harness、模型连接和接入绑定，它的 OCR、Agent 和外部系统由部署配置绑定，见[能力绑定](../../runtime/capabilities.md)与[业务事务](../../runtime/transactions.md)。

## Harness 与模型服务

7 种受管 Harness 全部支持根工作流编排（经理）、工作流步骤执行与独立角色讨论：

| Harness | 固定运行时版本 | 会话协议与工具传输 | 出厂模型服务商与凭据路由 |
|---|---|---|---|
| Codex | `0.167.0` | app-server；工具经会话内 `item/tool/call` 往返 | OpenAI 官方 OAuth（数据集私有认证文件） |
| DeepSeek Harness (DSH) | `0.2.2-rc.1` | 受管 SDK 会话；工具经 `devdesk/tool/call` 往返 | DeepSeek 原生、智谱、MiniMax、Ollama |
| Pi | `1.6.0` | 受管 RPC；工具经私有扩展 `extension_ui_request/response`（禁用仓库扩展、原生 MCP 与项目上下文自动发现） | DeepSeek（OpenAI 兼容）、智谱（OpenAI Chat Completions 兼容）、MiniMax（Anthropic Messages 兼容）、Ollama |
| OpenCode | `2.4.1` | 受管 ACP v1；工具经本地 Docker 宿主 MCP 桥 | DeepSeek（OpenAI 兼容）、智谱（OpenAI Chat Completions 兼容）、MiniMax（Anthropic Messages 兼容）、Ollama |
| MiniMax Code (mcode) | `0.7.9` | 受管 ACP v1；工具经本地 Docker 宿主 MCP 桥 | MiniMax M Plan API Key |
| ZCode | `3.18.2` | 内置适配转换 ZCode app-server 至公共 ACP；工具经宿主 MCP 桥 | 智谱官方编程订阅。Host 用固定的官方源码归档在本机 Docker 构建镜像 |
| Claude Code | `2.1.358` | 常驻 `stream-json`；工具经会话内 `mcp_message` 往返 | Anthropic 官方网页登录（Claude 订阅）。登录与刷新由镜像内未修改的 CLI 完成，只供操作者本人使用 |

### 模型目录与跨 Harness 共享路由

- 出厂模型目录：内置 `model_catalog` 源涵盖 DSH、Pi、OpenCode、mcode 与 ZCode，当前都是修订 2。编辑 Model 时，智谱和 MiniMax 的可选模型实时取自本机 DSH 的模型目录，DeepSeek 官方服务用已授权的 API Key 向服务商读取，其他云服务商使用出厂目录。
- 跨 Harness 共享 Model：`Model` 通过 `provider` 声明服务商系列（自定义连接通过 `model_family` 归入共享系列）。同一 `Model` 修订可被多个 Harness 的 Capability 引用；启动会话时 Host 按 Harness 与服务商系列解析唯一的 `model_provider` 连接、端点、上下文/输出容量及凭据账户，并冻结 `model_profile_digest`。未知模型须显式填写上下文与输出容量。凭据与 Ollama 根地址按 Harness 隔离。

运行镜像缺失时，Host 拉取的上限为 20 分钟，按配方本机构建的上限为 40 分钟。实现与出厂源见 [`kernel/core/model-providers/`](../../../kernel/core/model-providers) 与 [`model_providers.rs`](../../../crates/adapters/src/integrations/model_providers.rs)。

### 本机 Ollama 与容器路由注意

- Ollama 默认根地址按 Harness 保存，单个 `Model` 可声明覆盖地址；既有会话沿用冻结端点。
- 调试版 Host 从私有 `.env` 读取可选的 `Ollama-API-Key`（或 `OLLAMA_API_KEY`）。DSH、Pi 和 OpenCode 查询模型目录及新建会话时，只有本机默认 HTTP 服务（`127.0.0.1`、`localhost` 或 `[::1]` 的 11434 端口）和显式选择的 [Ollama 官方服务](https://docs.ollama.com/api/authentication)（`https://ollama.com`）的 `/v1` 接口会收到该密钥。其他地址不会携带默认密钥。未设置密钥时仍可使用本地免密服务。会话按数据集和连接器冻结凭据引用，历史免密会话保持免密。
- 宿主机 loopback 地址会在容器连接中自动转换为 `host.docker.internal`。在 Linux 上，`host-gateway` 仅解决容器内 DNS 解析，不会让仅监听 `127.0.0.1` 的 Ollama 进程对 Docker bridge 自动开放；必须调整服务监听地址或经可达代理转发。使用远程 Docker daemon 时也不能假定网关指向 Host 所在宿主机。
- DevDesk 不复制 Ollama 账号文件、不自动拉取模型；目录读取成功不代表容器已具备网络推理权限（Sandbox 禁网时推理会被阻止）。

## HTTP、OpenAPI、MCP 与 OAuth 接入

外部接入分为全局来源定义（Source）、项目绑定（IntegrationBinding）与工具定义（ToolDefinition）三层：先发现或导入目录，再在项目级绑定账户与出站策略，最后由 Capability 采用。全局来源不会自动授予所有项目调用权限。

| 接入类型 | 支持范围 | 明确限制与安全边界 |
|---|---|---|
| HTTP | 对象输入 Schema、path / query / header / JSON body 映射，结构化/文本/文件响应 | 不执行任意转换脚本；认证 Header 由绑定在受控边界注入，不可由模型参数覆盖 |
| OpenAPI | OpenAPI 3.1.x 子集、已展开的 `servers`、受支持认证方式选择 | 不支持复杂参数序列化、远程 `$ref` Schema 引用与任意认证组合 |
| MCP | 固定协议版本 `2025-11-25` 与 `2026-07-28` 的 stdio / Streamable HTTP 工具发现与调用（由来源配置指定版本） | 工具目录变更须重新发现与发布；未开放服务端 sampling、elicitation、roots / resources / prompts 扩展 |
| OAuth 2.0 | 公共客户端 Authorization Code + PKCE S256（回调 `GET /oauth/integrations/callback`）、令牌刷新与撤销 | 账户或 scope 变更须重新授权，不重放可能已消费的授权凭据 |

所有外部 HTTP/MCP 调用都在独立受管 Docker 工具 Worker（[`tool-worker.mjs`](../../../crates/adapters/runtime/tool-worker.mjs)）中执行，受目标地址、解析后私网 IP 拦截与重定向策略约束（本机/内网目标必须显式允许）。详见[`integrations.rs`](../../../crates/domain/src/execution/integrations.rs)与[外部接入手册](../../crates/devdesk-adapters/external-integrations.md)。

### 领域包集成模板

L2 可在 `domain.json` 的 `integration_templates` 指向包内 JSON 清单，声明 HTTP、OpenAPI 或 MCP 工具模板。客户端用 `query.domain.active` 读取活动包提供的模板，以目标领域代次、`template_id` 和实际连接参数调用 `domain.integration.instantiate`。Host 建立来源并发布版本化工具。项目使用时继续配置凭据、绑定和调用授权。模板适合使用现有 HTTP/MCP 适配器的业务接入，新增本机执行原语时可开发[外部 L1 扩展](../../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。

## Skill 包机制

- 来源形式：支持单文件 Markdown、静态 UTF-8 ZIP 包，或公开 HTTPS Git 仓库的精确 commit。
- 挂载与隔离：导入时记录材料、来源与声明的工具依赖；包内脚本不会自动安装或执行。运行时所选 Skill 材料以只读方式挂载在容器 `/skills` 目录，未显式选中的仓库原生 Skill 不会自动激活。
- 权限边界：Skill 仅提供方法论与参考资料，不授予任何工具或文件权限；所需工具仍须通过 Capability、项目绑定与双层权限后端放行。

## 失败核对与验证边界

外部发现、导入、OAuth 交换与工具写入都可能产生不可逆的远端副作用。超时或失联时保留原操作记录并核对，不把超时当作未发生。人工核对结果单独记录，不当作远端成功回执。Schema 校验、Docker 协议夹具、系统凭据授权与真实外部服务调用覆盖不同边界，不能相互替代。
