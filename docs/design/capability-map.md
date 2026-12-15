# DevDesk L0–L3 能力全景图

**2026-12-15 增强前快照** · DevDesk `10370967` · [增强后目标全景图](assets/l0-l3-target.svg) · [L1 增强计划](../plans/l1-material-capabilities/PLAN.md) · [修订 4 的实现与验收](../plans/l1-material-capabilities/EXECUTION.md) · [分层原则](domain-platform.md) · [编译依赖](layers.md)

图中按四层职责标注本次快照。箭头表示业务使用关系，虚线表示按条件选用。现有工作台仍有直接调用底层 RPC 的操作。外部前端与统一服务接入见下方目标说明。**四个领域包都直接使用 L0 的公开契约**，其中部分业务还会使用 L1。为方便阅读，总图只单独画出电商出库直达内核的路径。

```mermaid
flowchart TB
  subgraph Frontends["L3 · 自带领域前端"]
    direction LR
    U1["日报复核页"]
    U2["接入工作台"]
    U3["研发工作台"]
    U4["履约工作台"]
  end
  subgraph Business["L2 · 领域服务 — 业务对象、判断规则与交付"]
    direction LR
    P["打桩记录日报<br/>看图复核 · 审批出表"]
    O["领域接入<br/>定义 · 试装 · 上线"]
    S["软件开发<br/>需求 · 实现 · 交付"]
    E["电商出库<br/>订单 · 仓储 · 物流"]
  end
  subgraph Services["L1 · 可复用宿主操作"]
    M["材料处理<br/>7 类服务 · 17 项操作"]
    G["工程 Git<br/>工作树 · 分支 · PR"]
    T["工程测试<br/>独立测试 · 项目回归"]
    W["通用工作区<br/>准备 · 写入 · 快照 · 导出"]
  end
  subgraph Kernel["L0 · 通用内核与共享界面"]
    K["公开契约 · 项目隔离 · 配置冻结 · 工作流与 Agent<br/>授权 · 人工决定 · 证据与恢复 · 扩展装配 · Web"]
  end
  U1 --> P
  U2 --> O
  U3 --> S
  U4 --> E
  P -->|OCR 和工作簿| M
  O -->|附件检查| M
  S -.->|获准的附件| M
  S --> G
  S --> T
  E -->|领域实体和工作流| K
  M --> K
  G --> K
  T --> K
  W --> K
  classDef client fill:#fff2dd,stroke:#bd7630,color:#703a14
  class U1,U2,U3,U4 client
  classDef biz fill:#e2f3ef,stroke:#308774,color:#153e35
  classDef service fill:#e7f0ff,stroke:#557fc4,color:#19365d
  classDef foundation fill:#f0eafa,stroke:#8973af,color:#38274f
  class P,O,S,E biz
  class M,G,T,W service
  class K foundation
```

本机 4317 的 `query.domain.installed` 和 `query.domain.active` 给出 **4 个已安装的领域、3 个已启用的领域**。版本与状态仅对应这次快照。打桩日报另有 0.2.6 留存，同一领域只画一次。物资收货是复用验证用例，未计作已安装领域。

## L3 · 谁使用这些业务

自带工作台和独立网站都属于领域前端。导航、表单、进度、复核和下载由 L3 呈现，共享外壳、组件与接入机制归 L0。按[统一服务目标](domain-services.md)，两类前端通过同一 L2 服务办理业务，后台调用方也能在没有任何 L3 的情况下使用服务。

软件开发与领域接入保留生产工作台，日报自带页面侧重验证和排障。外部网站将独立验证日报默认直接交付、可选送审和取消。电商是快照时的扩展性样本。[三包迁移及电商退役](../plans/domain-services/PACKAGES.md)尚待实施。

## L2 · 每项服务怎样完成业务

