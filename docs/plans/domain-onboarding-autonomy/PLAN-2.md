# 第二阶段计划：解决静默第一轮遗留的问题

**状态　实施中。** 2026-12-23 确认，D1–D4 均按建议执行。依据[问题清单](ISSUES-SILENT-1.md)：24 个问题只修了当时的情形，另有 11 个缺口。

**目标**　一条全新的静默实例从提交到交接，没有人工命令、没有计划外重启，每个检查只做一次，步骤一次成功。

**做法**　第一轮是遇到一个修一个，所以同类情形还在。这次按成因修，35 个问题归为六类：

| 成因 | 说明 | 工作项 |
|---|---|---|
| 前提条件靠脚本补齐 | 平台自己的授权和入口，受理时没查全 | T1 |
| 失败后没有出路 | 主管、步骤和服务的失败，只有部分情形能自动继续 | T2、T3、T4 |
| 检查太晚、一次只报一项 | 生产方看不到规则，缺项逐轮才暴露 | T5、T9 |
| 平台知道的事没有传到底 | 未核实项、比对结论中途丢失 | T6 |
| 升级影响在途流程 | 授权、规则和权限脚本按整包锁定 | T7 |
| 同一规则有两份实现 | 页面与判定程序不一致，保密检查有漏口 | T8 |

## 全局约束

- 每项先写复现原情形的测试，看到它失败，再改代码。每项只跑自己的测试，全部做完后统一跑一次全量。
- 已发布的配置修订不改内容，行为变化用新修订。
- 业务规则只写在申请和签署的标准里，不进技能、规范和流程控制。
- 检查规则改动时，生产岗位的技能和自检同步改，`check-defaults.sh` 须通过。
- 不自动切换模型，等人不设时限，不增加自设的数量上限，不恢复摘要类校验。
- 直接在 `main` 上提交，不推送。不碰 4317 端口、`data/` 和 4392 上正在使用的 Host。

## 已定的四件事（2026-12-23，均按建议）

| 编号 | 事项 | 建议 | 不做的后果 |
|---|---|---|---|
| D1 | 平台执行且规则能直接判定的步骤，由平台接纳，主管只处理异常 | 做 | 每步多约 90 秒和一轮模型用量 |
| D2 | 交接复核改由平台判定，只有存在未核实项或首单与签署不一致时才派岗位 | 做 | 继续让岗位重读平台已核对的结论 |
| D3 | 平台自带的领域包升级后，服务接口没变的授权自动沿用。接口变了仍要人授权 | 做 | 每次升级，在途流程都要人重新授权 |
| D4 | 静默申请提交时，由提交人在同一页面选定研发项目并一次授权 | 做 | 静默流程要先由操作员另行准备，否则停在 H1 之后 |

## P0：不修就会停下，或得出错误结论

### T1　受理时备齐研发入口和授权（N1，依赖 D4）

- **改动**　`crates/host/src/domains/preflight.rs` 增加 `delegate.entry` 项：核对研发项目已发布入口，且来源包含本项目。静默时缺少就不受理，交互时标为稍后处理。每个缺项附结构化动作：服务、版本、目标项目、原绑定编号。
- **改动**　把 `web/src/kit/DelegationAuthorizationPanel.tsx` 里“绑定服务并发布入口”的逻辑提成 `web/src/kit/delegation-authorization.ts` 的 `authorizeDelegation(request, plan)`，由授权面板和申请页共用。申请选静默时，页面显示缺项和授权按钮。
- **测试**　`a_silent_request_without_a_published_entry_is_refused_before_it_starts`；`an_interactive_request_defers_the_same_entry`；浏览器用例：全新的两个项目，在申请页授权后预检全部通过。
- **完成**　验收工具的 `setup` 去掉绑定和发布入口两步后，静默申请仍能走过委托。

### T2　主管自己的轮次失败后继续（S7、S9、S10）

- **改动**　`controller_runtime.rs` 约 640 行：模型断线、`session.open` 或 `conversation.send` 失败，与超时走同一条换任路径。
- **改动**　连续换任的计数改为“有进展就清零”，进展指主管有一条命令被接受。没有进展时按 30 秒、2 分钟、10 分钟间隔重试；同一原因连续三次才停下，并把原因写到委托和申请上。
- **改动**　`auto_planning.rs:927` 使用项目的 `manager_turn_timeout_minutes`。同时改 `controller_lifecycle.rs:107` 的策略比对，否则换任会被拒。
- **改动**　计划提交支持 `edits`，复用 S5 的 `draft_edits`。平台保存最近一次被拒的计划，内容性错误一次列全。
- **测试**　`a_manager_cut_off_by_its_provider_gets_a_successor`；`progress_resets_the_successor_count`；`planning_uses_the_projects_turn_limit_and_can_still_be_renewed`；`a_refused_plan_is_corrected_by_node_without_resending_it`。

### T3　步骤中断后按“实际做过什么”恢复（S15、S19、S28，标准 5）

