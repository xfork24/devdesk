# 领域服务接入参考

本页说明怎样通过开发 Host 调用领域服务，对应的实现是[服务模块](../../../crates/host/src/services/mod.rs)，示例见[独立网站](../../../tests/fixtures/domain-services/site/server.py)。整体职责见[领域平台](../domain-platform.md)。协议号、包版本与服务版本各自独立。以下按 JSON-RPC 2.0（`POST /rpc`，请求带 `id`）写。对外应用也可以只用 HTTP，见[REST 绑定](#rest-绑定)，两种绑定走同一个处理入口，结果一样。

生产环境由集群 Control 提供同一服务。提交、查询、答复、取消和取件的方法名相同，但令牌、错误格式、上传上限不同，也没有 REST 路由、反馈、短操作和 Webhook 登记方法。差异逐条列在[集群 Control](rpc.md#集群-control)，部署见[运行时手册](../../runtime/README.md)。

服务包在独立仓库实现服务及契约，用 `businesses[].services` 声明业务与版本。Host 可在未加载 Web 资源时独立受理 API 请求。平台的[通用服务页面](service-page.md)也使用这套契约。仅调整页面无需重发服务包。

## 发布和身份

1. 管理员安装并激活经过审查的领域 ZIP，创建或选择属于该领域的项目。核对受管 SDK、项目的 L1 配置与授权。正式 Host 默认使用可执行文件旁的 `sdk/`，不在该位置时用 `DEVDESK_SDK` 指到解压的 SDK 根目录。用 `DEVDESK_PYTHON` 指定装好材料依赖的 Python，缺省用 `python3`。
2. 可信操作员使用 Host 会话调用 `service.publish`。参数为 `project_id`、`service`、整数 `version` 和布尔 `enabled`。发布绑定包摘要。激活新包后显式发布新摘要。停止受理时设为 `false`，保留既有请求的查看、答复、取消和下载。
3. 操作员用 `service.grant` 为网站后端签发限定项目、服务和版本的凭据。除三项范围外还需 `source`、`subject`、`role`，可选 `organization` 和 `ttl_seconds`。前者由操作员从已核实的客户归属填写，后者默认一天，最多 30 天。返回 `grant_id`、`token`、`expires_at`。只在签发响应中返回明文。可选 `services`（`[{service, version}]`，最多 64 项）让一个凭据同时覆盖同一业务下的其他服务，见[按业务的调用方凭据](#按业务的调用方凭据)。撤销用 `service.revoke` 和相同范围、`grant_id`。轮换用 `service.rotate`（相同范围、`grant_id`，可选 `overlap_seconds`，默认 3600、上限 86400，和 `ttl_seconds`）：签发同主体、来源、角色、组织的新令牌，旧令牌缩短到重叠期结束，两者在重叠期内都有效，一个令牌只能轮换一次。`service.grants` 列出范围内有效凭据（不含明文），含 `created_at`、`last_used_at`（最多滞后 60 秒）、`rotated_to`、`rotated_from`，用来确认旧令牌已无人使用。同一令牌认证失败 10 次、或所有令牌合计 200 次（每 60 秒窗口）后，对失败令牌返回 `rate_limited`（带 `X-DevDesk-Error-Version: 2` 时为 429 并附 `Retry-After: 60`）；有效令牌不受影响。
4. 网站后端为每个用户选择与已认证身份匹配的凭据，设置 HTTP 头 `Authorization: Bearer <token>`。凭据不得转交浏览器或放入 URL。服务凭据不能用于管理操作或通用 Host RPC。浏览器只连接自己的同源网站后端。跨网络部署需为后端与 Host 配置受保护的传输和可信反向代理。

### 凭据错误

没带令牌或令牌不存在，返回 `unauthenticated`；令牌已撤销、已过期，或轮换后重叠期已结束，返回 `grant_expired`；令牌有效但不覆盖所调用的服务版本，返回 `permission_denied`。三者都计入上面的失败限流。`/rpc` 和 `/service/*` 同样返回这三个码；收到 `grant_expired` 时向操作员换新令牌，不要重试。

### 按业务的调用方凭据

`service.grant` 带 `services` 时，所列每个服务必须与本服务在同一项目、属于包清单 `businesses` 中的同一个业务，是对外服务，且已发布当前包。签发后同一个令牌可以调用本服务和所列服务，其他服务仍是 `permission_denied`。主体、来源、角色、组织和有效期对所有服务相同；每个服务仍各自记账，请求、幂等键和可见范围按服务版本分开。`service.grants` 在本服务和所列每个服务下都会列出这条凭据；用其中任一服务的范围都可以撤销或轮换，轮换后的新令牌覆盖同样的服务。签发响应多一个 `services`，是去重后的服务清单。

### 组织范围与角色

同一项目下，带 `organization` 的授权将用户、幂等键、文件、待办和业务发布序列限定到该组织。例如两家公司对同一日报日期分别完成首次发布，各得到修订 1。省略组织沿用原作用域及历史版本。账号不应自行指定组织。这里的记录访问控制不覆盖共享数据库、Agent 上下文及备份，客户环境的使用边界见[组织与存储](../organization-boundaries.md)。

| 角色 | 可执行操作 |
|---|---|
| `requester` | 自己的上传、草稿、受理、状态、事件、补件、答复、取件、签收和取消 |
| `reviewer` | 同来源中指派给复核角色的待办与已参与的请求，按待办合同提交补充或修改 |
| `approver` | 仅 Host 会话或 IdP 断言。同来源中的送审稿与审批，读不到输入，也不能下载原件。Host 会话属于本机操作员，可以查看完整请求。不能以发起人或本单复核人的身份代签 |
| `developer_authorizer` | 仅 Host 会话或 IdP 断言。对已确认的接入依据单独授权正式研发 |
| `release_approver` | 仅 Host 会话或 IdP 断言。审阅上线范围、版本和回退依据并作出发布决定 |
| 自带工作台 | 通过现有 Host 会话、项目、包和页面租约校验。业务操作再核对声明的目标、版本、读写类别、受限字段和已有权限 |

### 签署角色不能作为服务令牌签发

`service.grant` 只接受 `requester` 与 `reviewer`，其余角色被拒绝并提示改走 Host 会话；此前签发的签署角色令牌也不能继续读取请求或作决定。签署人在 Host 页面完成时，决定的 `assurance` 为 `host_session`；经已登记 IdP 签署的见下文。网站后端用 `service.interaction_link`（请求方角色，读）取得待签请求的 Host 路径，字段 `request_id`、`interaction_id`、`revision`、`role`、`path`、`needs`（固定 `host_session`），再把用户带到该页面；请求不在 `waiting_interaction` 或当前待办不是签署角色时报错，路径只含标识符且不含令牌。

以下是网站后端代表已认证人员调用的模式，适用于 `requester` 与 `reviewer`。测试站点的具名账号和自动点击是模拟人员决定。部署方负责核实网站登录身份及角色归属。配置专用项目签署策略时，服务签署路径拒绝使用普通网站授权代替更严格的人员策略。

## 发现、短操作与提交

`service.list` 只需 `project_id`。其他调用均带 `project_id`、`service` 和整数 `version`。先用 `service.describe` 读取输入、输出、文件数量和允许的模式。公开响应隐藏内部处理器、底层 RPC 和材料操作绑定。

| 调用 | 参数与结果 |
|---|---|
| `service.query` | 对清单声明的主体私有资源传 `resource`、`target`，返回 `value` 和 `revision`，初始版本为 0 |
| `service.command` | 传同一资源、`expected_revision`、`command_id` 和 `input`。校验资源 Schema 后条件写入。重放同一命令返回原回执 |
| 自带工作台的 `service.query/command` | 携带清单中声明的 `operation` 和 `input`。由 Web SDK 映射，Host 重新解析并执行原有会话和沙箱检查。外部凭据不能自由选择工作台底层 RPC |
| `service.submit` | 传 `request_key`、`input`、有序 `files`，可选 `interaction_mode`。省略模式为 `none`，仅支持交互的服务须显式传 `interactive`。返回编号、冻结摘要、有效模式、游标及事件路径 |
| `service.get`、`service.list_requests` | 单笔用 `request_id`。列表接受 `limit` 及返回的 `next_cursor` 作为 `cursor`。每笔包含 `status`、`revision`、`progress`、`interaction`、`files`、`result` 和 `error`。服务在等人答复时，`progress.awaiting` 写明等谁（`from`）、问题（`question`）和答复位置（`answer_at`）：`request` 表示用 `service.respond` 在本请求里答复，`team` 表示在 `where` 所写的团队页面答复。得到答复或请求结束后不再返回它 |
| `service.interaction_link` | 传 `request_id`。返回待签请求在 Host 中的路径，见上文角色说明。只给请求方，不执行签署 |

在项目、服务版本、组织、来源和主体范围内，重试提交应使用原来的请求键和同一份输入、模式、文件顺序。成功受理后断开 HTTP 不会取消任务。改动同键输入会收到 `idempotency_conflict`。更换服务版本会进入独立范围。

## 身份提供方断言（人签署的第二条通道）

H1、H2、H3 要求独立授权人签署。申请人和该申请的复核人不能自签。网站申请可由独立操作员在 Host 会话中签署（`service.interaction_link`）。本机提交的申请应转交另一位授权人的断言。部署方需保证账号与人员的对应关系，统一网站、Host 和 IdP 的主体标识，避免同一人使用不同别名。

已登记的身份提供方（IdP）可以担保签署人的身份。

1. 操作员用 `service.idp_register` 登记 `issuer`、Ed25519 公钥 `public_key`（32 字节的 base64）和允许签署的 `roles`（只能是签署角色）。`enabled:false` 停用。
2. 签署时，原请求所属的网站（`requester` 令牌）或本机申请所属的会话调用 `service.respond`，除常规参数外带 `assertion` 和 `signature`。`assertion` 含 `issuer`、`subject`、`request_id`、`interaction_id`、`revision`、`sha256`、`action`、`iat`、`exp`、`nonce`，毫秒时间戳。`signature` 是 IdP 对下列文本的 Ed25519 签名（base64）：`devdesk-assertion-v1`，之后依上面顺序每个字段各占一行（`\n` 连接），字段不得含控制字符。
3. Host 核对：签名、`request_id`/`interaction_id`/`revision`/`sha256`/`action` 与待签内容完全一致、`exp` 未过期且 `exp - iat` 不超过 5 分钟、`iat` 不晚于现在 30 秒、该 IdP 获准签此角色、`nonce` 未用过（一次性）。通过后以 `idp:<issuer>:<subject>` 记入决定，`assurance` 为 `idp_assertion`，并带 `issuer` 和 `asserted_subject`。
4. 转交断言仅限原申请身份。Host 对照签署人的完整身份及 IdP 原始主体标识核对申请人。仅提供服务令牌不能签署，调用方自带的内部标记会被丢弃。

## Webhook

不想轮询 `/service/feed` 的平台可以注册 webhook，由 Host 主动推送事件。

- `service.webhook_create`（仅 Host 操作员）：传三项范围、`url`、`source`，可选 `organization` 和 `events`（默认 `request.completed`、`request.failed`、`request.cancelled`、`interaction.required`、`file.available`）。返回 `webhook_id` 和 `secret`，只在此时返回明文。每个服务范围最多 8 个。`service.webhooks` 列出（不含密钥，带积压计数），`service.webhook_revoke` 停用并清除登记中的密钥，已领取但尚未取得发送资格的载荷停止投递。在途请求可能到达，迟到结果单独记录，不会复活队列。旧备份的订阅须[逐项核对](../data-and-recovery.md)后才可恢复。
- 只推送 `source`（和 `organization`）相同的请求的事件，不含嵌套调用的子请求。
- 地址必须是 `https` 加域名，不能带用户名口令，不接受 IP 地址和 `localhost`、`.local`、`.internal`。每次投递前解析域名，任一结果落在回环、私网、链路本地（含 `169.254.169.254`）、CGNAT、保留、文档或组播地址（含映射到这些地址的 IPv6）都拒绝，且只连接已核实的地址，不再二次解析。不跟随重定向，3xx 视为失败。
- 载荷 `{id, type, request_id, seq, time_ms, data}`，`id` 即 `X-DevDesk-Delivery`。头：`X-DevDesk-Event`、`X-DevDesk-Timestamp`（秒）、`X-DevDesk-Signature: v1=<hex>`，其值是用 webhook 密钥对 `"<时间戳>.<原始正文>"` 做 HMAC-SHA256。接收方应核对签名并拒绝过旧的时间戳。
- 事件和待投递记录在同一事务写入（先落意图，后执行）。投递在事务外进行，成功回执为 2xx。5xx、408、425、429 和网络错误按 30 秒起指数退避重试，最多 8 次；其他 4xx、被拒绝的目标直接标为 `dead`。投递中途宕机的载荷在 60 秒租约到期后用同一个 `X-DevDesk-Delivery` 重发，所以是至少一次，接收方按该编号去重。

## 文件、事件和决定

1. `service.upload.begin` 传 `name`、`size`、`sha256`、`command_id`，得到 `upload_id`、`offset`、`chunk_size`、`expires_at`。每块用 `POST /service/chunk`，查询参数含三项范围、上传编号、偏移量、该块 SHA-256，正文是原始字节。按回执中的新偏移量续传。开发端封存和生产对象存储均限制单文件 64 MiB，每块最多 1 MiB。会话开始前校验大小，单个进程并行合并上传的缓冲区总计最多 128 MiB。繁忙时沿用原会话重试提交。
2. `service.upload.commit` 或 `service.upload.cancel` 传 `upload_id`。提交核对完整文件后返回 `file_id`。在 `service.submit` 中传字符串数组 `files`，不用本机路径。
3. `GET /service/events` 带三项范围与 `request_id`。事件 ID 是从 1 开始的请求内 `seq`。重连可用 `Last-Event-ID` 或 `cursor`。到达终态事件后关闭流，游标已在终态末尾时返回 HTTP 204。客户端以请求和序号防重，遇到无效游标用快照重新定位。单 Host 当前最多 64 个服务订阅。请求查询、答复和取消使用不同通道。
4. `GET /service/feed` 带三项范围，可选 `cursor`（默认 0）和 `wait`（秒，上限 30）。返回 `{items, next_cursor}`：范围内调用方可见的全部请求的事件，按写入顺序，共用一个全局游标，一页最多 128 条。游标会越过调用方看不到的事件，所以整页不可见也不会卡住。带 `wait` 时，有事件即返回，否则到时返回空页和原游标。游标超过当前末尾返回 `invalid_params`。等待中的请求全局最多 64 个。开发 Host 收到 `X-DevDesk-Feed-Version: 2` 时另返回与 `items` 对齐的 `item_cursors`。逐条处理后保存各自位置，整页处理完才能提交页尾。兼容旧服务时用页首位置重读未完成页，按 `request_id` 与 `seq` 防重。
5. `service.respond` 传 `request_id`、`interaction_id`、待办的 `revision`、`command_id`、`action` 和符合 `interaction.schema` 的 `answer`。待办允许 `attachments` 时，原申请人可附自己上传的 `files` 编号数组。送审还必须传 `sha256`。过期或已关闭的待办、错误版本或错误摘要均不得生效。选择退回要重新审阅新版。服务可为待办声明 `ttl_seconds`，到期后以新的 `interaction_id` 和修订重新发出；签署角色的待办不会到期。`quorum` 声明审批所需的不同主体数量，只用于 `approver`。
6. `service.files` 以 `request_id` 及可选分页返回 `input`、`intermediate`、`final`。请求开始取消后不再提供 `intermediate`：快照和列表都不含它，下载返回拒绝，项目内的记录仍保留。使用 `GET /service/file`，传同一范围、请求、`file_id`、`revision`，核对响应 ETag 与文件 SHA-256。下载后另调 `service.acknowledge`，传请求、文件、修订、摘要及命令键。签收不代替审批。
7. `service.cancel` 只需请求编号和命令键，可附 `reason`。所有未终结请求均可申请取消，包括因错误停住的请求，终态是 `cancelled`，停住的原因保留在 `error`。先存入 `cancelling`、关闭待办，再核对在途的子进程、工作流和已发生费用。终态为 `cancelled`、`completed` 或 `failed`。终态后取消只返回已有结论。[随办结写入](#写入和办结一起生效)已到提交点的请求可能仍以 `completed` 结束。

## 领域实现和恢复

在 `domain.json` 顶层声明 `services`。无界面服务可参考[来件登记](../../../tests/fixtures/intake/build.py)与[处理器](../../../tests/fixtures/intake/service.mjs)。一个服务包含本包命名空间内的 `id`、正整数版本、标题、允许模式、输入 Schema 和注册的 Worker 处理器。可另列材料能力、短操作及结果 Schema。

Worker 以 `request_id/mode/input/files/state/receipt` 为输入，每次返回新状态、进度和一个效果。Host 负责授权、执行与保存回执。可用效果包括 `material`、`file`、`interaction`、`workflow`、`business`、`transaction`、`wait`、`continue`、`complete` 和 `fail`，以及[服务之间的调用](#服务之间的调用)所列的效果。新领域的字段、文档模板、质量判定、签署前置条件和呈现逻辑留在包内。通用内核不识别具体领域 ID。

声明 `state_get` 或 `state_put` 的服务在新请求受理时额外冻结两个 Worker 顶层字段。`requester_id` 是由 Host 根据服务范围和认证身份生成的匿名标识，同一范围、来源、组织和提交人续签后保持一致，可用于校验跨请求操作是否由原提交人发起。`created_at` 是原请求受理时的 Unix 毫秒时间戳。业务输入中的同名字段不会覆盖它们。升级前已受理的请求沿用原输入。需要校验身份的操作遇到历史记录缺少身份时应拒绝。

### 可迁移能力与进度

开发专用的工作流、项目操作与签署条件见[目标能力矩阵](../../plans/devdesk-improvement-1228/02-runtime-and-trust/CAPABILITIES.md)。对生产候选在 SDK 的 `compile-model`、`check`、`build` 增加 `--target PROFILE.json --host HOST`，并对最终 ZIP 运行同参数的 `preflight`。目标预检不授予执行权。

`progress` 只表示生效的步骤。开发事件中的 `detail.attempt` 记录尝试。未声明的业务操作以 `undeclared_operation` 失败，不可重试，由包作者处理。识别费用待核清时，取消进入 `cancelling`，停止新动作，保留核对待办。有效证明到达且其他义务结清后自动完成。生产入账争议会阻断取消，须由获权责任人处理。

快照、feed 和 SSE 均允许 `waiting_agent`、`waiting_child`、`waiting_signals`，分别等待岗位执行、子请求或信号。它们都不是终态。封闭枚举的旧客户端先更新 Schema 和类型。遇到未知状态的客户端保留原值并重新读取快照，不推断失败或自动重提。

### 跨请求的服务状态

Worker 的 `state` 只属于一个请求，进程回收后内存也会丢失。需要跨请求保存的业务状态（例如同日批次序号、已登记的批次）存为本包自己的对象类型，在服务的 `operations` 中声明两个操作，并把对应 RPC 写进 `requires.rpc`：

```json
"operations": {
  "sequence_get": {"kind": "query", "target": "query.domain.entity", "effect": "state_get", "fixed": {"type_ref": "<本包>.daily-sequence:1"}},
  "sequence_put": {"kind": "command", "target": "domain.entity.put", "effect": "state_put", "fixed": {"type_ref": "<本包>.daily-sequence:1"}}
}
```

读取时返回效果 `{"kind":"business","operation":"sequence_get","key":"2026-10-27"}`，下一步的 `receipt` 为 `{key, revision, data}`，没有记录时 `revision` 为 0、`data` 为 null。写入时返回 `{"kind":"business","operation":"sequence_put","key":"2026-10-27","expected_revision":<读到的 revision>,"data":{...}}`，回执给出新的 `revision`。修订不符时写入被拒。需要在当前请求内重算时，写入效果带上 `on_conflict: "receipt"`，此时版本冲突返回 `{key, conflict:true}`，处理器应重新读取并在有限次数内重算。权限拒绝和状态未知等错误仍由 Host 处理。对象按领域、服务和 `key` 区分，不同服务互不可见。`operations` 只能调用 `requires.rpc` 中声明的平台能力，签署契约、SDK 构建和安装都按这一条检查。

#### 写入和办结一起生效

编号、台账这类交付了才算数的状态，不必单独写一步，可以随 `complete` 提交：

```json
{"kind": "complete", "files": ["<file_id>"], "result": {"number": 13},
 "state": [{"operation": "sequence_put", "key": "2026-10-27", "expected_revision": 12, "data": {"last": 13}}],
 "on_conflict": "receipt"}
```

- 每项只有 `operation`、`key`、`data`、`expected_revision` 四个字段，授权与单独的 `state_put` 相同：`operation` 须是契约声明、目标为 `domain.entity.put` 的 `state_put` 操作。未声明时以 `undeclared_operation` 失败，写法不对以 `domain_service_protocol` 失败，两种都没有写入。可以有多项，同一个 `key` 只能出现一次。没有 `state` 或为空数组时就是普通办结。
- 全部写入、交付文件、`result` 和 `completed` 一起生效，或者一样都不生效。需要告诉调用方的值（如编号）写进 `result`。
- 任何一项的修订已变化时，什么都没有写，请求也没有办结。写了 `on_conflict: "receipt"` 时，处理器下一步收到 `{conflict: true, conflicts: [{operation, key}]}`，重新读取、换号后再次办结。没有写时请求以 `revision_conflict` 失败，与单独的 `state_put` 相同。
- 先到的取消生效，什么都不写。提交点之后到的取消来不及。开发 Host 的账本与项目库是两个文件，写入进行期间快照保持 `running`，此时收到的取消先登记，`pending` 为 `completing`：写入生效就办结，写入没有生效（冲突或被拒）就按登记的取消结束。
- 不能和 `publish_key` 一起使用。契约有 `execution_v1` 时，`effects` 须同时声明 `business`。集群的内部服务返回 `nested_effect_denied`，受托处理的请求返回 `delegate_effect_denied`。

单独一步的 `state_put` 仍然可用，它在取消之前生效，不随取消撤回。

请求账本位于数据集的 `core/domain-services.sqlite3`。账本升级到版本 5 时清除已撤销 Webhook 登记中的密钥，打开更高版本时拒绝写入。清理服务请求会永久保留其提交键摘要，不能把同一键用于新请求。事件、决定、重放索引、交付版本和请求状态使用同一事务。材料及原工作流签署仍由项目库保存。备份或回退必须连同领域注册表、项目库和文件一起处理。在途请求使用受理时的服务处理器，原包不可取时报告阻塞。先停新单并排空或核清副作用，再切换运行版本。

当 `pending=receipt_unknown` 时不得重发计费操作。受管 OCR 配置可指定私有 `receipt_directory` 和各引擎的 Ed25519 公钥 `receipt_public_key`。经可信通道导入原幂等键对应的签名凭证，核对来源、模型、版本、额度与全部可能计费的尝试。凭证缺失或不匹配则继续待核对。格式及反例见[提供方模拟](../../../tests/entrypoints/service_ocr.py)。

### 外部业务操作

处理器返回 `transaction` 效果时，Host 按契约 `transactions` 中的声明登记计划，请求进入 `blocked`。开发 Host 没有生产出口凭据，只有一种操作能在本地走完：声明了 `mode: atomic`、`target: local.inventory` 且没有 `saga` 的操作，由操作员批准后在项目库内一次提交。其他操作停在 `pending=transaction_authorization_required`，不会伪造回执。生产环境的执行方式见[业务事务](../../runtime/transactions.md)。

`service.transaction.local` 处理本地原子操作，只接受 Host 操作员会话。参数为 `project_id`、`service`、`version`、`request_id` 和 `action`：

| `action` | 其他参数 | 作用 |
|---|---|---|
| `review` | 无 | 返回冻结的计划和摘要，已执行时附回执 |
| `define` | `digest`、`resource`、`capacity` | 执行前登记计划涉及的一种资源的初始数量 |
| `approve` | `digest` | 核对摘要与期限，提交整组变更，请求继续。重复批准返回原回执 |
| `rollback` | `digest` | 请求为 `cancelling` 时撤销已提交的变更 |

等待批准时 `pending=atomic_approval_required`。

## 领域接入与交接

旧 `domain-onboarding.intake` v1 在 H1 返回定义。以下流程使用 `domain-onboarding.lifecycle` v1，在接入项目单独发布和授权。接入本身需要交互。交付的新业务可以支持静默模式。

H1 确认业务定义。Host 在送审和签署时核对独立复核过的蓝图、契约、修订、变更、验收约定和交付路线。委托研发需要在本次新增或变更范围内明确待开发的领域项。直接装配只适用于无待开发项的新包。存在未解决的平台依赖、证据不符或尚未处理的技术问题时，网站只能按待办提供的退回操作处理。接纳 H1 时一并授权内部研发团队在默认范围内开发，范围写在审批稿里。研发项目不是内部团队，或目标与已签内容不同时，另发授权待办。撤回 H1 并重新设计后，原授权失效，由新签署重新授权。网站始终沿用原接入编号。

试装负例的 `reason` 使用对外错误消息中的稳定短语或错误码。试装按字面核对错误片段、失败状态和无交付结果。新签委托研发的定义中，每个片段还须逐字出现在 `contract.exceptions`，由研发人员依据公开契约实现。复核说明、内部交互标识和留验数据保留在原项目，不能作为服务返回错误的要求。下面的提交示例省略 JSON-RPC 信封。

```json
{
  "project_id": "<接入项目>",
  "service": "domain-onboarding.lifecycle",
  "version": 1,
  "request_key": "<由网站为本次事项生成并保存>",
  "interaction_mode": "interactive",
  "files": [],
  "input": {
    "intent": "create",
    "title": "工区汇总",
    "request": "按工区编号汇总数量。先核对编号前导零和缺失值的处理。",
    "frontend": "headless",
    "delivery_modes": ["none"]
  }
}
```

1. 受理后保存 `request_id`。从同一请求的 `progress`、`branches` 和 `interaction` 恢复。网站只向当前获权角色提供答复。`answer.suggestion` 仅在问题 Schema 允许时提交，表示显式改进建议。普通业务澄清不会自动授权修改 Agent、Workflow 或平台。主管在规划或运行阶段暂停时，进度会提示等待内部恢复。请求仍可查询或取消。该提示不授予重试或签署权限，也不包含内部异常正文。
2. 按当前 `actions` 处理补问、业务定义确认、研发授权、业务验收和上线决定。每次送审下载对应文件、核对摘要和待办版本。若签署契约启用 `include_resolutions`，业务定义确认稿的 `content.resolutions` 向该签署人列出复核项 `id`、主题 `topic` 和业务处置 `resolution`，不转交内部 `evidence`。旧请求按原契约计算摘要。待办已由工作台处理时刷新原请求。答复回执表示服务已收件，真实工作流的执行与签收状态以随后回读为准。
3. H3 后按照批准范围使用试点凭据向新业务提交首单，读回结果并下载约定的文件。正式开放后用 `service.list` 重新发现。接入的完成依据仍是根请求 `completed` 和交接结果。
4. 后续增设或修改由操作员通过 `service.target` 在接入范围下设置 `target_domain`、`source`、可选 `organization` 和 `enabled`。网站调用 `service.query`，传 `operation=targets` 取得获准的 `baseline_ref` 与业务标识。以新请求键提交 `intent=add` 或 `modify`，附 `target={business_id,baseline_ref}`。可用 `previous_request_id` 关联同一主体的已交接业务。目录改变后须重新核实目标。
5. 所有未终结阶段允许取消。收到 `cancelling` 后继续观察，直至所有相关工作核清。规划期核对原预留根和主管，执行期同时核对原工作流、活动轮次和下游委托。只读结果遇到取消冲突时，只在原执行、请求和完成证据均相符的情况下丢弃。仍有外部写入或计费影响待查时保持核对状态。已发生的发布、费用及原始决定不会随取消回执自动消失。

### 正式研发委托中的补问

`sdk.domain-package.v2` 的受托步骤如需业务事实，使用 `needs_input`，在 `summary` 中单独给出 `@question {"question":"一个可公开的问题？"}`。该格式供研发端提交，业务网站只需按 `interaction` 的实际模式作答。禁止夹带内部评审、执行编号、历史记录、路径及其他问题。Host 核对结构与长度，并筛除已知的内部标识和路径。这些检查无法判断任意自然语言是否泄密，问题作者仍须控制公开范围。

只有逐字匹配当前签署稿中唯一且有答案和依据的 `facts.question`，才允许接入主管引用依据代答。兼容原来单独提交该问句的情形。其他格式合规的公开问题经原服务逐级转交。无法解析的内部摘要只让外部看到等待处置，工作台按原票核对和补件。涉及需求变更、业务验收或发布权限的决定不能以事实答复代替。普通补问不消耗调度段的操作预算。答复由原步骤核收后仍检查当前计划、授权和取消状态。

## 网站审批文件的可见范围

H2 和 H3 的新审批稿通过制品摘要绑定实际候选。Host 按构建编号和归档摘要核对受管记录，H2 另核对样本摘要。匹配后，网站可读业务、服务版本、影响范围和按正例、负例、留验、回归分类的总数与通过数。H3 还列出试点身份、期限和失败回退约定。缺少匹配依据时不能把缺失统计解释为通过。

原始 `checks` 与 `summary` 可能含内部编号、材料引用和留验答案，只供内部复核。新稿不下发这些原文。已送达的旧稿只能按照当时的确切文件摘要和当前仍有效的原决定核对。升级不会撤回已经下载的内容。

首单文件可在 H1 的 `first.expected` 中以 `{"$sha256":"…"}` 约定内容。文件编号由运行时分配且签署时尚无摘要时，须在输出契约把文件引用声明为必填字段，并提供与首单输入相同、无需上传附件的公开正例。试装取回文件并保留原件，H2、H3 的 `content.first_files` 列出字段和 SHA-256。审批人核对后才允许试点。已有明确预期不允许被试装覆盖，留验或其他服务的结果不能用作首单依据。试点身份必须读取结果并下载所有最终文件，Host 核对字段、实际内容和取件回执。回退后保留原发布记录，重新试装和签署。

## 服务之间的调用

管理员在可信 Host 会话设置 `service.bind`。例如允许接入包使用软件开发项目的技术可行性能力。包声明 `dependencies` 限定可选的逻辑服务和版本，提供方须标明 `internal=true`。这些内部能力不能通过 `service.publish`、网站凭据或直接提交访问。

```json
{
  "project_id": "<接入项目>",
  "service": "domain-onboarding.lifecycle",
  "version": 1,
  "target_project_id": "<软件开发项目>",
  "target_service": "software-development.feasibility",
  "target_version": 1,
  "source": "partner-site",
  "organization": "<客户范围>",
  "enabled": true
}
```

每项能力独立绑定。可选 `source` 缺省时适用于同组织范围内的来源，指定来源的停用优先。重复配置返回同一 `binding_id`，替换须核对 `expected_binding_id`，撤销传 `enabled=false`。Host 换上随版本自带的领域包时，两侧服务的契约都没有变化，原绑定沿用同一 `binding_id`，换包记录写入绑定的 `carried`。契约指输入输出、交互、模式、依赖和有权使用的操作，不含说明文字和自有配置的修订号。契约有变化，或领域包不是随版本自带的，绑定标为 `stale`，等操作员重新授权。正式任务还需要授权的 `sdk.domain-package.v2` 入口和签署依据。软件包提供 `feasibility`、`solution-design`、`prototype`、`verification`、`package-delivery`、`package-change`、`package-repair`，完整名称均带 `software-development.` 前缀。

| 处理器效果 | 约束和回执 |
|---|---|
| `call` | 传 `service`、`version`、`call_key`、从 1 递增的 `call_revision`、`input`，可选 `interaction_mode`、`files`、`required`、`budget` 和毫秒时间戳 `deadline`。原票服务还须传持有的 `workflow_id` 和 `delegation_id`。单根初始预算 64，单次默认保留 1，祖先链最多 8 个项目。用 `calls` 列表可以一步发起几个，`until` 为 `all` 或 `first` 决定等到全部还是第一个有了结果（完成、失败、取消或在等人），回执的 `calls` 按同样顺序逐项给出状态和错误。期限不得超出上级请求的期限（根请求默认为受理后 7 天，等人期间顺延） |
| `observe` | 传调用键和修订，也可以用 `calls` 列出几个，恢复原请求状态、阶段、问题、结果及公开文件。父级 `call.progress` 按分支和子事件序号覆盖连续区间，网站按父级 `seq` 续读 |
| `answer` 和 `forward` | 携带原问题 `interaction_id` 和 `revision`。只在 `allow_supervisor` 明确授权的申请人问题上凭 `evidence` 和 `answer` 代答。转交要求 `relay=true`，每级生成新待办，按原链验证。会签、附件补交和仅原端允许的决定留在原端 |
| `adopt` | 核对已完成的当前调用。需要转交时显式列出 `files`，仅复制正式文件，在本级形成可校验的过程件。原委托由主管按摘要签收。通用声明式委托仅在操作员另授 `review=true` 时允许对自己创建的原票按 `report_digest` 签收 |
| `cancel_call` | 只停止指定修订及后代。整树停止由根 `service.cancel` 发起。必需分支未采纳时禁止父成功 |

### 步骤出错时

请求启动的下级调用还没有结束，或启动过工作流时，不会因一次错误停掉它们。请求保持 `running`，`last_step_error` 写明原因，之后重跑这一步。下级调用都已结束时，处理器或服务自己的拒绝立即生效，请求以该原因失败。需要重跑的分两种：

- 处理器或服务自己的拒绝：返回 `fail`、返回不合规的效果，或违反上表的规则（重放时换了参数、超出预算或期限、在 `none` 模式里转交问题）。间隔从 30 秒起逐次加倍，第 6 次仍被拒时停止下级工作，请求以该原因失败。前后约 15 分钟。
- 平台或运行环境的错误：最长每 8 分钟重试一次，直到恢复或请求到期，不会因此停掉已启动的工作。

可信 Host 操作员使用 `service.trace` 传根请求范围和编号，检查调用、委托、执行、建议摘要、实际参与者、改进关联和已知用量。`direct` 只含本级，`subtree` 已含下级。缺测、缺价分别标记，`payer=unassigned` 表示费用归属待核对。此接口不作为结算凭证。单个数据集的账本仍然共享，参见[客户隔离边界](../organization-boundaries.md)。

`known_cached_input_tokens` 是原用量记录已识别的缓存输入，已纳入 `known_tokens`，不要再相加。缓存命中和实际收费规则由模型提供方决定。

实现示例见[中立处理器](../../../tests/fixtures/domain-services/composition.mjs)、[四项目驱动](../../../tests/entrypoints/service_composition.py)和[接入流程](../../../plugins/domain-onboarding/services/lifecycle/src/handler.mjs)。

### 从独立工作流发起服务调用

已启动工作流的主管可以使用原生工具 `workflow.service`。消费包须在服务依赖的 `workflows` 中列出允许发起调用的工作流版本，操作员再为来源项目绑定内部提供方。Host 根据根工作流或其冻结的基础流程匹配，按来源 `workflow` 解析目标。普通页面和外部调用方没有这个工具的执行权限。需要原有委托票的 `delegation_entry` 仍走签署后的正式委托；这类服务同时声明 `delegation_kind`（本服务通过该入口要求的工作类型，由入口协议解释，领域包协议识别 `delivery`、`change`、`repair`），Host 发布入口时据此写入入口的 `service_kinds`，不再按服务名推断。已有上级请求或委托的工作转回原链提问。

独立研发可从 `software-development.intake` v1 绑定 `domain-onboarding.business-clarification` 或 `domain-onboarding.model-review` v1。两者只执行一个岗位，分别产出业务澄清或独立复核结论。以下为业务澄清的 `service.bind` 参数。

```json
{
  "project_id": "<研发项目>",
  "service": "software-development.intake",
  "version": 1,
  "source": "workflow",
  "target_project_id": "<接入项目>",
  "target_service": "domain-onboarding.business-clarification",
  "target_version": 1,
  "enabled": true
}
```

1. 主管用 `action=catalog` 获取实际获准的服务，先用 `query.workflow_delegation` 查原票。发起时传 `action=call`、`service`、`version`、本根岗位的 `execution_id`、稳定的 `request_key`、从 1 起的 `revision` 和 `input`。两个咨询入口都要求 `title`、`request`、`acceptance`。可选 `files` 只含本工作原有输入的材料编号。受托包收到本项目授权的引用。
2. 主管保存返回的 `delegation_id`。重复提交同一修订重用原单，用 `query.workflow_delegation` 核对状态、问题和进度。在途时按根工作流登记 `workflow.controller.wait`。申请人问题由原工作台使用 `workflow.delegation.answer` 回答。只有待办明确允许主管代答时才能使用 `action=answer`，此时还须传 `delegation_id`、`expected_revision`、`question_id`、`answer` 和 `evidence`。
3. 收到 `reported` 后核对 `report.result` 及正式文件。两个咨询入口均返回原工作流、执行、输出、Delivery、Spec、输入摘要与内容摘要。调用 `workflow.delegation.adopt` 签收当前修订和报告摘要，原岗位在 `runtime_context.service_results` 使用结果。仍需履行原流程的人工决定与验收。
4. 取消时以 `action=cancel` 传 `delegation_id`、`expected_revision` 和 `reason`。工作台也可调用 `workflow.delegation.cancel`。核实 `stop_receipt` 后解除该步骤的等待。已完工但未签收的结果保留实际状态。在消费项目用 `service.trace`，以原票编号作 `request_id`，可核对该调用的接单、子树和用量。

[包合同回归](../../../tests/entrypoints/controller_services.mjs)离线验证两个入口。真实主管用例沿用 [service-live](../../../tests/entrypoints/service_lifecycle_live.py) 准备好的隔离部署，研发团队主管用软件开发包的[默认绑定](../../../plugins/software-development/catalog/defaults.json)。选择一个含实际歧义的合成需求文本作为 `REQUIREMENT`。启动后在工作台提交原问题答复并处理原有审批。验证脚本只读取已产生的原票、调用树、受托交付与原岗位上下文。第二个用例给两个命令都加 `--service model-review` 并提供有待复核的模型。完整验收加 `--require-completed` 核实研发根流程也已完成。

```sh
node --test tests/entrypoints/controller_services.mjs
.venv/bin/python tests/entrypoints/controller_services_live.py start --root "$ROOT" --requirement "$REQUIREMENT"
.venv/bin/python tests/entrypoints/controller_services_live.py verify --root "$ROOT" --require-question
```

## 反馈

- `service.feedback`：调用方对自己能看到的请求提交反馈（REST：`POST /v1/requests/{request}/feedback`，`Idempotency-Key` 即 `command_id`）。传 `request_id`、`category`（`usage`、`data`、`defect`、`change`、`new`）、`description`（不超过 4096 字）、可选 `expected`（不超过 2048 字）和 `command_id`。Host 记下请求的服务版本、包摘要、状态、输入与结果摘要和错误，在该请求上记 `request.feedback` 事件，返回反馈记录（`id` 形如 `<project>/<摘要>`）。同一调用方、同一 `command_id` 重复提交返回原记录，内容不同报 `idempotency_conflict`。
- `service.feedback_list`（仅 Host 操作员）：传 `project_id`、可选 `limit`（1–200，默认 50），按时间倒序列出该项目的反馈，供分诊。
- 领域接入的 `domain-onboarding.lifecycle` 在 `intent` 为 `add`/`modify` 时接受 `feedback_ids`：每条必须存在；外部调用方只能引用本组织的反馈；修改业务时反馈必须关于该业务的服务。它和 `previous_request_id` 一起写进接入事项。

## REST 绑定

对外应用（独立网站后端、脚本）可以不用 JSON-RPC，只用普通 HTTP。REST 路由只是一层转换：把路径、查询参数、请求体和 `Idempotency-Key` 换成对应 `service.*` 方法的参数，交给与 `/rpc` 相同的处理入口。所以授权、幂等、校验和结果与 JSON-RPC 完全一致，同一个幂等键在两种绑定下指向同一笔请求。

- 只接受服务令牌。每个请求带 `Authorization: Bearer <ds_ 令牌>`，不需要 Host 会话。没有令牌是 401。和其他 Host 路由一样，带 `Origin` 头时必须与 Host 同源，浏览器不能直接跨域调用（CORS 未开放），令牌只放在网站后端。
- 项目在路径里。令牌限定在（项目、服务、版本）上，所以服务级路由写成 `/v1/projects/{project}/services/{service}/versions/{version}/...`。按请求编号访问的路由（`/v1/requests/{request}/...`）先核对令牌有效，再从请求本身取得项目、服务和版本，然后按同样规则授权。
- 请求体是 JSON 对象，可以为空。路径已经给出的参数（`project_id`、`service`、`version`、`request_id`、`interaction_id`、`resource`、`upload_id`、`file_id`）不能再出现在请求体里，否则 400。签收路径只含请求编号，须在请求体传入 `file_id`、`revision` 和 `sha256`。只有 Host 能设的参数（如 `subject`、`role`、`organization`）与 `/rpc` 一样被拒绝。
- `Idempotency-Key` 请求头：提交请求时等于 `request_key`，其他写操作时等于 `command_id`。请求体里也可以直接写这两个字段；两处都写时必须相同。
- 成功返回 200 和与 JSON-RPC `result` 相同的 JSON。提交请求、开始上传和提交反馈返回 201，提交请求另带 `Location: /v1/requests/{id}`；用同一个键重试可取回在线回执。提交回执清理后原键仍被占用，重提返回 `idempotency_conflict`。
- 失败返回 RFC 9457 `application/problem+json`：`type`（`urn:devdesk:problem:<code>`）、`title`、`status`、`detail`、`code`、`instance`（请求路径，不含查询串）。`code` 与 `/rpc` 的 `data.code` 相同；领域处理器附带的错误数据作为额外字段出现。HTTP 状态见[错误状态码](#错误状态码)，401 带 `WWW-Authenticate: Bearer`，429 和 503 带 `Retry-After`。形状见 `service-api.schema.json` 的 `ServiceProblem`。
- 不存在与无权访问不区分。未知的请求编号和别人的请求都返回 403 `permission_denied`，不泄露请求是否存在；先认证令牌，再查请求，所以无效令牌拿到的总是 401。

| 方法与路径（`S` = `/v1/projects/{project}/services/{service}/versions/{version}`） | 对应方法 | 说明 |
|---|---|---|
| `GET S` | `service.describe` | 公开契约 |
| `GET S/openapi` | `service.describe` | 本服务版本的 OpenAPI 3.1 文档 |
| `POST S/requests` | `service.submit` | 体：`input`、`files`、`interaction_mode`；201 |
| `GET S/requests` | `service.list_requests` | 查询参数 `limit`、`cursor` |
| `GET S/events` | `/service/feed` 的流式版本 | SSE，见下 |
| `POST S/queries/{resource}` | `service.query` | 体：`target` |
| `POST S/commands/{resource}` | `service.command` | 体：`target`、`expected_revision`、`input` |
| `POST S/uploads` | `service.upload.begin` | 体：`name`、`size`、`sha256`；201 |
| `POST S/uploads/{upload}/chunks?offset=&sha256=` | 上传分块 | 体是原始字节，同 `/service/chunk` |
| `POST S/uploads/{upload}/commit`、`.../cancel` | `service.upload.commit`、`service.upload.cancel` | |
| `GET /v1/requests/{request}` | `service.get` | |
| `GET /v1/requests/{request}/files` | `service.files` | 查询参数 `limit`、`cursor` |
| `GET /v1/requests/{request}/files/{file}?revision=` | 下载 | 同 `/service/file`，核对 ETag 与摘要 |
| `GET /v1/requests/{request}/events` | 单个请求的事件 | SSE，同 `/service/events` |
| `GET /v1/requests/{request}/interaction-link` | `service.interaction_link` | |
| `POST /v1/requests/{request}/cancel` | `service.cancel` | 体可带 `reason` |
| `POST /v1/requests/{request}/acknowledge` | `service.acknowledge` | 体：`file_id`、`revision`、`sha256` |
| `POST /v1/requests/{request}/feedback` | `service.feedback` | 体：`category`、`description`，可选 `expected` |
| `POST /v1/requests/{request}/interactions/{interaction}/respond` | `service.respond` | 体：`revision`、`action`、`answer` 等 |

### 事件流

两条 SSE 都用 `Last-Event-ID`（或查询参数 `cursor`）续接。单个请求的流，事件 ID 是请求内 `seq`，到终态结束。服务级的流 `GET S/events` 推送本服务版本下调用方可见的全部事件，事件 ID 是 `/service/feed` 的全局游标，不会自己结束，令牌失效或 Host 停止时断开。两种流和 `/service/events` 共用每个 Host 最多 64 个订阅的上限，超出返回 429。

### OpenAPI

`GET S/openapi` 按服务契约生成 OpenAPI 3.1：路径里直接写好项目、服务和版本；请求与响应体用契约的 `input_schema`、`output_schema`、交互的 `answer_schema` 和资源 Schema，共用的回执、快照、事件和问题详情来自 `service-api.schema.json`；安全方案是 bearer。只有契约声明了资源才有 `queries`/`commands` 路径，`max_files` 大于 0 才有上传路径。拿得到文档的前提与 `service.describe` 相同：令牌有效且服务已发布。

## 结果、事件和错误的机器契约

结果、事件和错误的 JSON Schema 在 [`schemas/service-api.schema.json`](../../../schemas/service-api.schema.json)，请求参数仍在 `schemas/rpc.schema.json`。`/service/events`、feed 和 Webhook 只使用其中 `ServiceEventType` 列出的公开类型，开发 Host 的账本也只记录这些类型。集群 Control 的请求时间线还有 `saga.*`、`effect.*`、`agent.*` 等内部类型，由 RPC 方法 `service.events` 原样返回，在对外事件流中显示为 `request.progress`。

### 错误状态码

`/v1/...` REST 路由总是按下表返回，响应体是 `application/problem+json`（见上文 REST 绑定）。`/service/*` 路由默认对所有失败返回 403，保持既有集成不变；请求带 `X-DevDesk-Error-Version: 2` 时按下表返回，响应体仍是同一个错误对象，`data.code` 是稳定的错误码。`/rpc` 总是 HTTP 200，错误在 JSON-RPC 的 `error` 里。表中没有的码一律 403。

| `data.code` | HTTP | 含义 |
|---|---|---|
| `unauthenticated` | 401 | 没带令牌，或令牌不存在 |
| `grant_expired` | 401 | 令牌已撤销、已过期或轮换后已失效 |
| `invalid_params` | 400 | 参数无效 |
| `permission_denied` | 403 | 角色或可见性拒绝。跨所有者访问也用它，不泄露存在性 |
| `not_found` | 404 | 保留给不涉及所有权的缺失 |
| `idempotency_conflict`、`revision_conflict`、`interaction_closed` | 409 | 重复提交、版本或待办已变化 |
| `interaction_expired` | 410 | 待办已过期 |
| `rate_limited` | 429 | 认证失败过多或达到并发流上限，带 `Retry-After` |
| `storage_busy` | 503 | 带 `Retry-After`，可重试 |
| `internal` | 500 | 只出现在 REST 绑定：Host 处理线程意外中断，可以重试 |

### 决定的 `assurance`

每条决定记录签署人如何被识别：`host_session` 表示本地 Host 会话，对应一个真人；`idp_assertion` 表示已登记 IdP 签名的断言，另带 `issuer`；`bearer_grant` 表示由运维为某主体签发的令牌，只能证明令牌发给了谁。签署角色的新决定只会是前两种；`bearer_grant` 用于发起人和复核人经令牌作出的答复，签署角色上只见于旧决定。旧决定可能没有该字段。
