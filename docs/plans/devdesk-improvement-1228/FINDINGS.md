# 发现明细 · 49 条

返回[总计划](PLAN.md) · [评审依据与观点复核](BASELINE.md) · [决策与进度](EXECUTION.md)

以下是 2026-12-28 对 main `c6e8f450d` 的快照。C 为对外契约与客户端，R 为运行时与恢复，D 为产品、架构与交付。编号后的 A 表示有局部复现，B 表示可定位的实现、契约或历史记录，C 表示依赖条件的推断。49 条包含缺陷、限制、验证空白与产品选择，不能视为 49 起故障。

按主责轮次重排后保留原始观察与建议。文中的建议供评估，已确定的取舍以总计划为准。源码行号对应基线，路径从仓库根目录算起，简写的 `services/` 和 `cluster/` 相对 `crates/host/src/`。复现方法与适用范围见评审依据。

## 第一轮 · 业务可靠性

[实施计划](01-reliability/PLAN.md) · 14 条

### C01 · A　开发 Host 的 feed 客户端可能跳过未消费的事件

**影响**　外部系统按 SDK 每次返回的 cursor 做断点，处理完一条后进程退出，可能永久漏掉同一页后面的交付、失败或审批。服务端的原始事件还在。

- 开发 Host 的 `crates/host/src/services/feed.rs:5–45` 一页扫 128 行，内部有每条事件的全局位置，输出时去掉，只留页尾 next_cursor。不可见事件也能推进它。请求内 seq 不能替代这个位置。
- `sdk/service-client/index.mjs:278–293` 对每条 yield 都附同一页尾。`tests/entrypoints/service_client.mjs:243–274` 甚至断言两条分别返回 [1,9] 和 [2,9]，但没从第一条后重新启动。
- 客户端探针从 4 开始，处理第 1 条后保存 9，重建迭代器得到第 3 条。**集群已有针对性规避**，见 `crates/adapters/src/storage/service_cluster.rs:728–775`，每次只发一条可见事件。代价是追赶 N 条至少 N 次请求，查询每次仍可取 256 行。

建议协议返回逐条全局位置或显式分页确认。兼容期可在页末才提交 next_cursor，中间断点允许重放，由消费者按 request_id + seq 去重。验收覆盖可见/不可见交错、每条后重启和空页前进。先修 SDK 再开放集群批量返回。

### C03 · B　生产清理历史的提示在 SDK 消失

`cluster/transport.rs:355–375` 在从 0 起读且有历史清理时返回 compacted_through。`schemas/service-api.schema.json:241–250` 明确拒绝额外字段，未声明这个字段。客户端只 yield items，空页时连已前进的位置也不交给消费者。从 0 建立索引的使用者无法从迭代结果判断历史是否完整。带旧非零游标时已有 resync_required，这是另一条路径。

`tests/entrypoints/runtime_retention.py:173–179` 验证原始响应的标记与重新取列表后的 feed_cursor。建议提供页级读取、历史缺口通知和重建示例。多页重建期间保留首个快照水位，重放期间去重，避免在最后一页取新水位后跳过第一页的变化。

### C04 · A　“继续加载”到一定深度停止前进

`web/src/core/cluster/live.ts:159–173` 每次从 null 读起，单次限页数。`Requests.tsx:16,176–191,237–246` 每页 25，最多 5 页。`Approvals.tsx:26–49,148–157` 每页 20，默认 10 页。按钮都按“已显示条数 + 一页”设目标。超过上限后下一次点击仍设同一个数，React 可直接忽略。

分页探针直接执行上述 pages，用 301 条、每页填满且每条一项的模拟返回。请求目标 150 只得到 125，审批目标 220 只得到 200，仍有 next_cursor。审批按请求聚合，一请求可有多项，过滤也可返回短页，所以这是示例边界。短页甚至可能让第一页显示为空、继续按钮无进展。后端支持续读，见 `crates/host/src/cluster/desk/{requests,approvals}.rs`。

建议保留本次读取的末游标，点击时从那里续读，刷新时重新对齐并按稳定身份去重。验收要点到第 301 条，包含前几页都无匹配的情况。该问题会让一部分待审批项在当前列表中不可达，影响超出普通分页体验。

### C05 · B　已经到达终态游标的 SSE 仍可能无限占位

开发 Host 在 `services/http.rs:213–234` 允许 cursor 等于 revision，只查询之后的事件。共享的 `request_stream` 在同文件 323–368 行只在读到一条终态事件后结束，空批次每 250 ms 再查。生产的 `cluster/transport.rs:257–320` 也复用这段收尾路径，有唤醒优化。先 GET 到已完成快照，再从其 cursor 订阅，若没有新事件且授权持续有效，可一直不结束。开发 Host 只有 64 个流名额。不要把 250 ms 直接乘成实测数据库 QPS。

建议把初次快照的终态及可消费末位置一同交给流，定义“已经读完”的可识别应答，SDK 同步识别。测试初次订阅、末尾重连、已签收后重连、释放订阅名额。单改服务端为断流会触发 C06。

### C06 · A　SSE 先记位置再解析，干净断流也没有重连预算

`sdk/service-client/index.mjs:228–271` 在 JSON.parse 前写 last，并在验证事件前重置 reconnects。探针让第 2 帧 JSON 无法解析，第二次请求从 2 开始，得到 [1,3]。服务端通常发合法 JSON，此例是异常输入测试。另一个探针连续返回五次空 EOF，第六次才发终态，attempts=2 仍打开六次。空 EOF 不经过异常计数，退避不会增长，SSE 错误路径还忽略服务端 Retry-After。

