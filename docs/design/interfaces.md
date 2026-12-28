# 工具与调用面

DevDesk 有三种调用面：面向客户端的外部协议、面向 Agent 的工具、Host 内部的 Rust 端口。三者的调用者身份、授权链路与错误语义不同，不能混用。

## 两套客户端入口

同一个 `devdesk-host` 二进制按启动参数提供两套客户端协议，它们是不同的进程，数据、凭据和授权彼此独立。

| | 开发 Host | 集群 Control |
|---|---|---|
| 启动 | 默认启动，监听地址和端口可配 | `--role control`，默认监听 `127.0.0.1`，地址由配置的 `listen` 指定 |
| 服务对象 | Web 工作台、CLI、网站后端、无界面系统 | 网站后端、无界面系统、运维与事务执行方 |
| 能做什么 | 项目、领域、配置、工作流、Agent 讨论，以及已发布的领域服务 | 固定的一个或几个领域服务：受理、交互、取件、事务、发布和诊断 |
| 状态 | 本机 SQLite 与文件，一个数据集一个进程 | PostgreSQL 与对象存储，可多副本 |
| 授权 | 会话 Cookie，或 `service.grant` 签发的服务令牌 | 部署配置中按角色登记的令牌 |
| 页面 | 工作台和领域页面 | 可选的 `/cluster.html` 管理页 |

- 两边执行同一份领域包契约，处理器收到的都是冻结输入、已提交状态和回执。
- 凭据不通用。开发 Host 签发的令牌不能访问 Control，反过来也一样。把包从开发环境带到生产环境要重新预检、签名和授权，见[发布与升级](../runtime/releases.md)。
- Control 只有 `service.*` 方法，没有配置、工作流、会话和查询接口。外部 Agent 执行端经 `service.agent.*` 领取和交付轮次。逐条对照见[HTTP、RPC 与事件参考](reference/rpc.md)。
- `--role runtime`、`--role adapter` 和 `--role agent` 不提供业务 HTTP 入口（仅在配置 `metrics` 时监听独立指标端口）。

[领域服务协议](reference/domain-service-api.md)属于客户端协议。自带或外部的 L3，以及获授权的无界面系统，都使用同一 L2 业务契约。HTTP、OpenAPI 和 MCP 外部接入工具用于 DevDesk 主动调用外部服务，方向相反，单独授权。

## 开发 Host 的三种调用面

| 调用面 | 调用者与传输入口 | 核心用途 | 身份与授权来源 |
|---|---|---|---|
| HTTP / JSON-RPC / SSE | Web Core、CLI 或其他客户端访问 Host | 项目/领域管理、配置编辑、查询投影、工作流控制、人工签署与事件订阅 | Host 会话（Cookie）、Host/Origin 校验、显式 `project_id` 与 `domain_epoch`。外部系统调用领域服务时使用限定范围的 Bearer 凭据 |
| Agent 工具 | 受管 Harness 通过会话协议或每轮宿主 MCP 桥发起调用 | Agent 在授权范围内读取上下文、派发/控制流程、调用工程或领域处理器、访问外部接入与经验 | 关联的 `AgentInstance`、`Session`、`Turn`、冻结工具锁、Capability 与双层权限 |
| Rust 内部端口 | `devdesk-core` Engine 与 `devdesk-host` 后台调度器 | 启动/轮询/停止 Harness、管理 Docker 容器、执行 Git/测试、读写存储与产物 | 应用层校验完毕并持久化的执行请求（Intent） |

关键边界：

- Agent 不能把任意 JSON-RPC 方法当作平台工具调用。模型可见的工具受限于本轮冻结的工具目录、能力声明与权限约束。
- Docker 引擎本身不是协议调用方，真正参与工具协议的是容器内运行的 Harness 或受管工具 Worker。
- 平台处理器已注册、配置目录已发布、本轮会话已授权可见，是三个逐级收窄的集合。

## Agent 可见的五类工具

