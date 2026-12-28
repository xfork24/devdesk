# 日常运维

## 健康检查

| 检查 | 含义 |
|---|---|
| `GET /live` | 进程存活 |
| `GET /health` | 该服务能在当前世代写主库。失败时正文给出 `reason`。超时 1.4 秒，每个服务最多 16 个并发探测 |
| `GET /ready` | 该进程至少有一个服务可用，正文为服务总数和可用数 |
| `service.health`（admin） | 请求计数、停滞、租约过期、归档积压、未结交易、节点与构建摘要。`runtimes` 列出各节点能否执行，`blocked_requests` 与 `failing_jobs` 列出停住的请求和持续失败的后台任务。`retention` 给出[清理](storage-and-recovery.md#保留与清理)的进度和暂不清理的请求 |
| `POST /release` 的 `status` | 各版本的就绪节点，以及仍被在途请求引用的版本 |
| `/cluster.html` | [审批与运维页面](#审批与运维页面)，需要配置 `web_root` |

负载均衡用 `/health` 摘除 Control。一个端口提供多个服务时改用 `/ready`，否则主服务的数据库停机会让其他服务一起被摘除。各服务的状态用 `/services/<别名>/health` 单独检查。Runtime 与 Adapter 没有 HTTP 端口，靠进程管理器和 `service.health` 观察。节点缺少什么，用 [`check-node.py`](../../scripts/domain/deploy/check-node.py) 一次查清，它只读取，不修改。

`service.health` 的 `alerts` 取值：

| 告警 | 含义 |
|---|---|
| `queue_full` | 未结束的请求达到 `queue_limit` |
| `node_unusable`、`no_usable_node` | 有节点不能运行处理器，或全部节点都不能。`runtimes` 中的 `code` 说明原因：`docker_daemon_unavailable`（容器运行时没有应答）、`worker_image_missing`、`container_engine_privileged`（以 root 运行）、`sandbox_unconfined`（没有落实隔离限制） |
| `step_retrying` | 有步骤已连续重试 3 次以上 |
| `service_unavailable` | 同一 Control 的其他服务不可用，`unavailable_services` 列出别名、原因和开始时间 |
| `expired_lease` | 有请求的租约过期，尚未被接管 |
| `blocked_request` | 有请求停在 `blocked` |
| `stalled`、`model_overdue`、`approval_overdue` | 步骤、Agent 或审批超过告警门槛 |
| `agent_turn_unresolved` | 有 Agent 轮次的执行端丢失，而且可能已经计费。`agents.unresolved` 列出请求和原因，核对后用 `service.agent.reconcile` 处理 |
| `agent_model_failing` | 有轮次因模型服务的故障退回 3 次以上，原因见 `agents.set_back` 和[模型服务的故障](agent-executor.md#模型服务的故障) |
| `transaction_overdue`、`settlement_review` | 交易长时间未结、存在争议 |
| `outcome_unconfirmed` | 目标迟迟不确认一笔操作，平台在低频查单 |
| `transaction_blocked`、`compensation_failed` | 业务操作或补偿停在需要人工决定的地方，原因见请求的 `handling` |
| `peer_unreachable` | 跨包委托的投递失败 |
| `object_degraded` | 有对象没有在两份存储中都核对无误，或一份存储没有应答。恢复后自动补写并解除，日志给出原因 |
| `archive_failing` | 有归档已连续失败 3 次以上 |
| `archive_lag` | 归档积压超过 30 秒 |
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
| `cancelling` | 有未结清的外部操作，按[业务事务](transactions.md#审批核对与补偿)处理 |

不要用重新提交来唤醒请求，也不要直接修改数据库记录。

离线核对某一步的裁定时，从归档事件取出检查点：

```sh
./devdesk-host --role preflight --replay checkpoint.json
```

它重新计算该步的裁定，不调用处理器、模型或业务目标。

## 事件与 Webhook

`service.events` 和 `/service/events` 按请求续读，`/service/feed` 按作用域游标续读。Webhook 只投递需要答复、完成、失败和取消四类事件，最多尝试 8 次。同一事件可能投递多次，接收方用 `X-DevDesk-Delivery` 去重并校验签名。通知不能代替业务目标的回执。

## 配置变更

改配置前先查[首次启动后固定的配置](deployment.md#首次启动后固定的配置)，其中的字段改动后进程无法启动。

- 令牌：写入新令牌并重启 Control，再用 `service.access.revoke` 撤销旧代次。
- `control_policy`：启用后令牌也被固定，每次轮换都要走[换代交接](storage-and-recovery.md#数据库换主)。不启用时，系统不核对各副本的令牌和目标配置，由部署工具保证一致。计算摘要：

```sh
python3 scripts/domain/catalog.py /etc/devdesk/control.json --policy-digest
```

- OCR 策略：用 `service.providers.update` 在线修改。
- 签名公钥：用 `withdrawals_file` 的 `key_ids` 撤销，不需要重启。新增公钥见[信任方式](releases.md#信任方式)。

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
