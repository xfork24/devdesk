# 第二轮 · 统一双端业务语义，保证配置与发布可追溯

**已实施并通过定向验收** · [结果与限制](RESULTS.md) · [能力矩阵](CAPABILITIES.md) · [总计划](../PLAN.md) · [发现明细](../FINDINGS.md) · [决策与记录](../EXECUTION.md) · [下一轮](../03-production-acceptance/PLAN.md)

本轮主责 8 条。入场先验证第一轮的消费、防重、撤销判例。以同一行业包、相同冻结输入和等价业务事实为对照，既要能解释“能否去生产”，也要能证明“生产实际运行了审阅过的哪一版”。

## 1. 明确生产可迁移范围 · D01、R01

- [x] 从 [共享运行时](../../../../crates/core/src/service_runtime)、开发 `services/runner.rs`、生产 `cluster/effects.rs` 和两端预检提取能力矩阵。逐操作记录输入约束、授权主体、执行方、可观察结果、恢复动作、支持版本和验证用例。区分共同支持、开发专用、生产专用及明确不支持。
- [x] 先覆盖 workflow 的项目 DAG 与岗位轮次、business 的项目操作与状态读写、interaction 的角色与签署组合、transaction 的本地许可与真实目标。以操作及参数组合判定，不能只比 effect 名称。将共用规则放在内核，宿主提供事实与提交，SDK 消费同一套规则或判例。
- [x] SDK 建模、构建和目标预检对同一 ZIP 给出一致结论。给出缺失能力、服务、步骤和修正方向。静态无法确定的分支在运行时按同一规则拦截，必须早于产生副作用。保留合法的开发专用包。
- [x] 用一个可迁移行业包通过两端，再用一个依赖项目专用操作的包验证开发可用、生产拒绝。两个内置开发包仅负责行业包的研发与交接，不作为必须部署到生产的样本。

## 2. 统一共同支持能力的执行语义 · R02、C02

以[既有差异表](../../../../tests/fixtures/parity/expected.json)和[待办](../../domain-service-runtime/REMAINING.md)为起点。先补足空用例，在 Q2 确认后变更。下表保留实施前的分歧，目标已由维护者确认。

| 判例 | 当前分歧 | 目标与断言 |
|---|---|---|
| 未声明业务操作 | 一端失败，一端阻塞 | 内核在执行前判为同一契约错误。统一终态、错误码、能否重试及责任方，外部调用次数为零 |
| 失败步骤报告进度 | 本次尝试与上一已提交步骤混用 | 对外进度以已生效结果为准，另留失败尝试记录，重启后相同 |
| OCR 费用待核清时取消 | 记录意愿与直接拒绝不同，缺运行用例 | 两端记住取消并停止新动作，核清前保留待办，核清后无需用户再次取消 |
| 取消途中出现入账争议 | 生产有真实争议，开发无同等目标，缺运行用例 | 生产有可执行的争议阻断与责任人判例。开发明确能力边界。凡声明支持该场景，必须按同一规则阻断 |

- [x] 通过 [runtime_parity.py](../../../../tests/entrypoints/runtime_parity.py) 比较成功、失败、取消、重启与迟到回执的状态、原因、已生效进度、授权、业务效果和下一动作。仅归一化时间、运行生成的标识等无业务意义字段。移除已解决差异的豁免，保留有前提、有测试的单端能力说明。
- [x] 保留已经统一的必要子请求失败、停住后取消、子请求都结束后拒绝处理的回归。采集真实快照、feed 和 SSE，覆盖 `waiting_agent`、`waiting_child`、`waiting_signals`。同步公开 Schema、生成类型、工作台文案和老客户端兼容策略，重跑第一轮消费者测试。

## 3. 绑定审阅、配置、制品与运行实例 · D07、D08、D09、R08

| 顺序 | 实施任务 | 有效的验收证据 |
|---|---|---|
| 2A | 盘点直接 apply、资源发布、计划变更和改进采用。按 Q3 区分即时应用与人工审阅，后者绑定主体、候选、相关读集和影响摘要。保留对象版本与提交事务守卫 | 预览后新增引用方、替换主体或候选必须重新展示差异。无关写入不误拦，提交阶段的并发冲突仍被拒绝 |
| 2B | 审计 `resource_commits/write.rs` 与历史维护脚本。同修订同内容幂等，异文按 Q3 要求新修订或受控维护，保留旧解析路径。开发服务账本声明可写版本上下限 | 旧会话、在途实例按冻结来源恢复。新实例使用成功保存的当前配置，保存回执与实际 Agent、Harness、模型和包摘要一致。高一版账本打开后业务零写入 |
| 2C | 分别追踪直装、受管切换和生产准入。记录版本、内容摘要、来源、签名判断、兼容依据与旧单绑定。开发快速路径按 Q3 执行，保留生产独立校验 | 同 ID 同版本不同摘要可区分。替换处理器、变更不兼容契约、签名不可信都有判例。换版后旧单继续、新单用新包，回退后仍能还原三批实际依据 |

## 4. 回归与交接

本轮的历史数据库升级仅作演练。当前不对上线前的数据库提供兼容承诺，旧进程停写后再迁移。第一轮到第二轮验证相邻版本滚动升级。正式上线后以实际交付版本为兼容基线，要求升级期间业务可持续办理且能够安全回退。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
cargo test --locked -p devdesk-core --lib service_runtime::
cargo test --locked -p devdesk-core --lib service_transactions::
cargo test --locked -p devdesk-adapters --features test-fixtures --test orchestration -- diagnosis_follows_saved_runtime_and_waits_before_creating_any_work independent_diagnosis_agent_is_frozen_and_can_return_to_following
node --test sdk/domain/tests/{rules-parity,service-digests,state-bindings}.test.mjs
python3 scripts/check/runtime-suites.py parity states children configuration replay migration
./scripts/release/package.sh sdk-template
```

- [x] 在上述入口外增加四个差异判例、直装与受管发布并发、生产准入、旧 Host 升级和旧账本回退测试。按 [runtime-suites.py](../../../../scripts/check/runtime-suites.py) 的 manual 前提补跑相应升级用例，确认新增用例实际被选中。
- [x] 回退演练先停用不兼容的新受理，再还原已验证绑定。保留新旧制品、冻结配置和审计记录。数据库格式不兼容时使用经验证的恢复路径，禁止用原地覆盖历史来回滚。
- [x] **退出条件**为共同能力无未解释的行为差异，单端限制在准入前可见，四项分歧均有运行证据，Q2、Q3 已落定。交付能力矩阵、行业包与反例摘要、双端轨迹、审批配置与发布回执、在途升级样本，供第三轮重复使用。
