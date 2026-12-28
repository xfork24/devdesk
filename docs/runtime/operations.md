# 日常运维

## 健康检查

| 检查 | 含义 |
|---|---|
| `GET /live` | 进程存活 |
| `GET /health` | 该服务能在当前世代写主库。失败时正文给出 `reason`，数据库方面的取值见[自动换主](storage-and-recovery.md#自动换主)。超时 1.4 秒，每个服务最多 16 个并发探测 |
| `GET /ready` | 该进程至少有一个服务可用，正文为服务总数和可用数。有服务因配置不一致停用时，`differs` 列出服务和字段 |
| `service.health`（admin） | 请求计数、停滞、租约过期、归档积压、未结交易、节点与构建摘要。`runtimes` 列出各节点能否执行，`blocked_requests` 与 `failing_jobs` 列出停住的请求和持续失败的后台任务。`database` 给出主库的时间线和高可用管理器的状态。`retention` 给出[清理](storage-and-recovery.md#保留与清理)的进度和暂不清理的请求。`separation` 说明[租户是否由数据库隔离](storage-and-recovery.md#数据库账户与租户隔离) |
| `POST /release` 的 `status` | 各版本的就绪节点，以及仍被在途请求引用的版本 |
| `/cluster.html` | [审批与运维页面](#审批与运维页面)，需要配置 `web_root` |

负载均衡用 `/health` 摘除 Control。一个端口提供多个服务时改用 `/ready`，否则主服务的数据库停机会让其他服务一起被摘除。各服务的状态用 `/services/<别名>/health` 单独检查。Runtime 与 Adapter 没有 HTTP 端口，靠进程管理器和 `service.health` 观察。节点缺少什么，用 [`check-node.py`](../../scripts/domain/deploy/check-node.py) 一次查清，它只读取，不修改。

`service.health` 的 `alerts` 列出告警名，`alert_details` 逐项说明：`node`（在哪个节点）、`reason`（原因代码）、`count` 和 `requests`（最早的 5 个请求，每个带自己的节点、原因和开始时间）。没有节点记录时 `node` 是给出健康信息的 Control。要主动得到通知，配置[告警推送](#告警推送)。

`alerts` 取值：

| 告警 | 含义 |
|---|---|
| `durability_off` | 没有配置 `durability`，数据库崩溃会丢失已确认的请求，见[数据库高可用](storage-and-recovery.md#数据库高可用) |
| `manager_unreachable`、`manager_without_leader` | 高可用管理器没有应答，或没有成员持有任期。现有主库继续使用，但换主后不能自动继续 |
| `manager_not_synchronous`、`manager_not_strict` | 管理器的同步复制已关闭，或允许在失去备库时关闭 |
| `manager_paused` | 管理器被暂停，主库崩溃时不会自动换主 |
| `queue_full` | 未结束的请求达到 `queue_limit` |
| `node_unusable`、`no_usable_node` | 有节点不能运行处理器，或全部节点都不能。`runtimes` 中的 `code` 说明原因：`docker_daemon_unavailable`（容器运行时没有应答）、`worker_image_missing`、`container_engine_privileged`（以 root 运行）、`sandbox_unconfined`（没有落实隔离限制） |
| `step_retrying` | 有步骤已连续重试 3 次以上 |
| `service_unavailable` | 同一 Control 的其他服务不可用，`unavailable_services` 列出别名、原因和开始时间 |
| `expired_lease` | 有请求的租约过期，尚未被接管 |
| `blocked_request` | 有请求停在 `blocked` |
| `stalled`、`approval_overdue` | 步骤没有进展，或审批没有人答复，超过告警门槛 |
| `model_overdue` | Agent 轮次长时间未交付（等待人工审批写入的轮次不计入超时） |
| `tool_approval_overdue` | Agent 的一次写入等待批准，超过 `approval_warning_ms`。由 `approver` 在「待审批」中决定 |
| `rollback_overdue` | 请求取消后，Agent 已提交的写入等待撤销，超过停滞门槛。由 `compensator` 执行 `service.agent.review_rollback` 和 `service.agent.rollback` |
| `agent_turn_unresolved` | 有 Agent 轮次的执行端丢失，而且可能已经计费。`agents.unresolved` 列出请求和原因，核对后用 `service.agent.reconcile` 处理 |
| `agent_model_failing` | 有轮次因模型服务的故障退回 3 次以上，原因见 `agents.set_back` 和[模型服务的故障](agent-executor.md#模型服务的故障) |
| `transaction_overdue`、`settlement_review` | 交易长时间未结、存在争议 |
| `outcome_unconfirmed` | 目标迟迟不确认一笔操作，平台在低频查单 |
| `transaction_blocked`、`compensation_failed` | 业务操作或补偿停在需要人工决定的地方，原因见请求的 `handling` |
| `peer_unreachable` | 跨包委托的投递失败 |
| `object_degraded` | 有对象没有在两份存储中都核对无误，或一份存储没有应答。恢复后自动补写并解除，日志给出原因 |
| `archive_failing` | 有归档已连续失败 3 次以上 |
| `archive_lag` | 归档积压超过 30 秒 |
| `webhook_dead` | 有回调已停止投递，处理见[投递失败的回调](#投递失败的回调) |
| `alert_undelivered` | 告警推送连续失败 3 次以上，`message` 给出最近的错误。这一项不推送，只在这里和指标中可见 |
| `configuration_differs` | 有进程的配置与现行规则矛盾，它已停止工作。`differing` 列出节点、角色和字段名，处理见[配置不一致](#配置不一致) |
| `group_limits_differ` | 同一租户或项目的另一个部署声明了不同的 `limits`。各部署按自己的数值核对整组用量，不影响运行 |
| `retention_policy_mismatch` | 本 Control 的 `retention` 配置与数据库登记的不同，它已停止清理。统一各 Control 的配置，修改时把 `revision` 加一 |

## 审批与运维页面

Control 配置 `web_root` 后，在 `/cluster.html` 提供页面。审批人看到自己现在能决定的全部事项，管理员看到停下来的请求、能执行的处置和服务状态。Control 本身没有 TLS，页面要经反向代理以 HTTPS 打开，可以放在子路径下。

| 要做的事 | 在页面上 | 对应的调用 |
|---|---|---|
| 批准或拒绝一笔业务操作 | 审批人，「待审批」 | `service.transaction` 的 `approve`、`reject` |
| 批准或拒绝 Agent 的写入 | 审批人，「待审批」 | `service.agent.approve_tool`、`reject_tool` |
| 找到停下来的请求 | 管理员，「需要处置」 | `service.requests` 的 `responsible` |
| 按编号、调用键、状态或时间查找 | 管理员，「调用查询」 | `service.requests` |
| 恢复、停止、重新登记退回、残留结案、允许再做一次 | 管理员，打开请求 | `service.resolve` |
| 增加查询次数、指定核对责任人 | 管理员，打开请求 | `service.transaction` 的 `extend_probes`、`correction` |
| 暂停或恢复受理，写明原因 | 管理员，「服务状态」 | `service.admission` |

- 页面显示「结果未知」时，点「再次提交同一操作」。它使用同一个编号，已经生效时只返回原来的结果。不要换一个页面重做。
- 提交了这笔业务的人不能批准它，也不能处置它的退回和残留。
- 权限被收回后，打开着的页面在 3 秒左右清除内容。
- 登录、分工和限制见[集群管理页](../web/core-workbench.md#集群管理页)。

## 日志

每个进程向标准错误写日志，一个事件一行。输出到终端时是文字，其他情况是 JSON，`DEVDESK_LOG_FORMAT=json|text` 可以指定。systemd 下用 `journalctl -u devdesk@control -o cat` 读取。

```json
{"time":"2026-12-28T01:02:03.456Z","level":"warn","event":"archive.failed","role":"control","node":"control-7f…","service":"demo/test/intake-register.register","request_id":"…","code":"object_io","message":"…"}
```

`time`、`level`、`event` 总是存在，`role`、`node` 除离线命令外总是存在，`service`、`request_id`、`code`、`message` 在有值时出现，其余字段随事件不同。`service` 是 `租户/项目/服务`。日志不含输入、输出、模型内容、令牌和连接串。

| 级别 | 事件 |
|---|---|
| `error`：工作因此结束 | `process.failed`、`node.unusable`、`request.step_failed`、`webhook.dead`、`agent.turn_failed`、`service.refused`、`schema.step_failed`、`database.unconfirmed`（数据库停止确认，`code` 为原因）、`database.term_refused`（新主库没有通过核对） |
| `warn`：会自动重试，或需要有人看 | `job.failed`、`archive.failed`、`delegation.failed`、`claim.failed`、`lease.lost`、`request.interrupted`、`configuration.differs`、`configuration.finding`（[配置中的问题](configuration.md#启动时的检查)，每处一行）、`database.error`、`database.durability_off`、`control.refused`、`alert.started`、`alert.not_delivered`、`node.removed`、`tenants.not_separated` 等 |
| `info` | `service.available`、`node.usable`、`configuration.agrees`、`process.stopping`、`schema.upgraded`、`database.term`（开始使用一个主库，`proof` 为依据）、`database.confirmed`（恢复确认，`seconds` 为中断时长）、`alert.ended`、`agent.ready` 等 |

`alert.started` 和 `alert.ended` 只在配置了告警推送时出现。

## 指标

配置 [`metrics`](deployment.md#监控与告警字段) 后，进程在单独的地址提供 `GET /metrics`，格式是 Prometheus 文本。每个进程只报告自己的计数，要分别抓取。服务整体的状态由 Control 报告，多个 Control 的数值相同，汇总时取 `max`，不要相加。

| 指标 | 含义 |
|---|---|
| `devdesk_store_up`、`devdesk_node_usable` | 数据库是否应答，本节点能否运行处理器 |
| `devdesk_requests`、`devdesk_request_limit`、`devdesk_leases_expired`、`devdesk_nodes` | 排队、运行、阻断和未结束的请求，并发与队列上限，过期租约，可用与不可用的节点（Control） |
| `devdesk_condition`、`devdesk_alert_active` | `service.health` 的各项计数和当前告警（Control） |
| `devdesk_archive_*`、`devdesk_webhooks`、`devdesk_alert_notices`、`devdesk_agents`、`devdesk_retention_*` | 归档积压，未送达的回调与告警，Agent 轮次，保留与清理（Control） |
| `devdesk_calls_total`、`devdesk_refused_calls_total` | 调用的方法与结果，被拒的原因（Control） |
| `devdesk_claims_total`、`devdesk_steps_total`、`devdesk_requests_running`、`devdesk_places`、`devdesk_leases_lost_total` | 领取、步骤、执行中的请求、并发位置和丢失的租约（Runtime） |
| `devdesk_target_calls_total`、`devdesk_target_call_seconds` | 对业务目标的调用（Adapter） |
| `devdesk_agent_turns_*`、`devdesk_model_calls_total`、`devdesk_model_tokens_total` | 轮次、模型调用和 token（Agent 执行端） |
| `devdesk_database_*`、`devdesk_objects_total`、`devdesk_object_seconds`、`devdesk_job_failures_total`、`devdesk_log_lines_total` | 数据库连接与事务、对象存储、后台任务和日志行数（全部） |

标签只取程序和部署自己命名的值，没有请求编号、主体和令牌。数据库在 3 秒内没有应答时，`devdesk_store_up` 为 0，该服务的状态指标缺失。数据库停止确认时同样为 0。此时告警无法登记和推送，要在 Prometheus 中对 `devdesk_store_up == 0` 告警，原因见日志的 `database.unconfirmed`。

## 告警推送

配置 [`alerts`](deployment.md#监控与告警字段) 后，Control 每 5 秒核对一次告警，在一个告警开始和结束时各发一条消息。告警持续约 4 秒才算开始，消失约 30 秒才算结束，所以短暂的抖动不发消息。多个 Control 共同负责，每条消息只有一个编号。

消息用 POST 发送，签名和请求头与[回调](#事件与-webhook)相同，`X-DevDesk-Event` 为 `alert.started` 或 `alert.ended`：

```json
{"id":"…","type":"alert.started","alert":"archive_failing","node":"control-7f…","reported_by":"control-7f…",
 "reason":"object_io","count":3,"requests":[{"request_id":"…","node":"…","reason":"object_io","since":1798420000000}],
 "started_at":1798420010000,"tenant":"demo","project_id":"test","service":"intake-register.register","version":1}
```

- 同名告警可以有多个对象，例如两个节点同时不可用，由 `subject` 区分。
- 重试时 `id` 不变，接收方用它去重。结束消息在开始消息送达之后才发出，两者的 `started_at` 相同。
- 接收方不可用时按递增的间隔重试，最长 5 分钟一次，不放弃。`service.health` 的 `alert_delivery` 给出未送达的条数和最近的错误。
- 全部 Control 停机或数据库不可用时没有推送。这种情况由外部探测 `/health` 和 `devdesk_store_up` 发现。

## 审计

`service.audit`（admin）按时间倒序列出谁在什么时候决定、修改或被拒绝了什么。可以用 `since`、`until`、`kind`、`actor`、`request_id` 筛选，用 `cursor` 和 `limit` 翻页。

| `kind` | 内容 |
|---|---|
| `admission`、`policy`、`release`、`access`、`provider` | 暂停与恢复受理，规则变更及提议，发布命令，撤权，能力策略 |
| `decision` | 交互答复、业务事务的批准与处置、Agent 写入的批准与撤销、结果不明的 Agent 轮次、`service.resolve` |
| `delivery` | 回调的重发与放弃 |
| `refused` | 被拒绝的调用 |

每条有 `at`、`kind`、`action`、`actor`、`role`，以及可能有的 `request_id`、`reason` 和 `detail`。升级前的受理、发布、撤权和规则变更已经复制过来。升级前的审批只保留在请求的事件里。

被拒绝的调用按调用者、方法、原因和小时合并成一条，`count` 为次数，`at` 与 `last_at` 为首末时间，约 5 秒后可见。令牌无效时 `actor` 为 `token:<令牌的 SHA-256>`，没有令牌时为 `nobody`。这样的调用在读取请求体之前就被拒绝，`/rpc` 上的 `action` 因此记为 `rpc`，不含方法名。一个 Control 每小时最多分别记录 32 个陌生令牌，其余合并到 `others`。这类记录保留 90 天，其他审计不删除。

## 运维工具

[`ops.py`](../../scripts/domain/ops.py) 读取健康和单个请求的诊断，并按修订暂停或恢复受理。配置文件权限为 `0600`，字段为 `endpoint`、`token`（admin）和 `scope`（`project_id`、`service`、`version`）。

```sh
python3 scripts/domain/ops.py /etc/devdesk/ops.json --request-id "$RID"
python3 scripts/domain/ops.py /etc/devdesk/ops.json --change pause --revision 0 --command maintenance-1
```

`--revision` 填当前受理修订，首次为 0。暂停对所有 Control 生效，不影响已受理请求的执行、取消和退款。页面上的暂停另要求写明原因，`service.health` 的 `admission.reason` 给出它。配置文件里的 `paused: true` 也会停止受理，此时 `paused_by_deployment` 为真，只能改配置后重启。

## 排查请求

按顺序确认：

1. 网关与各 Control 的 `/health`。
2. `service.health` 的告警，以及受管发布的 `status` 中是否还有能执行该请求版本的节点。
3. `service.diagnostics` 返回的步骤、修订、阻断原因和最近事件。原始证据另用 `service.get`、`service.archive` 或事务的 `audit` 读取。

| 状态 | 下一步 |
|---|---|
| `queued` | 检查 Runtime 是否在运行，`service.health` 的 `runtimes` 是否可用，是否达到并发或配额上限。有 `last_step_error` 时先处理其中的原因，步骤会自动重试 |
| `waiting_interaction` | 等待对应角色答复。问题过期后，调用 `service.get` 会生成新的问题编号 |
| `waiting_agent` | 查看 `last_step_error` 与 `service.health` 的 `agents`。没有原因又一直没人领取时，检查[执行端](agent-executor.md)是否在运行。结果不明时用 `service.agent.reconcile` 处理 |
| `waiting_signals` | 等待声明的外部来源调用 `service.signal` |
| `waiting_child` | 查看被委托的服务 |
| `blocked` | 查看 `handling`：原因、责任人和允许的动作。原因消除后，管理员用 `service.resolve` 恢复或取消，必须写明理由。请求者也可用 `service.cancel` 取消 |
| `cancelling` | 每次取消都经过这个状态。停留在这里表示外部还有未结清的内容：业务操作按[业务事务](transactions.md#审批核对与补偿)处理，Agent 已提交的写入等 `compensator` 撤销，被委托的服务停止后自动结束 |

不要用重新提交来唤醒请求，也不要直接修改数据库记录。

离线核对一个请求的全部裁定时，保存它的历史，再用要核对的 Host 回放：

```sh
./devdesk-host --role preflight --replay history.json
./devdesk-host --role preflight --replay history.json --public-key "$RETENTION_KEY"
```

`history.json` 是以下任意一种：

- `service.archive` 的应答，分段归档时为各段应答组成的数组。已清理的请求只剩这一种，平台核对归档摘要、声明和签名。`--public-key` 指定应当签署的公钥，不符时以 `untrusted_key` 失败，不指定时报告的 `trusted` 为 `false`。
- 归档的正文，含 `request_id` 和 `events`。
- `runtime_events` 中该请求的全部行，检查点可以是差异。

回放按当前内核的规则，从每个事件之前的状态重新执行这一步，再比较裁定、状态、事件和业务字段。处理器、模型、目标和人的答复取自记录。它只读这个文件，不连接数据库、网络或容器。

| `result` | 含义 | 退出 |
|---|---|---|
| `equal` | 每个可重算的事件均与历史一致。`decided` 为内核重新推演并比对的步骤数，`told` 为外部输入驱动、仅核对状态的步骤数 | 0 |
| `not_comparable` | 较早的 Host 没有记下重算需要的字段，`steps[].missing` 写明是哪一个。这不表示一致 | `replay_not_comparable` |
| `different` | `steps[]` 给出事件、字段、当前结果 `now` 和历史 `recorded` | `replay_differs` |

历史不完整时返回 `missing_fact`，由另一解释器写入时返回 `incompatible_checkpoint`，都不给出结论。文件只含一个检查点时，只核对它记录的事实并给出下一步裁定，`result` 为 `facts_only`。

## 事件与 Webhook

`service.events` 和 `/service/events` 按请求续读，`/service/feed` 按作用域游标续读。Webhook 只投递需要答复、完成、失败和取消四类事件，最多尝试 8 次。同一事件可能投递多次，接收方用 `X-DevDesk-Delivery` 去重并校验签名。通知不能代替业务目标的回执。

### 投递失败的回调

8 次都失败、接收方明确拒绝，或者回调地址已经更换时，平台停止投递并给出 `webhook_dead`。用 `service.deliveries`（admin）查看，`reason` 为 `attempts_exhausted`、`receiver_refused` 或 `target_changed`，`last_error` 是接收方的应答。接收方修好后重发：

```json
{"method":"service.deliveries.update","params":{"action":"resend","deliveries":["<delivery_id>"],"reason":"接收方已恢复","command_id":"…"}}
```

重发使用原来的事件编号，发往现在配置的地址，尝试次数重新计算。确认不再需要时用 `discard`。一次最多 100 条，全部成功或全部不变，两种操作都写入审计。

## 配置变更

哪些字段能在线改，见[配置文件与现行规则](deployment.md#配置文件与现行规则)。并发、配额、时限、令牌、发布公钥和发布审批人都在运行中修改，立即对全部进程生效，不需要重启。

[`policy.py`](../../scripts/domain/policy.py) 使用与 `ops.py` 相同的配置文件。`--revision` 填 `show` 给出的当前修订，没有收到回答时用同一个 `--command` 重试：

```sh
python3 scripts/domain/policy.py /etc/devdesk/ops.json show
python3 scripts/domain/policy.py /etc/devdesk/ops.json set concurrency=32 'limits={"tenant":{"queue":500}}' \
  --revision 4 --reason "月末扩容"
```

- 次序：**先在线改，再改配置文件**。文件里留着旧值不影响运行和重启，提前写上从未生效过的值会让读到它的进程停下。
- 调低 `concurrency` 不中断正在执行的请求。已受理的请求沿用受理时的重试次数和停滞时限。
- 轮换令牌：`issue` 生成新令牌并写入新文件，只把摘要发给 Control。调用方全部换用后，再用 `withdraw-token` 撤销旧令牌。它立即失效，打开着的事件流在 3 秒内结束。撤销过的令牌不能再启用，至少要保留一个有效的管理员令牌。

```sh
python3 scripts/domain/policy.py /etc/devdesk/ops.json issue --principal gateway --role requester \
  --token-file /root/gateway.token --revision 5 --reason "季度轮换"
python3 scripts/domain/policy.py /etc/devdesk/ops.json withdraw-token --token-file /root/gateway-old.token \
  --revision 6 --reason "季度轮换"
```

- 新主体、新角色、新的发布公钥、新的发布审批人，以及为另一名管理员换发令牌，要两名管理员：一人提交后得到提议编号，另一人用自己的令牌执行 `confirm <编号>`。
- 发布公钥：用 `trust` 增加，`distrust` 撤销，影响见[信任方式](releases.md#信任方式)。
- 每次变更都保存修订、时间、提交人、确认人、理由和前后值，`show` 从最近一次开始列出。令牌只保存摘要。
- 只有一名管理员的部署不能在线给出新的权限。在 Control 的配置文件中写好令牌或公钥，再用表所有者的账户接受它，运行中的进程随即采用。配置文件要完整，只把 `database` 换成所有者的连接：

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/adopt.json ./devdesk-host --role migrate --adopt-policy --reason "增加管理员"
```

- `control_policy`：首次启动时登记目标、岗位、依赖等敏感配置的摘要，更换它们仍要走[换代交接](storage-and-recovery.md#五阶段交接)。令牌和发布公钥不再需要。启用它的部署不能用 `--adopt-policy` 接受令牌和公钥。换代交接后，令牌和发布公钥以签署的配置为准：其中没有的被撤销，此前已撤销的不会恢复。计算摘要：

```sh
python3 scripts/domain/catalog.py /etc/devdesk/control.json --policy-digest
```

- OCR 策略：用 `service.providers.update` 在线修改。

### 配置不一致

每个进程每 3 秒重读自己的配置文件，并在规则变化时重新核对。文件里有从未生效过的值，或者只由文件决定的字段与登记不同，这个进程就停止工作：Control 不再接受调用和执行后台任务，Runtime 做完当前步骤后交回请求并停止领取，Adapter 不再发出新的操作。其他进程照常运行。

它在 `/health`、`/ready` 和日志中列出冲突字段名，其他 Control 会触发 `configuration_differs` 告警。修正配置文件或在线采用该值后，进程会在几秒内自动恢复，无需重启；启动时即发现不一致的进程同样保持等待。配置文件无法读取或 JSON 格式无效时，继续沿用上一次生效的配置。

## 证据回流

受管发布会记录哪个版本在哪个岗位和步骤成功、失败或被拒。研发侧用这些事实定位问题，改进后重新发布。生产环境不会自动修改或部署任何内容。

1. 为研发侧发放 `evidence_reader` 令牌，绑定 `namespace`、`tenant`、`project_id`、`service` 和 `position`。它只能读取该岗位的证据页。
2. 停止持有开发数据集的 Host，导入一页证据：

```sh
./devdesk-host --role import-rsi --data "$DEV_DATA" --project-id "$PROJECT_ID" \
  --source "$SOURCE" --evidence page.json --page-digest "$PAGE_DIGEST"
```

3. 需要登记改进事项时附加 `--proposal` 与 `--proposal-sha256`。改进沿用开发侧的评审、验证和批准流程。
4. 新版本按[发布流程](releases.md#受管发布)上线后，用 `status` 中的 `improvements` 查看实际使用和复发情况。

[`sync_evidence.py`](../../scripts/domain/sync_evidence.py) 可以按来源和游标持续导入，配置中的 `paused` 用来暂停。
