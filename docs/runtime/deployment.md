# 部署

一个 Control 或 Runtime 配置对应一个部署作用域：一个环境（`namespace`）、一个租户、一个项目、一个公开服务和一个契约版本。多个服务可以共用进程，见[多服务部署](#多服务部署)。

作用域是逻辑隔离，应用账户能访问同一数据库内的全部作用域。不同客户的数据要用独立的数据库和存储桶分开。

## 准备依赖

| 依赖 | 要求 |
|---|---|
| PostgreSQL | 一个可写端点。已验证版本为 17。跨机连接要加密，见[连接数据库](#连接数据库)。`LISTEN/NOTIFY` 和预备语句需要会话级连接，连接池代理不能用事务模式 |
| 对象存储 | S3 兼容，见[连接对象存储](#连接对象存储)。HTTP 端点只允许 `127.0.0.1`，其余须用 HTTPS |
| 容器运行时 | Runtime 执行 ESM 处理器时需要。Linux 部署使用专用账户的 rootless Podman，由[安装脚本](#在-linux-上安装)配置。处理器在固定摘要的 Node 镜像中运行，Host 不会自动拉取。只运行 WASM 包时不需要 |
| 领域 SDK 与 Python | 使用材料处理时，用 `DEVDESK_SDK` 指向 `sdk/domain`，用 `DEVDESK_PYTHON` 指定装好依赖的解释器 |
| curl | Adapter 出站、对象存储访问和询问高可用管理器都使用系统 `curl` |

承接已有业务时，先停止旧入口受理，结清在途调用和外部流水，再导入业务数据。项目没有提供把开发数据集转换成生产检查点的工具，领域包也不携带开发数据。

### 本地联调与临时容器

联调单机 Control 与 Runtime 时，可以在仓库根目录用 [Compose](../../scripts/dev/compose.yaml) 启动固定依赖。只监听回环地址。开发 Host 自身仍使用 SQLite。不要把这里的凭据或卷用于生产。

首次使用时生成本机专用口令，后续启动沿用同一个文件。已初始化的 PostgreSQL 卷不会因为环境变量改变而修改密码。

```bash
mkdir -p "$HOME/.config/devdesk"
envfile="$HOME/.config/devdesk/local.env"
if [ ! -e "$envfile" ]; then
  (
    umask 077
    set -C
    {
      printf 'DEVDESK_LOCAL_PG_PASSWORD=%s\n' "$(openssl rand -hex 24)"
      printf 'DEVDESK_LOCAL_MINIO_PASSWORD=%s\n' "$(openssl rand -hex 24)"
    } > "$envfile"
  )
fi
local_services() {
  docker compose --env-file "$HOME/.config/devdesk/local.env" -p devdesk-local -f scripts/dev/compose.yaml "$@"
}
local_services up -d --wait
local_services ps
local_services exec -T minio sh -ec '
  mc alias set local http://127.0.0.1:9000 "$MINIO_ROOT_USER" "$MINIO_ROOT_PASSWORD" >/dev/null
  mc mb --ignore-existing local/runtime'
```

| 配置 | 本地值 | 端口覆盖项 |
|---|---|---|
| `database` | `postgresql://devdesk:<数据库口令>@127.0.0.1:15432/devdesk` | `DEVDESK_LOCAL_PG_PORT` |
| `bucket` | `http://127.0.0.1:19000/runtime`，`access` 为 `devdesk-local`，`secret` 为对象存储口令 | `DEVDESK_LOCAL_S3_PORT` |
| MinIO 控制台 | `http://127.0.0.1:19001` | `DEVDESK_LOCAL_CONSOLE_PORT` |

停止并保留数据用 `local_services down`，重新运行 `local_services up -d --wait` 即可复用卷。不要加 `-v`，它会删除联调数据。

并行验收每次单独创建数据库和测试卷。Agent、领域处理器和探测容器随任务启动。长期 Harness 和项目测试容器由 Host 按操作记录管理。生产 rootless Podman 沿用节点自身的锁和清理逻辑。

容器资源由使用它的进程释放。进程被强行结束、容器运行时太忙而拒绝删除时，由任一仍在运行的 Host 或集群节点补做：启动时清理一次，之后每 5 分钟一次。

| 资源 | 正常释放 | 补做的条件 |
|---|---|---|
| 平台的一次性容器（领域处理器、集群 Agent、登录、模型目录、协议探测、挂载检查、草稿工具）及运行登记 | 用完即删，登记随之核销 | 运行登记的锁已经空闲，说明原进程已结束；登记满 2 分钟 |
| 出站隔离网络和代理 | 随会话容器一起删除 | 连续 30 分钟没有对应的会话容器 |
| 已停止的会话容器和测试容器 | 证据导出后删除 | 数据目录已经不存在，且 Docker 在本机 |
| 处理器文件 `~/.local/state/devdesk/handlers/` | 按内容命名，由各容器共用 | 一天没有使用，且没有进程占用 |

处理器文件不能每个容器一份：Docker Desktop 会为每个挂载过的路径长期保留句柄，容器删除后也不释放，每次启动容器还要逐一处理，路径越多启动越慢。

演练脚本启动的临时容器可能带有数据卷，仍由人回收：先运行 `python3 scripts/domain/docker_resources.py list`。找到标为 `unlocked` 的目标，核对用途及运行 ID 后执行 `python3 scripts/domain/docker_resources.py clean <运行ID>`。每次只处理一条登记。工具读取当前账户的 `~/.local/state/devdesk/docker-runs/`，检查运行锁、完整容器 ID、资源标签、卷创建时间及挂载关系。仍在运行的任务、其他容器引用的卷、Compose 的持久卷、缺登记的旧资源和标识冲突的对象均不回收。镜像和构建缓存不在清理范围内。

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

启动前[检查这份配置](configuration.md#检查一份配置)，一次列出全部错误。下面说明常用字段，全部字段见[字段表](configuration.md#字段表)。

### 通用字段

| 字段 | 说明 |
|---|---|
| `namespace`、`tenant` | 共同确定存储作用域。同一作用域的所有角色必须一致 |
| `generation` | 写入世代（唯一随机标识，用于防止旧节点或脑裂节点继续写入）。若数据库当前世代不匹配或已关闭，将拒绝所有写入 |
| `digest`、`packages` | 基准包摘要，以及摘要到本机绝对路径的映射。各机器路径可以不同，字节必须一致 |
| `mirror` | 第二份对象存储，字段为 `bucket`、`access`、`secret` 和可选的 `object_store`。写入要求两份都成功。读取只访问一份，它没有应答、缺少对象或内容不符时改读另一份，再补写缺少的一份 |
| `object_store` | 对象存储的区域、证书、临时凭据和时限，见[连接对象存储](#连接对象存储) |
| `lease_ms` | 调用租约时长，默认 30000，取值限制在 1000 到 120000 |
| `node`、`host_id` | 进程标签和稳定主机标识。进程身份会附加启动时生成的 UUID |
| `durability` | 数据持久化确认策略及主备切换方式（手动交接或由 Patroni 自动切换），见[数据库高可用](storage-and-recovery.md#数据库高可用)。未配置时启动和健康检查均提示 `durability_off` |
| `stop_drain_ms`、`stop_grace_ms` | 停机时限，默认 5000 和 30000。Control 先报告未就绪并等待前者，再用后者处理完已有请求。Runtime 用后者等待当前步骤 |
| `stall_ms`、`agent_stall_ms`、`approval_warning_ms` | 步骤停滞、Agent 等待和审批等待的告警门槛 |
| `limits` | 按 `tenant`、`project`、`service` 设置 `queue`、`running`、`micros`、`bytes` 上限。`bytes` 计已预留和已固定的对象，对象回收后立即释放 |
| `connections` | 每个进程对每个数据库同时使用的业务事务连接数，默认 8，用到时才打开。续租和健康探测另有连接，每个进程对每个数据库还有两个连接：一个收通知，一个发通知并检查待办。各进程的总数不要超过数据库的 `max_connections`。机器失联后，数据库约 25 秒关闭它留下的连接 |

### 连接数据库

`database` 使用 PostgreSQL 的地址写法，加密方式由其中的 `sslmode` 决定：

| 写法 | 行为 |
|---|---|
| `sslmode=verify-full` | 使用 TLS 1.3，校验证书与主机名。`sslrootcert` 指定自有 CA 的 PEM 文件，缺省使用公共 CA。文件在每次建立连接时读取，更换后不用重启。`require` 的含义相同，不提供不校验的加密 |
| `sslmode=disable` | 明确使用明文连接，用于已有保护的网络 |
| 不写 | 只适合本机地址。连接其他机器时，新建的部署会被拒绝（`plain_database`），已有的部署照常运行，在日志中给出警告 |

有备库时写出全部服务器：`postgresql://用户:口令@db1:5432,db2:5432,db3:5432/devdesk?sslmode=verify-full`。进程依次尝试，跳过只读的备库，断开后重新寻找主库。也可以写只指向主库的代理地址。

经过隧道时，主机名写证书上的名称，再用 `hostaddr` 指定实际地址，例如 `postgresql://…@db.example:6432/devdesk?hostaddr=127.0.0.1&sslmode=verify-full`。证书不被接受或服务端没有启用 TLS 时，错误为 `database_untrusted`，修好后自动恢复。CA 文件无法读取时为 `database_authority`。

客户端自己也计时，不依赖数据库或系统判断连接是否中断：连接 2 秒，建立会话时每次应答 4 秒，业务语句和提交 8 秒没有收到任何数据就放弃该连接，换新连接继续。没有收到应答的提交按结果未知处理，用原来的键重新查询。同步备库断开时，已放弃的提交在数据库中仍可能处于等待状态，它们计入 `connections`，不会越积越多。`migrate` 的语句没有这项时限。

### 连接对象存储

凭据和区域之外的情况写在 `object_store` 中，`mirror` 内也可以有自己的一份：

| 字段 | 说明 |
|---|---|
| `region` | 签名使用的区域，默认 `us-east-1` |
| `authority` | 自有 CA 的 PEM 文件。缺省使用系统 `curl` 信任的 CA |
| `session_token` | 与 `access`、`secret` 配套的会话令牌 |
| `credentials_file` | 会过期的凭据所在的 JSON 文件，字段为 `AccessKeyId`、`SecretAccessKey`，可加 `SessionToken` 和 `Expiration`。权限同配置文件。每次请求前读取，更换时先写好新文件再改名覆盖。服务单元看不到 `/run`，放在 `/etc/devdesk` 或状态目录下 |
| `credentials_command` | 输出同样 JSON 的程序及其参数，与云厂商工具的 `credential_process` 相同。到期前 5 分钟或凭据被拒绝时重新运行，时限 30 秒 |
| `stall_ms` | 多久没有任何数据往来就放弃，默认 30000，识别可能再晚几秒。它不限制传输总时长 |
| `part_bytes` | 超过这个大小的文件分段上传，每段为这个大小，不小于 5242880。缺省整体上传。进程在上传中途退出会留下未完成的分段，请在存储桶上设置清理规则 |

使用后两种凭据时不写 `access` 和 `secret`。存储桶名在主机名中的服务，直接把 `bucket` 写成 `https://<桶>.<S3 主机>`。单个对象不超过 64 MiB。

### Runtime 专用字段

| 字段 | 说明 |
|---|---|
| `containers` | 本节点的容器运行时，字段为 `socket` 和 `directory`，都是绝对路径。`directory` 存放交给容器挂载的处理器文件，必须属于运行 Runtime 的账户，其他用户不能访问，属组不能写入。只能写在 Runtime 主配置中。不设置时使用本机的 `docker` 命令和系统临时目录，适合开发环境 |
| `runtime_pool` | 见[多服务部署](#多服务部署) |

启动时检查目录与账户。每个 Runtime 进程在目录下使用自己的子目录，启动时清除已退出进程留下的文件和容器。

Runtime 主配置的 `parallel_requests` 决定单个进程同时执行的请求数上限，默认 1，由 `runtime_pool` 中的全部服务共享。若领域包清单保留了 `limits.concurrency`，单个进程内该服务的并发不会超过该值（注：当前 v3 包构建器默认会剥离 `service.json` 中的 `limits` 源码字段，详见[领域服务契约](../design/reference/domain-service-spec.md)）。

`parallel_children` 决定单个 Runtime 进程内，除主请求自身执行槽位外，额外允许并发执行的私有子请求处理器数量，默认等于 CPU 核数；设为 0 表示同一请求的子请求串行执行。

包信任、发布、能力和事务相关字段分别见[发布与升级](releases.md)、[能力绑定](capabilities.md)和[业务事务](transactions.md)。

### Control 专用字段

| 字段 | 说明 |
|---|---|
| `tokens` | 令牌到主体与角色的映射。可加 `expires_at`（毫秒时间戳） |
| `bootstrap` | 设为 `true` 时建立运行时表并登记作用域，需要数据库所有者的连接。只在空库的首个 Control 上使用一次。已有的库要先[升级表结构](storage-and-recovery.md#升级表结构) |
| `queue_limit`、`concurrency`、`retry_limit` | 调度策略的初始值，默认 1000、64、8。运行后[在线修改](#配置文件与现行规则) |
| `listen` | 监听的 IP 地址，默认 `127.0.0.1`。不接受主机名。无效或不属于本机时拒绝启动，见[对外提供服务](#对外提供服务) |
| `web_root` | Web Core 构建目录的绝对路径。设置后可打开管理页 `/cluster.html` |
| `node_expiry_ms` | 受管发布中，Runtime 失联多久后视为已移除。缺省不自动移除，见[失联节点](releases.md#失联节点) |
| `webhook` | 整个部署的单一回调目标，字段为 `url` 和 `secret` |
| `retention` | 历史保留多久。缺省不删除任何内容，见[保留与清理](storage-and-recovery.md#保留与清理) |
| `control_policy` | 首次启动时登记敏感配置的摘要，此后配置不一致的 Control 不工作。目标路由只计入身份，续发证书不算变化。更换摘要要走换代交接 |
| `subscriptions` | 该租户在一个 Control 进程中最多同时保持多少条事件流，feed 另计同样的数量。默认 64。同一租户的多个服务共用，取其中最大的值 |
| `paused` | 部署时就停止受理，之后不能改。日常暂停和恢复用[运维工具](operations.md#运维工具) |

### 配置文件与现行规则

首个 Control 把配置登记到数据库。之后有些字段以数据库中的现行规则为准，文件只给出初始值，有些始终由文件决定。

**文件只给初始值的字段**，运行后用[在线变更](operations.md#配置变更)修改，立即对全部进程生效：

| 配置 | 文件中的值 |
|---|---|
| `queue_limit`、`concurrency`、`retry_limit`、`limits`、`stall_ms`、`agent_stall_ms`、`approval_warning_ms`、`release_approvers` | 可以是现行值或任何曾经生效的值，也可以不写 |
| `trusted_keys` | 可以缺少在线增加的公钥，也可以留着已撤销的公钥，它们不会因此恢复 |
| `tokens` | 设置了 `control_policy`，或在线增减过令牌之后，与 `trusted_keys` 相同。在此之前每个 Control 按自己的文件接受令牌，互不核对 |

**只由文件决定的字段**，全部进程必须一致，首次启动后固定，要在初始化前定好：

| 配置 | 核对的角色 |
|---|---|
| `project_id`、`service`、`version`、`transaction_only`、`managed_release`，以及非受管部署的 `digest`。启动时不同以 `scope_mismatch` 拒绝 | 全部 |
| `arbitration`、`dependencies`、`delegators`、`durability.system_id`、`locality_ms`、`paused`，以及是否配置 `mirror` | 全部 |
| `release_routing`、`release_builds`、`transaction_targets` | 受管发布的 Control |
| `control_policy` 覆盖的 Webhook、目标、岗位、依赖、能力和授权摘要 | 设置了该字段的 Control |

除 `scope_mismatch` 外，不一致的进程不退出，也不工作，见[配置不一致](operations.md#配置不一致)。Runtime 和 Adapter 的配置也要写上第二行中用到的字段，取值与 Control 相同。需要更换只由文件决定的字段时，用新的作用域重新部署。`control_policy` 覆盖的字段可以在[换代交接](storage-and-recovery.md#五阶段交接)的第三阶段更换。

其余字段（地址、连接数、路径、`metrics`、`alerts` 等）每个进程各自决定，重启后生效，不核对。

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

撤销一个令牌见[在线变更](operations.md#配置变更)。撤销一个主体在某角色下的全部权限用 `service.access.revoke`，它把授权代次加一，旧令牌在所有副本上立即失效。之后在线登记的令牌自动使用新代次，写在文件中的令牌把 `auth_epoch` 填成返回的新代次。

### 监控与告警字段

两个字段都可以不写，不写时没有对应的功能。

| 字段 | 角色 | 说明 |
|---|---|---|
| `metrics` | 全部，包括 [Agent 执行端](agent-executor.md#配置) | `port` 必填，`listen` 默认 `127.0.0.1`，可选 `token`。监听其他地址时必须设置 `token`，至少 32 个字符，抓取时用 `Authorization: Bearer` 携带。不提供 TLS。同一台机器上的每个进程要用不同的端口。只写在主配置中，成员配置不能写 |
| `alerts` | Control | [告警推送](operations.md#告警推送)的接收方：`url` 和 `secret`（至少 32 个字符）。两者都不写时使用 `webhook` 的地址和密钥。接收方在内网时设置 `private: true`，地址为 `https://`，或本机的 `http://`，私有证书机构的 PEM 文件用 `ca` 给出 |

`alerts` 按服务配置，成员服务要写在自己的配置中。一个服务的各个 Control 应写相同的内容，否则由哪个 Control 发送就用哪一份。

## 在 Linux 上安装

发布包自带账户、目录、systemd 单元和检查命令。以下步骤在 Ubuntu 24.04（arm64，systemd 255，Podman 4.9.3）的全新虚拟机上逐条执行过，重启后服务自动恢复。x86_64、物理机和云主机没有验证过。全部以 root 执行。

### 前提

| 项目 | 要求 |
|---|---|
| 内核与 systemd | 内核 5.13 以上，cgroup v2，systemd 250 以上 |
| 软件包 | `podman`（4.3 以上）、`uidmap`（或 `shadow-utils`）、`dbus-user-session`、`curl`（7.75 以上）、`python3` |
| 数据库与对象存储 | 见[准备依赖](#准备依赖)。单元默认只能访问本机地址，见[单元与隔离](#单元与隔离) |
| 网络 | 能访问 PostgreSQL 与对象存储。拉取处理器镜像时能访问镜像仓库 |

不需要也不要安装系统级 Docker。机器上已有 Docker 时互不影响，服务账户不加入 `docker` 组，服务的 `/run` 中也没有它的套接字。

### 步骤

1. 安装依赖，解包并运行安装脚本。脚本创建七个账户、目录和单元，把 `/opt/devdesk` 指向本次发布，启动两个容器运行时，不启动任何角色。可以重复执行，不改动已有配置。

```sh
apt-get update && apt-get install -y --no-install-recommends podman uidmap dbus-user-session curl python3
tar -xzf devdesk-core-host-<版本>-<平台>.tar.gz -C /opt
/opt/devdesk-core-host-<版本>-<平台>/scripts/domain/deploy/install.sh
```

2. 为容器运行时拉取处理器镜像：

```sh
podman --url unix:///run/devdesk-containers/engine.sock pull "$(cat /opt/devdesk/scripts/domain/deploy/worker-image)"
```

3. 放置领域包，权限为 `644`，例如 `/opt/devdesk-packages/service.zip`。

4. 在数据库中创建一个应用账户（例如 `CREATE ROLE devdesk_app LOGIN PASSWORD ...`），无需额外权限（若启用 Patroni 高可用管理器，须额外授予 `pg_monitor`，见[数据库高可用](storage-and-recovery.md#数据库高可用)）。多租户共用一个库时，可为每个租户和角色分别建账户，见[数据库账户与租户隔离](storage-and-recovery.md#数据库账户与租户隔离)。随后编写配置，各文件属主为 root、权限 `0600`：

| 文件 | 内容 |
|---|---|
| `/etc/devdesk/migrate.json` | 只有 `database`，使用数据库所有者 |
| `/etc/devdesk/migrate.env` | `DEVDESK_MIGRATE_ARGS="--application <应用账户>"`，分别建了账户时为 `--accounts <声明文件>` |
| `/etc/devdesk/control.json` | 上面的通用字段和 Control 字段，使用应用账户 |
| `/etc/devdesk/runtime.json` | 上面的通用字段，加上下面的 `containers`。去掉[字段表](configuration.md#字段表)中角色只有 Control 的字段，例如 `tokens`、`webhook`、`alerts`、`web_root` |
| `/etc/devdesk/adapter.json` | 使用 Saga 时才需要，见[业务事务](transactions.md#运行适配器)。目标系统的凭据只写在这里 |
| `/etc/devdesk/agent.json` | 有 Agent 岗位时才需要，格式不同，见 [Agent 执行端](agent-executor.md#配置)。模型的凭据只写在这里 |

```json
{ "containers": { "socket": "/run/devdesk-containers/engine.sock", "directory": "/var/lib/devdesk-handlers" } }
```

`catalog`、`runtime_pool`、`delegate_files` 引用的其他配置，要放在对应账户自己的目录中，例如 `/var/lib/devdesk-control/`，属于该账户，权限 `600`。

5. 建表并授权，再初始化作用域。初始化需要数据库所有者，只做一次：先在 `control.json` 中使用所有者的 `database`，加上 `"bootstrap": true`，启动后停止，再改回应用账户并去掉 `bootstrap`。

```sh
systemctl start devdesk-migrate
systemctl start devdesk@control && systemctl stop devdesk@control
```

6. 检查[每份配置](configuration.md#检查一份配置)，再检查本机还缺什么。两个命令都只读取，一次列出全部问题，有问题时退出码为 1：

```sh
for role in control runtime adapter agent; do
  file=/etc/devdesk/$role.json
  [ ! -e "$file" ] || /opt/devdesk/devdesk-host --role preflight --config "$file" --for "$role"
done
/opt/devdesk/scripts/domain/deploy/check-node.py
```

7. 启动并设为开机启动，没有 Saga 时去掉 Adapter，有 Agent 岗位时加上 `devdesk@agent`：

```sh
systemctl enable --now devdesk@control devdesk@runtime devdesk@adapter
```

单元在角色能够工作后才报告启动完成。启动失败的原因用 `journalctl -u devdesk@runtime` 查看。

## 启动与检查

不用 systemd 时，每个角色都是同一个程序加不同的参数和配置文件：

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/control.json ./devdesk-host --role control --port 9071
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/runtime.json ./devdesk-host --role runtime
```

`GET /live` 表示进程存活，`GET /health` 返回 200 表示能在当前世代写数据库。健康检查不覆盖对象存储和包。Runtime 节点的状态见 `service.health` 的 `runtimes`。

Runtime 启动时实际运行一个处理器容器，并从容器内部读回内存、CPU、进程数上限和能力、网络、文件系统的限制。没有落实时本节点以 `sandbox_unconfined` 停止领取 ESM 请求，说明中列出每一项。rootless 运行时放在系统单元里、使用 cgroupfs 时会静默忽略资源上限，命令照常成功，所以以容器内读到的为准。

一个 Runtime 进程缺省一次执行一个请求，`parallel_requests` 可以调高。每个请求有自己的线程、租约和处理器，一个请求失去执行权不影响其他请求，停机和节点故障时每个请求都会完成当前步骤或交还。处理步骤耗时较长时，调高并发或增加进程都能提高吞吐。轻量步骤的瓶颈在数据库写入，提高得有限，见[本机测量](../plans/domain-service-runtime/HARDENING.md#m3扩容与数据保留)，独占机器上的曲线尚未测得。

用一次提交确认链路可用：

```sh
curl -fsS http://127.0.0.1:9071/rpc \
  -H "Authorization: Bearer $REQUESTER_TOKEN" -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","id":1,"method":"service.submit","params":{"project_id":"<项目>","service":"<服务>","version":1,"request_key":"smoke-1","interaction_mode":"none","input":{}}}'
```

`$REQUESTER_TOKEN` 是 `control.json` 中角色为 `requester` 的令牌。端口默认为 9071，由单元指定。`input` 须符合该服务的 `input_schema`。提交成功表示已受理。网络中断后用相同的 `request_key` 和输入重发。回执仍在线时会取回原结果，回执已清理时会返回 `idempotency_conflict`。先查归档与目标流水，新业务必须另用新键。接口清单见 [HTTP、RPC 与事件参考](../design/reference/rpc.md)，客户端见 [`sdk/service-client`](../../sdk/service-client/index.mjs)。

## 单元与隔离

[`scripts/domain/deploy/`](../../scripts/domain/deploy/) 中的文件由安装脚本复制到系统目录。改动写在 `systemctl edit` 的覆盖文件里，升级时不会丢失。

| 单元 | 账户 | 说明 |
|---|---|---|
| [`devdesk@control`、`devdesk@runtime`、`devdesk@adapter`](../../scripts/domain/deploy/devdesk@.service) | 与角色同名，如 `devdesk-control` | 每个角色一个账户。配置由 `LoadCredential` 注入，其他账户读不到 |
| [`devdesk@agent`](../../scripts/domain/deploy/devdesk@agent.service.d/role.conf) | `devdesk-agent` | [Agent 执行端](agent-executor.md)，可以装在另外的机器上，不需要数据库与对象存储 |
| [`devdesk-migrate`](../../scripts/domain/deploy/devdesk-migrate.service) | `devdesk-migrate` | 离线[升级表结构](storage-and-recovery.md#升级表结构)。启动时先停止三个角色，完成后需要重新启动它们 |
| [`devdesk-containers.socket`](../../scripts/domain/deploy/devdesk-containers.service) | `devdesk-containers` | rootless Podman，由该账户的用户管理器运行，开机自动启动。该账户不持有任何凭据 |
| [`devdesk-agent-containers.socket`](../../scripts/domain/deploy/devdesk-agent-containers.service) | `devdesk-agent-containers` | 同上，只给 Agent 执行端使用 |

- **只有 Runtime 能使用容器运行时。** 它和 Podman 之间通过 `/run/devdesk-containers/engine.sock` 连接。处理器在容器内的用户映射为一个没有账户的从属编号。处理器的输出不写入日志。
- **处理器文件**在 `/var/lib/devdesk-handlers`，由 Runtime 写入，Podman 只能按路径读取。不使用临时目录，因为单元的 `PrivateTmp` 使 Podman 看不到它。
- **停止**只向 Host 发送 `SIGTERM`。单元时限 90 秒，要长于 `stop_drain_ms` 加 `stop_grace_ms`，Adapter 还要长于目标声明的应答时间。`check-node.py` 会核对前者。
- **网络**默认只放行本机地址。数据库、对象存储、代理或目标系统在其他机器时，用覆盖文件放行：

```ini
# systemctl edit devdesk@adapter
[Service]
IPAddressAllow=203.0.113.0/24
```

容器运行时的管理命令在它的用户管理器中执行：

```sh
systemctl --user -M devdesk-containers@.host status devdesk-containers.service
```

升级时解包新版本，运行新目录中的 `install.sh`，再按需执行 `devdesk-migrate`，最后重启各角色。处理器镜像的摘要变化时先拉取新镜像。

另有两份模板：[`devdesk-evidence.service`](../../scripts/domain/deploy/devdesk-evidence.service) 用于改进证据的增量同步，[`haproxy.cfg`](../../scripts/domain/deploy/haproxy.cfg) 是两台 Control 的负载均衡示例，关闭自动重试，以 `/health` 摘除故障节点。

## 对外提供服务

Control 不提供 TLS，也不限流。默认只监听本机，由同一台机器上的反向代理或隧道对外。用 `listen` 改为其他地址时，前面必须有：

- 终结 TLS 的代理。令牌以明文经过代理与 Control 之间的网络，这一段必须是受信任的私有网络或隧道。
- 限流和请求大小限制。
- 防火墙规则，只允许代理访问该端口。单元默认只放行本机，要用 `IPAddressAllow` 加上代理的地址。

跨机隧道和出口白名单由部署方提供。网关不要自动重试写请求。

## 容器镜像

[`image/Dockerfile`](../../scripts/domain/deploy/image/Dockerfile) 从解包的发布包构建一个镜像，包含 Host、`curl` 和 CA 证书，以用户 65532 运行，没有凭据：

```sh
docker build -f <发布目录>/scripts/domain/deploy/image/Dockerfile -t devdesk-host:<版本> <发布目录>
docker run -d --read-only --cap-drop=ALL --security-opt=no-new-privileges --tmpfs /tmp:mode=1777 --stop-timeout 90 \
  -v <配置目录>:/run/devdesk:ro -v <领域包目录>:<领域包目录>:ro -p 127.0.0.1:9071:9071 \
  devdesk-host:<版本> --role control --port 9071
```

配置目录中的 `cluster.json` 属于用户 65532，权限 `600`。容器内的 Control 要设置 `"listen": "0.0.0.0"`，对外范围由端口映射决定。

| 角色 | 容器部署 |
|---|---|
| Control、Adapter | 支持 |
| Runtime，只有 WASM 包 | 支持，处理器在进程内解释执行 |
| Runtime，有 ESM 包 | **不支持**，使用上面的 systemd 部署。镜像中没有容器运行时，这样的节点报告 `node_unusable`，不领取 ESM 请求 |

ESM 处理器需要容器运行时。把宿主机的套接字挂进容器，等于让该容器控制宿主机上的所有处理器，还要求两侧的处理器目录路径一致。在容器里再运行容器则需要放宽能力和命名空间限制。两种做法都会削弱隔离。

## 多服务部署

**一个 Control 端口提供多个服务。** 主配置的 `catalog` 把别名映射到其他 Control 配置文件的绝对路径。主服务的路径不变，成员服务挂在 `/services/<别名>` 下。`GET /catalog` 只列出该令牌有权发现的入口。成员配置不能再带 `catalog`，作用域和服务身份不能重复。切换前先做只读比较：

```sh
python3 scripts/domain/catalog.py /etc/devdesk/next.json --against /etc/devdesk/control.json
```

**一个 Runtime 进程执行多个服务。** 主配置的 `runtime_pool` 列出其他 Runtime 配置的绝对路径。调度按租户、项目、服务轮转领取。成员配置不能带 `tokens`、`runtime_pool` 和 `containers`。

服务数量没有固定上限。同一进程中使用同一数据库的服务共用连接和后台线程，连接数取各配置 `connections` 的最大值，不随服务数量增长。一个服务的事务变慢时，最多占用其中一半，其余留给别的服务。

**一个成员不可用时，其他成员照常工作。** 每个成员单独加载，主服务也一样：

| 情况 | 处理 |
|---|---|
| 数据库连不上、正在切换、尚未由首个 Control 建表 | 每秒重试，没有次数上限，恢复后自动加入。启动时已停机和运行中停机的处理相同。调用返回 503 和 `service_unavailable`，带 `Retry-After`，没有执行任何操作 |
| 配置、包、库账号、世代或身份不对 | 标记为 `refused`，不再重试。调用返回 503 和 `service_misconfigured`，不带重试标记。改正后重启进程 |
| 主配置本身属于上一行，或目录自相矛盾：别名或路径不合法、作用域或服务身份重复 | 进程启动失败。主配置同时决定监听地址和并发数，错误应在启动时立即暴露。身份重复时无法判断应以哪一份为准 |

进程先尝试全部成员一次，再报告启动完成，最多等待 10 秒。未加载的成员和原因写入日志和 systemd 状态，也出现在 `/health`、`/catalog` 和主服务的 `service.health`。Runtime 与 Adapter 没有 HTTP 端口，只有前两处。

**跨包调用。** 调用方用 `dependencies` 声明目标服务的版本、摘要、项目、环境和传输方式，用 `delegate_files` 给出目标的私有配置。目标用 `delegators` 反向授权。`transport` 为 `local` 时两个作用域在同一数据库，子请求与父步骤一起提交。为 `outbox` 时按稳定键重复投递到另一个数据库，该库停机时只有委托等待。子请求只能做计算，不能写业务实体、发起人工交互或再次委托。实现见 [`delegation.rs`](../../crates/host/src/cluster/delegation.rs)。

**共享同一商户或库存。** 相关部署必须使用同一个数据库，并配置相同的 `arbitration`（`system_id`、`database`、`space`、`targets`），由唯一索引裁定业务键和目标流水的归属。两个独立数据库各记一份账，无法防止重复扣款。
