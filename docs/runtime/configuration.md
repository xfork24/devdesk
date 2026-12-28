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
        现在：未识别的字段
  错误  tokens  field_of_another_role
        期望：只写在 control 的配置中
        现在：写在 runtime 的配置中
```

| 问题 | 含义 |
|---|---|
| `unknown_field` | 未识别的字段（拼写错误或放错了层级） |
| `missing_field` | 缺少必填字段 |
| `invalid_value` | 字段类型、取值范围或格式不合法 |
| `field_of_another_role` | 当前角色不使用该字段，或该字段只能写在主配置中 |
| `conflict` | 字段单独校验通过，但与其他字段或领域包契约存在冲突 |
| `file` | 引用的本地文件无法读取，或内容格式不合法 |

有错误时退出码为 1，只有提醒时为 0。`--json` 输出 `ok`、`errors`、`warnings`、`files` 和 `findings`，`findings` 的每一项有 `file`、`role`、`path`、`severity`、`problem`、`expected`、`found`。

报告不显示任何文本值，只说明长度，因为密钥可能写错了位置。令牌在路径中以 SHA-256 的前 12 位出现，与 `service.policy` 列出的摘要相同。

这项检查不能发现只有连接后才知道的问题，例如口令错误、数据库中的世代不同，或配置与[现行规则](deployment.md#配置文件与现行规则)矛盾。领域包与配置的完整核对见[预检](releases.md#预检)，预检的输出用 `configuration` 列出目标配置中写错的字段。节点环境由 [`check-node.py`](../../scripts/domain/deploy/check-node.py) 检查。

## 启动时的检查

Control、Runtime、Adapter 和 Agent 执行端启动时会执行同样的检查，并在日志中为每项问题输出一条 `configuration.finding`。该检查不会中断原本即可启动的部署：未识别的字段、其他角色的字段以及被忽略的值仅记日志并沿用既有行为；原本就无法启动的配置仍照常拒绝，并在日志中一并列出其他配置问题。启动阶段不校验引用的证书、撤销名单和领域包内部细节，由实际使用它们的模块负责报错。

## 字段表

下表由 `schemas/runtime-deployment.schema.json` 自动生成，修改 Schema 后运行 `python3 scripts/check/check-docs.py --write` 同步。未标注默认值的可选字段留空时表示不启用对应功能。

<!-- deployment-fields:start -->

### Deployment

Control、Runtime 与 Adapter 共用的部署配置。`x-roles` 标明专用角色，未标注则三个角色均使用。

| 字段 | 角色 | 类型与取值 | 说明 |
|---|---|---|---|
| `namespace` | 全部 | 非空文本，最多 512 字节 | 必填。环境标识。与 `tenant` 共同构成存储作用域，同一作用域内所有进程必须一致 |
| `tenant` | 全部 | 非空文本，最多 512 字节 | 必填。租户标识，与 `namespace` 共同划分存储作用域 |
| `project_id` | 全部 | 非空文本，最多 512 字节 | 必填。所属项目 ID |
| `service` | 全部 | 非空文本，最多 512 字节 | 必填。公开领域服务的 ID |
| `version` | 全部 | 整数，不小于 1 | 必填。公开领域服务的契约版本号 |
| `generation` | 全部 | 非空文本，最多 512 字节 | 必填。写入世代（唯一随机标识，用于防止旧节点或脑裂节点继续写入）。若数据库当前世代不匹配或已关闭，将拒绝所有写入 |
| `node` | 全部 | 非空文本 | 进程在日志和节点列表中的展示名称；未设置时默认使用角色名 |
| `host_id` | 全部 | 非空文本 | 稳定的主机标识，配合 `locality_ms` 用于请求亲和调度 |
| `database` | 全部 | PostgreSQL 地址，例如 postgresql://用户:口令@主机:5432/库?sslmode=verify-full | 必填。PostgreSQL 连接地址，TLS 加密与校验策略由其中的 `sslmode` 和 `sslrootcert` 决定 |
| `connections` | 全部 | 整数，不小于 1 | 每个数据库的工作连接池大小；同一进程承载多个配置时取最大值。默认 `8` |
| `durability` | 全部 | [Durability](#durability) | 数据持久化确认策略与主备切换方式。未配置时，启动、配置检查和健康检查均提示 `durability_off` |
| `bucket` | 全部 | https://&lt;主机>/&lt;桶>，或本机的 http://127.0.0.1:&lt;端口>/&lt;桶>，不带凭据和参数 | 必填。对象存储桶地址 |
| `access` | 全部 | 非空文本 | 对象存储访问密钥 ID（Access Key）。若凭据由 `object_store` 提供则不要填写 |
| `secret` | 全部 | 非空文本 | 对象存储访问密钥（Secret Key）。若凭据由 `object_store` 提供则不要填写 |
| `object_store` | 全部 | [ObjectStore](#objectstore) | 对象存储的区域、CA 证书、临时凭据、超时与分段上传配置 |
| `mirror` | 全部 | [Mirror](#mirror) | 镜像对象存储配置（双写模式，写入时要求主存储与镜像均成功） |
| `digest` | 全部 | 64 位小写十六进制的 SHA-256 | 基准领域包 ZIP 的 SHA-256 摘要，必须在 `packages` 映射中存在 |
| `packages` | 全部 | 映射，每一项为以 / 开头的绝对路径 | 领域包 SHA-256 摘要到本机 ZIP 绝对路径的映射 |
| `lease_ms` | 全部 | 整数，1000 到 120000 | 单个请求执行租约的时长（毫秒）。默认 `30000` |
| `stop_grace_ms` | Control、Runtime | 整数，不小于 0 | 优雅停机宽限时长（毫秒）：收到停止信号后，等待执行中的请求完成当前步骤的最长时间。默认 `30000` |
| `stop_drain_ms` | Control | 整数，不小于 0 | 停机摘流等待时长（毫秒）：Control 标记未就绪后继续保持监听的时间，供负载均衡器摘除本节点。默认 `5000` |
| `metrics` | 全部 | [Metrics](#metrics) | 独立监听地址的 Prometheus 指标配置（仅主配置生效） |
| `trusted_keys` | 全部 | 数组，每一项为[PublisherKey](#publisherkey) | 初始受信任的发布者公钥列表。配置后，仅接受由列表中公钥签名的领域包 |
| `authorized_digests` | 全部 | 数组，每一项为64 位小写十六进制的 SHA-256 | 显式放行的领域包摘要白名单。配置后，不在列表中的包将被拒绝 |
| `revoked_digests` | 全部 | 数组，每一项为64 位小写十六进制的 SHA-256 | 已撤销的领域包摘要黑名单 |
| `strict_trust` | 全部 | 布尔 | 严格信任模式：未配置发布公钥时，领域包摘要必须出现在 `authorized_digests` 中 |
| `withdrawals_file` | 全部 | 以 / 开头的绝对路径 | 实时撤销名单 JSON 文件的绝对路径（权限须为 `0600`，每次检查实时重读） |
| `require_execution_v1` | 全部 | 布尔 | 是否拒绝未声明 `execution_v1` 能力清单的旧版领域包 |
| `capability_snapshot` | 全部 | [CapabilitySnapshot](#capabilitysnapshot) | 本部署环境提供的能力授权快照。领域包声明 `execution_v1` 时必填 |
| `managed_release` | 全部 | 布尔 | 是否启用受管发布（支持分发、预备、灰度与回退） |
| `protocol` | 全部 | `1`、`2` | 受管发布使用的协议版本，启用 `managed_release` 时必填 |
| `release_routing` | 全部 | 以 / 开头的 JSON 指针，最多 256 个字符 | 灰度分组依据的请求输入字段（JSON 指针格式） |
| `release_builds` | Control | 映射，每一项为数组，每一项为64 位小写十六进制的 SHA-256 | 提升协议下限时允许运行的 Host 二进制摘要白名单，按协议版本分组 |
| `release_approvers` | Control | 映射，每一项为数组，每一项为非空文本，最多 512 字节 | 各类发布操作指定的审批主体列表，按操作名映射；未配置时任意管理员均可审批 |
| `node_expiry_ms` | Control | 整数，不小于 30000 | 受管发布中，Runtime 节点失联超过该时长（毫秒）后自动视为已下线；未配置时不自动移除 |
| `transaction_only` | Control | 布尔 | 是否以纯事务模式运行（仅暴露事务管理端点，不加载领域包） |
| `transaction_targets` | 全部 | 映射，每一项为[TransactionTarget](#transactiontarget) | 外部目标系统对各事务操作的能力声明，按操作名映射 |
| `arbitration` | 全部 | [Arbitration](#arbitration) | 共享同一商户或库存的多个部署共用的业务键与流水裁定空间 |
| `saga_targets` | 全部 | 映射，每一项为[SagaTarget](#sagatarget) | Saga 目标系统的路由地址、身份与能力证书，按目标名映射 |
| `adapter_identity` | Adapter | [AdapterIdentity](#adapteridentity) | Adapter 在事务账本中的操作主体身份（Adapter 必填） |
| `adapter_keys` | Adapter | 映射，每一项为32 到 512 个可见 ASCII 字符 | 访问各外部目标系统的出站密钥，按目标名映射（Adapter 必填） |
| `adapter_ca` | Adapter | 以 / 开头的绝对路径 | 校验目标系统 TLS 证书所用的自有 CA（PEM 文件路径） |
| `dependencies` | 全部 | 映射，每一项为[Dependency](#dependency) | 允许跨部署委托的下游服务配置，按服务 ID 映射 |
| `delegate_files` | 全部 | 映射，每一项为以 / 开头的绝对路径 | 被委托下游部署的私有配置文件绝对路径，按服务 ID 映射 |
| `delegators` | 全部 | 映射，每一项为[Delegator](#delegator) | 允许向本部署发起委托的上游作用域白名单，以 `[namespace, tenant]` 摘要为键 |
| `internal_services` | 全部 | 映射，每一项为[InternalService](#internalservice) | 同包内私有子服务的调用授权，按服务 ID 映射 |
| `agents` | 全部 | 映射，每一项为[AgentBinding](#agentbinding) | Agent 岗位的执行主体、模型、轮次与工具绑定，按岗位名映射 |
| `agent_providers` | 全部 | 映射，每一项为[AgentProvider](#agentprovider) | 各 Agent 岗位可选的模型候选与费用上限，按岗位名映射 |
| `agent_inventory` | 全部 | 映射，每一项为整数，不小于 0 | 允许 Agent 工具修改的受控资源及其初始数量 |
| `role_skills` | 全部 | 映射，每一项为[RoleSkill](#roleskill) | 已批准加载的 Agent 岗位技能正文，按内容摘要映射 |
| `ocr` | 全部 | [Ocr](#ocr) | OCR 识别的开关、并发数、费用预算与候选配置 |
| `ocr_connections` | 全部 | 映射，每一项为[OcrConnection](#ocrconnection) | 远程 OCR 服务的私有连接配置，按提供方映射 |
| `limits` | 全部 | [Limits](#limits) | 按租户、项目、服务层级设置的并发、队列、存储与费用配额 |
| `concurrency` | Control | 整数，1 到 65536 | 当前服务全局同时执行的请求数上限。默认 `64` |
| `queue_limit` | Control | 整数，1 到 1000000 | 未结束（排队及执行中）请求的总数上限。默认 `1000` |
| `retry_limit` | Control | 整数，0 到 100 | 单个步骤的最大自动重试次数。默认 `8` |
| `stall_ms` | 全部 | 整数，100 到 86400000 | 单个步骤无进展超过该时长（毫秒）后触发停滞告警。默认 `300000` |
| `agent_stall_ms` | 全部 | 整数，100 到 86400000 | Agent 岗位无交付超过该时长（毫秒）后触发停滞告警。默认 `1800000` |
| `approval_warning_ms` | 全部 | 整数，100 到 2592000000 | 人工审批超过该时长（毫秒）未响应时触发告警。默认 `86400000` |
| `locality_ms` | 全部 | 整数，0 到 2000 | 请求优先保留给原主机（`host_id`）领取的亲和窗口时长（毫秒） |
| `paused` | 全部 | 布尔 | 是否在初始化时即暂停受理新请求（设定后不可通过配置修改） |
| `recovery_only` | Control、Adapter | 布尔 | 仅恢复模式：只结清已有在途请求，不加载领域包（Runtime 不可使用） |
| `retention` | Control | [Retention](#retention) | 已结束请求的历史与对象保留时长策略；未配置时不自动清理 |
| `tokens` | Control | 映射，每一项为[Token](#token) | 访问令牌到主体与角色的映射（Control 必填） |
| `bootstrap` | Control | 布尔 | 设为 `true` 时初始化运行时数据表并登记作用域，需数据库所有者连接；仅在空库首次启动 Control 时使用一次 |
| `listen` | Control | 本机的 IP 地址，不接受主机名 | HTTP 服务监听的 IP 地址（不接受主机名）。默认 `127.0.0.1` |
| `web_root` | Control | 以 / 开头的绝对路径 | Web Core 构建产物目录的绝对路径；配置后提供集群管理页 `/cluster.html` |
| `subscriptions` | Control | 整数，1 到 2305843009213693951 | 单个 Control 进程内允许该租户同时保持的事件流（SSE）连接数上限。默认 `64` |
| `webhook` | Control | [Webhook](#webhook) | 整个部署的事件 Webhook 回调目标 |
| `alerts` | Control | [Alerts](#alerts) | 运行时告警推送的接收方配置 |
| `control_policy` | Control | 对象 | 首次启动时登记敏感配置摘要，后续配置不一致的 Control 实例将拒绝工作；结构由部署方自定义，例如 `{"version": 1}` |
| `catalog` | Control | 映射，每一项为以 / 开头的绝对路径 | 同一 Control 端口承载的其他服务配置映射（别名到配置文件绝对路径，仅主配置生效） |
| `parallel_requests` | Runtime | 整数，不小于 1 | 单个 Runtime 进程同时执行的请求数上限，由 `runtime_pool` 内全部服务共享（仅主配置生效）。默认 `1` |
| `parallel_children` | Runtime | 整数，不小于 0 | 单个 Runtime 进程中，除主请求自身执行槽位外，额外允许并发执行的私有子请求处理器数量；未设置时默认等于 CPU 核数，设为 0 表示串行执行（仅主配置生效） |
| `runtime_pool` | Runtime | 数组，每一项为以 / 开头的绝对路径 | 同一 Runtime 进程同时执行的其他服务配置文件绝对路径列表（仅主配置生效） |
| `containers` | Runtime | [Containers](#containers) | 本节点的 rootless 容器运行时配置（仅主配置生效） |
| `saga_fixture` | 全部 | 布尔 | 仅用于测试：允许 Saga 目标使用本机 HTTP 地址 |
| `scheduler_fixture` | 全部 | 布尔 | 仅用于测试：标识当前数据库用于调度压测夹具 |

### Executor

Agent 执行端（`--role agent`）的运行配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `controls` | 数组，每一项为文本 | 必填。同一 Control 集群的入口地址列表，连接失败时依次切换 |
| `control_ca` | 以 / 开头的绝对路径 | 校验 Control TLS 证书的自有 CA（PEM 文件路径） |
| `token` | 32 到 4096 个可见 ASCII 字符 | 必填。角色为 `agent` 的访问令牌 |
| `project_id` | 非空文本，最多 512 字节 | 必填。所属项目 ID |
| `service` | 非空文本，最多 512 字节 | 必填。服务的公开 ID |
| `version` | 整数，不小于 1 | 必填。服务的契约版本号 |
| `node` | 文本 | 进程在日志中的展示名称；未设置时默认使用主机名 |
| `image` | sha256:&lt;64 位十六进制>，或 名称@sha256:&lt;64 位十六进制> | 必填。Agent 容器镜像（须按内容摘要指定） |
| `containers` | [Containers](#containers) | Agent 执行端使用的容器运行时配置 |
| `models` | 映射，每一项为[Model](#model) | 必填。允许调用的模型服务映射，键为岗位绑定或候选中的模型标识 |
| `parallel_turns` | 整数，不小于 1 | 同时执行的 Agent 轮次并发上限。默认 `1` |
| `metrics` | [Metrics](#metrics) | 独立监听地址的 Prometheus 指标配置 |

### Owner

`--role migrate` 专用的数据库所有者配置（仅读取 `database`）；使用 `--adopt-policy` 时另读取完整 Control 配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `database` | PostgreSQL 地址，例如 postgresql://用户:口令@主机:5432/库?sslmode=verify-full | 必填。数据库所有者的 PostgreSQL 连接地址 |

### Durability

数据持久化保障配置：通过指定主库时间线与同步备库，或接入高可用管理器，确保已确认记录不丢失。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `system_id` | 非空文本 | 必填。PostgreSQL 数据库集群的 `system_id` |
| `timeline` | 8 位十六进制的时间线，例如 00000001 | 主库的 WAL 时间线编号（未配置 `manager` 时必填） |
| `standby` | 由字母、数字和下划线组成的备库名 | 同步备库的应用名称（未配置 `manager` 时必填） |
| `manager` | [Manager](#manager) | 高可用管理器配置；设置后不得同时填写 `timeline` 和 `standby` |

### ObjectStore

对象存储的扩展配置（区域、自定义 CA、临时凭据、超时与分段上传参数）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `region` | 由字母、数字和连字符组成的区域名 | 对象存储签名使用的区域名称。默认 `us-east-1` |
| `authority` | 以 / 开头的绝对路径 | 校验对象存储 TLS 证书的自有 CA（PEM 文件路径）；未设置时使用系统 `curl` 信任的 CA |
| `session_token` | 非空文本 | 与 `access`、`secret` 配套使用的临时会话令牌 |
| `credentials_file` | 以 / 开头的绝对路径 | 动态临时凭据 JSON 文件路径（权限须为 `0600`，每次请求前重读） |
| `credentials_command` | 数组，每一项为文本 | 输出临时凭据 JSON 的外部命令及参数（兼容云厂商 `credential_process` 格式） |
| `stall_ms` | 整数，不小于 1000 | 数据传输无进展超时时间（毫秒），超时后中止本次传输。默认 `30000` |
| `part_bytes` | 整数，不小于 5242880 | 分段上传阈值与单片大小（字节），超过该大小的文件将分段上传；未设置时整文件上传 |

### Mirror

镜像对象存储配置（双写主备存储，要求主存储与镜像均写入成功）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `bucket` | https://&lt;主机>/&lt;桶>，或本机的 http://127.0.0.1:&lt;端口>/&lt;桶>，不带凭据和参数 | 必填。镜像存储桶地址，不能与主存储桶相同 |
| `access` | 非空文本 | 镜像对象存储的访问密钥 ID |
| `secret` | 非空文本 | 镜像对象存储的访问密钥 |
| `object_store` | [ObjectStore](#objectstore) | 镜像对象存储的区域、CA 证书、临时凭据、超时与分段上传配置 |

### Metrics

进程独立暴露 Prometheus 指标的监听配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `port` | 整数，0 到 65535 | 必填。指标服务监听端口（同机多进程须使用不同端口） |
| `listen` | 本机的 IP 地址，不接受主机名 | 指标服务监听地址；非本机回环地址时必须设置 `token`。默认 `127.0.0.1` |
| `token` | 至少 32 个字符的密钥 | 抓取指标时通过 `Authorization: Bearer` 携带的令牌（至少 32 个字符） |

### PublisherKey

受信任的领域包发布者公钥。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `key_id` | 非空文本 | 必填。发布者公钥的唯一标识，不可重复 |
| `publisher` | 非空文本 | 必填。发布者名称 |
| `public_key` | 32 字节的 Base64，共 44 个字符 | 必填。Ed25519 公钥（Base64 编码） |
| `added_at` | 整数，不小于 0 | 必填。公钥登记时间（毫秒时间戳） |

### CapabilitySnapshot

当前部署环境对外提供的能力授权快照。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 固定为 `1` | 必填。能力快照格式版本 |
| `source` | 非空文本 | 必填。能力快照来源标识 |
| `expires_at` | 整数，不小于 0 | 必填。能力快照过期时间（毫秒时间戳） |
| `grants` | 数组，每一项为文本 | 允许使用的能力清单 |
| `deny` | 数组，每一项为文本 | 显式禁止的能力清单（优先级高于 `grants`） |
| `revoked` | 布尔 | 是否已撤销整份能力快照 |

### TransactionTarget

外部业务系统对单个事务操作的能力声明。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `target` | 非空文本，最多 512 字节 | 必填。外部系统的逻辑目标名称 |
| `currency` | 非空文本，最多 512 字节 | 必填。业务计量单位（如货币代码或库存单位） |
| `key_namespace` | 非空文本，最多 512 字节 | 必填。业务防重键的命名空间 |
| `idempotent` | 布尔 | 必填。是否支持幂等执行（同一业务键只生效一次） |
| `lookup` | 布尔 | 必填。是否支持按业务键查询外部执行结果（查单） |
| `close_attempt` | 布尔 | 必填。是否支持终止单次未决尝试，防止迟到请求再次生效（封闭尝试） |
| `compensate` | 布尔 | 必填。是否支持逆向补偿操作 |
| `atomic` | 布尔 | 必填。是否支持目标系统内的多操作原子组（同成同败） |
| `result_lookup` | 布尔 | 必填。查单时是否支持返回完整的业务结果正文 |
| `max_units` | 整数，不小于 1 | 必填。单次操作的金额或数量上限 |
| `idempotency_window_ms` | 整数，不小于 1 | 目标系统保留幂等键的有效窗口（毫秒）；未设置表示长期保留 |

### Arbitration

共享同一商户或库存的多个部署共用的业务键与流水裁定空间。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `space` | 非空文本，最多 512 字节 | 必填。共享裁定空间名称 |
| `system_id` | 非空文本，最多 512 字节 | 必填。裁定空间所在 PostgreSQL 集群的 `system_id` |
| `database` | 非空文本，最多 512 字节 | 必填。裁定空间所在的数据库名 |
| `targets` | 数组，每一项为文本 | 必填。本部署允许接入该裁定空间的目标列表 |

### SagaTarget

Saga 外部目标的路由及目标方签发的能力证书（完整格式见 `target-protocol.schema.json` 的 `Route`）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `target` | 非空文本，最多 512 字节 | 必填。目标名称，须与 `saga_targets` 中的键名一致 |
| `scope` | 非空文本，最多 512 字节 | 必填。目标侧归属作用域标识 |
| `merchant` | 非空文本，最多 512 字节 | 必填。商户标识 |
| `account` | 非空文本，最多 512 字节 | 必填。业务账户标识 |
| `recipient` | 非空文本，最多 512 字节 | 必填。收款方或接收方标识 |
| `binding` | 非空文本，最多 512 字节 | 必填。目标侧能力绑定标识 |
| `generation` | 整数，不小于 1 | 必填。目标侧业务配置代次 |
| `url` | 非空文本，最多 512 字节 | 必填。目标系统接口地址（生产环境必须使用 HTTPS） |
| `public_key` | 32 字节的 Base64，共 44 个字符 | 必填。目标系统当前使用的签名公钥 |
| `proof` | 非空文本 | 必填。目标能力证书原文（Base64 编码） |
| `signature` | 非空文本 | 必填。目标方对能力证书的签名（Base64 编码） |
| `lineage` | 数组，每一项为对象 | 历史轮换过的签名公钥列表（按时间先后顺序排列） |

### AdapterIdentity

Adapter 在事务账本中的操作主体身份。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。Adapter 主体标识 |
| `role` | 固定为 `"adapter"` | 必填。固定为 `adapter` |
| `auth_epoch` | 整数，不小于 1 | 授权代次；撤权后须填写平台返回的新代次。默认 `1` |
| `expires_at` | 整数，不小于 0 | 身份过期时间（毫秒时间戳） |

### Dependency

允许当前服务跨部署委托的目标部署配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 整数，不小于 1 | 必填。被委托服务的契约版本号 |
| `digest` | 64 位小写十六进制的 SHA-256 | 必填。被委托服务基准领域包的 SHA-256 摘要 |
| `project_id` | 非空文本，最多 512 字节 | 必填。被委托部署所属的项目 ID |
| `namespace` | 非空文本，最多 512 字节 | 必填。被委托部署所在的环境标识 |
| `transport` | `local`、`outbox` | 必填。投递方式：`local` 表示共享同一数据库并与父步骤同事务提交；`outbox` 表示异步投递到另一个数据库 |

### Delegator

允许向本部署发起跨部署委托的上游作用域配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `service` | 非空文本，最多 512 字节 | 必填。上游委托方的服务 ID |
| `project_id` | 非空文本，最多 512 字节 | 必填。上游委托方的项目 ID |
| `compute` | 固定为 `true` | 必填。固定为 `true`，约束跨部署子请求仅执行无副作用的只读计算 |

### InternalService

对同包内私有子服务的调用授权配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `version` | 整数，不小于 1 | 必填。私有子服务的契约版本号 |
| `relay` | 数组，每一项为文本 | 允许转发给外层调用方处理的人工交互角色列表 |

### AgentBinding

Agent 岗位的执行主体、模型、轮次上限与工具绑定配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。Agent 执行端主体标识，须与 `tokens` 中 `role` 为 `agent` 的主体一致 |
| `model` | 非空文本，最多 512 字节 | 必填。默认使用的模型标识 |
| `max_turns` | 整数，1 到 32 | 单次任务允许的最大执行轮次（等待审批及未产生计费的轮次不计入）。默认 `8` |
| `grant_ms` | 整数，1000 到 120000 | 单轮执行的授权租约时长（毫秒）。默认 `120000` |
| `instructions` | 文本 | 岗位说明，随轮次领取下发给执行端 |
| `tools` | 映射，每一项为对象 | 该岗位可调用的受控工具定义，按工具名映射 |

### AgentProvider

单个 Agent 岗位的模型候选列表与费用预算上限。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `budget_micros` | 整数，不小于 0 | 必填。该岗位的费用预算上限（百万分之一货币单位） |
| `candidates` | 数组，每一项为[AgentCandidate](#agentcandidate) | 必填。可选模型候选列表（最多 64 项） |

### RoleSkill

经批准可供 Agent 岗位加载的技能正文。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `role` | 非空文本，最多 512 字节 | 必填。关联的岗位名称，必须已在 `agents` 中声明 |
| `instructions` | 非空文本，最多 8192 字节 | 必填。技能正文内容 |

### Ocr

OCR 识别策略的初始配置（服务运行后支持在线调整）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `enabled` | 布尔 | 必填。是否启用 OCR 识别 |
| `concurrency` | 整数，1 到 64 | 必填。同时执行的 OCR 识别并发上限 |
| `budget_micros` | 整数，不小于 0 | 必填。OCR 识别费用预算上限（百万分之一货币单位） |
| `selection` | 对象 | 候选筛选条件（只能在领域包声明的范围内进一步收窄） |
| `candidates` | 数组，每一项为[OcrCandidate](#ocrcandidate) | OCR 候选列表（最多 4 项） |

### OcrConnection

远程 OCR 服务的私有连接、鉴权与外发约束配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `kind` | `ocr_model`、`vision_llm` | 必填。远程识别引擎类型 |
| `model` | 非空文本，最多 512 字节 | 必填。识别模型名称 |
| `revision` | 非空文本，最多 512 字节 | 必填。模型修订版本 |
| `region` | 非空文本，最多 512 字节 | 必填。服务所在区域 |
| `deployment` | `external`、`local` | 必填。部署形态或所在位置标识 |
| `capabilities` | 数组，每一项为文本 | 必填。该连接具备的能力标签列表 |
| `cost_micros` | 整数，不小于 0 | 必填。单位调用参考单价（百万分之一货币单位） |
| `package_digest` | 64 位小写十六进制的 SHA-256 | 必填。允许使用该连接的领域包 SHA-256 摘要 |
| `endpoint` | https:// 地址，本机可用 http://，不带凭据和参数 | 必填。远程识别服务地址（远程连接必须使用 HTTPS） |
| `receipt_public_key` | 32 字节的 Base64，共 44 个字符 | 必填。校验识别计费回执的签名公钥 |
| `credential_env` | 以 DEVDESK_OCR_KEY_ 开头的变量名 | 存放访问凭据的环境变量名 |
| `allow_external` | 布尔 | 是否允许将图片数据发送到外部服务 |
| `allow_full_image` | 布尔 | 是否允许发送完整原图 |
| `allowed_rects` | 数组，每一项为数组，每一项为数字 | 允许外发的图片裁剪区域列表 |
| `allowed_sha256` | 数组，每一项为64 位小写十六进制的 SHA-256 | 仅允许外发指定 SHA-256 摘要的图片白名单 |
| `contract` | 非空文本，最多 512 字节 | 对应的能力契约标识 |
| `provider` | 非空文本，最多 512 字节 | 识别服务提供方标识 |
| `healthy` | 布尔 | 当前健康状态（是否可用） |
| `available` | 整数，不小于 0 | 当前可用的并发配额数 |
| `latency_ms` | 整数，不小于 0 | 参考响应延迟（毫秒） |

### Limits

按租户、项目、服务分级的配额上限。同一分组下的各部署应保持一致。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `tenant` | [Meters](#meters) | 租户级配额上限 |
| `project` | [Meters](#meters) | 项目级配额上限 |
| `service` | [Meters](#meters) | 服务级配额上限 |

### Retention

已结束请求与历史数据的在线保留及清理策略。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `revision` | 整数，不小于 1 | 必填。保留策略修订号，修改任意字段时必须递增 |
| `finished_ms` | 整数，不小于 1 | 必填。已结束请求的完整历史在线保留时长（毫秒） |
| `repeat_ms` | 整数，不小于 1 | 必填。幂等键防重窗口时长（毫秒）：在此期间重复提交同一 `request_key` 仍返回原回执 |
| `objects_ms` | 整数，不小于 1 | 未被任何请求引用的孤立上传对象保留时长（毫秒），超期后清理；未设置时不清理 |
| `signing_key` | 32 字节的 Base64，共 44 个字符 | 必填。清理归档声明的签名私钥（32 字节 Ed25519 种子的 Base64 编码） |

### Token

单个访问令牌对应的主体身份、角色与权限范围。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `principal` | 非空文本，最多 512 字节 | 必填。令牌对应的主体标识 |
| `role` | `requester`、`reviewer`、`approver`、`agent`、`signal`、`worker`、`observer`、`compensator`、`admin`、`evidence_reader` | 必填。令牌被授予的访问角色 |
| `auth_epoch` | 整数，不小于 1 | 授权代次；撤销授权后须填写平台返回的新代次。默认 `1` |
| `expires_at` | 整数，不小于 0 | 令牌过期时间（毫秒时间戳） |
| `position` | 非空文本，最多 512 字节 | `evidence_reader` 角色允许读取的岗位标识 |
| `namespace` | 非空文本，最多 512 字节 | `evidence_reader` 角色限定的环境标识 |
| `tenant` | 非空文本，最多 512 字节 | `evidence_reader` 角色限定的租户标识 |
| `project_id` | 非空文本，最多 512 字节 | `evidence_reader` 角色限定的项目 ID |
| `service` | 非空文本，最多 512 字节 | `evidence_reader` 角色限定的服务 ID |

### Webhook

事件回调的目标地址与签名密钥配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `url` | https:// 开头、使用公网域名的地址 | 必填。公网可访问的 HTTPS 回调地址（须使用域名） |
| `secret` | 至少 32 个字符的密钥 | 必填。回调请求签名密钥（至少 32 个字符） |

### Alerts

运行时告警的 Webhook 推送配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `url` | https:// 地址 | 告警接收地址；与 `secret` 同时省略时复用 `webhook` 的地址与密钥 |
| `secret` | 至少 32 个字符的密钥 | 告警签名密钥（至少 32 个字符） |
| `private` | 布尔 | 是否允许推送到内网接收地址 |
| `ca` | 以 / 开头的绝对路径 | 校验内网接收方 TLS 证书的自有 CA（PEM 文件路径） |

### Containers

当前节点的 rootless 容器运行时配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `socket` | 以 / 开头的绝对路径 | 必填。容器运行时的 Unix 套接字路径 |
| `directory` | 以 / 开头的绝对路径 | 必填。供容器挂载处理器文件的宿主机目录（须归属当前运行账户且权限受限） |

### Model

单个上游模型服务的接入、凭据、上下文窗口与计费单价配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `endpoint` | 非空文本 | 必填。模型服务商的基础 URL（不含具体接口路径） |
| `protocol` | `openai-completions`、`anthropic-messages` | 必填。上游模型接口协议类型 |
| `name` | 非空文本 | 必填。服务商侧的实际模型名称 |
| `credential` | 最多 4096 个可见 ASCII 字符 | 调用模型的 API 密钥（仅本机免鉴权服务可省略） |
| `ca` | 以 / 开头的绝对路径 | 校验服务商 TLS 证书的自有 CA（PEM 文件路径） |
| `context_window` | 整数，不小于 1 | 必填。模型上下文窗口上限（token 数） |
| `max_output_tokens` | 整数，不小于 1 | 必填。单次回复的最大输出 token 数（不得超过 `context_window`） |
| `call_ms` | 整数，不小于 1 | 单次模型接口调用的超时时间（毫秒）。默认 `90000` |
| `prices` | [Prices](#prices) | 模型计费单价配置；未配置时仅统计 token 数，不核算费用 |

### Manager

负责数据库主备切换（Failover）的高可用管理器配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `kind` | 固定为 `"patroni"` | 必填。高可用管理器类型 |
| `cluster` | 非空文本 | 必填。高可用集群名称（对应 Patroni 的 `scope`） |
| `members` | 数组，每一项为成员的 REST 地址，例如 https://db1:8008，不带路径和凭据 | 必填。高可用集群全部成员的 REST API 地址列表 |
| `authority` | 以 / 开头的绝对路径 | 校验管理器成员 TLS 证书的自有 CA（PEM 文件路径） |

### AgentCandidate

可供 Agent 岗位选用的模型候选配置。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `contract` | 非空文本，最多 512 字节 | 必填。对应的能力契约标识 |
| `capabilities` | 数组，每一项为文本 | 必填。该模型具备的能力标签列表 |
| `deployment` | `external`、`local`、`process` | 必填。部署形态或所在位置标识 |
| `provider` | 非空文本，最多 512 字节 | 必填。模型服务提供方标识 |
| `model` | 非空文本，最多 512 字节 | 必填。模型名称标识 |
| `revision` | 非空文本，最多 512 字节 | 必填。模型修订版本 |
| `region` | 非空文本，最多 512 字节 | 必填。服务所在区域 |
| `healthy` | 布尔 | 必填。当前健康状态（是否可用） |
| `available` | 整数，不小于 0 | 必填。当前可用的并发配额数 |
| `cost_micros` | 整数，不小于 0 | 必填。单次或单位调用参考单价（百万分之一货币单位） |
| `latency_ms` | 整数，不小于 0 | 必填。参考响应延迟（毫秒） |
| `authorized` | 布尔 | 部署方是否已批准启用该候选；不为 `true` 时不会被调度选用 |
| `idempotency_secs` | 整数，不小于 0 | 上游接口的防重有效窗口（秒） |
| `reconcilable` | 布尔 | 是否支持事后对账核验 |
| `quality` | [Quality](#quality) | 质量评测摘要 |

### OcrCandidate

单个 OCR 识别候选的公开元数据与性能指标。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `contract` | 非空文本，最多 512 字节 | 必填。对应的能力契约标识 |
| `capabilities` | 数组，每一项为文本 | 必填。该识别候选具备的能力标签列表 |
| `deployment` | `external`、`local` | 必填。部署形态或所在位置标识 |
| `provider` | 非空文本，最多 512 字节 | 必填。识别服务提供方标识 |
| `model` | 非空文本，最多 512 字节 | 必填。识别模型名称 |
| `revision` | 非空文本，最多 512 字节 | 必填。模型修订版本 |
| `region` | 非空文本，最多 512 字节 | 必填。服务所在区域 |
| `healthy` | 布尔 | 必填。当前健康状态（是否可用） |
| `available` | 整数，不小于 0 | 必填。当前可用的并发配额数 |
| `cost_micros` | 整数，不小于 0 | 必填。单位调用参考单价（百万分之一货币单位） |
| `latency_ms` | 整数，不小于 0 | 必填。参考响应延迟（毫秒） |
| `kind` | `local_model`、`ocr_model`、`vision_llm` | 必填。识别引擎类型 |
| `quality` | [Quality](#quality) | 质量评测摘要 |

### Meters

单个层级的配额指标（至少配置一项）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `queue` | 整数，不小于 0 | 未结束（排队及执行中）请求数上限 |
| `running` | 整数，不小于 0 | 当前持有有效执行租约的并发请求数上限 |
| `bytes` | 整数，不小于 0 | 已预留及持久化对象的总字节数上限 |
| `micros` | 整数，不小于 0 | OCR 与 Agent 的预留费用上限（百万分之一货币单位） |

### Prices

模型计费单价（按每百万 token 计，单位为百万分之一货币单位）。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `input` | 整数，不小于 0 | 必填。普通输入 token 单价（每百万 token） |
| `cached` | 整数，不小于 0 | 必填。命中缓存的输入 token 单价（每百万 token） |
| `output` | 整数，不小于 0 | 必填。输出 token 单价（每百万 token） |

### Quality

模型或识别候选的质量评测摘要。

| 字段 | 类型与取值 | 说明 |
|---|---|---|
| `samples` | 整数，不小于 1 | 必填。评测样本总数 |
| `passed` | 整数，不小于 0 | 必填。评测通过样本数 |
| `measured_at` | 整数，不小于 0 | 必填。评测时间戳（秒） |
| `expires_at` | 整数，不小于 0 | 必填。评测结果过期时间戳（秒） |
| `evidence_sha256` | 64 位小写十六进制的 SHA-256 | 必填。评测报告原文的 SHA-256 摘要 |

<!-- deployment-fields:end -->
