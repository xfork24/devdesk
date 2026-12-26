# 领域运行时第二轮实施和验收

[返回任务清单](PLAN.md) · [首轮记录](EXECUTION.md) · 本地证据以工作树外 `../verification/v2/` 为根。继续沿用用户指定的独立本地进程模拟远端、点检日报样本和代理测试审批。仅运行定向验收。

## R0.1 单机基线

2026-12-27 记录实现分支 HEAD `36d4076b0`，分叉于 `5a2269966`。本机 main 已前进至 `2722865f9`，不在本次工作树合并范围。用 `git diff --name-only 5a2269966...2722865f9` 核对。合并时重点复核 controller 下的调用及可能动作、workflow_evaluation 与 workflow_readiness 的重评估、resource_commits 的 read_revision 和 read_value，以及改进分配和驱动逻辑。Rust 1.99.1、Python 3.15.3、Node 26.15.0、Docker 29.10.2。包 SHA256 为 `38258e3f28608d6387dd02fcd18d6c847f7d3ead818b246ac941a01924dec539`。

| 单机场景 | 归一化序列 |
|---|---|
| confirm | request.accepted → request.started → progress → interaction.required → interaction.resolved → progress → request.completed |
| cancel | request.accepted → request.started → progress → interaction.required → request.cancelling → request.cancelled |
| silent | request.accepted → request.started → progress → request.completed |
| file | request.accepted → request.started → progress → progress → progress → file.available → progress → request.completed |
| 委托 | source_started → admitted(received,2) → target_started(received,2) → reported(4) → accepted(5) |
| 人工重试 | fixture_send_failed → failed(not_applied) → workflow.step.retry → 同步骤会话第 2 轮，保留首轮输入和前次执行引用 → conversation.send 被接纳 |
| 未知副作用 | needs_reconciliation → unknown → 拒绝人工重发 |

使用冻结的原 Host 跑 `domain_runtime.py --topology processes --suite P` 和 `delegation_restart.py --sdk sdk/domain`，每个委托边界杀进程再启动，共 5 次，最终只有同一条委托。委托首次缺 defusedxml，切换至点检依赖环境成功。人工重试使用基线归档执行 `cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration child_agent_retry_preserves_document_inputs`，首次缺 test-fixtures，补上后 1/1。另跑原 core 用例 requested_retry 1/1。见 base/parity.json、delegate.log、manual2.log、retry.log。各序列来自相应的实测事件或已断言状态，互相独立。原副作用测试及复用的 OCR、并发路径见首轮 R0 和 P/D/L，施工日报专用脚本的业务断言不套用到点检包。

## R3 业务事务

- L2 从 `transactions` 声明操作。使用 `@devdesk/domain-sdk/transaction` 的 `transaction(name, facts)` 生成一步，单项传 key、payload、units、expires_at，独立批次传数组。原子批次用一个业务键、一个目标命令和一个原子回执。平台在执行前验证 target、currency、key_namespace、结果可补取、补偿及目标原子能力。跨库操作不可用同库原子声明伪装。独立批次每项有自己的事实与回执，全部满足后唤醒一次。原请求对已生效项负责补偿。
- `transaction_targets` 由部署配置，每项上限在冻结计划时按整批累加。业务键由稳定命名空间和外部键派生，改变载荷、发布版本或请求号不会绕过。对重复命令、修订冲突、历史别名、防重窗口、预留、累计释放、终态差异、撤销、补偿和父子证明的验证见[事务验收](EFFECTS.md)。
- T 使用打包服务、两个 Control、两个 Runtime、PG 与独立 SQLite 目标。先验证无权自拟计划、无审批不得许可，再用 RPC 审批、REST 派发。丢失扣款回执后换实例，直接重发遭拒，观察者核对后按原步骤交付。重复受理回原请求，另一个请求抢相同业务键失败，实际扣款一次。见 `t/binding.json`。首次构建误用主仓旧 SDK，后续显式设置 `DEVDESK_SDK=$PWD/sdk/domain`。另有 2 个声明准入与业务键测试通过，见 contract.log。实际目标必须兑现防重、查询、封口和原子性，配置本身不替代目标履约验证。

