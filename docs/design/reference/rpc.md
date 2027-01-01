# HTTP、RPC 与事件参考

`devdesk-host` 有两套独立的对外接口。方法、凭据和错误格式都不同，同名的 `/rpc` 与 `/service/*` 也不能混用。

| | 开发 Host（默认启动） | 集群 Control（`--role control`） |
|---|---|---|
| 用途 | 工作台、领域接入、软件开发、配置、工作流，以及本机上的领域服务 | 生产环境的领域服务受理、发布、事务和运维 |
| 路由 | 44 条 HTTP/SSE | 每个服务 12 条，另有根路径的 `GET /catalog` 和 `GET /ready` |
| RPC 方法 | L0 371 个，内置工程 L1 23 个，外部扩展另行登记 | 45 个，全部为 `service.*` |
| 凭据 | 会话 Cookie。领域服务另可用 `ds_` 服务令牌 | 部署配置中的 Bearer 令牌，每个令牌绑定一个主体和角色 |
| 项目与版本 | 请求显式指定，一个 Host 有多个项目 | 每个部署固定一个项目、服务和版本，参数必须与之相同 |
| 失败时 | `/rpc` 返回 HTTP 200，错误在 `error` 里 | `/rpc` 同样返回 4xx 或 503 |

[调用面](../interfaces.md) · [RPC Schema](../../../schemas/rpc.schema.json) · [L0 方法清单](../../../crates/spi/src/rpc_contracts.json) · [工程扩展方法清单](../../../crates/engineering/src/rpc_contracts.json) · [Control 路由](../../../crates/host/src/cluster/api.rs)

## 开发 Host

实际可用的方法还包括已登记的外部扩展 RPC，用 `GET /capabilities` 查询。

### 领域服务

[领域服务接入参考](domain-service-api.md)说明服务发布、授权、版本和角色、文件分块、SSE 恢复、答复、签署、取消与签收。网站后端使用受限的 Bearer 凭据，工作台沿用会话及沙箱校验，两者都通过 `POST /rpc` 接入。

### HTTP 路由

