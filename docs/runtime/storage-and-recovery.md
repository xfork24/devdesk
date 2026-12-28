# 存储与恢复

Control、Runtime 和 Adapter 都不在内存或本机磁盘上保存业务状态。PostgreSQL 是每个作用域唯一的写入权威，对象存储保存文件正文。

## 数据放在哪里

| 位置 | 内容 |
|---|---|
| `runtime_authority` | 作用域的写入世代 `generation`、启停开关、事件游标和账本格式 |
| `runtime_record` | 按类型和键保存的当前记录：请求、业务实体、发布、节点、授权、待发任务、对象引用。`due` 是到期索引 |
| `runtime_tally` | 每个作用域一行计数：占用的对象字节数、租约丢失总次数。由触发器在同一事务内维护 |
| `runtime_events` | 每次提交的事件与检查点。同一请求的同一修订只能写入一次。检查点存为相对上一份完整检查点的差异，用视图 `runtime_history` 读取完整内容 |
| `runtime_retention_policy`、`runtime_retention` | 已声明的保留策略，以及清理声明链的末端，见[保留与清理](#保留与清理) |
| `runtime_fact` | v2 布局下的事务账本，按类型分区 |
| 对象存储 | 输入、中间文件、交付文件、分发的 ZIP 和归档 |

表结构由 [`sql/runtime/`](../../sql/README.md#postgresql-运行时) 下带版本号的脚本定义，见[升级表结构](#升级表结构)。读写实现见 [`service_cluster.rs`](../../crates/adapters/src/storage/service_cluster.rs)。

对象先登记预留再上传，提交引用时才固定。预留 5 分钟内没有被引用的对象会被回收。已固定的对象、历史和记录只在部署声明了[保留策略](#保留与清理)后才会清理，没有声明时容量随请求量持续增长。

## 检查点

检查点是下一个执行者继续调用所需的已提交事实：包摘要与契约、输入和文件引用、步号、处理器状态、上一步回执、待答问题和修订。它不包含进程内变量、调用栈或模型的内部状态。

处理器每次返回新状态和一个效果。Runtime 先提交意图，再在事务外执行慢操作，最后核对执行权并提交结果。提交前中断时，接管者复用已记录的外部结果；外部结果不明时先核对。

请求首次结束时登记归档截止修订，Control 异步把此前的事件与检查点封存到对象存储。之后出现的争议写入在线记录，不改动归档。

## 保留与清理

默认不删除任何历史。在 Control 配置中加入 `retention` 后，Control 把早已结束的请求压缩为归档，每次一个请求：

```json
"retention": {
  "revision": 1,
  "finished_ms": 2592000000,
  "repeat_ms": 604800000,
  "objects_ms": 2592000000,
  "signing_key": "<32 字节 Ed25519 种子的 Base64>"
}
```

| 字段 | 说明 |
|---|---|
| `revision` | 策略修订。修改任何字段都要加一。持有旧修订的 Control 停止清理，同一修订内容不同时也停止，并告警 `retention_policy_mismatch` |
| `finished_ms` | 请求的最后一个事件之后，完整历史在线保留多久 |
| `repeat_ms` | 原回执最短在线保留期，过期不释放请求键。实际窗口取它与 `finished_ms` 中较大者 |
| `objects_ms` | 可选。从未被引用的上传经过这么久后停用，再经过同样时间删除字节。缺省不清理文件 |
| `signing_key` | 清理声明的签名私钥。公钥随策略登记到数据库 |

顺序固定：重新计算归档并与登记摘要比较，把随请求删除的记录写成另一份文件，从每个副本读回两份文件并核对摘要，签署声明，最后在一个事务内删除。任何一步中断都不丢数据，下一轮重做。

**删除的内容。** 该请求的事件、提交回执、命令回执、外部事实、委托、回调和 Agent 记录，以及请求记录本身。变更日志中对应的条目一起删除。

**保留的内容：**

- 账本、业务键占用、业务实体、发布证据和审计记录。
- 有账本条目的请求保留请求记录与全部防重记录，只移走事件。以后的退款仍以原交易为准，重复提交仍返回原请求。
- 归档条目，其中有签名声明、负责人、终态和引用的文件。被引用过的文件一直保留。

**暂不清理的请求**保持完整，`service.health` 的 `retention.oldest_held` 列出编号、原因和开始时间：

| 原因 | 含义 |
|---|---|
| `operation_open` | 账本中有未结清的操作或占用 |
| `agent_open` | Agent 有待批准或已批准未执行的写入、请求失败或取消后还没有撤销的写入，或有未核算的模型费用 |
| `disputed` | 存在争议或入账冲突 |
| `work_due` | 还有待投递的回调、委托或外部操作 |
| `history_incomplete`、`archive_differs`、`archive_unreadable` | 历史不全，或归档与数据库不一致、读不回来。需要人工检查 |
| `layout_changing` | 正在切换账本布局 |

**已清理的请求。** 所有者和管理员查询时得到 `request_archived`（HTTP 410），管理员用 `service.archive` 读取历史，加 `"document": "records"` 读取一起归档的记录。变更流的游标早于清理位置时返回 `resync_required`：重新列出请求，再从返回的 `feed_cursor` 继续。所有服务的 `request_key` 在原服务与调用主体范围内永久防重。清理提交回执时，同一事务保留键摘要和占用标记。同键重提返回 `idempotency_conflict`，新业务必须用新键。此前版本已清理且没有可追溯记录的键无法自动补回。切换前核对离线队列、外部业务账本及历史归档，未核清的请求不要换键重发。升级所有受理和清理节点后再启用清理，回退到不识别防重记录的版本前必须停止写入。

**审计。** 每份声明写明请求、事件游标、归档摘要和上一份声明的摘要，末端的签名覆盖整条链。[`retention.py`](../../scripts/domain/retention.py) 核对链、签名和游标的完整覆盖，加 `--store` 时逐份读取归档。它只读取，使用 `PG*` 环境变量连接数据库：

```sh
python3 scripts/domain/retention.py "$SCOPE" --public-key "$KEY" --store /etc/devdesk/control.json
```

更换签名私钥时修订加一，并向审计工具同时提供新旧公钥。删除 `retention` 配置即停止清理，已清理的内容只能从归档读取。

## 租约与接管

每个请求同时只有一个执行者。Runtime 领取时得到新的 `epoch` 和租约期限，执行期间每隔三分之一租期续租。提交时核对节点、代次、修订、租约和停滞期限，任何一项不符都会拒绝。

| 故障 | 结果 |
|---|---|
| Runtime 收到 `SIGTERM` | 停止领取，等当前步骤提交或主动交还请求后退出，其他实例立即接手。超过 `stop_grace_ms`（默认 30 秒）时终止处理器，已发出的付费识别除外 |
| Runtime 崩溃或断网 | 租约到期（默认 30 秒）后，其他实例从最近的检查点继续 |
| Runtime 节点的容器运行时或处理器镜像不可用，或没有落实隔离限制 | 该节点停止领取并退出就绪，请求由其他节点执行。执行中遇到时步骤推迟重试。`service.health` 的 `runtimes` 给出节点和原因，恢复后自动领取 |
| 处理器单次运行超过 15 秒 | 终止处理器，步骤按递增间隔重试，没有次数上限。原因为 `domain_worker_timeout`，保留在 `last_step_error` |
| 处理步骤卡住，进程仍在 | 超过 `stall_ms`（默认 5 分钟）后续租失败，迟到的提交被拒绝 |
| 同一请求反复丢失租约 | 超过 `retry_limit`（默认 8）后转为 `blocked`，错误为 `lease_losses_exhausted` |
| Control 退出 | 其他 Control 继续服务。客户端用原提交键重试，事件按游标续读 |
| PostgreSQL 不可写 | 该库上服务的 `/health` 失败，Runtime 停止领取它们的请求。同一进程中其他库上的服务不受影响。启动时库已停机，进程照常启动并持续重试。续租在租约到期前持续重试，期间恢复则继续原步骤，否则由其他实例接管 |
| 连接未断开但不再有应答 | 数据库连接在 8 秒内放弃并重建，`/health` 随即变为失败。对象存储按 `stall_ms`、外部目标按它声明的时限放弃。需要核对的提交按原键重新查询 |
| 一份对象存储不可用 | 从另一份读取，已有的文件都可用。需要写入文件的步骤和上传推迟，返回可重试的 `object_unavailable`。恢复后自动比对并补写，`object_degraded` 告警随之解除 |
| 对象存储全部不可用 | 不涉及文件的步骤继续执行。读写文件的步骤和归档推迟并退避，恢复后自动继续。归档连续失败时，两次尝试最多间隔 5 分钟 |
| Adapter 在发送后退出 | 操作保持 `sent`，由下一个适配器按原键查单 |

等待人工、定时或外部信号时不占用执行者。再次可运行时，任何兼容实例都可以领取。`locality_ms`（默认 0，上限 2000）可以短暂优先原进程。原进程异常退出后，它处理过的请求最多多等一个 `locality_ms`。

应用进程之间没有选主或投票。节点再多，也必须通过数据库取得写权。

## 数据库高可用

一个作用域只能有一个可写主库，可以使用一主多备。应用不选主，也不自行判断旧主是否已经停写。`durability` 决定何时算“已确认”：

| 配置 | 主库崩溃时 | 适用 |
|---|---|---|
| 不写 | 已确认的请求可能丢失。启动日志、预检的 `warnings` 和 `service.health` 都给出 `durability_off` | 开发，或可以接受丢失的服务 |
| `timeline` 和 `standby` | 已确认的记录不丢失。换主后停止受理，按[五阶段交接](#五阶段交接)恢复 | 没有高可用管理器，或只做计划内切换 |
| `manager` | 已确认的记录不丢失。进程自己找到新主库并继续，不需要签名 | Patroni |

```json
{ "durability": { "system_id": "<数据库系统标识>", "timeline": "00000001", "standby": "<同步备库名>" } }
{ "durability": { "system_id": "<数据库系统标识>", "manager": {
    "kind": "patroni", "cluster": "<scope 名称>",
    "members": ["https://db1:8008", "https://db2:8008", "https://db3:8008"],
    "authority": "/etc/devdesk/patroni-ca.pem" } } }
```

启用后，每次关键事务都检查主库可写、`fsync`、同步提交、系统标识、时间线和同步备库，并等待备库持久化到对应位置。条件不满足时拒绝确认，恢复后自动继续。

### 支持的拓扑

| 拓扑 | 非计划切换 | 验证情况 |
|---|---|---|
| Patroni 4、etcd 3、三个 PostgreSQL 17，`synchronous_mode: true` | 自动 | [runtime_failover.py](../../tests/entrypoints/runtime_failover.py) |
| 两个 PostgreSQL 加 Patroni | 自动，但换主后在旧主回来之前不能确认 | 与上面相同的机制，未单独验证 |
| 主库加一个指名的同步备库 | 停写，五阶段交接 | [runtime_takeover.py](../../tests/entrypoints/runtime_takeover.py) |
| 托管数据库 | 不支持。只承诺计划内切换 | 未验证 |
| `synchronous_mode: quorum`、其他管理器 | 不支持，保持停写 | 无 |

Patroni 的要求：

- `synchronous_mode_strict: true`。不设时，失去全部备库后 Patroni 会关闭同步复制。Host 能发现并停止确认，但主库此时再崩溃，恢复的数据可能包含未确认的内容。告警为 `manager_not_strict`。
- `ttl` 减 `loop_wait` 大于 15 秒，默认的 30 和 10 满足。失去锁的旧主库最迟在备库静默 15 秒后不再被任何进程采信，必须早于锁过期。
- 不要修改 `wal_receiver_status_interval`（默认 10 秒），它决定备库多久应答一次。
- `database` 写出全部服务器，或写只指向主库的代理地址，见[连接数据库](deployment.md#连接数据库)。
- Patroni 的 REST 端口要能从每个进程访问，用 `https` 时以 `authority` 指定 CA。端口只读，不需要口令。
- 应用账户需要 `pg_monitor`。`sql/runtime/application.sql` 授予其余权限。

### 自动换主

Patroni 自动完成主备切换时，写入世代 `generation` 保持不变，在途请求、授权、现行规则和租约均继续有效；平台用数据库中的「任期（`runtime_term`）」记录经核验的新主库身份。进程连接到新主库后会逐项核对，全部满足才恢复写入：

| 事实 | 谁来证明 |
|---|---|
| 没有丢失已确认的记录 | 记录持久化到同步备库后才算确认，Patroni 只提升同步备库。每个进程会记录自己见过的同步备库持久化位置，并与新主库历史文件中旧时间线的终点比对 |
| 旧主库无法再确认写入 | 旧主库原本等待的同步备库已成为新主库，或已切换跟随新主库，旧主库上的读写均无法再获得同步确认 |
| 新主库持有有效任期 | Patroni 的 `/leader` 接口对该节点返回 200，且系统标识、时间线与启动时间与当前连接的数据库实例一致 |
| 不会回退到旧时间线 | 进程拒绝使用时间线早于已知记录的数据库实例 |

首个完成核对的进程把任期写入 `runtime_term`，附上依据。此后启动的进程在管理器不可用时可以依据这条登记继续。

旧的 Control、Runtime 和 Adapter 恢复后同样安全：连着旧主库的得不到确认，连到新主库的先核对任期，再受世代、租约和修订约束。已发出而结果不明的外部操作保持 `sent`，先向目标查单，不会直接重发。

核对不成立时保持停写，日志记录 `database.term_refused`，`/health` 给出原因：

| 原因 | 含义与处理 |
|---|---|
| `standby_unavailable` | 没有同步备库，或它超过 15 秒没有应答。恢复备库后自动继续 |
| `database_standby` | 地址中的服务器都是只读备库，通常是正在换主 |
| `failover_unproven` | 新时间线没有管理器证明。检查 `members`、`cluster` 和 REST 端口。日志写明缺少哪一项 |
| `database_superseded` | 连到了时间线更早的服务器，即旧主库。Patroni 会把它改为备库 |
| `confirmed_records_lost` | 新主库缺少已确认的记录。整个库的作用域都被关闭，按下面的手册处理 |

换主后才启动的进程没有自己的记录，它只依据管理器登记任期并开始确认。如果此后某个见过更新位置的进程发现缺少记录，整个库在那一刻关闭。这段时间里已经确认的请求留在新时间线上，仍然有效，清单中要与缺少的部分分开。

剩余风险：同步模式被人关闭，随后落后的服务器被提升，并且所有见过更新位置的进程都已退出，此时没有进程能发现丢失。`manager_not_synchronous` 告警出现时不要重启全部进程。

### 数据库换主

计划内切换：用 `patronictl switchover`，不需要改配置。

主库崩溃：不需要操作。确认 `service.health` 的 `database.timeline` 已更新，再修复旧主库。旧主库由 Patroni 用 `pg_rewind` 重新加入。

`confirmed_records_lost`：

1. 不要删除旧主库和旧备库的数据目录，缺少的记录可能还在上面。日志和 `runtime_term.refused` 给出确认到的位置与新主库的终点。
2. 分清两部分：旧时间线上丢失的，以及新时间线从 `runtime_term.at` 到关闭之间又确认的。后者在当前库中。
3. 新时间线上没有确认过请求，并且能让有完整数据的服务器重新成为主库时，优先这样做，再以 `replica` 方式交接。
4. 不能时，列出缺少的请求和外部流水，与调用方和目标系统结清，再以 `reduced` 方式交接。

### 五阶段交接

恢复备份、没有管理器的换主、以及任何证明不完整的情况，都用五个独立签名换成新的 `generation`。只修改连接地址不能证明旧库已经停写。

1. 隔离旧主、旧连接和业务出口，关闭原写入权威。有负载时用 `SELECT runtime_close('<作用域>')`，它先排队取得作用域，直接更新 `runtime_authority` 可能长时间等不到行锁。
2. 提升备库或恢复备份，核对请求、撤权、账本、事件和对象。用 [`witness.sql`](../../sql/runtime/witness.sql) 计算候选库的摘要，填入 `digest` 和 `cursor`。v2 布局使用带 `_v2` 的脚本。
3. 用 [`recovery_inventory.py`](../../scripts/domain/recovery_inventory.py) 逐份核对对象与包。
4. 清理过历史的库，先运行[清理审计](#保留与清理)。SQL 只核对声明覆盖了全部事件，不验证签名。
5. 用 [`handover.py`](../../scripts/domain/handover.py) 执行五个阶段。
6. 用新世代启动应用，核对未结交易后再放行流量。

身份中的 `mode` 说明候选库与旧库的关系：

| `mode` | 数据库核对什么 |
|---|---|
| `planned` | 候选库在关闭后没有再变化 |
| `replica` | 另要求候选库的历史中，`source_timeline` 的终点不早于 `confirmed_lsn`。两者来自主库在线时最后一次运行的 [`continuity.sql`](../../sql/runtime/continuity.sql)。快照之后又写入的记录已在候选库中，不妨碍交接 |
| `reduced` | 已知缺少确认过的记录。`storage` 角色签署缺少的清单（`missing_records_listed`），`settlement` 角色签署它们已结清（`missing_records_settled`） |

五个阶段依次由 `fencing`、`storage`、`security`、`settlement`、`release` 五个外部角色核实并签发 Ed25519 票据。工具验证签名、时效和必需事实，再调用 [`handover.sql`](../../sql/runtime/handover.sql)。签发时间与执行时间相差不能超过 30 秒，票据有效期不超过 5 分钟。第五张票据的 `final_digest` 取自 `runtime_handover.rotated_digest`。

只有第二阶段读取全部内容，耗时随历史增长，没有客户端时限。它同时封存候选库，之后的阶段只核对封存后没有任何行变化。

有 Patroni 时，第一张票据的事实由 [`fencing.py`](../../scripts/domain/fencing.py) 从管理器和服务器读取，缺少任何一项都不生成票据。没有应答的成员要由人关机后用 `--switched-off` 写明。`fencing` 角色核对打印的依据后签名：

```sh
python3 scripts/domain/fencing.py control.json identity.json --adapters-stopped > step1.json
python3 scripts/domain/recovery_inventory.py "$SCOPE" /etc/devdesk/recovery.json
python3 scripts/domain/handover.py step1.json --trust /etc/devdesk/recovery-trust
```

无法证明数据连续时保持停写。没有启用五阶段交接的小规模部署，可在完全停写并取得库外摘要后使用 [`rotate.sql`](../../sql/runtime/rotate.sql) 或 [`rotate_v2.sql`](../../sql/runtime/rotate_v2.sql)。

把指名备库的部署改为 `manager`：停止全部进程，修改配置，先启动 Control。世代不变。反向修改需要新世代。

### 无包恢复

原包已撤销或丢失时，配置 `recovery_only: true` 启动 Control 和 Adapter。它们不加载 ZIP，不受理新请求，只允许查询、取消、撤权、核对和逆向操作。Runtime 不支持该模式。

## 升级表结构

数据库的 `runtime_schema` 记录已执行的版本，每个版本对应一个 `sql/runtime/NNN.sql`（当前最新版本为 v11）。每个进程启动时核对版本，与自己支持的版本不同就拒绝启动：

| 原因 | 含义与处理 |
|---|---|
| `schema_outdated` | 库比程序旧。用数据库所有者执行下面的迁移命令 |
| `schema_newer` | 库已被更新的发布升级。改用对应发布的程序，不能退回 |
| `schema_missing` | 空库。用 `bootstrap: true` 启动首个 Control，由它建表 |

迁移由数据库所有者离线执行，应用账户没有建表权限。配置文件只需要 `database` 一个字段，权限同样是 `0600`：

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/owner.json devdesk-host --role migrate --status
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/owner.json devdesk-host --role migrate --application runtime_application
```

- 命令先取得迁移锁，同时只有一个在执行。每个版本一个事务，中断后重跑会从缺少的版本继续。
- 没有版本表的旧库也用同一条命令接管，版本 1 和 2 的语句都可以重复执行。
- `--check` 只读：用全部记录重算 `runtime_tally` 并比较，不一致时以 `counters_differ` 结束。恢复备份后执行一次。停写后用视图 `runtime_recount` 的值改写该表即可修正。
- 某张表被长事务占用超过 10 秒时，以 `schema_in_use` 结束，稍后重跑即可。
- 从版本 7 或更早升级后，先用升级前的配置启动 Control。它核对旧登记，把配置中的值登记为现行规则的第一次修订，其他进程等它完成。配置与旧登记不同时以 `scope_mismatch`、`coordination_mismatch`、`scheduler_policy_mismatch`、`release_policy_mismatch` 或 `control_policy_drift` 拒绝。全部进程换成新程序后再在线修改，见[配置变更](operations.md#配置变更)。
- 已有写入权的账户在每次迁移后自动补齐新表的权限。`--application` 用来加入新账户，可以重复。这样的账户能读写库内全部租户，见[数据库账户与租户隔离](#数据库账户与租户隔离)。

## 数据库账户与租户隔离

多个租户共用一个库时，给每个服务目录、每个角色各建一个数据库账户，并声明它负责的作用域。行级策略按账户过滤全部 `runtime_*` 表、分区和视图，查询漏写作用域条件，或者账户的口令泄露，都读不到其他租户的数据。

| 账户的角色 | 在自己的作用域内能做什么 |
|---|---|
| `control` | 全部应用操作 |
| `runtime` | 执行请求。读不到令牌、规则、审计、告警和发布决定。发布登记、受理开关和配额归属只读 |
| `adapter` | 与 `runtime` 相同，另可读取审批人名单和撤权记录，看不到令牌摘要 |
| `service` | 用 `--application` 登记的单一账户，拥有全部作用域和全部角色的权限 |

账户能做什么由 [`application.sql`](../../sql/runtime/application.sql) 授权，能看到谁的数据由 `runtime_account` 表决定，该表只有数据库所有者能写。以所有者权限执行的函数都先核对调用账户的作用域。每个作用域的唤醒通知使用各自的频道，频道名只有它的账户能读到。

### 声明账户

账户由数据库管理员创建，不能是超级用户，也不能有 `BYPASSRLS`、`CREATEROLE`、`REPLICATION`、schema 的 `CREATE` 权限，或者属于所有者和其他已声明账户的角色。不符时以 `account_unbounded` 拒绝。声明文件不含口令：

```json
{ "accounts": {
  "north_control": { "role": "control", "scopes": [{ "namespace": "prod", "tenant": "north" }] },
  "north_runtime": { "role": "runtime", "scopes": [{ "namespace": "prod", "tenant": "north" }] }
} }
```

```sh
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/owner.json devdesk-host --role migrate --accounts /etc/devdesk/accounts.json
```

`namespace` 和 `tenant` 与部署配置一致。重复执行时，文件中列出的账户以文件为准，未列出的账户保持不变。登录角色也可以不直接声明，而是加入一个已声明的角色，便于轮换口令期间让新旧两个登录账号平滑并存。委派的父子服务位于同一数据库时，两侧作用域都须写入同一账户的 `scopes`。作用域可以先声明后初始化，初始化仍由数据库所有者执行。

### 从单一账户切换

切换不改动业务数据。有多个 Control 和 Runtime 时逐个重启，受理不中断。每一步之后都可以停下来，旧账户在最后一步之前一直有效。

1. 用所有者执行 `--role migrate`，升级表结构。
2. 创建新账户，写声明文件，执行 `--accounts`。报告中每个账户的 `started` 应等于 `scopes`，不等说明有作用域名写错或还没初始化。
3. 把各配置文件的 `database` 换成新账户，逐个重启 Control、Runtime 和 Adapter。
4. 确认没有进程和工具还在用旧账户：`SELECT usename, count(*) FROM pg_stat_activity GROUP BY 1`。
5. 收回旧账户的全部权限：`--role migrate --withdraw runtime_application`，并从 `migrate.env` 去掉它的 `--application`。
6. `service.health` 的 `separation` 应为 `{"account": "control", "separated": true, "reason": null}`。

没有隔离时，`service.health` 的 `separation.reason` 给出原因，每个进程启动时记录一次 `tenants.not_separated`：

| `reason` | 含义 |
|---|---|
| `account_is_owner` | 进程使用数据库所有者或超级用户 |
| `account_has_every_scope` | 进程使用 `--application` 登记的账户 |
| `another_account_has_every_scope` | 本进程的账户已隔离，库里还有能读写全部租户的账户 |

部署前的 `--role preflight` 加上 `--database`，会用目标配置的账户做同样的检查。账户没有声明所需作用域时，进程以 `account_not_declared` 拒绝启动，角色不符时以 `account_role_mismatch` 拒绝。

### 隔离之外的部分

- 数据库所有者、超级用户，以及用它们连接的离线工具和备份。
- 数据库的公共目录：账户名、连接数、表的总大小和总行数，以及咨询锁。知道其他作用域摘要的人能占住它的咨询锁，影响的是可用性。
- 对象存储。文件按作用域分目录，但各服务共用配置中的桶凭据。需要在存储侧也隔离时，给每个租户配置自己的桶和凭据。
- 主库的任期记录由全库共用。已声明的账户都能登记任期，也能以已确认记录缺失为由停止全库写入。
- 请求记录里的审批内容，同一租户的 Runtime 账户能读到。
- 共享仲裁空间中的业务键：其他作用域只能得知某个键已被占用。
- 配额组只在同一租户内生效，不同租户写同一个组名时各算各的。

## v2 账本布局

默认布局把一个作用域的事务账本存为单条记录，账本变大后每次命令都要读写全部历史。v2 把账本拆到 `runtime_fact`，能确定影响范围的命令只锁相关的请求、业务键和资源。

两种布局都按请求加锁，不同请求的步骤可以同时提交。区别在账本：v1 的账本是一条记录，涉及事务的提交逐个进行。v2 中 `POST /transactions` 的命令可以并行，Saga 步骤仍要锁住整个账本。没有业务事务的服务不受布局影响。默认仍是 v1。

迁移按作用域单独进行，由数据库所有者执行：

1. 确认表结构是当前版本，v2 所需的表已包含在内。
2. 执行 [`backfill.sql`](../../sql/runtime/backfill.sql) 回填。此时仍以旧格式为准，可以重跑。
3. 停止流量，退出所有旧进程，执行 [`activate.sql`](../../sql/runtime/activate.sql) 核对并切换。
4. 需要退回时同样停流，执行 [`rollback.sql`](../../sql/runtime/rollback.sql)。存在差异时脚本保留 v2。

```sh
psql -X -v ON_ERROR_STOP=1 -v scope="$SCOPE" -f sql/runtime/backfill.sql
```

已有部署首次启用共享仲裁时，先关闭所有旧写入方，再用 [`import_occupations.sql`](../../sql/runtime/import_occupations.sql) 补录历史业务键和目标流水。缺少历史记录时，配置了 `arbitration` 的 Control 会拒绝启动。

## 备份

配置了 `objects_ms` 时，数据库备份的可用期不能超过它，否则备份引用的文件可能已被删除。

备份必须同时包含全部 `runtime_*` 表与序列、索引和授权，以及对象存储中已固定的对象。使用物理复制或整库 `pg_dump`。只导入数据时要先停用触发器（`pg_restore --disable-triggers`），否则 `runtime_tally` 会重复计数。恢复后的库要通过上面的摘要核对，才能用新世代开放写入。
