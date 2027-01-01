# 发现问题与归类

平台读取已提交的运行记录，认定问题，合并成事项，判断该改哪里，再由人决定怎样修。观察和诊断只读，不改变业务流程。

两者对每个项目默认开启，没有保存过这两项设置的旧项目也一样。操作员在「项目改进」里关掉后保持关闭。

| 模块 | 职责 |
|---|---|
| [`signals.rs`](../../../crates/core/src/workflow/improvement/signals.rs) | 一条记录对应零到多个信号。纯函数，不读存储，不看时钟 |
| [`observer.rs`](../../../crates/core/src/workflow/improvement/observer.rs) | 按事件编号推进，把同一原因的信号合并成一个事项 |
| [`evidence.rs`](../../../crates/core/src/workflow/improvement/evidence.rs) | 整理诊断能看到的事实，核对诊断引用的原文 |
| [`triage.rs`](../../../crates/core/src/workflow/improvement/triage.rs) | 规则归类、发起诊断、接收结论、执行操作员的判断 |
| [`links.rs`](../../../crates/core/src/workflow/improvement/links.rs) | 核对诊断给出的关联与更正，把同因的问题并成一组，同时改写双方 |
| [`repair.rs`](../../../crates/core/src/workflow/improvement/repair.rs)、[`handoff.rs`](../../../crates/core/src/workflow/improvement/handoff.rs)、[`routing.rs`](../../../crates/core/src/workflow/improvement/routing.rs)、[`handover.rs`](../../../crates/core/src/workflow/improvement/handover.rs) | 把平台类与流程类问题转交给持有源码的项目，无副作用重演转交参数校验，在单事务内按常驻授权路由本项目的问题，以及按源码项目的授权接收其他项目的问题；修复上线后持续观察 |
| [`receiver.rs`](../../../crates/core/src/workflow/improvement/receiver.rs)、[`discovery.rs`](../../../crates/core/src/workflow/improvement/discovery.rs)、[`coverage.rs`](../../../crates/core/src/workflow/improvement/coverage.rs)、[`sampling.rs`](../../../crates/core/src/workflow/improvement/sampling.rs) | 从源码项目推导接收策略、受预算约束地发现已注册平台调用、计算项目级预检覆盖视图，以及对独立观测任务抽样 |
| [`learn.rs`](../../../crates/core/src/workflow/improvement/learn.rs) | 把智能体类问题变成经验教训（经人逐条确认，或按项目的常设授权），并按用后的结果评判 |
| [`replay.rs`](../../../crates/core/src/workflow/improvement/replay.rs) | 把出问题的那一步还原成单步流程和一个用例 |
| [`runtime_evidence.rs`](../../../crates/core/src/workflow/improvement/runtime_evidence.rs) | 把领域服务集群导出的脱敏运行证据导入当前项目 |

同目录的其余模块负责改进请求本身，从接纳一直到采用和回滚。

| 模块 | 职责 |
|---|---|
| [`sources.rs`](../../../crates/core/src/workflow/improvement/sources.rs)、[`matching.rs`](../../../crates/core/src/workflow/improvement/matching.rs)、[`intake.rs`](../../../crates/core/src/workflow/improvement/intake.rs) | 保存触发来源，匹配项目策略，从已提交的证据接纳改进请求 |
| [`allocation.rs`](../../../crates/core/src/workflow/improvement/allocation.rs)、[`driving.rs`](../../../crates/core/src/workflow/improvement/driving.rs) | 一个请求持有的全部运行名额，以及提案、验证、采用、使用与反馈的推进 |
| [`diagnosis.rs`](../../../crates/core/src/workflow/improvement/diagnosis.rs)、[`evaluation.rs`](../../../crates/core/src/workflow/improvement/evaluation.rs) | 接收诊断结论；用封存的工作流输出和 Host 会话绑定核算能否采用 |
| [`adoption.rs`](../../../crates/core/src/workflow/improvement/adoption.rs)、[`release.rs`](../../../crates/core/src/workflow/improvement/release.rs) | 对当前项目选择推导一次可撤回的改动；观察经授权的外部发布动作 |
| [`platform.rs`](../../../crates/core/src/workflow/improvement/platform.rs) | 平台改动进入预先授权的交付流程并保留封存回执 |
| [`skill.rs`](../../../crates/core/src/workflow/improvement/skill.rs)、[`personal.rs`](../../../crates/core/src/workflow/improvement/personal.rs)、[`experience.rs`](../../../crates/core/src/workflow/improvement/experience.rs)、[`sharing.rs`](../../../crates/core/src/workflow/improvement/sharing.rs) | Skill 正文候选、个人方法、本项目经验分类与撤回、经评审版本的跨项目发布 |