## R2.2 调度与对象代次

[调度记录](SCHEDULING.md)与 `../verification/sched/scheduler.json` 记录三项目共十二次领取、到达先后顺序、多源唤醒、补扫、租约过期、配额和对象删除竞争。已通过 S。

### R3.4 协议与兼容性

`service.transaction` 与 `POST /transactions/{request_id}` 共用同一个操作入口，执行者在领取后提供 X-Lease。OpenAPI 路径为 `GET /transactions/openapi.json`。SDK 的 `execute(requestId, action, {lease, rpc: true})` 可选 RPC。两种方式都不透明重试派发。既有客户端与事务客户端测试 15/15，OpenAPI 引用闭合测试 1/1。见 clients.log 与 openapi.log。用生成器核对客户端类型，同时实跑旧点检包及 T 新包。

## R1.2–R1.4 共享执行路径

本地和生产入口按 `ExecutionScope` 重新检查调用、项目、父子关系、包、代次和契约，使用同一 `reduce` 提交状态。持久事务和远程 I/O 分开。core 定向用例 5 项、Host runner 27 项通过。覆盖异目录恢复、独占调度、权限拒绝、原子组失败、项目提交后服务侧回执丢失、撤销、到期和回滚。迁移发现的本地重复领取临界区死锁已修复。详见内核专项记录。

## R4 三条能力链

- 同一份旧版点检包通过 D、Q。真实本机 GLM-OCR 读取样张，换 Runtime 与 Control 后复核。3 个待确认项，修订 bearing_temp，正式版工作簿回读 8 项并核对 5004 字节下载件。两节点竞争一个名额时发生 3 次延期，总计预留 16 单位，预算耗尽与撤销生效。见 d、q 两个证据目录。
- V 在临时签名副本增加 recognition，锁定版本并明确授权外发。独立 HTTPS 模拟服务只接收裁剪区域，私有 CA 验证通过。原包不会因此获得外发权。两单共预留 32 微单位。第二单发出后断开连接并换实例，进入 ocr_needs_reconciliation，无自动重发。见 v/gateway.json。W 通过真实浏览器读详情、归档元数据、修改策略及注销。Web 核心构建通过。
- G、N 使用真实 Pi 与 GLM 5.3 Flash，两个逻辑轮次间撤权、保存上下文、恢复。角色工具独立审批，嵌套业务服务交付及拒绝、过期、撤销与工具原子回滚均已断言。开发侧重新打包验证软件研发与领域接入，保留在开发态。证据在工作树 target/r4-agent。

## R5 模拟多机

[高可用记录](HIGH_AVAILABILITY.md)覆盖 B、C、D、E、K、HA、WAL。两套拓扑并跑时出现超时，稳定性测量改为单拓扑并记录重试。双入口下连续 133 单最终失败 0，底层重试 5，端到端 P95 1994.62 ms。隔离后 3.63 秒接管。同步物理备机三单零丢失，接管入口 4.10 秒、清积压 6.60 秒。旧备份缺失请求、撤权或账本时均禁写。退款切回核对后净额为零。结果只覆盖本机模拟的故障窗口。

## R6 升级

[升级记录](UPGRADE.md)覆盖发布 9 项定向测试及 R、U。两个相邻构建完成灰度、旧单保留、双向受控迁移、协议下限提升、存储收缩和回退。修复旧实例在挂起时遗留调度投影的兼容问题。独立目标扣款和退款各丢一次回执，跨版本接管后净额为零。

## R7.2–R7.3 分通道开发与再发布