- **改动**　`reconciliation/predicates.rs` 用一个函数 `interrupted_effect(session, observation) -> NotApplied | LocalOnly | Unknown` 代替现有几处按“有权用什么工具”作的判断。没有调用过领域工具的，不再因为配有领域工具而要人处理。写在自己工作区里的改动算 `LocalOnly`。
- **改动**　前两种结果遇到额度限制时交给 `hold_for_provider`，到恢复时刻自动续跑；遇到断线时自动重试。两者都不计入重试次数，并保留工作区。`Unknown` 仍要先核对。
- **改动**　现有测试 `a_refusal_after_a_tool_ran_is_reconciled_instead_of_resent` 只保留“调用过有外部影响的工具”这一种情形。
- **测试**　`a_step_cut_off_midway_by_quota_resumes_at_the_reset_without_a_retry`；`an_implementer_whose_connection_broke_continues_in_its_workspace`；`an_unused_domain_tool_does_not_need_a_person`；`a_called_external_tool_still_does`。
- **先核实**　重试是新执行，收费识别会不会重复计费。会的话，回执按输入内容复用。

### T4　主管在每种失败下都有可用动作（S2、S31、N2、N3）

- **改动**　`crates/host/src/domains/release.rs:200` 的上游指向：验收因凭据不全而失败时，指向构建。`retries.rs:575` 允许据此重做平台步骤。
- **改动**　`controller_calls.rs:361`：主管已写明不同意返工的理由时，允许登记“停下并说明”，理由写到申请上，不再反复唤醒。
- **改动**　`crates/host/src/services/runner.rs:398`：平台或环境错误不再累计到撤单，按间隔继续重试并标明受阻原因。只有明确的业务拒绝才结束申请。
- **改动**　更正按时间实时读取，后建和已建的步骤都能看到；走明确评估的返工也带原文。
- **测试**　`missing_build_evidence_lets_the_manager_repeat_the_build`；`a_manager_that_disputes_a_rework_stops_with_its_reason`；`a_platform_error_never_cancels_the_request`；`a_later_correction_reaches_steps_that_already_exist`。

### T5　证据在研发侧一次核对齐（S30、N5–N8，标准 2、3）

- **改动**　`crates/host/src/domains/handoff.rs:551`：签发回执前调用 `release/evidence.rs` 的 `trial_gaps`，缺项当场退给开发岗位。接入侧仍用同一个函数，不另写。
- **改动**　`Gap` 增加 `owner`（开发、平台、委托方）。构建一次返回全部缺项，留验结论与其他缺项同时给出，各自指向责任方。全部属于平台时重试，不返工。
- **改动**　留验结论在得出时就保存，键为“包内容 + 留验材料 + 工具链”，重试和重做都复用。`missed_key` 同样处理。
- **改动**　`handoff.rs` 的 `service_manifest_against` 与 `passed_rules` 合并为一次契约比对。
- **改动**　开发技能新修订写明：写入完成后会再重启核对；至少一条公开用例要真实调用识别引擎。
- **测试**　`a_checkpoint_without_its_restart_check_is_refused_on_the_developers_side`；`a_missed_holdout_is_reported_with_the_other_gaps`；`a_passed_holdout_is_not_run_again`；`a_platform_gap_beside_another_never_blames_the_delivery`。
- **完成**　无故障流程中，公开用例、留验、契约比对各执行一次，用计数器断言。

### T6　未核实项有人收口，交接由平台判定（S32–S34，依赖 D2）

- **改动**　`release.rs:1526` 的 `attach_signed_acceptance` 带上 `accepted_open`（编号、缺什么、由谁核对）。
- **改动**　`first_review` 出第 4 版，增加 `resolved`：每个编号一条结论和依据。`release/lifecycle.rs` 的 `completion` 比对编号集合，少一项就不能关闭。
- **改动**　首单答复与签署不一致时，发布停在“待核对”，不标为已交接。
- **改动**　没有未核实项也没有不一致时，平台直接给出交接结论，不派岗位。随之出新的接入工作流和测试技能修订。
- **测试**　`an_item_left_open_at_h2_blocks_the_hand_over_until_it_is_answered`；`a_first_order_with_other_answers_is_not_handed_over`；`a_first_order_without_open_items_needs_no_agent`；补 S33 的 `the_rollout_step_receives_the_h2_signature_and_the_live_baseline`。

### T7　升级不打断在途流程（S13、S27、N4，依赖 D3）

- **改动**　`crates/host/src/services/registry.rs` 的绑定增加服务接口摘要。包换版后，平台自带的包且接口摘要相同就沿用并留下记录，否则仍为 `stale`。`lifecycle.rs:404` 只检查当前需要的那一项。
- **改动**　软件研发包的 `service.json` 和 `entity-types/engineering.json` 恢复登记 `workflow-feature-development:27`，与 `:28` 并存。`check-defaults.py` 增加检查：发布过的工作流修订不得从服务清单里移除。
- **改动**　`permissions/backends/releases.json` 每版一并登记能力说明和清单原文，旧流程按登记的内容计算。
- **测试**　`a_builtin_upgrade_with_the_same_contract_keeps_its_bindings`；`a_changed_contract_still_waits_for_the_operator`；`a_reworded_capability_does_not_break_a_running_plan`；用领域接入 0.5.18 的在途数据升级到当前版本。

