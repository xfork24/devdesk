# E5 部署、恢复与验收记录

开发态继续使用单数据集 Host。生产使用同一二进制的多个进程，Control 无常驻主节点，数据库单写。已有部署先读[基础运行手册](../domain-service-runtime/RUNBOOK.md)、[内核与准入](KERNEL.md)、[事务驱动](TRANSACTIONS.md)、[目录](DIRECTORY.md)和[迁移](STORAGE.md)。以下是本分支新增操作。

## E5.1–E5.7 进程和值班

| 组件 | 配置与处置 |
|---|---|
| Linux 服务 | [systemd 模板](../../../scripts/domain/deploy/devdesk@.service)供 `control`、`runtime` 和 `adapter` 使用。预建各自的系统用户，将可执行文件和 SDK 只读安装到 `/opt/devdesk`。为每个身份在 `/etc/devdesk` 设置独立配置，私有文件通过 LoadCredential 注入。Control 持客户端认证与发布配置，Runtime 不接收客户端令牌，只有 adapter 获得目标出站凭据。单独启动[证据进程](../../../scripts/domain/deploy/devdesk-evidence.service)，证据配置文件只允许该用户读。 |
| 网络 | 两个故障域都放入口和 Control。[HAProxy 示例](../../../scripts/domain/deploy/haproxy.cfg)只监听回环 9080，外部 mTLS 终结和到两台 Control 的独立 mTLS 隧道由部署方提供，分别转发回环 19071、29071 到各自的 9071。禁止直接暴露 Host、数据库或 Docker socket。模板默认只允许回环，数据库驱动使用 NoTls，跨机必须经过受验证的隧道。只开放各身份必需的 S3、模型、目标和 Webhook 出口。禁止通用 HTTP 自动重试写请求。 |
| Agent | [桥接程序](../../../scripts/domain/agent_bridge.py)使用 `DEVDESK_AGENT_OCI=sha256:…` 和匹配的 `oci/sha256:…` 模型绑定。仅运行已存在的固定镜像，非 root，根文件系统只读，无网络、无 capabilities，临时文件、CPU、内存、进程数和超时受限。输入为受权 JSON，工具由桥接方在容器外校验权限。建议独立低权限容器运行服务。Linux 测试镜像是确定性夹具。真实 Pi 测试在另一个本地隔离环境。 |
| 升级 | 包、Skill 和授权的发布物先预热，检查服务实际已准备版本和构建摘要，再灰度。旧单仍取冻结发布。摘除一个副本，新版就绪才替换下一个。旧节点排空后再停止。失败时停止扩散，对新请求回退路由。对已撤销的包使用 `recovery_only` 独立查单和已授权逆向操作。 |
| 凭据与发布 | 多副本应配置完全相同的 `control_policy` 对象，包含部署、授权版本和撤权代次。配置指纹覆盖令牌、Webhook、交易目标、Agent、信任根、依赖与制品。旧令牌按 `service.access.revoke` 增加代次。配置更替前预置新旧凭据和新信任根，轮换指纹需由独立安全角色签署。未配置该对象的旧部署不提供这一漂移保证。 |
| 进程与业务健康 | `GET /live` 检测进程，`GET /health` 使用独立连接、限流和超时探测存储写权。受管版本就绪看 `service.health` 中的 target、nodes 和实际 build_digest，业务进展看 counters、progress 和 alerts。故障时先禁止旧进程访问目标，停止续租或排空，确认新节点取得更高 epoch。不能据此重发已出站的操作。 |
| 告警 | 分开设置 `stall_ms`、`agent_stall_ms`、`approval_warning_ms`。处理停滞后旧心跳不能无期限续租，迟到提交失效。审批和模型等待超时只告警。关注积压、累计丢租、阻断交易时长、补偿阻断、委托重试、归档积压和对象缺副本。对象按读取检查两份内容，发现只有一份可用时尝试按原物理代次条件补写，下次成功验证后清除告警。禁止用同名错误正文覆盖。 |

[运维工具](../../../scripts/domain/ops.py)使用 0600 的 JSON 文件，字段为 endpoint、token 和 scope，scope 含 project_id、service、version。仅使用管理员身份。服务级暂停受理是跨 Control 的持久化修订，不能中断已受理的退款或删除审核事实。重放前先读最新状态，确认修订及命令号。

