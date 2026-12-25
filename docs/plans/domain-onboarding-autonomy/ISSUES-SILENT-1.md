# 静默实例第一轮：问题清单与解决状态

2026-12-23 流程结束后，对照代码逐条复核了[验收报告](REPORT-SILENT-1.md)里的 34 个问题。**结论比报告严格：34 个问题当时的情形都已修好，但按标准 1 的口径，只有 10 个算彻底解决。** 其余 24 个还有同类情形没有覆盖，换一个业务或换一个时机仍可能再停下。复核还发现 11 个报告没有写到的缺口。

复核方式是读代码和测试，没有运行测试。标“推断”的没有找到直接依据。解决办法见[第二阶段计划](PLAN-2.md)，表中的 T 编号指其中的工作项。

## 按五条标准

| 标准 | 本轮 | 修复后的预计 | 还差什么 |
|---|---|---|---|
| 1. 不再出现，或主管能处理 | 不满足 | 仍不满足 | 新的项目对在受理时查不出研发入口未授权（T1）；主管自己的轮次遇到普通模型错误就停（T2）；上线前没核实的事项会丢（T6） |
| 2. 同样的校验只做一次 | 不满足 | 仍不满足 | 研发侧不核对试装证据是否齐全，缺了要在接入侧重跑公开用例；契约连续比对两次；构建因别的原因被拒时留验会重跑（T5） |
| 3. 首次成功 | 不满足 | 部分改善 | 有些检查规则生产岗位看不到（T5、T9）；构建一次只报一类缺项（T5） |
| 4. 主管处理事件和审批 | 审批满足，处理事件部分满足 | 审批满足，处理事件仍部分满足 | 主管判断不该返工时没有可用动作；不能重做证据不全的构建（T4） |
| 5. 额度恢复后继续，换模型后可续 | 不满足 | 换模型满足（测试验证），自动恢复部分满足 | 步骤刚开始就被限额，会自动续跑；做到一半被限额，要主管再花一轮重试，并计入重试次数（T3）。没有真实的自动恢复证据 |

## 已彻底解决（10 个）

原因已消除，同类位置查过，有测试覆盖原来的失败情形。

| 编号 | 问题 |
|---|---|
| S1 | 没有时限的委托被判为失效 |
| S6 | 等待命令不认委托编号和步骤名 |
| S8 | 计划骨架与权限约定互相矛盾 |
| S11 | 静默时待签核没有通知任何人 |
| S14 | 把上一道评审算成产出人 |
| S16 | 没有回归配置时把责任错指给计划 |
| S21 | 执行镜像没有搜索程序（只对使用新沙箱定义的项目） |
| S22 | 公布了 SDK 目录却不许读 |
| S23 | 两侧计算包指纹的方法不同 |
| S29 | 缺验收回执时没有说明后果（只有格式测试，较薄） |

## 当时的情形已修，同类仍会出现（24 个）

“影响”分三档：**停**，静默流程会停下等人；**错**，会得出错误结论；**慢**，多花一轮或多一次重试。

