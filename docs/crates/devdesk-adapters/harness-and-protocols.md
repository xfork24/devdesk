# Harness 协议与 Docker 容器

本页说明 `ports::Harness` 的调用如何变成 Docker 容器与协议帧。阅读顺序为：`RoutingHarness` 路由，各驱动的协议适配（Codex、DSH、Pi、ACP 与 MCP 桥），`DockerSandbox` 容器原语。集群 Runtime 不启动 Harness。集群的 `agent` 角色使用 [turn.rs](../../../crates/adapters/src/harness/turn.rs)，见本页末尾和[集群角色](../devdesk-host/cluster-roles.md)。

## 1. 7 种 Harness 路由与启动链路

- **[harness/mod.rs](../../../crates/adapters/src/harness/mod.rs)**：汇总本模块，由 [routing.rs](../../../crates/adapters/src/harness/routing.rs) 提供 `RoutingHarness`（实现 `ports::Harness`），覆盖全部 7 种 `HarnessProvider`（`Codex`、`Dsh`、`Pi`、`Opencode`、`Mcode`、`Zcode`、`ClaudeCode`）。`factory_bundle.rs` 初始化时用 `driver_capability_registry()` 登记各驱动的运行能力。
- **[startup.rs](../../../crates/adapters/src/harness/startup.rs)**：管理容器创建、启动与健康握手。会话恢复按提供方与协议主版本检查兼容性，并要求冻结权限资产完全匹配。[stop_fence.rs](../../../crates/adapters/src/harness/stop_fence.rs) 记录停止栅栏，已授权停止的会话不会再被启动。
- **[workspace.rs](../../../crates/adapters/src/harness/workspace.rs)**：在构造容器前物化工作区租约（只读视图或独占写工作副本）。项目使用工程仓库时，通过已注册的 `WorkspaceLeaseProvider` 导出固定修订或准备隔离 rebase 材料。

## 2. 协议适配与 MCP 宿主工具桥

| 模块 | 覆盖提供方与核心协议职责 |
|---|---|
| [jsonl.rs](../../../crates/adapters/src/harness/jsonl.rs) | `JsonlProcess`：管理通过 `docker start --attach --interactive` 建立的标准输入输出 JSONL 帧通道、请求 ID 关联与超时等待 |
| [pi.rs](../../../crates/adapters/src/harness/pi.rs) | Pi 驱动的 RPC 帧协议：启动时核对冻结权限扩展装载确认，把输入接纳、消息增量、工具调用与 `agent_settled` 映射为 `ConversationObservation` |
| [claude.rs](../../../crates/adapters/src/harness/claude.rs)、[claude_tools.rs](../../../crates/adapters/src/harness/claude_tools.rs) | Claude Code 的 `stream-json` 协议：启动参数与内联钩子、模型核对、按 `message_start` 与 `message_delta` 合并用量、按 `is_error` 与 `terminal_reason` 判定终态；进程内 MCP 工具清单、调用与审批应答 |
| [acp.rs](../../../crates/adapters/src/harness/acp.rs)、[acp_setup.rs](../../../crates/adapters/src/harness/acp_setup.rs) | 共享 ACP v1 客户端与提供方配置装配（服务 OpenCode、mcode 与经容器内 `permissions/backends/zcode/bridge.mjs` 桥接的 ZCode）：握手、模型核对、`session/new`/`session/load`、`session/prompt`、流式更新与审批。审批为 `never` 时，冻结权限允许 Shell 的会话对提供方的命令询问逐次放行，其余询问一律取消 |
| [acp_usage.rs](../../../crates/adapters/src/harness/acp_usage.rs) | 从 OpenCode 终态用量合并缓存和推理计数。ZCode 只核算派发后由本会话同一原生轮次新增的模型调用，每个请求计一次。缺失或不一致时保留未知用量，RSI 不据此采用 |
| [bridge.rs](../../../crates/adapters/src/harness/bridge.rs) | 独立于主 HTTP API 的单轮认证 MCP 桥：在轮次派发前将临时令牌绑定到一个进程与一个 Turn，调用入队后唤醒调度器，由 `core` 按冻结工具锁执行并回传回执。换参、迟到或在取消、终态后的调用会被拒绝 |
| [runtime/mcode-tool-transport.mjs](../../../crates/adapters/runtime/mcode-tool-transport.mjs) | MiniMax Code（mcode）容器内工具权限守卫：读取冻结策略 `/run/devdesk/tool-policy.mjs`，并对只读 Skill 挂载目录执行 `realpath` 规范化校验 |
| [dsh.rs](../../../crates/adapters/src/harness/dsh.rs) | DSH 在单轮内自行重试时的用量与失败归因 |
| [provider_limit.rs](../../../crates/adapters/src/harness/provider_limit.rs) | 把各服务商的限流与额度拒绝解析为类型化结果，其他模块不解读服务商的措辞 |
| [tool_visibility.rs](../../../crates/adapters/src/harness/tool_visibility.rs)、[environment.rs](../../../crates/adapters/src/harness/environment.rs) | 按冻结权限推导 Agent 可见的原生工具，并生成首轮上下文的环境说明 |
| [toolchain.rs](../../../crates/adapters/src/harness/toolchain.rs) | 向 Agent 容器只读提供 Host 自用的领域 SDK |
| [native_command_output.rs](../../../crates/adapters/src/harness/native_command_output.rs) | 从原 worker 协议日志提取有界、脱敏的命令输出投影，只用于展示，不作为平台测试回执 |
| [codex_history.rs](../../../crates/adapters/src/harness/codex_history.rs) | 固定版本的 Codex 不为被自身沙箱拒绝的命令发送事件。轮次结束时从本会话的原生历史补上这些调用，按轮次编号和时间筛选，经同一套脱敏后记入对话 |