```mermaid
flowchart LR
  A["领域接入"] --> A1["新建或扩展<br/>访谈与材料核对"] --> A2["建模与独立复核<br/>H1 需求确认"]
  A2 -->|可直接装配| A3["隔离试装<br/>H2 业务验收"]
  A2 -.->|获授权后委托| B1
  A3 --> A4["H3 上线确认<br/>首单核验与交接"]
  B["软件开发"] --> B1["仓库与测试预检<br/>Feature 需求与设计"] --> B2["Task 依赖与实现<br/>独立验证和回归"] --> B3["候选集成<br/>PR 与交付证据"]
  B3 -.->|委托结果签收| A3
  C["打桩日报"] --> C1["归属日与批次<br/>表式定位和七项识别"] --> C2["按项目阈值复核<br/>改值、留空与异常分析"] --> C3["生成送审工作簿<br/>核验行数和来源"] --> C4["工作台审批<br/>下载与历史修订"]
  D["电商出库"] --> D1["下单校验<br/>受理与授权"] --> D2["分配库存<br/>拣货、包装与交接"] --> D3["选承运商<br/>发运和追踪"] --> D4["签收凭据<br/>履约核验"]
```

| 包与快照状态 | 业务对象、规则及交付 | 与平台的接口 |
|---|---|---|
| [领域接入](../../plugins/domain-onboarding/lifecycle.mjs) 0.4.1 · 已启用 | 新建和增量扩展共用主流程。岗位协同产出定义、差异、试装与验收依据、发布和首单记录 | [附件检查](../../plugins/domain-onboarding/attachments.mjs)调用 `inspect`。旧双表路径另有试算。研发请求沿 L0 跨项目委托交给软件开发包 |
| [软件开发](../../plugins/software-development/domain.json) 0.6.65 · 已启用 | 仓库、测试配置、Feature、Task。维护需求、设计、任务依赖、分支和 PR 规则、测试发现及交付门禁 | 声明两组工程扩展。[Feature 流程](../../plugins/software-development/catalog/workflows/builtin-workflow-feature-development-v20.json)在有公开附件且获授权时可用材料工具。审批、交接和证据提交由 L0 执行 |
| `pile-driving-report` 0.2.7 · 已启用，独立仓库 | 三个桩号和四项测量值。两种表式、分值标注、异常分析、反馈改进、送审稿、发布修订和按秒显示的历史记录 | 快照中的 L3 工作台使用 `ocr_options`、`recognize` 与 `workbook`。L2 校验单位和决定复核，L0 核对人工批准。外部包内入口为 `ui/web/ocr.mjs`、`ui/web/batches.mjs` 和 `runtime/worker.mjs` |
| [电商出库](../../plugins/ecommerce-outbound/domain.json) 0.1.21 · 已安装，未启用 | 订单、销售单、仓库、库存、运单、承运商、签收凭据。三个履约流程配有各自的证据验证器 | 业务动作由[包内处理器](../../plugins/ecommerce-outbound/runtime/worker.mjs)完成，直接使用 L0 的实体、工作流、讨论与证据能力，未声明工程扩展 |

## 同一 Host 的跨领域互操作

以下以领域接入委托软件开发为例。其他业务也可以按相同机制约定接单入口、发起方、授权材料、结果端口和签收条件。各领域继续在自己的项目中执行，不能凭对方的领域 ID 直接读取项目数据。

```mermaid
sequenceDiagram
    participant A as L2 领域接入项目
    participant H as L0 委托与回执
    participant B as L2 软件开发项目
    B->>H: publish 接单入口、获准来源与结果端口
    A->>H: offer 目标项目、入口、请求键、修订和允许共享的输入
    H->>H: 校验作用域与授权，按请求去重
    H-->>A: 返回委托编号，原事项保持待签收
    H->>B: 按接单策略自动受理或进入待办
    alt 合规受理
        B->>B: 按本项目配置创建 Feature，冻结运行依据
        opt 受托方需要补充资料
            B->>H: 提交待澄清问题
            H-->>A: 按原委托回传问题
            A->>H: answer 绑定问题与修订
            H-->>B: 补充事实后恢复，需求变更则停止原委托
        end
        B->>H: 有效委托交付确切版本、测试证明和制品来源
        H-->>A: 回传报告、修订和摘要
        A->>H: review 或获授权主管 adopt 核对并签收
        H-->>A: 记录签收，原流程可继续试装和验收
    else 拒绝或撤销
        H-->>A: 记录原因，保留可追溯的原事项
    end
```

