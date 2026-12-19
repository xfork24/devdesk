# 打桩日报端到端验收报告（进行中）

> 状态：验收仍在进行，本文随每轮重跑更新。数据目录 `./data-e2e`，Host 端口 4318，所有岗位统一使用 Pi Harness + GLM 5.3 Flash（用户授权的替换）。验收目标是**流程**，不是业务正确性。
> 时间均为本机时间（UTC+8），验收期间 2026-12-18 夜至 2026-12-19。

> 验收脚本、各轮申请和状态时间线备份在 [e2e-run/](e2e-run/README.md)（原目录 `target/e2e/` 被 git 忽略）。

## 1. 验收对象与口径

- 业务：手写 RC 打桩记录图片 → OCR 提取 9 个字段 → 按提交批次生成 Excel 日报。样例图 `pile-record-SB07-19.png`，最终贯入深度按图片取 33.5m。
- 链路：领域接入（domain-onboarding）访谈、设计、独立复核、H1 → 委托软件开发（software-development，仓库 `xfork24/chec-integration`）→ 开发、评审、合入 → 回到接入：交付复核、隔离试装、H2、H3、热上线、首单交接。
- 两个包的工作流都用 `agent_auto`：**不使用包内现成 workflow**，由调度 Agent 动态规划并调度；包内 workflow 只作参考。
- 我代替用户做的人工动作：H1 签署、研发授权批准、业务澄清答复（口径见 §4）、必要时恢复调度。所有代答口径一致，记录在 §4。

## 2. 已定位并修复的问题

### 2.1 平台（Rust）