| 编号 | 已修好的 | 还没解决的 | 影响 | 计划 |
|---|---|---|---|---|
| S2 | 委托上写明受阻原因 | 只覆盖接单那一步。任何服务步骤失败满 6 次（约 15 分钟）仍会撤销整条申请，平台自己的缺陷也一样 | 停 | T4 |
| S3 | 识别框必须是 0–1 的比例 | 只查输出和答复的格式，确认页面用的数据没有查 | 慢 | T9 |
| S4 | 8 种材料操作会说明缺哪个参数 | 其余操作仍是笼统报错 | 慢 | T9 |
| S5 | 草稿可以只传改动 | 草稿按执行编号保存，重试后从空白开始；解析不了的 JSON 不保存 | 慢 | T9 |
| S7 | 计划阶段超时会自动换任 | 换任后再超时就停。项目里已有“单轮时限”设置（默认 30 分钟），计划阶段没有用它，仍是 600 秒 | 停 | T2 |
| S9 | 依赖自动补齐，格式错误一次列全 | 计划只能整份重交；内容性错误仍一次报一个（推断） | 慢 | T2 |
| S10 | 停机丢失的一轮会自动换任 | 主管自己的一轮因普通模型错误失败（例如 S15 的断线）没有任何恢复，第一次就停 | 停 | T2 |
| S12 | 仓库自动接入 | 建工作区失败时步骤仍会无声等待；带工作目录导入的项目可能被误报“没有接入仓库” | 停 | T11 |
| S13 | 基线步骤接受“未配置回归” | 另一个测试预检流程仍只认退出码 0。修复时把旧版工作流从服务清单里替换掉，升级后在途的旧流程会失去业务澄清等服务 | 停 | T7、T11 |
| S15 | 断线原因写进步骤，一次重试即可 | 只对只读岗位有效。写代码的岗位断线仍记为结果未知 | 慢 | T3 |
| S17 | 材料操作的回执格式公开并校验 | 其他平台操作（如读写状态）的假回执仍能通过本地测试 | 慢 | T9 |
| S18 | 公开样例会放进研发项目 | 只在首单里出现的样例文件不会放进去 | 慢 | T9 |
| S19 | 中断后主管可以恢复开发步骤 | 岗位只要配有领域工具，即使没有调用过，仍要人处理 | 停 | T3 |
| S20 | 纯文本交付旁多余的说明不再退回 | 对象类交付旁多余的说明仍要重交 | 慢 | T9 |
| S24 | 按结构识别置信度清单 | 契约有两个对象清单、又没指明主表时，页面和判定程序会选不同的表，仍会误判留验 | 错 | T8 |
| S25 | 留验不通过会给出字段名 | 服务主动拒绝时只给第一处，也没有数量 | 慢 | T8 |
| S26 | 委托里带留验答案会被拒 | 数字、短于 4 个字符的值不查；回答研发追问时完全不查 | 错 | T8 |
| S27 | 旧版权限脚本可以识别 | 只登记了脚本。改一句能力说明或清单字段，在途流程仍会读不出来 | 停 | T7 |
| S28 | 只读过数据的步骤可换模型继续 | 与 S19 相同，配有领域工具的岗位除外 | 停 | T3 |
| S30 | 试装可以重启两次 | 重启记录和其他缺项同时出现时，仍会判成交付缺陷。报告写的“漏做重启”在研发侧也不会被发现 | 慢 | T5 |
| S31 | 更正发给所有受影响的步骤 | 返工开始后才给出的更正到不了已建立的步骤；走“明确评估”的返工会丢掉原文。没有对应测试 | 慢 | T4 |
| S32 | 可以如实写“未核实” | **这些事项之后没人核对。** 验收说“交给交接步骤”，交接步骤却收不到清单，平台关闭流程时也不检查 | 错 | T6 |
| S33 | 上线步骤收到平台的核对结果 | 没有测试 | — | T6 |
| S34 | 首单各项比对结果写进凭据 | 首单答复与签署的不一致时只是记录，不会拦下。没有测试 | 错 | T6 |

## 复核新发现，以及一直没解决的（11 个）

