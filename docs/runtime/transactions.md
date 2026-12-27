# 业务事务

扣款、库存、发货这类操作发生在外部系统。平台负责记录谁批准了什么、是否已经发出、结果有没有得到证明，以及失败后还能做什么。外部系统负责自己的原子提交、按键防重和查单。

## 三种提交边界

| 范围 | 保证 | 失败后 |
|---|---|---|
| 同一次数据库提交 | 请求状态、业务实体、事件和回执一起生效 | 整体回滚，从上一个检查点重试 |
| 开发 Host 的项目库与服务账本 | 先存意图，项目库提交后凭原命令回执推进服务账本 | 复用项目回执，不会重复写入 |
| 平台与外部系统 | 业务键唯一，每次派发需要许可，结果需要证据 | 先按原键查单，再决定重试或补偿 |

项目不使用跨系统的两阶段提交。

## 声明一个操作

操作写在服务契约的 `transactions` 中，随包签名。处理器只给出业务事实，地址和凭据来自部署配置。

| 字段 | 说明 |
|---|---|
| `target`、`currency` | 逻辑目标与计量单位 |
| `mode` | `compensatable`（可补偿）、`irreversible`（不可逆）或 `atomic`（目标内原子） |
| `batch` | `single`、`independent`（各项独立成败）或 `atomic`（整组提交给一个目标） |
| `key_namespace`、`business_key` | 业务键空间，以及业务键在输入和载荷中的位置。跨包版本保持不变 |
| `payload_schema`、`result_required` | 载荷格式，是否必须取回结果正文 |
| `compensation` | 逆向操作的载荷格式、需要照抄的字段和金额字段。非不可逆操作必须声明 |
| `max_attempts` | 技术重试上限，1 到 32 |
| `saga` | 可选，声明依赖、预留和逆向关系，由适配器自动推进 |

部署方在 `transaction_targets.<操作名>` 中逐项授权：目标必须支持幂等、查单和封闭尝试，并给出 `max_units`。目标的防重记录有时限时，填写 `idempotency_window_ms`。

处理器返回 `transaction` 效果后，Runtime 登记整批计划，请求进入 `blocked` 并释放执行资源。每一项都得到足额生效的证据后，请求带着可信回执重新排队。

开发 Host 没有生产出口凭据，外部操作停在待授权状态。它另外提供 `service.transaction.local`，由操作员审批后在项目库内原子调整本地库存。

## Saga

所有操作都带 `saga`（`version: 2`）时，由适配器按签名的依赖图推进。同一服务的操作要么全部使用 Saga，要么全部不用，并且部署必须配置 `trusted_keys`。

