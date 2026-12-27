# 部署

一个 Control 或 Runtime 配置对应一个部署作用域：一个环境（`namespace`）、一个租户、一个项目、一个公开服务和一个契约版本。多个服务可以共用进程，见[多服务部署](#多服务部署)。

作用域是逻辑隔离，应用账户能访问同一数据库内的全部作用域。不同客户的数据要用独立的数据库和存储桶分开。

## 准备依赖

| 依赖 | 要求 |
|---|---|
| PostgreSQL | 一个可写端点。已验证版本为 17。客户端使用 `NoTls`，跨机连接须走受保护的隧道或代理。`LISTEN/NOTIFY` 和预备语句需要会话级连接，连接池代理不能用事务模式 |
| 对象存储 | S3 兼容，区域固定为 `us-east-1`。HTTP 端点只允许 `127.0.0.1`，其余须用 HTTPS |
| Docker | Runtime 执行 ESM 处理器时需要。处理器在固定摘要的 Node 镜像中运行，Host 不会自动拉取，要[提前准备](#启动) |
| 领域 SDK 与 Python | 使用材料处理时，用 `DEVDESK_SDK` 指向 `sdk/domain`，用 `DEVDESK_PYTHON` 指定装好依赖的解释器 |
| curl | Adapter 出站与对象存储访问使用系统 `curl` |

承接已有业务时，先停止旧入口受理，结清在途调用和外部流水，再导入业务数据。项目没有提供把开发数据集转换成生产检查点的工具，领域包也不携带开发数据。

## 编写配置

用环境变量 `DEVDESK_CLUSTER_CONFIG` 指向一个 JSON 文件。Unix 下文件必须是普通文件，权限不能对组和其他用户开放（`0600`），不接受符号链接。

```json
{
  "namespace": "<环境>",
  "tenant": "<租户>",
  "project_id": "<项目>",
  "service": "<公开服务 ID>",
  "version": 1,
  "generation": "<写入世代，唯一随机串>",
  "database": "postgresql://<用户>:<口令>@127.0.0.1:<端口>/<库>",
  "bucket": "https://<S3 主机>/<桶>",
  "access": "<访问 ID>",
  "secret": "<访问密钥>",
  "digest": "<ZIP 的 SHA-256>",
  "packages": { "<ZIP 的 SHA-256>": "/绝对路径/service.zip" },
  "tokens": {
    "<至少 32 字节的随机令牌>": { "principal": "<主体>", "role": "requester", "auth_epoch": 1 }
  }
}
```

### 通用字段

| 字段 | 说明 |
|---|---|
| `namespace`、`tenant` | 共同确定存储作用域。同一作用域的所有角色必须一致 |
| `generation` | 写入世代。数据库中的世代不同或已关闭时，所有写入被拒绝 |
| `digest`、`packages` | 基准包摘要，以及摘要到本机绝对路径的映射。各机器路径可以不同，字节必须一致 |
| `mirror` | 第二份对象存储，字段为 `bucket`、`access`、`secret`。写入要求两份都成功，读取时可从另一份补写 |
| `lease_ms` | 调用租约时长，默认 30000，取值限制在 1000 到 120000 |
| `node`、`host_id` | 进程标签和稳定主机标识。进程身份会附加启动时生成的 UUID |
| `durability` | 可选的严格主备校验，见[数据库换主](storage-and-recovery.md#数据库换主) |
| `stop_drain_ms`、`stop_grace_ms` | 停机时限，默认 5000 和 30000。Control 先报告未就绪并等待前者，再用后者处理完已有请求。Runtime 用后者等待当前步骤 |
| `stall_ms`、`agent_stall_ms`、`approval_warning_ms` | 步骤停滞、Agent 等待和审批等待的告警门槛 |
| `limits` | 按 `tenant`、`project`、`service` 设置 `queue`、`running`、`micros`、`bytes` 上限。`bytes` 计已预留和已固定的对象，对象回收后立即释放 |
| `connections` | 每个存储作用域同时使用的业务事务连接数，默认 8，用到时才打开。续租、健康探测和独占作用域的写入另有连接，每个进程对每个数据库还有两个连接：一个收通知，一个发通知并检查待办。各进程的总数不要超过数据库的 `max_connections` |

Runtime 主配置的 `parallel_requests` 是一个进程同时执行的请求数，默认 1，由 `runtime_pool` 中的全部服务共用。包声明了 `limits.concurrency` 的服务，在一个进程内不超过该数。

包信任、发布、能力和事务相关字段分别见[发布与升级](releases.md)、[能力绑定](capabilities.md)和[业务事务](transactions.md)。

### Control 专用字段

| 字段 | 说明 |
|---|---|
| `tokens` | 令牌到主体与角色的映射。可加 `expires_at`（毫秒时间戳） |
| `bootstrap` | 设为 `true` 时建立运行时表并登记作用域，需要数据库所有者的连接。只在空库的首个 Control 上使用一次。已有的库要先[升级表结构](storage-and-recovery.md#升级表结构) |
| `queue_limit`、`concurrency`、`retry_limit` | 调度策略，默认 1000、64、8。[首次启动后固定](#首次启动后固定的配置) |
| `web_root` | Web Core 构建目录的绝对路径。设置后可打开管理页 `/cluster.html` |
| `webhook` | 整个部署的单一回调目标，字段为 `url` 和 `secret` |
| `control_policy` | 首次启动时登记敏感配置的摘要，此后配置不一致的 Control 拒绝启动。目标路由只计入身份，续发证书不算变化。更换摘要要走换代交接 |
| `paused` | 部署时就停止受理，之后不能改。日常暂停和恢复用[运维工具](operations.md#运维工具) |

### 首次启动后固定的配置

首个 Control 把下列配置登记到数据库，之后任何进程的配置与登记值不同都会拒绝启动。目前没有在线修改的方法，要在初始化前定好。

| 配置 | 核对的角色 | 不一致时的错误 |
|---|---|---|
| `project_id`、`service`、`version`、`transaction_only`、`managed_release`、`trusted_keys`，以及非受管部署的 `digest` | 全部 | `scope_mismatch` |
| `limits`、`arbitration`、`dependencies`、`delegators`、`durability.system_id`、`locality_ms`、`stall_ms`、`agent_stall_ms`、`approval_warning_ms`、`paused` | 全部 | `coordination_mismatch` |
| 是否配置 `mirror` | 全部 | `mirror_policy_mismatch` |
| `queue_limit`、`concurrency`、`retry_limit` | Control | `scheduler_policy_mismatch` |
| `release_routing`、`release_approvers`、`release_builds`、`transaction_targets` | 受管发布的 Control | `release_policy_mismatch` |
| `control_policy` 覆盖的令牌、Webhook、目标、岗位、依赖和信任配置 | 设置了该字段的 Control | `control_policy_drift` |

Runtime 和 Adapter 的配置也要写上前三行中用到的字段，取值与 Control 相同。需要更换这些配置时，用新的作用域重新部署。`control_policy` 的摘要可以在[换代交接](storage-and-recovery.md#数据库换主)的第三阶段更换。

### 角色

令牌按职责分开发放，一个主体不要兼任执行与审批。

| 角色 | 可以做什么 |
|---|---|
| `requester` | 上传、提交、查询和取消自己的请求，回答问题，下载最终文件 |
| `reviewer`、`approver` | 回答指派给该角色的交互。`approver` 还负责会签、事务和工具审批 |
| `agent` | 领取、执行和交付自己岗位的 Agent 轮次 |
| `signal` | 向等待外部信号的步骤提交事实 |
| `worker`、`observer`、`compensator` | 事务执行、提交观察证据、执行补偿 |
| `admin` | 发布、策略、诊断、撤权和差异处置 |
| `evidence_reader` | 只能从 `/release` 读取指定岗位的改进证据 |

撤权使用 `service.access.revoke`，它把该主体的授权代次加一，旧令牌在所有副本上立即失效。新令牌的 `auth_epoch` 填返回的新代次。

## 启动

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/control.json ./devdesk-host --role control --port 4318
```

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/runtime.json ./devdesk-host --role runtime
```

1. 首个 Control 用 `bootstrap: true` 初始化空库，健康后去掉该字段再启动其他副本。
2. 在每个 Runtime 节点拉取处理器镜像，确认 Docker 可用后再启动 Runtime。它使用相同的作用域和世代，去掉 `tokens`、`webhook`、`web_root`。
3. 使用 Saga 时再启动 `--role adapter`，配置见[业务事务](transactions.md#运行适配器)。

处理器镜像的固定摘要写在 [`worker.rs`](../../crates/adapters/src/domain_packages/worker.rs) 的 `IMAGE_REFERENCE`，也可以从开发 Host 的 `GET /capabilities` 读取 `worker.image`：

```sh
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

一个 Runtime 进程缺省一次执行一个请求，`parallel_requests` 可以调高。每个请求有自己的线程、租约和处理器，一个请求失去执行权不影响其他请求，停机和节点故障时每个请求都会完成当前步骤或交还。处理步骤耗时较长时，调高并发或增加进程都能提高吞吐。轻量步骤的瓶颈在数据库写入，提高得有限，见[本机测量](../plans/domain-service-runtime/HARDENING.md#m3扩容与数据保留)，独占机器上的曲线尚未测得。

Control 只监听 `127.0.0.1`。`GET /live` 表示进程存活，`GET /health` 返回 200 表示能在当前世代写数据库。健康检查不覆盖对象存储和包。Runtime 节点的状态见 `service.health` 的 `runtimes`。

用一次提交确认链路可用：

```sh
curl -fsS http://127.0.0.1:4318/rpc \
  -H "Authorization: Bearer $REQUESTER_TOKEN" -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","id":1,"method":"service.submit","params":{"project_id":"<项目>","service":"<服务>","version":1,"request_key":"smoke-1","interaction_mode":"none","input":{}}}'
```

`input` 须符合该服务的 `input_schema`。提交成功表示已受理。网络中断后用相同的 `request_key` 和输入重发，会取回原回执。接口清单见 [HTTP、RPC 与事件参考](../design/reference/rpc.md)，客户端见 [`sdk/service-client`](../../sdk/service-client/index.mjs)。

## 网关与进程管理

[`scripts/domain/deploy/`](../../scripts/domain/deploy/) 提供三份模板：

- [`devdesk@.service`](../../scripts/domain/deploy/devdesk@.service)：按角色实例化的 systemd 单元，用 `LoadCredential` 注入配置，默认只放行本机网络。停止时只向 Host 发送 `SIGTERM`，由它结束自己的处理器。模板没有给服务账户 Docker 权限，并且启用了 `PrivateTmp`。Runtime 把处理器文件从临时目录挂进容器，所以要授予 Docker 访问权限，并用 `TMPDIR` 指向 Docker 守护进程能看到的目录。
- [`devdesk-evidence.service`](../../scripts/domain/deploy/devdesk-evidence.service)：改进证据的增量同步。
- [`haproxy.cfg`](../../scripts/domain/deploy/haproxy.cfg)：两台 Control 的负载均衡示例，关闭自动重试，以 `/health` 摘除故障节点。

TLS 终结、限流、跨机隧道和出口白名单由部署方提供。网关不要自动重试写请求。

## 多服务部署

**一个 Control 端口提供多个服务。** 主配置的 `catalog` 把别名映射到其他 Control 配置文件的绝对路径，最多 63 个。主服务的路径不变，成员服务挂在 `/services/<别名>` 下。`GET /catalog` 只列出该令牌有权发现的入口。启动时会逐个打开成员，任何一个成员的配置、数据库或包有问题，整个进程都无法启动。成员配置不能再带 `catalog`，作用域和服务身份不能重复。切换前先做只读比较：

```sh
python3 scripts/domain/catalog.py /etc/devdesk/next.json --against /etc/devdesk/control.json
```

**一个 Runtime 进程执行多个服务。** 主配置的 `runtime_pool` 列出其他 Runtime 配置的绝对路径，最多 63 个。调度按租户、项目、服务轮转领取。成员配置不能带 `tokens`。

**跨包调用。** 调用方用 `dependencies` 声明目标服务的版本、摘要、项目、环境和传输方式，用 `delegate_files` 给出目标的私有配置。目标用 `delegators` 反向授权。`transport` 为 `local` 时两个作用域在同一数据库，子请求与父步骤一起提交。为 `outbox` 时按稳定键重复投递到另一个数据库。子请求只能做计算，不能写业务实体、发起人工交互或再次委托。实现见 [`delegation.rs`](../../crates/host/src/cluster/delegation.rs)。

**共享同一商户或库存。** 相关部署必须使用同一个数据库，并配置相同的 `arbitration`（`system_id`、`database`、`space`、`targets`），由唯一索引裁定业务键和目标流水的归属。两个独立数据库各记一份账，无法防止重复扣款。
