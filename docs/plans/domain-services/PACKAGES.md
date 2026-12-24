# 三包的 L2 服务、L3 前端迁移与电商包退役

**2026-12-15 · 首版已落地，隔离验收结果已记录。** 本文保留审查时的目标及基线。当前实现和验证范围见[执行记录](EXECUTION.md)，接口以[接入参考](../../design/reference/domain-service-api.md)为准。

## L2 服务和 L3 前端的交付边界

| 部分 | 可以承担 | 不允许承担 |
|---|---|---|
| L2 领域服务 | 契约、业务视图、合法动作、输入与权限校验、执行绑定、后台编排、决定和交付规则 | 依赖 DOM、浏览器存储、持续打开的标签页或前端定时器才能完成业务 |
| L3 领域前端 | 使用服务客户端读取和提交，负责导航、编辑、预览、证据呈现、进度、重连和用户反馈 | 直接创建业务实体、选择底层工具、拼装审批依据、驱动工作流、维护唯一发布状态 |

一个版本化领域 ZIP 包含 L2 服务声明、所需目录与运行端。自带 L3 贡献按包定位提供。外部 L3 有独立的部署和版本，不能依赖包内页面或共享其私有代码。验证 L2 时在同一 ZIP 上不装载页面，由无界面调用方办理。无需为每个包拆出独立服务进程，也不要求把已有 `catalog`、`runtime` 和构建源机械搬到相同目录。

**迁移单位为用户操作。** 对每项操作分别核对 L2 规则、L3 体验和 L0 接入授权。先列全操作，再逐条切换。每条记录至少含 UI 入口、当前调用、隐含副作用、目标服务及操作、权限与修订、恢复依据、旧入口退役方式、正例和拒绝用例。以下清单列出重点路径。验收时以源码扫描加运行记录补齐全部实际业务动作。

1. 从现有业务入口抽取可重用规则，保留处理器、工作流、受限工具和配置的原职责。后台根据冻结依据构造受控输入，禁止让 UI 决定是否满足业务门禁。
2. 先通过服务独立验证读取、提交、失败、恢复与交付。再迁移 UI。新业务由服务单写，旧任务沿原冻结依据读取和接续，不能在刷新时将旧任务重新提交。
3. 按功能收回领域页面不再需要的原始 RPC 权限，含共享组件、动态方法名、生成清单和父桥。历史兼容入口只允许处理原版本绑定的任务，经 Host 校验，不向新 UI 暴露通用写入口。

## 共用平台改造

| 位置 | 改造和验证 |
|---|---|
| [Web SDK](../../../web/src/sdk/domain-sdk.ts)、[上下文](../../../web/src/sdk/context.ts)、[缓存](../../../web/src/sdk/query-cache.ts) | 提供受类型约束的服务客户端。按项目、身份、服务版本、查询参数和请求隔离缓存。切换项目关闭旧订阅，重连按快照恢复。普通刷新不能提交命令 |
| [工作流组件](../../../web/src/kit/WorkflowInstanceView.tsx)、[讨论](../../../web/src/kit/RoleConversation.tsx)、[交付](../../../web/src/kit/WorkflowDeliveries.tsx)、[材料复核](../../../web/src/kit/MaterialReview.tsx) | 领域业务场景注入服务读写能力，组件接收业务视图和动作，不暗中调用底层业务 RPC。平台管理场景保留独立适配方式。两套生产工作台共享会话、文件、执行和错误恢复组件 |
| [Web 边界](../../../scripts/check/check-web-boundaries.mjs)、[包 ESLint](../../../sdk/domain/eslint.mjs)、[SDK 编包](../../../sdk/domain/lib/package.mjs) | 检查直接与间接依赖、原始调用、动态方法、绕经 Kit 的业务写入和清单权限。对生成源码与最终 ZIP 都校验。禁止服务端依赖 UI 或浏览器 API |
| [Host 沙箱](../../../crates/host/src/domains/sandbox.rs)、[入口](../../../crates/host/src/main.rs) | 校验页面租约、项目、包版本、调用者、服务与动作。内外端进入同一业务用例。对伪造方法、跨项目文件、过期决定和动态绕过做运行时反例 |
| [领域 SDK](../../../sdk/domain/lib/team-definition.mjs)、[领域模型](../../../sdk/domain/lib/domain-model.mjs) | 领域接入生成结果先描述可独立运行的服务和测试，再按产品要求生成 UI 贡献。新包可完全不带 UI；需要内部验证页时沿用同一客户端，不产生第二套业务实现 |

## 软件开发包

生产工作台保留完整研发操作体验。源入口为 [domain.json](../../../plugins/software-development/domain.json)、[App.tsx](../../../plugins/software-development/web/src/App.tsx) 及其专用组件。服务应覆盖现有业务，外部系统可用范围由项目单独授权。

