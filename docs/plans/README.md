# 计划与验收索引

每个计划使用 `docs/plans/<计划名>/PLAN.md`，同目录只保留 Markdown 契约、执行报告和验收说明。日志、JSON、截图、补丁和临时测试文件不保存为计划交付物；源码回归测试仍在 crates、tests、tests/browser。

待实施方案必须明确标注状态，不能作为已实现的 API 或已通过的验收；核心设计约束同时记录在 [架构设计](../design/overview.md) 和 [仓库指南](../../AGENT.md)。

| 计划 | 报告与证据 | 状态与范围 |
|---|---|---|
| [RSI 产品化改进](rsi-productization/PLAN.md) | [实施记录](rsi-productization/EXECUTION.md) · [三类正式包验收方案](rsi-productization/ACCEPTANCE.md) | 2026-12-27 独立工作树部分实施，正式验收尚未开始。直接使用正式软件开发包，仅保留人工审批，覆盖平台发布与 Host 重启、流程修订、Agent 技能热升级及用后反馈 |
| [配置目录、工作流派发与前台读写延迟](catalog-and-workflow-latency/PLAN.md) | [连接压测与分项诊断](../benchmarks/sqlite-connections-2026-12-26/README.md) | 2026-12-27 [独立分支功能验收](catalog-and-workflow-latency/EXECUTION.md)。P0–P5 目录读取、驱动接续与连接回收已实施，压测待通知 |
| [DevDesk 领域服务运行时](domain-service-runtime/PLAN.md) | [检查点与业务事务契约](domain-service-runtime/TRANSACTIONS.md) · [故障验收与上线](domain-service-runtime/ACCEPTANCE.md) | 2026-12-26 方向已确认，方案待评审，未实施。开发和生产共享内核，生产按领域调用分配，支持跨机恢复、业务补偿、能力绑定、滚动发布和 RSI 回流 |
| [RSI 项目调度与工作流长等待](workflow-scheduling-wait/PLAN.md) | [现场调查与同快照对照](workflow-scheduling-wait/INVESTIGATION.md) | 2026-12-27 [调度与等待修复](workflow-scheduling-wait/EXECUTION.md)已合入 main。[三类 RSI 隔离实测通过](workflow-scheduling-wait/ACCEPTANCE-2026-12-27.md)，覆盖 Agent 自动调度、同一请求跨 Host 重启反馈、流程采用和技能热升级。未复验历史 11 项及并发上界 |
| [DevDesk 自主改进 · 两个内置包](project-improvement-follow-up/PLAN.md) | [静默第五轮](domain-onboarding-autonomy/REPORT-SILENT-5.md) · [三条验收主线](project-improvement-follow-up/PLAN.md#五验收只抓三条主线) | 2026-12-26 [隔离 Feature 研发已暂停](project-improvement-follow-up/EXECUTION.md)。由 RSI 处理五条发现和途中阻塞，覆盖归档经验、内部源码修复、受控上线、复验与复发观察 |
| [DevDesk 内置助手](host-assistant/PLAN.md) | §7 通用验收，[试点记录](host-assistant/EXECUTION.md)和[正式交付记录](host-assistant/DELIVERY.md) | 2026-12-25 已在主数据集启动正式研发，逐项跟踪发布门禁。复用 Agent 配置与执行机制，自动发现和调用 L1/L2，支持自选 Harness 与 Model、DevDesk 仓库研发、热部署和受控重启 |
| [RSI 闭环改进](rsi-closed-loop/PLAN.md) | [R0、R1](rsi-closed-loop/R0-R1.md) · [R2](rsi-closed-loop/R2.md) · [R3–R6](rsi-closed-loop/R3-R6.md) | 2026-12-25 R0–R6 已实施，关闭条件没有全部达到，R7 未做。默认观察真实运行，按平台、流程、智能体归类，分三条通道修复并写回源头 |
| [工作与待办分类、领域包系统改进与诊断 Agent 配置](rsi-workbench/PLAN.md) | [实施步骤](rsi-workbench/PLAN.md#五实施步骤) · [验收标准](rsi-workbench/PLAN.md#六验收标准) | 2026-12-26 [4392 现场与真实诊断验收](rsi-workbench/EXECUTION.md)。分开业务工作与系统改进，两包共用问题、执行和验证页面，独立选择只读诊断 Agent。与自主改进专项分工见第一节 |
| [领域服务页与已加载领域包导航](domain-service-console/PLAN.md) | 计划正文 §3 列出了现状与缺口 | 2026-12-24 已实施，按要求只做了相关检查，未跑全量，见[实施记录](domain-service-console/PLAN.md#八实施记录2026-12-24)。左侧新增「领域服务」和「已加载领域包」；服务规范与调用界面由契约驱动，按输入输出形态组合，新服务不需要改页面；契约增加简介、SLO 与示例 |
| [领域包公共页面集中到外层](shared-catalog-navigation/PLAN.md) | 计划正文 §2 列出了现状与约束 F1–F10 | 已实施，未做统一验收（旧浏览器用例待改）。五个公共页面在外层各保留一份，合并展示所有包的内容并标来源（DO、SD、Core、Custom），Agent 按 Role 两级折叠，讨论和历史先选项目 |
| [新领域包接入与受托研发自主执行整改](domain-onboarding-autonomy/PLAN.md) | [实施与验证记录](domain-onboarding-autonomy/PLAN.md#十实施与验证记录2026-12-23) | 2026-12-23 代码已实施（0、A–G），替身验证通过。静默第一轮已走完但有人工介入，见[报告](domain-onboarding-autonomy/REPORT-SILENT-1.md)和[问题清单](domain-onboarding-autonomy/ISSUES-SILENT-1.md)。[第二阶段计划](domain-onboarding-autonomy/PLAN-2.md)已实施。静默第二轮 2026-12-24 走完并上线，仍有人工介入，未通过验收，见[报告](domain-onboarding-autonomy/REPORT-SILENT-2.md)。静默第三轮 2026-12-25 走完并上线，没有人工流程命令，但中途为修复平台问题重启了 4 次，未通过验收，见[报告](domain-onboarding-autonomy/REPORT-SILENT-3.md)。[静默第四轮](domain-onboarding-autonomy/REPORT-SILENT-4.md)全程自主上线并交接，0 干预、0 重启，开发交付补交一次，原标准 3 未通过。[第三阶段计划](domain-onboarding-autonomy/PLAN-3.md)已实施，四项[整改专项验收](domain-onboarding-autonomy/REPORT-4-FIXES.md)与 A1–A3 自动检查通过，统一检查分段续跑完成。[静默第五轮](domain-onboarding-autonomy/REPORT-SILENT-5.md)已交接，四项整改取得现场证据，整轮未通过 |
| [端到端验收发现的问题](e2e-acceptance-findings/FINDINGS.md) | 打桩日报需求增强端到端验收第 1–9 轮 | 2026-12-21 汇总，待修复。生产者无法运行检查者规则、OCR 服务故障静默为空、调度器空转、经理转述失真等，按优先级列出并附建议修法与已修提交 |
| [委托协议下沉到领域包](delegation-protocol-in-packages/PLAN.md) | 计划正文 §1 列出了 Host 写死的业务代码，§2 说明 worker 受限原因 | 2026-12-21 待评审，未实施，第 9 轮验收后开始。L0 只做通用委托与检查钩子，特权动作做成 L1 `engineering.domain-package/1`，协议和验收规则归领域包；内部包证据互信不重复验证，外部包证据须 L1 签发 |
| [devdesk-host 多机多进程水平扩展](multi-host-scale-out/PLAN.md) | 计划正文 §1 列出了单进程耦合点的盘点 | 2026-12-21 保留方案，暂不实施。按项目分片：项目租约与 epoch fencing、Postgres 控制面、对象存储承载大对象和项目库复制、边缘路由；单机模式仍为默认 |
| [L0/L1 工具定义全部外置](tool-definition-externalization/PLAN.md) | 计划正文 §1.2 列出了写死项 H1–H13 | 2026-12-21 待评审，未实施，本期做 T0–T5，T6 不做。工具定义放在 JSON，实现留在 Rust；显式 `handler` 绑定与注册宏；实现契约规定副作用上限，JSON 只能声明更严格的语义；修订号不再写死 |
| [领域包内服务隔离与基础模板](domain-service-isolation-template/PLAN.md) | 接续 [领域服务生命周期](domain-service-lifecycle/PLAN.md) §8.8 | 2026-12-21 待评审，未实施，本期先做代码层面（S0–S3）。包结构 v3：服务目录、版本化 `shared/`、构建时打包与导入边界；逻辑放在 SDK，模板最薄，托管文件整份覆盖；服务级回滚转入储备 |
| [长期架构改进储备](arch-upgrade/README.md) | 每项一个文件 | 有价值但不排期的架构改进。目前一项：服务级发布回滚 |
| [三计划联合执行清单](joint-execution/PLAN.md) | 记录写回各计划目录 | 2026-12-19 待执行。遗留工作全部条目、架构缺口验收、领域接入剩余代码与打桩日报端到端验收，按阶段逐项执行 |
| [项目默认配置与版本依赖整改](project-configuration-defaults/PLAN.md) | [版本检查审查](project-configuration-defaults/VERSION_AUDIT.md) | 实施与验证中；配置独立并发校验、最新默认值、委托初始化与能力协商 |
| [领域接入与软件开发全流程改进](onboarding-engineering-workflow/PLAN.md) | [故障与代码现状](onboarding-engineering-workflow/FINDINGS.md) · [逐步分工](onboarding-engineering-workflow/WORKFLOW.md) · [缺陷与复验条件](onboarding-engineering-workflow/VERIFICATION.md) | [实施与验证记录](onboarding-engineering-workflow/EXECUTION.md)。每个文件有唯一归属和交付版本，两位主管按任务调度，同一步骤在一个会话内多轮执行 |
| [领域服务嵌套调用与外部接入全流程](domain-onboarding-service/PLAN.md) | [通用契约](domain-onboarding-service/COMPOSITION.md) · [多轮协作](domain-onboarding-service/COLLABORATION.md) · [组织边界](../design/organization-boundaries.md) · [实施步骤](domain-onboarding-service/IMPLEMENTATION.md) · [本轮验收](domain-onboarding-service/ACCEPTANCE.md) · [执行与验收记录](domain-onboarding-service/EXECUTION.md) | 2026-12-16 统一验收暂停，尚未放行。单 Host 内统一注册、嵌套调用、建模与研发往返、验收及热上线。明确客户数据、个人经验、RSI 和成本归属约束 |
| [L2 领域服务与 L3 领域前端改造](domain-services/PLAN.md) | [分包迁移](domain-services/PACKAGES.md) · [协议](domain-services/CONTRACTS.md) · [验收](domain-services/ACCEPTANCE.md) · [执行记录](domain-services/EXECUTION.md) | 三包迁移、电商退役和统一验收，技术结果与真实业务签署分列 |
| [L1 通用材料处理与报表能力增强](l1-material-capabilities/PLAN.md) | [增强后全景大图](../design/assets/l0-l3-target.svg) · [现状对照](../design/capability-map.md) | 2026-12-15 [M1–M3 实现及验证](l1-material-capabilities/EXECUTION.md)，待真实盲测与跨包试点。以打桩日报与收货对账验证表单定位、OCR 校准、结构化提取和多表计算，文档转换单独评估。 |
| [领域接入统一主流程](domain-onboarding-orchestration/PLAN.md) | [验收与放行条件](domain-onboarding-orchestration/ACCEPTANCE.md) · [执行记录](domain-onboarding-orchestration/EXECUTION.md) | 2026-12-15 接入包 0.4.1 已在本地工作台启用并完成分项初验，待真实双包联跑。新建与扩展共用一条接入主流程，由接入主管组织研发、试装、验收、上线和首单核验。保留旧流程可追溯性。 |
| [通用领域工作台与团队型领域包](domain-team-packages/PLAN.md) | [进度](domain-team-packages/EXECUTION.md) · [架构复查与 L1 方案](domain-team-packages/ARCHITECTURE.md) · [定义](domain-team-packages/DEFINITION.md) · [验收](domain-team-packages/ACCEPTANCE.md) | 2026-12-15 已有包扩展、L1 目录与材料能力、日报 0.2.0 已隔离联测。P6 回退演练通过，P7 已验证入口。真实签署、首单与改进效果待验。 |
| [领域包接入工作流](domain-onboarding/PLAN.md) | [接入团队、隐式 DSL 与 RSI](domain-onboarding/WORKFLOW.md) · [平台与 Feature 契约](domain-onboarding/CONTRACTS.md) · [验收方案](domain-onboarding/ACCEPTANCE.md) | [开发与分项初验已收尾](domain-onboarding/EXECUTION.md)，[P5 隔离技术验收](domain-onboarding/P5-EXECUTION.md)。接入和软件研发默认全自动调度，精简原 Feature、Task 并修订 Standard。首轮验证同 Host 跨项目嵌套委托、三次接入人审、受管发布及固定工作流生成建筑日报和网页收发。 |
| [RSI 增强计划](agent-rsi/PLAN.md) | [六条改进路径](agent-rsi/ACCEPTANCE.md) · [跨项目验收 E1–E8](agent-rsi/ACCEPTANCE.md#跨项目实测) | [执行中，未完成全量验收](agent-rsi/EXECUTION.md)。每个 Agent 默认继承内核 RSI，按自身运行配置学习。同一 Agent 默认跨项目参考通用经验，项目专用经验隔离，Skill 由各项目独立验收和采用。Skill、Workflow、平台均支持出错和聊天触发。 |
| [Agent Teams 六阶段总计划](agent-teams-roadmap/PLAN.md) | [1 可信执行与代码瘦身](agent-teams-roadmap/01-delivery/PLAN.md) · [2 领域业务分析师、全自动调度与改进](agent-teams-roadmap/02-standard-rsi/PLAN.md) · [3 多方调度与团队学习](agent-teams-roadmap/03-team-rsi/PLAN.md) · [4 领域接入](agent-teams-roadmap/04-domain-onboarding/PLAN.md) · [5 持续运行](agent-teams-roadmap/05-operations/PLAN.md) · [6 组织协作与多 Host](agent-teams-roadmap/06-organization/PLAN.md) | [1–3 合并记录](agent-teams-roadmap/03-team-rsi/EXECUTION.md) · [4–6 主线初验](agent-teams-roadmap/EXECUTION.md#第二批主线初验)。六阶段功能已合入，正式验收和十项能力评分待执行。 |
| [DevDesk 架构与模块质量治理计划](architecture-quality-governance/PLAN.md) | [P0 基线报告](architecture-quality-governance/BASELINE.md) · [架构–功能地图](architecture-quality-governance/ARCHITECTURE-FUNCTION-MAP.md) · [P1/P2 试点与运行手册](architecture-quality-governance/P1-P2.md) · [P3/P4 首批实施与验收](architecture-quality-governance/P3-P4.md) · [P5a 团队主管](architecture-quality-governance/P5A.md) · [P5b 测试工程师](architecture-quality-governance/P5B.md) · [P5c DevDesk Manager](architecture-quality-governance/P5C.md) | P0 已发布到 `main`。P1/P2 首轮治理验证通过。P3/P4 交付能力目录和领域模型试点。P5a、P5b 分别实现 Workflow 和 Skill 的改进路径，共用 L0 Capability 协议。 |
| [2026-12-11 架构整改执行总览](architecture-review-2026-12-11/PLAN.md) | [26 条发现的复核](architecture-review-2026-12-11/REVIEW.md)、5 份实施计划、[联合验收](architecture-review-2026-12-11/INTEGRATION.md) | 五条线已合入本地 `main`，本地功能验收通过。正式 100 前端容量矩阵与发布外部门禁待复验 |
| [浏览器事件与容量验收](architecture-review-2026-12-11/browser-capacity/PLAN.md) | [基线与验收记录](architecture-review-2026-12-11/browser-capacity/VALIDATION.md) | 共享订阅与事件预算已实施。正式 W1/W2 双层矩阵待独立负载环境 |
| [平台安全加固、存储彻底泛化与生态工程化（P0 + P1）](platform-hardening-and-ecosystem/PLAN.md) | [执行记录](platform-hardening-and-ecosystem/EXECUTION.md) | Phase 1 实施中，通用扩展账本已接入 OCC、调度提示、归档与永久删除，工程存储切换与 v65 基线待完成。 |
| [领域中立残留清零与规模演进计划](domain-agnostic-residual-cleanup/PLAN.md) | 源自 [执行后复审报告](domain-agnostic-platform/EXECUTION.md)，Wave 1 与 Wave 2 验收均已记入计划正文 | ✅ 全部完成（Wave 1 R1–R5 全部清零并锁定 `check-architecture.py` 0 hits；Wave 2 E1 进程内 `wasmi` 100 并发 WASM Worker、E2 `devdesk-spi` 子 crate 拆分、E3 签名外部进程 L1 扩展动态加载协议全部验收通过） |
| [彻底领域无关化、多领域扩展与代码瘦身](domain-agnostic-platform/PLAN.md) | [执行后复审与验收报告](domain-agnostic-platform/EXECUTION.md) | ✅ 已完成（Phase 0 → Phase 5 全部验收通过并提交至 `main`，工程债务棘轮清零 0 files / 0 hits，纯 L0 `--no-default-features` 零工程依赖，20 并发领域、100 并发协议客户端与外部独立 SDK 闭环通过。正式浏览器容量见单 Host 并发合同） |
| [双分支合入计划](arch-harness-merge/PLAN.md) | [合入执行报告](arch-harness-merge/EXECUTION.md)、[主线复验](arch-harness-merge/MAIN-FEATURE-ACCEPTANCE.md) | `arch-independency` 的 P0–P5 和 `harness-integration` 均已合入 `main`。初次合流对齐了 11 处交叠。 |
| [架构独立性改造](arch-independency/PLAN.md) | [审阅报告](arch-independency/REPORT.md)、[审计清单](arch-independency/AUDIT.md)；[内核 SDK](../sdk/kernel-sdk.md)、[Web SDK](../sdk/web-tooling.md)；[执行报告](arch-independency/EXECUTION.md)、[进度总览](arch-independency/PROGRESS.md) | 内核改为领域无关，工程能力迁为内置扩展模块；用第二个领域 ecommerce-outbound（下单、库房操作、物流配送三个流程）验证抽象；消除内核、Web Core 与领域包之间的源码级耦合，建立版本协商、脚手架与构建独立；不做兼容层，移除单体测试模式；六个阶段交付（P0 守卫、P1 协议核心、P2 Web 与测试、P3 第二个领域、P4 工程迁移、P5 收尾）；与 Harness 扩展计划的十一处交叠见计划 0.5 节 |
| [Harness 扩展共享地基](harness-shared-foundation/PLAN.md) | [批次 B 产品验收](harness-shared-foundation/EXECUTION.md#批次-b-产品验收) | 共享 ACP 和宿主 MCP 已接入。每个 worker 绑定唯一轮次，早到请求唤醒调度，终态撤销旧令牌 |
| [mcode Harness 接入](mcode-harness/PLAN.md) | [批次 B 产品验收](harness-shared-foundation/EXECUTION.md#批次-b-产品验收) | mcode 0.7.9 的 Linux arm64 正式镜像通过两步依赖工作流和冻结权限验收 |
| [opencode Harness 接入](opencode-harness/PLAN.md) | [批次 B 产品验收](harness-shared-foundation/EXECUTION.md#批次-b-产品验收) | OpenCode 2.4.1 的 Linux arm64 正式镜像通过两步依赖工作流和冻结权限验收 |
| [zcode Harness 接入](zcode-harness/PLAN.md) | [主线复验](arch-harness-merge/MAIN-FEATURE-ACCEPTANCE.md#harness-复验)、[发布记录](harness-shared-foundation/EXECUTION.md#批次-b-产品验收) | Host 提供固定官方源码的本地构建配方。已有真实模型工作流、宿主 MCP 和凭据回调记录。 |
| [pi Harness 接入](pi-harness/PLAN.md) | [批次 A 验收](harness-shared-foundation/EXECUTION.md#批次-a-验收) | Pi 1.6.0 已接入。Linux amd64 和 macOS arm64 原生验收覆盖讨论、冻结权限、步骤工具和 v24 数据集升级 |
| 跨 Harness 软件工程 | [定义与验收](mixed-harness-workflow/EXECUTION.md) | 从 Feature v6 与 Task v5 派生可选 Standard，按岗位绑定不同 Harness，由 Codex 项目经理使用 Agent 调度 |
| [领域插件化改造](domain-plugins/PLAN.md) | [实施与验证](domain-plugins/EXECUTION.md) | 空领域、独立制品、双端热切换和三种调度的真实软件交付已记录。当前实现见 [v0.5 领域包](../design/domain-platform.md) |
| [工作台与存储性能优化](workbench-storage-performance/PLAN.md) | 工作台延迟评估（原文件已删除，用 `git show f34bcaf3:docs/benchmarks/workbench-latency-2026-11-23.md` 读取）、[阶段验收](workbench-storage-performance/VALIDATION.md) | 剩余工作由[整合计划](performance-consolidated/PLAN.md)接续。P0、P1 及 Web 分包已验收。完成本机负载诊断，继续使用 SQLite。正式 100 前端容量验收待独立负载环境 |
| [数据目录清理与存储改造](dataset-storage-cleanup/PLAN.md) | [项目存储审计](dataset-storage-cleanup/PROJECT-STORAGE.md)、[`data2` 实施与验收](dataset-storage-cleanup/DATA2-ACCEPTANCE.md) | `data2` 的压缩归档、历史读取、终态会话清退和旧副本删除已验收。完整 SQLite 冷热分层待实施。 |
| [工作台 P95 性能改进](workbench-latency-slo/PLAN.md) | [阶段验收](workbench-latency-slo/VALIDATION.md)、2026-12-07 复测（原文件已删除，用 `git show f34bcaf3:docs/benchmarks/workbench-workflow-2026-12-07-rerun.md` 读取） | P0 至 P3 已验收，P4 由[整合计划](performance-consolidated/PLAN.md)接续。目标为简单操作 P95 ≤ 200 ms、复杂或级联操作 P95 ≤ 500 ms，覆盖冷启动、深链、常用交互和工作流本地交接 |
| [SQLite 并发改进与查询解耦](sqlite-read-models/PLAN.md) | [P0–P5 连接回收与读冲突](sqlite-read-models/CONNECTIONS.md) · [S0–S5 调度与功能验收](sqlite-read-models/SCHEDULING.md) · [调度压测与三版对比](../benchmarks/scheduling-2026-12-26.md) · [实施边界](sqlite-read-models/EXECUTION.md) · [功能验收](sqlite-read-models/VALIDATION.md) · [上一轮性能复盘](project-write-contention/PERFORMANCE.md) | 2026-12-26 P0–P5 新建项目 v68 试点，默认仍为 v66 |
| [项目写事务与连接池优化](project-write-contention/PLAN.md) | [SQLite 写隔离设计](project-write-contention/SQLITE-ISOLATION.md) · [逐请求分析](project-write-contention/ANALYSIS.md) · [实施与验收](project-write-contention/EXECUTION.md) | 新建项目 v67 试点，按流程实例与背景 ID 分离写入。既有 v66 保持原状 |
| [单 Host 并发与资源设置](host-concurrency-tuning/PLAN.md) | [功能验收](host-concurrency-tuning/VALIDATION.md) · [执行记录](host-concurrency-tuning/EXECUTION.md) | 已完成两版四组本机核心对照。20 步、10× 历史及单变量多轮复测未完成 |
| [性能改进整合计划](performance-consolidated/PLAN.md) | [2026-12-24 压测结果](../benchmarks/performance-2026-12-24.md) | 2026-12-24 已实施并复测。合并三个性能计划的剩余工作：目录同步循环、回归门禁、调度提示、流程写事务、服务账本长尾、冷启动 |
| [性能提升](performance-2026-12-23/PLAN.md) | [性能测试报告](../benchmarks/performance-2026-12-23.md) | 任务 1、2、3、5 已实施，其余由[整合计划](performance-consolidated/PLAN.md)接续 |
| [出厂模型与工程规范整理](default-configuration-refresh/PLAN.md) | [实施与验收](default-configuration-refresh/EXECUTION.md) | 完成。三种出厂 Model、隔离重置、真实 Feature 与三个 Task 闭环通过 |
| [工作流故障恢复与升级](workflow-recovery/PLAN.md) | 实施中 | Agent 自修、经理接手、实际重跑预算、历史与人工升级 |
| [工程库存储改造与百万级容量评估](project-payload-storage/PLAN.md) | [实施与验收](project-payload-storage/EXECUTION.md)、[容量与 I/O 报告](project-payload-storage/PERFORMANCE.md) | 正式工程库已迁移至 project 61，达到 120 MB 容量目标。部分相对 P95 探针仍有差距，百万级使用现有数据推算 |
| [架构与代码文档重写](architecture-documentation-rewrite/PLAN.md) | [实施与验证](architecture-documentation-rewrite/EXECUTION.md) | 2026-11-19：P0–P5 完成；重写架构和代码手册，24 篇旧页合并删除，文件索引独立；文档/架构检查与 8 项检查器回归通过 |
| [精简版性能基准与后续优化](streamlined-workflow-performance/PLAN.md) | [基准](streamlined-workflow-performance/BASELINE.md)、[执行](streamlined-workflow-performance/EXECUTION.md) | 2026-11-19：详细版出厂退役，精简版完整交付 22 分 54.790 秒；两项中断修复已回归，新性能计划待实施 |
| [默认 Feature / Task 开发流程精简](default-workflow-simplification/PLAN.md) | [实施](default-workflow-simplification/EXECUTION.md)、[本轮验收](default-workflow-simplification/ACCEPTANCE.md)、[变基合入](default-workflow-simplification/MERGE.md)、[main 续验](default-workflow-simplification/FOLLOW-UP.md)、[性能](default-workflow-simplification/PERFORMANCE.md)、[退役清单](default-workflow-simplification/RETIREMENT.md) | 已合入本地 main；续验单 Task/Feature 完成真实交付，最终 Rust 627、浏览器 128 项覆盖通过。新默认及通知合并已定向验证；本轮原生含返工用时 29 分 18.6 秒，五分钟目标未达成 |
| [工作流性能与可靠性修复](workflow-performance-remediation/PLAN.md) | [接续清单](workflow-performance-remediation/FOLLOW-UP.md)、[合入验证](workflow-performance-remediation/MERGE.md)、[阶段验收](workflow-performance-remediation/ACCEPTANCE.md)、[实施](workflow-performance-remediation/EXECUTION.md)、[第二批](workflow-performance-remediation/CONTINUATION.md)、[性能](workflow-performance-remediation/PERFORMANCE.md)、[存储诊断](workflow-performance-remediation/STORAGE-DIAGNOSTIC.md)、[预算边界](workflow-performance-remediation/BUDGET-DESIGN.md) | 两批局部修复已合入本地 main。S0 完成，S1–S7 剩余修复和验证见接续清单。完整 Feature 和正式容量矩阵暂缓 |
| [评审拒绝后的经理决策、有限返工与人工批准](review-rejection-and-approval/PLAN.md) | [实施与验证](review-rejection-and-approval/EXECUTION.md)、[合入验证](review-rejection-and-approval/MERGE.md) | 已合入本地 main；三种返工与共享额度、人工例外、根经理页子审批及流程定位；Rust/Chromium 回归通过，真实模型及 4318 显式采用未执行 |
| [main 三项改动联合验收与性能改进](integrated-workflow-performance-acceptance/PLAN.md) | [阶段验收](integrated-workflow-performance-acceptance/ACCEPTANCE.md)、[性能基准](integrated-workflow-performance-acceptance/PERFORMANCE.md)、[后续修复计划](integrated-workflow-performance-acceptance/FOLLOW-UP-PLAN.md)、[实施记录](integrated-workflow-performance-acceptance/EXECUTION.md) | 已按用户要求暂停测试并交付阶段结果；最新后台回归/子流程审批通过，完整 Feature 和正式100浏览器容量未通过；未解决问题另列计划，未继续执行 |
| [项目经理通过事件自主推进工作流](event-driven-project-manager/PLAN.md) | [实施与验证](event-driven-project-manager/EXECUTION.md)、[main 合入验收](event-driven-project-manager/MERGE.md) | 已完整合入本地 main；Rust 392、debug/release 各 85、证据回归 33 项通过；真实 Feature 42 步已复核，feature worktree 和分支已清理 |
| main 剩余改动整理 | [内容与定向验证](main-uncommitted-review/EXECUTION.md) | 运行诊断、权限恢复与执行页改动已复核；定向回归通过，未运行完整 workflow/Feature 交付回归 |
| [Workflow 执行性能与运行稳定性](workflow-runtime-performance/PLAN.md) | [分工边界](workflow-runtime-performance/SCOPE.md)、[真实运行验证](workflow-runtime-performance/LIVE.md)、[验收](workflow-runtime-performance/ACCEPTANCE.md) | 独立 worktree 实施中；真实 Git/Docker、Codex 原生衔接与 Host 中断恢复已验证，完整 SLA 未通过；公共存储、调度、执行页与 100 前端容量待联合 |
| [单 Host SQLite 底层并发重构](single-host-concurrency/PLAN.md) | [工作流运行时 100 前端验收合同](single-host-concurrency/ACCEPTANCE.md) | P0/P1 实施中，P2–P6 待实施、待验收；独立前端项目上下文、并发读、所有修改入口的资源级乐观校验、SQLite 短事务、最终一致视图与事件分发 |
| [配置加载优化](configuration-loading-performance/PLAN.md) | [性能分析](configuration-loading-performance/ANALYSIS.md)、[W0–W3 验收](configuration-loading-performance/EXECUTION.md)、[W4–W7 验收](configuration-loading-performance/W4-W7.md) | W0–W7 已完成；轻量索引/正文、版本缓存与取消、后台模型目录、编译与成员索引；debug/release 同条件各场景 30 次对比及回归通过 |
| [配置归属、权限简化、本地安装与讨论展示](configuration-permissions-runtime-discussion/PLAN.md) | [实施与定向验收](configuration-permissions-runtime-discussion/EXECUTION.md)；已实施 | 整合六项需求及两项调整：项目工具接入说明、Profile 直用并删除执行授权、Harness/Sandbox 拆分及运行资源删除、本地安装与登录反馈、Workflow 内嵌调度、讨论原始信息新标签页及增量消息简化 |
| [Agent 完整能力与自由讨论及经验访问](agent-capabilities-discussion-experience/PLAN.md) | [实施验收](agent-capabilities-discussion-experience/EXECUTION.md)、[合并回归](agent-capabilities-discussion-experience/MERGE.md) | 已合并本地 main，合并回归通过；统一 Agent 完整能力装配；Workflow 只负责调度；支持无项目对话及 Agent 在当前对话中读取现有经验，修复工具裁剪引发的权限冲突 |
| [代码规范、Lint 体系与 CI 建设](code-standards-lint-ci/PLAN.md) | [独立评估](code-standards-lint-ci/ASSESSMENT.md)、[补充验收](code-standards-lint-ci/ACCEPTANCE.md)、[原执行报告](code-standards-lint-ci/EXECUTION.md)、[原问题记录](code-standards-lint-ci/ISSUES.md) | main 补充实施完成；Rust 291 项、debug/release 浏览器各 57 项通过；已修正原问题分类、门禁缺口与 CI 依赖判断 |
| [源配置信封扁平化](source-envelope-flattening/PLAN.md) | [评审](source-envelope-flattening/REVIEW.md)、[实施与验收](source-envelope-flattening/EXECUTION.md)、[验证报告](source-envelope-flattening/VALIDATION.md) | 已完成；151 源、Rust 236 项、浏览器 debug/release 各 51 项通过；真实 Codex Feature 42 节点完成，两次精确发布，证据复核与现场封存完成 |
| [合同版本去硬编码](contract-version-decoupling/PLAN.md) | [实施与验收](contract-version-decoupling/EXECUTION.md) | 部分实施（2026-11-12）；W01-W05+W08+W09 完成：结构识别、白名单枚举化、读取机制外置、normalize-plan 删除、check-defaults 脚本；W06 大文件重构等后续工作保留；W07 展示过滤与残留版本门禁已在源信封扁平化中清理 |
| [出厂配置精简与 dsh/minimax/glm 栈补全](configuration-slimming-dsh-stack/PLAN.md) | [实施与验收](configuration-slimming-dsh-stack/EXECUTION.md) | 已完成（2026-11-12，W4 门禁能力化当晚按用户决定回滚）；61 个历史修订删除、dsh 双栈补全（PM 为普通 agent 形态）；出厂 codex 修订链维持 main 原版本；测试全绿 |
| [DSH 工具执行桥](dsh-tool-bridge/PLAN.md) | 提案·挂起（源自 review/plans p14） | 用户决定暂维持仅 codex 调度；SDK 协议扩展或容器内插件旁路方案已论证，等上游发版意愿恢复时重启 |
| [现行系统文档补全](current-documentation/PLAN.md) | [实施与验收](current-documentation/EXECUTION.md) | 已完成；5 篇新文档（工作流与编排/运行时权限/存储/讨论与经验/Web 工作台）、8 处漂移修复与 --normalize-plan v6 化；host 32 项测试通过；版本锚点机制按用户决定撤回 |
| [Standard 不可变规范快照](standard-snapshot/PLAN.md) | [实施与验收](standard-snapshot/EXECUTION.md) | 已完成；独立 worktree 合入 main 后统一验证，真实双 Task / Feature 62 节点闭环、切换历史与独立发布包通过 |
| [Delivery 分类与内容规范](delivery-content-specs/PLAN.md) | [实施与验收](delivery-content-specs/EXECUTION.md) | 已合并 main；21 种 Delivery 全关联 Spec，真实 Diff 接入交付与评审；214 项 Rust、debug/release 各 44 项浏览器及真实 Docker 验收通过 |
| [源配置与执行解析](../design/configuration.md) | [实施验收](source-configuration/EXECUTION.md) | 已合入本地 main；源协议 v2、权限独立、文档规范复用、按需视图；207 项 Rust、debug/release 各 43 项浏览器及独立 macOS 包通过；只支持新数据 |
| [Harness 驱动工作流改造](harness-workflow-orchestration/PLAN.md) | [实施验收](harness-workflow-orchestration/EXECUTION.md)、[main 合并验收](harness-workflow-orchestration/MERGE.md)、[合同](harness-workflow-orchestration/CONTRACT.md) | P0—P8 已完成并合并 main；202 项 Rust、debug/release 各 43 项浏览器、实际 Git/Docker/权限、真实旧库升级及独立 macOS arm64 包通过；追加无人值守 Feature 22/Task 20、两轮 TDD 完整证据与 PR #35/#36 通过，0 人工 approve/旁路/豁免；编排当前支持 Codex |
| [Workflow 通用步骤与业务配置改造](workflow-business-configuration/PLAN.md) | [执行记录](workflow-business-configuration/EXECUTION.md)、[合同](workflow-business-configuration/CONTRACT.md)、[硬编码审查](workflow-business-configuration/AUDIT.md) | 已实施；Ubuntu 当前合同仅 Codex 验收通过：154 项 Rust、debug/release 各 41 项浏览器、独立 Linux 包，真实 Feature 21 步 / Task 18 步及 PR #29/#30 完成；不迁移旧开发数据 |
| [默认模板资源与重置模板定义](configuration-template-reset/PLAN.md) | [实施验收](configuration-template-reset/EXECUTION.md)、[合同](configuration-template-reset/CONTRACT.md) | 已实施；Ubuntu 当前 global 13 / project 44 合同通过完整检查与独立 Linux 包；重置、重启后真实 Codex 按归档项目绑定继续运行，旧任务、产物及凭据保留 |
| [架构与实现基线 v0.4](devdesk-v0.4/PLAN.md) | [基线核对与验证记录](devdesk-v0.4/EXECUTION.md) | 当前源码 e4fbcae；Role/Capability、Workflow v3/任务配置、模型与人类 Approve、引用恢复、接入及全局讨论；macOS 179 项 Rust、双 profile 各 33 项浏览器通过，Ubuntu 历史验收与新增待验边界分别保留 |
| [Ubuntu 六项改造验收](ubuntu-six-plan-acceptance/PLAN.md) | [执行记录](ubuntu-six-plan-acceptance/EXECUTION.md) | 已通过用户最终判据；165 项 Rust、双 profile 各 31 浏览器、Codex 完整闭环、独立 Linux 包；修复四项产品问题，MiniMax 模型能力限制单列 |
| [设置、配置与执行工作台改进](settings-navigation-usability/PLAN.md) | [实施报告](settings-navigation-usability/REPORT.md)、[Ubuntu 补验](ubuntu-six-plan-acceptance/EXECUTION.md) | 已实施；Ubuntu 导航、反馈、连接、AgentID、阶段布局与完整 Codex 工程通过 |
| [Workflow Step 任务指令改造](workflow-step-task-instructions/PLAN.md) | [实施记录](workflow-step-task-instructions/EXECUTION.md) | 已实施；可编辑任务、Role/Skill/Spec 逐轮冻结、权限后继与完整路径隔离；152 项 Rust、双 profile 浏览器、真实 Codex 与独立发布包通过，DSH 为原生 SDK 模拟模型验证 |
| [DeepSeek Harness 多模型服务商接入](dsh-model-providers/PLAN.md) | [实施记录](dsh-model-providers/EXECUTION.md) | 已实现；阶段回归、固定 DSH 模拟协议与独立包真实 Codex 通过；历史 macOS 结果保留；Ubuntu 补验和 MiniMax 实测边界见本轮六项报告 |
| [工具与技能接入](tool-skill-integrations/PLAN.md) | [实施记录](tool-skill-integrations/EXECUTION.md) | 已实施；Ubuntu 本轮补验见六项改造验收报告，历史 macOS 结果保留 |
| [Permission 资源与运行时版本绑定](permission-runtime-bindings/PLAN.md) | [实施记录](permission-runtime-bindings/EXECUTION.md) | 已实施；统一文件/UI、确切目标绑定与后继 Session 生效，macOS 自动化、双供应商原生边界和真实 Codex 改绑通过；Ubuntu 原生边界、真实 Codex 与五个进程退出边界补验见本轮六项报告 |
| [Role、Capability、Workflow 与项目配置重构](role-capability-project-configuration/PLAN.md) | [实施记录](role-capability-project-configuration/EXECUTION.md)、[契约](role-capability-project-configuration/CONTRACT.md) | 五组配置导航、Role/Capability/Agent、显式规范、可选基线、独立子流程及按阶段区分能力的默认配置；macOS 自动化与真实 Codex 工程闭环通过，Ubuntu 补验见本轮六项报告 |
| [内建默认套件与 Role](builtin-defaults-and-roles/PLAN.md) | [执行记录](builtin-defaults-and-roles/EXECUTION.md) | 已实施的历史方案；后续入口与自动绑定重构见 Role、Capability、Workflow 与项目配置计划 |
| [架构与实现基线 v0.3](devdesk-v0.3/PLAN.md) | [当轮执行记录](workflow-and-workbench/EXECUTION.md) | 2026-11-09 历史基线；当前领域、配置与运行合同见 v0.4 |
| [架构设计 v0.2](devdesk-v0.2/PLAN.md) | 实施证据见下面各计划 | 原始领域与架构设计基线 |
| [原型实施](devdesk-prototype/PLAN.md) | [F0–F5 与平台报告索引](devdesk-prototype/README.md) | 原型 Linux/macOS 验收记录 |
| [领域与工程接入基础补强](domain-hardening/PLAN.md) | [验收](domain-hardening/domain-hardening.md) | H1–H4 已完成，保留实际平台边界 |
| [每项目数据库与全局配置库](project-databases/PLAN.md) | [验收](project-databases/project-databases.md) | 已实施；独立计划文件为本次按原需求补录 |
| [真实工程接入](real-engineering-integration/PLAN.md) | [R0–R8 最终验收](real-engineering-integration/R8-acceptance.md)及同目录证据 | macOS Web 真实闭环通过 |
| [Web 平台与系统凭据](web-platform-and-credentials/PLAN.md) | [补充验收](web-platform-and-credentials/web-platform-and-credentials.md)及同目录证据 | macOS/Linux 系统凭据、Ubuntu 双 Harness Web 闭环与发布包通过 |
| [Ubuntu Web 验收](ubuntu-web-acceptance/PLAN.md) | [Ubuntu 本轮报告](ubuntu-web-acceptance/ubuntu-20261108T095147Z/resume-20261108T102305Z/acceptance.md)及独立运行证据 | U0–U6 通过；真实 PR、恢复、发布包与批准的命名策略均有实机证据 |
| [Permission 领域模型与权限标准化](permission-standardization/PLAN.md) | [首轮执行报告](permission-standardization/EXECUTION.md)、[Ubuntu 补验](permission-standardization/UBUNTU.md) | macOS 及 Ubuntu x86_64 验收通过；Ubuntu 含固定 AppArmor、debug/release 双供应商真实权限与独立发布包 |
| [Workflow 领域与工程工作台调整](workflow-and-workbench/PLAN.md) | [首轮执行记录](workflow-and-workbench/EXECUTION.md)、[原生记录](workflow-and-workbench/NATIVE.md)、[Ubuntu 补验](workflow-and-workbench/UBUNTU.md) | macOS 首轮与 Ubuntu Codex 验收通过；修复评审失败状态投影，Ubuntu DSH 按用户后续要求暂停 |
| [架构差距：遗留工作执行计划](architecture-gap-remaining/PLAN.md) | [验收计划](architecture-gap-acceptance/PLAN.md) · [进度](../architecture-gap-progress.md) · [原始设计](../architecture-gap-plan.md) | L0/L1 中立、团队协作对话化、L3 契约、个人经验与 RSI 的剩余工作和分级验收（快速门、中门、全量门、实机门）。已完成部分见进度文档；签署角色仅限 Host 的端到端脚本尚未实机验证。 |

## 历史证据的路径

历史 Markdown 保留其执行日期的结论，不代表本轮重新验收。按用户要求，2026-11-09 已移除计划目录下所有非 Markdown 中间文件。历史报告中的临时路径、命令参数和 SHA 仅是当时记录；相应原始 JSON、日志和截图不再保留，不可据此声称仍有机器证据可重放。下面路径表只用于理解旧记录归属。

| 原路径 | 当前路径 |
|---|---|
| `docs/plans/<计划名>.md` | `docs/plans/<计划名>/PLAN.md` |
| 其余系统凭据、`credentials-*`、`macos-credentials*`、helper、preflight、runtime-base 与 Web package 文件 | `docs/plans/web-platform-and-credentials/` 中的同名文件 |
| `fixtures/` | `tests/fixtures/` |
| `scripts/doctor.py` | `scripts/check/doctor.py`，入口见 [脚本索引](../../scripts/README.md) |
| `scripts/package-source.py` | `scripts/release/package-source.py`，当前入口为 `scripts/release/package-source.sh` |
| `scripts/build.sh`、`scripts/dev.sh` | `scripts/dev/` 中的同名文件 |
| `scripts/check.sh`、`scripts/check-live.sh`、`scripts/check-permissions.sh`、`scripts/doctor.sh` | `scripts/check/` 中的同名文件 |
| `scripts/package.sh` | 已退役，由 `scripts/release/package.sh` 分别生成三种制品 |
| `scripts/setup-macos-signing.sh`、`scripts/install-macos-credential-helper.sh`、`scripts/sign-macos.sh` | `scripts/platform/macos/` 中的同名文件 |
| `scripts/install-linux-sandbox-policy.sh` | `scripts/platform/linux/install-linux-sandbox-policy.sh` |
| `sql/NNN_*.sql` | `sql/project/<职责>/` 中的同编号文件，见 [迁移索引](../../sql/README.md) |
| `containers/tests/node-reporter.mjs` | `tests/reporters/node-reporter.mjs`，仍为产品测试执行器的嵌入资产 |
| `containers/tests/Dockerfile` | `tests/fixtures/project-runtime/Dockerfile`，用于构建项目测试镜像 |
| `tests/http_contract.py`、`tests/runtime_preparation.py` | `tests/entrypoints/` 中的同名入口 |
| `docs/demo.md` | `docs/plans/devdesk-prototype/demo.md`，仅保留为历史原型说明 |
| `containers/security/README.md` | 已删除跳转页，直接阅读 [权限说明](../../permissions/README.md)；策略资产仍在 `permissions/backends/docker/` |

领域、协议、适配器契约、运行说明等长期参考文档统一收录在 [系统设计文档](../design/README.md)；它们不是阶段执行计划或验收报告。