```sh
python3 scripts/domain/ops.py /etc/devdesk/ops.json --request-id "$RID"
python3 scripts/domain/ops.py /etc/devdesk/ops.json --change pause --revision 0 --command maintenance-1
python3 scripts/domain/ops.py /etc/devdesk/ops.json --change resume --revision 1 --command maintenance-2
```

`service.diagnostics` 只返回授权范围内的单号、步骤、修订、版本、阻断、最近 32 个事件摘要、最多 128 条费用摘要和归档摘要。需要原始证据时另按权限调用 service.get、service.providers、audit 或归档下载。按 [E2](TRANSACTIONS.md) 的 submit_evidence、service.resolve、审批及补偿动作处理未决。记录值班人、原始指令、修订、核对证据和结论。处理过程中保持原调用键和原目标流水，未确认的交易不释放占用。

[增量导入](../../../scripts/domain/sync_evidence.py)从凭据文件读取 endpoint、token、source、policy、state、host、data 和 project。state 为私有游标目录，data 是隔离的开发数据集。按源、策略、项目与数据路径锁定游标，校验上页摘要、连续位置和导入回执后原子更新。`paused=true` 暂停，撤销 evidence_reader 的代次后不能继续取页。保持 `--role import-rsi` 离线入口。平台、流程和 Agent 分渠道复用已有候选、验证、审批、灰度、复发观察和回退路径。证据读取者不能发布。工作流链路本轮重跑 F，平台和 Agent 链路重跑 I。首次 I 缺少 jsonschema，改用已安装该依赖的测试环境复跑通过。

### 副本策略升级

设置 `control_policy` 时，使用 `python3 scripts/domain/catalog.py /etc/devdesk/control.json --policy-digest` 离线对照各副本。原有字段外还纳入 `capability_snapshot`、`internal_services`、`agent_providers`、`require_execution_v1`、`strict_trust`、`managed_release` 和 `recovery_only`。以上字段均缺省时保留旧摘要。已设置这些字段的旧部署先关闸，在安全阶段批准新摘要，所有副本换到兼容版本后再启用。策略不一致的旧副本不能参加接管。

## E5.8–E5.13 数据库与恢复

严格部署把 `durability` 配在所有读写角色。必填 `system_id` 字符串、8 位十六进制 `timeline` 和 `standby`。当前严格模式要求一个指定同步接收者，名称仅含英数和下划线，`synchronous_standby_names` 为完全相同的名字。需要 PostgreSQL 17 的控制信息、复制状态和 WAL 位置读取权限。复制账户、证书与防火墙须确保该名称只能由指定的真实备库使用。部署方另核实故障域。托管服务不能给出等价证据时，不允许自动切流。

[写者校验](../../../crates/adapters/src/storage/service_cluster/durability.rs)检查主库、可写、fsync、同步提交、同步接收者、系统标识、时间线和应用时钟偏差。偏差大于 2 秒拒绝关键路径。提交后读 WAL 插入位置并等待指定备库 flush_lsn 覆盖，读回成功、领取、Webhook 和重放也经过同一门槛。同步等待中断时即使本地已经读到记录，仍不能据此报告成功。恢复时另外验证 replay_lsn。探测失败须摘流并排查，禁止自动改为异步。单库开发配置不提供同步持久性承诺。

**交接前提。** 外部 HA 管理器负责多数派、隔离旧写者和出站路径、晋升、阻断透明代理及独立保存末尾记录。应用没有内置数据库选主器。受控切换先关闸，再用 witness.sql 或 witness_v2.sql。突发故障前，在源上定期执行 [continuity.sql](../../../sql/runtime/continuity.sql) 或 [continuity_v2.sql](../../../sql/runtime/continuity_v2.sql)，把结果连同管理器租约、备机身份、独立确认集合与复制进度保存在故障域之外。单份旧快照无法证明末尾没有新确认。无法证明覆盖、存在见证之后未核对的尾部、候选落后、失去多数派或隔离失败时保持禁写，重新获取证据或人工恢复。