建议解析、校验、确认有新位置后才推进。重复帧和无进展 EOF 计入连续失败，收到无效帧时保留旧位置并提示重新取快照。若产品希望永久跟随，提供明确的无限模式和有上限的退避。

### C07 · A　分块上传会重试明确拒绝，瞬时错误成倍放大

`sdk/service-client/index.mjs:69–82,161–203` 内层 withRetry 按错误分类，外层 catch 对除了 AbortError 之外的失败重新 begin。探针中固定 400 invalid_chunk_size 得到 4 次 begin 和 4 次 chunk，固定 503 得到 4 次 begin 和 16 次 chunk。SDK 注释声称断线不重发字节，实际上内层先重发同块，服务器有回放核对。

建议按整份上传或每段的单一重试预算执行，仅对结果未知的情况查询偏移。400、权限拒绝和摘要不一致立即报错。测试响应丢失、服务端已收、明确拒绝，分别统计尝试次数与实际落地次数。

### C08 · A+B　长连接取消与清理不完整

`sdk/service-client/index.mjs:21–33,69–82` 的默认 sleep 在定时器正常结束后没有移除 abort 回调。探针四次尝试结束后同一 signal 还留 3 个监听器。已取消的 signal 在订阅前也没有检查，异常原因只按名字判断。常驻页面 `web/src/core/cluster/live.ts:20–28,43–91` 每次有新变化后同样注册监听器，使用整个页面生命周期的 signal，成功等待后未移除。

建议用同一套取消感知的计时函数，正常和异常都成对清理。以长期复用一个 signal 运行多次等待后监听器回到基线为准。这里只复现了 SDK 的监听器残留，未测浏览器堆。

### C09 · A+B　Node ESM 用户按官方声明做类型检查会失败

`sdk/service-client/index.d.ts:6–7` 和 `transactions.d.ts:4–5` 使用无扩展名相对路径。NodeNext、skipLibCheck=false 实测 4 个 TS2834。两个运行时入口仍可导入。另有一处发行清单漂移，`package.json` 在 files 与 scripts 中引用 generate-types.mjs，`scripts/release/package.sh:193–198` 复制子包时没带它。`tests/entrypoints/runtime_package.py:35–52` 只导入 JS 并检查 exports 指向文件存在。

建议用真实解包 SDK 建空 NodeNext 消费项目并编译常规调用与事务调用，再验浏览器 bundler。发行版清单去掉维护者脚本或一并提供可用依赖。命令见[核查记录](BASELINE.md)。

### C11 · C　多次快照共用一个“已读到”位置

`web/src/core/cluster/live.ts:33–61,159–173` 用最大 feed_cursor 作为已覆盖水位。pages 拼接多个独立 RPC 的 items，却返回末次响应的元数据。`Requests.tsx:179–188` 与 `Approvals.tsx:36–45` 都会把它报给 seen。若翻页过程中第一页发生变化、后页已看见更高水位、下一轮长轮询尚未开始，界面有机会跳过那次变化。下一次事件或手动刷新仍可纠正。应以可证明覆盖全部所示内容的水位推进。在页间插入状态变化并暂停后续事件，验证界面可自行收敛。

### C12 · B　通用 RPC 的容错边界比公开的操作集宽

`sdk/service-client/index.mjs:65–82,103–131` 对任意方法名都套同一重试，类型也允许任意字符串。网络故障、序列化失败和解析异常都进入同一分支，成功应答未核对 JSON-RPC 版本、id 和 result 是否存在。专门的 `transactions.mjs:36–115` 则有身份核对与禁止自动重发的设计。生产事务 RPC 还要求精确参数，不能由此推断能通过普通客户端重复派发。建议只对已标明安全重试的方法开启自动重试，用独立错误呈现本地编码、响应格式及结果未知。验证一次 HTTP 200 但空结果的响应不会被当成业务成功。

### C13 · B　iframe 的第 5 个事件订阅可能一直处于连接中

`web/src/core/DomainSandboxHost.tsx:354–358,430–450` 对超过 32 个在途 RPC 的请求会返回 busy，但已有 4 个流时直接忽略新的 events 消息。`web/src/sdk/sandbox-runtime.ts:164–179,219–246` 先登记订阅并返回初始为 CONNECTING 的对象，依赖宿主消息切换状态。第五个不同 ID 的订阅收不到 open 或 error，也没有入队记录。关闭第一条不意味着第五条被补开。

这是桥接层在超额时缺少反馈。保留配额，返回明确的限流或延迟事件并公布重试语义。测试一个 iframe 连续申请五个不同流、释放一个、重新申请以及换项目后清理。未在浏览器实点。

### R03 · B　归档会改变 request_key 的含义

生产默认不清历史。启用 retention 且请求实际清理后，原键可再建新请求。`tests/entrypoints/runtime_retention.py:181–192` 明确断言新旧 ID 不同。`docs/runtime/storage-and-recovery.md:72` 已写此限制，但 `docs/runtime/deployment.md:275` 的网络恢复指引只说按相同键重发可取回旧回执。

开发端 `services/purge.rs:269–274` 仅为满足 local_group、transaction_scope、state_writes 条件的记录保留 retired_submission，`services/requests.rs:72–90` 再拦截。两端都不能从“提交时幂等”推出“业务永久防重”。迟到队列、离线客户端、灾后重放可能创建第二张单。外部目标还有自己的业务键和账本，这一证据不能证明重复入账。

