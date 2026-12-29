# Claude Code Harness 与新模型接入计划

**状态：已实施并完成基本功能验收。** 2026-12-29。结果和与原计划的差异见[第七节](#七实施结果)；第一至六节保留评审时的内容。

本计划有两部分，可以分别实施和合入：

- **A. Claude Code**：第一、二节，步骤 G0-A、P1–P4。
- **B. 新模型**：第三节，步骤 G0-B、M1。给 ZCode 加 GLM 5.4，给 MCode 加 MiniMax M4，给 OpenCode 加这两个模型。

两部分的配置记录都在 P5 写入。B 不涉及数据库迁移和新登录方式，可以先合入。

A 的目标：新增 `claude_code` Harness，用网页登录授权。每个角色都能选 Claude Code 搭配 Opus 5.6、Sonnet 5.6 或 Fable 5.2，思考深度统一为 High。做法参照 Codex（`980a50d4e`），现有默认绑定不变。

## 一、已确认的事实

协议和登录结论来自本机 Claude Code 2.1.296 的隔离探测，没有登录，也没有调用模型。

| 事实 | 对设计的影响 |
|---|---|
| `claude -p --input-format stream-json --output-format stream-json` 是常驻的双向 JSONL | 与 Codex 一样走 stdio，复用 `JsonlProcess` |
| `initialize` 声明 `sdkMcpServers` 后，CLI 用 `mcp_message` 经同一条 stdio 列出工具 | 平台工具直接走协议请求，不需要 Host MCP 监听器 |
| 输入可带自定 `uuid`，`--replay-user-messages` 原样回显；`interrupt` 有回执 | 有明确的接纳、消费和中断证据 |
| 未登录时，终态帧是 `subtype: success` 且 `is_error: true` | 判定成败必须看 `is_error`，不能看 `subtype` |
| `claude auth login` 在管道下输出授权地址，并从 stdin 接收授权码 | 可由 Host 驱动网页登录 |
| macOS 把凭据存进钥匙串，Linux 存为 `.credentials.json`（[官方说明](https://code.claude.com/docs/en/authentication#credential-management)） | 不能照搬 Codex 的“本机登录后复制文件” |
| 2.1.296 的目录只到 Opus 5.5、Sonnet 5.5、Fable 5.1，对 `claude-opus-5-6` 报 `unrecognized_model` | 必须固定更新的版本。候选为 npm `stable` 2.1.352，**是否收录三个目标模型尚未验证** |
| 全局库 `runtime_installations.provider` 有 CHECK 枚举 | 需要全局 v25 → v26 迁移 |
| [`check-defaults.py`](../../../scripts/check/check-defaults.py) 要求每个角色覆盖全部 Harness/Model 组合 | 三个模型必须在所有角色上补齐 |

### 使用条款边界

[官方条款](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use)不允许第三方产品提供 claude.ai 登录，也不允许开发者收集、保存或转手登录凭据。用户用自己的订阅登录未修改的 Claude Code 不受此限。因此：

- 登录由未修改的官方 CLI 完成，凭据由它自己写入和刷新，DevDesk 不解析、不复制令牌。
- 本期只面向操作者本人在自己的数据集上使用。
- 把 DevDesk 提供给其他客户使用前，要改用 API key 或先取得 Anthropic 确认。本期不做 API key 通道。

## 二、设计

### 1. 登录与凭据

比较过三种做法：

| 做法 | 结论 |
|---|---|
| **A. 在执行镜像的容器内登录，各会话共用一个凭据目录** | **采用。** 避开 macOS 钥匙串，由 CLI 自己加锁刷新，DevDesk 不接触令牌 |
| B. `claude setup-token` 生成一年期令牌，由 DevDesk 注入环境变量 | 备选。实现简单，但 DevDesk 要保存令牌，与条款边界冲突 |
| C. 照搬 Codex，把凭据复制到每个会话 | 不用。各副本会各自刷新，可能互相使对方失效 |

流程：

1. 用户点“网页登录”。Host 确保执行镜像就绪，然后启动登录容器，运行 `claude auth login --claudeai`。
2. Host 只接受 `https://claude.com/cai/oauth/authorize` 地址，页面在新窗口打开。
3. 用户授权后，把官网显示的授权码粘贴回 DevDesk。**这比 Codex 多一步**，因为容器内的 localhost 回调到不了浏览器。
4. 授权码经 stdin 交给 CLI，不写日志、不落库。完成后用 `claude auth status --json` 核对。
5. 凭据按账户放在 `credentials/claude-code-accounts/<摘要>/`，目录权限 0700。会话只冻结 `claude-code:<摘要>` 引用。换账户不影响已冻结的会话。

执行容器把该账户目录挂到 `/credentials/claude`，会话状态仍各自放在 `/state/claude`。两者用 `CLAUDE_SECURESTORAGE_CONFIG_DIR` 和 `CLAUDE_CONFIG_DIR` 分开。前一个变量存在于二进制中，但官方文档没有说明，G0-A 必须实测。

容器内有 Shell 的会话能读到凭据文件，这与 Codex 全权限模式的信任边界相同，写入 `limitations`。

### 2. 协议驱动

- 特征：`HostTurn`、`owns_history`、`streams`、`protocol_interrupt`、`ProtocolRequest`，`host_model_route: false`。
- 启动参数：`--model <冻结模型> --effort <冻结深度> --setting-sources "" --strict-mcp-config --disable-slash-commands --permission-prompt-tool stdio --include-partial-messages --replay-user-messages`。新会话用 `--session-id`，恢复用 `--resume`。
- 指令从 `/run/devdesk/profile` 追加到系统提示词，并设 `--system-prompt-snapshot off`。默认的 `on` 会让恢复的会话继续使用旧指令。
- 关闭自动更新、非必要外联、自动记忆、后台任务和工具延迟加载（`ENABLE_TOOL_SEARCH=false`）。

| Claude Code 帧 | DevDesk 事件 |
|---|---|
| 相同 `uuid` 的 `user` 回显 | `Admitted`、`Consumed` |
| `stream_event` 的文本和思考增量 | `Assistant`、`Reasoning` 增量 |
| `assistant` | 完整文本，以及原生工具调用 |
| `mcp_message` 的 `tools/call` | `ToolCall`，回执写回同一请求 |
| `can_use_tool` | `Interaction`；冻结审批为 `never` 时直接拒绝 |
| `rate_limit_event`、429 | 额度或限流，保留重置时间 |
| `result` | 唯一终态，按 `is_error` 和 `terminal_reason` 判定 |

- **计量**：同一 `message.id` 会按内容块重复出现，按该 id 只记一次，取最终用量。输入等于未缓存、缓存读取、缓存写入三项之和。
- **模型核对**：每个 `assistant` 帧的 `model` 必须是冻结模型（CLI 自己合成的 `<synthetic>` 除外），不一致就让轮次失败，不接受静默换模型。

### 3. 权限

- 用 `--tools` 只公开允许的工具：只读为 Read、Glob、Grep；可写加 Edit、Write；完全访问再加 Bash。WebSearch 与 Codex 一致，默认可用。子 Agent、定时任务、工作树、Skill 和 WebFetch 不公开。
- `PreToolUse` 钩子复用 [`acp/tool-policy.mjs`](../../../permissions/backends/acp/tool-policy.mjs) 的 `permitted`，逐次检查冻结权限和路径。
- 首轮前必须拿到钩子已装载的证据，否则以 `policy_not_enforced` 拒绝启动。
- `.claude` 和 `.mcp.json` 加入受保护路径，仓库里的配置不会被执行。
- 不支持工具单独禁网，与 Pi、OpenCode 相同。
- 出站只允许 `api.anthropic.com` 和 `platform.claude.com`。

### 4. 配置

所有模型的参数都是 `{"reasoning_effort": "high"}`。

| 目录 | 新增内容 | 记录数 |
|---|---|---|
| `kernel/core` 基础 | Harness、`anthropic` 服务商、原生工具各 1，模型 3 | 6 |
| `kernel/core` 角色 | 管理员、助手、问题诊断，各 3 个模型 | 9 组 |
| 领域接入包 | 7 个角色，各 3 个模型 | 21 组 |
| 软件开发包 | 7 个角色和 2 个改进专员，各 3 个模型 | 27 组 |

合计 57 组，每组一个 Agent 和一个 Capability，共 114 条，加基础 6 条为 **120 条**。

- 模型 ID：`claude-opus-5-6`、`claude-sonnet-5-6`、`claude-fable-5-2`。
- 命名沿用 Codex，例如 `agent.role.engineer.claude-code-opus-5-6-high`。
- 用生成脚本从 Astra 组合复制技能、工具和规范，只替换 Harness、Model 和原生工具，避免手抄遗漏。
- 不改 `role_agent_bindings`、默认 Harness、SDK 模板的默认分工，以及 RSI 默认的 GPT-6.3 Astra。

## 三、GLM 5.4 与 MiniMax M4

### 1. 已确认的事实

| 项 | GLM 5.4 | MiniMax M4 |
|---|---|---|
| 模型 ID | `glm-5.4` | `MiniMax-M4` |
| 上下文 | 1M（[官方](https://docs.z.ai/guides/llm/glm-5.4)） | 1,000,000（[官方](https://platform.minimax.io/docs/api-reference/text-anthropic-api)） |
| 最大输出 | 128K | **官方未写明。** 第三方有 262,144 和 524,288 两种说法 |
| 思考 | [不能关闭](https://docs.bigmodel.cn/cn/guide/capabilities/thinking-mode) | 不能关闭，传 `disabled` 返回 400；默认深度 `max` |
| 订阅 | [国内编程订阅](https://docs.bigmodel.cn/cn/coding-plan/overview)所有档位可用，ZCode 和 OpenCode 在支持名单内 | 国内订阅端点 `api.minimax.cn` 是否已开放，**尚未验证** |

代码现状：

- 三个 Harness 都由 Host 冻结模型路由，已有的服务商、端点和凭据可以直接沿用，不需要新登录。
- 模型容量优先取自模型记录，其次才查 Harness 的模型目录（`crates/domain/src/model_provider.rs`）。
- ZCode 的模型配置把思考写死为 `reasoningLevel: "disabled"`（`acp_setup.rs`），与 GLM 5.4 的要求冲突。
- MCode 和 OpenCode 已在运行同样强制思考的 MiniMax M3.1 Flash，M4 的接法相同。

### 2. 设计

**模型记录**（2 条，参数均为空，与现有 GLM、MiniMax 模型一致）：

| 记录 | 模型 | 上下文 | 最大输出 |
|---|---|---|---|
| `builtin-model-glm-5-4` | `glm-5.4` | 1,000,000 | 131,072 |
| `builtin-model-minimax-m4` | `MiniMax-M4` | 1,000,000 | 131,072，G0-B 实测后再定 |

M4 先取较小值，因为写大了会让请求直接被拒，写小了只是单次输出较短。

**思考深度**：沿用服务商默认值，不设 High。这三个 Harness 目前只接受 `max_tokens` 参数，没有思考深度通道。High 的要求只用于 Claude 的三个模型。

**ZCode 适配**：`acp_setup.rs` 改为按模型决定思考设置。GLM 5.4 使用开启思考的配置，GLM 5.3 和 5.3 Flash 保持不变。

**不升级 Harness 修订**：容量写在模型记录里就能运行。如果改模型目录，就要连带升级 Harness，并重写约 350 条现有组合记录。代价是：在界面上自建模型时，Harness 的模型目录里还看不到这两个新模型；内置的 GLM 5.4 和 MiniMax M4 可以正常选择。若 G0-B 发现必须升级 CLI 版本，就一并更新目录并用 `catalog-cascade.py` 级联。

**组合记录**，复制自同一 Harness 的 GLM 5.3 或 MiniMax M3 组合：

| 组合 | 内核 | 领域接入包 | 软件开发包 | Agent + Capability |
|---|---|---|---|---|
| ZCode + GLM 5.4 | 3 | 7 | 7，另有通用能力 1 | 17 + 18 |
| MCode + MiniMax M4 | 3 | 7 | 7，另有通用能力 1 | 17 + 18 |
| OpenCode + GLM 5.4 | 3 | 7 | 7，另有通用能力 1 | 17 + 18 |
| OpenCode + MiniMax M4 | 3 | 7 | 7，另有通用能力 1 | 17 + 18 |

共 140 条，加 2 条模型为 **142 条**。与 A 的 120 条合计 **262 条**。默认绑定不变。

## 四、实施步骤

在独立工作树中进行，因为当前工作区有其他会话在修改集群代码。每步先写失败测试，再实现。

### G0-A Claude Code 可行性验证（通过后才写产品代码）

用一次性镜像和脚本验证，需要操作者完成一次网页登录，并会消耗少量订阅额度。

1. 固定版本能装入现有 Node 24 镜像，npm 安装脚本策略可用，在 arm64 上通过；x86_64 只验证安装。
2. 三个模型在 High 下各完成一轮，返回帧中的模型与请求一致。
3. 容器内登录成功，凭据与会话状态能分目录存放。
4. 两个容器共用凭据目录，令牌刷新后都能继续工作。
5. 平台工具往返、审批、中断和 `--resume` 可用。
6. 钩子能阻断越权写入；仓库内的 `.claude/`、`CLAUDE.md`、`.mcp.json` 不生效；只读模式下 Glob 和 Grep 可用。

**停止条件：** 第 2 项不过就换版本。第 3 或 4 项不过，就暂停并请你决定是否接受做法 B。

### G0-B 新模型可行性验证

使用现有执行镜像，需要智谱和 MiniMax 的国内订阅 key。

1. 四个组合各完成一次多步工具调用，确认返回的模型正确。
2. ZCode 3.18.2 能为 GLM 5.4 开启思考，并在后续请求中正确带回思考内容；OpenCode 同样检查。
3. 实测 MiniMax M4 接受的最大输出，确定记录里的数值。
4. 用量帧仍能计入，思考内容不会混进最终答复。

**停止条件：** 某个组合失败时先查固定的 CLI 版本。需要升级版本就单独列出影响，请你确认后再做；其他组合照常推进。

### M1 新模型适配

- `crates/adapters/src/harness/acp_setup.rs`：ZCode 按模型设置思考。
- 验证：先写失败测试，覆盖 GLM 5.4 开启思考、GLM 5.3 配置逐字节不变，以及 OpenCode、MCode 为新模型生成的配置。

### P1 运行时与数据库

- `crates/domain/src/execution/runtime.rs`：枚举 `ClaudeCode`、名称 `claude_code`、特征。
- `sql/global/`：保留 `schema-v25.sql` 基线，新增 `migrate-25-to-26.sql`，更新 `schema.sql`；`schema_migration/` 支持 24 → 26 和 25 → 26。
- `runtime_recipe.rs`、`runtime_verification.rs`：安装配方和断网协议探测。
- `schemas/rpc.schema.json`、`schemas/permission-backend.schema.json`：补枚举。
- 验证：两条迁移路径保留原有安装登记；镜像构建后协议探测通过。

### P2 协议驱动

- 新增 `harness/claude.rs`（启动与事件投影）和 `harness/claude_tools.rs`（SDK MCP 应答），不再加长已超过 800 行的 `worker.rs` 和 `runtime_workers.rs`，那里只加分派。
- `jsonl.rs` 支持 `control_request` / `control_response` 信封，并按 `sk-ant-` 模式脱敏，因为令牌会在会话中途刷新。
- 接入 `routing.rs`、`contract.rs`、`provider_limit.rs`、`egress.rs`、`model_usage.rs`、`stop_fence.rs`。
- 验证：用 G0-A 录制的脱敏帧做夹具，覆盖正常、工具、审批、取消、限流、未登录、模型不符、重复用量。

### P3 权限

- 新增 `permissions/backends/claude/hook.mjs`，登记 `manifest.json` 与 `releases.json`，后端名 `claude-code-hooks-v1`。
- 更新 `permissions.rs`、`permission_profiles.rs`、`tool_visibility.rs`、`docker.rs` 的受保护路径与挂载。
- 验证：只读、限定写、完全访问三档，以及钩子缺失时拒绝启动。

### P4 登录与页面

- 新增 `crates/adapters/src/runtime/claude_auth.rs`，以及 RPC `claude_code.auth.start | submit | status | cancel | models`。同步 `rpc_contracts.json`、`rpc.schema.json` 和 Host 路由。
- `RuntimeSettings.tsx` 增加 Claude Code 登录区和授权码输入框；登录区抽成独立组件，与 Codex 共用。
- `AgentCatalog.tsx`、`DshProviderSettings.tsx`、`configuration-client.ts` 中按 `openai` 写死的分支，改为按服务商类型 `oauth_managed` 判断。
- 验证：登录、授权码错误、取消、刷新页面后恢复、换账户。

### P5 配置目录

- 写入 A 的 120 条和 B 的 142 条记录，更新各 `manifest.json`、用途索引、`defaults` 引用检查和两个包的版本号。
- `check-defaults.py` 改为从 Harness 记录读取 provider，因为现有的按 `-` 截取会得到 `claude`；补三个 Claude 模型。GLM 5.4 和 MiniMax M4 只加给 `zcode`、`mcode`、`opencode`，其中 OpenCode 要从它与 DSH、Pi 共用的 `six` 集合中拆出来。`check-architecture.py` 的名称规则同步。
- `configuration_resources.rs` 的组合矩阵同步，每个角色从 24 种增加到 31 种（A 加 3，B 加 4）。
- 重建 SDK 模板包，更新 `probe_default_combinations.py` 和端到端脚本的 Harness 选项。
- 验证：`check-defaults.sh`、`check-architecture.sh`、`check-web-boundaries.mjs`、`check-docs.py`。

### P6 功能验收

按“只验证本次开发的功能”执行，不跑全量测试。

| 编号 | 场景 | 通过条件 |
|---|---|---|
| C1 | 设置页网页登录，重启 Host | 状态仍为已登录，日志和数据库中没有令牌或授权码 |
| C2 | 三个模型各一次只读讨论 | 模型和 High 与冻结值一致，有用量记录，没有产生文件 |
| C3 | 开发角色改文件并运行测试 | 只写入授权范围，产出符合契约 |
| C4 | 经理角色派发两步工作流 | 平台工具有回执，步骤正常交接 |
| C5 | 执行中停止，再继续 | 不重发输入，历史保留 |
| C6 | 两个会话并发，跨过一次令牌刷新 | 两边都不掉登录 |
| C7 | Codex 与 Pi 各跑一轮 | 行为不变 |
| D1 | ZCode + GLM 5.4、MCode + MiniMax M4、OpenCode + 两者，各一次只读讨论 | 模型与冻结值一致，有用量记录，答复中没有混入思考内容 |
| D2 | 四个组合各执行一次开发步骤，含平台工具和多轮调用 | 产出符合契约，没有因思考参数或输出上限被拒 |
| D3 | ZCode + GLM 5.3 跑一轮 | 行为不变 |

同时更新 `AGENT.md`、`docs/kernel`、`docs/design` 和 `docs/crates` 的对应页面。

## 五、升级影响与风险

| 项 | 影响 | 处理 |
|---|---|---|
| 全局库升到 v26 | 旧数据集需停机执行 `storage migrate`，不能降级 | 先备份，迁移前做完整性检查 |
| 权限资产清单增加一项 | 升级前创建的会话都要转为带上下文的后继会话，包括其他 Harness | 沿用现有机制，合入时避开正在进行的长任务 |
| 未公开的凭据目录变量或控制协议变化 | 换版本可能失效 | 固定版本，升级时重跑 G0-A |
| 订阅额度按个人正常使用设计 | 多角色并发容易触顶 | 按额度类错误等待重置，不换模型 |
| GLM 5.4、MiniMax M4 强制思考 | 单轮更慢，输出用量更高，思考也占输出上限 | 默认绑定不变，由使用者按角色选用 |
| MiniMax M4 最大输出没有官方数值 | 写大了请求会被拒 | 先用 131,072，按实测调整 |
| 镜像增大 | npm 平台包解压后约 350 MB | 沿用镜像复用机制 |

## 六、不在本期

- API key、Bedrock、Vertex 等通道，以及多人共用。
- 生产集群。它目前也不运行 Codex Harness。
- 更改任何角色的默认 Harness 或模型。
- DSH、Pi 与 GLM 5.4、MiniMax M4 的出厂组合。
- MiniMax M4 Highspeed，以及 GLM 5.4 的图片和视频输入。
- 外部仓库 `pile-driving-report` 自带的配置，本次没有检查它是否需要补组合。

## 七、实施结果

### 与原计划的差异

| 项 | 实际做法 |
|---|---|
| Claude Code 版本 | 固定为 2.1.358 |
| 授权地址 | 该版本使用 `https://claude.ai/oauth/authorize` |
| 登录 RPC | 只有 `claude_code.auth.start`、`submit`、`status`、`cancel`。模型列表由已有的 `models.list` 按 `anthropic` 服务商返回 |
| M1 | 现有代码已能运行两个新模型，只补了测试，没有改 ZCode 的思考设置 |
| MiniMax M4 最大输出 | 262,144 |
| 组合记录 | A 114 条、B 140 条，共 254 条，另有基础记录 |
| 受保护路径 | 工作区和容器挂载原来各有一份清单，验收时发现前者漏了 `.claude`，会话无法启动。现在共用一份 |
| 改进专员 | 同一角色有多个专员时，按默认专员的 Harness 和模型选择，仍是 Codex 与 GPT-6.3 Astra |

### 真实模型验收

| 编号 | 结果 | 依据 |
|---|---|---|
| C1 | 通过 | 重启 Host 后仍为已登录；数据目录和日志中没有令牌 |
| C2 | 通过 | 三个模型的会话均完成，CLI 自己的记录显示模型一致、深度为 `high`，有用量记录 |
| C3 | 通过 | Opus 5.6 在开发角色中新建、编辑文件并运行命令，产出符合契约 |
| C4 | 未验收 | 经理派发属于原有流程，按操作者要求不再测 |
| C5 | 通过 | 停止约 2 秒生效，后继会话保留上下文；等待补充输入的步骤在原会话中续跑 |
| C6 | 通过 | 三个会话同时遇到过期令牌，全部完成，令牌已更新且仍为已登录 |
| C7 | 通过 | Pi 通过。Codex 首次未判通过，因为 Codex 0.167.0 不为被沙箱拒绝的命令发送事件，对话里没有这次调用；合入后改为从原生历史补录，复测通过 |
| D1 | 通过 | 四个组合均完成；MCode 没有用量记录，是该适配原有的限制 |
| D2 | 通过 | MCode 首次不能运行 `node` 脚本，因为审批为 `never` 时 Host 取消了它的命令询问，MiniMax M3 也一样；合入后改为按冻结权限放行，复测完全访问可运行、只读仍拒绝 |
| D3 | 通过 | ZCode + GLM 5.3 完成 |

### 未验证

- x86_64 镜像。
- `orchestration` 和 `configured_workflows` 两组 Rust 测试没有跑完，页面用例 `configuration-lists`、`workflow-authoring` 改动后没有运行。