## 信号

| 信号 | 认定依据 |
|---|---|
| `step_failed` | 步骤失败 |
| `handed_back` | 岗位以 `needs_manager` 交回主管协调，不算步骤失败，也不计入经验教训的好坏 |
| `delivery_rejected` | 步骤以 `upstream_defect` 失败，即上游交付不达标 |
| `result_unknown` | 步骤停在 `needs_reconciliation`，或核对被拒 |
| `rework` | 主管退回重做。引用了规则编号时，按编号分别成项 |
| `independent_check_failed` | 独立校验在返工前记录了未满足的验收条件 |
| `call_refused` | 岗位在会话里调用平台工具被拒 |
| `tool_failed` | 岗位读写文件失败。同一工具、同一错误累计三次才立项 |
| `redone` | 返工后的交付与返工前逐字节相同 |
| `stalled` | 平台判定主管不再推动流程，`run_state` 为 `needs_attention` |
| `platform_fault` | Host 后台任务遇到可重试的内部错误 |
| `operator_stepped_in` | 静默流程里出现操作员命令 |
| `resubmitted` | 原会话内重交。只计数，不立项 |

`tool_failed` 目前只认得 Pi 的工具结果格式。

信号编号由项目、信号种类和证据编号算出，同一段记录读多少遍结果都一样。合并键是“信号种类 + 位置 + 错误形态”。主管退回时若没有可识别的规则编号，额外按工作流实例区分，缺实例时按原始决定区分。避免不同业务的同名步骤共用一次诊断。已有事项和证据编号保持原样。错误形态只保留错误码、规则编号和去掉引号内容、路径、数字的报错文字，所以申请删除后不会留下客户内容。

改进流程自己产生的运行不算业务，不会引出新的事项。会话里的文件工具失败，按所在轮次找到所属流程后再判断。

## 导入生产运行证据

领域服务集群不在 Runtime 内改进自己。Control 按页导出脱敏事实，操作员核对来源和页摘要后，用 `devdesk-host --role import-rsi` 导入离线的开发数据集。入口是 [release/feedback.rs](../../../crates/host/src/cluster/release/feedback.rs) 的 `import`，它调用两个函数：

- `Engine::import_runtime_evidence` 核对来源、页摘要、证据链和游标连续性，每页最多 64 条。证据、来源游标 `runtime_source_cursor`、信号、事项和命令回执在一次提交中写入。项目暂停观察时拒绝导入。同一页重复导入返回原回执。
- `Engine::propose_runtime_change` 只在传入 `--proposal` 时调用。它要求候选引用已导入的失败证据，记录一条待审的 `runtime_change`，权限固定为 `development_only`。

证据位置写成 `runtime:<位置摘要>`，与本地步骤分开计数。失败事件只映射到 `step_failed`、`delivery_rejected`、`result_unknown` 和 `platform_fault`，成功事件计为正常使用。导入本身不授权诊断、采用或部署，产生的事项仍按项目自己的诊断设置处理。操作步骤见[运行时运维](../../runtime/operations.md)。

## 游标与归档

`improvement_watch:<项目>` 记录读到的事件编号。有新信号，或积累了 500 个事件才写入，所以空闲项目不会被观察器自己的提交唤醒。归档会移走会话记录，因此先读完再归档。积压较多时分几轮读，读完之前不归档。

已有运行历史的项目第一次由带观察的 Host 打开时，`begin_observing` 把游标放在当前事件，只看以后发生的事。旧问题多半已经处理过，逐条诊断只会消耗模型额度。新建项目没有历史，从第一个事件读起。观察关闭后再打开，也从打开的时刻开始，关闭期间的记录不补读。

每个事项有一个项目内的编号，按发现的先后从 1 递增，立项后不变，页面显示为 `#编号`。`improvement_numbers:<项目>` 记录用到的最大编号，与新事项在同一次提交里写入。功能上线前已有的事项由 `begin_observing` 按首次出现的时间补上编号，只补一次。列表和详情里的 `linked` 带上关联事项的编号，页面据此跳到那个事项。

读不出的记录只跳过它自己。整页连续五次失败才跳过这一页。跳过的内容都写在 `missed` 里。

## 事项状态