| 问题 | 现象 | 修复 | 测试 |
|---|---|---|---|
| 动态计划缺少仓库输入 | `repo_prepare` 报“没有绑定需求表单中的仓库选择”，无法重试 | `frozen_source` 回退到冻结的根请求 | `dynamic_plans_fall_back_to_the_frozen_root_request` |
| 动态计划无法表达平台语义 | 调度 Agent 的计划不能写 tags、预算、复核/返工策略、完成规则、权限；H1 委托授权块不出现、步骤 300 秒超时、复核缺口无返工入口、`implement` 只读权限发不了委托 | `ComposeContract` 增加 `step_profiles`、`base_step_deliveries`、`review/rework_policies`、`default_agent_budget`：编译器按交付类型从基线流程继承 tags、预算、spec、完成规则（步骤键重映射）、权限、skill；未匹配的 Agent 节点取基线最大 Agent 预算 | `compose_inherits_base_profile_and_policies_by_delivery`、`compose_drops_policies_whose_steps_are_absent`、`compose_gives_unprofiled_agent_nodes_the_base_agent_budget` |
| “执行与交付”页面超时打不开 | `query.project_workflow_summary` 约 40 秒（页面 10 秒超时），返回 3.7 MB | ① 列表视图不再返回每个根几百 KB 的 `plan`、`steps`；② `execution_info` 从每根一次完整 ROOTS 查询改为一次批量精简查询（只取模式与完成编号）。实测 40 s → 1.1–1.7 s，3.7 MB → 51 KB | `execution_list_omits_the_plan_and_step_bodies` |
| 对话 `reasoning` 正文被清理当作孤儿删除 | 控制器恢复/重启报“项目正文文件缺失”；软件项目 252 个被引用正文里 105 个已丢（全是 `reasoning` 事件） | `referenced_bodies` 把 `reasoning` 计入存活引用；读取已丢的推理正文降级为占位而不是让整段会话不可读 | `online_cleanup_keeps_bodies_of_every_externalized_conversation_kind`、`a_lost_reasoning_body_degrades_to_a_placeholder_but_other_kinds_still_fail` |
| ZCode ACP 最终消息尾部丢失 | 产品验收岗位连续 8 次“JSON 封套 EOF”（实际是尾部丢了几十字节，不是模型写太长；模型自己的 model-io 日志里完整） | 终态时用 ZCode 的 model-io 日志补回缺失后缀（与已有的 OpenCode 补尾同构） | `zcode_dropped_tail_is_recovered_from_the_model_io_log_only_when_it_extends_the_stream` |
| 开 PR 失败后重试被“精确 lease”拒绝 | 候选分支已由本交付第一次推送留在远端，重试再推同名分支被拒，状态卡在 `needs_reconciliation` | 重试遇到本交付自己此前的候选分支（同父提交、DevDesk 交付提交）时按其确切提交作 lease；被拒的推送归为“未生效”可重试 | 尚缺单测（涉及真实 git 远端） |
| 参数校验失败标成“效果未知” | `tests_checkpoint` 缺必填参数却进入 `needs_reconciliation`，需人工 | 平台调用创建前的参数校验错误标 `technical_not_applied` | `pre_effect_validation_errors_become_automatically_retryable_failures` |
| 新建服务无签署基线时开 PR / 合入被拒 | “目标提交与受托服务的签署或修复基线不符”（基线为空时仍要求相等） | 基线为空视为不钉死目标提交（其余代码路径本来就把空基线当作不限定） | 尚缺单测（见 §5） |
| 软件侧委托停止后，接入侧只能整条重来 | 软件开发流程失败/取消后，已完成的 `implement` 步骤无法再次发单；业务返工又要求一份被拒的评审，委托失败没有评审可挂 | 新增“受托工作停止后重新委托”：控制器对发出最新委托的执行调用 `workflow.step.rework`（不带预演体）时，若该委托已 `failed/cancelled/rejected/expired` 且请求修订 < 5，则放行并只重开该步骤及下游；工程岗在同一 `request_key` 上修订+1 重发（不填 `repair_of`），新票自动取代旧票；回执新增有界的 `stop_reason` | `only_a_stopped_request_within_the_revision_cap_can_be_reissued`、`a_stopped_delegation_exposes_a_bounded_reason`（端到端待验证） |
| 交付证据查找依赖静态声明 | 动态计划没有声明回归证据，移交报告报“缺少冻结的交付证据 source_regression” | 无声明时按被测的确切提交，从已完成步骤的 `tests.project` 回执里找 | `a_regression_is_matched_by_the_exact_revision_it_tested` |
| Host 持续高 CPU（macOS 上 100–400%） | 采样热点在 `feature_projection::mount` 的 `execute_batch`（占 `mount` 约 85%） | 根因：`mount` 用“已挂载文件路径”判断是否已挂载，而 SQLite 报告解析后的 `/private/var/…`，代码比较的是 `/var/…`，永远不等，每次读取都删除并重建 12 个临时视图。修复：标记取 `canonicalize` 后的路径 | `the_mount_marker_matches_what_sqlite_reports_behind_a_symlinked_directory`（先红后绿） |
| 服务调度器对失败请求无退避 | Host 日志 45 万行 `service scheduler: blocked`：`runnable()` 只按 `updated<=now()` 选取，`run()` 出错不写回，100 ms 后立刻重试；旧票对应的软件侧根流程停在“效果未知”，平台有意拒绝直接取消，于是无限空转 | 失败后按错误类型退避（`storage_busy`/`revision_conflict` 1 s，其余 15 s），日志带请求 id 和原因 | `a_refused_request_waits_longer_than_a_contended_one` |
| 主干头陈旧导致软件侧回归环境失败 | `baseline_regression` 在第 17、18 轮重复失败：平台只记录自己合入后的主干头，外部推送不会被观察；特性分支从陈旧的 `9dd3078` 切出，没有基线测试 | 受理委托时比较已签基线与记录的主干头，不一致立即 `blocked` 并提示 `repository.refresh`；`recorded_main_head` 读取抽成纯函数 | `a_signed_baseline_must_equal_the_recorded_mainline_head`、`the_recorded_head_is_read_from_the_unwrapped_resource_and_ignores_blanks` |
| 重新委托把停止原因写进了请求 | 第 2 修订的请求 `constraints` 和 `implementation_context.instructions` 里多了“开工前先同步平台主干头”，软件侧调度 Agent 因此在计划里加了 `ws_pre`、`platform_sync` 两个节点，后者要在没有 git 的容器里同步主干（`repository.refresh` 本来只允许人执行），失败 | 平台层：同一 `request_key` 在上一版停止后重发，请求内容必须与上一版一致，只有 `request_revision` 可变；skill：`engineer` v5、能力 v4、Agent v4 改为“原样沿用请求内容”，需要运营处理的事项用 `needs_manager` 报告 | `a_reissued_request_keeps_the_signed_content_and_only_its_revision_counter_changes` |
| 基线为空、lease 重试缺回归保护 | 见上两行的实现，此前没有单测 | 把判断抽成纯函数 `baseline_admits`、`push_outcome` | `a_service_without_a_signed_baseline_is_not_pinned_to_a_commit`、`only_a_rejected_or_unacknowledged_push_may_be_retried_with_a_fresh_lease` |