| 工具类别 | 声明与命名 | 执行位置与边界 |
|---|---|---|
| 内核与工程平台工具 | `kernel/core/tools/` 与 `kernel/engineering/tools/`，模型调用名为 `devdesk_<qualified_name>` | Host 进程内经 `core` 校验并执行；工程工具仅对声明对应扩展组的领域项目开放 |
| 领域工具 | 领域包发布的 `implementation: "domain"` 工具，调用名同为 `devdesk_<qualified_name>` | 经与平台只读工具相同的准入后，在受限 Docker 领域 Worker 中执行；在冻结工具锁中独立成类 |
| Harness 原生工具 | `harness.native` 能力组（6 个内置定义） | 由容器内模型程序原生执行（文件读写、Shell 等），受 Harness 与 Sandbox 双层权限后端强制限制 |
| 外部接入工具 | 已发现并经项目绑定授权的 HTTP / OpenAPI / MCP 工具 | 由 Host 接入执行器拉起独立受管 Docker 工具 Worker 执行，使用绑定凭据与出站白名单 |
| 经验上下文接口 | `agent.experience.list` / `agent.experience.read` | 定义发布在 `kernel/core/tools/`，由 `core` 上下文引擎处理，供 Agent 只读检索自己的跨项目经验 |

审计记录保留各类工具的来源与回执差异，评审时可以区分模型自述、原生命令输出与平台回执。

## 业务工具与内部原语的职责分工

以经理派发步骤为例，`workflow.step.dispatch` 是业务动作工具，负责校验依赖、权限、预算与版本，并在数据库写入执行记录与启动 Intent，不直接操作 Docker。随后 Host 后台调度调用 Rust 内部端口完成物理动作：

- 会话与轮次原语：`Harness::begin_session`、`poll_session_start`、`dispatch_turn`、`poll_session`、`answer_tool_call`、`stop_session`、`inspect_worker_stop`、`cleanup_worker`。
- 容器与工程原语：`Docker` 的 `create` / `start` / `inspect` / `stop` / `remove`，以及 `Git` / `Tests` / `PullRequests` 的操作与核对方法。

网络超时或进程崩溃不代表动作未发生，所以内部端口成对提供推进（start/poll）与核对、清理（inspect/reconcile/cleanup）两类原语。完整清单见[Agent 工具与 Host 调度原语](reference/tools-and-primitives.md)。

## 同步受理与异步后台执行

下图是开发 Host 的过程。Control 同样先提交再执行，执行由独立的 Runtime 和 Adapter 进程完成，见[运行时架构](domain-service-runtime.md)。

```mermaid
sequenceDiagram
    participant C as 客户端 / 编排 Agent
    participant H as Host (RPC / 工具入口)
    participant DB as SQLite
    participant BG as Host 后台调度与适配器

    C->>H: 提交修改命令或派发工具 (携带 command_id 与版本)
    H->>DB: 短事务校验版本与权限，写入状态与待执行 Intent
    H-->>C: 同步返回「已受理」回执 (含新版本与 cursor)
    BG->>DB: 领取待执行 Intent
    BG->>BG: 事务外执行容器/模型/Git/远端操作
    BG->>DB: 写入观察回执、更新业务状态并推进游标
    BG-->>C: SSE 失效提示 (客户端) / 持久化事件唤醒 (编排 Agent)
```

- 读查询直接从已提交快照或有版本投影返回当前视图，不阻塞后台运行。
- 写命令的成功返回只代表请求已通过校验并持久化受理。容器启动、模型推理、测试与远端仓库操作在后台推进。
- 客户端通过 SSE（`/events`、`/domain-events`）接收轻量失效提示，再按需重读视图；编排 Agent 的唤醒走持久化工作流事件与会话输入，不依赖浏览器在线。

延伸阅读：[HTTP、RPC 与事件参考](reference/rpc.md) · [Host 请求与安全](../crates/devdesk-host/http-and-security.md) · [平台工具实现](../crates/devdesk-core/manager-and-platform-tools.md)。
