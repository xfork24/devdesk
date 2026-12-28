# Agent 执行端

`devdesk-host --role agent` 执行 `waiting_agent` 的轮次。它按岗位绑定的主体领取，在容器里运行 Pi，通过自己的网关访问模型，把工具调用和交付送回 Control。岗位、工具和审批的规则见[能力绑定](capabilities.md#agent-岗位)。

一个进程服务一个部署作用域和一个主体。多开进程或机器就能互相接替，不需要选主。

## 组成与权限

| 部分 | 能接触什么 |
|---|---|
| 执行进程，账户 `devdesk-agent` | Control 的公开接口和自己的令牌，模型凭据，自己的容器运行时。没有数据库与对象存储的凭据 |
| Agent 容器 | 岗位说明、本轮输入、工具说明和模型的回答。没有网络、挂载、模型凭据、服务令牌和本轮授权（`grant`），根文件系统只读，去掉全部能力，内存 1 GiB、1 个 CPU、128 个进程 |
| 容器运行时，账户 `devdesk-agent-containers` | rootless Podman，与 Runtime 执行处理器的那一个分开，两边互相访问不到 |

容器里的模型客户端只能把请求写到标准输出，由执行进程里的网关决定是否发送。网关：

- 自己拼出地址，只发送 `POST`，只到配置的服务商地址和方法，模型名必须与配置一致，字段用白名单，输出上限不超过 `max_output_tokens`，服务商自带的联网等工具一律拒绝。
- 不跟随重定向，不自动重试，不换模型。
- 每次发送前先调用 `service.agent.send` 登记，得到许可才发出第一个字节。结束后用 `service.agent.settle` 登记结果与用量，回答与它的登记在同一个事务中保存。
- 不把内容和凭据写进日志。日志只有请求编号、状态和错误码。

容器启动后先报告它看到的内存、CPU、进程数、能力、网络和可写目录，与要求不符时以 `sandbox_unconfined` 停止，这时还没有交给它任何业务内容。

## 配置

`/etc/devdesk/agent.json`，属于 root，权限 `600`：

```json
{
  "controls": ["https://control-a.example", "https://control-b.example"],
  "token": "<角色为 agent 的令牌，至少 32 字节>",
  "project_id": "<项目>", "service": "<公开服务 ID>", "version": 1,
  "image": "sha256:<镜像 ID>",
  "containers": { "socket": "/run/devdesk-agent-containers/engine.sock", "directory": "/var/lib/devdesk-agent/turns" },
  "models": {
    "<岗位绑定或候选里的模型标识>": {
      "endpoint": "https://<服务商>/v4",
      "protocol": "openai-completions",
      "name": "<服务商的模型名>",
      "credential": "<密钥>",
      "context_window": 128000,
      "max_output_tokens": 8000,
      "prices": { "input": 600000, "cached": 110000, "output": 2200000 }
    }
  }
}
```

全部字段见[字段表](configuration.md#executor)。用 `--role preflight --config 文件 --for agent` 一次找出这份配置的全部错误。

| 字段 | 说明 |
|---|---|
| `controls` | 同一个 Control 集群的地址，连不上时换下一个。成员服务写到 `/services/<别名>`。除本机地址外必须是 HTTPS |
| `control_ca`、模型的 `ca` | 私有证书机构的 PEM 文件路径，文件要让 `devdesk-agent` 能读 |
| `image` | 按内容指定，`sha256:…` 或 `名称@sha256:…` |
| `parallel_turns` | 同时执行的轮次，默认 1。等待审批不占用 |
| `protocol` | `openai-completions`（`/chat/completions`）或 `anthropic-messages`（`/v1/messages`），路径接在 `endpoint` 后面 |
| `credential` | 只有本机不需要凭据的模型服务可以省略 |
| `call_ms` | 一次模型调用的时限，默认 90000。一轮授权最长 120 秒，剩余时间不够再调用一次时，执行端保存进展并交给下一轮。`grant_ms` 应比它长 20 秒以上，否则单次调用的时间会被缩短 |
| `metrics` | 可选，在单独的地址提供[指标](operations.md#指标)，字段见[监控与告警字段](deployment.md#监控与告警字段) |
| `prices` | 每百万 token 的价格，单位与 `budget_micros` 相同。不写就不能核对费用，只记 token |

部署配置里的岗位要把 `principal` 指到这个令牌的主体，需要时加 `instructions`（岗位说明，交给模型）。执行端没有配置某个模型时，把该轮退回并报告 `model_missing`，不会换用别的模型。

## 安装

先按[部署](deployment.md#在-linux-上安装)运行 `install.sh`，它会建立两个账户、目录和单元。然后：

1. 构建镜像，输出的编号前加 `sha256:` 就是配置里的 `image`。构建要访问 Docker Hub 和 npm，也可以在别处构建后用 `podman load` 导入。

```sh
podman --url unix:///run/devdesk-agent-containers/engine.sock build --quiet \
  /opt/devdesk/scripts/domain/deploy/agent-image
```

2. 写 `/etc/devdesk/agent.json`。
3. 单元默认只能访问本机，用 `systemctl edit devdesk@agent` 放行 Control 与服务商的地址（`IPAddressAllow=`）。服务商的地址会变化时，经过一个固定地址的出口。
4. 检查并启动。自检运行一次容器、查询一次 Control、连接一次服务商的端口，不调用模型：

```sh
/opt/devdesk/scripts/domain/deploy/check-node.py --role agent
systemctl enable --now devdesk@agent
```

## 到 Control 的连接

执行进程对 `http://127.0.0.1` 和 `http://[::1]` 使用本地连接池。每个目标最多保留 8 条空闲连接，30 秒到期。其他地址和自定义 CA 的 HTTPS 仍由 curl 建连。两条路径均不跟随跳转，建连上限 3 秒，Control 单次应答上限 64 MiB。传输层不自动重发。应答丢失时由执行端在原期限内用同一命令标识重试。这不改变模型网关的计费核对规则。

## 一轮怎样进行

1. 长轮询 `/service/feed`，有变化时用 `service.agent.waiting` 查询自己能领取的轮次。内置执行端传 `paged: true`，每页检查至多 200 轮，只返回可领取项。只要返回的 `after` 非空，即使本页为空或全在本地退避，有空位就带原游标继续。每页都重新检查身份与当前绑定，领取时仍须取得租约。扫完后按各页最早的 `next_at`、本地退避到期时间或新事件唤醒。未分页调用保留原有全队列唤醒语义。
2. 领取，启动容器，把说明、输入、之前各轮的进展和工具交给模型。
3. 模型调用工具时执行进程转给 Control。模型调用 `deliver` 时先在本地核对 Spec，不符合就把原因告诉模型，由它改正。
4. 工具返回等待审批时，删除容器，保存进展并让出这一轮。等待没有期限，不占名额，不计入 `max_turns`。审批人决定后收到通知，再领取下一轮，先用原来的参数完成已批准的写入，再继续。
5. 请求取消、主体被撤权、换代或授权到期时，删除容器，之后什么都不发送。取消在一秒左右生效，撤权在 5 秒左右生效。

停机时不再发起新的模型调用，已经发出的调用等它结束，然后保存进展并让出，或退回没有花费的轮次。`TimeoutStopSec` 要长于 `call_ms` 加 30 秒。

## 执行端丢失之后

授权到期后，由轮次里的登记决定谁可以继续。登记由 Control 在授权有效时写入请求记录的 `round.model_calls` 和 `round.progress`，授权过期后不能再添加，所以过期时的内容就是证明。

| 登记的内容 | 处理 |
|---|---|
| 没有调用，或每次调用都没有送达、被服务商在处理前拒绝 | 证明 `no_model_call`。其他执行端自动重做这一轮 |
| 每次调用都有结果，并且最后一次的回答已经保存 | 证明 `answers_recorded`。其他执行端从保存的位置继续，已经付费的交付直接提交 |
| 有调用已经许可但没有结果，或结果不明 | 停在原处，报警 `agent_turn_unresolved`，由管理员处理 |
| 执行端没有逐次登记（领取时没有 `recorded: true`） | 同上 |

判断一次调用是否送达只看传输：连接没有建立就是没有送达。HTTP 3xx、4xx（408 除外）、503 和 529 视为处理前的拒绝，不计费。其他 5xx、超时、中断和不完整的回答都算结果不明。

管理员到服务商的控制台核对后，用 `service.agent.reconcile` 处理，附上 `evidence`。`resume_checkpoint` 从已保存的进展继续，`close_without_retry` 结束请求。

## 模型服务的故障

没有产生费用的失败会退回这一轮，不计入 `max_turns`，退还预留，按 10 秒起翻倍、最长 10 分钟的间隔重试，服务商给出 `Retry-After` 时按它的时间。请求人在 `last_step_error` 看到原因：

| 错误码 | 含义 | 处理 |
|---|---|---|
| `model_rate_limited` | 429 | 等待，或提高服务商配额 |
| `model_unavailable` | 连不上、503、529 | 检查网络与 `IPAddressAllow` |
| `model_refused` | 其他 4xx | 检查凭据、模型名和额度 |
| `model_missing` | 执行端没有这个模型 | 补上配置并重启执行端 |
| `budget_exceeded` | 岗位预算用完 | 调整 `budget_micros` |
| `executor_failed` | 容器没有启动、意外退出，或客户端的请求被网关拒绝 | 看 `journalctl -u devdesk@agent` |

模型已经作答但交付不符合 Spec 时，请求以 `delivery_rejected` 结束，`detail` 说明不符之处，`note` 说明模型停止原因（例如 `max_tokens`）。已产生计费的模型回复不会自动重新请求。

## 费用

预留由 `agent_providers` 管理。每次发送前，网关已经计到的费用达到预留时，先补足差额并再预留一次估价，预算不够就停在 `budget_exceeded`，不发送。轮次结束时按预留与实际计数中较大的一个入账，`agent_cost` 记录里有 token 数、费用和是否超出预留（`exceeded`）。

## 观察

`service.health` 的 `agents`：

| 字段 | 含义 |
|---|---|
| `held`、`waiting` | 正在执行中与等待领取的轮次数 |
| `oldest_waiting_ms` | 等待最久的可领取轮次耗时（毫秒）；持续增长通常说明无可用执行端 |
| `waiting_for_approval` | 正在等待人工审批写入的轮次数 |
| `unresolved`、`unresolved_total` | 等待管理员核对的轮次明细（最早 32 条）与总数，对应告警 `agent_turn_unresolved` |
| `set_back`、`set_back_total` | 因故障退回待重试的轮次明细（退回次数最多的 32 条）与总数；连续退回 3 次以上触发告警 `agent_model_failing` |

时间线里的相关事件：`agent.model_call`、`agent.model_answered`、`agent.released`、`agent.resumed`。

## 已知限制

- 执行端使用 Pi 1.6.0，其余五种 Harness 没有接入。容器里没有命令行、文件和联网工具，Agent 只有岗位定义的工具。
- 一次模型调用不能长于一轮授权（120 秒）减去启动和登记的时间。
- 模型的回答在完整到达后才交给 Agent，没有逐字的过程展示。
