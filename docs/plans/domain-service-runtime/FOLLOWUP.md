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
