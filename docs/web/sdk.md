# Web SDK 参考（`@devdesk/web-sdk`）

`web/src/sdk/` 是领域插件与 Web Kit 使用的运行时契约（契约主版本 `sdk: 1`）。Web Core 把它构建为 `/assets/devdesk-ui.mjs`，SDK 发布包另附 `.d.ts` 类型声明。领域插件只能通过 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 和内核及外壳交互，不能直接调用全局 `fetch`、`EventSource`、`location` 或 `history`。

它连接的是开发 Host 的工作台。浏览器或网站后端要直接调用领域服务，使用 [`sdk/service-client`](../../sdk/service-client/index.mjs)。

## 公开导出总览（`web/src/sdk/domain-sdk.ts`）

`domain-sdk.ts` 的全部公开导出按职责分为 8 组：

### 1. React / ReactDOM / JSX 运行时重导出

为避免领域包自带重复 React 副本造成 Hooks / Context 失效，`domain-sdk.ts` 统一重导出 Web Core 的单例运行时：
- `react` 具名导出：`Children`、`Component`、`Fragment`、`Suspense`、`cloneElement`、`createContext`、`createElement`、`forwardRef`、`isValidElement`、`lazy`、`memo`、`startTransition`、`useCallback`、`useContext`、`useEffect`、`useId`、`useLayoutEffect`、`useMemo`、`useReducer`、`useRef`、`useState`、`useSyncExternalStore`，以及 `default` 导出。
- `react-dom`：`createPortal`。
- `react/jsx-runtime`：`jsx`、`jsxs`。

### 2. 领域上下文（`context.ts`）

| 符号 | 类型 / 说明 |
| --- | --- |
| `DomainProvider` | React Context，由 Web Core 的 `DomainPage` 注入 |
| `useDomain()` | 读取当前 `DomainContext`；若脱离工作台挂载则抛出 `"领域页面必须由工作台挂载"` |
| `DomainContext` | 上下文对象，字段见下表 |
| `DomainProject`、`DomainRoute`、`DomainDestination`、`DelegationRequest`、`DelegationReadiness`、`Data` | 配套类型（`Data = Record<string, unknown>`） |
| `READING_NAVIGATION` | 页内阅读导航的事件名 |

`DomainContext` 完整字段：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `epoch` | `number` | 当前激活领域的单调递增纪元号（所有 `domain.*` 命令和 `query.domain.*` 查询均需携带） |
| `isolated` | `boolean?` | 当前页面是否在隔离 iframe 中运行 |
| `canRequest` | `((method: string) => boolean)?` | 查询隔离连接公布的 RPC 清单，用于展示可用操作。Host 每次仍校验作用域和目标。 |
| `intakeServices` | `ReadonlyArray<{ type, workflowReplies, service, version }>?` | 可受理实体的服务。只有声明了工作流回复处理器的服务可接收补充 |
| `contribution` | `string` | 当前挂载的 Contribution ID |
| `project` | `{ id: string; select: (id: string) => void }` | 当前选中项目 ID（未选时为空字符串）及切换函数（切换后会按项目重挂载领域页） |
| `route` | `{ params: Readonly<Record<string, string>>; replace(changes); push(changes) }` | 领域专属 URL 查询参数读写器（自动排除 `view`/`project_id`，`null` 表示删除键） |
| `request` | `Request` | 共享统一请求边界（已绑定 `domain_epoch` 与按项目作用域的 `AbortSignal`） |
| `invoke` | `(handler: string, input: Data) => Promise<unknown>` | 直接调用当前领域包 Worker 处理器（经 `query.domain.invoke`，拒绝抛出 `RpcError`） |
| `events` | `(projectId?: string) => EventSource` | 创建带 `tail=true&configuration=true&domain_epoch=...` 的项目/全局事件流 |
| `streamGeneration?` | `number` | 外壳在恢复 Host 会话或断线重连后递增，领域页应将其加入 `useEffect` 依赖以重建项目级 SSE |
| `navigate` | `(target: DomainDestination) => void` | 在本领域贡献页或 Core 页面间导航（同领域内省略 `project` 会延续当前项目） |
| `shutdown` | `() => Promise<void>` | 触发连接内核的受控停机 |
| `sidebar` | `SidebarBridge?` | 隔离页面向 Core 左栏提交导航的桥，由 `DomainLayout` 使用 |
| `receivers` / `openReceiver` | `ReadonlyArray<{ id, action }>?` / `((id: string) => void)?` | 明确接受其他包请求的已启用包，以及打开接收方的函数。来源领域与项目由外壳提供 |
| `authorizeDelegation` | `((request: DelegationRequest) => Promise<DelegationReadiness>)?` | 提交前请用户在主工作台补齐委托所需的授权。参数为 `service`、`version` 和表单 `input`，用户关闭提示后返回 `ready`（受理前检查无缺项）与 `authorized`（全部授权已给出）。页面不能自行授权，也不会因此提交请求 |

