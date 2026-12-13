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


### F12 后续复核与 F13–F15

- F12 的五类同源制品已建成；发行合同首轮 HTTP 正文中断未能复现，保留首次日志。正确 Python 环境下复跑及追加三轮受控追踪均通过，未修改发行合同断言。`f12-package-identity.json`、`f12-release-controlled-results.json` 保存源码与制品身份。完整 Rust 在同一干净提交运行到 Host 测试时，发生一项目录维护 SQLite 锁竞争失败；已完成部分为 1,080 通过、1 失败、47 显式忽略、65 个结果段，不把部分结果记作 Q1 通过。
- F13：真实 Skill 配对停在第 30 个观察前，原材料只写入第一份文件，第一份本地观察尚未保存，第二份文件缺失。原最初瞬时错误未单独留存；在相同“第一文件存在、第二文件缺失”的状态注入观察提交繁忙，旧实现确定失败。修复仅有限重试同一份不可变观察提交，保持命令、文件、指纹、原读集和写权限，不重做文件写入。会话 22 项和治理 8 项通过，包括活动封存持有者、陈旧所有者及真实中断后仍保留未知状态。新回归第一次重启时因测试本身保留存储 Arc 而 `dataset_locked`，释放测试引用后通过，生产独占锁没有放宽。旧 Skill 轮保留 15 个基线和 14 个候选观察；正常取消已请求，仍因原未决材料等待核对，不计完成或正式配对通过。
- F14：原 Feature 独立测试角色读 PRD 成功，读设计的已授予平台操作没有原结果观察，随后按合同保留核对，测试编写与运行均为零。根因中的最初丢失点尚未独立定位。增加“已授予结果、本地观察提交繁忙”的反例，旧实现确定失败；修复有限重试同一份平台观察，不重读业务、不重做操作、不改核对与接纳权限。新增定向回归已通过，完整编排回归继续运行。
- F15：完整 Rust 首败暴露目录维护将 SQLite 短锁标为永久 `storage`。真实持有 `BEGIN IMMEDIATE` 的第二连接可确定复现。工作包与投影的幂等建表入口现沿用已有 SQLite 分类器返回 `storage_busy`，调度可按原策略延后。释放竞争锁后维护成功；原事件游标和业务事实均未改变。没有把通用存储错误静默转为成功。
- 用户调整后的双 Docker Host 基本通信已在 F12 上通过。独立容器、数据库、密钥和 TLS 身份双向投递，查询原回执、原消息重放、同 ID 异内容拒绝、错项目拒绝、断线、接收端重启持久回执及撤销均有原件。诊断驱动仅发送生产协议包；不声明原生角色执行、真实接单业务或跨物理机端到端完成。`docker-basic-f12/protocol-result.json`、`linux-f12-build-identity.json` 保存范围与身份。F13–F15 改变适用输入，最终回归及发行候选另行固定。

### F16：跨调度轮次保留尚未落库的原观察

`89149ba9` 干净提交的完整 Rust 已通过，1,091 项通过、0 失败、47 项显式忽略，共 72 个结果段，原件为 `f15-rust-result.json`。随后真实经理仍在本地 SQLite 繁忙后停止，保存于 `f16-first-failure/`。将原回归的回执读、观察写分别扩为 11 次繁忙，跨越一次有限重试窗口；旧实现确定停在 `NeedsReconciliation`，没有伪造完成。

修复在 Core 中有界保留这一份已消费的正向观察、原会话、原轮次及授权依据，后续轮次先封存原件，期间不再读取第二批或重发输入。缓冲最多 128 批、32 MiB 编码材料，互斥锁不覆盖存储 I/O，持久化竞争的条目轮换处理。取消仍先于新接纳生效；缓冲完成后沿原持久交接与版本校验，陈旧观察不能借新权限接纳。进程中断时尚未持久化的观察不当作成功，仍需原 Worker 核对。

定向验证为会话 23 项、治理 8 项、工具集成 38 项通过，4 项 Docker 留待真实运行；包括更强的繁忙反例、取消后拒绝迟到原观察、旧终态交接、重复及冲突回执。完整 workspace/all-targets Clippy 通过；首次 Clippy 的嵌套条件样式诊断与修复后记录均保留。最终同源回归和制品仍待后续修复稳定后执行。`f16-buffer-before.log`、`f16-conversations-tools-governance.log`、`f16-clippy-02.log` 保存结果。

