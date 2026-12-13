# 六阶段正式验收记录

2026-12-13，**执行中，尚未签收**。按 [验收与修复计划](ACCEPTANCE_PLAN.md) 执行。起点 `b4d4afe9`，分支 `codex/agent-teams-acceptance`。原件保存在工作区忽略目录 `review/agent-teams/full/b4d4afe9/round-01/`，机器清单、输入指纹和 122 组完整原文分别为 `baseline.json`、`cases.json`；逐命令进度、日志及退出码为 `q1-progress.log`、`q1-results.json`。计划及本记录不会把历史初验计入本轮通过数。

## 执行与修复

| 项目 | 本轮观察 | 证据与后续 |
|---|---|---|
| 固定分母 | D 18、V 22、T 22、N 18、O 22、X 20，共 122 组 | 每组保留原动作与全部判据；共同门禁、联合旅程和十项评分另列 |
| 完整回归 | 权限、出厂、架构、RPC、默认 Node 与 Python 通过；完整 Rust 1,085 通过、47 显式忽略 | `q1-01` 至 `q1-18`；最终取完整命令记录，不以当前部分通过代替 Q1 |
| 补充质量 | 46 项 Python 质量检查、24 项补充 Node/协议检查通过 | `quality-python.log`、`extra-node.log`；阶段五固定样例是局部协议证据 |
| 真实工程入口 | 已建立隔离分支及回归基线，原 main 为 `b6042d241cb1a6f7e4fcc078f6992129e89bad89` | `xfork24/devdesk-project-2` 的 `codex/agent-teams-acceptance-20261213`；初始 SHA `64e5131eb49f791f3ddcfd3849040b6ace45a6f0` |
| 验收脚本修复 F01 | 原入口拒绝用户指定的测试仓库 | 首败 `first-failure-target.log`；支持该仓库的严格分支、SHA 和发布范围校验，57 项相关测试通过；其余仓库规则保留 |
| 无模板真实模型入口 | 新增两个不同目标、规划期间重启、原命令重放、默认配置不漂移及实际计划/产物读回 | `tests/live/probe_goal_planning.py`；已执行并通过，详见下列 V11 原生审计 |
| V06 首败与修复 F02 | 原计量替身对 Skill 场景给同一调用添加第二个身份，累计计量门禁正确阻断。隔离复现同败，修正替身后该完整用例通过 | `q1-18.log`、`v06-isolated-before.log`、`v06-fixed-02.log`；补充真实计量次数断言及错误双计量仍被阻断的反例，完整 Rust 复跑通过 |
| 真实目标与 V11 证据 | 无模板的两个不同目标均由真实 Codex 生成两步图并完成；预留根后、首版计划前重启，原命令重放无重复根，保存选择不变 | `live-goals/result.json`、`live-goals-audit.json`；只读审计核对原生调用、类型化计划摘要、请求→接纳→派发提交游标与实际用量 |
| 审计器反例 | 在真实证据副本注入提案改写、伪造调用状态、乱序提交、重复根和缺用量，五项全部拒绝；原证据复核仍通过 | `goal-audit-mutations.json`，未修改原数据。原始存储本身也先拒绝不可变记录改写 |
| 实际受限执行 | 原生 Codex 角色在 `/work` 写入并测试成功，宿主哨兵读写、根写入和非授权网络均被拒，重放不另执行 | `live-confined.json`；该样本不替代各工程岗位、覆盖层和全部后端矩阵 |
| 真实签核 | 首个 Feature 形成 PRD 和独立角色评审，用户确认后由明确授权的代理身份经正常入口签核，并继续后续工作 | `live-feature/PRD_REVIEW.md`、`user-delegation.json` 及确切请求的 `*-delegated-signature.json`；按用户后续委托逐份审阅后确认 |
| 计费事实缺口 | 两个目标的原生用量可逐次核对，无缺用量轮次；冻结模型未配置价格，金额保持未知 | 共 44 次观测调用、6 个 Turn，1,269,015 tokens；6 个 Turn 的费用未知，未判成本/预算门禁通过 |
| 范围调整 | 用户授权本轮用两个 Docker Host 验证连通和基本功能，不要求跨物理机完整业务；指定两个真实验收业务 | 见验收计划的本轮范围调整；原始判据与替代范围同时保留 |
| 浏览器首败 F03 | Debug 全套 229 通过、1 失败、1 显式性能跳过；失败为工具目录仍断言旧数量 50，当前实际为 52 | 首败日志 `q1-28.log` 与 `browser-first-failure/`；改为逐次核对公开 RPC 当前目录数量，保留引用、刷新、布局和精确导航断言，定向复测通过；完整最终候选待复验 |
| 产品修复 F04 | 同一服务商的后台凭据刷新会清空已加载状态，输入框在填入期间禁用并丢失输入。按 Harness/服务商标记状态，同一选择刷新保留已加载状态，切换选择仍清空；编辑继续绑定原始版本 | `browser-credentials-race-clean.log` 与 trace；`credentials-control-results.json`：旧代码确定性失败，修复后原场景、隔离场景和反例 3 项通过 |
| 完整浏览器复验 | F04 候选 Debug 与 Release 各 231 项通过，性能入口各显式跳过 1 项 | `final-candidate-checks.json`、`browser-final-{debug,release}-03.log`；后续 Core 修复形成新候选，受影响验证另记 |
| 实际 Git/Docker 修复 F05 | 显式 ignored 场景遗漏当前必需的编排 Role，导致工作流创建被正确拒绝。夹具改为声明实际发行默认 Role | `host-real-workflow.log` 首败；`host-real-workflow-retry.log` 真实 Git、六次 Docker、SQLite 与 Artifact 场景通过，20.415 秒；未改变生产准入 |
| 发行与 L0 | 五类正式制品、发行包检验、独立 SDK、纯 L0 与完整 Host 发现、领域模型契约和固定双业务演练通过 | `extended-results.json`；固定双业务仅为协议演练；新增的真实双业务各有分析师会话、委托签名及发行 SDK 编译 |
| Docker 原生矩阵 | 27 项真实 Docker 用例执行通过，但输入指纹检测到执行期间的源码变化，因此整轮门禁保持失败 | `native/native-acceptance.json`；稳定候选必须完整复跑，不以部分通过替代 |
| 稳定原生复验 | 后续稳定候选的 27 项真实 Docker 用例和输入指纹均通过 | `native-final-02/native-acceptance.json`；该轮发生在 F08 Core 修复前，修复后的最终候选须复验 |
| 双业务生成 | 冻结每业务 10 例（7 公开 / 3 留出）后，分析师在空领域生成规则并澄清；两份确切摘要已由实名委托确认并通过发行 SDK 编译 | `business-cohort/manifest.json`、`formal-scheduling/`、`formal-evidence/`；当前尚无 20 例运行通过声明 |
| 主管恢复工具修复 F07 | 两个真实业务都能读到补交材料，但 SDK 生成的主管缺少步骤补件工具，无法继续原执行；后续又发现缺少原执行核对工具 | `real-*/cases/*/latest-controller.json` 保留实际缺工具反馈。生成器补齐 `workflow.step.input`、`workflow.execution.inspect` 和 `workflow.execution.reconcile`；普通配置采用及后继主管保留原角色、模型和权限 |
| 终态交接修复 F08 | 真实经理的供应商终态已完成、Worker 已停止，但本地终态尚未提交时，活动扫描先判为结果未知，造成原终态的版本冲突 | `f08-first-failure/evidence.json`；确定性存储忙反例在旧代码失败，修复后恢复原终态、模型输入和用量均只记一次。完整 Rust、发行与真实流程复验中 |
| 真实 Workflow 改进 | 实际 Codex 提案、5 类任务各 3 次基线/候选配对、MiniMax 独立评审、采用、实际使用、反馈、重启读回及带确切预演的回退通过 | `live-workflow-improvement-02/`；30 次配对执行。Root 提供试验基线和独立断言，候选由 Agent 产出；该轮不代表 Skill、平台改进或全部 G2 通过 |
| Docker 基本通信 | F09 的两个真实 Docker Host 双向 TLS/Ed25519 投递、相同请求核对/重放、不同载荷拒绝、跨项目拒绝、断连、接收端重启及撤销通过 | `docker-basic-f09-02/protocol-result.json`；使用诊断驱动和正式传输实现。缺少原生发件证明的委托后续动作被正确拒绝；不声称原生 Agent 委托全流程通过 |
| 恢复修复 F09 | 实际 A01 在附加容器前停止 Worker，原始停止证明因无容器 ID 被恢复读取排除，导致只读原执行无法核对 | `f09-first-failure/`；旧实现新增定向用例在停止证明断言处失败。停止证明与实际镜像执行来源分开读取，原轮次、权限、工具及停止条件继续适用；旧实现断言失败，修复后定向用例及只读/写工具反例通过；完整候选复验中 |
| F09 完整回归 | 固定提交 `72dfe295` 的完整 Rust 1,086 通过、0 失败、47 显式忽略，格式、风格、架构、文档检查通过 | `f09-validation.json`、`f09-workspace.log`；后续发行流水线在 F10 源码变化前暂停，未将混合源码制品记为最终候选 |
| 启动重放修复 F10 | 真实 Feature 的启动业务已提交，响应读取繁忙后主管重放返回紧缩存储记录，计划编码报 `missing field id`，工具调用一直停在 prepared | `f09-feature-admission/`、`f10-native-start-before-03.log`；定向旧实现复现。仅在已授权的 `workflow.start` 持久回执重放路径恢复运行记录，定向复测验证一次根流程、一次计划接纳、任务内容完整；原实例升级续验，不重建历史 |
| F10 编排回归 | 完整编排集 141 项通过；同一真实 Feature 原实例恢复后完成需求及评审、委托签核和源工作区步骤 | `f10-orchestration.log`、`f10-feature-runtime-upgrade/`、`live-feature/PRD_REVIEW_F10.md`；保留原始二进制指纹并另记运行时升级，未新建根流程 |
| 观察保存修复 F11 | 真实设计步骤已收到助手正文，但观察保存前的持久回执读取繁忙。原逻辑仅重试最后提交，随后停止 Worker 并进入未知结果 | `f11-first-failure/`、`f11-observation-before.log`；旧实现定向复现。有限重试覆盖同一批观察的回执查询、编码和提交，不重发模型输入、不重新轮询替换观察。会话完整 21 项复测通过，包含旧终态交接反例和用量只计一次 |
| F11 同源制品 | 固定 `20f20477`、工作区无差异构建五类正式制品，并通过发行合同 | `f11-package-identity.json`、`f11-packages-results.json`；SDK 与发行 Host 同属该提交。后续 F12 改变适用输入，最终制品须另建 |
| 工具输入确认 F12 | 原设计评审协议有确切 `turn/start` 回执，本地输入身份为空，两个保留观察批次缺少输入确认，严格工具身份检查拒绝继续 | `f12-first-failure/` 保存原协议、会话及定位。后续合法 Codex 工具批次重申同一 Worker 的原输入确认；旧实现新增断言失败，修复后协议 4 项及工具集成 38 项通过，4 项 Docker 显式忽略另验。不同线程、不同轮次及已有身份冲突仍拒绝。更早输入确认未保留的原因尚未独立复现，原实例及后续稳定路径继续核验 |
| 双业务初轮材料审阅 | A01 资源核验通过，排程建议因发布正文越界进入返工确认；B01 原技术错误经正常经理恢复及重试后进入结论确认 | `real-*/cases/*/DELEGATED_REVIEW.md` 及 `delegated-calibration-signature.json`；A01 批准返工，B01 因历史源版本无法独立复算而拒绝当前通过及发布。旧材料作为校准历史，正式正例使用固定候选与同源制品，不豁免缺口 |
| 真实主管两轮改进 | 实际 Codex 从无模板发布首版 Workflow，保留错误候选的失败，随后发布第二版先刷新再核验并完成 | `live-manager-iterations-f09-02/report.json`；原生会话、两版配置和实际产物留存，Root 提供领域夹具与独立断言 |
| 100 客户端诊断 | 本机 Debug W1/W2 各执行 120 秒、12,000 读和 1,200 写，功能错误为零；读 P95 分别 473.13 / 1,058.18 ms，写 P95 分别 586.75 / 1,395.61 ms | `capacity-diagnostic-f09-W{1,2}-steady/`；延迟不满足正式门槛，不能记容量通过。与正式 Release、独立负载及长稳条件分开保留 |
| 实际浏览器准备 | 已在断网、只读源码及根文件系统的容器中核对文件 URL、320px、键盘与可访问树；Playwright 1.58.0 / Chromium 145.0.7632.0 / Node 24.13.0 | `browser-runtime-preflight.log`、`browser-environment-selection.json`；通过普通 Sandbox、Tool、Workflow 与 Standard 配置准备，原 Feature 的环境首败保留 |
| 规模复算 | 两路复算均为 555 个实现文件、216,620 行，相对固定 B0 的 193,519 行净增 23,101 行 | `implementation-size-1.log`、`implementation-size-2.log`；必要新增以原路线图权限、计量、编排、领域与组织能力为主，最终修复候选另算；精简比例不参与签收 |