| 编号 | 问题 | 影响 | 计划 |
|---|---|---|---|
| N1 | 受理预检不查“研发项目是否已向本接入项目开放入口”，网页上也没有提前授权的地方，只有流程停在授权步骤时才出现。静默流程会在 H1 之后停下。**本轮没遇到，是因为验收脚本提前代办了** | 停 | T1 |
| N2 | 主管判断不该返工、又没有别的动作时，想等待会被拒，反复唤醒 4 次后停下。S30 只消除了那一次的诱因 | 停 | T4 |
| N3 | 验收步骤失败、原因是构建凭据不全时，主管不能要求重做构建 | 停 | T4 |
| N4 | 升级平台自带的领域包后，在途流程要人重新授权服务，哪怕服务接口没有变 | 停 | T7 |
| N5 | 研发侧签发试运行回执时只看用例是否通过，不看页面核对、重启核对做没做。缺项到接入侧构建才暴露，公开用例因此跑两遍 | 慢 | T5 |
| N6 | 留验不达标时，构建已经算出其他缺项，却只报留验 | 慢 | T5 |
| N7 | 留验已通过、构建因别的原因被拒，重试会再跑一遍留验 | 慢 | T5 |
| N8 | “写入完成后再重启核对”和“至少一条公开用例真实调用识别引擎”两条规则，只有检查方知道 | 慢 | T5 |
| N9 | 平台自己执行的步骤完成后，要主管用一轮推理接纳，每步约 90 秒 | 慢 | T10 |
| N10 | 技术探索等待授权时不说明缺哪项，也不标记需要人 | 停 | T11 |
| N11 | 材料扩展缺少依赖程序时，报成参数错误 | 慢 | T11 |

## 第二阶段的解决结果

下表的测试在 2026-12-24 的全量测试里实际运行并通过。N8 只有技能内容核对，没有行为测试。

| 编号 | 怎样解决 | 测试 |
|---|---|---|
| S2 | 平台或环境错误不再撤单，按增大的间隔重试 | `a_platform_error_never_cancels_the_request`、`a_refused_step_is_retried_with_growing_pauses_before_its_work_is_stopped` |
| S3 | 确认页面与输出共用一个识别框校验 | `a_confirmation_page_takes_the_regions_a_result_takes_and_no_others` |
| S4 | 一张表声明全部材料操作的必填参数，说明和报错都由它生成 | `every_operation_names_the_parameters_it_lacks_and_what_each_is_for` |
| S5 | 重试接着上一次的草稿改 | `a_retry_goes_on_from_the_draft_of_the_attempt_before_it` |
| S7 | 规划使用项目的单轮时限，超时持续换任 | `planning_uses_the_projects_turn_limit_and_can_still_be_renewed`、`a_planning_manager_that_ran_out_of_time_gets_successors_until_a_person_is_needed` |
| S9 | 被拒的计划按节点更正，不用整份重交 | `a_refused_plan_is_corrected_by_node_without_resending_it` |
| S10 | 主管的轮次因模型错误中断后自动换任，有进展就清零计数 | `a_manager_cut_off_by_its_provider_gets_a_successor`、`progress_resets_the_successor_count` |
| S12 | 建工作区失败会写明原因，带工作目录导入的项目算已接入 | `a_working_copy_that_could_not_be_made_stops_the_step_with_the_reason`、`a_project_imported_with_its_working_copy_counts_as_connected` |
| S13 | 测试预检接受“未配置回归”，发布过的流程不会从清单里丢掉 | `a_project_without_a_regression_passes_its_preflight`、`test_a_released_workflow_revision_is_never_dropped_from_a_list` |
| S15 | 写代码的岗位断线后在原工作区继续 | `an_implementer_whose_connection_broke_continues_in_its_workspace` |
| S17 | 所有平台操作的假回执都按真实格式核对 | `business_receipts_have_the_shape_package_tests_are_held_to`、`a_file_and_a_call_have_the_shape_package_tests_are_held_to` |
| S18 | 首单样例也放进研发项目，留验文件不外发 | `the_first_order_never_names_a_file_of_the_hold_out` |
| S19、S28 | 按实际调用过什么判断能否重做，不再看配了什么工具 | `an_unused_domain_tool_does_not_need_a_person`、`a_step_that_called_something_outside_is_reconciled_instead_of_resent` |
| S20 | 对象类交付旁多余的说明会记录并忽略 | `a_remark_beside_an_object_delivery_is_noted_and_left_out` |
| S24 | 主表的选择规则只有一份，多个清单时必须写明 | `a_contract_with_two_lists_must_name_its_table`、`test_the_main_table_is_the_one_the_page_shows` |
| S25 | 拒绝时列出全部不符字段和数量 | `test_a_refused_hold_out_names_every_differing_field_and_how_many` |
| S26 | 答复追问、数字和短文本都查留验答案 | `an_answer_to_a_question_never_carries_a_holdout_value`、`a_short_or_numeric_answer_is_found_by_its_field` |
| S27 | 能力说明改字后，在途流程仍可读 | `a_reworded_capability_does_not_break_a_running_plan` |
| S30 | 缺项各有责任方，属于平台的不怪交付 | `a_platform_gap_beside_another_never_blames_the_delivery` |
| S31 | 后来的更正会送到已建立的步骤 | `a_later_correction_reaches_steps_that_already_exist` |
| S32 | H2 留下的未核实项不答复就不能交接 | `an_item_left_open_at_h2_blocks_the_hand_over_until_it_is_answered` |
| S33 | 上线步骤收到 H2 签署和线上基线 | `the_rollout_step_receives_the_h2_signature_and_the_live_baseline` |
| S34 | 首单答复与签署不一致时不交接 | `a_first_order_with_other_answers_is_not_handed_over`、`each_answer_of_the_first_order_is_compared_with_the_signed_one` |
| N1 | 受理时查研发入口和授权，提交人在申请页一次授权 | `a_silent_request_without_a_published_entry_is_refused_before_it_starts`、`an_interactive_request_defers_the_same_entry`、浏览器用例 `silent-delegation.spec.ts` |
| N2 | 主管可以写明理由后停下 | `a_manager_that_disputes_a_rework_stops_with_its_reason` |
| N3 | 验收缺构建凭据时可以重做构建 | `missing_build_evidence_lets_the_manager_repeat_the_build` |
| N4 | 自带包升级、接口没变时沿用授权 | `a_builtin_upgrade_with_the_same_contract_keeps_its_bindings`、`a_changed_contract_still_waits_for_the_operator` |
| N5 | 研发侧签发回执前核对全部试装凭据 | `a_checkpoint_without_its_restart_check_is_refused_on_the_developers_side` |
| N6 | 留验结论与其他缺项同时给出 | `a_missed_holdout_is_reported_with_the_other_gaps` |
| N7 | 已得出的留验结论会保存复用 | `a_passed_holdout_is_not_run_again`、`a_fault_free_delivery_runs_each_check_once` |
| N8 | 两条规则写进开发技能的新修订 | 技能内容由 `check-defaults.sh` 核对，没有行为测试 |
| N9 | 确定性步骤由平台接纳 | `a_tool_step_that_meets_its_rules_needs_no_manager_turn`、`a_tool_step_that_misses_a_rule_still_wakes_the_manager` |
| N10 | 技术探索写明缺哪项授权并标记需要人 | `invalid study proposals stay with the analyst and never reach child admission`（含没有授权的情形） |
| N11 | 缺少依赖程序归为外部依赖故障 | `test_a_missing_or_silent_tool_is_an_unavailable_dependency` |