### T8　留验判定唯一，答案不外泄（S24–S26）

- **改动**　主表的选择规则只留一份：`schemas/` 下的判例文件由 `page_layout.py` 和 `service-view-data.ts` 的测试共用。契约有多个对象清单时，H1 必须写明 `ui.result.table`，设计技能同步写明。
- **改动**　`release/sealed.rs` 的检查用于所有发往研发的内容，包括回答追问和判据附录。数字、布尔和短文本按“同名字段且取值相同”判断，避免误拒。
- **改动**　服务主动拒绝留验时，列出全部不符的字段名和数量，不给值。
- **测试**　`a_contract_with_two_lists_must_name_its_table`；`an_answer_to_a_question_never_carries_a_holdout_value`；`a_short_or_numeric_answer_is_found_by_its_field`。

## P1：会多花时间，不会停

### T9　生产岗位更早发现问题（S3、S4、S5、S17、S18、S20）

- 确认页面的识别框与输出用同一校验。
- 材料操作的必填参数只在一张表里声明，说明和报错都由它生成，覆盖全部操作。
- 草稿按“步骤 + 轮次”保存，重试可接着改；解析不了的原文也保存，并指出出错位置。
- 本地测试夹具核对所有平台操作的回执格式，不只材料操作。
- 只出现在首单里的样例同样放进研发项目。
- 对象类交付旁多余的说明忽略并记录，不重交。

每条各有一个复现原情形的测试。

### T10　平台接纳确定性步骤（N9，依赖 D1）

- `workflow_outputs.rs:704`：驱动为 `rust`、完成规则全部满足、没有评审要求的步骤，直接完成并记为平台接纳。主管只在失败或规则不满足时被唤醒。
- 测试：`a_tool_step_that_meets_its_rules_needs_no_manager_turn`；`a_tool_step_that_misses_a_rule_still_wakes_the_manager`。

### T11　零散缺口（S12、S13、N10、N11）

- `prepared.rs:170` 识别建工作区失败和带工作目录导入的项目，前者给出原因，后者不再误报。
- `project-test-preflight` 出新修订，接受“未配置回归”。
- `study.mjs:230` 写明缺哪项授权，并标记需要人。
- `extensions/material-document` 沿用处理器的错误码，缺少依赖归为外部依赖故障。
- 受理预检增加平台自身的配置：签名密钥、测试运行器与镜像的格式、研发项目选用的工作流是否与入口一致。

## T12　证明

按顺序进行，前一步不通过不进入下一步。

1. **先补欠账**　运行 S28–S34 已写未跑的测试，修到通过。这一步不依赖任何决定，可以最先做。
2. **每项各自的测试**　随工作项完成。
3. **续跑点验证**　从 `silent-1-after-delivery` 恢复，用修复后的平台走完构建到交接。只证明平台代码，不证明新技能。
4. **统一跑一次全量测试**，只跑这一次。
5. **全新静默实例**　用 `tests/e2e/onboarding`，出厂默认模型，运行期间冻结代码。`verdict` 不得有“不满足”。中途如需改平台，这一轮就记为失败，修好后换新名字重来。
6. **全新交互实例**　换一个非识别类业务，新增一个用例目录。加入一次计划内的额度耗尽和一次换模型重新部署，补标准 5 的真实证据。

**进展（2026-12-24）**　第 1、2、4 步已完成。第 3 步没有做：第一轮的数据目录已经不在。第 5 步跑了一轮（`silent-2`），流程走完、服务上线，但中途改了 5 次平台代码，按本节规则记为**失败**，见[第二轮报告](REPORT-SILENT-2.md)。需要换新名字再跑一轮。第 6 步未开始。

**进展（2026-12-25）**　第 5 步又跑了一轮（`silent-3`）：流程走完、服务上线，没有人工流程命令，但为修平台和验收工具重启了 4 次，按本节规则仍记为**失败**，见[第三轮报告](REPORT-SILENT-3.md)。

## 顺序

| 批次 | 内容 | 说明 |
|---|---|---|
| 1 | T12 第 1 步 | 先确认现有修复是真的 |
| 2 | T1、T3、T5、T7 | 文件基本不重叠，可以并行 |
| 3 | T2、T4、T6、T8 | T2、T4 都改主管运行时，先 T2 后 T4。T6 在 T5 之后，两者都改 `release/` |
| 4 | T9、T10、T11 | T10 在 T4 之后 |
| 5 | T12 第 3–6 步 | 两条新实例会消耗较多模型额度，并各新建一个 GitHub 仓库，开始前另行确认 |

## 关闭标准

- 问题清单的 24 + 11 项都改为“彻底解决”，每项有测试名，且测试实际运行通过。
- 全新静默实例的 `verdict` 退出码为 0，被拒请求中平台造成的为 0（第一轮是 45 次）。
- 标准 5 有一次真实的额度自动恢复记录。没有遇到就写“没有证据”，不算关闭。