## 阶段门禁

| 门禁 | 正式状态 | 当前未满足条件 |
|---|---|---|
| G1 | 未运行完成 | 同一候选全部 D/Q、完整自仓真实交付、逐人签署及真实成本 |
| G2 | 未运行完成 | G1、全部 V/Q、三类真实 Agent 候选的独立评价/后继/反馈/回退 |
| G3 / J13 | 未运行完成 | G2、全部 T/Q、真实动态规划/多调度、跨机器与两轮团队改进、六旅程 |
| G4 | 未运行完成 | J13 正式前置、已指定的两个业务各 10 例含 3 留出、分析师真实生成与用户授权确认、真实外部系统 |
| G5 | 未运行完成 | G4、全部 O/Q、独立负载机的完整容量/长稳、业务/故障配额、首用与长期观察 |
| G6 | 未运行完成 | G4、适用 X/Q、两个 Docker Host 的 TLS 连通、双向消息/委托与权限、去重、断连和恢复 |
| J46 / M01–M10 | 未运行完成 | 同一最终候选的六条联合旅程、每项至少 9/10 和独立复现 |

用户已说明本轮暂无独立人员和长期观察记录，并指定先完成可执行验收。尚缺独立人员、独立负载条件和观察时间；两个真实业务已指定并开始生成，跨物理机门槛已按用户要求调整为双 Docker Host 基本功能；不可由脚本、同机进程或修改计分规则抵扣。代码与测试缺陷继续修复、复测；剩余资源就绪后沿相同清单续验。
