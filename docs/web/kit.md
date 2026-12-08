# Web Kit 组件参考（`@devdesk/web-kit`）

`web/src/kit/`（共 **56 个源文件**：入口 `kit-main.ts` + **47 个公开导出模块** + **8 个内部实现模块**）封装了所有内核级概念的通用 UI 组件与 Hooks。它被 Web Core 构建为固定模块 `/assets/devdesk-kit.mjs`，版本与 Web Core 同步（当前 `kit: "0.6"`），既服务于空领域核心页，也供所有领域插件按需复用，从而使不同业务领域共享同一套配置管理、工作流监控、角色讨论、运行环境与材料阅读体验。

---

## 模块分类与公开/内部边界

`web/src/kit/` 按 5 大功能域组织；以下 **8 个模块仅作为内部实现**，不经 `kit-main.ts` 对外暴露：
- 角色讨论与经验内部拆分（7 个）：`ConversationContent.tsx`、`conversation-events.ts`、`conversation-reply.ts`、`conversation-tools.ts`、`RoleExperience.tsx`、`ExperienceSnapshot.tsx`、`experience-reference.ts`
- 测试报告渲染内部组件（1 个）：`TestReport.tsx`（由 `DeliveryContent.tsx` 内部调用）

---

## A. 配置管理框架与编辑器（14 文件）

用于全局与项目级配置目录的浏览、创建、修订、差异比较、规范校验与引用追踪：

| 模块 | 主要导出与职责 |
| --- | --- |
| `ConfigurationPages.tsx` | `ConfigurationPage` —— 按分组（`processes`：Workflow/Delivery/Spec/Standard；`foundations`：Model/Harness/Sandbox/Permission/MCP/Skills/Tools/Harness Tools/Internal Tools）渲染统一配置工作区 |
| `configuration-page-chunks.ts` | `preloadConfigurationTab`、`selectedConfigurationTab` —— 懒加载 `ResourceEditor`、`Integrations`、`StandardManager`、`WorkflowManager`、`PermissionResources` 5 个重量级子页分片 |
| `configuration-scope.ts` | `ConfigurationScope` React Context —— 向下传递 `request`、`projectId` 与 `storageNamespace` |
| `configuration-state.ts` | 分组页签记忆（按命名空间持久化到会话态）与草稿/列表状态辅助 |
| `AgentCatalog.tsx` | `AgentCatalog`（角色与代理目录管理）、`ResourceEditor`（Model/Harness/Sandbox/Spec/Delivery 通用编辑器） |
| `RoleManager.tsx` | 岗位（Role）的创建、修订、职责说明编辑与经验入口 |
| `StandardManager.tsx` & `StandardDiff.tsx` | Standard 编辑、根工作流集合管理、闭包预览及版本间结构化 Diff 视图 |
| `SpecLint.tsx` | 调用 `builtin-tool-spec-lint` 校验交付物与 Spec 契约并展示诊断结果 |
| `ConfigurationList.tsx` / `ConfigurationUsage.tsx` / `ConfigurationLink.tsx` / `configuration-links.ts` / `configuration-ui.tsx` | 通用配置列表（历史/归档切换、检索）、引用关系反查（Usage）、配置项跨页直达链接与统一表单控件样式 |

---

## B. 工作流编排与执行视图（13 文件）

覆盖声明式工作流的 authoring（编写/草稿/发布）与运行期实例监控、人工输入/确认及失败解释：

| 模块 | 主要导出与职责 |
| --- | --- |
| `WorkflowManager.tsx` | 声明式 Workflow 编辑、草稿保存/升级、依赖图校验与发布 |
| `WorkflowInstanceView.tsx` | 工作流实例完整运行视图：阶段进度、步骤列表、执行回执、人工确认/拒绝、人工补充输入、异常核对与返工操作 |
| `WorkflowStageProgress.tsx` | 按 `stages` 聚合展示工作流阶段进度条与当前阻塞点 |
| `WorkflowDeliveries.tsx` | 展示步骤产出物清单并与 `DeliveryContent` 联动预览 |
| `WorkflowSpecifications.tsx` | 展示步骤关联的 Spec、Skill 与验收条件 |
| `WorkflowStepInput.tsx` | 处理 `waiting_input` / `needs_input` 状态下的结构化或文本输入表单 |
| `WorkflowTaskPreview.tsx` | 预览任务计划（Task Plan）与子工作流 DAG 拓扑关系 |
| `WorkflowReferences.tsx` | 展示步骤绑定的输入来源、工作区快照与上下游引用链 |
| `WorkflowReasonText.tsx` | 格式化展示拒绝理由、暂停原因与人工审批说明 |
| `InteractionQuestions.tsx` | 渲染 Agent 发起的结构化交互提问列表并收集回答 |
| `workflow-material.ts` | 规范化工作流材料元数据与端口路径映射 |
| `useRuntimeRefresh.ts` | 订阅 `sdk/runtime-state` 的增量刷新 Hook：**250 ms 事件合并去抖**（持续事件不会推迟已排期的刷新）+ **30 s 保底轮询**，标签页隐藏时自动挂起并在重新可见时立即刷新 |
| `failure-labels.ts` | `failureCodeLabel(code)` —— 内置 **32 个**内核/适配器失败码的中文可读标签（涵盖凭据缺失、限流、Docker/挂载/磁盘、超时、工作区未封存、输出非法、回归环境/断言失败、证据拒绝、待核对等），同时保留原始码供 tooltip 排查 |