| 当前操作与源码线索 | 转移到 L2 领域服务 | 自带 L3 继续负责 |
|---|---|---|
| `App.tsx` 查询实体、创建或清理 Feature、启动工作流，`FeatureRequest`、`FeatureStart` 组织输入 | 需求列表与详情 Query，保存草稿和受控清理 Command，正式开发 Request。新执行解析项目已保存的配置，保留原始需求、附件、来源、修订和启动依据 | 需求编辑、筛选、提交前预览、失败后保留草稿、清理影响确认 |
| [外来接单](../../../plugins/software-development/web/src/FeatureDelegations.tsx)、[分支队列](../../../plugins/software-development/web/src/FeatureBranchQueue.tsx) | 内部委托、外部服务和本地请求进入同一 Feature 队列。受理、退回、补问、撤销和签收核对原授权及回报摘要，防止重复建单 | 标记来源和待受理状态，展示原始材料、关联项目、分支冲突及去向 |
| [项目测试预检](../../../plugins/software-development/web/src/ProjectTestPreflight.tsx)、[仓库设置](../../../plugins/software-development/web/src/RepositorySettings.tsx)、`ProjectSettings` | 业务配置读写、测试预检、仓库状态和分支策略通过服务。保留工程 L1 能力声明。涉及外部操作的预检可跟踪、可核对。通用凭据管理仍由平台处理 | 仓库和测试配置表单、版本差异、保存回执、诊断入口 |
| [执行工作台](../../../plugins/software-development/web/src/workflow/)、`RuntimeApproval`、`WorkflowController` | 关联 Feature、Task、依赖、讨论、执行和交付。审批、返工、失败恢复、验证与交付均按真实版本和回执生效。运行时授权与业务审批分别核验 | 阶段与角色视图、讨论时间线、执行记录、产物阅读、差异、待办和恢复动作 |

完整业务验收到实际 Task、独立验证及可核验的工程交付。仅接单或产出设计文档可验证有限服务，不能证明生产工作台迁移完成。用隔离工程目标，不以这次改造授权真实主干合入或对外发布。

## 领域接入包

生产工作台以软件开发包为体验基准。当前 [build.py](../../../plugins/domain-onboarding/build.py) 直接打包声明式的 [domain.json](../../../plugins/domain-onboarding/domain.json) 与 [catalog/manifest.json](../../../plugins/domain-onboarding/catalog/manifest.json)。迁移必须修改声明式源文件并重新核对发布 ZIP，避免只修改临时产物。

| 当前操作与源码线索 | 转移到 L2 领域服务 | 自带 L3 继续负责 |
|---|---|---|
| [web.mjs](../../../plugins/domain-onboarding/web.mjs) 的 `NewMatter`、`DefinitionPanel`，[目标选择](../../../plugins/domain-onboarding/target.mjs)、[附件](../../../plugins/domain-onboarding/attachments.mjs) | 新建与扩展目标查询、旧基线核对、材料封存和检查、草稿、申请、补件和重试。初始申请和补件归属同一事项 | 目标选择、表单、材料预览、失败定位、历史修订和差异对照 |
| [目录清单](../../../plugins/domain-onboarding/catalog/manifest.json)、[业务澄清](../../../plugins/domain-onboarding/catalog/workflow/clarification-v9.json)、[模型审核](../../../plugins/domain-onboarding/catalog/workflow/model_review-v10.json) | 分析师维护服务输入输出、质量证据、交互、取消、对外授权和 UI 定位，生成可校验的业务定义。定义改变使关联审批按原规则失效 | 分析师访谈、材料出处、候选规则、争议及人工确认，展示新增与变更范围 |
| `web.mjs` 的 `Decision`、启动和授权写入，[生命周期](../../../plugins/domain-onboarding/catalog/workflow/onboarding-v20.json)、[独立留验](../../../plugins/domain-onboarding/holdout.mjs) | H1、独立研发授权、直接装配或委托、候选签收、隔离试装、H2、H3、发布与首单分别登记依据。委托调用对方公布的服务绑定，继续核对原委托来源与签收 | 业务主管视图、待办、候选和版本、调试、试装结果、上线影响及首单交接记录 |

接入验证覆盖新领域和已有领域新增业务。接入团队输出的包要能通过服务独立验收。H1 分别确认 L2 服务的业务结果与 L3 用户体验，明确自带工作台、内部验证、外部前端或纯后台调用的范围。新包默认服务优先，生产工作台按需要单独设计，不能用一页通用表单替代接入包自己的业务操作。

## 打桩日报包

独立仓库 `xfork24/chec-integration-test`。当前源码路径相对该仓库。完整业务由服务提供，内置界面服务于内部验证和问题复现。外部网站独立使用该包，网站不加载内置 UI。

| 当前入口 | 下沉到服务 | 自带验证界面保留 |
|---|---|---|
| `ui/web/workbench.mjs`、`ocr.mjs`、`form-bounds.mjs` | 选图规则、分批、定位、OCR、证据提取、评分选择、自动通过和异常判断。消除后台对 Canvas 和标签页调度的依赖 | 业务日、选图上传、缩放、证据框、分值与来源、异常筛选、进度和取消 |
| `ui/web/batches.mjs`、`day-report.mjs` | 草稿版本、单图证据、生成、回读、正式修订条件更新和历史恢复。两种模式共享识别和制表规则，分别定义交付依据 | 显示结果、逐值明细、历史及下载，允许核对原图与单元格 |
| `ui/web/approval.mjs`、`catalog/workflow/publish-v1.json`、`runtime/worker.mjs` | 改值、留空、退回重审、签署验证、发布及证据关联。保留异常分析、反馈和历史冻结路径 | 验证交互、切换稿件、查看决定和证书、提交反馈，复用 Kit |