Q1 需确定防重期限与业务有效期的关系。建议有外部副作用的公开服务保留轻量键、请求身份、输入摘要和已归档指示，正文另行清理。允许复用的场景显式给出截止时间。至少测清理前、清理后、相同键不同输入、离线重放与外部业务键的组合。

### R04 · A+B　开发 Webhook 撤销与已领取任务存在竞争

`services/webhooks.rs:133–142,204–236,266–270,301–370` 一次领取至多 16 条，随后逐个发出。撤销把 pending 和 sending 标 dead，但已领取数组仍持有目标和内容，发送循环不再核对。发送结果按 id 写回，无当前状态或领取代次条件。可出现第一条等待响应时撤销，后面已领取的条目仍继续投递。

生命周期探针从实际代码提取 SQLite 建表和更新语句，按领取、撤销、迟到失败回执顺序得到 sending → dead → pending。该实验只证明回执能改回状态。下一次领取会检查 active，所以不能据此断言重新排队必定再次发出。已有撤销测试 `services/webhook_tests.rs:351–375` 覆盖还未领取的积压。

建议逐条发出前核对领取仍有效，写回绑定 claim 身份，参照生产 `cluster/webhook.rs:93–140`。已发出的请求只能核对结果。用可阻塞的假发送端验证撤销后第二条不再启动，迟到结果保留审计且不覆盖撤销。

### D21 · B　撤销开发 Webhook 后仍保存原密钥

`crates/host/src/services/webhooks.rs:118–151` 注册时将 secret 与目标等信息写到 entries 的 JSON。列表输出会去掉 secret，但 revoke 只变更 active 并写回整份记录。只展示一次与只保留一次是两回事，数据集和历史备份的保管范围因此也包括这些材料。该结论限于开发 Host 的这一种凭据。建议将在线记录改为受管引用，撤销后仅保留审计标识和时间，并覆盖离线恢复后的密钥状态。与 R04 的在途投递应一起定义。

## 第二轮 · 双端语义与配置发布可信性

[实施计划](02-runtime-and-trust/PLAN.md) · 8 条

### C02 · A+B　公开状态枚举与生产响应冲突

`schemas/service-api.schema.json:10–22,82–94,226–238` 把快照和事件的 status 限于同一枚举。`sdk/service-client/types.d.ts:9,57–67` 据此生成。`cluster/api.rs:446–470` 的 view 与 `cluster/transport.rs:248–255` 的 exposed 原样带出状态，只归一化事件名。以下路径均在 `crates/host/src/`。

| 合法生产状态 | 写入点 | 独立佐证 |
|---|---|---|
| waiting_agent | cluster/agent.rs:10–22 | tests/entrypoints/runtime_executor.py:394 |
| waiting_signals | cluster/scheduling.rs:133 | tests/entrypoints/runtime_scheduler.py:85 |
| waiting_child | cluster/delegation.rs:123 | crates/core/src/service_runtime/replay/rules.rs:120 |

三项都不在枚举内，内置页面 `web/src/core/cluster/wording.ts:13–15` 却能识别。严格校验会拒绝正常响应，按联合类型穷举的客户端也会误判。类型生成检查通过只能证明与 Schema 一致。建议先决定公开细分等待状态还是映射为通用状态加原因，再用双端真实响应验证快照、feed 和 SSE。无论选哪种，都要能区分正在算、等外部、等我处理。

### R01 · B　同一 effect 的可迁移范围不够直观

| 动作 | 开发 Host | 生产 Control / Runtime | 实际后果 |
|---|---|---|---|
| workflow | services/runner.rs 与 services/workflow/ 推进项目工作流 | cluster/effects.rs:57–60 和 cluster/agent.rs:10–22 准备一个岗位的 round，挂起等交付 | 后者可多轮、可用工具，无法由此推定完整 DAG、工程门禁和委托原样迁移 |
| business | services/runner.rs:735–757 可关联项目操作和工作流 | cluster/effects.rs:5–37 该执行分支实现 state_get、state_put，检查类型和修订 | 需要开发侧业务操作的包即使本机验证成功也不保证生产可执行 |
| interaction | services/workflow/gates.rs 有研发授权及发布签署 | cluster/effects.rs:68–80 仅特定角色、quorum、能力组合，拒绝 publish_key | 原审批路径可能需要重建，涉及责任主体 |
| transaction | services/operations.rs 与 operations/ 分本机、待授权等路径 | cluster/effects.rs 与 cluster/saga/ 接真实目标账本 | 本机结果不能证明目标查单、封闭、补偿与争议处理成立 |

已有预检与明确不支持的组合，见 `docs/design/reference/domain-service-api.md:3–5`、`docs/design/reference/rpc.md:375–406`。建议 SDK 在建模和构建时按目标输出“能否部署、哪些动作语义不同、必须在哪验收”，把无法迁移的来源定位到 operation 和阶段。允许有意只在开发 Host 使用的包。验收应有一个正例和一个开发能跑而生产不可用的反例。

### R02 · B　两端差异改变了调用者下一步该做什么

`tests/fixtures/parity/expected.json:422–446` 明列四项，不全是同一类问题。