---

## C. 角色讨论与经验沉淀（1 公开 + 7 内部）

对外仅通过 **`RoleConversation.tsx`** 暴露统一的角色讨论工作台（支持按项目或全局作用域开启/切换/删除会话、指定 `preferredAgentId`、深度定位至特定 `session_id` / `turn_id` 以及经验回溯回调 `onLocateExperience`），内部拆分 7 个专用模块：

- `ConversationContent.tsx`：消息流渲染（区分用户、模型输出、工具调用与平台事件来源）。
- `conversation-events.ts`：订阅会话 SSE 流与增量事件合并。
- `conversation-reply.ts`：流式回复组装、终止与异常恢复逻辑。
- `conversation-tools.ts`：会话内工具调用与审批交互呈现。
- `RoleExperience.tsx`、`ExperienceSnapshot.tsx`、`experience-reference.ts`：通过 `query.role_experience` 浏览、快照化与引用岗位历史经验条目，并支持一键跳转回原讨论轮次。

---

## D. 设置、内核连接、运行环境、权限、模板与集成（13 文件）

| 模块 | 主要导出与职责 |
| --- | --- |
| `WorkbenchSettings.tsx` | 工作台综合设置页：串联内核连接、停机按钮、运行环境准备、模板重置、DSH 供应商与权限配置 |
| `KernelConnection.tsx` & `kernel-address.ts` | `KernelConnection`（切换/检测内核地址）、`KernelAuthentication`（访问口令登录，与 `POST /session` 对接）及地址规范化校验 |
| `RuntimeSettings.tsx` & `runtime-installations.ts` | Harness 与 Sandbox 安装项管理、模型服务凭据授权与可用模型发现 |
| `RuntimePreparationStatus.tsx` | 监听 `devdesk.runtime-preparation` 自定义事件与运行准备状态，在页面顶部呈现非阻塞准备进度条 |
| `DshProviderSettings.tsx` & `ollama-endpoint.ts` | DSH 多供应商模型端点配置与本地 Ollama 地址校验 |
| `TemplateSettings.tsx` | 查看当前出厂模板代际（`query.template_catalog`）并执行受控模板重置（`configuration.templates.reset`） |
| `PermissionResources.tsx` / `PermissionProfileHistory.tsx` / `PermissionTargetBinding.tsx` / `permission-resources-state.ts` | 权限配置文件（Permission Profile）管理、历史修订查看、文件系统/网络/工具策略绑定 |
| `Integrations.tsx` | `Integrations`（MCP / HTTP / OpenAPI / Harness / Internal Tools 集成管理）与 `CallHistory`（全局或项目级工具与模型调用历史记录） |

---

## E. 材料阅读、交付内容、Markdown 与测试报告（5 公开 + 1 内部）

| 模块 | 主要导出与职责 |
| --- | --- |
| `reading.tsx` | `RawJsonReader` 及通用结构化材料/执行记录只读阅读视图 |
| `reading-state.ts` | `readingKeys`、`executionUrl`、`navigateReading`、`fieldName` 与 `useReading` Hook；读取 `query.workflow_materials` 具体 `output_id` 时若遭遇瞬态错误（`RpcResponseTimeout`、`TypeError` 或 `session_expired`），自动按 **`[250, 750, 2000] ms`** 退避重试并强制 `fresh: true` |
| `DeliveryContent.tsx` | 按交付类型分发渲染 Markdown、结构化 JSON、Git Diff、评审结论与测试报告（内部委托未导出的 `TestReport.tsx` 解析并可视化展示独立/回归测试通过数、失败分类与诊断详情） |
| `MarkdownPreview.tsx` & `markdown-links.ts` | 基于 `react-markdown` + `remark-gfm` 的安全 Markdown 预览（支持受控链接处理）与 `MarkdownField` 双栏编辑/预览控件；`MarkdownPreview` 的 lazy 导出属特定性能用途，非普通组件推荐模式 |

相关文档：[Web 前端架构总览](README.md) · [Web SDK 参考](sdk.md) · [构建、规范、样式与测试](build-and-standards.md)