| 状态 | 含义 |
|---|---|
| `counting` | 次数还不够立项 |
| `observing` | 已立项，尚未归类 |
| `diagnosing` | 诊断正在进行 |
| `classified` | 已归类，需要修复 |
| `undiagnosed` | 诊断没有完成，`blocked` 写明原因 |
| `ignored` | 不处理。由判断得出时写明理由。被后来的诊断更正时，`corrected` 写明理由和由哪条问题承担，原结论保留 |
| `repairing` | 已转交修复，还没有上线 |
| `watching` | 修复已上线，等同一位置正常工作 |
| `closed` | 同一位置正常工作了 3 次，或由人结束 |

没有转交、由人直接在源码里修好的问题，在「查看证据 → 标记为已修复」写明版本或提交，同因的问题一起进入 `watching`。观察中、已归类和诊断未完成的事项都可以这样标记，已被改进请求认领的不行。

判断过的事项再次出现只增加次数，不会重新诊断。结束后又重新判断的事项，下一次修复另算一轮。`watching` 和 `closed` 的事项在上线之后又出现，就回到 `classified`，并在 `repairs` 里记下没有根治的那次修复。同因的一组问题一起重开。

## 在工作台查找诊断

在「工作与待办」切换到「系统改进」可按项目查看执行。接入和研发项目的侧栏也有「系统改进」。先看「问题与诊断」中的待处理事项，打开「诊断历史」核对每次判断及证据。已有新判断时保留第一次失败的回执。需要排查时，打开「执行记录与诊断结果」，从对应步骤进入讨论、工具调用或冻结输入。在「改进与验证」查阅转交、采用、效果与策略冲突。

执行按根工作计数，问题按项目内的事项计数。工作流完成后，诊断仍可能因为原文引用不符而被拒。实际修复 Feature 和用于观察采用效果的业务仍在业务工作中。旧版未声明系统改进页面的包继续使用项目设置中的合并入口。

## 归类

外部服务的错误码归“外部”，平台自身的内部错误归“平台”，由规则直接决定。其余由项目选定的专用 Agent 做只读诊断。

- 同一项目一次只诊断一个事项。默认新建的项目允许在业务运行期间启动只读诊断。同一问题十分钟内不再出现就可排队，持续出现则从首条信号起满二十分钟也可排队，当前页优先最早出现的问题。旧项目和关闭 `background_diagnosis` 的项目仍要求十分钟内不再出现且项目没有活动会话。两种方式都要求开启观察和诊断，遵守原有项目模型、凭据和只读权限。
- 项目没有流程在运行时，由后台维护任务接着归类和诊断：有新事件就做，没有时每 30 秒看一次。
- 诊断必须引用原文，平台逐条核对。对不上就退回重来一次，再不行就留给操作员。
- 证据不足时，诊断必须答“未定”。
- 诊断默认用平台固定的 DevDesk 管家组合（Codex + GPT-6.3 Astra High），取其最新修订，不跟随项目的岗位配置。未登录或额度不足时等待并说明原因，不换模型。项目操作员可以在「项目设置 → 系统改进配置 → 问题诊断 Agent」选择专用修订并保存。选择范围独立于业务岗位。用 `diagnosis_agent_ref` 指定组合，平台为该组合发布新修订后自动使用新修订，旧项目的 `diagnosis_runtime` 继续按原有授权组合解析。恢复平台默认时清除两个字段。诊断使用独立 Agent，只有诊断技能和只读工具。组合不可用时不降级。
- 建立工作流前，核对配置、凭据、安装镜像和只读权限。等待原因写在 `observing` 事项的 `blocked.state`，包括 `waiting_configuration`、`waiting_credentials`、`waiting_runtime` 和 `waiting_quota`。按项目诊断设置重检。已进入执行的请求沿用冻结绑定和原有限额恢复机制。若执行最终失败，保留原错误和执行编号，操作员可在同一事项上点“重新诊断”。

诊断收到的证据先去掉引号内的非程序名称、五位以上的数字、邮箱，以及二十位以上字母数字混排的密钥和摘要。调用参数只给字段名和程序用的取值，涉及账号、口令、电话的字段不给值。

没有加引号的叙述会保留，例如主管写的退回理由，其中可能提到客户名称。操作员在 `view=finding` 的 `bundle` 里能看到诊断收到的全部内容，转交前应当看一遍。

诊断使用的授权来自项目偏好 `diagnose`，不是操作员委托。它只能读取，不能采用或发布任何改动。

## 关联、同因和更正

合并键只能认出同一位置、同一错误形态的重复。同一根因表现成几条不同问题时，由诊断判断。