真实 Skill 新轮已完成 30 次配对，候选 15/15 符合预期；原失败及两个留出类别的基线均失败，两个保留类别基线 6/6 通过。但验收驱动将 token 和费用上限设置为零，且缺少冻结价格，因此平台正确阻塞 `missing_metering`，不能将其记为采用成功。观察总耗时也超过该轮预设 900 秒。旧轮原样保存，不在结果产生后修改额度。另发现 `blocked` 反馈不被原 Delivery 合同接纳，缺计量原因又被合同错误覆盖，需继续修复。后续技术配对将在开测前单独冻结有界 token/时间额度并保留费用未知，不宣称费用预算通过。

### F17：改进反馈的阻塞与不可归因合同

真实 Skill 配对正确产生 `blocked / missing_metering` 后，旧反馈 Delivery v1 只接受 `accepted`、`rejected`、`adopted_use_failed`，启动反馈时又因 `/outcome` 不合法而阻断，覆盖了原应传给提案者的原因。旧合同用真实终态信封校验，3 项测试中 4 个子边界确定失败；补齐新不可变 Delivery v2 以及 Workflow、Skill 反馈流程 v3 后，3 项合同测试和完整 Python 128 项通过。新合同也承接配对评价的 `inconclusive`，继续拒绝未知状态和缺字段。

旧 Delivery v1、流程 v2 均原样保留。新软件领域包为 `0.6.60`、目录 `software-development-20`，Engineering Standard v19 和 Feature v19 / Task v16 不变。目录 445 项检查、索引与打包通过；初次调用了不存在的 `index` 子命令和随后索引过期的打包首败均保留，使用公开 `check --write` 后构建成功。新策略选择反馈 v3；旧轮冻结记录不追改为通过。`f17-feedback-before.log`、`f17-feedback-fixed.log`、`f17-live-python.log`、`f17-package-retry.log` 为原件。

原真实 Feature 另有恢复缺口：Agent 已完成并报告未编写测试，其执行已归为失败，但内部的纯读取平台调用仍需核对，导致重试被阻止；执行级核对又因执行已失败而拒绝。Approver 试图核对工具被正确拒权；经已授权 LocalOperator 的公开 `tool.call.reconcile` 对该平台调用也返回未实现。原件保存为 `f18-first-failure/`，继续修复，不签署无实际核对证明的放行。

### F18：失败步骤内部冻结读取的独立核对

真实 Feature 的独立测试步骤已失败，原 Agent 没有生成测试，但其内部读取还停在待核对。新增确定性回归先复现原执行级核对只能保留失败、工具级核对返回未实现的缺口。现有 `tool.call.reconcile` 对已停止原生调用增加冻结本地值检查：只有无业务变更、代码头、栅栏、许可及额外领域校验的 `PlatformAction::Value` 可使用；不接收调用方回执，不重新执行工具或读取当前值。必须核对原作用域、调用版本、不可变意图、原执行及 Worker 停止和撤权证明，保留原业务版本。

新核对记录及观察与原调用状态原子提交，旧错误观察不覆盖，失败步骤不改为成功，原模型不重发或回复。定向集成验证已通过，包括活动 Worker 拒绝、Auditor/Service 与错项目拒绝、伪造回执及陈旧版本拒绝、相同请求重放与异内容拒绝，以及沿正常入口创建新的重试执行；单元反例覆盖外部读取和各类写入守卫。配置工作流全套 130 项通过、2 项显式忽略，编排 142 项通过，会话 23、治理 8、工具集成 38 项通过、4 项显式忽略。额外定向验证保留具名 Operator、Approver、Auditor 和 Service 的原权限矩阵限制，成功核对走已授权本机操作员。最初误将具名 Operator 当作直接核对者的测试预期被现有矩阵拒绝，已改为反例，未扩张角色权限。完整 Rust、同源 Host 与真实原实例恢复继续执行，当前不声明真实 Feature 完成。原件为 `f18-first-failure/`、`f18-native-read-before-04.log`、`f18-native-read-fixed.log`、`f18-boundaries-02.log`、`f18-configured-02.log` 和 `f18-validation-04.json`。