### 2.2 内置概念（skill / 能力 / Agent 修订）

不可变修订：每次都新增修订，不改旧版。

- 接入调度 Agent（Pi + GLM Flash）：skill `domain-onboarding.skill.coordinator` v6 → v12，能力 v1 → v8，Agent v1 → v8；工程岗 skill `engineer` v4、能力 v3、Agent v3（软件侧停止后重新委托）。要点：动态规划合同；计划骨架（12 节点，端口名固定，含 `brief`）；`stage` 固定 `delivery`；先返工后签收复核；设计草案的任务要求（无 `method=open`、`delivery_modes` 与申请一致）。
- 软件开发调度 Agent（Pi + GLM Flash）：skill `skill-workflow-orchestration` v10、v11，能力 v8、v9，Agent v8、v9。要点：动态规划质量（快照类工具排在评审之后、对外副作用依赖全部评审）；按内置 Feature 流程真实接线的 20 节点骨架，工具节点参数按工具 Schema 写全。

## 3. 观察到的平台缺陷（未全部修复）

1. **评审被签收后返工入口关闭**：`workflow.step.accept` 之后，复核已“处置终结”，设计缺陷在 H1 才暴露时无法再返工，只能整条重来。已用完成规则继承（复核 `missing==[]` 才能签收）和任务要求缓解，未改平台。
2. **计划里声明了返工策略后，`confirmation_blocked` 的直接返工被拒**（“业务返工需要经理选择方式、评审依据及确切预演”）。
3. **自动修订不能改已授权节点**（预算、权限、人工闸门），预算过小只能靠编译器一开始给对。
4. **Host 异常（已定位并修复，待运行态复测）**：占满 CPU 与 `storage_busy` 有两个根因，见 §2.1 最后几行：已归档特性的投影视图每次读取全量重建（macOS 路径符号链接），以及服务调度器对被拒绝的请求每 100 ms 无退避重试。
5. **取消请求会卡在“取消中”**：软件侧步骤停在 `needs_reconciliation` 时，平台按设计拒绝直接取消（未核对的效果不能当作已取消），需要人工 `workflow.execution.reconcile`。此前调度器对这类拒绝无退避，人工核对后又要等到下一次空转才收口，现在退避为 15 s。旧票 10dd414f、21aa38e7 仍停在 `cancelling`，需要对应软件侧根流程先被人工核对。
6. **重装软件开发包会使接入服务的 7 个依赖绑定失效**，需逐个 `service.bind` 停用再启用（再授权），属设计行为但没有提示。
7. **控制器在 Host 重启后进入 `needs_reconciliation`**，需要 `orchestration.takeover` 再 `resume` 才能继续。
8. **软件开发侧缺少“领域包 SDK 怎么写”的 skill**：开发者按自己的理解写了子目录 + `manifest.json`，平台要求 `domain.json` 在 `package_path`，开 PR 步骤报“委托源码目录需要 domain.json 普通文件”。

## 3a. 本轮新增的发现（软件开发侧）

- 动态计划的评审步骤没有门禁：`review` 给出 `approve:false`（AC-4/6/7 未实现），计划里评审的完成规则是 `always`、没有返工策略，流程照常往下走，直到产品验收才暴露。原因是多个评审步骤交付类型相同（`delivery-review:5`），按交付类型继承时因歧义被跳过。已有并行改动（`obligations.rs`）在做按“义务”判定，不在本报告改动范围内。
- 领域包 SDK 编写 skill 生效：开发者这次产出了 `domain.json`、`runtime/worker.mjs`、`ui/`，过了委托候选检查。
- 发布策略需要运营配置：`github-publication-policy.json`（仓库、目标分支、发布账号 ID）；本次按测试仓库写入 `data-e2e/core`，账号 ID 取公开用户信息。
- 冻结计划里的岗位 Agent 不能更换：`set_bindings` 在自主编排计划上被刻意拒绝（放行时已固定），产品验收岗位用 ZCode 变体出问题时只能靠平台修复，不能临时换人。