1. 管理器隔离旧主、连接和旧出口。候选提升后只留恢复通道，重新建立指定同步副本。使用[交接工具](../../../scripts/domain/handover.py)逐步调用[恢复 SQL](../../../sql/runtime/handover.sql)。应用账户不得拥有恢复权限。不得绕开签名工具直接执行 SQL。
2. 每阶段使用同一 identity，含 scope、ticket、prior、successor、system、database、timeline、standby、layout、cursor、digest 和 mode。replica 模式另带 replica、source_timeline、confirmed_lsn、issued_at。票据包括 step、time_ms、valid_until、facts、evidence_digest。按程序中 STEPS 的事实逐一核对后，由 fencing、storage、security、settlement、release 五种外部身份分别以 Ed25519 签原始 JSON 字节。签名保存在同名 .sig 文件，公钥在受保护的信任目录，文件名为角色加 .pem。各步签发距核验最多 30 秒，有效期最多 5 分钟。重复同一票据返回原阶段，竞争票据被拒。保留原始签名及来源证据供审计。
3. 第一步禁写。第二步比较源摘要、游标、逐请求修订、对象、包、密钥、保留期、时钟和备机回放。用[清单核对](../../../scripts/domain/recovery_inventory.py)读取关闸数据库，按原物理代次、大小和摘要验证配置要求的每份对象，并重算在用包。私有配置沿用存储、generation、digest 和 packages，附 required_copies 与 protected_until_ms。另向存储权威确认保留策略、不可清理和密钥有效，清单摘要写入外部证据。缺包、镜像过旧、内容不同均不可启写。
4. 第三步安全角色确认权限、最新撤权和旧凭据失效。已启用 control_policy 时必须提供新配置的 `control_policy_digest`，可用 `python3 scripts/domain/catalog.py /etc/devdesk/new.json --policy-digest` 生成。换代后仍关闭前向。第四步仅在隔离通道按账户查清旧流水并保存 settlements，具备独立证据才可声明无未决。保留已消费许可、占用、历史余额和预算，不能用重置租期来获得新的发送资格。
5. 第五步提供换代后的 final_digest、单写与同步副本证据。审核开闸后才放行新的 Control 和后台进程。按旧键查单、核对原归档，旧令牌与旧连接应失败。任何一步不明时停在当前阶段，核对 runtime_handover 与 runtime_handover_audit，按原身份恢复。回切另建新世代。跨库仲裁组同时隔离，所有成员检查通过后才恢复出口。

```sh
psql -XAtq -v scope="$SCOPE" -f sql/runtime/continuity.sql
python3 scripts/domain/recovery_inventory.py "$SCOPE" /etc/devdesk/recovery.json
python3 scripts/domain/handover.py "$RECEIPT" --trust /etc/devdesk/recovery-trust
```

数据库登录由独立恢复身份的 PostgreSQL 服务配置或本地隧道提供。前一条取在线证据，后两条用于已隔离的恢复环境。每步由对应外部角色核实现场再签发，禁止将测试密钥、测试事实或回环地址直接套用到生产。

### 五阶段交接的复核规则

每步验证此前各步仍有有效签名。中断导致签名窗口过期时，由原签发方重查事实，保持身份、证据和决定不变，只更新 `time_ms` 和 `valid_until` 后重签原阶段。恢复角色追加 `runtime_handover_renewal`，不重做该步。独立连续性证明自身的时效限制仍然适用。若原始事实已变，保持关闸，禁止靠续签替换原判定。

第三步在同一锁内记录换代后见证。第四和第五步均重新计算并对照该值。结算证据写入恢复审计，不得在两步间改写应用数据。已在旧脚本完成第三步的切换应使用原配套版本完成交接后再升级，禁止自行补填摘要。同步复制连接的 `application_name` 必须唯一，部署方另需验证物理对端和故障域。

对象检查同时核对已钉扎对象和归档、请求文件、上传及分片引用。历史无代次对象需经部署方逐一确认，在受保护恢复配置的 `legacy_objects` 数组中列出摘要，以摘要为地址逐副本下载验算。缺项、摘要错误或未获明确许可均停止恢复。

## 联合验收与复现

本轮在同一台 Mac 上以隔离进程、本地 Docker PostgreSQL 17、MinIO、回环隧道及独立业务目标模拟多机。验收构建来自 `950eb3033` 之后的增强工作树，最终调试 Host SHA256 为 `4fdddd499fdd51e28948a318d428ca907f2bb915ceecd0d51ea9abd0618ba9f5`。实现和验收脚本提交为 `a8a98d0002792c57ac55d85f811e3c7f770e469f`。结果摘要如下。日志、临时数据库、业务正文及签名私钥均不提交。

