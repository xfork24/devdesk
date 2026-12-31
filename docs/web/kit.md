# Web Kit 组件参考（`@devdesk/web-kit`）

`web/src/kit/` 是各领域共享的界面和 Hooks。Web Core 从 [kit-main.ts](../../web/src/kit/kit-main.ts) 构建 `/assets/devdesk-kit.mjs`。公开接口以该入口导出为准，当前版本为 `0.6`。

启用 `workbench.pages` 中的 `execution` 后，领域包首页模块可选择导出 `WorkflowManagerPage`，在「执行与交付」的「团队主管」中提供本领域的办理界面。SDK 生成入口沿用原包声明的 RPC 权限。缺少该导出的包继续使用通用工作台。材料和执行记录沿用共享阅读布局。流程会话链接定位到左侧「角色讨论」的具体会话和轮次。

## 模块分类与公开/内部边界

以下按使用场景列出主要模块。`kit-main.ts` 导出的模块可由领域前端使用，其余是装配它们的内部子组件，表中不逐一列出。

## A. 配置管理框架与编辑器

用于全局与项目级配置目录的浏览、创建、修订、差异比较、规范校验与引用追踪：

| 模块 | 主要导出与职责 |
| --- | --- |
| `ConfigurationPages.tsx` | `ConfigurationPage`：按分组（`processes`：Workflow/Delivery/Spec/Standard；`foundations`：Model/Harness/Sandbox/Permission/MCP/Skills/Tools/Harness Tools/Internal Tools/Extended Tools）渲染统一配置工作区 |
| `configuration-page-chunks.ts` | `preloadConfigurationTab`、`selectedConfigurationTab`：懒加载 `ResourceEditor`、`Integrations`、`StandardManager`、`WorkflowManager`、`PermissionResources`、`L1Catalog` 等重量级子页分片 |
| `configuration-scope.ts` | `ConfigurationScope` React Context，向下传递 `request`、`projectId` 与 `storageNamespace` |
| `configuration-state.ts` | 分组页签记忆（按命名空间持久化到会话态）与草稿/列表状态辅助 |
| `AgentCatalog.tsx` | `AgentCatalog`（角色与代理目录管理）、`ResourceEditor`（Model/Harness/Sandbox/Spec/Delivery 通用编辑器） |
| `AgentTree.tsx` / `agent-groups.ts` | Agent 列表按 Role 折叠，组内以 Harness 与 Model 命名 |
| `catalog-source.ts` / `catalog-filter.tsx` | 条目来源标记与来源过滤；只在提供 `CatalogSource` 上下文的页面显示 |
| `RoleManager.tsx` | 岗位（Role）的创建、修订、职责说明编辑与经验入口 |
| `StandardManager.tsx` & `StandardDiff.tsx` | Standard 编辑、根工作流集合管理、闭包预览及版本间结构化 Diff 视图 |
| `SpecLint.tsx` | 通过 `query.spec_lint` 校验交付物与 Spec 契约并展示诊断结果 |
| `ConfigurationList.tsx` / `ConfigurationUsage.tsx` / `ConfigurationLink.tsx` / `configuration-links.ts` / `configuration-ui.tsx` | 通用配置列表（历史/归档切换、检索）、引用关系反查（Usage）、配置项跨页直达链接与统一表单控件样式 |

## B. 工作流编排与执行视图

覆盖声明式工作流的 authoring（编写/草稿/发布）与运行期实例监控、人工输入/确认及失败解释：