| 动作 | 逆向动作 | 含义 |
|---|---|---|
| `reserve` | `release` | 预留资源，需要 `reservation_ms` |
| `renew` | `release` | 续期预留 |
| `confirm` | `return` | 消费预留 |
| `charge` | `refund` | 收款，`undo_parts` 可声明分笔退款 |
| `record` | `void` | 登记单据 |
| `adjust` | `restore` | 原子调整一组资源 |
| `ship` | 无 | 不可逆，须声明 `accepts_residual` 并由人工处置失败 |
| `refund` | 无 | 对另一个已结束请求的收款退款，见[完成后的退款](#完成后的退款) |

`depends_on` 决定顺序，`hold` 指向所用的预留，`consumes` 指向所用的收款。失败策略 `reverse` 自动进入补偿，`manual` 等待人工处理。

### 完成后的退款

原单结束后退款是一个新请求，使用自己的业务键（退款单号）和审批。操作声明为 `irreversible`，动作 `refund`，`original_pointer` 指向输入中目标的原流水号。平台据此找到原操作，在同一次提交中检查并占用余额：可退金额等于原流水已生效金额，减去所有未被否定的逆向与退款，包括待审批和结果未知的。因此同时到达的申请只有余额内的能登记，其余以 `insufficient_capacity` 失败。退款被目标拒绝后，占用的金额恢复可退。

原单尚未结束时以 `original_unsettled` 拒绝，应改为取消原单。超过原单冻结的目标可逆期时以 `refund_window_closed` 拒绝。审批人用 `audit` 能看到原流水、原金额和剩余可退金额。原单不会因此改变。

### 运行适配器

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/adapter.json ./devdesk-host --role adapter
```

适配器配置在 Runtime 配置基础上增加 `adapter_identity`（`role` 必须是 `adapter`）和按目标索引的 `adapter_keys`，不能包含 `tokens`。只有它持有出站凭据，应使用独立的系统账户。

`saga_targets.<目标>` 固定地址、商户、账户、收款方、业务代次和目标公钥，并附目标签名的能力证书。证书要证明强一致查单、封闭尝试、幂等和异参拒绝，按声明再要求补偿、原子组、分笔退款或预留能力。证书过期或字段不符时，预检和派发都会拒绝。生产目标必须使用 HTTPS。

请求冻结的是目标身份：目标、归属、商户、账户、收款方、绑定、业务代次，以及签名密钥链的第一把公钥。地址、能力和有效期不在其中，因此目标可以续发证书。更换密钥时在 `lineage` 中按先后列出旧公钥，每一项附旧密钥对 `{"version":2,"target","next"}` 的签名，最后一项的 `next` 等于当前 `public_key`。旧密钥签出的迟到回执继续有效，某把密钥泄露时在该项写 `"revoked": true`。身份不同的目标以 `binding_changed` 拒绝，由更早版本写入、只记录整份路由的请求以 `unsupported_ledger_revision` 拒绝。

一次出站的过程：

1. 适配器领取到期任务，重新核对目标授权、审批和预留，提交一次性许可。
2. 消费许可并提交。此时状态为 `sent`，同时排定查单时间。
3. 发出前再核对一次写入世代、授权和期限，然后只发送一次，不重试、不跟随重定向。
4. 校验目标签名后先把回执存入收件箱，再判断其内容并把净额变化写入账本。无法判断的回执连同原因保留在收件箱，不改变账本。
5. 没有收到有效回执时，按原键查单，直到目标给出明确结果。查单不会停止，也不会变成重发。

查单节奏由目标在证书的 `capabilities.probe` 中声明：发出后等待 `after_ms`，按 `pauses_ms` 逐次快速查询，仍无结果时改为每 `idle_ms` 查一次。没有声明的目标按 5.5 秒、0.5/1/2/5/10/30 秒、60 秒处理。进入低频后，`saga_next.escalated` 为 `true`，`handling` 给出责任人，健康检查报 `outcome_unconfirmed`。目标恢复后无需人工介入。`observer` 可以直接补交回执，`admin` 可以用 `extend_probes` 恢复一段快速查询。

目标必须拒绝过期请求，并支持封闭一次尝试。许可消费与网络发送之间没有共同的原子边界，这一段由目标的防重和封闭能力保护。

## 审批、核对与补偿

使用 `POST /transactions/{request_id}`，或在 `/rpc` 上调用 `service.transaction`。请求格式见[事务 Schema](../../schemas/service-transactions.schema.json) 和 `GET /transactions/openapi.json`，JavaScript 客户端见 [`transactions.mjs`](../../sdk/service-client/transactions.mjs)。

- **审批**：`approver` 先用 `audit` 查看冻结的载荷，再按摘要批准。审批人不能是请求的所有者或适配器主体。每一笔正向和逆向操作都要单独批准。审批人失去权限或凭据过期后，尚未发出的批准自动失效，请求重新等待审批，由其他审批人批准同一笔操作。
- **提交证据**：`observer` 用 `submit_evidence` 补交目标签名的凭证。
- **取消**：停止正向派发，未决操作先查单，已生效的部分按原流水补偿。结清前请求保持 `cancelling`。
- **退款被拒或过期**：该笔逆向以「未生效」结束，请求停在 `undo_refused`，由 `admin` 决定。`service.resolve` 的 `replace_undo` 为同一原流水登记一笔新的逆向，可指定金额，仍需单独批准。此后平台不再自动登记这笔原流水的逆向，每一笔都由人决定。
- **残留结案**：`accept_residual` 逐项写明操作键与金额，并注明责任人和原因。金额必须等于账本中尚未收回的数量，结果未知的操作不能这样处理。请求以 `failed` 和 `closed_with_residual` 结束，明细在 `settlement`，队列名额随之释放。

- **暂时的阻碍**：证书过期、目标授权撤回、包被撤销等原因写在 `saga_next.reason`，平台按 1 秒到 1 分钟的间隔自动复查，原因消除后继续，也可以用 `resume` 立即复查。请求超过自身期限时停止并进入补偿。
- **结束后的争议**：请求结束后目标给出矛盾回执时，结果和归档不变，`handling` 给出 `entry_disputed`，由 `admin` 用 `correction` 指定责任人。

任何时刻，未结束的 Saga 请求都有 `saga_next`，写明下一动作 `op`、原因 `reason` 和负责方 `owner`。`owner` 是契约中的团队、`platform`（平台自行推进）、`reviewer`、`operator` 或 `developer`。处理器停住、节点反复失联时也是如此。

重新登记、残留结案和恢复都通过 `/rpc` 的 `service.resolve` 提交，需要当前修订和 `command_id`，决定人不能是请求的所有者。`service.get` 的 `handling` 列出当前原因、责任人和可执行动作。

没有使用 Saga 的操作由自建的执行程序处理，同样可以用 `accept_residual` 处理有争议的金额：以 `worker` 或 `compensator` 领取租约，后续请求带 `X-Lease`，依次执行 `permit`、`dispatch` 和核对。示例见 [`runtime_binding.py`](../../tests/entrypoints/runtime_binding.py)。

## 失败时如何判断

| 已知事实 | 处理方式 |
|---|---|
| 步骤没有提交 | 从上一个检查点重试 |
| 已批准，许可还没有消费 | 重新检查审批与预算，可以撤回 |
| 已发出，结果未知 | 用原键持续查单，久无结果时通知责任人。查无记录不能证明不会迟到，不能换键重发 |
| 已证明未生效，且尝试已封闭 | 在审批、期限和重试次数允许时重新尝试 |
| 已生效，回执没有入账 | 补回原回执后继续，不再执行一次 |
| 确认或续期预留已生效，但回执晚于预留到期，或缺少正文 | 以目标签名的回执为准认定预留已确认，等正文补齐后继续，不产生逆向操作 |
| 已生效，后续步骤失败 | 按依赖倒序补偿，退款不超过原流水的剩余金额 |
| 补偿被拒绝或过期 | 没有退出任何金额。由管理员重新登记逆向，或注明残留金额后结案 |
| 证据冲突 | 停止推进，保留占用和余额，由人工核对 |
| 请求已经完成后出现争议 | 原结果和归档不变，查询结果带 `tx_discrepancy`，另行处置 |

处理超时或断线时，始终沿用原来的 `request_key`、`command_id` 或业务键查询。同一商户或库存被多个部署使用时，必须配置共同的 `arbitration`，见[多服务部署](deployment.md#多服务部署)。
