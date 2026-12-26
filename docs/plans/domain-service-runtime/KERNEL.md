# R1 共享内核与开发态操作账本

本轮在独立工作树进行初步功能验收。开发 Host 仍保有数据集独占锁。生产池使用租约及数据库事务。两端均从已提交的调用视图恢复，未使用进程快照。

## 执行边界

- [ExecutionScope 与 reduce](../../../crates/core/src/service_runtime/continuation.rs) 固定调用、项目、组织、服务、上级关系、合同、制品与租约代次。推进前后核对绑定与步号，读取已封存的文件回执，由受信时钟计算唤醒时间。处理器拒绝、作用域过期或端口失败时不替换原视图，外围事务负责撤销本次写入。
- [开发态调度](../../../crates/host/src/services/runner.rs)、[生产调度](../../../crates/host/src/cluster/worker.rs)和[同包私有子调用](../../../crates/host/src/cluster/nested.rs)使用同一推进函数。开发态的 [Local](../../../crates/host/src/services/runner/local.rs) 负责取得材料、封存文件、查授权、调子服务、工作流及项目业务操作。它仍调用现有的工作流执行器、会话和门禁。内部包原有的四种驱动模式保留。生产端通过独立授权端口使用 [Agent 工具桥](AGENT.md)，无权调用任意项目 RPC。
- 开发 Host 按数据集根目录和请求号排他认领。退出只释放自己持有的请求。取消清掉当前问题和定时器，保留未决操作。进入清理前核对请求范围，逐一检查子调用、委托、工作流控制器停止状态与未结事务。新上下文使用落盘的等待事实及回执，无需恢复旧进程缓存。冷恢复定向用例只移动了等待步骤的请求记录，涉及实体及材料时仍需挂接其权威项目存储。

## 本地操作与故障处理

[操作账本](../../../crates/host/src/services/operations.rs)将业务操作、工作流、材料及事务命令的指纹与意图一起提交。已存在的项目写入保持其项目命令键和权威回执，两库间只传递确认过的结果。潜在计费 OCR 有意图而无回执时阻止直接完结，取消时核对实际计费证据。事务声明先由共享契约校验。没有可用外部出口的本地 Host 保留计划并显示 `transaction_authorization_required`，不会替第三方确认成功。超时、取消、失败及历史清理共享结清检查。已清理的业务提交保留请求键占用记录。

[同库原子组](../../../crates/host/src/services/operations/atomic.rs)限每次本地调用一个 `mode=atomic`、`target=local.inventory` 的组。`payload.changes` 提供资源、预期修订和有符号增量。开发态审批接口 `service.transaction.local` 要求 Host 操作员直接登录，拒绝页面代理及 Bearer。每次携带项目、服务、版本、请求号。

1. 以 `action=review` 复核完整计划、摘要和已存在的项目回执。
2. 仅在需要初始化测试资源时，使用 `define` 及计划摘要、已声明的资源名和初始容量。
3. 用摘要执行 `approve`。在项目库同一次条件更新中保存全部资源变化、业务键、审批人、回执及逆操作。第二项冲突会使整组不写入。项目提交成功后服务事务中断，可按原摘要重试，从项目回执恢复进度。
4. 取消已生效的组后请求保持取消中。用同一摘要执行 `rollback`，仅对精确匹配的后继修订做逆操作。重复执行只读已保存的逆操作回执。若另一个业务已改变资源，需独立核对，禁止覆盖后续写入。

## 初验记录

| 入口 | 结果 |
| --- | --- |
| `cargo test --locked -p devdesk-core service_runtime::` | 5 项通过，包含作用域错配、异常不推进、独立计时及会话恢复 |
| `cargo test --locked -p devdesk-host services::runner::` | 27 项通过。模拟项目提交后服务事务主动回滚，原摘要重试后资源修订只前进一次。覆盖第二条失败、逆操作重放、无出口、超时、重复认领及换目录恢复 |
| Host 定向筛选 `services::runner::`、`services::deadline::`、`services::store::`、`services::workflow::`、`services::purge::`、`domains::package_modes` | 58 项通过，包含上行 27 项。另有 1 项需预建包的矩阵默认忽略，随后显式运行，见 [内置包回归](AGENT.md) |
| `domain_runtime.py --topology machines --suite N,P` | 本机模拟多节点。私有服务转交、接管、取消及复用通过。开发态和生产态同包 `38258e3f28608d6387dd02fcd18d6c847f7d3ead818b246ac941a01924dec539` 的确认、拒绝与取消结果对照通过 |

排查并修正了两个初验问题。重复认领的失败分支曾在持锁时提前构造并析构守卫，现只在成功认领并释放互斥量后创建。故障注入最初回写过期快照，碰到事件序号唯一约束，已改为在项目提交后主动中止实际服务事务。证据见本次工作树的 `target/r1-kernel.log`、`target/r1-atomic2.log`、`target/r1-final.log` 和 `target/r4-agent/NP/`。这些临时文件不入库。