| 模块 | 主要导出与职责 |
| --- | --- |
| `DomainWorkspace.tsx`、`WorkflowExecutionPages.tsx` | 按页面声明与 RPC 权限装配工作台、当前工作选择、详情和跳转 |
| `WorkflowNavigation.tsx` | 工作选择器和页签导航 |
| `WorkflowReadingPane.tsx`、`useRetainedReading.ts` | 左侧目录、右侧正文及阅读状态 |
| `WorkflowMaterials.tsx`、`WorkflowSourceMaterials.tsx` | 材料目录、来源与正文阅读，服务返回的文件或交接回执（`ServiceFiles.tsx`） |
| `WorkflowExecutionDirectory.tsx`、`WorkflowControllerRecords.tsx`、`workflow-record-data.ts` | 按阶段和角色组织执行记录，定位主管轮次和执行回执 |
| `WorkflowManager.tsx` | 声明式 Workflow 编辑、草稿保存/升级/删除、依赖图校验、发布与停用 |
| `WorkflowInstanceView.tsx` | 工作流实例完整运行视图：阶段进度、步骤列表、执行回执、人工确认/拒绝、人工补充输入、异常核对与返工操作 |
| `WorkflowStageProgress.tsx` | 按 `stages` 聚合展示工作流阶段进度条与当前阻塞点 |
| `WorkflowDeliveries.tsx` | 展示步骤产出物清单并与 `DeliveryContent` 联动预览 |
| `WorkflowSpecifications.tsx` | 展示步骤关联的 Spec、Skill 与验收条件 |
| `WorkflowStepInput.tsx` | 处理 `waiting_input` / `needs_input` 状态下的结构化或文本输入表单 |
| `WorkflowTaskPreview.tsx` | 预览任务计划（Task Plan）与子工作流 DAG 拓扑关系 |
| `WorkflowReferences.tsx` | 展示步骤绑定的输入来源、工作区快照与上下游引用链 |
| `WorkflowReasonText.tsx` | 格式化展示拒绝理由、暂停原因与人工审批说明 |
| `InteractionQuestions.tsx` | 渲染 Agent 发起的结构化交互提问列表并收集回答 |
| `DecisionOpinion.tsx`、`decision-author.ts` | 展示验收意见与决定作者，收集批准、退回等决定 |
| `BusinessDirectory.tsx` | 业务总览与各业务的页签，附向接收方领域发起新业务的入口 |
| `ServiceWorkbench.tsx`、`ServiceRequests.tsx`、`ServiceViews.tsx`、`service-view-data.ts` | 平台提供的领域服务页面、服务请求列表与结果展示，以及结果主表和复核网格的数据整理 |
| `ManagerPage.tsx` | 各领域包「团队主管」页和集群管理页共用的版式：`ManagerSummary`（一句话状态、阶段或进度）、`ManagerTodo`（只有人能办的事）、`ManagerSection`（收起的一节，标题旁写明内容）、`ManagerFiles`（一行一个文件）。每页先状态、再待办，其余按时间先后排列、默认收起，「材料」和「执行记录」页已有的内容只给链接。`ServiceRequests` 指定 `selectedRequest` 时使用同一版式，页面自己的条目作为子元素放在待办和「办理记录」之间 |
| `service-call/` | 契约驱动的服务调用：Schema 解析（`schema-shape.ts`）、草稿与校验（`draft.ts`）、输入形态注册表（`input-kinds.tsx`）、文件（`files.ts`、`file-input.tsx`）、代码示例（`examples.ts`）与技术规范（`ServiceSpec.tsx`） |
| `WorkflowDelegations.tsx` | 工作流委托的查看与处理 |
| `ProjectOperations.tsx` | 「工作与待办」页面与项目工作列表 |
| `PlanningProgress.tsx`、`OrchestrationDiscussion.tsx`、`ManagerResume.tsx` | 规划进度、主管讨论与主管恢复 |
| `workflow-material.ts` | 规范化工作流材料元数据与端口路径映射 |
| `useRuntimeRefresh.ts` | 订阅 `sdk/runtime-state` 的增量刷新 Hook：250 ms 事件合并去抖（持续事件不会推迟已排期的刷新）+ 30 s 保底轮询，标签页隐藏时自动挂起并在重新可见时立即刷新 |
| `failure-labels.ts` | `failureCodeLabel(code)`：内置 32 个内核/适配器失败码的中文可读标签（涵盖凭据缺失、限流、Docker/挂载/磁盘、超时、工作区未封存、输出非法、回归环境/断言失败、证据拒绝、待核对等），同时保留原始码供 tooltip 排查 |

## C. 角色讨论与经验沉淀

对外仅通过 `RoleConversation.tsx` 暴露统一的角色讨论工作台（支持按项目或全局作用域开启/切换/删除会话、用 `preferredAgentId` 指定先打开哪个角色、深度定位至特定 `session_id` / `turn_id` 以及经验回溯回调 `onLocateExperience`）。该角色由哪个 Agent 答复跟随默认绑定 `role_agent_bindings`，没有可用的绑定时才用 `preferredAgentId` 本身。内部拆分 7 个专用模块：