- 未声明业务操作，开发 permission_denied 终止，生产 invalid_type_ref 阻塞。外部系统一端需要重提，另一端需要处理原单。建议由内核统一判定契约错误的可恢复性。
- 失败进度，开发在记录意图时先保存 progress（services/runner.rs:603–607），生产留在上一步。建议同时表示“尝试到哪”和“已生效到哪”，先约定进度条使用后者。
- OCR 费用未知时取消，开发记 cancelling，生产拒绝并要求先核清。建议记下用户停止意愿，独立显示仍待核清的费用，避免用户必须回来重复取消。
- 取消途中有入账争议，生产可退回 blocked，开发缺少同类外部账本。建议保留生产阻断并明确责任人，避免为追求状态一致提前结束。

后两项 cases 为空，`docs/plans/domain-service-runtime/REMAINING.md:14–24` 说明仅由代码判断。建议补真实对照夹具，检查是否停止新动作、谁负责核清、是否要再次取消。最近提交 c266f7f18 已处理必要子请求失败、停住后取消、子请求全结束时的拒绝处理，未将它们重复列为现存故障。

### R08 · B　开发服务账本对未来版本缺少拒写门槛

`services/store.rs:71–80` 发现 user_version ≥ 4 立即返回可用连接。未来结构升级后回退旧 Host，只要仍能进入此入口，旧代码可能继续按旧假设读写。该结论限于服务账本打开函数，未证明整个数据集降级时一定通过其他检查。建议显式声明兼容上下限，未来版本默认拒写，并用高一版的测试库验证打开后零写入。

`docs/design/data-and-recovery.md:103,126–130,180–185` 还记录了 v64 项目迁移、当前 v66 和可选 v68 试点。v68 缺 plan、migrate、backup，不能将试点性能结果直接推广到需要备份恢复的用户。当前常规布局已有协调备份，不能笼统说没有备份。

### D01 · B　开发平台和托管运行平台没有各自清晰的交付判据

`README.zh-CN.md` 以从业务到生产串起两类用户，但做包的人要验证工程执行、包生成和交接，经营服务的人关心同一笔请求在发布、接管、对账后的结果。当前默认两包均需要工程扩展，生产不支持 requires.extensions。两包作为生产工具留在开发侧有充分理由。真正的缺口是用户不能仅凭“两包完成一次交接”判断**产出的服务是否已在目标生产环境成立**。

`docs/plans/domain-onboarding-autonomy/REPORT-SILENT-4.md:1–17` 有很好的反例。27 步办结，26 步首次成功，使用合成材料，在本机验收 Host 上上线，按原标准整轮仍未过。不能把这次历史记录写成生产签收，也不能推断当前版本仍以同样概率失败。

建议产品分别给出“包开发完成、业务验收通过、目标环境部署通过、首单已接收”的证据和未满足项。一个请求可贯穿这些阶段，但负责人、环境和签认含义要分开。优先做一条固定的跨环境验收链，不急于拆仓或拆二进制。

### D07 · B　配置预览摘要的含义和提交时实际保证不同

`crates/core/src/configuration/adoption/configuration_changes.rs:569–619` 的 preview_hash 包含基线、变更、候选和主体。直接 apply 从 changeset 重算。另一条资源发布路径 `configuration/catalog/configuration_publication.rs:520–569` 同样重算，写入时用 read_set 和版本守卫。前一文件 258–282、341–348、464–490 行也有对象 expected_revision 检查。

因而不能把“缺预览绑定”写成“并发写入无保护”。例如预览后新增引用方，原对象的修订没变，apply 时重新计算的影响范围可能大于先前看过的范围。是否要求重新确认需产品决定。建议人工审阅发布绑定影响范围、候选与主体的摘要，过期则展示新增差异。允许重新计算的日常写入口明确叫即时应用。用相关变化和无关变化两组并发测试，避免把全目录变动都当冲突。

### D08 · B　源修订的数据库约束弱于身份语义

`sql/global/migrate-24-to-25.sql:21` 删除旧 source_immutable_update，当前 `sql/global/schema.sql`、`sql/project/schema.sql` 对源仍有唯一键、禁止删除和变更时钟。`crates/adapters/src/storage/resource_commits/write.rs:186–205` 对同 identity、revision 允许更新 type、scope、refs 和 data。业务层另做版本与合法性检查，冻结快照有独立保护。不能由此推出普通用户能任意覆盖历史或在途一定漂移。

同一引用能否解释为唯一正文仍很重要。建议普通写入对同修订同内容幂等，不同内容要求新修订。历史更名等维护路径显式登记变换，验证旧快照、旧会话回放和新启动解析三者。若确需同修订替换，需把内容摘要作为历史解析的组成部分。

### D09 · B　开发包的直接切换与受管发布给出不同等级的保证

`crates/adapters/src/domain_packages/lifecycle.rs:528–540` 检查 epoch 和摘要后调用 validate_upgrade，`extension.rs:137–146` 与 `package.rs:66–68` 在这里实际只比较领域 ID。相同 ID 不会因该分支触发 quiescent。另有业务后继检查、依赖绑定和 `service_upgrade.rs:89–110` 对未改变且不外调服务的摘要比较。不能把这条路径概括为所有发布均无守卫。

`package.rs:143` 跳过清单逐文件哈希，`registry.rs:527–550` 的直接 install 可按环境要求签名。另有 `signature.rs:1–11` 覆盖文件集合的签名及生产 `crates/host/src/cluster/release.rs:46–57` 可信校验。相同版本字符串出现多个摘要时，运维不能只报版本号。建议界面始终显示摘要、来源、发布路径、在途兼容依据。验收“同 ID 换处理器、旧单继续、新单走新版、再回退”，分别覆盖直装与受管路径。