| 入口 | 注入与判定 |
|---|---|
| [点检日报开发态](../../../tests/entrypoints/runtime_inspection.py)、D、V | 同一 0.1.0 ZIP 和种子 2604，真实本地 GLM-OCR。开发态确认、拒绝及静默草稿，集群替换进程后复核和取件。3 个待复核项，正式日报各核对 8 个字段。开发态和集群输出文件字节摘要不同，按业务字段和各自归档验收。V 另用模拟远程 OCR 验 16 项费用核对和正文缺失。 |
| [Saga 跨世代](../../../tests/entrypoints/runtime_saga_promotion.py) | 两种账本分别跑。扣款生效后截断核销提交确认。第二轮在此处迁移到 v2，复制位置 `0/3166968`，时间线 1 → 2。旧世代 Control 被拒，原签名消息去重，收 10000 一笔，退 4000 与 6000，库存释放，净额 0。 |
| S、[目录](../../../tests/entrypoints/runtime_directory.py) | 默认无偏好时三服务各完成 4 笔，验证锁后复核、信号早到、接管与回收。目录重新运行时热恢复与迁移分别等待 9、58 毫秒。另在租户并发额度为 1 时关掉父 Control，待子单结束才重启，同库和跨库各采纳一次。 |
| [HA](../../../tests/entrypoints/runtime_ha.py)、K、H | 最终轮两 Control 经 mTLS 处理 133 次探测，5 次重试，最终失败 0，端到端 P95 为 336.74 毫秒，旧节点隔离后约 3.36 秒接管。对象主副本关闭时出现降级告警，恢复并验证后消除。冷切与回切、缺撤权及缺账本拒写通过。Webhook 两次到达，稳定事件号只处理一次。 |
| [物理晋升](../../../tests/entrypoints/runtime_takeover.py) | 插入请求时暂停 WAL 接收者，明确取消 PostgreSQL 同步等待，使请求本地可见。另一 Control 在复制恢复前没有返回该成功结果。另停备库，重放与查询拒绝。故障前独立保存在线见证和已确认请求编号。杀掉源库，候选提升，先补同步副本再开闸。最后一轮检测断备约 0.17 秒，停主后约 2.48 秒恢复冗余、4.12 秒可接流、4.97 秒完成积压。时间线 1 → 2，五阶段逐步重放，竞争与缺前置证据拒绝，轮换令牌后旧凭据拒绝。原单编号和旧归档一致。 |
| G、R、U、F、I | Linux 无网模型夹具验证授权、原子逆操作、交接、取消和过期。真实模型另见 E1。R/U 验制品分发、在途迁移及回退。F 验暂停、增量导入、撤权与流程重发。I 使用两个不同 Host 构建及真实岗位交付，验证改进候选、平台构建和 Skill 绑定、灰度、拒收、复发观察与回退。 |

从仓库根目录执行。使用与旧版不同的 Host 文件，安装 SDK 的材料处理依赖及 jsonschema。真实模型需单独设置凭据。`E` 指工作树外的验收目录。每套脚本创建自己的临时服务。仅运行所需场景。

```sh
export E=../verification/enhancement DEVDESK_SDK="$PWD/sdk/domain"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
export DEVDESK_BASE_HOST="$E/base-host"
# U 单独使用扩表前的旧版本，构建来源见原运行手册。
export DEVDESK_V1_HOST="../verification/v2/base-host"
cargo build --locked -p devdesk-host
DEVDESK_BASE_HOST="$DEVDESK_V1_HOST" python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite U --out "$E/rolling"
python3 -B tests/entrypoints/runtime_takeover.py --out "$E/rotated"
python3 -B tests/entrypoints/runtime_saga_promotion.py --layout 2 --out "$E/saga-v2"
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite S,HA,K,H --out "$E/ops"
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite F,I --out "$E/improvement"
python3 -B tests/entrypoints/runtime_inspection.py --host target/debug/devdesk-host --report "$REPORT_ZIP" --out "$E/daily-dev"
python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite D,V --report "$REPORT_ZIP" --out "$E/daily-services"
haproxy -c -f scripts/domain/deploy/haproxy.cfg
docker build --iidfile "$E/oci" tests/fixtures/isolated-agent
DEVDESK_AGENT_OCI="$(cat "$E/oci")" python3 -B tests/entrypoints/domain_runtime.py --topology machines --suite G --out "$E/linux"
```

**验收限制。** 未在独立物理机安装 systemd 服务，HAProxy 样例做配置解析检查，实际故障流量经测试负载均衡器和 mTLS 隧道。多数派及出口隔离证明由测试管理器签发。实际机房的选主组件、旧主复活后的网络阻断、跨故障域持久性、托管服务和商户签收均须上线前复验。时钟负例为前后偏移的签发时间及缺失时钟证明，未改变本机系统时间。未测全量容量和长期可用性。