- 诊断的 `others` 列出本项目其他未结束的问题，含编号、位置、错误形态、首末时间、状态和已有结论，文字同样先脱敏。
- 结论的 `links` 写明关系：`same_cause` 同一根因，`triggers` 由本问题引起，`triggered_by` 引起了本问题。`corrections` 指出先前判错的问题。
- 平台只接受 `others` 里有的编号，每条只写一次。更正只能指向已关联、由诊断或规则得出且尚未开始修复的结论。操作员的判断不会被更正。不能判定类别时不能归为同因，更正者自己必须需要修复。
- 双方的关联、同因组和更正在一次提交里写入。同因且还没有结论的问题直接采用这次的结论，不再单独诊断。先有的问题正在修复或观察时，它自己只记关联；新的同因问题则加入那次修复，随它一起上线、关闭和复发。同一根因正在修复时，不会再立第二次修复。
- 重新诊断或操作员改判后，问题离开原来的组，它先前作出的更正随之撤回。被更正的问题在真正原因上线后又出现时，重新打开。
- 自动转交只交给持有源码并已授权的那个项目。旧格式的授权保留原样，但不再自动转交，需要操作员按当前配置重新授权。
- 诊断期间对方状态变了，已不符合更正条件时，只记关联。
- 转交内容的 `members` 带上同因的全部成员。转交、上线、结束和复发对整组生效。自动关闭仍按每条问题自己的位置计数，因为一处正常不能证明另一处也正常。
- 同因问题正在修复时，平台不会自动再立一次项。
- 「等您处理」的“重新归因”把诊断得出的结论逐条送回诊断，人工判断过的不动。重新诊断的问题先退出原来的组。

## 修复

未启用自动立项时，操作员按下述步骤确认修复。已授权本地自动立项时，后台在诊断后检查项目偏好、调度方式、委托修订和故障来源。仅对授权后的新问题建立请求，和事项的 `repair` 关联一起提交。已命中失败策略的信号通过步骤执行记录查找原请求，未达到阈值或有歧义时不另派源码任务。

**问题和源码不在同一个项目时**，按源码项目的同一份授权自动移交，由 [`handover.rs`](../../../crates/core/src/workflow/improvement/handover.rs) 处理，Host 的定时维护负责在两个项目之间传递：

1. 发现问题的项目须开启自动发现和自动诊断。源码项目按仓库确定，连接了同一仓库的项目有多个时不移交。
2. 源码项目须处于 `agent-auto`，授权与当前配置一致，问题晚于授权。只覆盖目录检查的授权不接收其他项目的问题。
3. 两个项目各自提交。同一问题的同一轮始终得到同一条改进请求，中途停机后重做也不会重复立项。
4. 事项的 `repair.by.kind` 记为 `source_grant`。改进请求停止时，事项转为 `repair_blocked`。已采用并有使用和反馈证据时，事项转为 `watching` 并写入证明。源码项目没有发布委托时，交付后记 `repair.delivered`，事项列入待处理，由操作员上线后填写版本。操作员手工移交的事项也按此更新。

移交内容与人工移交相同，都先脱敏，但不再有人在移交前查看。同一 Host 的项目属于同一个组织，不同客户须分开数据集。

自动立项不授予发布权限。只有具备采用、实际使用和提案方反馈证据的自动关联请求才能启动后续观察，单有源码交付不足以开始计数。

**平台类和流程类**交给持有源码的项目。

1. 平台确定源码项目，不让人选。平台类问题归平台仓库，地址写在 `Cargo.toml` 的 `repository`。流程类问题归所属包在 `domain.json` 的 `source.repository` 声明的仓库。`view=source_projects` 返回连接了该仓库的项目，找不到或有多个时说明原因。声明只用来找项目，不代表授权。旧偏好 `repair_project` 不再使用。`view=receiver` 按该项目采用的流程给出一条现成策略，或说明还缺什么。首次转交时，页面用操作员的确认保存并启用它。也可以手工写一条源码交付策略：`matching.sources` 只含 `finding`，`platform` 写明立项对象和交付流程。这样的策略不需要 `failure_step` 和 `failure_code`。
2. 操作员在事项上核对 `repair.issue`，即脱敏后的问题说明和证据，然后用 `workflow.improvement.experience` 把它交给那条策略。接收方核对摘要、策略版本和类别，产生一条改进请求。提案固定由平台的管家组合完成，未登录时请求保持等待并在 `wait` 说明原因，交付后的反馈也一样。同一问题的同一次修复只会产生一条，以第一次受理的内容为准：来源项目没来得及记录、问题内容又变了时，再次转交返回原请求和当时受理的摘要，来源按它记录，新内容不算已受理。
3. 平台在请求里附上必须遵守的要求，例如修改内置配置要形成新修订。流程类多几条：只改源文件，规则同时写进岗位技能和检查，业务验收规则不写进技能。
4. 交付到分支为止。合并、发布和重启由人决定。
5. 修复上线后，操作员填写版本或提交，事项进入 `watching`。