### 续跑和全量测试中新发现的

| 编号 | 问题 | 处理 |
|---|---|---|
| N12 | 恢复出来的副本仍打开原来那一轮的项目 | 已修：`relocate.py` 改写路径，改不全就拒绝恢复。`test_acceptance.py` 有两条用例 |
| N13 | 核对步骤时平台自己出错，就永久判为“只能由人重试”。静默流程里没有人，所以停住 | 已修 `8850df95`：按实际调用记录判断能否重做，主管可以再核对，次数受步骤重试额度限制。`a_check_that_failed_by_itself_does_not_take_the_retry_from_the_manager` |
| N14 | 平台命令被并发改动拒绝后，用同一编号重试会永远失败 | 已修 `e8e25f36`：`a_verdict_refused_by_a_concurrent_change_is_given_again` |
| N15 | 项目选用接入流程 16–18 时，申请页退回旧表单，没有仓库选项。原因是页面手写了一份版本名单 | 已修：改按版本号判断。浏览器用例“接入服务沿用项目显式选择的服务入口和规范” |
| N16 | 刷新或打开自定义角色、能力、智能体的链接时，页面在目录返回前只问平台，得到“不存在”，丢掉选中项和未保存的草稿 | 已修 `1a171495`：平台没有就问各个领域包，读不到的包如实报错。`a record no list has shown yet is looked for in every package` |
| N17 | 共享列表不跟随别处提交的配置变更，每个包和项目的首次读取都多读一遍 | 已修 `8190ccee`、`1a171495`。`configuration_query_cache.mjs` 有三条用例 |
| N18 | 仓库接入后，项目设置可能仍显示“待接入” | 已修 `1a171495`：页面状态不走配置缓存 |
| N19 | 新数据集第一次准备时，验收脚本没有启用领域包；预检缺一个参数；提交触发的流程启动被算作人工介入 | 已修：`test_acceptance.py` 有对应用例 |

