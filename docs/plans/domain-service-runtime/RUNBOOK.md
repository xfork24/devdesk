# 领域服务运行时试点操作手册

[计划](PLAN.md) · [初验与限制](FOLLOWUP.md) · [事务规则](TRANSACTIONS.md)

## 在隔离环境复跑

从仓库根目录运行。使用独立端口、临时 PostgreSQL 17 容器和本机 MinIO。每组退出时删除临时基础设施，保留指定输出目录的证据。不得复用真实凭据、用户数据集或业务账套。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
cargo build --locked -p devdesk-host
OUT="$(mktemp -d)"
python3 -B tests/entrypoints/domain_runtime.py --topology local --suite A --out "$OUT/local"
python3 -B tests/entrypoints/domain_runtime.py --topology processes --suite B,C,N,P --out "$OUT/processes"
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite E,R,F --out "$OUT/machines"
```

需要 Docker、Node、Python、支持 AWS SigV4 的 curl、MinIO 及本仓领域 SDK 和 worker 所需的依赖。machines 使用本机隔离进程、不同目录和独立 ZIP 副本模拟远端。测试脚本中注入的进程暂停、数据库记录丢失和重启仅针对本轮生成的资源。

| 入口 | 要验证的行为 | 额外输入 |
|---|---|---|
| A | 事务回滚、租约反例、独立业务目标 | 无 |
| B | 交互接管、归档、撤权、SDK 分块、SSE 和 Feed | 无 |
| H | 跨 Control 重投、签名与接收端去重 | Cargo 构建测试进程，回环接收端固定先 503 后 204 |
| S | 项目轮转、等待与对象回收 | [调度与代次](SCHEDULING.md) |
| T | 打包服务扣款、独立批次、丢失回执和部分冲正 | [目标与批次示例](../../../tests/entrypoints/runtime_binding_batch.py) |
| V | 远端识别、签名核对和结果丢失 | 同 D 的 ZIP 和 Python，使用本地 HTTPS 测试服务，需 OpenSSL |
| HA、WAL | 双入口、隔离主机、同步备机与恢复 | [HAProxy、容器与证书](HIGH_AVAILABILITY.md) |
| U | 旧库迁移与相邻版本滚动演练 | `DEVDESK_BASE_HOST` 指向上一正式版本的独立构建，本次用 fe82a5437 演练。可选 `DEVDESK_LEGACY_HOST` 指向 36d4076b0，额外运行一次上线前旧库停写迁移。跨注册表拆分的旧进程不能据心跳判为可运行，见[结果与限制](../devdesk-improvement-1228/02-runtime-and-trust/RESULTS.md) |
| I | 受托研发、构建和 Skill 再发布 | 指定 DEVDESK_BASE_HOST 为 36d4076b0 构建的旧 Host 绝对路径。需要 G 的模型与 Python jsonschema |
| J | 等待期间迟到回调、审批重放、交互换题、终态归档及跨请求冲突 | 两个 Control 和[带事务的交互包](../../../tests/entrypoints/runtime_boundary.py) |
| C | 双 Control、预留、审批、派发、核对、补偿及撤权 | 独立本地账本 |
| D、Q | 点检日报、并发与预算 | `--report` 指向点检日报 ZIP，用安装材料依赖和 Pillow、openpyxl 的 Python，设置绝对路径 DEVDESK_PYTHON，启动本地 GLM-OCR |
| E | 租约超时、写权交接、对象服务中断、拒绝残缺副本 | 无 |
| K | 两套 PostgreSQL 与 MinIO 冷切换、切回、缺账及外部扣款未知 | 两个临时容器和两个临时桶 |
| R、F | 签名、双协议、灰度、回退。F 还验证离线证据、隔离重放、热分发和复发跟踪 | 临时签名密钥由测试生成 |
| P | 同一中立包的开发 Host 与集群对照，采集双方 SSE，比较等待后的文件回执及下载内容 | 无 |
| N | 私有依赖与问题转交 | 无 |
| G | 真实 Agent，受控工具、独立批准、原子写入及重放 | 已登录 Pi 的 zai-coding-cn/glm-5.3-flash，涉及模型用量 |
| W | Chromium 查阅归档及更新 OCR 策略 | 在 web 下运行 npm run build:core 并安装 Playwright Chromium |
| L | 两个 Control 各受理及重放，比较 1 与 4 个 Runtime | 每组 100 单 |

## 启动与身份

原开发 Host 启动方式不变。集群运行使用同一个二进制。每个部署只服务一个环境、租户、项目、服务和契约版本。不同业务若竞争同一库存或退款余额，必须共用唯一的仲裁域。切勿在互不知情的数据库或命名空间并发登记同一业务键。

参考 [Pool](../../../tests/entrypoints/runtime_pool.py) 中的隔离配置。将 DEVDESK_CLUSTER_CONFIG 指向普通文件，权限 0600，避免符号链接。示意字段中的尖括号均需由部署方替换，密钥不得提交或交给领域包。

```json
{
  "namespace": "<environment>",
  "tenant": "<tenant>",
  "project_id": "<project>",
  "service": "<public service id>",
  "version": 1,
  "generation": "<unique random writer generation>",
  "database": "postgresql://<db-user>:<secret>@127.0.0.1:<port>/<database>",
  "bucket": "https://<s3-host>/<bucket>",
  "access": "<access-id>",
  "secret": "<s3-secret>",
  "digest": "<sha256>",
  "packages": {"<sha256>": "/absolute/path/service.zip"},
  "tokens": {"<random bearer token of at least 32 bytes>": {"principal": "<id>", "role": "requester", "auth_epoch": 1}},
  "bootstrap": false,
  "lease_ms": 30000,
  "queue_limit": 1000
}
```

1. 仅初始化空库的首个 Control 使用 `bootstrap=true`。运行 `devdesk-host --role control --port 4318`。后续配置关闭 bootstrap。仅绑定回环地址，`GET /health` 检查数据库写权。当前 PostgreSQL 适配器使用 NoTls，跨主机接入必须通过受保护的隧道或代理。S3 使用 us-east-1，HTTP 只允许 127.0.0.1。
2. Runtime 使用相同作用域和世代，移除 tokens、webhook、web_root，提供各自的包路径，运行 `devdesk-host --role runtime`。数据库与存储账号须按部署隔离。对接外部用户时需由网关提供 TLS 和限流。
3. Control 设置 web_root 指向 web/dist/core 绝对路径后，浏览器进入 `/cluster.html`。在各副本配置相同的身份映射。令牌必须分角色发放，可设 expires_at 毫秒时间戳。管理员通过 `service.access.revoke` 提交 principal、role、expected_epoch、command_id，旧代次在所有副本失效。新凭据使用返回的新 auth_epoch。
4. `POST /rpc` 使用 Bearer 和 JSON-RPC 的 method、params。参数含 project_id、service、version。调用方以 request_key 提交，答复与取消使用稳定 command_id。外部订阅用 SDK 的 events 和 feed，前者按请求 seq，后者按全局 cursor。管理员从 service.archive 读取检查点归档，metadata_only 可只查摘要。可为整个部署配置单个受信任 webhook，含相同的 HTTPS url 与 secret，由 Control 出站。接收方按签名、时间窗和稳定的投递 ID 去重。不要用通知代替交易回执。
5. 生产试点采用 managed_release=true、protocol 和 trusted_keys。每个公钥配置 key_id、publisher、public_key 和 added_at。以管理员身份访问 `POST /release`。按 [示例](../../../tests/entrypoints/runtime_release.py) 顺序 distribute、stage、查询 status、promote、drain。回退也需要版本比较和批准。每次启动仍须能读取受信任的基准包，增量包由 S3 预热。新部署在首次 promote 前不接单。
6. RSI 仅导出经过授权的脱敏页。核对开发项目、来源与页面摘要后，停止对应开发 Host，运行 `devdesk-host --role import-rsi --data <root> --project-id <id> --source <source> --evidence <file> --page-digest <digest>`。导入不会发布候选或重启实例。

按岗位回流时使用单独的 `evidence_reader` 令牌，配置必须绑定 namespace、tenant、project_id、service 和 position。position 取确切岗位，显式 null 只接收未绑定岗位的处理器事件。只能向 `/release` 请求 evidence。不同岗位有独立游标、前序链和来源摘要。该角色不能从请求参数指定岗位、提交服务或获取部署状态。开发工程按生产事件 ID 合并交叠的岗位及管理员证据。试点升级前的旧格式证据不会自动补建岗位链，应在隔离环境重新初始化验收数据。

## Agent 工具及撤销

业务包在 workflow 操作上声明 workflow.step.dispatch 及固定 role 和 spec。部署通过 agents 配置把角色映射到受控 principal、model 和命名工具。当前支持读取单轮输入，以及批准后按[工具定义](../../runtime/capabilities.md#工具)做同库原子调整。Agent 只提供定义中的参数，工具和审批不能传入任意地址、SQL 或文件路径。敏感的模型连接和密钥留在独立执行端，禁止把密钥写入会被归档的角色绑定。

通过 service.agent.claim 取得短期授权。受控执行器以参数调用 service.agent.tool 提出写入，service.agent.review_tool 展示改动前后的数量，独立 approver 提交摘要给 service.agent.approve_tool 或 service.agent.reject_tool。执行器用同样的参数再次调用后写入，然后以 service.agent.deliver 交付。退出、撤权、已接纳或已经过期的授权无法再取得工具执行权。丢失模型响应后不自动开启新的计费轮。

已写入工具状态的请求取消或失败时会暂停结案。compensator 使用 service.agent.review_rollback 核对资源、逆向调整量和前后数量，service.agent.rollback 提交核对后的摘要。只退回本请求实际写入的数量，其他请求后来的写入保留，核对后资源又有变化时要重新核对。具体字段与一次性角色配置见[验收场景](../../../tests/entrypoints/runtime_agent.py)。

## 事务与事故恢复

专用事务部署需要 transaction_only=true，单独启动 Control，不能同时启用 managed_release。受信任的业务工作者通过 [事务客户端](../../../sdk/service-client/transactions.mjs) 领取调用。认证后的 `GET /transactions/openapi.json` 给出该端点契约。示例见[双副本演练](../../../tests/entrypoints/runtime_transactions_http.py)。业务目标幂等键和核对凭据由目标端实现，示例未接真实支付系统。

| 已知事实 | 允许的后续操作 |
|---|---|
| 未消费许可 | 新租约核对尝试后关闭旧许可，再申请新许可 |
| 已提交 dispatch，响应或目标结果未知 | 禁止直接重发。独立 observer 按原键查目标并提交证据。只有确定未生效且排除迟到才进入可重试状态 |
| 局部生效、证据冲突 | 保留占用，阻断后续危险动作，交授权人员核对 |
| 取消中 | 关闭前向派发，核对所有已消费许可，按依赖与额度批准逆向动作。满足净结果和预留条件后由 compensator 结案 |
| 实例退出 | 保留已提交的检查点，等旧租期过后由兼容实例接手，不能手改请求为就绪 |
| 对象不可用 | 停止交付不可校验的文件。恢复原存储后读回摘要并检查归档积压 |
| 数据库切换 | 先隔离旧主及出口并停止写入，独立取得确认水位与业务对账记录。仅在连续性可证时以 scope、old_generation、new_generation、watermark、source_digest 为 psql 参数用 -f 执行 [rotate.sql](../../../sql/runtime/rotate.sql)。必须返回唯一新世代，否则保持停写 |

当前实现按作用域锁定元数据，存储历史快照和聚合事务账本。对象回收采用[引用代次](SCHEDULING.md)。没有启用跨数据库两阶段提交、自动容灾提升或任意业务数据迁移。上线前须完成[验收矩阵](ACCEPTANCE.md)中相应的未验证项。

### 生成切换凭据

在授权的停写窗口隔离旧写入方和业务出口，确认旧库对应作用域的 enabled 已关闭。在仍可验证的源库上以 `psql -XAtq -v ON_ERROR_STOP=1 -v scope="$SCOPE" -f sql/runtime/witness.sql` 生成 [source_digest](../../../sql/runtime/witness.sql)。与对应的独立受理水位、原世代、作用域、对象清单及目标业务核对记录一起异地保管。不得让待提升副本自证完整。源端丢失且无可信凭据时保持停写。

按对象清单复制并逐个核验摘要，恢复数据库后保持隔离。使用同目录内的 rotate.sql 和 witness.sql，以独立的新随机世代申请恢复。脚本会扫描、排序并汇总整个作用域，适用于小规模停写试点。空输出、SQL 错误、旧世代复用或摘要不符时禁止路由。成功后只允许目标侧持有新配置的实例启动。切回须反向复制新增事实与对象，再生成新的切换凭据。SQL 无法自行证明对象完整性、第三方状态或外部出口隔离。

### 证据消费进度

管理员可用发布 status 中的 evidence_cursor 与对应开发导入回执的 cursor 计算积压。岗位单独记录来源和 next_cursor，翻页直到空页。错误前序链返回 resync_required，审批来源或页摘要不匹配时客户端拒绝导入。保留上一次成功回执，按原链继续。不能用管理员的游标恢复某个岗位。

## 通过领域包发起有副作用的命令

参考 [T 的声明和测试目标](../../../tests/entrypoints/runtime_binding.py) 及[业务效果核对](EFFECTS.md)。使用 `transactions` 声明 target、currency、key_namespace、payload_schema、mode、batch、max_attempts 与 result_required。处理器提供外部业务键、整数数量、业务载荷和绝对到期时间。Control 和 Runtime 的 `transaction_targets` 逐操作授权目标名称、币种、业务键空间、查单、封口、原子组、补偿、补取正文及额度。受管发布另需指定[业务分桶字段](UPGRADE.md)。只有受信任的业务适配器可以领取、送达和核对，领域包不能拿到出口凭据。

每个新挂载的事务操作都需声明 `business_key`，以 JSON Pointer 指明冻结输入和出站载荷中的业务标识。独立批次的输入指针指向业务标识数组，各项标识必须在该数组内且不能重复。业务键空间必须跨包版本稳定。业务接入方仍须验证原始订单及操作权限，输入绑定只防止处理器在执行期间换键或换目标。

集群新受理的可补偿及可逆原子操作须在签名包内声明 `compensation`。字段名取自载荷顶层。以下示例只允许冲正原订单，金额必须和账本本次预占的冲正数量相等，不能另行指定更大的金额。

```json
{
  "business_key": {
    "input_pointer": "/order",
    "payload_pointer": "/order"
  },
  "compensation": {
    "copy_fields": ["order"],
    "units_field": "amount",
    "payload_schema": {
      "type": "object",
      "required": ["order", "amount", "action"],
      "properties": {
        "order": { "type": "string" },
        "amount": { "type": "integer", "minimum": 1 },
        "action": { "const": "refund" }
      },
      "additionalProperties": false
    }
  }
}
```

部署前检查目标是否承诺在业务有效期内持续防重。存在更短上限时，在对应的 `transaction_targets` 配置正整数 `idempotency_window_ms`。正向从受理时间保守起算，发出前还要检查业务期限。逆向计划的防重截止时刻（未填时取业务到期时刻）不得晚于计划登记时间加上限。更新绑定需要重新验证各节点。已受理业务沿用原策略摘要，不能借配置漂移扩大权限。

升级时先为新增请求准备声明和匹配的执行池。旧包可加载以便结清在途调用。旧调用没有声明的字段不会被自动推断，需依原审批及人工核对结清。对应字段缺失的新调用会得到 `missing_business_key` 或 `missing_compensation`。不要把缺少补偿能力的业务标为可逆。

开发 Host 上的同库库存组使用[本地审批接口](KERNEL.md)。集群端从 `service.get` 的 pending_transactions 取待核对操作摘要，向 `POST /transactions/{request_id}` 提交操作，也可在 `/rpc` 调用 `service.transaction` 并传 request_id 和 action。后者使用相同的事务动作契约。领取后的执行者和补偿者需用 X-Lease 传递租约。审批、观察和执行使用分离身份。未知结果不得重发。只有新提交的 dispatch 返回的正文可发送一次。核对和撤销顺序见上表。

## OCR 绑定和签名核对

[HTTPS 演练](../../../tests/entrypoints/runtime_ocr_gateway.py) 给出了完整配置。旧包继续按原 OCR 列表执行。新包显式声明 recognition，使用 ocr/1、能力列表、允许区域和锁定条件。只有签署允许外发的声明、项目策略和私有连接同时允许，才会发送到外部服务。

1. 在 Control 的 ocr.candidates 登记公开模型和能力，使用 ocr.selection 限制候选。部署页可查看策略修订、锁定版本、候选排除原因和项目预留，人工更新使用 expected_revision。
2. 在 Runtime 私有配置中按 provider 提供 ocr_connections。锁定包摘要、版本、区域、费用、能力、允许的裁剪矩形或明确的整图授权。使用专用 DEVDESK_OCR_KEY_ 前缀的凭据变量和 Base64 编码的 32 字节 receipt_public_key。私有 CA 文件可由 DEVDESK_OCR_CA_FILE 指定。实际 URL、密钥及本机路径不得写入领域包。
3. 通过 service.providers 查询 request_id 和 step 的绑定与 batch_id。每个区域的 ID 是 UTF-8 字符串 `{batch_id}/{从零开始的图片号}/0/{从零开始的区域号}` 的 SHA-256。向目标按原 ID 核对，按图片、区域顺序取得完整签名证明。使用与开发态一致的 devdesk-ocr-receipt-v1 格式，单张签名覆盖请求号、Provider、模型、修订、charged 或 not_charged 及金额。
4. 管理员以 service.providers.reconcile 提交部署三元组、request_id、step 和 proofs 数组。相同证明返回原结算，异单、缺项、超额和签名错误被拒。已发而丢失正文时一直阻止直接撤销或再次派发。费用核清后记录实际费用并释放差额。没有正文时以 ocr_body_unavailable 失败，不会以已收费代替交付。

## 开发审批和发布

在 import-rsi 上附加 `--proposal <file> --proposal-sha256 <digest>` 可按本地批准的文件摘要登记开发事项。proposal 的 project_id、source、evidence_id、candidate、channel、replay_receipt、operator、task 均需明确。只接受已导入当前项目、同源、同页的失败事实。受托事项不携带生产令牌，也不自动驱动暂停中的项目。运行 [F](../../../tests/entrypoints/runtime_release.py) 和 [I](../../../tests/entrypoints/runtime_campaign.py) 可核对请求结构。

管理员对完全一致的 manifest、source、baseline 用 `POST /release` 执行 authorize_improvement，action 为 build，平台构建还需单独批准 restart。可用 release_approvers 分别限制 build、restart、promote、rollback 等主体。各动作使用不同审批号。工作流绑定实际包摘要，平台绑定可执行文件 SHA-256，角色技能以紧凑 JSON 数组 `[role,instructions]` 的 UTF-8 摘要索引部署私有 role_skills。先分发再 stage，再核对 status 内各节点的构建和可用范围。灰度后检查 improvements 中 actual_uses、last_usage 和 recurrences。回退只改变后续受理，旧请求继续按冻结候选执行。