F、I 在隔离的开发项目重放故障证据。开发 Host 拒绝错源和错误摘要，重复导入命中同一条记录。按部署、证据、项目和候选摘要产生只具开发权限的岗位 Skill 修订、流程包修订或受托研发单。开发侧生成候选与审批回执，控制面另验构建、重启、发布、回退权限。故障、重放和代理审批都在一次性测试环境中完成，未启动暂停中的正式研发。

| 通道 | 触发和隔离重放 | 真实使用与撤回 |
|---|---|---|
| 流程 F | 临时签名包注入步骤错误，冻结同一输入，禁止重放导入外部模块，修订包完成 | 预分发、50% 灰度、提升、原失败输入重提，新包 2 次成功，复发 0 |
| 平台 I | 旧执行池缺岗位绑定，开发 Host 收到受托研发事项，独立命名空间以模拟交付复验修正后的构建及部署配置 | 两个新进程报告实际二进制摘要，未批重启遭拒，批准后灰度，实际使用 2 次，复发 0 |
| Agent I | Spec 拒收错误结构，在冻结 Spec 上对照修订前后交付 | 岗位和技能正文摘要匹配后交给真实 Pi。两次接纳，复发 0。回退时原调用保持原 Skill，新请求走回退版本 |

结果见 `f/release-observation.json`、`i/campaign.json` 以及各通道的 proposal、ticket 和 replay 记录。使用计数是窗口内观察，不构成长期效果保证。

## 集成复验与补强

- T 追加[独立批次](../../../tests/entrypoints/runtime_binding_batch.py)。两组非法批次未留下业务键。三项尝试数分别为 1、2、1，只有确证未生效的第二项重试。部分失败后两项已冲正，一项封闭，分次退款与唤醒后处理失败都先完成补偿再结案。修复跨入口授权变化时未复核补偿所用能力，以及重复观察回执导致运行中实例丢失修订的问题。见 t-final/binding-batch.json。
- V 增加逐图逐区域的稳定派发标识和签名计费证明。两单 16 个区域，各到达一次。少一张回执、挪用另一单回执、未核对先取消都遭拒。首次复验发现核销后的重复请求返回 not_dispatched，已修正并重跑。预留 32、实收 16、释放 16 微单位，重复核销不再扣减。丢正文的一单明确失败并保留收费事实。见 v3/gateway.json。
- I 使用本轮基线 36d4076b0 的真实旧 Host 和最后构建重新执行，旧池缺角色配置，新池携带正确绑定。受托研发单记录需要修复的配置和目标构建，测试没有让 RSI 修改生产程序。两实例报告与技能灰度、回退后在途请求均复验通过。见 i-final/campaign.json。
- 初验不替代投产门禁。跨项目共享业务键须共用同一仲裁域。独立批次的服务端契约与模拟目标验证均不代表外部真实银行或库存系统已承诺回执、防重期限或冲正语义。物理跨机、商业 OCR 和长期并发容量未在本轮验证。开发侧同库原子操作的适用范围见[共享内核](KERNEL.md)，模型桥运行条件见[Agent](AGENT.md)。

### 本轮代码定位

| 阶段 | 主要提交 | 定向入口 |
|---|---|---|
| R0 | 39f08ba4a | 基线 P、委托重启、步骤重试 |
| R1 | b8be5f5eb | core service_runtime、Host runner、内置四模式、双态 P |
| R2 | b9b2b45a8、b8fc9a12e | S、B、K |
| R3 | 48cb407bb、c4d702b63、b8fc9a12e | C、T、service_transactions、客户端及 OpenAPI |
| R4 | d2995816d、b8be5f5eb | D、Q、V、W、G、N |
| R5 | dc23a3fbe | HA、WAL、K、E、B、C、D |
| R6 | dc23a3fbe | R、U |
| R7 | 55bb6011a | F、I |

上述提交按功能归组，共享入口在后续提交中一起接线。复跑使用完整分支。配置、测试输入及额外依赖见[运行手册](RUNBOOK.md)。