### Skill 第一轮接受与桌面重启中断

在开测前冻结 2,000,000 token、1,800,000 ms 且不设置未知价格的费用上限后，第一轮实际 Skill 改进已完成 15 次基线、15 次候选、独立 MiniMax 评价、正常采用、实际使用和反馈，结果为 `accepted`。观察合计 650,551 token、611,729 ms、零干预；价格仍未知，不声明费用预算通过。原件为 `live-skill-f17-07/failure-round.json`。

第二轮由实际 Agent Experience 讨论发起，但 Codex Desktop 更新终止了 Host 和观察器。恢复同一数据集后，原执行因停机超过 180 秒进入待核对，未被计为成功。通过正常项目改进策略停用关闭该中断请求，保留其全部部分样本，不拼入新一轮。首次新轮配置正确拒绝已经暴露的留出任务；再次配置也正确拒绝不满足分组合同的试验清单。这些拒绝原样留存。新清单开测前单独冻结两个未执行的输入：响应式 viewport 合同和简介断言失败的严格拒绝路径；已暴露的简介普通路径另作采用后回归。固定原失败、两个留出、既有通过任务及逐侧三次重复标准保持适用，新轮尚未完成。原件为 `live-skill-f17-07/{restart-active-run,interrupted-policy-disable-request,interrupted-policy-disabled,discussion-round}.json`、`discussion-retry-04/FROZEN_COHORT.json`。

新提案随后因读取经验超过原 300 秒步骤时限而进入待核对，候选及配对均未产生。已对比确切经验：驱动选择的是原轮次 `conversation_input` 快照，正文消息为空、仅含继承上下文；稍后目录才出现同一轮的 `conversation_completed` 快照。通过正常策略关闭这次提案，保留输入快照原件、迟到目录及超时记录；继续修复验收驱动，要求等待确切会话和轮次的完成快照，不放宽步骤时限或替换旧请求的冻结来源。`discussion-retry-04/{actual-source-experience,late-experience-directory,proposal-first-failure,disable-policy-request,disabled-policy}.json` 保存对照。

### F19：经验反馈必须选择确切已完成的讨论

旧 Skill 现场驱动只按 `session_id` 取首条目录记录。在真实投影延迟下，它选到 `conversation_input`，其正文消息为空、仅有继承上下文，而同一轮的 `conversation_completed` 稍后才出现。提案因此把 300 秒用在翻阅错误来源上。修复仅等待最多 120 秒，按会话、原讨论轮次和 `conversation_completed` 三项精确选择；完成快照未就绪时不发起改进。不会以别的已完成轮次或输入快照替代。

两个确定性反例分别覆盖“输入快照先出现、同会话别轮已完成、正确完成快照迟到”和“完成快照始终不可用”。旧实现两项失败，修复后两项及全部 Python 130 项通过。`f19-experience-source-before.log`、`f19-experience-source-fixed.log`、`f19-live-python.log` 保存结果。现场新轮另行记录，旧提案、原来源与超时记录保持不变。

F18 也已在真实原 Feature 上完成读取核对：公开入口产生唯一新核对依据及观察，正文与已审阅设计逐字一致，原错误观察和原意图均保留在修订 1，意图数量仍为 1，没有向已停止模型回复。过时的“再次核对失败执行”人工请求经确切材料审阅后被委托拒绝，并向经理说明冻结读取已经核对、测试尚未产生。`f18-live-read-recovery/RESULT.json` 和 `f18-resolve-obsolete-request.log` 为原件。后续经理操作又使原测试执行进入超时待核对，继续按实际记录检查，不声明已经创建或完成新的测试执行。

### F20：同步 F17 遗漏的随库领域夹具

`b0620162` 的完整 Rust 回归在第 8 个结果段停止：239 项通过、1 项失败、5 项显式忽略，不能记为完整通过。失败来自 `configuration_resources::detailed_delivery_catalog_has_content_standards_and_real_diff_ports`：实际夹具 35 种 Delivery，当前源码 manifest 为 36。进一步核对发现随库 `software-development-current.zip` 仍是 `0.6.59`，缺少 F17 的三个新源；测试断言无需调整。