## 第三轮 · 真实领域生产闭环与故障恢复

[实施计划](03-production-acceptance/PLAN.md) · 13 条

### C10 · B　接口里的“签署人所见”缺少两端一致的定义

生成的 ServiceSnapshot 说明签署人看不到 input 和输入文件。`services/requests.rs:16–61` 按角色做过滤，`services/mod.rs:223–232` 同时限制签署角色的发放。生产 `cluster/api.rs:594–642,446–470` 允许当前交互指定的 approver 读快照，view 没有角色参数，会带出 input 和文件元数据。文件内容另经 download 校验，不能据此推断可下载原件。两端角色含义有差异，现有证据不足以裁定违反业务授权。

Q4 需确定审批人可以查看哪些字段。若同意，建议由服务契约显式定义审批投影。若生产审批确需全量输入，应在类型说明和接入示例中写清适用范围。

### R05 · A+B　常驻 JS 处理器的可重放性依赖包作者自律

`crates/adapters/src/domain_packages/worker.rs:68,131–136,169–218` 的池键含 domain、digest、entry，未按请求分隔。实际嵌入的 `crates/adapters/runtime/domain-worker.mjs` 在 --serve 下只导入一次模块。生命周期探针用一个只返回计数的合成处理器，两次独立进程为 [1,1]，同一常驻进程为 [1,2]。没有连接运行中的业务实例，也没有发现内置包已泄露数据。

若包用模块变量缓存推理上下文或参与分支判断，同一冻结输入在热池、换节点、故障接管时可产生不同结果。容器限制 I/O 与资源，不能重置 JS 堆。应在试装时交错执行 A、B、A 并在新进程再放一次 A，比较 state、effect、产物摘要。对需要强隔离的服务提供逐次重置选项。保留纯计算缓存的收益，避免直接放弃池化。WASM 有独立的调用实例路径，见同目录 wasm_worker.rs。

### R11 · B　Agent 启动、模型调用和回执共用较紧的授权时间

`cluster/agent.rs:7–9` 默认及上限 120 秒，`cluster/executor/config.rs:97` 默认单次 90 秒，`executor/turn.rs:12–21,174–197,461–470` 预留 8 秒并根据首轮可用时间判断能否再发。计划记录繁忙时启动曾用 19–25 秒。首轮可给足 90 秒时，后续要至少剩 98 秒才发，实际可能很快换轮。首轮本来拿不足 90 秒时另有分支，不能认定所有任务只能调用一次。

先按真实任务测每个有效交付的轮次、冷启动占比、上下文重建和额外模型费用，再调预算。直接加长授权也会延长失效接管时间。

### R12 · B　外部操作可靠性有目标侧前提，当前验收不能替真实目标作保证

`docs/runtime/transactions.md`、`crates/core/src/service_transactions/mod.rs:432–521`、`cluster/saga/wire.rs` 要求对目标身份、尝试、证据和未生效状态有可核对的依据。只有“查不到单”的目标无法保证迟到尝试不会执行。建议为每类目标建立上线条件，明确可查、可封闭、可补偿、争议归谁处理和最长人工等待。对能力不足的目标保留人工核对，禁止把未知直接翻成重试。

生产依赖 PostgreSQL 写权威、对象存储及换主流程，见 `docs/runtime/storage-and-recovery.md:19–27,90–100`。本机多进程、模拟目标与部分 Linux 演练已有价值。独立故障域、真实商户与目标容量仍缺证据。应按实际使用场景选择一次“已发未回 + 节点接管 + 目标迟到”的演练作为上线门槛。

### R14 · B　保留策略解决部分在线记录增长，无法代表存储总量可控

`crates/adapters/src/storage/service_cluster.rs:705–727` 每个事件带检查点，`docs/runtime/storage-and-recovery.md:19–72` 默认不删，归档后仍保留被引用文件，临时对象清理又是单独选项。长交互、多轮工具调用和大产物会有不同增长曲线。保留多久与 C03、R03 的恢复语义直接相关。建议对请求、检查点、归档副本、永久引用及待核对事项分别做增长与费用预算，并验证清理后能从获准入口还原一笔历史。

### D02 · B　仓内样本偏重工程协作，外部行业验证的可复现性弱

`scripts/release/domains.json` 默认两包在仓内，日报包指向独立仓和个人绝对路径。另有中性来件、领域服务、事务、对照等测试夹具。因此既不能把夹具当独立客户，也不能说没有工程以外的验证。独立构建与简化回归有价值，问题是陌生开发者从干净检出很难用一个明确版本复现“授权材料 → 领域建模 → 产包 → 集群 → 客户接收”。

建议保留独立仓边界，随版本给出可获取的样例版本、依赖、输入授权、目标部署和验收依据。至少两类互补样本，一类检验非结构化材料、人工修正和交付，一类检验外部业务操作、迟到回执和补偿。合成合格与真实签收单列。既有业务数据迁移另有项目归属、键、历史证据和回退问题，不能由包 ZIP 承担，见 README 当前状态。

### D03 · B　签署模式能够改变责任主体，但授权粒度较粗

`plugins/domain-onboarding/services/lifecycle/service.json:152–158` 提供 interactive、silent。`crates/host/src/services/approval.rs:11–38,125–141` 要求本地发起，记录 granted_by、时间和 covers_delegations=true，服务令牌不能自行开 silent。历史第四轮在这份授权下由主管代理决定五道关卡。该行为有明确设计依据。