| 方法与路径 | 类别 | 核心作用与安全约束 |
|---|---|---|
| `GET /connection` | 读取 | 探测产品版本、协议与远程认证要求；允许跨源探测，不签发认证会话 |
| `POST /session` | 生命周期 | 用连接密钥换取 `HttpOnly`、`SameSite=Strict` 会话 Cookie（请求体上限 4 KiB）。密钥不进入 URL |
| `DELETE /session` | 生命周期 | 撤销当前 Cookie 对应的会话，断开该会话的事件流，并清除浏览器 Cookie |
| `POST /rpc` | 调度 | JSON-RPC 2.0 统一命令与查询入口（请求体上限 24 MiB）；必须携带 `id`，不支持 batch 与 notification。方法错误也返回 HTTP 200，错误在响应体的 `error` 里 |
| `GET /session/audit` | 读取 | 当前操作员或审计员会话分页读取访问审计。`own=1` 只返回本会话自身的访问信息 |
| `POST /materials/chunk` | 材料 | 按会话、项目、上传、偏移与分块摘要续传 `material.begin` 登记的材料 |
| `POST /materials/content` | 材料 | 按会话、项目与封存引用读取材料，分段读取每次最多 1 MiB |
| `POST /service/chunk` | 服务文件 | 按项目、服务、版本、上传主体、偏移与分块摘要续传 |
| `GET /service/file` | 服务文件 | 校验请求权限、文件 ID 和修订，按封存字节取件 |
| `GET /service/events` | 读取（SSE） | 校验单请求权限，按请求事件序号恢复 |
| `GET /service/feed` | 读取（长轮询） | 校验范围权限，按全局游标返回可见请求的事件 |
| `/v1/projects/…`、`/v1/requests/…` | 服务 REST | 只接受服务令牌，是 `service.*` 的 HTTP 绑定，逐条路由见[REST 绑定](domain-service-api.md#rest-绑定) |
| `GET /oauth/integrations/callback` | 回调 | 外部接入 OAuth 2.0（Auth Code + PKCE S256）授权回调，校验 `intent_revision` |
| `POST /setup` | 生命周期 | 首次或 `--setup` 模式下打开数据集，须校验 `instance_id` 与生命周期版本 |
| `POST /shutdown` | 生命周期 | 请求 Host 优雅停机，须来自可信用户会话并核对 `instance_id` 与生命周期修订 |
| `POST /drain` | 生命周期 | 请求 Host 停止启动新工作，等执行中的轮次结束后退出，没有时限；须来自操作员会话并携带当前 `instance_id`。`cancel: true` 取消排空 |
| `GET /drain` | 读取 | 操作员会话读取排空状态：`draining`、`idle` 与仍在执行的轮次（等人答复的轮次标 `waiting_for_person`） |
| `GET /capabilities` | 读取 | 返回 `package_format`、`domain_protocol`、`platform_handlers`、`core_inputs`、`extensions`、`rpc`、`worker` 沙箱边界及 Host `lifecycle` |
| `GET /events` | 读取（SSE） | 订阅项目或配置事件流；需明确作用域与游标（领域项目须携带 `project_id` 与 `domain_epoch`） |
| `HEAD /events` | 授权检查 | 父桥以 `x-devdesk-domain-bridge` 校验 iframe 租约、项目及代次；成功返回 204 |
| `GET /artifacts/{id}` | 读取 | 读取封存产物正文；需明确 `project_id`（及适用时的 `domain_epoch`），强制校验 SHA-256，不接受宿主机路径 |
| `GET /domain-events` | 读取（SSE） | 订阅领域目录变更。默认 `domain` 带目录和各领域代次。加 `tail=true` 时，同一连接发送全局失效尾流及仅含 `epoch` 的 `domain` 通知 |
| `GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` | 读取 | 提供经授权的同源领域资源，校验会话与目标领域版本 |
| `GET /domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}` | 读取 | 校验资产令牌与当前领域页面绑定，返回带独立 CSP 的 iframe 引导文档 |
| `GET /sandbox-assets/{asset_token}/{*path}` | 读取 | 提供令牌允许的领域及共享静态资源，支持隔离 iframe 的不透明源 |

使用 `--web-dir` 启动时，其余路径由静态文件服务处理。

### SSE 事件流与连接配额

- 订阅方式。工作台通过 `GET /domain-events?tail=true` 跟踪领域变更及全局配置失效，通过 `GET /events?tail=true&configuration=true&project_id=ID&domain_epoch=EPOCH` 订阅目标领域项目。在同一项目和代次重连可用 `Last-Event-ID` 或 `cursor` 续接。`stream.ready` 带当前游标，窗口之外收到 `stream.reset` 后重新读取权威视图。
- 首屏游标对齐。`query.workspace`、`query.ui_bootstrap`、`query.execution_workspace` 与 `query.domain.entities` 均返回与数据同事务快照的 `event_cursor`，前端据此判定初次 `stream.ready` 是否已被当前读覆盖（并行首屏可取较小游标比对）。
- HTTP/1 四连接预算。同一浏览器连接池的两个入口共用 4 槽。Web Core 提供 `browser_pool` 作为传输提示，缺少提示的旧客户端共用回退池。Host 根据收到的请求协议判定 HTTP/1，经 HTTP/2 代理转成 HTTP/1 的请求仍按 HTTP/1 保护。
- 认证与进程配额。每个有效会话最多 384 条事件流，所有会话共用进程的 512 条额度。目录和项目流均计入预算，旧式精确重放另有 16 槽。超配时浏览器收到 `stream-deferred` 后重连，协议客户端收到 HTTP 429 和 `Retry-After`。会话撤销或到期时关闭流，单条流最长 15 分钟。重连使用同一作用域的游标，关闭响应释放配额。见 [事件流准入](../../../crates/host/src/transport/event_admission.rs)。
- 旧式精确回放。`GET /events` 省略 `tail` 仍从当前持久化历史按顺序读，继续支持 `Last-Event-ID`，包括有界尾窗之外的记录。读取共用按作用域的回放页及变更唤醒。长连接若超配或到期由客户端持最后处理的游标重连。
- 内存缓冲上限。进程总缓冲 16 MiB，单作用域缓冲 1 MiB 或 512 条，单条事件 64 KiB。
- 配置变更通知。`configuration.changed` 不带持久化事件 ID，不推进工程事件游标；Host 以 200 ms 间隔共享采样配置版本，仅版本实际变化时广播（含当前作用域 `project` 版本及各已打开项目的 `source_epochs`）。普通尾流事件仅作为失效提示，不等同于命令已提交。

### 领域包接口

客户端从 `GET /capabilities` 读取 Host 能力目录（`package_format: 2`、`domain_protocol: 3`），已认证客户端通过 `query.domain.active` 获取已启用领域列表 `domains`，以及当前目标领域的 `epoch`、包元数据、贡献目录与源修订。多领域客户端可携带 `domain_id` 选择目标领域。

`domain.*` 与 `query.domain.*` 使用参数名 `epoch`。其他平台 RPC（如 `workflow.step.dispatch`、`query.workspace`、`configuration.*`）以及 `/events`、`/artifacts/{id}` 使用 `domain_epoch`，省略时落入核心工作台作用域。

| 方法 | 职责与关键约束 |
|---|---|
| `domain.review` | 预览待安装 ZIP 的签名、风险、申报权限和审阅摘要。领域管理页在确认安装时附带 `approved_review_digest`，Host 会强制比对，不符返回 `domain_review_mismatch` |
| `domain.install` | 提交 Base64 编码 ZIP `archive`，校验格式 2/协议 3 与依赖协商，包内有签名时验证 Ed25519，返回 ZIP 摘要；同内容幂等重放。`require_trusted_signature: true` 时只接受受信签名。不核对清单里的逐文件 SHA-256 |
| `domain.activate` / `domain.deactivate` / `domain.uninstall` | 提交 `digest`、原 `epoch` 及可选 `force`（默认 `false`）。切换与停用检查在途工作流与待核对仓库操作（已确认取消且仅剩待核对记录允许切换）；删除活动包检查正在执行的工作流；受阻返回含项目名的 `domain_busy`。`force: true` 跳过活动检查但保留全部项目数据与修订 |
| `domain.trust.add` / `domain.trust.list` / `domain.trust.remove` | 维护受信发布者公钥（`key_id`、`publisher`、`public_key`） |
| `query.domain.services` / `query.domain.l1_catalog` / `query.domain.extension_targets` | 依次列出已启用领域的服务与绑定项目、Host 的 L1 扩展目录、调用方以外可扩展的已安装包 |
| `query.domain.service_stats` | 参数 `domain`、`service`、`version`，可选 `window_days`（默认 30）。从请求事件统计该服务在本领域全部项目里的完成、失败、成功率和耗时，按静默与交互分开。耗时为受理到完成，扣除等待答复的时间，等待时间另列。已永久删除的请求不在内。仅操作员可用 |
| `query.domain.installed` | 列出所有已安装领域包的版本、ID、摘要与激活状态。有历史依据时，按摘要返回最近的安装 `installation` 和启用 `activation`。前者记录来源、签名与审阅是否核对，后者记录 epoch、前一摘要、发布来源与兼容依据。旧包缺记录时不可推定已审阅 |
| `query.domain.active` | 返回多领域目录与目标领域的活动包详情、贡献目录与源修订。`source_bodies: false` 时 `sources` 只含 `id`、`type`、`name`、`version`，不含正文（内置软件开发包的正文有数 MB），默认 `true` |
| `query.domain.sandbox` / `domain.sandbox.release` | 供 Web Core 为确定的领域页面申请和释放能力。Host 按当前包与项目作用域核对经桥接的 RPC 和项目 SSE |
| `domain.integration.instantiate` | 按活动包的集成模板建立 Host 接入来源并发布工具，可传入项目作用域 |
| `query.domain.contribution` | 提交 `epoch`、贡献 ID 与 `input`，读取声明了 `projection: true` 的领域公开投影 |
| `query.domain.invoke` | 提交 `epoch`、包内 `handler` 与 `input` 调用沙箱只读处理器；使用 `domain.entities` 内核输入时需附带 `project_id`。业务拒绝返回 `domain_handler_rejected`，worker 异常返回 `domain_worker_failed` |
| `domain.preflight` | 提交 `project_id`、`epoch`、`command_id`、`entity_id`（申请编号）、`service`、`version`、`input` 与可选的 `files`（已封存材料引用）。在任何工作流启动之前检查一次，返回并保存[回执](../../../schemas/preflight-receipt.schema.json)：`passed`、逐项的 `items`，以及列明全部缺项和处理办法的 `message`。缺的是授权时，该项的 `action` 写明要调用的方法（`service.bind` 或 `workflow.delegation.publish`）、服务与版本、可选的承接项目和预期的现有绑定。同一 `command_id` 返回原回执，换一个编号会重新检查。只用于操作里声明了 `domain.preflight` 的服务，不改变环境 |
| `query.domain.preflight` | 按 `project_id`、`epoch`、`entity_id` 读取已保存的回执，没有时为 `null` |
| `domain.project.create` | 提交 `epoch`、`title`、`command_id` 与可选 `connection`（由包 `project_connection` 处理器规范化后原样保存）。声明 `engineering.git/1` 的包会同步登记仓库，设 `reuse_connection: true` 可按领域 ID + 仓库 + 主分支复用已有或曾移除的项目 |
| `domain.project.remove` | 提交 `epoch`、`project_id`、`command_id` 从工作台列表移除项目并保留原目录数据；存在在途工作流或待核对仓库操作时返回 `domain_busy` |
| `query.domain.storage` | 按 `epoch` 读取 `data_parent`、`configured_root`、生效目录 `data_root`、状态、版本及目录内项目清单 |
| `domain.storage.configure` | 提交 `epoch`、`expected_revision` 与绝对父目录 `data_root`（传 `null` 恢复默认父目录）；自动接回归属相符且兼容的项目，跳过已被其他 Host 锁定的项目 |
| `domain.entity.put` / `delete` | 按 `epoch`、`project_id`、`entity_id`（UUID）、`expected_revision` 与 `command_id` 增改删领域实体，按包 `entity_types` Schema 校验；新建用修订 0，支持 `require_unstarted: true` 与 `workflow_inputs`（上限 16 KiB）；删除核对传入关系与工作流归属 |
| `service.history.purge` | 工作台操作员永久清除已结束的根提交和专属数据。需 `domain_id`、`domain_epoch`、`project_id`、`service`、`version`、`request_id`、`expected_revision`。同一确认重复调用幂等。共享文件保留至最后一个引用删除。服务令牌无权调用 |
| `domain.entity.purge` | 操作员确认后永久清理，携带 `project_id`、`command_id` 与 `expected_revision`。按对象清理时传 `epoch`、`entity_id`、`type_ref`、`child_type_ref`、`child_relation`。按执行清理时传 `domain_id`、`domain_epoch`、`root_instance_id`，修订取自主流程。按接入请求清理时传 `domain_id`、`domain_epoch`、`request_id`、`request_service` 和 `request_version`，修订取自服务请求。仅有事项的旧申请改传 `type_ref` 和事项修订，省略服务名与版本。三种目标互斥。活动执行或未结委托返回 `domain_entity_busy`，修订过期返回 `revision_conflict` |
| `query.domain.entity` / `entities` | 按对象 ID 精查或按 `types` 分页（`after` 游标上限 100；或 `filter.window` 按创建倒序窗口分页并返回 `summary` 与 `event_cursor`），支持 `filter.search` 与 `filter.related_to`，每条附带 `workflow.active`、`workflow.last` 与 `waiting_confirmation`/`blocked` 摘要 |
| `workflow.start` / `query.orchestration` | 选择 `agent-auto` 时可按目标发起。首次返回预留根 ID 与 `planning`，主管提交并通过校验后才能读取运行实例。参见[全自动启动](../workflow.md#全自动启动) |
| `domain.workflow.start` / `query.domain.workflow` | 冻结工作配置（可用 `work_configuration_ref` 核对 `view: "start"` 版本）或调用显式 `workflow_ref` 启动领域工作流；结束后在同事务提交交付实体，可从 `domain_submission.entities` 回读 |
| `query.core.git.head` / `diff` | 读取指定宿主本地仓库的 HEAD 或按两个完整 OID 比较差异 |

### JSON-RPC 2.0 规范与版本令牌

```json
{"jsonrpc":"2.0","id":1,"method":"query.workspace","params":{"project_id":"<project-id>"}}
```

- 作用域：项目级请求必须显式携带 `project_id`；缺失返回 `project_required`，未知返回 `not_found`，不会回退到其他项目。
- 写入命令：标准修改命令携带 `command_id`、`target`、`expected_revision`（或更细的 `preconditions`）与 `payload`。资源提交成功后响应保留原 `result`，并在 `meta.commit` 返回 `namespace`、`versions` 与 `cursor`。同 `command_id` + 同参数幂等重放，同 `command_id` 换参数拒绝。客户端不可伪造 `actor` 或已解析的运行绑定。

| 版本/游标令牌 | 语义 | 禁止误用为 |
|---|---|---|
| `expected_revision` / `preconditions` | 本次写入依赖的资源精确版本 | 目录新鲜度或页面刷新时间 |
| `catalog_version` | 配置视图新鲜度版本 | 执行授权或对象写版本 |
| `catalog_generation` | 多库模板重置后的目录世代号 | 单个业务对象版本 |
| `cursor` / `event_cursor` | 特定数据库的事件流位置 | 其他项目库的事件位置 |
| `plan_revision_id` / `control_version` | 工作流计划修订与控制状态版本 | 单纯的归属对象 `revision` |

### 方法族概览

方法注册后，调用仍要满足它的访问类别、作用域和准入前提。

| 业务域 | 主要方法族 | 核心实现入口 |
|---|---|---|
| 查询与读模型 | `query.*`，覆盖工作台、领域、流程、会话、历史和设置 | [workspace](../../../crates/host/src/workspace/mod.rs)、[read_models.rs](../../../crates/core/src/entity/read_models.rs)、[runtime_reads.rs](../../../crates/host/src/workspace/runtime/runtime_reads.rs) |
| 工作流与编排 | `workflow.*`、`orchestration.*`、`manager.*`、`execution.*`、`interaction.*`、`work.*` | [workflow_controls.rs](../../../crates/core/src/workflow/execution/workflow_controls.rs) |
| 领域平台与外部扩展管理 | `domain.*`、`query.domain.*`、`entities.*`、`materials.*`、`extension.external.*` | [domains.rs](../../../crates/host/src/domains/mod.rs) |
| 领域服务与材料 | `service.*`、`material.*`、`package.*` | [services](../../../crates/host/src/services/mod.rs)、[materials.rs](../../../crates/host/src/transport/materials.rs)、[release.rs](../../../crates/host/src/domains/release.rs) |
| 配置源与目录 | `configuration.*`、`agent.*`、`tool.*`、`skill.*`、`standard.*`、`role.*`、`spec.*`、`capability.*`、`delivery_type.*`、`harness.*`、`model.*`、`model_catalog.*`、`model_provider.*`、`sandbox.*`、`models.*`、`snapshot.*`、`document.*` | [governance.rs](../../../crates/host/src/workspace/records/governance.rs)、[model_providers.rs](../../../crates/host/src/workspace/configuration/model_providers.rs) |
| 运行时、权限与凭据 | `runtime.*`、`permission.*`、`credentials.*`、`codex.*`、`settings.*` | [runtime_setup.rs](../../../crates/host/src/workspace/runtime/runtime_setup.rs)、[permission_resources.rs](../../../crates/host/src/workspace/configuration/permission_resources.rs) |
| 会话、提案与经验 | `proposal.*`、`session.*`、`conversation.*`、`experience.*`、`context.*` | [session_commands.rs](../../../crates/core/src/session/session_commands.rs)、[governance.rs](../../../crates/host/src/workspace/records/governance.rs) |
| 通用外部接入与项目 | `integration.*`、`project.*` | [integrations.rs](../../../crates/host/src/workspace/integrations/integrations.rs)、[projects.rs](../../../crates/host/src/workspace/projects.rs) |
| L1 工程操作 | `git.*`、`workspace.*`、`github.*`、`repository.*`、`tests.*`、工程专属查询与交付重发 | [工程 RPC 清单](../../../crates/engineering/src/rpc_contracts.json)、[工程适配器](../../crates/devdesk-engineering-adapters/overview.md) |

### 工作流协作

#### 同一工作内的多角色调度

`workflow.segment.dispatch` 可以将不同子图的调度分别交给两个或多个独立 Agent。L0 保留实际派发、依赖和验收检查，SQLite 在提交时复核节点租约、控制版本及期限。普通分段委托沿用原合同。此入口只安排已冻结的自动步骤，不能代签人工决定或改变项目默认流程。

1. 操作员先用 `agent.channel.configure` 为两个不同的同项目只读讨论实例授权，开启 `budget.allow_delegation`。原授权人向 `workflow.segment.dispatch` 提交 `project_id`、流程实例 `target`、原 `expected_revision` 和 `command_id`。在 `payload` 内指定 `plan_revision_id`、`control_version`、`reason`、`steps`，另加 `planner`。其中 `session_id` 是可发起本次邀请的会话，`expires_at` 是有效期截止的 Unix 毫秒时间，不能超过通信期限，`max_operations` 限定 1 到 64 个派发或接纳操作。响应包含分段 `id` 和 `invitation`。节点已被其他调度者占用时需重新核对。
2. 获授权的发起 Agent 用 `agent.message` 发送 `delegate`，正文为返回的 `invitation` 对象的 JSON 文本。接收方可以拒绝，或以 `accept` 接单，再在实际获准的工作轮次以 `result` 提交子计划。正文示例为 `{"revision":1,"order":["second","first"],"reason":"先核对较新的原件"}`。每次再次邀请后修订号递增一，`order` 仅能排列分到的所有步骤。调度时优先处理就绪且优先级较高的步骤，不能增加等待、跨图改写或放宽权限。消息答复与执行产物各有独立回执，平台只据后者接纳工作。普通问答沿用原通信路径。
3. 用 `query.workflow_record` 传项目、`owner_id` 和分段 `record_id` 读取 `record.revision`、`data.status`、已消费的 `operations` 和 `data.scope`。可按 `epoch`、`cursor`、`versions` 中的消息与轮次标识追溯安排，按 `actions` 中的执行和命令标识核对实际派发、接纳及汇合。通信原文只通过原始授权渠道查看。
4. 单侧离线、撤权或超额后先核对原执行、待处理邀请和写者状态。操作员以原节点全集再发分段命令，`handoff` 传原 `id`、`revision`、`epoch`。不带 `planner` 表示收回该子图，附带新授权则分配后继，保留原已消费操作数。活动写者或未核实结果阻断交接。更换受托节点先收回对应租约，再通过 `workflow.change.preview`、`workflow.change.apply`。其他子图的稳定节点、执行和合同均不变时仍可继续。全局暂停和取消仍服从原工作控制规则。

#### 查询与会话要点

- `query.orchestration` 用 `view` 取 `current`、`history` 或 `decision`，分开待处理与历史决定。`query.workflow_driver` 的 `view: "actions"` 按 `steps` 精确核对待处理步骤。`query.workflow_instance` 的 `view: "reason"` 补全被截断的调度与核对原因。
- `query.workflow_executions` 支持 `owners`、`without_facts`、`directory` 和 `include_default: true`，`query.workflow_materials` 也支持 `include_default: true`。
- `query.session` 支持独立 `cursor`、`action_cursor`、`reply_cursor`、`events_turn_id`（按轮次过滤）、`compact_completed_events: true`（合并已完成轮次的增量文本）并返回 `delivery_receipts` 与 `active_turn`；`session.open` 通过 `continue_from` 续接原会话或指定 `turn_id` + `turn_revision` 开启独立讨论；`session.delete` 与 `conversation.delete_turn` 清理讨论视图而保留底层审计。
- `query.agent_experience` / `query.role_experience` 支持 `offset`/`limit`、`summary_only` 与 `work_name_relation`；`experience.delete`（以 `snapshot_id` 为 `target`、`expected_revision: 0`）与 `experience.restore` 控制目录可见性。
- `orchestration.input.attribute` 允许用户为历史上缺失来源的经理输入补录有证据的 `message_source`，用 `supersedes` 订正。

业务规则的读取与确认：

1. `query.discussion_rules` 传会话 `id` 和唯一范围（`scope=global` 或 `project_id`），只读取该范围的分析师讨论中最新完成的人工输入及对应答复。若有更新的轮次在途，先等它结束。
2. 返回 `basis`、`digest`、`revision`、`confirmation`，来源可查到原轮次和输入摘要。`changes` 与同会话最近可见的确认版比较，附其 `digest`。`draft_changes` 只与紧邻的可读未确认稿比较。两者都返回 `turn_id`、变更的 `rule_ids` 以及 `goal`、`questions` 两个变更标记，没有可用基准时为 `null`。差异只用于展示，不参与签署摘要。
3. `conversation.confirm_rules` 传相同范围、唯一 `command_id`、会话 `target`、`expected_revision` 及只含 `digest` 的 `payload`。Host 重新编译，核实签署身份、未撤回的材料和当前版本，再按轮次保存确认和审计。业务确认不签署工作流决策。

### 工作流改进

项目操作员用 `workflow.improvement.configure` 按策略配置确切的工作流、Agent、允许的参数变更和独立验收规则，用 `query.workflow_improvement` 查询。`platform` 策略另外固定允许创建的领域对象类型、正式交付 Workflow 和安装包摘要，立项后按领域绑定启动交付。背景见[观察到的问题](../../crates/devdesk-core/improvement-findings.md)和[项目改进试点](../../plans/architecture-quality-governance/P5A.md#devdesk-产品闭环试点)。

#### 改进查询的视图

`query.workflow_improvement` 必传 `project_id`。分页统一用返回的 `next_after` 作下一次的 `after`，例外在表中注明。

| `view` | 参数与返回 |
|---|---|
| 省略 | 传 `policy_id`（缺省 `default`）读策略，传 `id` 读请求及其提案、验证、采用和后继回执。两者不能同时传 |
| `policies` | 按策略名分页，每页最多 100 项 |
| `match` | 传 `trigger` 预演失败或讨论会命中哪条策略，不写入请求，不计入完成次数。转交预演的 `trigger` 用 `source=handoff`、`asset`、`role_ref`，周期预演用 `source=periodic`、`workflow_ref`、`step`、`agent_ref` |
| `decisions` | 并列冲突的原始证据和候选理由 |
| `sources`、`source` | 用请求 `id` 反查根因的来源链（每页最多 16 项），用来源 `id` 读原件 |
| `team` | 团队队列，每页至多 16 项。活动请求在前，随后是阻塞和已结束的请求。`exclude_diagnoses=true` 隐藏已有执行记录的内置诊断 |
| `executions`、`execution` | 按根实例列出系统改进，可按 `finding_id`、`origin_root_id`、`improvement_kind`、`result_status` 筛选，每页最多 25 项，续页把 `next_offset` 作 `offset` 并带同页 `snapshot`，快照失效后回首页。`execution` 传 `root_instance_id` 读取步骤 |
| `work_counts` | 执行次数 `executions`、待人工 `waiting`、修复中 `repairing`、已关闭 `closed` |
| `findings`、`finding` | 用 `status` 选择 `observing`（默认）、`diagnosing`、`classified`、`undiagnosed`、`repairing`、`watching`、`closed`、`counting`、`ignored`，或按处理方选 `human`、`agent`、`in_progress`。返回 `items`、`next_after` 和 `observing`。`finding` 传 `id` 返回一个问题、证据编号和诊断会收到的 `bundle`。需要修复的平台类和流程类问题另有 `repair`，智能体类另有 `lesson` 草稿 |
| `replay` | 传问题编号或步骤执行编号，返回只含这一步的流程和冻结输入。不能重放时给出 `reason` |
| `lessons` | 本项目的经验教训和用后结果 |
| `experience` | 按 `id` 读取：省略或为当前项目时返回共享与自动化偏好、可用的诊断修订 `diagnosis.agents` 和生效值 `agent_ref`，为经验快照时返回观察内容，为改进请求时返回发布状态。接收来的方法返回 `status: imported` 和 `source_status` |
| `methods` | 传业务 Agent 修订，返回可接收的通用方法摘要和适用条件 |
| `coverage` | 按已保存 Standard 的全部有效入口返回 `root_workflow_refs`，每个岗位产物带实际 `workflow_ref` 和 `delivery_ref`。另有岗位、有效 Model 与 Harness、覆盖状态、方法、可选的步骤产物和评审人目录。用于配置前选取修订，保存和采用时仍会重新校验 |
| `source_projects` | 平台类和流程类问题各由哪个项目修复，含仓库、项目，或找不到的原因。仅操作员可读 |
| `receiver` | 由项目已选工作流、平台改进 Agent 和领域包改进流程推导出的接收策略 `finding-repairs`，未就绪时给出 `reason`。推导结果由操作员保存后才算授权 |
| `adoption_preview`、`rollback_preview` | 见[项目采用与回退](#项目采用与回退) |

`executions` 中的工作流 `status`、当次结果 `result_status`、当前问题 `finding_status` 是三个独立的值。用返回的 `improvement_request_id` 作 `id` 单独读取当次回执。

`team` 只给出角色、资产、执行与使用引用、用量及配对汇总，翻页期间状态可能改变，核对时以请求详情及其修订为准。原问题失败次数、重试或返工次数、首步等待和总耗时按相同任务与冻结环境的全部重复累计。未知用量和未按币种计价的成本保留为空。评价合格且已独立评审、采用、实际使用、签收并未回退的结果标记 `comparison.eligible_for_followup`。

#### 策略匹配与触发

- 策略在项目内用稳定的 `policy_id` 标识，缺省为 `default`，另可配置 127 条命名策略。保存后返回的 `revision` 是下次配置的预期修订。
- 匹配按资产修订分组，先比 `matching.scope`（具体资产、具体角色、团队默认），再比 `priority`。最高位唯一时才派发，并列时存入 `view=decisions`。之后修改策略不会重新授权已处理的事件。
- 执行失败按原执行与失败来源去重，讨论按轮次和已核实的快照集合去重，都绑定项目和资产修订。提案、试验、验证、反馈自身的失败不会重复触发，采用后真实使用中的失败可以成为新来源。
- 相同原因的独立事件在当前授权修订内汇集，达到 `threshold` 且冷却期 `cooldown_ms` 已过才新建请求，活动请求只追加证据。
- 请求保留登记时的 `policy`、`granted_policy_revision` 和验收用例摘要，后续每次派发都核对授权修订。自动采用会原子更新策略和该请求的 `policy_revision`。操作员另行修订或停用策略后，旧请求以 `policy_changed` 停止。授权到 `expires_at`（Unix 毫秒）后停止新匹配，活动请求以 `policy_expired` 停止。
- 普通讨论的 `conversation.send` 可传 `payload.workflow_improvement: true` 与 `experience_refs`，返回本轮的 `workflow_improvement_sources` 和 `workflow_improvement_ids`，有请求时保留首个 `workflow_improvement_id`。显式转交主管或平台时另传 `improvement_handoff`，接收策略须允许相应转交。正式提交从会话解析源岗位。

按请求 ID 查询时，`data.lifecycle` 由[改进状态表](../../../crates/domain/src/workflow/improvement.rs)生成，页面可读取 `handler`、`can_advance`、`can_cancel`、`can_write` 和 `observed_execution_id`。实际执行仍要通过 Host 授权及版本校验。`awaiting_delivery_recovery` 等待同一交付实例恢复，`notifying` 等待反馈签收人（触发时冻结的项目主管，没有时为提案 Agent），两者都阻止封包。只有 `finished` 和最终停止的 `blocked` 可归档，归档后仍用同一请求 ID 查询。程序按 `reason_code` 判断原因，`reason` 只用于展示。

#### 个人工作方法

业务 Agent 的源定义省略 `data.rsi` 或设为 `{"mode":"inherit"}` 即继承内核协议，`disabled` 关闭。`custom` 必须在信封根引用同岗、具备 Skill 改进声明的 `rsi_agent_ref`。`data.rsi.runtime` 默认为 `self`，设为 `delegate` 时使用受托人的运行组合。项目授权和独立评审另行配置。

- 配置时 `proposer_ref` 为目标业务 Agent，`skill.personal.method_id` 指定一条方法，首次 `skill.skill_ref="@new"`。个人提案、签收和 `evaluation.review_workflow_ref="@kernel"` 的评审由内核生成。`skill.evaluation_workflow_ref="@baseline"` 可沿用满足只读岗位试跑要求的业务流程，`evaluation_step` 和 `evaluation_port` 必须对应目标岗位。独立评审人和配对用例在提案前指定，评审及试验禁用历史上下文协议。
- `auto_reflect` 允许匹配的失败触发反思。可选 `periodic_tasks` 为 1 至 1000 个已完成的岗位任务，留空关闭周期反思。
- `auto_adopt` 允许在本地独立验收通过后自动采用。未授权时请求停在 `awaiting_decision`，先读 `view=adoption_preview`，再由项目操作员以 `workflow.improvement.decide` 提交请求 ID、当前请求修订、`payload.decision`（`accept` 或 `reject`）和 `payload.preview_digest`。
- `query.session` 在已确认派发的轮次上返回 `turns[].general_experience`，每条只含 `read_only`、内核生成的 `summary` 和 `rsi_reference`（`observation`、`revision`、`digest`），没有参考时省略。撤回不改历史回执。会话用过通用参考后，新轮次以新的供应商线程开始，原始 Session 身份不变，核对用量和工具调用时使用本轮打开回执中的实际线程。

#### 经验偏好与共享

`workflow.improvement.experience` 需要项目操作员，参数为 `project_id`、`command_id`、`target`、`expected_revision` 和 `payload`。`payload` 随 `target` 而定：

| `target` | `payload` |
|---|---|
| 当前项目 | `preferences`：`provide`、`receive`、`blocked` 和两项自动化默认值，另有 `observe`（观察本项目的运行记录）和 `diagnose`（用只读诊断处理规则定不了的问题）。后两项在新项目默认开启，缺省为关闭 |
| 本人经验快照 | `agent_ref`、`observations`、`reason`。空列表表示本项目专用，`withdraw=true` 撤回 |
| 问题编号 | `finding`：`{"action":"judge","category","disposition","reason"}` 由操作员判断，`diagnose` 重新诊断，`hand_over`、`deployed`、`close` 记录转交、上线和结束观察，`return` 把修复请求已停止的问题退回待处理，再次转交算新的一轮，`deployed` 也用于没有转交、直接在源码修好的问题，`learn` 保存经人改写的经验教训 |
| 接收策略编号 | `repair`（`issue` 与 `digest`），产生一条改进请求 |
| 经验教训编号 | `lesson`：`activate`、`suspend` 或 `retire` |
| 已完成的请求 | `publication`（`publish`、`withdraw`、`revoke`）和 `candidate_digest`，正式共享方法 |

- 当前修订用 `view=experience` 与相同 `id` 读取，首次为 0。历史项目缺少授权时不提供也不接收。
- 保存 `preferences.diagnosis_agent_ref` 时移除旧的 `diagnosis_runtime`。显式传 `null` 且省略旧组合恢复平台默认，省略该字段保留原有绑定。其他偏好按读取值一并提交并带原修订。
- 只有独立评审返回 `portable=true`、来源方实际使用过的通用正文及适用条件，才能由操作员另行发布。经验参考不具备方法发布权。
- 接收方指定 `skill.personal.import_digest` 并关闭自动采用，在本地证据触发后重新试验并批准。撤回停止新接收，普通撤回后已采用的修订仍能使用。风险撤销还阻止新装载，来源已风险撤销或无法核实时 `source_status` 为 `unavailable`。本地基于该版本继续修订会继承来源限制。

#### 基于实证的责任路由

项目操作员可在命名改进策略中使用 `diagnosis`。按 `baseline_ref` 及可选的 `matching.failure_kind` 匹配一类错误，也可从授权经验讨论发起。省略 `failure_step`、`failure_code` 和 `feedback_workflow_ref`。诊断不能预选候选、编辑字段或验收集，`lifecycle.can_write` 为假。正常的改进策略继续按确切步骤和错误码登记。

- `proposer_ref` 和 `proposal_workflow_ref` 指定首位读者和流程，`diagnosis.delegates` 是最多八组接收 Agent 修订到流程修订的映射。每位读者都须具备受委托的改进能力，角色不能重复。流程只有一个只读 `diagnose` 步骤，接收 `request`，交付 `report`。项目繁忙时沿用原有项目工作占用规则。`max_attempts` 包含首轮，最多三轮。每轮通过原有启动、计量、会话和产物见证。
- `query.workflow_improvement` 的 `data.origin` 是原失败或经验来源。失败事实包含执行、冻结输入和运行环境摘要、能力与观察引用。已证实重试完成时返回 `recovered` 及原执行、新执行和产物。外部结果未核对时先转 `reconcile`，已记录的执行预检缺口转 `preflight`。若原项目、执行和 Agent 完全匹配且会话尚未建立，预检可指出配置负责人，仍以 `requires_reconciliation` 保留核对要求。工具预检同时核对原项目、流程、步骤执行、工具修订、操作名与参数摘要。负责人和修复动作须符合该类缺口，不能借用其他步骤的预检。预检快照不能用作当前的执行授权。
- 读者的报告包含 `evidence_digest`、`reason` 和 `action`。按 `action.type` 选择 `transfer`（附 `agent_ref`）、`method`、`handoff`、`capability`（附 `operation` 和 `reproduction`）、`clarify` 或 `unknown`。拒绝越权、循环和超限转交。请求保留 `rounds` 和最终的 `diagnosis`，升级记录只登记一次。已登记的能力仍要核对实际调用，目录中没有该操作时转平台复核。角色方法、流程与平台的正式修订仍各自需要操作授权和独立验收。
- 业务决定使用 `needs_input`，按 `input_kind=business_decision` 提问。`summary` 是包含 `question` 和 2 至 5 个 `options` 的 JSON 文本，逐项写明 `answer` 和 `impact`。通过原有 `workflow.decision.request` 和 `workflow.decision.resolve` 批准精确的 `workflow.step.input` 参数，再原样附上 `decision_ref` 继续同一执行。未签署、变更选项或以平台材料代替回答均不放行。

#### 当前项目自动立项

`view=receiver` 返回项目接收能力、当前配置和已授权版本。仅操作员保存 `finding-repairs` 时显式设置 `matching.auto_route=true` 才允许后台按诊断立项。需要 `agent-auto` 和匹配的 `selection_ref`，仅接受来源 `finding`。委托的 `route_since` 由 Host 记录，旧策略和过往事项不追溯。相同业务步骤已有精确失败匹配时保留原请求，不绕过匹配门槛。授权也覆盖同一 Host 上其他项目发现、源码在本项目的问题，规则见[问题的发现与修复](../../crates/devdesk-core/improvement-findings.md#修复)。配置失配时可用 `disable_policy` 和原策略修订停用整个接收策略。

#### 平台制品委托

项目操作员可在 `workflow.improvement.configure` 中同时指定 `platform.release`、`verification_cases` 和 `evaluation`。未配置发布时，平台请求仅提供交付和签收。发布委托固定执行器与发布者的不同 Ed25519 公钥、签名基线、配方和数据集摘要、服务端口、正式交付结果中的来源指针和各项测量上限。

保存启用的发布策略时，Host 强制启用切换审批。可用 `evaluation.review_workflow_ref=@kernel` 固化只读独立评审，沿用包的立项和反馈。批准 `workflow.improvement.decide` 必须匹配原请求修订和 `adoption_preview.preview_digest`。拒绝不产生切换意图。已保存的旧委托不自动加入后台服务。

`query.workflow_improvement` 的 `view=release_queue` 按项目分页，传 `after` 续读 `next_after`。只返回启用审批的请求正在等待的操作标识、动作、状态、修订和配方摘要。无样本、凭据或独立恢复请求。读取队列不领取动作。

常驻执行器使用独立项目凭据，角色为 `release_executor`。只允许调用上述队列、`view=release_work` 加请求 ID 及签名回执命令 `workflow.improvement.release`。执行器读取自身授权和能力目录，不能发起审批、改变委托或执行独立恢复单。仅在待执行且绑定人工审批的发布请求上返回本步材料。测量只取输入与用例键，采用和复跑只取原例，不下发预期断言或留出答案。后台服务认证、安装和恢复条件见[执行器说明](../../../scripts/release/platform-release.md)。

授权执行器读取 `query.workflow_improvement` 中的 `data.release.intent`，用项目操作员身份向 `workflow.improvement.release` 提交 `project_id`、`command_id`、`target` 请求 ID 和 `expected_revision`。载荷包含 JSON 文本 `statement` 和 Base64 签名 `signature`。签名消息为 UTF-8 的 `devdesk-release-v1`、换行符和未经改写的原文。原文包括 `project_id`、`request_id`、`operation_id`、`action`、`revision`、`recipe_digest`、`status` 和 `observation`。操作之前提交 `claim`，以新版本提交 `observed`。结果不明时转为 `unknown`，仅接受同一操作核对后的 `reconciled`。提交 `claim` 或 `unknown` 时观测值必须为 null。

请求在 `awaiting_release` 等待，期间不能封包。已有能力可解决的请求保留原因并停止。确有平台缺口时由原提案 Agent 登记工作。交付、签名制品、配对测量、独立评审、采用、原例复跑和签收分别保留在 `delivery_receipt`、`release.candidate`、`evaluation_report`、`independent_review`、`release.adoption`、`use_receipt` 和 `feedback_output`。签收时产生独立的 `restore`，仅交付已封包且历史摘要一致时可用该记录自己的修订和意图发起切回，原请求保持不变。切回回执见 `restore.data.rollback`。

#### 项目采用与回退

`workflow.improvement.configure` 的基线可以是独立 Workflow，也可以是当前项目 Standard 的任一有效根。已保存的覆盖、默认入口、角色与显式运行时绑定共同决定基线。Workflow 候选必须保留稳定节点身份和未获授权的字段。增删步骤或替换执行角色须由策略的 `structure` 另行授权，并经过配对评价与独立评审。替换一个根会同步改写可达的子调用，保留无关覆盖和其他根。原有项目权限保持不变。

若提案 Agent 与基线主管同属一个 Role，Host 在委托中记录项目日常主管。实际工作触发改进时，优先沿用原工作的冻结主管与运行时覆盖。项目经验讨论可向受托提案人或该项目日常岗位发起。请求保留原工作、执行、输入与失败证据，单独展示提案人与反馈签收人。

Skill 策略可用 `skill.agent_ref` 指定与提案者同角色的项目日常 Agent。候选从该岗位派生，只改指定 Skill 的正文，保持模型、Harness、工具、规范和权限。流程明确要求该 Skill 时，同次采用或回退一并更新岗位引用和 Standard 的调用关系。含外部交付或子流程时，用 `skill.evaluation_workflow_ref` 选择独立配对验收流程，保留同一岗位的任务、输入、产物与权限，排除交付操作。无工作区写入的岗位可省略整组 `failure_evidence_step` 和 `failure_evidence_port`，每例须核对该岗位的确切产物。独立流程完成配对并采用后，请求等待下一项正常工作接纳，再按冻结版本和实际接纳决定记录使用回执。

岗位策略的 `skill.evaluation_workflow_ref` 可指定 `@step` 或 `@package`。保存委托时解析成不可变的确切修订。前者仅用于个人方法，要求可完整提升为有类型端口的输入、常量、显式只读权限、无工作区或工具依赖，不能删去条件、完成规则或审批。后者在相同命名空间的当前全局工作流中核对岗位步骤、输入、权限、产物和独立验证器。无匹配或不唯一时拒绝。个人方法在原包的隔离模板上保留岗位要求的 Skill。 `view=coverage` 提供可用的单步隔离和包内验证提示，提示不构成授权。

新登记的 `@step` 或 `@package` 在预演中以 `recheck_original=true` 要求逐次审批。批准后请求在 `using` 内先安排 `recheck_execution_id`。复验用采用后的项目选择和新 Agent，仍在原隔离流程中执行。Host 记录 `recheck_receipt`，核对候选、封存原例、环境、干预和累计预算。通过后才接受新业务的 `use_execution_id`。失败保留已采用与复验失败两项事实，灰度模式按原授权退回。旧委托和单纯指定流程修订不追加复验消费。

启用本地自动立项后，一次失败若命中多个独立修复资产，匹配视图标记 `multiple_repair_assets`，仅记录证据和冲突，禁止并行启动或经手工转交绕开。只读诊断可以并行。未启用时保留原有按资产分别匹配的约定。

工程岗位配对时，验收流程用工具 `engineering-tool-trial-snapshot:1` 的 `trial_owner_id` 指定本项目已注册的任务。每次运行从该任务创建时的提交分叉，保留工作区版本和调用来源，拒绝正式工作副本。测试检查点只允许新增或修改 `tests/.devdesk/<任务 ID>/` 下配方声明的普通文件。业务代码、环境、镜像或运行器改变时不按同一条件比较。独立测试结束后按原清理授权回收干净的试验副本，提交和回执继续可查。中断、存在未封存改动或缺少清理证明时保留现场核对。

- 已认证的项目操作员和审计员可以用 `query.workflow_improvement` 传入 `project_id`、请求 `id` 与 `view`。选择 `adoption_preview` 查验收完成后的冻结预演，选择 `rollback_preview` 按当前配置重新计算回退影响。预演返回 `selection_id`、`policy_id`、`policy_revision`、`preview_digest`、`from_ref`、`to_ref`、`entry_before`、`entry_after`、`roots_before`、`roots_after`、闭包差异、运行绑定与权限差异。
- 自动采用先写入 `data.adoption_preview`。`evaluation_digest` 绑定候选执行数组，`approval_digest` 绑定独立评审回执及其来源。评审中的 `evidence_digest` 同时覆盖基线、候选、任务与配对报告。配置、授权和预演复核一致后，在同一事务中提交新选择、策略基线、项目采用凭证和 `data.adoption`。提交前中断可以从预演继续。新启动工作读取最近保存的选择，工作级显式覆盖和在途计划分别保持原有优先级与冻结版本。
- `adoption_mode` 默认为 `auto`，评价合格后直接采用。`human` 与 `require_human_decision=true` 等效，对 Workflow 和 Skill 都先停在 `awaiting_decision`，平台制品切换另按发布委托审批。`canary` 自动采用后由 Host 复跑原例，断言未通过时自动回退到之前的选择，并在同一次提交中记录 `adopted_use_failed` 与使用回执，随后照常反馈给责任 Agent。等待正常工作接纳的采用只登记使用回执，不触发自动回退。
- 已认证项目操作员用 `workflow.improvement.rollback` 提交 `project_id`、新 `command_id`、`target` 为原请求 ID、`expected_revision` 为回退预演的 `policy_revision`，并在 `payload.preview_digest` 传入本次回退摘要。项目变化后须重新预演。原采用回执绑定请求与策略 ID。只复核该策略的当前委托和修订。策略撤销或到期、目标被其他版本替换或重复回退均拒绝。原命令同一主体可重放，回执中的 `selection_id` 指向回退后的新项目选择。
- 按请求 ID 查询仍可读取原始 `data.adoption`、`data.use_receipt` 和反馈。回退后顶层另有 `rollback`，记录操作员、之前与之后的选择、原采用版本和摘要。工作包可归档原请求，项目采用凭证随项目保留。

#### 配对评价与独立评审

Workflow 和 Skill 策略的 `evaluation` 固定独立评审 Agent 修订 `reviewer_ref`、只读评审流程 `review_workflow_ref`、每侧重复数 `repetitions`（3 至 12）、整组被测运行的 `max_tokens` 与 `max_elapsed_ms`。若有费用硬上限，另填 `cost_limit.currency` 和 `cost_limit.max_micros`。未登记费用上限的试验不出具费用达标结论。缺有效用量、已登记上限但缺价格或币种不符，都阻止采用。未设置 `evaluation` 的小样本策略只供试跑，不能自动采用。

`verification_cases` 需 5 至 16 项，各有独立的 key、输入和断言。第一项 `class=original` 且 `baseline_passes=false`，另含至少两个 `holdout` 及两个 `retained`，既有例需 `baseline_passes=true`。Host 在首次试跑各项输入时登记项目内摘要，在配置、提案与实际派发时核对留出任务。再次使用已经暴露的任务应转为回归，并补入新的留出任务。提案工作流只收到原问题的证据和委托范围。

每项任务的基线与候选交替先跑。请求的 `baseline_verification` 和 `verification` 按各侧轮次保留原执行与计量摘要，`evaluation_report` 按任务给出成功数、样本数和 95% Wilson 区间。基线须在至少三分之二的原例运行中复现，既有例及候选全部通过。重复运行只解释本次准入。基线稳定通过、混合样本无法归因、环境变化、证据不全、预算超限或评审拒绝均不能采用。

评审流程可含一个或多个步骤，全部由评审岗位的 Agent 执行，不得声明可写路径或工具引用。流程从输入 `feedback` 接收原请求、候选、样本与报告，最后一步 `review` 将 `request_id`、`candidate_digest`、`evidence_digest`、布尔值 `approve` 和非空 `reason` 写入 `receipt`。Host 核对真实会话、角色、模型族、只读运行权限、签署摘要和原操作员委托，保留 `independent_review`。仅切换 Harness 或给同一模型换名不构成独立评审。

### 项目运行与计量

#### 项目运行与待办

L0 的 `query.project_workflow_summary` 在 `view=operations` 时只读请求的 `project_id`。`view=operations` 与 `view=execution` 均支持传 `work_kind=business` 或 `improvement` 在分页前过滤，省略则保留全部类别。精确根查询忽略分类筛选。按根工作降序返回 `tasks`、`observed_at`、项目事件 `snapshot` 与 `next_offset`，每页最多 25 项。续页同时送回 `offset` 和原 `snapshot`，版本冲突请重读首屏。单个工作按 `root_instance_id` 取详情。列表每类最多显示 12 行，详情每类最多 256 行，`truncated` 明示未完整读取的集合。调用方不得把受限结果作完整覆盖证明。审批人员只读其可处理的待办，最终决定仍需提交时复核资格和版本。

- 每根返回实际驱动、活动计划、调度者、当前执行及其版本、决定与告警。详情增加计划差异、历史操作、按区间并集计算的等待毫秒和按原轮次归集的 `usage`。费用分页通过 `usage.next_cursor` 传入 `cursor`。只有完成且存在同版完成回执的工作才有 `delivery_ms`，代表工作流验收耗时。外部生效和业务可用时间须从实际业务方另行核验。
- `queue_stalled` 表示队列在无已知进行中步骤、未决人工或核对的条件下，至少 10 分钟没有进展。另有 `deadline_elapsed`、`lease_expired`、`effect_unknown` 和 `cost_incomplete`。提示本身不授权任何变更。预算约束仍由调度准入与改进委托执行。
- 用 `python3 tests/live/project_operations.py URL PROJECT ROOT [ROOT ...]` 逐轮对账，结果存放于受控目录。预估价按真实计费增量重新舍入，缺价显示已知下界。使用 `--previous 上一次输出` 生成去重后的告警开启与解除记录。工具只读，不能用试验输出代替签署或真实账单。

#### 项目模型用量与计价

项目内的 `query.sessions` 和 `query.session` 接受 `view="usage"` 与 `project_id`，后者还需会话 `id`。可按 `root_instance_id`、`step_execution_id`、`improvement_request_id`、`role_ref`、`agent` 和 `agent_instance_id` 交叉筛选。失败、取消、未完成和未上报轮次均保留。

- 使用 `limit` 按 Turn 分页。首屏省略 `cursor`，续页保留原筛选并原样传回上一页的 `next_cursor`，直到返回 null。用量查询拒绝非零 `offset`。游标固定首次读取的 Turn 边界，新建轮次在新一轮查询中可见。如果原有轮次的状态、计量、归属变化，或更换筛选条件，返回 `usage_snapshot_changed`，此时舍弃已读取的页并从头核对。
- `scope_totals` 汇总全部匹配轮次，`page_totals` 只汇总本页。两者均含轮次数、已验证调用数、原始计数的已知部分、分币种已知金额和缺测轮次。可逐页累加 `page_totals` 与一次 `scope_totals` 对账。每轮列出全部 `improvement_request_ids`。讨论触发的多个请求按本轮已封存的反馈回执关联，同一次调用在每个关联请求下均可查，项目范围只计一次。按项目统计时直接使用无筛选的 `scope_totals`。
- 选中范围非空且每轮均可计价时，`complete` 为真，`cost_micros_by_currency` 是全范围按冻结规则计算的金额，其他情况返回 null。缺乏可核实的逐次账单时 `actual_bill` 始终为 null。内置 Model 未预置费率。断连前已落库的原生计数按调用保留，缺少可确认终态的轮次仍计入缺测，未上报值不补零。
- Codex 的 `thread/tokenUsage/updated` 按线程累计量核对逐次 `last`。Pi 的 `message_end` 按供应商和原生 `responseId` 跨会话去重，先在整个项目按接收时间和事件 ID 确认首次记录，再筛选会话、角色和请求。重复归属标记为 `duplicate_provider_response`，原生独立的缓存读写并入总输入。缺调用标识、累计断档或计数矛盾时保留缺测。DSH 按 `assistant/message` 的消息 ID 跨会话去重，使用消息级 `usage`，将独立的缓存读写计入总输入，核对总数，忽略同一消息流内的重复片段。标识缺失或计量矛盾按缺测处理。OpenCode 取 ACP 终态结果的 `usage`，每轮计一次。Zcode 读取受管会话的原生 `model_io` 日志，按 `requestId` 逐次计量。两者结果缺失或计数矛盾时按缺测处理。Mcode 尚无计量通道。等待、工具和其余供应商观测时长使用同一 Host 时钟，时段缺失时为 null，模型纯推理时长未知。
- 由项目配置维护者在 Model 修订中提供 `pricing`，填写 `revision`、三位大写 `currency`、`rule="micros_per_million_half_up_v1"` 和按输入量升序的 `tiers`。单次总输入落入第一个包含它的 `through_input_tokens` 上限，末档不限。各档的 `input`、`cached_input`、`cache_write_input`、`output` 均以每百万 token 对应的百万分之一币种单位计。普通输入扣除缓存读写，推理已含在输出内。各项乘积相加后除以一百万，单次四舍五入。缺缓存写入价且有实际写入时，金额保持未知。改价发布新修订，历史按会话绑定的原修订复算。

### 生命周期与并发设置默认值

- Host 生命周期：`/capabilities.lifecycle` 暴露 `instance_id`、`revision` 与 `status`；`/setup` 与 `/shutdown` 必须校验该实例身份，防止旧页面误停新重启的 Host。生命周期操作进行中返回 `operation_in_progress`，可用原命令核对结果。
- 并发配额（`query.settings`、`settings.update`）：按设置项分别校验 `preconditions` 版本。
  - `global_concurrency`：默认 32，范围 1 到 32，控制 Host 全局并发执行上限。
  - `default_project_concurrency`：默认 8，范围 1 到 32，在创建新项目时写入项目并发额度（既有项目保持各自已保存额度）。
- GitHub 与仓库核对：`github.auth_status` 支持 `verify: false` 复用短时校验缓存；`github.configure_auth` 按版本验证并保存 Token；`repository.refresh` 支持空 `payload` 自动读取远端主线精确提交；`repository.reconcile` 在克隆未启动时可沿用原身份重试接入。

### 错误码与诊断

JSON-RPC 标准错误码为 `-32600`（无效请求）、`-32601`（方法不存在）、`-32602`（无效参数）与 `-32000`（应用层错误），具体业务错误码位于 `error.data.code`：

| `error.data.code` | 含义与客户端处置建议 |
|---|---|
| `invalid_params` / `precondition_required` / `project_required` | 补齐缺失参数、作用域或前置资源版本 |
| `revision_conflict` | 保留用户草稿，重新拉取最新资源并对比后再提交 |
| `blocked` / `configuration_required` / `domain_busy` / `domain_entity_busy` | 展示具体阻塞原因或 `error.data.blocker`，等待或处理阻塞项 |
| `needs_reconciliation` | 禁止盲目重发，先执行核对确认真实外部状态 |
| `dataset_locked` | 检查同数据集是否已有另一 Host 实例正在运行 |
| `domain_handler_rejected` / `domain_worker_failed` | 区分领域处理器业务拒绝（带 `data.context` 错误码）与沙箱运行故障 |
| `domain_protocol_unsupported` / `handler_unsupported` / `extension_unavailable` / `rpc_unsupported` | 领域包安装能力协商失败，按提示升级 Host、补齐扩展声明或更换兼容包 |
| `storage` / `provider_failure` | 保留 `X-DevDesk-Request-Id` 与关联执行 ID，排查存储或外部服务故障 |

Host 在响应头提供 `Server-Timing` 与 `X-DevDesk-Request-Id` 辅助定位。生命周期协议 Schema 见 [`host-lifecycle.schema.json`](../../../schemas/host-lifecycle.schema.json)。

## 集群 Control

Control 监听 `127.0.0.1`，端口由 `--port` 指定，配置来自 `DEVDESK_CLUSTER_CONFIG` 指向的 `0600` 文件。它不使用 Cookie、会话和 Origin 校验，也没有工作台、项目管理、配置和工作流接口。部署、发布和事务的操作步骤见[运行时手册](../../runtime/README.md)，设计见[运行时架构](../domain-service-runtime.md)，本节只列契约。

### Control 的 HTTP 路由

| 方法与路径 | 凭据 | 作用 |
|---|---|---|
| `GET /live` | 无 | 进程存活，恒为 200 |
| `GET /health` | 无 | 能写当前世代的主库时为 200，没有响应体。否则 503，正文为 `status`（`waiting`、`refused`、`stopping`）、`reason` 和可选的 `since`。超时 1.4 秒，每个服务最多 16 个并发探测 |
| `GET /ready` | 无 | 本进程至少有一个服务可用时为 200，否则 503。正文包含 `services` 和 `available` 两个数量；若有服务因配置与现行规则不一致而停用，另返回 `differs` 列出服务与冲突字段 |
| `GET /cluster.html`、`GET /assets/{file}` | 无 | [集群管理页](../../web/core-workbench.md#集群管理页)的静态文件，未配置 `web_root` 时为 404 |
| `POST /rpc` | 按方法 | JSON-RPC 2.0，见[方法与角色](#control-的-rpc-方法与角色) |
| `POST /release` | `admin`，或 `evidence_reader` 只读证据 | 受管发布，见[发布操作](#发布操作) |
| `POST /transactions/{request}` | 按命令 | 事务命令，见[事务命令](#事务命令) |
| `GET /transactions/openapi.json` | 任一有效令牌 | 事务端点的 OpenAPI 3.1。未配置 `transaction_only` 或 `transaction_targets` 时拒绝 |
| `POST /service/chunk` | `requester` | 续传一块，查询参数为 `project_id`、`service`、`version`、`upload_id`、`offset`、`sha256`。除最后一块外必须是 1 MiB |
| `GET /service/file` | `requester` | 下载自己请求的 `final` 文件，须带 `request_id`、`file_id`、`revision` |
| `GET /service/events` | 能读该请求的角色 | 单个请求的 SSE，用 `Last-Event-ID` 或 `cursor` 续接。每个租户在一个进程中最多 64 条，可用 `subscriptions` 调整，超出返回 429 |
| `GET /service/feed` | `requester`、`admin`、`approver`、`reviewer`、`agent` | 长轮询。`requester` 只见自己的请求，`admin` 见全部。`approver`、`reviewer` 与 `agent` 只得到前进的游标，不含事件正文，用于获知应重新拉取待办或可领取轮次。每次最多返回一条，`wait` 大于 30 会被拒绝，并发上限与事件流相同且分别计数。清理过历史时，游标为 0 的响应带 `compacted_through`，更早的游标返回 `resync_required`，此时重新列出请求再从 `feed_cursor` 继续 |
| `GET /catalog` | `admin`、`requester` | 列出该令牌能发现的服务：`tenant`、`project_id`、`service`、`version`、`base`、`digest`、`release_id`、`paused`。暂时不可用的服务仍列出，用 `unavailable` 给出原因，此时没有 `digest`、`release_id` 和 `paused` |

`GET /catalog` 和 `GET /ready` 只在根路径。主配置的 `catalog` 登记了其他服务时，其余 12 条路由在 `/services/<别名>` 下各有一份，令牌按各成员自己的配置核对。请求体上限 24 MiB。令牌无效的调用在读取请求体之前就被拒绝，超过 64 KiB 或没有长度的请求体还要先核对令牌是否已撤销。

除 `/live`、`/health`、`/ready` 和静态文件外，都要带 `Authorization: Bearer <令牌>`。令牌至少 32 个字符，对应配置 `tokens` 中的一项 `principal` 与 `role`。

### 与开发 Host 的差异

- 不支持 `service.describe`、`service.list`、`service.list_requests`、`service.files`、`service.query`、`service.command`、`service.upload.cancel`、`service.interaction_link`、`service.acknowledge`、`service.feedback`，也没有 `/v1` REST 路由。发布、授权、绑定和 Webhook 由部署配置决定，没有对应方法。不接受身份提供方断言。
- `/rpc` 的失败返回非 200 状态，响应体是 `{"error":{"data":{"code":"…"}}}`，没有 `jsonrpc` 和 `id`。Agent 工具的参数错误另在 `error.message` 中说明哪一项不符。
- `service.submit` 的回执多出 `release_id`。通过 `/services/<别名>/rpc` 提交时，`events` 路径带同样的前缀。
- 已按[保留策略](../../runtime/storage-and-recovery.md#保留与清理)清理的请求不再列出，对它的查询返回 HTTP 410 与 `request_archived`。
- 用 `service.requests` 检索请求，`service.list_requests` 只在开发 Host 上可用。
- `service.cancel` 只接受请求的所有者。交互过期后，下一次 `service.get` 生成新的 `interaction_id` 和修订。
- 上传有 64 MiB 上限，会话一小时后过期。`service.upload.begin` 要求 `purpose: "input"` 和小写十六进制 `sha256`。
- SSE 与 feed 只发固定的事件类型，未列入的内部事件显示为 `request.progress`。`service.events` 方法返回原始类型，包括 `saga.*`、`effect.*` 和 `agent.*`。

### Control 的 RPC 方法与角色

除 `service.transaction` 外，参数都要带 `project_id`、`service`、`version`，并与部署配置相同。`evidence_reader` 不能调用 `/rpc`。

| 方法 | 角色 | 说明 |
|---|---|---|
| `service.submit` | requester | `request_key`、`input`、`files`、`interaction_mode`，同键同内容返回原回执 |
| `service.upload.begin`、`service.upload.commit` | requester | 分块上传，块经 `/service/chunk` 发送 |
| `service.upload` | requester | 一次上传小文件：`name`、`content_base64`。平台按内容判定类型，扩展名与内容不符或图片损坏时返回 `invalid_material`，声明的 `media_type` 不作依据 |
| `service.get`、`service.events` | requester（自己的）、admin、当前交互指派的 reviewer 或 approver | 快照与事件。只有 admin 能看到事件中的节点、代次和步骤 |
| `service.approvals` | 能调用 `/rpc` 的任何角色 | 当前身份现在可以决定的事项，最早受理的在前：待批准的业务操作（`transaction`）、待答复的问题（`question`）、待批准的 Agent 写入（`tool`）。每项给出 `version`、`decisions`，不能决定时给出原因 `blocked`。可用 `request_id` 只读一个请求，`cursor` 与 `limit`（1 到 100）分页。另返回 `actor` 与 `feed_cursor` |
| `service.requests` | admin、requester（自己的） | 按 `request_id`、`request_key`、`owner`、`status`、`responsible`、`since`、`until` 检索，最近受理的在前。`status` 与 `responsible` 可以是一个值或一组值。`limit` 为 1 到 100。`responsible` 除了 `handling` 的取值，还有 `compensator`：等待撤销 Agent 写入的请求。一页可能少于 `limit`，`next_cursor` 为空才是读完 |
| `service.review` | admin、requester（自己的） | 一个请求的快照、业务操作与证据，以及现在会被接受的动作 `actions`，每个动作列出要填的内容。`elsewhere` 是要由别人或别的接口完成的动作。requester 得不到节点、代次和证据 |
| `service.respond` | 当前交互指派的角色 | `interaction_id`、`revision`、`action`、`answer`、`command_id`。会签时 approver 不能是请求所有者 |
| `service.cancel` | requester（自己的） | 先进入 `cancelling`，没有未结清的外部操作时随即成为 `cancelled` |
| `service.resolve` | admin | 处置停住、持续重试的请求：`action`、`reason`、`revision`、`command_id`。`resume` 与 `cancel` 恢复或取消，`replace_undo`（`key`、可选 `units`）重新登记被拒的逆向，`accept_residual`（`items`、`responsible`）按残留金额结案，`allow_attempt`（`key`）在满足条件时允许对已失败/已取消的业务键再次尝试。允许的动作见快照的 `handling`，处置记录保留在 `resolutions`。开发 Host 只接受本机会话 |
| `service.download` | requester（自己的） | 取一个 `final` 文件，`metadata_only: true` 时只返回元数据 |
| `service.archive` | admin | 读取终态归档，尚未写成时返回 `pending: true`。超过 8 MiB 的归档返回 `segments`，用 `segment` 参数从 0 起逐段读取，按序拼接后核对 `sha256`。请求已被清理时，`document: "records"` 读取一起归档的记录，未清理时返回 `not_archived` |
| `service.diagnostics`、`service.health` | admin | 单个请求的诊断，部署的计数和告警 |
| `service.admission` | admin | 暂停或恢复受理：`paused`、`expected_revision`、`command_id`，可选 `reason`，随受理状态保存 |
| `service.audit` | admin | 谁决定、修改或被拒绝了什么，最近的在前。可用 `since`、`until`、`kind`、`actor`、`request_id` 筛选，`cursor` 与 `limit`（1 到 100）分页，未知的参数被拒绝。内容见[审计](../../runtime/operations.md#审计) |
| `service.deliveries` | admin | 回调及其投递情况。可用 `state`（`pending`、`dead`、`delivered`、`discarded`）和 `request_id` 筛选，`cursor` 与 `limit` 分页 |
| `service.deliveries.update` | admin | `action` 为 `resend` 或 `discard`，另有 `deliveries`（最多 100 个编号）、`reason`、`command_id`。含有不处于停止投递状态的编号时以 `not_dead` 拒绝，全部不变 |
| `service.access.revoke` | admin | 把某主体与角色的授权代次加一：`principal`、`role`、`expected_epoch`、`command_id`。不能撤销自己 |
| `service.policy` | admin | 现行规则：`revision`、数值 `values`、发布公钥、审批人、令牌摘要、待确认的提议 `proposals`、配置不一致的进程 `differing`，以及变更历史 `history`。历史用 `limit`（默认 50）和 `before_revision` 往前读 |
| `service.policy.update` | admin | 修改现行规则：`expected_revision`、`command_id`、`reason`，加上 `change`、`confirm`、`withdraw` 之一。内容见[在线变更](#在线变更) |
| `service.providers`、`service.providers.update`、`service.providers.reconcile` | admin | 读取、按修订更新能力策略，提交签名证明核对费用 |
| `service.signal` | signal | 向等待中的步骤提交事实：`request_id`、`step`、`fact`（不超过 16 KiB） |
| `service.agent.claim`、`service.agent.checkpoint`、`service.agent.yield`、`service.agent.deliver`、`service.agent.tool` | agent | 领取和交付一轮 Agent 工作 |
| `service.agent.waiting`、`service.agent.status` | agent | 能领取的轮次与下次查询的时间，手中的一轮是否仍有效。都只读 |
| `service.agent.send`、`service.agent.settle`、`service.agent.release` | agent | 登记模型调用与结果，退回没有花费的一轮，见[执行端丢失之后](../../runtime/agent-executor.md#执行端丢失之后) |
| `service.agent.review_tool`、`service.agent.approve_tool`、`service.agent.reject_tool` | approver | 查看、批准或拒绝 Agent 的一次写入：`request_id`、`round_id`、`call`，决定时加 `digest`，拒绝时加 `reason` |
| `service.agent.provision`、`service.agent.reconcile` | admin | 准备执行材料，核对结果不明的轮次 |
| `service.agent.review_rollback`、`service.agent.rollback` | compensator | 撤销该轮已提交的库内写入，不能是请求所有者或执行主体 |
| `service.transaction` | 按命令 | 参数恰为 `request_id` 和 `action`，`action` 等同 `/transactions/{request}` 的请求体 |

配置 `recovery_only: true` 后，只保留 `service.get`、`service.events`、`service.archive`、`service.diagnostics`、`service.download`、`service.cancel`、`service.resolve`、`service.health`、`service.approvals`、`service.requests`、`service.review`、`service.audit`、`service.deliveries`、`service.access.revoke`、`service.policy`、`service.policy.update`、`service.agent.review_rollback` 和 `service.agent.rollback`，`/release` 被拒绝，事务端点只接受收尾所需的命令。

服务契约里的 `developer_authorizer` 和 `release_approver` 交互在集群中不受支持。

`service.approvals` 与 `service.review` 列出的决定和动作，是把相应命令的检查在副本上做一遍得到的，不写入任何内容。提交时服务器仍会重新检查。

### 在线变更

`service.policy.update` 的 `change` 可以同时含多个部分，要么全部生效，要么都不生效：

| 部分 | 内容 |
|---|---|
| `set` | `concurrency`、`queue_limit`、`retry_limit`、`limits`、`stall_ms`、`agent_stall_ms`、`approval_warning_ms` 的新值。后四项可以为 `null` |
| `credentials` | `add` 为令牌列表：`digest`（令牌的 SHA-256）、`principal`、`role`，可选 `expires_at` 和 `evidence_reader` 的范围字段。`withdraw` 为摘要列表 |
| `publisher_keys` | `add` 为公钥列表，字段同 `trusted_keys`。`withdraw` 为 `key_id` 列表 |
| `release_approvers` | 完整的新名单，`null` 表示每个管理员都可以决定 |

- 只要有人因此得到新的权限，变更就只登记为提议，回执为 `status: "proposed"` 和编号 `proposal`。另一名管理员用 `confirm` 提交该编号后才生效，`withdraw` 放弃它。为同一主体和角色换发令牌、撤销、收窄名单和修改数值由一名管理员完成，但不能独自为另一名管理员换发令牌。
- 修订已变时返回 `stale`（HTTP 409），重新读取后再决定。同一 `command_id` 重复提交返回第一次的回执。
- 其他拒绝：`second_administrator_required`、`last_administrator`、`credential_known`（用过的令牌不能再登记）、`key_withdrawn`、`nothing_to_change`、`proposal_void`（提议人已不是管理员）、`handover_required`。

配置与现行规则矛盾的 Control 对业务调用返回可重试的 503 `service_unavailable`，只回答 `service.health` 和 `service.policy`。

### 发布操作

`POST /release` 要求配置 `managed_release: true`，请求体用 `op` 选择操作：

| `op` | 作用 |
|---|---|
| `distribute`、`stage` | 上传签名 ZIP，登记候选清单 |
| `promote`、`rollback`、`reject` | 切换、回退或拒绝版本，需要 `release_id`、`approval`、`expected_revision`，`promote` 可带 `percent`（1 到 100） |
| `drain`、`resume` | 节点停止领取、恢复领取 |
| `remove_node` | 移除已失联的节点登记，字段为 `node` 和 `expected_revision`。节点仍在报告时返回 `node_alive` |
| `retire` | 停用一个不再被引用的版本 |
| `migrate` | 在交互等待点迁移单个请求的协议版本 |
| `raise_minimum`、`contract_storage` | 提高协议下限，收缩旧存储字段 |
| `authorize_improvement` | 批准一个改进候选 |
| `evidence` | 读取改进证据页，字段为 `op`、`source`、`previous`、`after` |
| `status` | 修订、当前版本、灰度、节点和仍被引用的版本 |

`evidence_reader` 令牌只能执行 `evidence`，并且必须在令牌中绑定 `tenant`、`namespace`、`project_id`、`service` 和 `position`。配置了 `release_approvers` 时，`promote`、`rollback`、`reject`、`migrate`、`raise_minimum` 和 `contract_storage` 只接受其中按操作列出的主体。

### 事务命令

请求与响应格式见 [service-transactions.schema.json](../../../schemas/service-transactions.schema.json)。请求体用 `op` 区分：租约操作 `claim`、`renew`、`yield`，收尾 `finish`，普通命令 `command`（可省略 `op`）和 `submit_evidence`。`worker` 与 `compensator` 领取租约后，后续请求须带 `X-Lease`。租约 30 秒，用 `renew` 续期。

| 角色 | 命令 |
|---|---|
| requester | `cancel` |
| approver | `approve`、`reject`、`revoke`、`audit`。审批人不能是请求所有者，有效期不能超过令牌的有效期。`approve` 可带 `revision`，与该操作当前的审批修订不同时返回 `revision_conflict` |
| admin | `define`、`atomic`、`alias`、`expire`、`extend_probes`、`correction`、`waive` |
| worker | 请求未取消时可用。租约操作 `claim`、`renew`、`yield`、`finish`。命令 `plan`、`permit`、`dispatch`、`close_permit`、`consume`、`acknowledge`、`abort`，以及预留的 `reserve`、`renew`、`confirm`、`release` |
| compensator | 请求为 `cancelling` 时可用。租约操作同上。命令为逆向操作的 `plan`、`permit`、`dispatch`、`close_permit`、`close_unsent`，以及 `consume`、`acknowledge`、`release`、`reverse_hold` |
| observer | `observe`、`receive`、`probe`、`reconcile`，以及 `submit_evidence` |

`inspect`、`assessment`、`hold` 对能访问该请求的角色开放，`audit` 与 `delegations` 不对 requester 开放。

非 `transaction_only` 的部署由领域包登记事务，拒绝 `define`、`atomic`、`alias` 和直接操作预留的命令。使用 Saga 的请求由适配器推进，只接受 `approve`、`reject`、`revoke`、`audit`、`assessment`、`inspect`、`cancel`、`correction` 和 `extend_probes`，其他命令返回 `adapter_managed`。`submit_evidence` 不受此限。`waive` 在这类请求上通过 `service.resolve` 的 `accept_residual` 执行。

服务端不自动重试。客户端遇到超时或断线时，用原 `command_id` 重发或先查询。

### Control 的错误码

| HTTP | `error.data.code` |
|---|---|
| 403 | `denied`。令牌无效、角色不符、范围不符和请求不存在都用它 |
| 409 | `idempotency_conflict`、`stale` |
| 410 | `request_archived`（请求已按保留策略清理归档） |
| 429 | 容量不足，例如 `queue_full`、`group_limit`、`service_paused`。事件流或 feed 达到并发上限时为 `rate_limited` |
| 400 | 其余客户端错误，`code` 写明原因，例如 `invalid_files`、`recovery_only` |
| 500 | 服务端或发布/契约内部错误，例如 `request_failed`、`release_error`、`schema_error` |
| 503 | 存储或服务暂时不可用，例如 `commit_unknown`、`writer_unavailable`、`transaction_rolled_back`、`durability_unconfirmed`、`standby_unavailable`、`failover_unproven`、`confirmed_records_lost`、`runtime_storage`、`object_unavailable`、`service_unavailable`、`service_misconfigured` |

可以重试的错误带 `Retry-After`、`error.data.retryable: true` 和 `error.data.outcome`。`not_applied` 表示没有生效，`unknown` 表示可能已经生效。两种情况都用原来的键重发，已生效时返回原结果。

### 客户端

[`createServiceClient`](../../../sdk/service-client/index.mjs) 封装 `/rpc` 与 `/service/*`，开发 Host 和 Control 都能用，但只能调用所连入口支持的方法。[`createTransactionClient`](../../../sdk/service-client/transactions.mjs) 封装 `/transactions`，不自动重试，地址不能带路径，因此只能连主服务。类型声明由 [`generate-types.mjs`](../../../sdk/service-client/generate-types.mjs) 从 Schema 生成。