接收项目选择 `agent-auto` 时，主管在同一预留实例上提交动态交付计划。复杂工具映射、绑定子流程或发布证据依赖包内操作时，主管可以在 `workflow.start` 的 `inputs.plan` 中明确指定 `from_delivery: true`，并提供 `reason`、`nodes` 和原结果生产者 `result`。每个 `compose_catalog.delivery_operations` 操作对应一个同名 `key`，可用 `dependencies` 追加依赖，至少一个 Agent 节点须给出本次目标的 `task`。Host 依据冻结的委托确定包版本，保留原输入、工具映射、子任务绑定、审批和结果校验。主管提交的原始方案和实际运行版本分别留存。普通自由规划没有这项包委托。

委托整个阶段时，主管得到的调用参数按阶段中所有步骤判断是否需要 `include_human`。有人工节点时仍须等待对应版本和产物的真实签核。

平台不能证明“没有再出问题”，只能数同一步骤或同一工具正常工作的次数。停顿、内部错误这类没有对应步骤和工具的问题，不会自动关闭，由人结束观察。

**智能体类**形成经验教训。平台按诊断的建议给出草稿，写明是哪个岗位、依据哪些经验快照。操作员改写并确认后才保存和启用，此前不会提供给任何岗位。操作员也可以在诊断设置里授权一次（`auto_learn`，默认关闭）：之后草稿按诊断的原文直接启用，好坏仍按用后的结果评判，有害的自动停用；同一问题在记过经验后复发，说明经验不管用，不再自动补记，留给人判断。模型自报的置信度和引用数量不作为生效依据。

- 岗位的某次执行用过的经验教训，在该步骤被退回或因自身原因失败时记为有害，它自己办结且整条流程也办结时记为有用。外部服务造成的失败、取消和已被清除的执行不计好坏。主管没有自己的步骤，它用过的经验教训按所管流程的结果判断：流程办结记为有用，取消不计好坏。
- 用过五次以上且有害占四成，自动停用。操作员可以随时停用、恢复或退役。

**只重放一步。** `view=replay` 按事项或步骤执行编号，给出只含这一步的流程和它的冻结输入。把它登记为评测流程，就能用现有的配对评价比较改前与改后。权限固定为只读。读写工作区、按引用读取其他产物、读取原始材料，或当时用过工具的步骤不能重放，会写明原因。一次比较还需要另一份同类材料和一个原来通过的任务，平台只提示，不编造。

提案与评审用同一个模型族时，策略必须规定由人确认采用。实际评审的模型身份、独立角色、会话、轮次和只读权限仍须核验。封闭的配对测量中若 Agent 请求人补充事实，平台记录 `improvement_input_requested` 并中止测量，不向评测引入额外输入。普通工作和诊断保留澄清入口。

## 验证

题库在 [`tests/rsi/bank.json`](../../../tests/rsi/bank.json)，评分用 [`scripts/check/rsi_score.py`](../../../scripts/check/rsi_score.py)。真实模型的诊断由 [`tests/live/rsi_diagnosis.py`](../../../tests/live/rsi_diagnosis.py) 运行，会消耗 GPT 额度，不在常规检查里。

## 源码转交与交付调度

接收方返回当前项目选择 `selection_ref` 和已授权选择 `authorized_selection_ref`。配置和授权不匹配时，转交页要求重新核对。保存启用中的平台策略时，调用方可提交预览的 `selection_ref` 和策略修订。配置已变化时返回 `revision_conflict`。已登记的同一转交沿用原记录。显式团队反馈和新转交校验当前项目选择，并在提交时复核目录时钟。

平台策略只规定允许交付的工作流。新交付在该授权下使用项目调度和岗位。相同授权重复保存不改变策略修订。仅切换兼容项目选择后，已启动的交付可沿用原授权核算。授权连续性的下界由服务端记录，停用后重新启用不能恢复旧资格。已登记但未启动的任务和未接纳的规划不享有这个例外。

全自动模式先把 `delivery_planning` 与不可变规划请求、主管和预留实例一起写入。在原主管的有效租约下，接纳时核对工作归属、授权、项目选择、领域包、材料及交付来源。保留基线的评审、返工和人工确认要求。接纳后 `delivery_scheduling` 记录实际配置和岗位，`delivery_receipt.workflow_ref` 指授权基线，动态版本另记在 `actual_workflow_ref`。发布及重启审批仍然独立。旧记录缺少这些字段时不得从当前设置反推。