### 3. 布局外壳与内核插槽（`workbench-layout.tsx`、`slots.tsx`、`DomainStorageSettings.tsx`）

- `WorkbenchLayout`：主应用双栏外壳，支持可拖拽且支持键盘无障碍操作（`ArrowLeft`/`ArrowRight` ±16px、`Home`/`End`、`role="separator"`）的侧栏宽度调整器，宽度区间 `230px – 440px`（默认 `260px`，且不超过视口宽度的 50%），通过 `--sidebar-width` CSS 变量驱动布局。
- `DomainLayout`：内联页面将 `navigation` 放在 Core 左栏对应领域包的可折叠目录下。iframe 页面可传入 `sidebar`，由 Core 在同一目录渲染导航和项目选择，并经该页面的 MessagePort 将选择回传给包内回调。`sidebar.groups` 声明分组、条目 ID、显示名和当前项，`onSelect` 处理条目选择，`project` 可声明项目切换与创建动作，类型为 `DomainSidebar`。沿用 `navigation` 的旧 iframe 页面在其内容区顶部显示导航。
- `SHARED_TABS` 与 `sharedDestination`：列出工作台外层统一提供的标签页，并把指向它们的包内链接换算成外层页面和参数。
- `CoreLinks`：渲染返回工作台核心页的导航按钮组（`core` 基础组件、`history` 历史记录、`settings` 设置、`packages` 领域管理）。
- `ProjectSelector`：订阅配置查询纪元并自动拉取 `query.project_directory` 渲染项目切换下拉框，支持通过 `create` 插槽嵌入领域自定义的「新建项目」控件，支持自定义 `onSelect`。
- `DomainProjectActions`：在已选项目时渲染「移除项目」操作（调用 `domain.project.remove`，保留底层数据并将 `project.select("")` 清空）。
- `DomainStorageSection`：封装 `DomainStorageSettings`，读写 `query.domain.storage` 与 `domain.storage.configure`（携带 `expected_revision`），展示当前领域生效目录、不可用告警与已有项目分布。

### 4. 锚点操作反馈（`ActionFeedback.tsx`、`action-feedback.ts`）

提供与原生 HTML 语义一致的表单控件包装，使异步提交结果（成功 `role="status"` 或错误 `role="alert"`）自动锚定在触发该操作的具体按钮或控件旁，跨 `await` 也不会被其他表单点击抢走：

- 组件：`ActionButton`、`ActionForm`、`ActionInput`、`ActionSelect`（当 `aria-label="讨论角色"` 时自动过滤已归档历史 Agent 与旧 `builtin-agent-*` 重复选项）。
- Hooks 与函数：`useActionFeedback`（返回 `message`、`error`、`setMessage`、`setError`、`setBackgroundError`、`releaseFeedback`、`capture`、`beginFeedback`、`endFeedback`）、`useActionTarget`、`withActionTarget`、`currentActionTarget`、`publishActionFeedback`、`actionTargetFor` 及 `ActionTarget` 类型。

