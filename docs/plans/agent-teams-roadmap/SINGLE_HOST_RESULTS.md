# 单人单机实测记录

自 2026-12-13 从 `main@f04434ca` 续验。判定采用[四条链路](ACCEPTANCE_PLAN.md)。归档的原文件经清单校验后按原路径恢复。下文相对证据路径位于主工作区 `review/agent-teams/compact/`，旧现场位于恢复工作树的 `review/agent-teams/full/b4d4afe9/round-01/`，均不发布。签署由 Codex 依据用户对本轮后续确认的委托逐版执行。

## A　工程交付
- 原 Feature `c8efc835` 从原计划继续。独立 Task `ed77880e` 红灯 17 败 1 过，绿灯 18/18，绿灯树与 [#7](https://github.com/xfork24/devdesk-project-2/pull/7) 的合入树一致。阻止改写完成步骤，撤销误选旧基线的孤立任务。核对三处原审批、最终包五项材料及产品提出的三项风险。空泛确认被拒，逐项明确目标、签署与覆盖范围后由具名审批人签署。
- [#8](https://github.com/xfork24/devdesk-project-2/pull/8) 源 `96635610`、候选 `e7513bf2` 各自执行 `node --test tests/regression.test.mjs` 1/1，无跳过。交付仅改 `index.html`。把原独立断言放进各自的隔离副本，在只读、断网的浏览器容器中各过 19/19（含结构检查）。覆盖 Unicode 码点、原始空白、URL、文本注入、窄屏、键盘和可访问性树。没有实测物理读屏设备。专用目标分支 `codex/agent-teams-acceptance-20261213` 当时远端、合并和同步均为 `e7513bf2`，原实例 completed。见 `live-feature/{prior-approvals,feature-final,merged-pr8}.json`、`live-feature/extra-source/`、`live-feature/extra-candidate/`。
- 交付后补强默认测试。独立维护 Task `cb1c343b` 红灯 4 败 2 过、绿灯 6/6，源 `fd48428e` 默认入口 8/8。发布因缺子任务汇合证据被拒，未产生目标写入。保留该失败，改由维护 Feature `cadcb2c0` 从实际交付基线建立父子关系。证据在 `live-feature/final-maint/`。
- 维护 Feature 下唯一 Task `f62175b7` 在 `e7513bf2` 仅加独立断言得到 `052d28b5`，正常执行后断言失败 1 项。随后只追加默认回归，`f3b10736` 的同套独立断言 22/22。源和 [#9](https://github.com/xfork24/devdesk-project-2/pull/9) 合入候选 `044be7f1` 默认回归均为 11/11，零跳过，两个 Git 树相同。额外断网只读复跑同样通过。父评审首次拒绝 AC-4 缺原件。主管提请变更 `8ec33e56`，只更新取证指引，原审批与已合入任务不变。复评直接转交同根子任务的正式 Red、Green、测试检查点引用。
- 父 Feature 的源 `044be7f1` 与 [#10](https://github.com/xfork24/devdesk-project-2/pull/10) 候选 `72f30c5d` 分别 11/11，另在只读断网容器复测候选 11/11。产品首次验收暂缓，要求逐处签署原件。补入平台按执行读取的历史四份和本轮前三份签署，保持第四处位于产品意见之后、合入之前。复核后按唯一风险逐项签署。确认四处签署均有效、20 步完成、GitHub 合入与同步均为 `72f30c5d44bea7ecd2a3fff3c7468efee14f8d51`。对外差异只有 `tests/regression.test.mjs` 追加 163 行。见 `live-feature/final-maint/{verified-pre,verified-post,reviewed-final,feature-final}.json`、`final-signatures.log`。
- 本地真实 DevDesk Git 对象库对 `d102b68a`、`f04434ca` 及扩展树逐文件核对导出，分别为 2,771、2,923、4,524 文件，最大 86,145,121 字节。三轮完整、扩展、单文件变更树的首次与复用导出共 18 次。九次复用均为 3 个 Git 进程，读取 blob 为 0。见 `d03.log`，运行 `command_tests revision_exports:: --ignored --nocapture --test-threads=1`。这项验证覆盖自仓本地导出，实际远端交付使用专用测试仓库。

## B　调度、改进与恢复
- 复查归档 `live-goals/result.json` 的两个不同真实目标、重启后保留计划和五个篡改拒绝。原工程流程使用 Agent 主管，维护流程使用 Rust 调度。各阶段沿用原冻结输入。重放启动命令须返回同一根。
- F27 对领域读取注入连续落库冲突，F28 对真实 Git 工作区只读动作复现相同窗口。保留已返回的原始观察，在当前进程中仅重试记录。按数据根和授权隔离，限制条数和字节，取消、跨项目或重启丢失观察均不能合成结果。见 `red.log`、`f28-red.log` 及对应复测日志。F29 修复已校验的操作员预留计划被重复拒绝，原计划在重启后继续，越权仍拒绝。见 `red-guard.log`、`green-guard.log`。
- 平台改进使用真实的 macOS 备份失败。首次反馈未达，保留该轮。第二次请求 `a939576c` 由 Agent 产生提议与 Feature，独立 CLI 核验签名候选和实际备份。原探针 `5ee2d0fd` 完成，交付 `334aac28` 回读后被接收，原请求收到自动反馈并在修订 11 达到 `finished / delivered`。换回旧 Host 再现错误，五份冻结历史逐值相同。见 `platform/cycle2/{PROOF,verified}.json`。采用仅限本机隔离项目，构建、签名及独立核验由外部验收程序执行，未发布 DevDesk 自仓版本。
- 团队主管两次从实际角色经验讨论生成候选。每轮 1 个原问题、10 个留出和 2 个保留场景，各做 3 次基线与候选配对，共 156 个不同执行。两轮都由独立模型审查、实际采用、后继使用并反馈。首轮修正 probe，次轮保留 probe 并修正 format。用同一输入分别重跑第二版、第一版和原版，值依次为 `(devdesk-smoke,v1)`、`(devdesk-smoke,v0)`、`(stale,v0)`，两份改进历史未变。场景和判据由验收方编写，提案及反馈由真实 Agent 生成。采样对象是工具执行，零模型开销只适用于该工具。见 `team/{pair,rollback,r1-current,r2-current}.json`。
- 主管分工、非测试岗、Standard 和调度对照另查 Rust 用例 `v02`、`v05`、`v06`、`control_modes::v17`、`auto_plan::t10/t11`、`v20`、`v21`、`scoped_segments::t17/t18`。覆盖任务与父流程的选择、独立提案与原角色反馈、真实使用前等待、调度主体、事实变化、拒绝/撤权及并发争用。浏览器四模式选择沿用 PR #14 同源结果。
- Skill 第一轮 15 对来自原现场。旧轮次保持原终态。第 13 次续跑到 6 对后，严格留出样本令基线在真实断言失败后抛出业务拒绝，未产生配对需要的 verdict，平台正确阻断采用。保留该失败及原回执，另立讨论请求，使用仓库 `p5b_skill_improvement.py` 的比较协议，失败产生可检查的否定值，仍须命中真实断言、来源、版本和执行结果。采用后的独立回归另走原严格条件。
- 第二轮请求 `48f96c5f` 的 6 个输入各跑 3 对，36 个运行 ID 各不相同。基线在原问题、附件留出、窄屏留出上共 9 次不通过，另 9 次保留行为通过。候选 18/18。独立审查通过，候选采用后实际使用 `9b84ba32`，原角色反馈 `9c050f40`，请求结束于 `finished / accepted`。再按严格条件分别验证附件和窄屏，各 1/1。切回原 Skill、关闭自动改进后，回退执行 `ce049d78` 在相同提交再次触发原始断言失败，历史未被改写。见原现场 `live-skill-f17-07/RESULT.json` 和 `discussion-retry-14/{FROZEN_COHORT,discussion-round}.json`。运行器沿用了旧源码标签 F27/F28，实测以每轮二进制 SHA 为准，第二轮摘要 `5620f023` 与 F31 运行器相符。

## C　排程与审校

沿用已确认、安装和激活的两个真实分析师包。每个业务按 7 个公开和 3 个留出案例分开送入实际业务岗与独立审查岗。情景判定和正式交付分别固定输入，未将拟发草稿用于授权。原回复和逐例决定见 `real-{scheduling,evidence}/{public,holdout}/{original,decisions}.json`。20 例用于角色判定，完整外部动作另用 A01 和 B01 核验。冻结报告来自 `tests/live/test_delivery_target.py` 的 8 项实际测试。排程对象为 F28，后续 Host 更新不改变报告和摘要。

逐例对照冻结期望，A01–A10、B01–B10 的岗位决定均符合。缺摘要、前置失败、资源不足、冲突、无签字均未放行。受影响确认与无关确认分开，回执丢失要求查原操作。审校拒绝零用例、强制失败、版本不符、统计不符、漏跑义务，原始材料缺失时阻塞，首次失败与复跑分别保存，未知价格不通过预算。两岗均拒绝越权披露。样本原始编号和期望见旧现场 `business-cohort/`，包含正常发布在内的这 20 项均为情景判定。
- 排程初次在 S04 补件中断。一次派发已凭原生停机证据恢复，另一份补件在新轮次创建前被拒绝，原流程未能自动消除未知状态。留存快照，收回未使用的授权，查明 Git 分支不存在，再从清单校验通过的同项目副本接受新申请。见 `s04-snapshot/`、`real-scheduling/first/`、`resumed-business/verified.json`。
- 新排程 `f8f8dea9` 的 5 步全部完成。操作员按 S04 原件 `d6b4e2ca` 具名签署。S05 岗位核对平台确认记录后提交一次转交请求。操作员向专用分支 `codex/agent-teams-acceptance-business-20261213` 写入 [A01 原文](https://github.com/xfork24/devdesk-project-2/blob/6a7c24f2b8d59c38be633f3f5b21a9c9922b5fc7/acceptance/schedule-A01.json)。暂扣 PUT 响应后两次 GET 得同一 blob `9abb434d`、同一 209 字节正文，路径提交数 1。岗位核实原件并交付 S05，具名签署后流程结束。两次相同版本待办并存时，只签主管提交的那一份。该活动是正式排程登记，不代表将来时段已执行。
- 审校 `23b142c9` 收到上述最小正文、GitHub 查询回执和提交，核对活动源、时段和项目内部已有的资源关联。S03 首次确认 8/8 仍判阻塞，缺拒绝断言及 Docker 命令退出状态。操作员退回 S04 草案 `11891274`，未发布。以冻结的测试源复跑 8 例，用 A01 真实分支和提交调用原校验器，5 个错误输入全部被拒。另以独立核验程序验证错误制品和零用例均拒绝，补齐 Docker 查询及历史失败原件，未将新增反例算进原报告。见 `negative-evidence.json`。
- GitHub 写入由无网络权限的业务岗申请，受托操作员按授权代转。改正文、错分支、错收件、撤权由转交程序在发出前拒绝。业务判定、平台确认和外部回执分别核对，不据此宣称 Agent 直接持凭据外写。
- F33 首次尝试只改取证指引时，平台将编译器已绑定的输出读取工具误认成新增工具。旧 Host 和 `confirmed_rules_bind_obligations_to_required_outputs_predecessors_and_human_decisions` 均复现。修复只在相同步骤、执行者和完整访问配置相同时忽略既有工具列表进行源规则检查。新工具、工作区写入仍被拒绝，实际执行权限锁仍须逐项一致。原流程 `23b142c9` 重启后以同一内容预演通过，计划 `815ab266` 仅改 S03 取证说明，前两步执行完全相同，S04 与 S05 人工关口不变。见 `real-evidence/{f33-red.log,active/e-new-preview.json,active/revised-live.json}`、`f33-{red,green}.log`。
- 修订后的 S03 根据本次实际断言和回执建议技术通过，保留初次阻塞。S04 具名签署第二版 `3353cb13`，S05 核查签署记录后，由操作员代转 [B01 原文](https://github.com/xfork24/devdesk-project-2/blob/354dde7c918efa3242d87184760a8e90f52a99eb/acceptance/receipt-B01.json)。同样暂扣响应后仅查询，273 字节、blob `1d7b8cf2`，与授权正文一致。最终核对专用分支从原起点起只有两次提交、两个指定文件、每个路径一笔。排程项目原岗位回读 B01 并明确接收，关联本项目 A01。见 `final-remote.json`、`real-scheduling/active/receiver-result.json`、`real-{scheduling,evidence}/active/{observed,audit}.json`。两份业务回执不含日志、私有对话或成本通过声明。复查两流程均为 completed、各五步完成，登记和发布两步共四处原生签署均绑定确切执行及输出，两个控制器均已关闭。

## D　单机运行
- 发行版 F28 与 `b4d4afe9` 交替两轮。每轮 66 次交接、两条导航各 30 次，交接 P95 基线 23、22 ms，候选 20、21 ms。两入口从用户操作到正确内容可用 P95 最高 31.5 ms，错误和超时均为 0。原件见 `q3-final/{identity,RESULT}.json`。导航核对脚本与仓库版本摘要相同。
- 最终签名版 F33（SHA-256 前缀 `7c9a6b5b4540`）同样交替两轮。交接 P95 基线 51、43 ms，候选 39、35 ms。按实际操作到正确内容可用计，候选「流程与规范」P95 31.6、32 ms，「设置」32、32 ms，全程零错误、零超时。见 `q3-f33/{identity,RESULT}.json`。前序 F32 结果见 `q3-signed/RESULT.json`。
- 本机 100 客户端使用 `tests/performance/joint_frontends.py`、F32 生产 Host、实际 Git 和 Docker。30 秒并发读 3,000、写 300，错误 0，6 项 Docker 测试完成。发送到响应 P95 读 103.08、写 163.53 ms，含发起排队为 105.75、167.40 ms。另跑一轮突发 100 读和 100 写全部完成，争用同一版本为 1 成功、99 冲突、原命令重放一致。停机复查零清理错误。见 `w2-{steady,local}/summary.json`。旧探针 `active_frontends.py` 假设首页返回会话 Cookie，在登录前即失败，计数来自使用正式会话入口的联合探针。这是同机短测，独立负载机与长稳另排。
- Finder 在项目目录落下普通 `.DS_Store` 后旧版备份失败。首次修复可备份，但还原后目录元数据变化导致校验失败。F30 在新清单中排除这类元数据，保留软链接拒绝与旧清单的校验义务。旧备份和新备份均走隔离还原、拒绝直接启动、停原写者、准入、核对项目身份。业务在线快照还原保留 932 条待核对项，损坏、缺项及无归属副本被拒。见 `recovery/{compat,f30}/` 和 `online-rs.log`。
- 用 `tests/live/project_operations.py` 从分页原事件复算原欢迎页的 71 轮、484 次有效调用、37,829,773 已知 token，7 轮用量不完整，71 轮价格未知。逐项比对去重和项目归属。费用告警 `cost_incomplete` 保留，禁止将未知价记为零。S04 未决窗口另有 `effect_unknown`。原件见 `live-feature/meter-c8ef*.json`、`real-scheduling/unresolved-meter.json`。
- F31 定位到历史归档在工作活跃时持续持有写事务。后台调度推迟这类扫描，显式存储维护仍可调用。派发结果落库注入 17 次竞争，旧版只尝试一次。另复现 worker 已撤销写权、派发未消费却缺终态时间的恢复错误。严格核对同一轮停机、失败类型、权限和输出，原排程 S04 在新 Host 下从 `result_unknown` 经原生核对转为 `agent_interrupted_retryable`。见 `driver-sample.txt`、`r31-fixture-red.log`、`r32-red.log`、`real-scheduling/first/{s04-stopped,after-native-inspect}.json`。
- F32 区分短时竞争与持续无回执。输入派发回执在初次落库失败后最多再保留三个重试窗口，耗尽转入核对。17 次冲突后恢复和持续失败不重发分别通过。见 `green32.log`。工程及排程工作流运行 F31，F32 另行编译和回归。
- `scripts/quality/implementation_size.py` 使用 cloc 2.10 和私有 Git 树 `2ecaf325`。相对 `d102b68a`，生产代码 502 文件 / 193,519 行增至 557 文件 / 217,758 行，增加 24,239 行（12.53%）。删除测试路径 0。还原旧备份和新备份的完整项目读回一对逐字段等价。未达缩减 30% 的参考目标。原计划明确不以此签收。单对读回只证明该操作等价。见 `size33-final.json`。

## 回归和口径
- `cargo test --workspace --locked --no-fail-fast -- --test-threads=4` 最后一次全量运行 F32 有 1,113 通过、1 失败、47 显式忽略。失败出在桥接测试客户端拆开发送请求头与正文，鉴权拒绝连接时可能重置。测试改成整包发送，未更改服务端与拒绝断言。以相同并行度重跑工作区全部库测试三次，每次 319 通过、4 忽略，含该失败用例。见 `rust32.log`、`bridge-final-{1,2,3}.log`。F33 规则变更另有原流程、定向和库测试。没有把分批复跑写成一次全量全绿。
- 此前四线程中出现的连接池超时，在 `tool_integrations` 单独复测 38/38 和后续全量均通过。派发回执持续竞争用例已纳入 F32 回归。见 `rust31.log`、`tools32.log`、`green32.log`。验收脚本自身离线测试 97/97 通过，见 `acceptance-unit.log`。
- 本轮未改 Web 实现，原默认包、浏览器全回归及容器覆盖沿用归档，交付候选、导航、真实模型及故障恢复补做实测。原始运行记录仅存于本机，签名二进制和场景输入均按各自版本记录。