第二轮静默实例（`silent-2`，12-24）运行中新发现的问题：

| 编号 | 问题 | 结果与证据 |
|---|---|---|
| N20 | 代码评审驳回后，平台给主管的现成动作指向“封存工作区”这个工具步骤（流程定义的返工入口就是它）。代码没人改，封存又因源版本已推进而失败，被记成“结果未知”，核对也得不出结论。主管只能反复重试，然后停下 | 阻断，已修 `1ab19dca`：返工默认退给最近的岗位或子流程，工具步骤作为目标会被拒绝并写明该退给谁。封存在写入前就被拒时记为未生效，核对也给同样结论。`a_rejected_review_goes_back_to_the_author_and_not_to_the_tool_that_sealed_the_work`、`a_checkpoint_of_an_older_source_is_refused_as_not_applied` |
| N21 | 处理器发起确认时没带 `schema`，平台按内部错误拒绝。本地检查没有这条规则，26 项自测全过。候选核验报告只写“服务步骤未完成”，评审据此猜错了原因 | 一次不必要的误导，已修 `a8424698`：省略时取契约里同一角色的 `answer_schema`，缺什么写明什么，SDK 本地检查用同一条规则。候选核验写出真实原因，留验仍不透露。`a_question_without_its_schema_takes_the_declared_one_or_says_what_is_missing`、`a_trial_tells_the_cause_a_caller_is_not_told` |
| N22 | 验收记录器把回复里引用的旧失败算成新的拒绝 | 只影响统计，已修：`test_a_refusal_keeps_its_code_and_never_the_arguments` |
| N23 | 契约用 `ui.interaction.cells` 把待确认格命名为 `cells`，而处理器习惯把全部格放在 `cells`、待确认格放在 `keys`。页面因此没有一个可改的格，候选核验只报“可修改的格与待确认的格数量不同”，看不出该改哪里 | 评审驳回一次，已修。平台兼容这种写法：`cells` 里没有一项带 `key` 而 `keys` 存在时，待确认格就是 `keys`，页面、页面核对、质量统计、平台和本地检查用同一条规则。两处都不成立时，在发起确认时就指出是哪一项。`test_all_cells_under_the_named_list_leave_the_doubts_in_keys`、`the_cells_to_confirm_are_the_list_the_contract_names` |
| N24 | 排空更新时，正在运行的一轮在等平台调用返回，而排空停掉了处理平台调用的循环，两边互等。实测停了 9 分钟，取消排空后立刻恢复 | 阻断更新，已修：排空期间继续处理运行中那一轮正在等待的调用。`drain.rs` 与 `scheduler.rs` 有用例 |
| N25 | 返工预览只返回一个指纹，提交却还要三个版本号。主管照预览提交，连续两次被拒为“版本已变化” | 每次返工多两次拒绝，已修：预览直接返回可以照抄的提交调用 `next` |
| N26 | 主管等待事件的工具声明最长 3600 秒，平台预算只许 1800 秒，按声明填就被拒 | 每个主管一次拒绝，已修：超过预算的按预算计。`a_wait_longer_than_the_budget_ends_with_the_budget` |
| N27 | 研发回报交付后约半分钟，读取申请返回 `storage_busy`（`database is locked`）：有一处在服务记录库的写锁里做了 5 秒以上的工作，另外两个调用等锁超时 | 一次，平台自己重试成功，流程没受影响，本轮结束后已修。原因：`runner.rs` 执行服务的“流程”动作时，把整次调用放在写锁里，平时 1 秒多。现在先记下要做的动作，在锁外执行，再用一次短写入记录结果；记录结果时遇到锁占用就重试写入，不重做动作。申请在执行期间被取消时，已经启动的流程仍会记到申请上，不会漏掉。等待中的确认每 5 秒核对一次，也移到了锁外。有人答复确认时的核对仍在锁内，因为它必须和答复一起生效。写事务超过 1 秒时 Host 日志会写明是哪一处。`others_write_the_ledger_while_a_workflow_effect_runs`、`others_write_the_ledger_while_a_pending_decision_is_checked`、`what_an_effect_started_while_its_request_is_cancelled_is_still_listed`。真实流程尚未验证 |
| N28 | 上线稿有几个字段必须照抄受测候选。运营岗把确认编号和构建编号拼在一起，又给项目名称加了说明。自检不核对这些字段，审批门每次只报第一处不符，两处错误多跑了两轮 | 上线审批跑了三轮，已修 `11871b01`：审批门一次列全并写出应填的值，自检和提交时用同一条核对，当场就能改正。`a_release_plan_is_compared_with_the_candidate_while_it_is_written` |
| N29 | 返工时只想改一个字段，局部修改却从空稿开始，只能整份重写 | 一次拒绝，已修 `11871b01`：以被退回的产物为底稿。`a_rework_corrects_single_fields_of_the_output_that_was_returned` |
| N30 | 研发产品岗留下的建议（合入后把回归纳入配置并跑一次）不是签署标准，H2 也已接受它未核实，平台却要求交接岗逐项证明，又不给凭据。证明不了就不能交接 | 阻断，已修 `6273ca93`：发布状态里对这类建议写明可以“保留为已知事项”，有反证才不通过。`only_advice_of_the_implementing_side_may_stay_open` |
| N31 | 静默流程里主管遇到 N30 后上报“等待用户决定”，然后登记等待。没有人会答复，流程状态仍显示正常。原因有两处：平台给了它可做的动作（在原会话继续），登记等待时却不核对；平台把“凭据没有变化”的失败步骤标成不需要人，而平台只盯着排队中的步骤，失败的步骤不会再有事件 | 阻断，已修。`6273ca93` 先加了提示，本轮结束后补上强制规则：静默流程里还有可做的动作时，不接受等待，直接返回该做的调用；主管核对后不同意照做，就写明理由停下。只剩人能处理的步骤、或剩下的动作都被平台拒绝时，流程如实显示为停下，并把原因告诉委托方。有人值守的流程照旧等人。`a_silent_run_does_not_wait_while_its_manager_still_has_a_move`、`a_gap_only_a_person_can_close_stops_a_silent_run`。真实流程尚未验证 |
| N32 | 平台修好问题并更新后，停在失败步骤上的主管没有任何事件可以醒来，要靠人发一次命令。第一次更新（N20）因此有一次人工操作 | 每次都要人催，已修 `6273ca93`：新版 Host 启动时叫醒这类主管一次，同一版本重启不重复。本轮第 4 次更新后主管自己醒来并重试。`a_new_host_build_wakes_a_manager_waiting_at_a_failed_step_once` |
| N33 | 岗位照平台给的调用分页读取材料，把空指针写成带引号的 `""`，平台按不存在的字段拒绝，提示也没有说中原因 | 三次拒绝，已修 `6273ca93`：带引号的空指针按读取全文处理 |
| N34 | 验收记录里的待确认数仍按契约指定的列表计数，与页面核对的数不同（8 与 5） | 只影响显示，本轮结束后已修。`test_the_trial_counts_the_cells_to_confirm_as_the_page_finds_them` |
| N35 | 主管接纳最后一步后没有收尾，而是登记等待，以为平台会再叫它。平台接受了这次等待，但步骤都已办结，不会再有事件，流程停在“进行中” | 阻断，已修：只剩收尾时不接受等待，直接返回收尾调用的参数。新版 Host 启动时也会叫醒停在这里的主管。`a_manager_may_not_wait_while_only_the_end_of_the_workflow_is_left` |
| N36 | 第二轮之后跑 `service_composition.py` 发现：处理器自己违反组合规则（重放时换了参数、超出预算或期限、在 `none` 模式里转交问题）时，错误码是笼统的 `blocked`，S2 的规则把它当成平台故障，每 8 分钟重试一次，直到请求到期。静默请求遇到没有人能答的问题，会一直显示执行中 | 本轮没有遇到，已修：这些情况按处理器的拒绝处理，重试 5 次后停止并写明原因。`a_call_the_rules_forbid_is_the_handlers_refusal_and_not_a_platform_fault`、`a_step_refused_for_the_last_time_ends_the_request_with_its_reason`。脚本的三种模式在真实 Host 上通过 |