降低后续专用前端建设范围不等于删除现有核对手段。内部 UI 不能拥有外部服务缺失的出表、签署、修订写入或恢复能力。默认直接交付、可选送审和所有未结束请求的取消约束保持不变。

## 电商包退役

电商出库只曾承担示范和扩展性验证，退出后不再作为产品包或测试前置依赖。清理按下列顺序进行，**先承接通用覆盖，再移除产品代码**。本节路径为基线定位，退役后保留文字记录。

| 步骤 | 涉及范围 | 退出要求 |
|---|---|---|
| 1. 明确清理边界 | 盘点 `plugins/ecommerce-outbound/`、专用 ZIP、测试、脚本、发布清单、工作流和现行文档。列通用断言、纯业务断言、历史记录三类 | 每条旧用例有迁移或删除理由。不得删除运行数据、已安装包、已发布归档、历史执行和验收记录 |
| 2. 承接内核验证 | `pure_l0_host_tests.rs`、`ecommerce_outbound.rs`、`phase4_l2_capabilities.rs`、`worker.rs`、`session_cache.rs`、`docker_tests.rs` | 用最小中立包覆盖无工程扩展、能力缺失拒绝、关联实体、投影分页、集成模板、人工门禁、返工、条件跳过、来源证据与隔离。移除依赖原 ZIP 的 `include_bytes!` |
| 3. 承接客户端和负载验证 | `tests/browser/kernel/domain-sandbox.spec.ts`、`tests/browser/support/artifacts.ts`、`tests/entrypoints/{domain_sdk.mjs,domain_release.mjs,http_contract.py}`、`tests/performance/browser-event-capacity.mjs` | 用站点夹具或内置包核对第二领域切换、页面沙箱、存储隔离、重新激活、回退与事件并发。保留原负载口径，记录更换样本后的新基线 |
| 4. 移除产品与专用入口 | 删除插件源码与资源、`tests/fixtures/domain-packages/ecommerce-outbound-current.zip`、`tests/browser/ecommerce-outbound/`、`tests/entrypoints/ecommerce_outbound_handlers.mjs` 及已迁完通用断言的包专属测试 | 不保留换名后的电商实现。库存、物流扫描等纯示范业务可退役。取消、重复发起、步骤恢复、权限和卸载后重装等通用行为仍有回归 |
| 5. 清理工程依赖 | `scripts/check/` 的总检查、依赖、样式、默认目录和文档检查，`web/package.json`，`scripts/quality/` 的制品、依赖、前端边界、代码量及对应测试 | 不再安装、统计、检查或编包旧插件。保留历史度量可复算性，单列退役减少量，不能虚报为平台代码优化 |
| 6. 更新发行与入口 | `.github/workflows/{domain-release,e2e,web}.yml`、`scripts/release/{package.sh,release-record.py}`、SDK 样例、双语 README、仓库指南、能力图、插件、架构、上手、测试和发行手册 | 发布矩阵、独立重建比对、签名输入、制品核验和发布记录同步更新。现行指引不引到已删文件。历史方案保留原始语境 |

非产品夹具放在测试目录，通过公开 SDK 构建。无 UI 来件登记验证后台和纯 L0，另用带最小页面贡献的变体验证沙箱、切换和浏览器事件。两者均不进产品发现、默认安装或发行签名。性能及多领域测试仍用同样的客户端规模、隔离维度和成功判据。

## 制品与发布

目标发行集合准确包含 `software-development`、`domain-onboarding`、`pile-driving-report`。软件开发和领域接入随附完整工作台。日报随附用于验证的界面，服务能在未加载界面时独立运行。内置产品身份、默认启用和项目授权分别核对。

1. 本仓继续维护前两个包。建议为独立日报仓库在发行配置中固定来源、精确提交、构建入口、预期包 ID、版本及校验信息。CI 在隔离工作目录取指定源码，使用同一候选 SDK 独立构建并核对 ZIP。普通开发可显式提供相同源码快照。禁止依赖开发者本地相邻目录、浮动分支或未核实的旧 ZIP。
2. 调整现有“发现所有 `plugins/*/build.py`”的组包方式。三个包可分别构建，联合发行按同一份产品清单收集，复建比对后再走原签名与完整性流程。缺少日报来源权限、摘要不符、重复包、旧电商包混入或漏包时阻止联合发行。不得阻断纯 Host 或单独 SDK 的独立构建。
3. 既有电商安装及其项目只按原领域 ID 和冻结依据访问，不迁成日报项目。发行回退使用上一套已验证的完整制品，保留用户原目录。需要实际卸载或永久删除用户数据时另行处理，不能放在升级脚本中。