- `ConversationContent.tsx`：消息流渲染（区分用户、模型输出、工具调用与平台事件来源）。
- `conversation-events.ts`：把会话事件归并为时间线，并整理交付内容的显示。
- `conversation-reply.ts`：流式回复组装、终止与异常恢复逻辑。
- `conversation-tools.ts`：会话内工具调用与审批交互呈现。
- `RoleExperience.tsx`、`ExperienceSnapshot.tsx`、`experience-reference.ts`：通过 `query.role_experience` 浏览、快照化与引用岗位历史经验条目，并支持一键跳转回原讨论轮次。

## D. 设置、内核连接、运行环境、权限、模板与集成

| 模块 | 主要导出与职责 |
| --- | --- |
| `WorkbenchSettings.tsx` | 工作台综合设置页：内核连接、停机按钮、Host 性能参数（`HostTuningSettings.tsx`）、运行环境准备、模板重置、供应商与权限配置 |
| `ProjectImprovement.tsx`、`ImprovementWorkspace.tsx`、`improvement-counts.ts` | 项目改进页、系统改进的执行与问题列表、待办计数 |
| `KernelConnection.tsx`、`kernel-address.ts`、`kernel-session.ts` | `KernelConnection`（切换/检测内核地址）、`KernelAuthentication`（连接密钥登录，与 `POST /session` 对接）及地址规范化校验 |
| `RuntimeSettings.tsx` & `runtime-installations.ts` | Harness 与 Sandbox 安装项管理、模型服务凭据授权与可用模型发现 |
| `ClaudeCodeLogin.tsx` & `authorization-window.ts` | Claude Code 官方网页登录、授权码提交与取消；校验官方授权地址并打开窗口 |
| `RuntimePreparationStatus.tsx` | 监听 `devdesk.runtime-preparation` 自定义事件与运行准备状态，在页面顶部呈现非阻塞准备进度条 |
| `DshProviderSettings.tsx` & `ollama-endpoint.ts` | `HarnessProviderSettings`、`ModelFields`：各 Harness 的供应商模型端点配置与本地 Ollama 地址校验 |
| `TemplateSettings.tsx` | 查看当前出厂模板代际（`query.template_catalog`）并执行受控模板重置（`configuration.templates.reset`） |
| `PermissionResources.tsx` / `PermissionProfileHistory.tsx` / `PermissionTargetBinding.tsx` / `permission-resources-state.ts` | 权限配置文件（Permission Profile）管理、历史修订查看、文件系统/网络/工具策略绑定 |
| `Integrations.tsx` | `Integrations`（MCP / HTTP / OpenAPI / Harness / Internal Tools 集成管理）与 `CallHistory`（全局或项目级工具与模型调用历史记录） |

## E. 材料阅读、交付内容、Markdown 与测试报告

| 模块 | 主要导出与职责 |
| --- | --- |
| `reading.tsx` | `RawJsonReader` 及通用结构化材料/执行记录只读阅读视图 |
| `reading-state.ts` | `readingKeys`、`executionUrl`、`navigateReading`、`fieldName` 与 `useReading` Hook；读取 `query.workflow_materials` 具体 `output_id` 时若遭遇瞬态错误（`RpcResponseTimeout`、`TypeError` 或 `session_expired`），自动按 `[250, 750, 2000] ms` 退避重试并强制 `fresh: true` |
| `DeliveryContent.tsx` | 按交付类型分发渲染 Markdown、结构化 JSON、Git Diff、评审结论与测试报告（内部委托未导出的 `TestReport.tsx` 解析并可视化展示独立/回归测试通过数、失败分类与诊断详情） |
| `MaterialPicker.tsx`、`MaterialReview.tsx`、`material-batch.ts` | 材料选择与上传、材料核对、批量处理 |
| `MarkdownPreview.tsx` & `markdown-links.ts` | 基于 `react-markdown` + `remark-gfm` 的 Markdown 预览，规范化中文标点附近的链接。`MarkdownPreview` 与 `MarkdownField` 接受领域插件提供的 `remarkPlugins` |

相关文档：[Web 前端架构总览](README.md) · [Web SDK 参考](sdk.md) · [构建、规范、样式与测试](build-and-standards.md)