如果对客户承诺“独立验收人签署、上线由客户决定”，一次本地授权覆盖委托和后续决定并不能证明这些人实际签过。建议在发起前展示逐关卡授权范围，在结果中区分本人、主管代理和委托代办。Q4 还需确定 H1、研发授权、合入、H2、H3 和首单中哪些永远要求独立主体，哪些允许代理。对换候选、扩范围、授权撤回时尚未完结的决定分别验收。保留自动测试模式的价值。

### D04 · B　组织、服务授权、费用归属还没有统一到一个运营边界

开发 Host 在 `services/mod.rs:161–218` 会按范围、来源、主体、组织与角色校验。`services/registry.rs:5–89` 的绑定包含组织与摘要。生产 `sql/runtime/011.sql:89–108` 已有 RLS 策略，是否按租户使用不同数据库身份很关键。开发 Host 共享账本、本地操作员、对象副本、导出及备份仍不足以证明完整客户隔离。`docs/design/organization-boundaries.md:1–24` 清楚区分了现状与目标。

建议公开支持矩阵先限定独立客户的数据集、生产数据库、桶与密钥，明确备份、恢复、导出和成本分析的授权人。要支持共享经营，至少验证组织撤销后已创建会话、借用材料、子调用、归档和恢复副本的处置。当前没有证据可以宣称已发生跨客户访问。

### D05 · B　调用成本是诊断投影，缺失原因与责任人不足

`crates/host/src/services/accounting.rs:39–52,71–112,125–139` 读取项目会话失败时 unwrap_or_default，后续按空页处理。observe 对未知用量和费用有默认计数 1，不能说所有错误都记成确定的零。真正的问题是查询失败、没有轮次、提供方未给数据可能落到相似表示。中间页失败还会留下部分参与者与未知总计。payer 固定 unassigned。

建议返回读取完整性、失败来自哪个项目和页、已知部分与未分配金额。若只作诊断，页面显著标记不可用于结算。若要内部核算，应保留可回溯到计量事件的分摊规则，加入第二页失败、重新绑定和重复采纳的对照。无需为此马上引入计费系统。

### D06 · B+C　长时间委托用轮询串联，自动答复仍有文本耦合

`plugins/software-development/shared/delivery-observer/src/index.mjs:6–80` 只观察正式委托，等待签收或执行中常返回 wait 5 秒。`plugins/domain-onboarding/services/lifecycle/src/delivery.mjs:1–23,69–110` 停止和跟踪也会等待，处理研发补问时在 allow_supervisor 下按问题文本全等 find 事实。上游提供 question_id，当前此处匹配未用它。措辞变化会退回询问，同文不同上下文需要额外约束。现有代码仍复核 ticket、修订、证据与候选，不宜推断已经错答。

建议对已签定义中的事实使用稳定引用和模型修订，歧义时转人工。对长等待优先用明确的委托事件唤醒，低频巡检兜底。测同文不同对象、定义改版、原委托迟到及等待一小时的无效唤醒次数。

### D12 · B+C　经验共享的内容判断仍需人工承担语义审查

`crates/core/src/workflow/improvement/sharing.rs:1–32` 对文本按字符、词片段与长度筛选，`evidence.rs:1–33` 对诊断证据另有筛选。这些做法能排除明显不适用文本，也可能误拒正常技术说明，或无法理解短业务名、组织专属事实。已有独立审阅与接收侧成对评估。建议对跨项目传播采用允许字段、可预览的实际导出内容与明确用途，项目内经验和可发布方法分别归档。未发现可证实的真实资料外流。

### D17 · B　工具定义检查确实失败，发布门槛之间缺少可追踪关系

基线评审 `scripts/check/check-tool-definitions.py` 输出 revision_literals 11 > baseline 10。命中含诊断、工作流和候选版本兼容代码，不代表 11 个生产故障。检索当前 scripts/check 和 .github/workflows 未见显式调用该独立脚本，不能据此宣布远端 CI 失败。

`.github/workflows/runtime.yml` 有 PR、合并队列、部署与夜间演练，required 聚合 build、suites、deployment，未聚合 nightly。`.github/workflows/domain-release.yml:241–267` 对标签和来源有检查，publish 的 needs 未明确关联同一提交 runtime 及高可用演练结果。仓库外部保护和环境审批基线评审未查。建议列明发布所需的同提交证据、夜间证据有效期、不可用时由谁裁决。先定位新增字面量是否有维护理由，避免只抬基线。

### D22 · B　长篇 Agent 产物的格式差错仍会占用业务轮次

`crates/core/src/session/agent_output.rs:68–175,239–368` 处理结构修正、结束符、草稿和补交依据。不能把整个文件都当“修补 JSON 的代码”，也不能由有修复器推断无效交付被接纳。历史静默验收报告第 57–59 行记录的一次截断触发补交，基线评审未复现模型故障。建议长正文优先走已有材料或文件 Delivery，最后一轮仅提交小型回执、引用和必要结论。分别统计模型首次格式合格、可证明无歧义的修正、重问、内容驳回和实际重做，避免把多一次消息误当作重复执行业务。

## 第四轮 · 领域开发、性能与架构

[实施计划](04-developer-experience/PLAN.md) · 14 条

### R06 · B　材料传输分块，持久化和范围读取仍全量经过内存

