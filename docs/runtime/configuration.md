# 配置检查与字段表

每个生产进程读取一个 JSON 文件，由环境变量 `DEVDESK_CLUSTER_CONFIG` 指定。文件的格式由 [`runtime-deployment.schema.json`](../../schemas/runtime-deployment.schema.json) 定义，编辑器可以直接用它提示字段。怎样编写见[部署](deployment.md#编写配置)。

## 检查一份配置

启动前用下面的命令检查。它读取文件和其中引用的本机文件，不连接数据库、对象存储或任何地址，也不写入。

```sh
./devdesk-host --role preflight --config /etc/devdesk/runtime.json --for runtime
./devdesk-host --role preflight --config /etc/devdesk/runtime.json --for runtime --json
```

`--for` 是使用这份配置的角色：`control`、`runtime`、`adapter`、`agent`（Agent 执行端）、`migrate`（只有 `database` 的迁移配置），以及 `peer`（被其他部署委托的配置）。命令要用能读取该文件和领域包的账户运行。

一次列出全部问题，按字段路径排序，给出期望的内容和现在的内容。`catalog`、`runtime_pool` 与 `delegate_files` 指向的配置一并检查：

```text
/etc/devdesk/runtime.json（runtime）：3 处错误
  错误  lease_ms  invalid_value
        期望：整数，1000 到 120000
        现在：200
  错误  leese_ms  unknown_field
        期望：可能是 lease_ms
        现在：不认识的字段
  错误  tokens  field_of_another_role
        期望：只写在 control 的配置中
        现在：写在 runtime 的配置中
```

| 问题 | 含义 |
|---|---|
| `unknown_field` | 字段名写错，或写错了位置 |
| `missing_field` | 缺少必填的内容 |
| `invalid_value` | 类型、范围或格式不对 |
| `field_of_another_role` | 这个角色不使用的字段，或只能写在主配置中的字段 |
| `conflict` | 单独看正确，与其他字段或领域包放在一起不成立 |
| `file` | 引用的文件不能读取，或内容不对 |

有错误时退出码为 1，只有提醒时为 0。`--json` 输出 `ok`、`errors`、`warnings`、`files` 和 `findings`，`findings` 的每一项有 `file`、`role`、`path`、`severity`、`problem`、`expected`、`found`。

报告不显示任何文本值，只说明长度，因为密钥可能写错了位置。令牌在路径中以 SHA-256 的前 12 位出现，与 `service.policy` 列出的摘要相同。

这项检查不能发现只有连接后才知道的问题，例如口令错误、数据库中的世代不同，或配置与[现行规则](deployment.md#配置文件与现行规则)矛盾。领域包与配置的完整核对见[预检](releases.md#预检)，预检的输出用 `configuration` 列出目标配置中写错的字段。节点环境由 [`check-node.py`](../../scripts/domain/deploy/check-node.py) 检查。

## 启动时的检查

Control、Runtime、Adapter 和 Agent 执行端启动时做同样的检查，每个问题在日志中写一行 `configuration.finding`。它们不会使原来能启动的部署停止：不认识的字段、不使用的字段和被忽略的值只记录，仍按原来的方式处理。原来就不能启动的配置照常拒绝，原因之外的其他问题也已写在日志里。启动时不检查引用的证书、名单和领域包的细节，它们由使用它们的代码报告。

## 字段表

下面的表由 Schema 生成，修改 Schema 后运行 `python3 scripts/check/check-docs.py --write`。没有写默认值的可选字段，不写时没有对应的功能。

<!-- deployment-fields:start -->

### Deployment

Control、Runtime 与 Adapter 的配置。`x-roles` 写明哪个角色使用这个字段，没有该标记的字段三个角色都使用。

| 字段 | 角色 | 类型与取值 | 说明 |
|---|---|---|---|
| `namespace` | 全部 | 非空文本，最多 512 字节 | 必填。环境。与 `tenant` 共同确定存储作用域，同一作用域的所有进程必须一致 |
| `tenant` | 全部 | 非空文本，最多 512 字节 | 必填。租户 |
| `project_id` | 全部 | 非空文本，最多 512 字节 | 必填。项目 |
| `service` | 全部 | 非空文本，最多 512 字节 | 必填。公开服务的 ID |
| `version` | 全部 | 整数，不小于 1 | 必填。公开服务的契约版本 |
| `generation` | 全部 | 非空文本，最多 512 字节 | 必填。写入世代，唯一的随机串。数据库中的世代不同或已关闭时，所有写入被拒绝 |
| `node` | 全部 | 非空文本 | 进程在日志和节点列表中的名称。缺省使用角色名 |
| `host_id` | 全部 | 非空文本 | 稳定的主机标识，用于 `locality_ms` |
| `database` | 全部 | PostgreSQL 地址，例如 postgresql://用户:口令@主机:5432/库?sslmode=verify-full | 必填。PostgreSQL 地址，加密方式由其中的 `sslmode` 与 `sslrootcert` 决定 |
| `connections` | 全部 | 整数，不小于 1 | 每个数据库的工作连接数。同一进程中取各配置的最大值。默认 `8` |
| `durability` | 全部 | [Durability](#durability) | 何时算“已确认”，以及数据库由谁换主。不写时启动、检查和健康检查都给出 `durability_off` |
| `bucket` | 全部 | https://&lt;主机>/&lt;桶>，或本机的 http://127.0.0.1:&lt;端口>/&lt;桶>，不带凭据和参数 | 必填。对象存储的桶地址 |
| `access` | 全部 | 非空文本 | 对象存储的访问 ID。凭据来自 `object_store` 时不写 |
| `secret` | 全部 | 非空文本 | 对象存储的访问密钥。凭据来自 `object_store` 时不写 |
| `object_store` | 全部 | [ObjectStore](#objectstore) | 对象存储的区域、证书、临时凭据、时限和分段大小 |
| `mirror` | 全部 | [Mirror](#mirror) | 第二份对象存储。写入要求两份都成功 |
| `digest` | 全部 | 64 位小写十六进制的 SHA-256 | 基准包的摘要，必须是 `packages` 中的一项 |
| `packages` | 全部 | 映射，每一项为以 / 开头的绝对路径 | 包的摘要到本机绝对路径的映射 |
| `lease_ms` | 全部 | 整数，1000 到 120000 | 调用租约的时长。默认 `30000` |
| `stop_grace_ms` | Control、Runtime | 整数，不小于 0 | 停止时，执行中的请求最多还有多久完成当前步骤。默认 `30000` |
| `stop_drain_ms` | Control | 整数，不小于 0 | 停止时，先保持监听多久，让负载均衡摘除本节点。默认 `5000` |
| `metrics` | 全部 | [Metrics](#metrics) | 在单独的地址提供指标。只写在主配置中 |
| `trusted_keys` | 全部 | 数组，每一项为[PublisherKey](#publisherkey) | 首批发布公钥。设置后，包必须带有其中一把公钥的签名 |
| `authorized_digests` | 全部 | 数组，每一项为64 位小写十六进制的 SHA-256 | 显式授权的包摘要。设置后，不在其中的包被拒绝 |
| `revoked_digests` | 全部 | 数组，每一项为64 位小写十六进制的 SHA-256 | 已撤销的包摘要 |
| `strict_trust` | 全部 | 布尔 | 没有发布公钥时，摘要必须出现在 `authorized_digests` 中 |
| `withdrawals_file` | 全部 | 以 / 开头的绝对路径 | 实时撤销名单，权限 `600` 的 JSON 文件，每次检查都重读 |
| `require_execution_v1` | 全部 | 布尔 | 拒绝没有声明 `execution_v1` 的旧包 |
| `capability_snapshot` | 全部 | [CapabilitySnapshot](#capabilitysnapshot) | 本部署提供的能力。包声明了 `execution_v1` 时必须有 |
| `managed_release` | 全部 | 布尔 | 使用受管发布 |
| `protocol` | 全部 | `1`、`2` | 受管发布的协议版本，使用 `managed_release` 时必填 |
| `release_routing` | 全部 | 以 / 开头的 JSON 指针，最多 256 个字符 | 灰度分组所用的输入字段，写成 JSON 指针 |
| `release_builds` | Control | 映射，每一项为数组，每一项为64 位小写十六进制的 SHA-256 | 提高协议下限时允许的 Host 程序摘要，按协议版本列出 |
| `release_approvers` | Control | 映射，每一项为数组，每一项为非空文本，最多 512 字节 | 各发布操作由哪些主体决定，按操作名列出。缺省时每个管理员都可以决定 |
| `node_expiry_ms` | Control | 整数，不小于 30000 | 受管发布中，节点失联多久后视为已移除。缺省不自动移除 |
| `transaction_only` | Control | 布尔 | 只提供事务端点，没有领域包 |
| `transaction_targets` | 全部 | 映射，每一项为[TransactionTarget](#transactiontarget) | 目标系统对每个事务操作的能力，按操作名列出 |
| `arbitration` | 全部 | [Arbitration](#arbitration) | 共享同一商户或库存的部署共同使用的裁定空间 |
| `saga_targets` | 全部 | 映射，每一项为[SagaTarget](#sagatarget) | Saga 目标的地址、身份和能力证书，按目标名列出 |
| `adapter_identity` | Adapter | [AdapterIdentity](#adapteridentity) | 适配器的主体。Adapter 必填 |
| `adapter_keys` | Adapter | 映射，每一项为32 到 512 个可见 ASCII 字符 | 每个目标的出站凭据，按目标名列出。Adapter 必填 |
| `adapter_ca` | Adapter | 以 / 开头的绝对路径 | 目标系统证书的自有 CA，PEM 文件 |
| `dependencies` | 全部 | 映射，每一项为[Dependency](#dependency) | 可以委托的其他部署，按服务列出 |
| `delegate_files` | 全部 | 映射，每一项为以 / 开头的绝对路径 | 被委托部署的私有配置，按服务列出绝对路径 |
| `delegators` | 全部 | 映射，每一项为[Delegator](#delegator) | 允许哪些作用域委托到本部署，按 `[namespace, tenant]` 的摘要列出 |
| `internal_services` | 全部 | 映射，每一项为[InternalService](#internalservice) | 授权同一个包内的私有服务，按服务列出 |
| `agents` | 全部 | 映射，每一项为[AgentBinding](#agentbinding) | Agent 岗位的执行主体、模型和工具，按岗位列出 |
| `agent_providers` | 全部 | 映射，每一项为[AgentProvider](#agentprovider) | 岗位可选的模型和费用上限，按岗位列出 |
| `agent_inventory` | 全部 | 映射，每一项为整数，不小于 0 | Agent 工具可以改动的资源及其初始数量 |
| `role_skills` | 全部 | 映射，每一项为[RoleSkill](#roleskill) | 批准的岗位技能，按内容摘要列出 |
| `ocr` | 全部 | [Ocr](#ocr) | 识别的开关、并发、费用上限和候选 |
| `ocr_connections` | 全部 | 映射，每一项为[OcrConnection](#ocrconnection) | 远程识别服务的私有连接，按提供方列出 |
| `limits` | 全部 | [Limits](#limits) | 按租户、项目、服务汇总的配额 |
| `concurrency` | Control | 整数，1 到 65536 | 整个服务同时执行的请求数。默认 `64` |
| `queue_limit` | Control | 整数，1 到 1000000 | 未结束的请求数上限。默认 `1000` |
| `retry_limit` | Control | 整数，0 到 100 | 一个步骤最多重试几次。默认 `8` |
| `stall_ms` | 全部 | 整数，100 到 86400000 | 一个步骤多久没有进展算停滞。默认 `300000` |
| `agent_stall_ms` | 全部 | 整数，100 到 86400000 | 一个 Agent 岗位多久没有交付算停滞。默认 `1800000` |
| `approval_warning_ms` | 全部 | 整数，100 到 2592000000 | 审批多久没有人答复时告警。默认 `86400000` |
| `locality_ms` | 全部 | 整数，0 到 2000 | 请求优先留给原主机多久 |
| `paused` | 全部 | 布尔 | 部署时就停止受理，之后不能改 |
| `recovery_only` | Control、Adapter | 布尔 | 只结清已有的请求，不加载领域包。Runtime 不能使用 |
| `retention` | Control | [Retention](#retention) | 历史保留多久。缺省不删除任何内容 |
| `tokens` | Control | 映射，每一项为[Token](#token) | 令牌到主体与角色的映射。Control 必填 |
| `bootstrap` | Control | 布尔 | 建立运行时表并登记作用域。只在空库的首个 Control 上使用一次 |
| `listen` | Control | 本机的 IP 地址，不接受主机名 | 监听的地址。默认 `127.0.0.1` |
| `web_root` | Control | 以 / 开头的绝对路径 | Web Core 构建目录，设置后提供管理页 `/cluster.html` |
| `subscriptions` | Control | 整数，1 到 2305843009213693951 | 该租户在一个 Control 进程中最多同时保持多少条事件流。默认 `64` |
| `webhook` | Control | [Webhook](#webhook) | 整个部署的单一回调目标 |
| `alerts` | Control | [Alerts](#alerts) | 告警推送的接收方 |
| `control_policy` | Control | 对象 | 首次启动时登记敏感配置的摘要，此后配置不一致的 Control 不工作。内容由部署方定义，例如 `{"version": 1}` |
| `catalog` | Control | 映射，每一项为以 / 开头的绝对路径 | 同一端口上的其他服务，别名到 Control 配置的绝对路径。只写在主配置中 |
| `parallel_requests` | Runtime | 整数，不小于 1 | 一个 Runtime 进程同时执行的请求数，由它的全部服务共用。只有主配置中的值有效。默认 `1` |
| `parallel_children` | Runtime | 整数，不小于 0 | 一个 Runtime 进程中，除了请求自己的位置以外，同时运行多少个私有子请求的处理器。不写时等于 CPU 核数，0 表示一个请求的子请求轮流执行。只有主配置中的值有效 |
| `runtime_pool` | Runtime | 数组，每一项为以 / 开头的绝对路径 | 同一进程执行的其他服务，列出 Runtime 配置的绝对路径。只写在主配置中 |
| `containers` | Runtime | [Containers](#containers) | 本节点的容器运行时。只写在主配置中 |
| `saga_fixture` | 全部 | 布尔 | 只用于测试：允许目标使用本机的 HTTP 地址 |
| `scheduler_fixture` | 全部 | 布尔 | 只用于测试：标明这是调度测试的数据库 |

### Executor

Agent 执行端 `--role agent` 的配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `controls` | 数组，每一项为文本 | 必填。同一个 Control 集群的地址，连不上时换下一个 |
| `control_ca` | 以 / 开头的绝对路径 | Control 证书的自有 CA，PEM 文件 |
| `token` | 32 到 4096 个可见 ASCII 字符 | 必填。角色为 `agent` 的令牌 |
| `project_id` | 非空文本，最多 512 字节 | 必填。项目 |
| `service` | 非空文本，最多 512 字节 | 必填。公开服务的 ID |
| `version` | 整数，不小于 1 | 必填。公开服务的契约版本 |
| `node` | 文本 | 进程在日志中的名称。缺省使用主机名 |
| `image` | sha256:&lt;64 位十六进制>，或 名称@sha256:&lt;64 位十六进制> | 必填。Agent 容器的镜像，按内容指定 |
| `containers` | [Containers](#containers) | 执行端自己的容器运行时 |
| `models` | 映射，每一项为[Model](#model) | 必填。可以使用的模型，按岗位绑定或候选里的模型标识列出 |
| `parallel_turns` | 整数，不小于 1 | 同时执行的轮次。默认 `1` |
| `metrics` | [Metrics](#metrics) | 在单独的地址提供指标 |

### Owner

`--role migrate` 的配置：只读取 `database`。`--adopt-policy` 另外使用整份 Control 配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `database` | PostgreSQL 地址，例如 postgresql://用户:口令@主机:5432/库?sslmode=verify-full | 必填。数据库所有者的地址 |

### Durability

由指名的时间线与备库，或由高可用管理器保证已确认的记录不丢失。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `system_id` | 非空文本 | 必填。数据库系统标识 |
| `timeline` | 8 位十六进制的时间线，例如 00000001 | 主库的时间线。没有管理器时必填 |
| `standby` | 由字母、数字和下划线组成的备库名 | 同步备库的名称。没有管理器时必填 |
| `manager` | [Manager](#manager) | 高可用管理器。设置后不写 `timeline` 和 `standby` |

### ObjectStore

一份对象存储除地址和固定密钥以外的设置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `region` | 由字母、数字和连字符组成的区域名 | 签名使用的区域。默认 `us-east-1` |
| `authority` | 以 / 开头的绝对路径 | 自有 CA 的 PEM 文件。缺省使用系统 `curl` 信任的 CA |
| `session_token` | 非空文本 | 与 `access`、`secret` 配套的会话令牌 |
| `credentials_file` | 以 / 开头的绝对路径 | 会过期的凭据所在的 JSON 文件，权限 `600`，每次请求前读取 |
| `credentials_command` | 数组，每一项为文本 | 输出同样 JSON 的程序及其参数 |
| `stall_ms` | 整数，不小于 1000 | 多久没有任何数据往来就放弃。默认 `30000` |
| `part_bytes` | 整数，不小于 5242880 | 超过这个大小的文件分段上传，每段为这个大小。缺省整体上传 |

### Mirror

第二份对象存储。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `bucket` | https://&lt;主机>/&lt;桶>，或本机的 http://127.0.0.1:&lt;端口>/&lt;桶>，不带凭据和参数 | 必填。桶地址，不能与主存储相同 |
| `access` | 非空文本 | 访问 ID |
| `secret` | 非空文本 | 访问密钥 |
| `object_store` | [ObjectStore](#objectstore) | 这一份的区域、证书、临时凭据、时限和分段大小 |

### Metrics

一个进程的指标地址。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `port` | 整数，0 到 65535 | 必填。端口。同一台机器上的每个进程要用不同的端口 |
| `listen` | 本机的 IP 地址，不接受主机名 | 监听的地址。不是本机地址时必须设置 `token`。默认 `127.0.0.1` |
| `token` | 至少 32 个字符的密钥 | 抓取时用 `Authorization: Bearer` 携带，至少 32 个字符 |

### PublisherKey

一把发布公钥。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `key_id` | 非空文本 | 必填。公钥的名称，不能重复 |
| `publisher` | 非空文本 | 必填。发布者 |
| `public_key` | 32 字节的 Base64，共 44 个字符 | 必填。Ed25519 公钥 |
| `added_at` | 整数，不小于 0 | 必填。登记的时间，毫秒时间戳 |

### CapabilitySnapshot

部署提供的能力快照。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 固定为 `1` | 必填。格式版本 |
| `source` | 非空文本 | 必填。快照来源 |
| `expires_at` | 整数，不小于 0 | 必填。到期时间，毫秒时间戳 |
| `grants` | 数组，每一项为文本 | 提供的能力，逐项列出 |
| `deny` | 数组，每一项为文本 | 从中排除的能力 |
| `revoked` | 布尔 | 整份快照已撤销 |

### TransactionTarget

目标系统执行一个事务操作的能力。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `target` | 非空文本，最多 512 字节 | 必填。逻辑目标 |
| `currency` | 非空文本，最多 512 字节 | 必填。计量单位 |
| `key_namespace` | 非空文本，最多 512 字节 | 必填。业务键空间 |
| `idempotent` | 布尔 | 必填。相同的键只生效一次 |
| `lookup` | 布尔 | 必填。可以按键查单 |
| `close_attempt` | 布尔 | 必填。可以封闭一次尝试 |
| `compensate` | 布尔 | 必填。支持补偿 |
| `atomic` | 布尔 | 必填。支持目标内的原子组 |
| `result_lookup` | 布尔 | 必填。可以取回结果正文 |
| `max_units` | 整数，不小于 1 | 必填。一次操作的金额或数量上限 |
| `idempotency_window_ms` | 整数，不小于 1 | 目标保留键多久。缺省表示一直保留 |

### Arbitration

业务键与目标流水的共同裁定空间。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `space` | 非空文本，最多 512 字节 | 必填。裁定空间的名称 |
| `system_id` | 非空文本，最多 512 字节 | 必填。所在数据库的系统标识 |
| `database` | 非空文本，最多 512 字节 | 必填。所在数据库的库名 |
| `targets` | 数组，每一项为文本 | 必填。本部署可以使用的目标 |

### SagaTarget

目标的路由和它签名的能力证书，由目标方给出。完整格式见 `target-protocol.schema.json` 的 `Route`。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `target` | 非空文本，最多 512 字节 | 必填。目标，与它在 `saga_targets` 中的名称相同 |
| `scope` | 非空文本，最多 512 字节 | 必填。归属 |
| `merchant` | 非空文本，最多 512 字节 | 必填。商户 |
| `account` | 非空文本，最多 512 字节 | 必填。账户 |
| `recipient` | 非空文本，最多 512 字节 | 必填。收款方 |
| `binding` | 非空文本，最多 512 字节 | 必填。绑定 |
| `generation` | 整数，不小于 1 | 必填。业务代次 |
| `url` | 非空文本，最多 512 字节 | 必填。目标的地址，生产中必须使用 HTTPS |
| `public_key` | 32 字节的 Base64，共 44 个字符 | 必填。目标当前的签名公钥 |
| `proof` | 非空文本 | 必填。证书的 Base64 |
| `signature` | 非空文本 | 必填。对证书的签名，Base64 |
| `lineage` | 数组，每一项为对象 | 更换过的签名公钥，按先后列出 |

### AdapterIdentity

适配器在账本中的主体。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。主体 |
| `role` | 固定为 `"adapter"` | 必填。固定为 `adapter` |
| `auth_epoch` | 整数，不小于 1 | 授权代次。默认 `1` |
| `expires_at` | 整数，不小于 0 | 到期时间，毫秒时间戳 |

### Dependency

被委托的部署。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 整数，不小于 1 | 必填。契约版本 |
| `digest` | 64 位小写十六进制的 SHA-256 | 必填。基准包的摘要 |
| `project_id` | 非空文本，最多 512 字节 | 必填。项目 |
| `namespace` | 非空文本，最多 512 字节 | 必填。环境 |
| `transport` | `local`、`outbox` | 必填。`local`：同一数据库，与父步骤一起提交。`outbox`：投递到另一个数据库 |

### Delegator

一个可以委托到这里的作用域。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `service` | 非空文本，最多 512 字节 | 必填。委托方的服务 |
| `project_id` | 非空文本，最多 512 字节 | 必填。委托方的项目 |
| `compute` | 固定为 `true` | 必填。固定为 `true`，子请求只能做计算 |

### InternalService

对一个私有服务的授权。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 整数，不小于 1 | 必填。契约版本 |
| `relay` | 数组，每一项为文本 | 它的哪些角色的问题可以转交给调用方 |

### AgentBinding

一个岗位由谁执行。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。执行主体，与 `tokens` 中角色为 `agent` 的主体相同 |
| `model` | 非空文本，最多 512 字节 | 必填。模型标识 |
| `max_turns` | 整数，1 到 32 | 最多多少轮。等待审批和没有花费的轮次不计入。默认 `8` |
| `grant_ms` | 整数，1000 到 120000 | 一轮授权的时长。默认 `120000` |
| `instructions` | 文本 | 岗位说明，随领取交给执行端 |
| `tools` | 映射，每一项为对象 | 岗位可以使用的工具，按名称定义 |

### AgentProvider

一个岗位的模型候选。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `budget_micros` | 整数，不小于 0 | 必填。岗位的费用上限，百万分之一货币单位 |
| `candidates` | 数组，每一项为[AgentCandidate](#agentcandidate) | 必填。候选，最多 64 个 |

### RoleSkill

一项岗位技能。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `role` | 非空文本，最多 512 字节 | 必填。岗位，须在 `agents` 中 |
| `instructions` | 非空文本，最多 8192 字节 | 必填。技能正文 |

### Ocr

识别策略的初始值，运行后在线修改。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `enabled` | 布尔 | 必填。是否允许识别 |
| `concurrency` | 整数，1 到 64 | 必填。同时进行的识别数 |
| `budget_micros` | 整数，不小于 0 | 必填。费用上限，百万分之一货币单位 |
| `selection` | 对象 | 选择条件，只能在包声明的范围内收窄 |
| `candidates` | 数组，每一项为[OcrCandidate](#ocrcandidate) | 候选，最多 4 个 |

### OcrConnection

一个远程识别服务的连接。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `kind` | `ocr_model`、`vision_llm` | 必填。种类 |
| `model` | 非空文本，最多 512 字节 | 必填。模型 |
| `revision` | 非空文本，最多 512 字节 | 必填。修订 |
| `region` | 非空文本，最多 512 字节 | 必填。区域 |
| `deployment` | `external`、`local` | 必填。部署位置 |
| `capabilities` | 数组，每一项为文本 | 必填。能力 |
| `cost_micros` | 整数，不小于 0 | 必填。单价，百万分之一货币单位 |
| `package_digest` | 64 位小写十六进制的 SHA-256 | 必填。可以使用这个连接的包 |
| `endpoint` | https:// 地址，本机可用 http://，不带凭据和参数 | 必填。服务地址。远程必须使用 HTTPS |
| `receipt_public_key` | 32 字节的 Base64，共 44 个字符 | 必填。核对计费回执的公钥 |
| `credential_env` | 以 DEVDESK_OCR_KEY_ 开头的变量名 | 保存凭据的环境变量名 |
| `allow_external` | 布尔 | 允许发送到外部服务 |
| `allow_full_image` | 布尔 | 允许发送整图 |
| `allowed_rects` | 数组，每一项为数组，每一项为数字 | 允许发送的裁剪区域 |
| `allowed_sha256` | 数组，每一项为64 位小写十六进制的 SHA-256 | 只允许发送这些图片 |
| `contract` | 非空文本，最多 512 字节 | 能力契约 |
| `provider` | 非空文本，最多 512 字节 | 提供方 |
| `healthy` | 布尔 | 当前是否可用 |
| `available` | 整数，不小于 0 | 可同时使用的数量 |
| `latency_ms` | 整数，不小于 0 | 延迟 |

### Limits

各级配额。同一组的部署应填写相同的值。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `tenant` | [Meters](#meters) | 整个租户 |
| `project` | [Meters](#meters) | 整个项目 |
| `service` | [Meters](#meters) | 这个服务 |

### Retention

已结束的请求保留多久。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `revision` | 整数，不小于 1 | 必填。策略修订，修改任何字段都要加一 |
| `finished_ms` | 整数，不小于 1 | 必填。完整历史在线保留多久 |
| `repeat_ms` | 整数，不小于 1 | 必填。重复提交在多长时间内仍返回原回执 |
| `objects_ms` | 整数，不小于 1 | 从未被引用的上传多久后清理。缺省不清理 |
| `signing_key` | 32 字节的 Base64，共 44 个字符 | 必填。清理声明的签名私钥，32 字节 Ed25519 种子的 Base64 |

### Token

一个令牌代表谁。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。主体 |
| `role` | `requester`、`reviewer`、`approver`、`agent`、`signal`、`worker`、`observer`、`compensator`、`admin`、`evidence_reader` | 必填。角色 |
| `auth_epoch` | 整数，不小于 1 | 授权代次。撤权后填返回的新代次。默认 `1` |
| `expires_at` | 整数，不小于 0 | 到期时间，毫秒时间戳 |
| `position` | 非空文本，最多 512 字节 | `evidence_reader` 可以读取的岗位 |
| `namespace` | 非空文本，最多 512 字节 | `evidence_reader` 的环境 |
| `tenant` | 非空文本，最多 512 字节 | `evidence_reader` 的租户 |
| `project_id` | 非空文本，最多 512 字节 | `evidence_reader` 的项目 |
| `service` | 非空文本，最多 512 字节 | `evidence_reader` 的服务 |

### Webhook

回调目标。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `url` | https:// 开头、使用公网域名的地址 | 必填。公网的 HTTPS 地址，使用域名 |
| `secret` | 至少 32 个字符的密钥 | 必填。签名密钥，至少 32 个字符 |

### Alerts

告警的接收方。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `url` | https:// 地址 | 接收地址。与 `secret` 都不写时使用 `webhook` 的地址和密钥 |
| `secret` | 至少 32 个字符的密钥 | 签名密钥，至少 32 个字符 |
| `private` | 布尔 | 接收方在内网 |
| `ca` | 以 / 开头的绝对路径 | 内网接收方的自有 CA，PEM 文件 |

### Containers

本节点的 rootless 容器运行时。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `socket` | 以 / 开头的绝对路径 | 必填。容器运行时的套接字 |
| `directory` | 以 / 开头的绝对路径 | 必填。交给容器挂载的文件所在的目录，属于运行本进程的账户 |

### Model

一个模型服务。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `endpoint` | 非空文本 | 必填。服务商的地址，到方法路径之前 |
| `protocol` | `openai-completions`、`anthropic-messages` | 必填。接口协议 |
| `name` | 非空文本 | 必填。服务商的模型名 |
| `credential` | 最多 4096 个可见 ASCII 字符 | 密钥。只有本机不需要凭据的服务可以省略 |
| `ca` | 以 / 开头的绝对路径 | 服务商证书的自有 CA，PEM 文件 |
| `context_window` | 整数，不小于 1 | 必填。上下文长度，token |
| `max_output_tokens` | 整数，不小于 1 | 必填。一次回答的上限，token，不超过 `context_window` |
| `call_ms` | 整数，不小于 1 | 一次模型调用的时限。默认 `90000` |
| `prices` | [Prices](#prices) | 价格。不写就只记 token，不核对费用 |

### Manager

替换主库的管理器。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `kind` | 固定为 `"patroni"` | 必填。管理器的种类 |
| `cluster` | 非空文本 | 必填。Patroni 的 `scope` |
| `members` | 数组，每一项为成员的 REST 地址，例如 https://db1:8008，不带路径和凭据 | 必填。全部成员的 REST 地址 |
| `authority` | 以 / 开头的绝对路径 | 成员证书的自有 CA，PEM 文件 |

### AgentCandidate

一个可选的模型。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `contract` | 非空文本，最多 512 字节 | 必填。能力契约 |
| `capabilities` | 数组，每一项为文本 | 必填。能力 |
| `deployment` | `external`、`local`、`process` | 必填。部署位置 |
| `provider` | 非空文本，最多 512 字节 | 必填。提供方 |
| `model` | 非空文本，最多 512 字节 | 必填。模型 |
| `revision` | 非空文本，最多 512 字节 | 必填。修订 |
| `region` | 非空文本，最多 512 字节 | 必填。区域 |
| `healthy` | 布尔 | 必填。当前是否可用 |
| `available` | 整数，不小于 0 | 必填。可同时使用的数量 |
| `cost_micros` | 整数，不小于 0 | 必填。单价，百万分之一货币单位 |
| `latency_ms` | 整数，不小于 0 | 必填。延迟 |
| `authorized` | 布尔 | 部署方已批准。不为 `true` 的候选不会被选用 |
| `idempotency_secs` | 整数，不小于 0 | 防重期限，秒 |
| `reconcilable` | 布尔 | 可以事后核对 |
| `quality` | [Quality](#quality) | 质量评测 |

### OcrCandidate

一个识别候选的公开信息。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `contract` | 非空文本，最多 512 字节 | 必填。能力契约 |
| `capabilities` | 数组，每一项为文本 | 必填。能力 |
| `deployment` | `external`、`local` | 必填。部署位置 |
| `provider` | 非空文本，最多 512 字节 | 必填。提供方 |
| `model` | 非空文本，最多 512 字节 | 必填。模型 |
| `revision` | 非空文本，最多 512 字节 | 必填。修订 |
| `region` | 非空文本，最多 512 字节 | 必填。区域 |
| `healthy` | 布尔 | 必填。当前是否可用 |
| `available` | 整数，不小于 0 | 必填。可同时使用的数量 |
| `cost_micros` | 整数，不小于 0 | 必填。单价，百万分之一货币单位 |
| `latency_ms` | 整数，不小于 0 | 必填。延迟 |
| `kind` | `local_model`、`ocr_model`、`vision_llm` | 必填。种类 |
| `quality` | [Quality](#quality) | 质量评测 |

### Meters

一级配额，至少一项。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `queue` | 整数，不小于 0 | 未结束的请求数 |
| `running` | 整数，不小于 0 | 持有有效租约的请求数 |
| `bytes` | 整数，不小于 0 | 已固定对象的总大小 |
| `micros` | 整数，不小于 0 | OCR 与 Agent 的预留费用 |

### Prices

每百万 token 的价格，百万分之一货币单位。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `input` | 整数，不小于 0 | 必填。输入 |
| `cached` | 整数，不小于 0 | 必填。命中缓存的输入 |
| `output` | 整数，不小于 0 | 必填。输出 |

### Quality

一次质量评测的摘要。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `samples` | 整数，不小于 1 | 必填。样本数 |
| `passed` | 整数，不小于 0 | 必填。通过数 |
| `measured_at` | 整数，不小于 0 | 必填。评测时间，秒 |
| `expires_at` | 整数，不小于 0 | 必填。有效期，秒 |
| `evidence_sha256` | 64 位小写十六进制的 SHA-256 | 必填。评测报告的摘要 |

<!-- deployment-fields:end -->