受托项目的工程审批、发起方的结果签收和目标业务的上线确认是三项不同决定。跨 Host 的讨论通信不提供这条工作流委托路径。见[委托原语](reference/tools-and-primitives.md)、[接入包交接规则](../../plugins/domain-onboarding/DELEGATION.md)、[通用委托回归](../../tests/entrypoints/delegation_smoke.py)及[软件接单验证](../../tests/entrypoints/software_intake.py)。

## L1 · 宿主可以执行哪些操作

`query.domain.l1_catalog` 把材料服务、注册扩展和 RPC 分别列出。这三种视角有重叠，不能把操作数、处理器数与 RPC 数相加。材料服务使用 [Host 入口](../../crates/host/src/transport/material_processor.rs)与 [SDK 执行器](../../sdk/domain/lib/materials/run.py)，独立列在目录的 `materials` 中。

```mermaid
flowchart LR
  M["material.process<br/>工具修订 3"]
  M --> A["文档解析"] --> A1["inspect · document_capabilities"]
  M --> B["场景图片"] --> B1["image_info · image_transform"]
  M --> C["OCR 识别"] --> C1["ocr_options · recognize"]
  M --> D["PDF 处理"] --> D1["pdf_read · pdf_render · pdf_merge"]
  M --> E["Word 文档"] --> E1["word_read · word_write"]
  M --> F["Excel 工作簿"] --> F1["sheet_read · sheet_write<br/>workbook · workbook_read"]
  M --> G["报表生成"] --> G1["preview · render"]
```

| 服务 | 具体实现与边界 |
|---|---|
| [文档解析](../../sdk/domain/lib/materials/inputs.py) | 检查格式和依赖，预览文本、CSV、JSON、图片和办公材料。预览可能截断 |
| [场景图片](../../sdk/domain/lib/materials/documents.py) | Pillow 读取尺寸、选帧、纠正方向、裁剪、四点透视和坐标回映。表式锚点由领域包指定 |
| [OCR 识别](../sdk/ocr.md) | Apple Vision、Tesseract、专用 OCR 与视觉模型适配。返回原文、区域、评分来源、分歧和调用回执。模型使用受项目授权约束 |
| [PDF 处理](../sdk/office-materials.md) | Poppler 读取文本、按页或区域渲染、合并。使用项目 OCR 时先渲染再显式识别 |
| [Word 文档](../../sdk/domain/lib/materials/office_documents.py) | 读取 DOCX 段落、表格、页眉页脚、图片索引，创建文档及填充模板 |
| [Excel 工作簿](../../sdk/domain/lib/materials/office.py) | openpyxl 处理 XLSX 的多表分区、类型、格式、模板与回读。公式文本和缓存值分开，未提供 Excel 重算引擎 |
| [报表生成](../sdk/grouped-reports.md) | 依据 v1 计划对两张来源表分别分组、按键核对、计算和生成工作簿。打桩日报直接写行，未走此双表路径 |

### 三组已注册扩展

| 扩展与处理器数 | 处理器 | 配套能力 |
|---|---|---|
| [core.workspace/1](../../crates/adapters/src/extensions/core_workspace.rs) · 4 | `core.workspace.prepare`、`core.workspace.write`、`core.workspace.snapshot`、`core.workspace.export` | 通用目录租约、有界快照、文件导出，独立于工程扩展 |
| [engineering.git/1](../../crates/engineering/src/lib.rs) · 10 | `workspace.current`、`workspace.snapshot`、`workspace.checkpoint`、`workspace.target`、`git.candidate`、`git.advance`、`git.publish`、`git.source.publish`、`git.delivery.open`、`git.delivery.merge` | Git 工作树、提交与远端发布、GitHub PR、交付核对，调用 L2 的分支和 PR 文案钩子 |
| [engineering.tests/1](../../crates/engineering/src/testing/mod.rs) · 2 | `tests.run`、`tests.project` | 独立测试、项目回归、测试配置输入、发现钩子、容器运行及报告 |