使用公开领域构建入口及同轮 SDK Host 重建 runtime-only 当前夹具，版本为 `0.6.60`，454 个文件。旧 ZIP 保存在 `f20-first-failure/`，历史 `software-development-pre-v7.zip` 不变。原配置资源测试全套 23 项通过，保留 Delivery 数量、规范校验及真实差异端口断言。`f19-rust-result.json`、`f20-rebuild-fixture.log`、`f20-configuration-resources.log` 保存首败和复测。后续完整回归及制品重新固定提交，不使用已停止的 F19 发行流水线结果。

`f6dafb15` 干净提交的完整 Rust 随后通过：1,094 项通过、0 失败、47 项显式忽略，共 72 个结果段；源码前后稳定，原件为 `f20-rust-result.json`。发现 F21 后，在开始下游制品及浏览器验收前正常停止 F20 等待器，未把旧候选的完整 Rust 记为新修复候选的最终结果。

### F21：超时前尚未接纳的补充输入

同一 Feature 的原测试执行在 F18 读取核对后收到 `workflow.step.input`，但仍沿用原执行的起始时间。序列 2 的输入意图已准备，尚无封存、客户端接纳或 Turn，即达到原 1,800 秒时限。原执行级核对先要求 Turn，无法检查“这次补充输入确实未启动”的情况。`f21-first-failure/evidence.json` 保留原输入意图、停止与撤权、旧错误和无法解决的核对；没有把缺少 Turn 单独当作无副作用证明。

修复仅检查这一次原输入：冻结合同、序列、原会话及意图必须一致，封存、客户端与派生 Turn 的不存在版本、无活动 Worker、会话非活动、已结算平台调用及确切停止记录在接纳时再次原子核对。只将未启动输入归为 `input_not_started / not_applied`，保留旧执行历史和预算，通过正常重试创建后继；不伪造模型结果或重发原输入。新增正例在旧实现确定失败，另一个反例确认已实际接纳的 Turn 不能被归为未启动；相关输入子集 7 项通过。

第一次完整配置回归为 131 通过、1 失败、2 显式忽略，捕获新分类抢先覆盖了已有工作区检查点恢复：原应 `waiting_input` 的历史执行变成 `cancelled`。首败与源码指纹保存为 `f22-configured.log`、`f21-existing-continuation-regression/`。修复继续保留原检查点恢复的优先级，完整配置复测 132 项通过、0 失败、2 项显式忽略，原件为 `f22-configured-02.log`。未修改既有测试预期，首败继续保留。

### F22：原输入成功回执之后的接纳回调竞争

Skill 第二轮的新配对在 7 个基线、8 个候选后中断。原输入只发送一次，`open` 与 `dispatch` 成功观察均已持久化，随后本地接纳回调读取 Turn 遇到 `storage_busy`；恢复入口将它误作未确认的外部发送，停止 Worker 并保留未知。`f22-first-failure/evidence.json` 保存确切轮次、Worker、原意图和两个不可变成功观察。

确定性反例同时覆盖异步接纳及下一轮恢复回调。旧实现正例失败、缺失回执反例通过。修复只有在核对确切会话、轮次、原 Worker、原开启意图、阶段及不可变成功回执后才延后本地回调，下一调度轮继续同一持久状态机；原派发资格不能授予第二次发送。缺失或不匹配回执仍保留未知，不推断为未执行。修复后会话 25 项、治理 8 项、工具集成 38 项通过，4 项依赖真实 Docker 的测试留在原显式入口。完整配置 132 项、编排 142 项及 workspace/all-targets Clippy、格式、RPC 清单、架构和文档检查全部通过，原件为 `f22-conversations-governance-tools-fixed.log` 和 `f22-validation-02.json`。同源完整 Rust、制品和现场后继仍待完成。

中断的 Skill 配对已通过正常策略停用关闭，保留全部部分观察、实际 F16 Host 版本及 `policy_changed` 终态；不把修复前后的配对拼成接受结果。修复后的新轮另行冻结真实未执行的严格 viewport、严格简介两个输入，并把已暴露的普通路径保留为额外采用后回归。新候选仍须由真实 Agent 提出，独立评价、采用、实际使用、反馈及回退全部完成才计通过；价格未知不计费用预算通过。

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