### 5. 统一请求边界（`workbench-request.ts`、`use-read-request.ts`、`rpc-types.ts`）

- `createRequest(transport?, services?)` & `standaloneRequest`：所有 RPC 调用的统一入口（`POST /rpc` JSON-RPC 2.0）：
  - 请求头：`X-DevDesk-Trace-Id` 为每次请求生成的去横线 UUID，`X-DevDesk-Client` 固定为 `workbench`。
  - 分级超时：
    - 25 分钟（`1,500,000 ms`）：`session.open`、`experience.restore`、`runtime.prepare`、`claude_code.auth.start`（登录前先准备执行镜像）
    - 5 分钟（`300,000 ms`）：`codex.auth.start`、`claude_code.auth.submit`、`configuration.templates.reset`、`domain.entity.purge`、`service.history.purge`
    - 30 秒（`30,000 ms`）：其余全部查询与命令
    - 超时且非调用方主动取消时抛出 `RpcResponseTimeout`（查询提示“读取超时，可重新读取”，写命令提示“内核响应超时，操作结果待确认”并附方法名与 `traceId`）。
  - 模板代际自动注入：识别 `isTemplateMutation(method)` 的全部配置变更命令，若本地尚未获知 `catalog_generation` 则先拉取 `query.template_catalog`，再自动附加 `expected_catalog_generation`。
  - 运行准备广播：对 `runtime.prepare*`、`session.open`、`experience.restore`、`codex.auth.*`、`claude_code.auth.start` 自动派发 `devdesk.runtime-preparation` 自定义事件驱动顶部状态条。
  - 会话与错误归一化：HTTP `401` 转为 `RpcError("session_expired", "内核会话已失效")`；JSON-RPC 错误转为 `RpcError(code, detail, data)`；若查询响应的 `catalog_version` 已落后于客户端观测到的版本，直接抛出 `AbortError` 防止脏数据覆盖。
  - 自动缓存失效：写命令成功后自动联动 `observeConfigurationResponse`、`observeCatalogGeneration`、`observeRuntimeCommand`、`invalidateConfigurationQueries` 与 `invalidateModelCatalogs`。
- `useReadRequest(parent)`：为组件作用域创建独立 `AbortController`，组件卸载时自动中止所有非 `shared` 的只读查询（`query.*`、`models.list`、`codex.auth.models`），但不中断写命令。
- `ignoreCancelledRefresh(error)`：仅吞掉 `AbortError`，其余异常继续上抛。
- 类型与异常：`RpcError`、`RpcResponseTimeout`、`Request`、`RequestOptions`（`signal`/`fresh`/`prefetch`/`shared`）、`ResourceVersion`、`HostVersion`、`OrchestrationMode`、`Row`（全仓库唯一允许的 `Record<string, any>` 边界别名）。

### 6. 分层查询缓存与预取（`query-cache.ts`、`configuration-client.ts`）

- `QueryCache`（消费方拥有取消权）：
  - 支持按条数与估算 UTF-16 字节数做 LRU 淘汰；在途请求只要仍有消费方就不会被淘汰。
  - 多个组件共享同一 Key 的在途请求时，取消单个消费方的 `AbortSignal` 只会递减 `consumers` 计数，仅当全部消费方均取消（且 `retainPending` 为 `false`）时才中止底层请求。
- 配置查询缓存（`queries`）：容量 `64 条 / 8 MiB`，缓存以下 18 个配置/目录只读方法：
  `query.configuration_index`、`query.configuration_records`、`query.configuration_usage`、`query.configuration_defaults`、`query.project_configuration`、`query.project_standard_preview`、`query.project_directory`、`query.ui_bootstrap`、`query.standard`、`query.standard_catalog`、`query.workflow_requirements`、`query.workflows`、`query.roles`、`query.model_providers`、`query.permission_resources`、`query.integrations`、`query.integration_bindings`、`query.discussion_agents`。
  - 缓存 Key 由来源、数据目录身份、Host、全局版本、目标领域的来源变更计数、`project_id`（没有时为 `global`）、该项目的变更计数和本地失效序号组成，切换 Host 或数据目录时整体失效；读取期间若版本变化会退避重读，最多读取 4 次（间隔 `25/50/75ms`）。