- `web/src/sdk/materials.ts:143–168` 上传前为求摘要读取整个 File，随后再切片。下载和范围应答也转成 ArrayBuffer。
- `crates/host/src/transport/materials.rs:18–29,250–259,365–414` 开发侧完成时持有按项目散列的 64 桶锁，把整个文件读入 Vec 并交给 upload_material。文档允许单文件不设上限。大文件还可能拖慢同桶其他项目。
- 同文件 651–675 行，范围最多 1 MiB，但先 read_material 再截取。`crates/core/src/entity/materials.rs:225–231,297–316` 最终读完整二进制。若按 1 MiB 顺序取完 256 MiB，逻辑全量读取可达 64 GiB。操作系统缓存可能减少物理 I/O，这是推算。
- 生产 `cluster/transport.rs:14–16,89–92,123–141` 限制 64 MiB，提交也把各块重新拼成一个 Vec。调用方不能沿用开发端的容量假设。

建议提供流式摘要和封存、真正范围读取、按总在途字节限流，在选择文件前告知目标环境上限。验收同时采真实字节、峰值内存、并发小文件耗时及撤销后访问结果。

### R07 · B　开发侧项目分库之后仍有数据集级串行区

`services/store.rs:64–94,138–181` 所有项目共用 domain-services.sqlite3，写入用 Immediate。普通 GET、列表已有快照快速路径，不能写成“所有请求互斥”。但 `services/purge.rs:138–226` 在服务库写事务内整理树、推导最多 20,001 个材料处理键，再执行可重放的项目清理，最后提交服务库。跨库操作靠协议恢复，不能依靠单一事务回滚。

`services/runner.rs:812–819` 对已作出工作流决定的回执，遇 storage_busy 在停止前循环重试。底层 busy handler 每轮有退避，外层无总时限。保留回执是正确要求，长争用仍会占执行名额。建议优先加按用途的持锁分布和未落账回执年龄，再考虑持久化清理计划与小批提交。测试一个项目清理大树时另一个项目提交、取消、读取的尾延迟，以及项目完成后服务账本尚未提交时重启。

### R09 · B+C　生产事务从细锁降为独占后缺少局部恢复

`crates/adapters/src/storage/service_cluster.rs:91,149,220–225,255–277,461–470` 先尝试 Selection。遇 TOO_NARROW 会把 Store 的 single 置 true。以后该对象的 transaction 直接走 write / Mode::Alone，检索未见清零路径。布局一原本就要独占。对布局二，若细分执行中出现该错误，影响会延续到 Store 重建，且事务 renew 失去这里的独立连接选择。其他读写入口仍有共享模式，不能概括为整个集群永久串行。

建议指标区分旧布局、无法选择、实际回退、持续时间。以布局二触发一次回退再发无关业务键，检查吞吐与续约，再决定是否按命令降级。锁顺序 `service_cluster/locks.rs:98–108` 的 debug_assert 主要负责开发期诊断，尚无证据证明线上已死锁。

### R10 · B+C　Agent 等待队列的响应有上限，查询成本没有同等上限

`crates/adapters/src/storage/service_cluster/rounds.rs:28–66` 已裁掉大字段，但查询会物化、排序、收集符合条件的等待轮次。`cluster/agent/desk.rs:24–45` 遍历后只给最多 200 个 Open 项，同时找最近到期时间。`cluster/executor.rs:55–81,118–169` 每次取前 200，再在本地排除暂不重试的请求。

大积压下多执行端重复扫队列。若前 200 个都在本机退避而后面有可执行项，存在队首阻塞风险。建议分开查最早唤醒与可领取窗口，支持续页或公平轮转。测 201 个以上同岗位请求，前排持续被拒，观测最后一项等待和每次返回一项扫描的行数。

### R13 · B　出站路径有重复的进程和文件成本

对象存储 `crates/adapters/src/storage/service_cluster/objects.rs:224–266` 启动 curl，使用临时文件传头与上传体。数据库管理器、模型网关、执行端到 Control、Saga 目标还分别有实现，见同目录 manager.rs:53、`cluster/executor/{gateway.rs:236,control.rs:58}`、`cluster/saga/wire.rs:222`。不同进程间无法共享连接池，超时、错误归类、资源回收要逐处维护。并非所有出站都走 curl，Webhook 有独立客户端。

建议先测小对象混合读写每单进程数、握手时间、临时字节和超时归类。优先统一最热路径的传输实现，保留目标级签发、查证及禁止自动重发的策略。

### D10 · B　扩展 SPI 的影响范围过大，领域中立检查未覆盖所有行为

`crates/core/src/extension_spi/extension_spi.rs:178–450,555–565,932–1426,1501–1520` 同时承载环境、仓库基线、交付、工作区、后台资源生命周期等职责。注册表为进程级，tick、prepare、stop 遍历已注册实现。工程实现见 `crates/engineering/src/lib.rs:192–204`。不能由遍历推出所有项目都获得调用权限。但每个新增扩展都要自己处理“不适用”，某项返回错误还会使后续遍历提前结束。

另有 `crates/host/src/services/runner.rs:393–396` 直接识别 OCR 与材料处理扩展键。架构脚本严格规则 0 命中、宽规则 168 命中都属实。建议先把“未决操作如何核对”“项目适用性”“后台清理”拆成能力接口，以两个不同 L1 实现和一个无扩展项目验证。优先删除业务分支，再处理历史命名。

### D11 · B　状态转换的正确定义横跨多个自由 JSON 结构