第三轮静默实例（`silent-3`，12-24 至 12-25）运行中新发现的问题：

| 编号 | 问题 | 结果与证据 |
|---|---|---|
| N37 | 开发岗位在文字交付后面加了一句括号说明，平台按格式不符要求在原会话重交 | 约 1 分钟，不改。试过放宽，`bare_envelope_recovers_a_standalone_formatting_note` 随即失败：同一条规则防止结论自相矛盾的回复被接受 |
| N38 | 契约里代表文件的字段（预期写成 `$workbook` 或 `$sha256`）要填文件编号，没有任何地方写明。开发岗位填了文件名，试装只报“预期不符” | 代码评审驳回一次，已修：开发模板、R9 与 S19 写明取值，试装的报错一次说清字段里是什么、该填什么、交付了哪些文件。`test_trial_delivery.py` |
| N39 | 开发岗位按样例文字的长短裁紧识别区域，换一份材料就切掉末尾字符 | 首次留验准确率 0.875，走了一轮修复委托。已写进开发模板和技能：区域覆盖整个单元格并留余量，不按样例文字划定 |
| N40 | 修复委托缺说明、材料、验收条件时，平台一次只报一个 | 3 次拒绝，已修 `e83da8b9`：一次列全。`a_refused_offer_names_everything_its_author_still_has_to_write` |
| N41 | 服务拒绝了参数错误的写调用，平台却记为“效果未知”。这种调用没有结束的途径，发出它的步骤不能验收、重试或收回。`workflow.delegation.offer` 与 `material.process` 各遇到一次 | 阻断，已修 `e83da8b9`：由服务用自己的记录证明什么都没有做（没有回执，也没有登记可能计费的请求），能证明就记为未生效。`a_refused_service_call_does_not_keep_the_step_from_being_accepted`、`a_refused_offer_or_withdrawal_is_known_to_have_done_nothing`、`a_call_refused_before_any_engine_ran_is_known_to_have_done_nothing` |
| N42 | 岗位可以用校验摘要引用已检查过的交付内容。正常结束时平台会取回内容，核对被中断的一轮时却把引用本身当成内容，判为不合格 | 阻断，已修 `e83da8b9`。`a_reconciled_turn_delivers_the_value_its_reply_refers_to` |
| N43 | N32 的叫醒只覆盖失败的步骤。停在“待核对”或“等待验收”的主管不会醒，核对失败过一次后也不许再核对 | 会需要人工命令，已修 `e83da8b9`：两种步骤都叫醒，每个新版本可以再核对一次，核对只读。`a_new_host_build_may_check_an_unresolved_step_once_more`、`a_new_host_build_wakes_a_manager_waiting_at_a_failed_or_unresolved_step_once` |
| N44 | N41 修好后，数据库里已经挂起的调用仍然挡着步骤 | 已修 `e83da8b9`：打开项目时按同样的证明了结。实测两侧共 3 条全部了结，步骤随后验收 |
| N45 | 验收工具每次启动都删掉并重建同名的 SDK 副本。Docker Desktop 继续看到被删的目录，容器挂载失败 | 多重启两次，已修 `ddd566ca`：每次启动用新的子目录，上层目录保留。`test_edits_to_the_checkout_reach_a_run_at_the_next_start_only` |
| N46 | 服务推进前在记录库的写锁里读取委托方项目库的票据，对方繁忙时锁被占用，最长 13 秒 | 一次 `storage_busy`，平台自己重试成功。已修 `9be3915b`：在锁外读取，写入前重新核对申请。`others_write_the_ledger_while_the_ticket_of_a_delegation_is_read`。真实流程尚未验证 |
| N47 | 修复判据（留验脱敏场景）要由构建重新留验，交付复核只能写“未复核”。验收门只看交付复核的结论，把已达标的交付退回实施 | 实施、复核、构建、验收各多跑一次，已修 `42648aeb`：本候选的留验回执达标，这类判据就算通过；澄清类判据和反例不受影响。`a_repaired_scenario_is_settled_by_the_hold_out_run_of_this_candidate` |
| N48 | 流程办结后，对话记录移入归档，行号从头开始。验收记录器仍从旧行号往后读 | 漏记至少 28 次请求，已修：`test_refusals_are_read_again_after_finished_work_left_the_store` |
| N49 | 使用 Pi 的只读岗位只拿到 `read`，不能列目录，只能猜文件名。前两轮的“读不存在的文件”也是这个原因 | 本轮 25 次读取失败，不影响结果。已修：平台给出 Pi 自带的 `ls` 和 `grep`，路径范围与 `read` 相同，权限配置没有放宽。不给 `find`，镜像里没有它依赖的 `fd`，它会联网下载。`the_pi_policy_lists_and_searches_only_what_may_be_read`，并在 Pi 1.6.0 镜像里断网实测。真实流程尚未验证 |
| N50 | 契约写引擎编号 `ocr.local/1`，材料工具要的是配置名 `ocr.local`。写错时只报“OCR 配置不可用” | 一次拒绝，已修：报错写明要填配置名并列出可用的 |
| N51 | 验收记录器把检查报告里的错误码当成平台拒绝。草稿缺字段时，平台返回的是检查结果，并不是拒绝 | 只影响统计：第三轮多算 9 次，第二轮多算 4 次。已修：`test_a_check_that_names_what_a_draft_still_lacks_is_no_refusal` |
| N52 | 复核 N41 时发现：工具修订不支持渲染计划而拒绝时，没有说明什么都没做，发出调用的步骤会像 N41 一样卡住 | 没有发生过，已修：`only_a_call_without_receipt_or_announced_charge_left_nothing` |

## 第三轮结束时的证据缺口

第三轮静默实例已走完，判定见[第三轮报告](REPORT-SILENT-3.md)。仍然缺的：

- 没有任何一条实例做到过全程不改平台。第三轮没有人工流程命令，但为修平台和工具重启了 4 次。
- N20、N24–N26、N28、N32、N35 在第三轮得到真实证据。N21、N23、N30、N31、N33、N34 没有再出现，不能确定触发过同样的条件。N29、N36、N38–N40、N46、N48、N50 只有测试证据。
- 没有真实的额度自动恢复记录，第二轮和第三轮都没有遇到额度限制。
- 这些要靠[端到端验收用例](../../../tests/e2e/onboarding/README.md)另跑全新实例来补，见 T12。

## 第四轮复核

[第四轮报告](REPORT-SILENT-4.md)补齐了全程不改运行版本、零干预、跨团队试装回执复用、Pi 只读岗位真实列目录和搜索、两份留验首次达标的证据。开发步骤第一次回复截断，在原会话补交，按原标准 3 仍未通过。未遇到真实限额，也未触发中途更新或修复委托。各项复现范围与后台诊断失败单列在报告中。
