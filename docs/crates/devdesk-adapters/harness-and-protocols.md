# Harness 协议与 Docker 容器

本专题将 `devdesk-core` 的 `SessionStart`、`TurnDispatch`、`poll_session` 与 `stop_session` 等端口调用转化为真实的 Docker 容器与协议帧交互。理解顺序为：`RoutingHarness` 路由 → 各驱动协议适配（Codex / DSH / Pi / ACP + MCP 桥）→ `DockerSandbox` 容器原语。

## 1. 6 种 Harness 路由与启动链路

- **[harness.rs](../../../crates/adapters/src/harness.rs)**：提供 `RoutingHarness`（实现 `ports::Harness`），覆盖全部 6 种 `HarnessProvider`（`Codex`、`Dsh`、`Pi`、`Opencode`、`Mcode`、`Zcode`），并在启动时通过 `install_driver_capabilities` 向 `devdesk-core` 登记各驱动的真实运行能力。
- **[harness_startup.rs](../../../crates/adapters/src/harness_startup.rs)**：管理容器创建、启动与健康握手阶段；会话恢复按提供方与协议主版本检查兼容性，确保同协议 Host 重构后可继续恢复，同时要求冻结权限资产完全匹配。
- **[harness_workspace.rs](../../../crates/adapters/src/harness_workspace.rs)**：在构造容器前物化工作区租约（只读视图或独占写工作副本）；当项目使用工程仓库时，通过已注册的 `WorkspaceViewProvider` 导出固定修订或准备隔离 rebase 材料。

## 2. 协议适配与 MCP 宿主工具桥

| 模块 | 覆盖提供方与核心协议职责 |
|---|---|
| [jsonl.rs](../../../crates/adapters/src/jsonl.rs) | `JsonlProcess`：管理通过 `docker start --attach --interactive` 建立的标准输入输出 JSONL 帧通道、请求 ID 关联与超时等待 |
| [harness_pi.rs](../../../crates/adapters/src/harness_pi.rs) | Pi 驱动的 RPC 帧协议：启动时核对冻结权限扩展装载确认，把输入接纳、消息增量、工具调用与 `agent_settled` 映射为 `ConversationObservation` |
| [harness_acp.rs](../../../crates/adapters/src/harness_acp.rs)、[harness_acp_setup.rs](../../../crates/adapters/src/harness_acp_setup.rs) | 共享 ACP v1 客户端与提供方配置装配（服务 OpenCode、mcode 与经容器内 `permissions/backends/zcode/bridge.mjs` 桥接的 ZCode）：握手、模型核对、`session/new`/`session/load`、`session/prompt`、流式更新与审批 |
| [harness_bridge.rs](../../../crates/adapters/src/harness_bridge.rs) | 独立于主 HTTP API 的单轮认证 MCP 桥：在轮次派发前将临时令牌绑定到唯一进程与唯一 Turn，调用入队即唤醒调度器，由 `core` 按冻结工具锁执行并回传回执；换参、迟到或在取消/终态后的调用立即拒绝 |
| [runtime/mcode-tool-transport.mjs](../../../crates/adapters/runtime/mcode-tool-transport.mjs) | MiniMax Code（mcode）容器内工具权限守卫：读取冻结策略 `/run/devdesk/tool-policy.mjs`，并对只读 Skill 挂载目录执行 `realpath` 规范化校验 |
| [native_command_output.rs](../../../crates/adapters/src/native_command_output.rs) | 从原 worker 协议日志提取有界、脱敏的命令输出投影（仅用于展示，绝不充当平台测试回执） |

### 协议操作映射一览

| `ports::Harness` 操作 | 供应商协议映射 |
|---|---|
| 打开/恢复会话 | Codex `thread/start` / `thread/resume`；DSH 会话准备；Pi 固定 ID + `get_state`；OpenCode / mcode / ZCode（经桥）ACP `session/new` / `session/load` |
| `dispatch_turn` | Codex `turn/start`；DSH 与 ACP `session/prompt`（ZCode 桥转为 `session/send`）；Pi `prompt` |
| `poll_session` | 将流式通知、工具调用、交互提问与终态统一映射为 `ConversationObservation` |
| `answer_tool_call` | 回复 Codex / DSH 原生工具请求、Pi 扩展回调或 OpenCode / mcode / ZCode 的 MCP 请求 |

## 3. Docker 与宿主机子进程原语

- **[docker.rs](../../../crates/adapters/src/docker.rs)**：`ContainerSpec`、`ContainerReceipt`、`DockerSandbox`。使用 `operation_id` 标记容器，提供 `create`/`inspect`/`start`/`attach`/`logs_split`/`stop`/`remove`。`stop` 与 `remove` 必须核验实际状态，绝不仅凭“已发送停止信号”返回成功；Agent 容器绝不获得 Docker socket。
- **[process.rs](../../../crates/adapters/src/process.rs)**：协调器侧有界子进程封装，禁止 shell 字符串插值并截断/脱敏外部错误输出。

相关验证：[harness.rs](../../../crates/adapters/src/harness.rs) 内联协议测试、[docker_resources.rs](../../../crates/adapters/tests/docker_resources.rs)、[agent_capabilities.rs](../../../crates/adapters/tests/agent_capabilities.rs) 与 `tests/entrypoints/native_acceptance.py`。架构背景见[Agent 运行时设计](../../design/agent-runtime.md)。