同一运行轮次内，MCP 客户端可以在空闲断线后重新初始化传输会话。新会话继续使用该轮冻结的工具权限，并拥有独立的客户端请求 ID 空间。旧会话中已交给内核且结果未知的调用保留原始回执通道，桥接同时拦截后续工具调用，防止重连触发重复副作用。

首次启动可能涉及冷镜像和扩展装载。Codex 的 `initialize` 最多等 120 秒，Pi 的首次 `get_state` 最多等 90 秒。超时后仍由运行时核对原操作，只有确认尚未发出输入且原 worker 已经停止才能记为未执行。普通协议请求和已派发任务沿用各自期限。

Pi 在同一轮内自动重试时，Z.AI 的限流拒绝会产生无响应编号的空帧。只有在 HTTP 429、业务码为 1302（限流）、1308 或 1310（用量上限）、错误终态、空内容且各项用量都为零时，适配器才把该帧排除在模型用量之外。推理用量或费用非零的帧不排除。重试成功须另有完整响应与用量。若没有后继成功，原失败终态保留。无法辨明的调用照常标记未知，不能用于通过 RSI 评价。

ACP 的正文只使用本轮协议帧。脱敏窗口保留可能跨分片的凭据，遇到对应会话的工具边界或成功的 `end_turn` 后，将剩余内容脱敏并按序交给原消息合并器。取消、失败和会话恢复回执清除暂存。协议日志继续省略正文分片，禁止从驱动的原始历史拼接交付内容。ZCode 的本轮用量核对仍按原生记录偏移读取。

### 协议操作映射一览

| `ports::Harness` 操作 | 供应商协议映射 |
|---|---|
| 打开/恢复会话 | Codex `thread/start` / `thread/resume`；DSH 会话准备；Pi 固定 ID + `get_state`；OpenCode / mcode / ZCode（经桥）ACP `session/new` / `session/load`；Claude Code `--session-id` / `--resume` 加 `initialize` |
| `dispatch_turn` | Codex `turn/start`；DSH 与 ACP `session/prompt`（ZCode 桥转为 `session/send`）；Pi `prompt`；Claude Code 带自定 `uuid` 的 `user` 帧，回显即接纳 |
| `poll_session` | 将流式通知、工具调用、交互提问与终态统一映射为 `ConversationObservation` |
| `answer_tool_call` | 回复 Codex / DSH 原生工具请求、Pi 扩展回调、Claude Code 的 `mcp_message` 或 OpenCode / mcode / ZCode 的 MCP 请求 |

## 3. Docker 与宿主机子进程原语

- [egress.rs](../../../crates/adapters/src/harness/egress.rs) 为每次操作创建独立内网和限定目的地的代理。代理启动后核对隔离接口，在同一次 `exec` 中独占写入路由并等待代理自己的就绪标记。网络和容器的创建、连接、启动及初始化命令单次最多等待 60 秒，查询与回收单次最多等待 15 秒。核对失败时按原操作的所有权标签清理资源。
- **[docker.rs](../../../crates/adapters/src/harness/docker.rs)**：`ContainerSpec`、`ContainerReceipt`、`DockerSandbox`。使用 `operation_id` 标记容器，提供 `create`/`inspect`/`start`/`attach`/`logs_split`/`stop`/`remove`。`stop` 与 `remove` 核验容器的实际状态后才返回成功。Agent 容器不挂载 Docker socket。
- **[process.rs](../../../crates/adapters/src/runtime/process.rs)**：协调器侧的子进程封装，不做 shell 字符串插值，截断并脱敏外部错误输出。

## 4. 集群 Agent 的一轮

[turn.rs](../../../crates/adapters/src/harness/turn.rs) 的 `AgentTurn` 用同一个 Pi 适配（`command`、`initialize`、`project`、工具对话）执行一轮，容器用领域处理器的运行时（[sandbox.rs](../../../crates/adapters/src/domain_packages/sandbox.rs)：开发环境为 Docker，生产节点为 rootless Podman）。与上面的 Harness 会话不同，容器没有网络、挂载和环境变量，不写协议日志。容器的首个进程是 [turn-supervisor.mjs](../../../crates/adapters/runtime/turn-supervisor.mjs)，它先报告隔离事实，再接收文件并启动 Pi，把模型请求作为 `devdesk.model.request` 帧交给调用方。`AgentTurn` 只返回事件，是否发送由调用方决定。

相关验证：[harness/protocol_tests.rs](../../../crates/adapters/src/harness/protocol_tests.rs)、[docker_resources.rs](../../../crates/adapters/tests/docker_resources.rs)、[agent_capabilities.rs](../../../crates/adapters/tests/agent_capabilities.rs) 与 `tests/entrypoints/native_acceptance.py`。架构背景见[Agent 运行时设计](../../design/agent-runtime.md)。