请求身份由 ExecutionScope 保护，但排队、快照、历史、错误与 UI 仍多处手写字符串。C02 是已观察到的后果。改进流程同样见 `crates/core/src/workflow/improvement/driving.rs:101–169`，测量、尝试、计划和证据从 Value 取字段。Rust 类型只覆盖部分边界。建议先把状态、允许动作、失败分类与序列化投影放在同一个受测定义下，L2 自有内容继续开放。用历史记录和未知枚举做兼容测试。

### D13 · A　包链接器会拒绝合法处理器

打包探针通过仓库测试工具生成两个最小包。Node 均能执行。控制组 `if(flag) /abc/.test(flag)` 链接通过，换成 `if(flag) /a"b/.test(flag)`，SDK 报“字符串没有结束”。`sdk/domain/lib/bundle.mjs:1–22,53–62` 为保留函数源码和控制依赖限制了 ESM，并按前一个记号猜测正则起点。该例没有使用禁止导入等特性。

建议用能识别语法上下文的解析器定位源码区间，再按原文截取，保留摘要约束。以 Node 和打包结果的行为及函数文本做差分回归。限制第三方依赖是有意选择，是否放开单独决定。

### D14 · B　建模脚手架与完整平台之间仍需手写大量衔接

`sdk/domain/lib/domain-model.mjs` 的 discussionModel、`model-goal.mjs` 和 `service-model.mjs` 有固定生成约定。对比 `plugins/domain-onboarding/services/lifecycle/src/handler.mjs:11–92`，真实业务要显式处理基线、补问、暂停、委托撤销、重提、签收与交接。声明、处理器、测试和页面容易对同一阶段有不同理解。CLI、Python 校验与 Host 执行也有各自的判断，已有 rules-parity 等对照，不等于完全重复。

建议从上述真实服务抽取可生成的状态清单、回执示例和“每个等待态如何退出”检查，在 SDK 中直接跑目标 Host 的最小合约用例。保留复杂业务用代码表达的能力，避免承诺任意自然语言自动投产。

### D15 · B　Web Kit 的复用收益与升级影响范围同时增大

`web/src/kit/Integrations.tsx` 3,817 行，`RoleConversation.tsx` 2,346 行，内置包页面也超过三千行。真正的风险是插件按宿主共享模块装载，编译时使用的类型与运行时 Kit 可能来自不同发布。`web/src/core/DomainPageHost.tsx:42–69,208–243` 又区分 iframe 与 inline，后者需要明确的受信来源策略。边界检查通过不能证明不同版本的运行行为。

建议固定最低兼容版本，验收旧包配新 Host、反向不支持组合的提示、缺失导出、切换领域与重载。以一个高复用组件为单位拆分数据加载和业务判断，保留统一的工作台体验。

### D16 · B　缓存空间有界，计算和请求放大仍需测量

`web/src/sdk/query-cache.ts:42–95` 在填充缓存时对结果 JSON.stringify、编码并乘二估算内存。全为未完成项时，默认分支可绕过缓存直接 load。故 maxEntries 并非总并发上限，命中已有值也不会每次重算。Host `crates/host/src/transport/event_hub.rs:72–107` 在配置时钟存活时每 200 ms 查询版本，变更才通知，可共享。建议量化大结果填充时间、长任务、缓存旁路率和空闲读次数，避免先换缓存框架再找瓶颈。

### D18 · B　历史性能数据与本版容量之间有证据断层

`docs/benchmarks/sqlite-connections-2026-12-26/README.md:5–17` 旧基线 100 项目、40 根读 P95 710.26 ms，依赖接纳至后继派发 P95 4,557 ms，报告同时记录零最终读写错误。之后已有优化。`docs/plans/catalog-and-workflow-latency/BENCHMARK.md:1–9,56,112–124` 标明复测停止，有效 0/44，测的是 v68、逻辑客户端。既不能把旧延迟当作当前值，也不能把未复测解释为达标。

建议分别报告默认布局和试点布局、调度和浏览器用户动作、生产请求与真实 Agent。页面看从操作到正确内容可用，后台看最慢一批和未派发项。基线评审未启动已暂停的压测。

### D19 · B　运行时依赖和维护成本集中在少数交界处

六种 Harness、JS/WASM、工程 Git 与托管服务、独立 Python 文档扩展、数据库与对象存储各自都合理，组合的回归成本高。`crates/adapters/src/extensions/external_extensions/process_bridge.rs:34–58` 每次新进程重新暂存包，`extensions/material-document/build.py:44–46` 注明每进程约 90 MiB、并发 4。常驻槽可复用，不能按每次文档调用计成本。建议只对真正支持的组合承诺维护级别，跟踪冷启动、进程被替换、取消、恢复和回执类型。

工程交付已有精确来源和测试树反例，见 `crates/engineering-adapters/src/github/delivery.rs:1986–2094`。后续拆分应围绕“候选身份、外部副作用、回执恢复”组织测试。单文件很长和测试文件很大是导航成本的线索，无法推出代码必然低质。

### D20 · B　版本交付与使用者预期仍有几处摩擦

`scripts/release/domains.json` 包含某位开发者的本地绝对路径，独立日报构建需覆盖路径。根 README 说明缺统一 LICENSE。SDK 的外部消费者又面临 C09 的声明与发布内容差异。建议提供干净环境可执行的消费者样例、受支持版本组合、明确样例来源和分发说明。授权方式由项目方决定。
