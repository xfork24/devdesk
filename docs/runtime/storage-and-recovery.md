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
| `repeat_ms` | 重复提交在多长时间内仍返回原回执。实际窗口取它与 `finished_ms` 中较大者 |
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

**已清理的请求。** 所有者和管理员查询时得到 `request_archived`（HTTP 410），管理员用 `service.archive` 读取历史，加 `"document": "records"` 读取一起归档的记录。变更流的游标早于清理位置时返回 `resync_required`：重新列出请求，再从返回的 `feed_cursor` 继续。窗口过后，再次使用同一个 `request_key` 会建立新请求。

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

一个作用域只能有一个可写主库，可以使用一主多备。应用不负责选主，也不能自行判断旧主是否已经停写。

普通配置只检查世代和启停开关。需要防止“主库已确认、备库未收到”的写入被当作成功时，设置 `durability`：

```json
{ "durability": { "system_id": "<数据库系统标识>", "timeline": "00000001", "standby": "<同步备库名>" } }
```

启用后，每次关键事务都检查主库可写、`fsync`、同步提交、系统标识、时间线、指定的同步备库，以及不超过 2 秒的时钟偏差，并等待备库持久化到对应位置。条件不满足时拒绝确认。它需要 PostgreSQL 的控制信息和复制状态读取权限，并且 `synchronous_standby_names` 必须恰好是配置的名称。

### 数据库换主

换主改变整个写入世代，与节点接管是两回事。只修改连接地址不能证明旧库已经停写。

1. 隔离旧主、旧连接和业务出口，关闭原写入权威。有负载时用 `SELECT runtime_close('<作用域>')`，它先排队取得作用域，直接更新 `runtime_authority` 可能长时间等不到行锁。
2. 计算并在库外保存状态摘要。源库在线时用 [`continuity.sql`](../../sql/runtime/continuity.sql)，关闭写入后用 [`witness.sql`](../../sql/runtime/witness.sql)。v2 布局使用带 `_v2` 的脚本。
3. 提升备库或恢复备份，核对请求、撤权、账本、事件和对象。
4. 用 [`recovery_inventory.py`](../../scripts/domain/recovery_inventory.py) 逐份核对对象与包。
5. 清理过历史的库，先运行[清理审计](#保留与清理)。SQL 只核对声明覆盖了全部事件，不验证签名。
6. 用 [`handover.py`](../../scripts/domain/handover.py) 执行五阶段交接，换成新的 `generation`。
7. 用新世代启动应用，核对未结交易后再放行流量。

五个阶段依次由 `fencing`、`storage`、`security`、`settlement`、`release` 五个外部角色核实并签发 Ed25519 票据。工具验证签名、时效和必需事实，再调用 [`handover.sql`](../../sql/runtime/handover.sql)。签发时间与执行时间相差不能超过 30 秒，票据有效期不超过 5 分钟。

```sh
python3 scripts/domain/recovery_inventory.py "$SCOPE" /etc/devdesk/recovery.json
python3 scripts/domain/handover.py step1.json --trust /etc/devdesk/recovery-trust
```

无法证明数据连续时保持停写。没有启用五阶段交接的小规模部署，可在完全停写并取得库外摘要后使用 [`rotate.sql`](../../sql/runtime/rotate.sql) 或 [`rotate_v2.sql`](../../sql/runtime/rotate_v2.sql)。

### 无包恢复

原包已撤销或丢失时，配置 `recovery_only: true` 启动 Control 和 Adapter。它们不加载 ZIP，不受理新请求，只允许查询、取消、撤权、核对和逆向操作。Runtime 不支持该模式。

## 升级表结构

数据库的 `runtime_schema` 记录已执行的版本，每个版本对应一个 `sql/runtime/NNN.sql`。每个进程启动时核对版本，与自己支持的版本不同就拒绝启动：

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
- 已有写入权的账户在每次迁移后自动补齐新表的权限。`--application` 用来加入新账户，可以重复。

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