- 模型目录缓存（`models`）：容量 `16 条 / 1 MiB`，`retainPending = true`（页面卸载仍保留后台发现请求），5 分钟 TTL，失败结果负缓存 15 秒；仅缓存脱敏元数据（`id`/`displayName`/`context_window`/`max_output_tokens`），不缓存凭据。
- 受控预取队列（`prefetchConfiguration`）：队列上限与并发上限均为 2，延迟 `150ms` 启动，且只要存在任意前台请求（`foreground > 0`）就暂停让路，不把模型发现、安装、历史记录或 Standard 闭包计算放入预取。
- 公开观测 API：`configurationIndexParams`、`getConfigurationQueryEpoch`、`getConfigurationSession`、`subscribeConfigurationQueries`、`subscribeConfigurationSession`、`observeConfigurationVersion`、`invalidateConfigurationQueries`、`invalidateModelCatalogs`、`prefetchConfiguration`。

### 7. 运行态缓存与模板代际（`runtime-state.ts`、`template-catalog.ts`）

- `runtime-state.ts`：维护独立的 `QueryCache(128, 8 MiB)`，按两档短 TTL 合并短时高频读请求：
  - 150 ms TTL（执行状态类）：`query.execution_workspace`、`query.workflow_progress`、`query.workflow_management_summary`、`query.orchestration`、`query.workflow_driver` 以及 `query.workflow_instance(view="status")`。
  - 1500 ms TTL（阅读目录类）：`query.workflow_contexts`、`query.workflow_executions`、`query.workflow_materials`。
  - `observeRuntimeEvent(project, event)`：过滤 SSE 事件。`workflow.runtime` 定向通知具体 `instance`/`root`；`resource.changed` 仅对 `feature`/`task`/`project`/`interaction` 触发执行态失效，对 `context`/`document`/`turn`/`session` 与部分 `governance` 资源触发阅读目录失效，刻意忽略逐 Token 与工具日志追加事件，避免整页抖动刷新。
  - `runtimeDisplayKey(value)`：剥离易变的 `cursor` 字段生成展示比较键，避免无关根工作流推进游标引起无意义重渲染。
  - `subscribeRuntime(project, instance, root, refresh)`：按项目/实例/根实例订阅失效通知。
- `template-catalog.ts`：导出 `useCatalogGeneration()`（基于 `useSyncExternalStore`），供页面响应模板重置后的代际变化。

### 8. 通用辅助工具

- `deferPage(importPage)`（`deferred-page.tsx`）：封装轻量级代码分片组件，返回 `{ Page, preload }`，支持悬停/预热加载，失败后重置 `pending` 允许重试。
- `displayText(value)` & `shortId(value)`（`display-text.ts`）：仅在展示层将长 UUID（含可选资源前缀与修订后缀）缩写为前 8 位十六进制标签，不改动底层存储值、表单值或链接目标。
- `byConversationStart`、`byConversationFinish`、`conversationTime`（`conversation-time.ts`）：按 `zh-CN` 24 小时制带毫秒格式展示与排序会话时间。
- `noteAgentRevision(revision)`（`discussion-role-options.ts`）：记录已归档 Agent 修订，配合 `ActionSelect` 隐藏过时选项（但保留当前历史会话已选中的项）。
- `localDateInputValue(date?)`：按用户本地时区生成 `<input type="date">` 的日期值。
- `uploadMaterial`、`readMaterial`、`readMaterialRange`、`downloadMaterial`（`materials.ts`）：项目材料的上传、读取与下载，配套类型 `MaterialRef`、`MaterialUploadOptions` 及 `material-processing.ts` 的处理类型。