- **静默模式纠正**：此前误把“人工确认”当作补交付证据的手段；流程本就支持静默执行，模型自动审批不是问题，缺证据应由自动的交付复核阶段兜住。已撤回对人工确认和静态证据声明的继承。
- **软件侧回归需要先配置**：项目回归为空时交付报告必然缺 `source_regression`；E2E 在软件项目配置 `node_test` 回归并向测试仓库 `main` 推送基线测试。本地镜像 `main` 落后于远端时冻结快照会读到旧提交，需先 `fetch`。

## 3b. 复盘：为什么一天没有走完一次，以及方向纠正

- **反馈环太长。** 一轮 1–2 小时只暴露一个失败点，18 轮是 18 次串行发现。此后每个失败先做成可在秒级复现的测试，再改代码。
- **把重跑当验证。** 第 17、18 轮同一个失败连续出现，是因为第一次只快进了本地镜像，没有证明修复有效。
- **改了外部世界，没问平台为什么不知道。** 往远端推基线测试、重装包、快进镜像，平台记录都没跟上。
- **一个纠正：** 曾设想“受理时平台自动观测远端主干”，这是错的。`repository.refresh` 被刻意限制为 Human 来源（`native_repository_command`），远端的外部提交必须由人确认才进入平台管理的主干。正确做法是受理时快速失败并给出人工动作，开工前预检里先执行 refresh。
- **自己引入的错误：** 重新委托的 skill v4 要求“附停止原因说明”，导致请求内容被改写，触发 `platform_sync`。停止原因不属于已签请求，平台现在强制重发内容不变。
- **验收口径：** 此后只做针对性的基本测试，不再跑全量与系统测试。

## 3c. 尚未覆盖或待验证

- 重新委托（`stopped_origin`）只有谓词单测和一次真实运行（21:41 旧票停止，21:45 第 2 修订受理）；没有走完整条链路的集成测试，没有轻量的假 store 可用。
- Host 高 CPU：重建并重启后已复测（Host 运行约 1–3 分钟时）。调度器日志从 45 万行降到 70 秒 18 行，每个被拒绝的请求约 15 秒一次，且日志现在带请求 id 与原因（三个旧请求都是“原规划已变化，需要重新核对”，需人工核对后才能收口）；采样中 `feature_projection::mount` 从 12313 降到 866 个样本，SQLite 解析约降到五分之一。进程 CPU 仍在 110–220%，分散在多个线程，没有单一热点，残余原因未定位，也不确定是否只是启动期；需要在 Host 稳定运行一段时间后再测。
- 运行 18 的第 2 修订 `e6fca7ba` 因上述 `platform_sync` 已 `target_failed`；需要用不改内容的请求发第 3 修订。
- 旧票 10dd414f、21aa38e7 仍在 `cancelling`，等待人工核对。
- 评审门禁由并行工作 `obligations.rs` 提供（按交付类型与步骤键匹配，domain 单测 59 个通过），本报告不改动。

## 4. 代答与代批口径（测试用，非真实业务）

- 每条记录一行；三个 pile ID 拆成 `Pile ID 1/2/3` 三列；4 个测量值按带单位原样文本写入，去掉内部空格，`kn` 统一写成 `kN`，不拆数值列、不做汇总；表内仅 9 列。
- 归属日期取提交日；一次提交一个批次一份 Excel，文件名 `pile-daily-<归属日期>-<批次序号>.xlsx`，同日多次提交序号递增，不并单。
- 置信度 ≤ 90% 由提交人在网页逐字段确认；静默模式照常写入并标「待人工复核」，确认前为可下载的未审核草稿；完全识别不出则留空并标待核。
- 批次撤销仅提交人本人，转正式前可撤销，撤销后保留为「已作废」，转正式后不可撤销。

## 5. 待办

- 开工前预检脚本：回归配置、基线测试、记录主干头等于远端主干头、发布策略、服务绑定、Agent 绑定。
- 领域包 SDK 编写 skill 并绑定到开发者能力；重装软件开发包后重跑软件侧。
- 其余岗位（分析师、架构师、复核、测试、开发、验收）的 skill 与 spec 随验收逐项复审并更新。
- 完整跑完：合入、受管 ZIP、交付复核、试装、H2/H3、热上线、首单交接；之后用同一业务再跑一遍确认修复。