本次目录的 23 个 L1 RPC 还覆盖仓库连接、刷新与核对、GitHub 授权与诊断、HEAD 与差异、项目测试配置及重新交付。目录可见、领域声明、项目授权和实际执行分别核对。独立进程扩展按 [L1 公开契约](../crates/devdesk-core/domain-protocol-and-extensions.md)注册。

## L0 · 通用内核的职责

```mermaid
flowchart TB
  Web["Web Core · SDK · Kit<br/>领域切换、工作台组件"] --> Host["Host 与会话<br/>RPC、SSE、项目和领域代次"]
  API["外部客户端与领域页面"] --> Host
  Host --> Data["项目、实体与关系"]
  Host --> Config["配置发布与采用<br/>修订和冻结闭包"]
  Host --> Registry["扩展和领域登记<br/>版本协商、信任与装载"]
  Data --> Run["工作流与后台调度<br/>任务依赖、派发、接纳、返工"]
  Config --> Run
  Registry --> Run
  Run --> Human["人工决定与授权<br/>确认、拒绝、审批"]
  Run --> Agent["Agent 与团队<br/>会话、讨论、经验改进"]
  Run --> Tools["工具、Worker 与集成<br/>执行隔离、凭据、权限"]
  Run --> Handoff["跨项目委托<br/>补问、回报与签收"]
  Human --> Proof["回执、证据与交付<br/>材料、产物、来源和签署"]
  Agent --> Proof
  Tools --> Proof
  Handoff --> Proof
  Proof --> Store["SQLite、版本校验与原子提交<br/>幂等、历史归档、中断核对和恢复"]
```

| 能力 | 内核承担的职责 | 入口 |
|---|---|---|
| 接入与隔离 | HTTP、JSON-RPC、SSE、登录会话、项目作用域、领域代次与事件重连 | [Host 协议](reference/rpc.md) |
| 项目和实体 | 按领域 Schema 管理对象、引用、关系、资源版本和生命周期 | [实体模块](../../crates/core/src/entity/) |
| 配置和冻结 | Role、Skill、Agent、Capability、Workflow、Delivery、Spec、Standard 等按精确修订解析，启动时冻结 | [配置](configuration.md) |
| 工作流与调度 | DAG、人工、Rust、Agent 与自动规划，重试、返工、暂停、取消、重启恢复 | [执行模型](workflow.md) |
| Agent 与改进 | 模型路由、Harness、会话与轮次、角色讨论、经验提炼、候选评估与采用 | [Agent 运行时](agent-runtime.md) |
| 跨项目协作 | 同一 Host 的接单入口、委托授权、补问、结果摘要及签收。跨 Host 通信另受独立链路约束 | [委托示例](../plans/domain-onboarding-orchestration/PLAN.md) |
| 权限与隔离 | 冻结 Harness 与 Sandbox 授权，控制凭据、执行后端、网络与人工批准 | [权限](security.md) |
| 工具与集成 | 工具绑定、HTTP、OpenAPI、MCP、OAuth、外部操作意图及未知回执核对 | [调用面](interfaces.md) |
| 材料与交付 | 原件上传和封存、来源摘要、产物、交付规范、证据校验、审批记录及下载 | [数据模型](domain-model.md) |
| 存储与恢复 | SQLite 分库、乐观并发、命令回放、归档、迁移、历史恢复和永久清理 | [数据与恢复](data-and-recovery.md) |
| 扩展与领域运行 | SPI、能力协商、扩展账本、领域 ZIP 安装与激活、受限 ESM 或 WASM Worker | [领域平台](domain-platform.md) · [开发 SDK](../sdk/README.md) |
| 共享 Web | Web Core 外壳、页面装载、SDK 会话与缓存、Kit 工作流、设置、图片视窗及复核组件 | [共享前端](../web/README.md) |

### 如何维护这张图

用 `query.domain.installed` 区分领域与版本，用 `query.domain.active` 的 `domains` 核对启用范围，再用 `query.domain.l1_catalog` 的 `extensions`、`materials.services` 和 `rpc` 核对宿主能力。最后分别检查领域清单、当前工作流及实际调用点。操作是否被某次执行采用，应查对应的冻结绑定和回执。
