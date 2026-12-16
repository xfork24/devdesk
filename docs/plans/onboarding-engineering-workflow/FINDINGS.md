# 为什么接入和研发反复退回

2026-12-16 · [改进计划](PLAN.md) · [原始执行记录](../domain-onboarding-service/EXECUTION.md) · [暂停现场](../domain-onboarding-service/EXECUTION.md#暂停现场)

## 判断

**反复出错的主因是流程设计。** 两个团队之间，有些必要事实到下一步只剩一段描述，有些要在下一步启动之后才产生。旧流程把找到事实、填回协议字段和判断操作是否已生效都交给了岗位或主管。只要其中一个环节拿不到证据，重试就可能再次遇到同一个条件。测试和评审又各自检查了交付的一部分，几个局部通过仍可能组合出一个不能上线的候选。

**最近一次自动回退的直接原因是系统缺陷。** 同一份签名包返回了汇总和明细。旧试装放过未绑定的明细，首单按更严格的规则发现文件没有取件依据，正确阻断开放。回退保留试点项目后，重新试装又被“已有停用项目”的一般规则挡住。重新开发业务代码无法消除这两个问题。

**业务口径有过局部缺口。** 公开错误码、标识语义和异常样例曾需补充。“数量为空”和“整列不存在”是不同输入，后者曾不符合已约定的缺量处理。修复包已在独立复验中拒绝三种写法。此后的签收凭据、试装文件和试点恢复问题都可在需求不变时解决。判断基于同一接入事项的时间顺序和实际回执，不按重复日志条数估算百分比。

## 按三项要求核对当前代码

这部分来自静态查阅。表中描述的是当前路径，拟议修改见[计划](PLAN.md)。未在暂停的现场重新执行。

| 要求 | 哪些可以沿用 | 还差什么 |
|---|---|---|
| 每个文件有 owner、唯一正文和 Spec | [交付定义](../../../crates/domain/src/delivery/deliverable.rs)已有生产者、格式、Schema 和非空 `spec_refs`。已有 [MaterialRef](../../../crates/domain/src/delivery/artifact.rs) 可验证文件内容 | 现有交付格式以结构化或文本内容为主。材料引用本身不能证明文件有完整的 Delivery 和责任人。[项目材料](../../../crates/core/src/entity/materials.rs)的 `share_material` 明确在目标项目另存一份。[服务传件](../../../crates/host/src/services/calls.rs)的 `copy_file` 在接收方重新封存。[交互转交](../../../crates/host/src/services/routing.rs)也使用它 |
| 全程沿用同一份受托 ZIP | [研发回报](../../../crates/host/src/domains/handoff.rs)已记录来源提交、签名、原始归档和摘要 | 回报经 `share_material` 复制到接入项目，[试装](../../../crates/host/src/domains/release/lifecycle.rs)又以 `candidate.zip` 封存。[安装登记](../../../crates/adapters/src/domain_packages/registry.rs)将 ZIP 字节写入登记库，[激活](../../../crates/adapters/src/domain_packages/lifecycle.rs)从库中取回。仅统一文件名或摘要无法解决重复存储 |
| 主管按任务调用已注册服务 | [接入服务](../../../plugins/domain-onboarding/service-contract.mjs)已声明七项研发依赖，[研发清单](../../../plugins/software-development/domain.json)标为内部服务。已有[注册绑定](../../../crates/host/src/services/registry.rs)、[委托受理](../../../crates/host/src/services/offers.rs)和父子调用 | 当前接入处理器显式选择研发能力。本次核对的研发服务没有声明反向的接入依赖。需支持从主管所在的普通工作流发起调用，补可单独使用的接入能力，并让双方复用授权、进度、问答、取消和恢复 |
| 同一步骤多次执行共享一个 Session | [同一执行自修](../../../crates/core/src/workflow/recovery/repair_attempts.rs)可以复用会话并递增 `sequence`。已有[历史输入和重试提示](../../../crates/core/src/workflow/evidence/workflow_observation_facts.rs)及每轮执行事实 | [重试与返工](../../../crates/core/src/workflow/recovery/retries.rs)创建后继执行时清空 `session_id`，[派发](../../../crates/core/src/workflow/execution/workflow_dispatch.rs)要求 `force_new`。[接纳](../../../crates/core/src/workflow/execution/workflow_evaluation.rs)还核对会话和执行关系。停用强制新建一项不足以安全续用 |

现有 [StepExecution](../../../crates/domain/src/workflow/mod.rs) 的 `round` 用于返工，技术重试另记 `retry_of`，同一执行的会话发送另有 `sequence`。因此“重做了几轮业务”“步骤实际执行了几次”“发了几次工具请求”目前无法靠同一个计数回答。改造要保留历史语义，并为步骤会话提供连续的轮次视图。

## 逐段定位

下表区分现场事实与设计判断。A 的原接入包为 `7872003d`，研发包为 `96c75c4a`。中途更换过 Host，已冻结的岗位和任务仍保留原配置。后续补丁、单独演练和操作员介入均不能回填为原链自动通过。

| 环节与实证 | 发生了什么 | 哪个条件缺失，应该怎么处理 |
|---|---|---|
| [调研与建模](../domain-onboarding-service/EXECUTION.md#真实接入与试验口径) | 三轮探索推翻了数字编号方案，明确 `007` 与 `7` 不能合并 | 这是有效迭代。保留问题、假设、反例、业务选择与下一步实验。只把没有新信息的重复动作计入停手机制 |
| [H1 与授权](../domain-onboarding-service/EXECUTION.md#正式研发委托与撤签) | 早期签署选了委托路线，蓝图缺少实际开发项，七次尝试未产生一张票 | 可签条件与可派发条件不同。已加路线校验。应让同一冻结定义生成签署视图和发单预检，正式授权仍独立 |
| [需求、设计、计划](../domain-onboarding-service/EXECUTION.md#研发工程计划和进度) | 两轮委托都出现过基线无法执行的测试命令，另有 Task 依赖后续才创建的文件。曾通过评审 | 评审只读计划也能批准。应在实际基线按依赖顺序核实命令、已有文件和待生成文件。格式失败仅重做失败的输出 |
| [受托研发及补问](../domain-onboarding-service/EXECUTION.md#第二版研发委托) | 已签时区被重复上送，第一问携带内部编号。补问后调度授权中断。研发回报后主管一度没有被唤醒 | 事实查询、外部问答、工程审批、调度等待职责混用。已有限制公开投影、保留普通补问授权和登记等待唤醒的修订。还需证明无人提示也能继续 |
| [Task 到 Feature](../domain-onboarding-service/EXECUTION.md#研发工程计划和进度) | 独立测试 14 项全绿，冻结 SDK 仍拒绝升级声明。合入候选也被拒 | 测试证明了已测行为，交付门槛遗漏可安装性。把工程驱动中额外做的 SDK 检查纳入受托包正式合入条件。保留一般软件项目原有回归 |
| [交付与签收](../domain-onboarding-service/EXECUTION.md#研发交付与接入签收的边界) | 第一版已合入并回报，读取跟踪时 SQLite 锁冲突导致误取消。另一次发单成功，源端摘要缺失使下游误停 | 两个独立系统缺陷。已有读快照和源端暂缓修订。可恢复的存储与表达错误不能推导成业务取消，已生效的提交和发单要先对账 |
| [H2 退修](../domain-onboarding-service/EXECUTION.md#h2-退修与恢复) | `48e28a3e` 同一轮 **4 次工具请求**缺 `data.repair_of`。原指令只点名服务，拒绝原因混入授权。修复票绑定 `1e4805f3`，Feature 首稿仍用了 H1 的 `3f649adc` | 缺的是执行输入与明确诊断。已补字段提示、两类基线及重试历史。进一步由平台据原签收生成修复引用，拒绝相同无效写入，避免靠人抄编号 |
| [评审定位](../domain-onboarding-service/EXECUTION.md#交付评审证据与重试) | 两次把可以阅读的测试回执填作冻结引用。主管按摘要错误处理。另一次精确指出行号位置后，同步骤自动恢复 | 可读证据与可引用输入要分开。明确哪个字段、哪种来源、怎么核对。成功的局部恢复是保留现有重试机制的依据 |
| [原票复核和反例](../domain-onboarding-service/EXECUTION.md#原票签收和-h2-复验) | 已签收 `5fa740ce`，复核岗冻结输入仍为 `offered`。原九例没直接包含缺末列，需操作员另跑三例 | 发单与签收发生在不同时点。已补只读工具权限。下一步要在复核派发前冻结签收结果，并把退回反例作为必测项绑定新候选 |
| [试装、首单和回退](../domain-onboarding-service/EXECUTION.md#试点回退与文件核验) | 九例与额外三例通过，H2、H3 签署。试点阻断未核验的动态文件。撤回 H3/H2 后原试点又无法使用 | 文件摘要和实际下载已补校验。同一事项的恢复还要证明项目归属、回退状态及没有存量访问，不能按同名或删项目处理 |
| [取消与恢复](../domain-onboarding-service/EXECUTION.md#嵌套取消中的故障定位) | 早期规划未落根时不能停止，另一次工作流已停而主管仍在消耗 | 已增加对预留根和主管的核对。真实运行中 Task、已合入和已激活三条路径仍需分别取证 |

## 验收方法也需要调整

- 现场出现过人工提醒查询、补参数、核实测试命令、补充反例和派发恢复。它们帮助定位了缺陷，也掩盖了下一轮是否能独立完成。以后逐项标出业务决定、正常工程批准、故障诊断和人工救援。后两者只用于定位，不能计入自动流程通过。
- 申报的返工轮次、实际启动次数和同一轮工具调用是三个数。原现场第 5 轮累计启动 9 次，不能推导为 9 次 H2 失败。磁盘不足、模型限额和格式错误应各自统计，不应触发业务重签。
- 原现场只用于复现旧故障，当前处于暂停、未开放状态。恢复材料保留在本机。新方案经审查后先用固定回执和隔离仓库验证修复，达到[恢复条件](VERIFICATION.md)再决定是否进行真实长链。
