# Web Core 工作台外壳（`web/src/core/`）

`web/src/core/` 包含两个入口：开发 Host 的工作台，负责内核连接、数据集初始化、事件订阅、路由、领域包管理和页面挂载；以及独立的[集群管理页](#集群管理页)。

| 文件 | 职责 |
| --- | --- |
| `index.html` | 最小 HTML 入口（无 `<script type="importmap">`），挂载 `#root` 并加载 `core-main.tsx` |
| `core-main.tsx` | 在 React `StrictMode` 下渲染 `AppRoot`，引入 `style.css` 与 `browser-compat.ts` |
| `browser-compat.ts` | 为非 HTTPS 远端 HTTP 来源补齐 `crypto.randomUUID()`（基于 `crypto.getRandomValues`），确保命令幂等 ID 可用 |
| `DomainWorkbench.tsx` | 工作台外壳 `AppRoot` 负责认证、启动、SSE 与路由状态 |
| `workbench-domain.ts` | 领域目录、路由和 RPC 契约 |
| `DomainSwitcher.tsx` | 已激活领域切换和领域管理入口 |
| `DomainManagementPage.tsx` | ZIP 审阅、安装、生命周期操作和信任公钥管理 |
| `DomainPageHost.tsx` | 动态装载领域页面并提供未绑定页面的通用查询 |
| `DomainSandboxHost.tsx` / `sandbox-entry.tsx` | 为隔离 iframe 申请并释放能力。通过 `MessageChannel` 提供领域上下文、RPC 与项目事件 |
| `shared-events.ts` / `event-transport.ts` / `event-worker.ts` | 跨标签页共享事件流、游标续接与重连 |
| `PackageOverview.tsx` | 领域包概览页 |
| `DomainServicesPage.tsx`、`ServiceCall.tsx`、`service-request.ts` | 「领域服务」页，跨领域包列出服务、发起调用和查看请求，见[统一服务页面](../design/reference/service-page.md) |
| `use-delegation-readiness.tsx` | 提交前检查委托所需授权，并在主工作台提示用户补齐 |
| `ProjectPicker.tsx`、`catalog-request.ts` | 共享页面的项目范围选择，跨领域包合并目录读取 |
| `kept-package-page.ts` | 打开共享页面时保留领域页，避免丢失已填内容 |
| `PageBoundary.tsx` | 捕获页面错误，提供页内重试与返回领域管理 |
| `WorkbenchSetup.tsx` | 数据集初始化和无首页领域的工作流查询 |
| `CorePages.tsx` | 通用核心页与空领域工作台视图（基础组件、流程与规范、角色讨论、角色与代理、历史记录、设置） |
| `CoreDiscussion.tsx` / `DiscussionScope.ts` | 普通讨论支持分页选择项目、核对双方信件及来源。项目失效时停止打开讨论 |
| `style.css` | 全局布局样式与 `--devdesk-*` 设计令牌 |
| `public/connection-probe.html`、`connection-probe.js` | 在隔离来源中探测另一个 Host 的 `/connection` |
| `cluster.html`、`cluster-main.tsx`、`ClusterWorkbench.tsx`、`ClusterProviders.tsx`、`cluster.css`、`cluster/` | 集群管理页 |

## 和领域业务分析师讨论

打开[领域接入包](../plugins/domain-onboarding.md)，从左侧选择项目并进入「角色讨论」。分析师的 Skill、工具和规范可在这里核对。需要形成正式定义时，从「领域接入」提交事项，从请求列表选择「继续办理」，在「执行与交付 → 团队主管」中补件、答复和核对领域包定义。单独的角色讨论不代表已签署定义。

旧数据集按历史会话固定的 Agent 修订保留已确认的原文、正反例与版本依据。

## 启动、认证与数据集初始化序列

`AppRoot` 启动时由 `reload()` 按下图握手，每次请求超时 10 秒：

```mermaid
sequenceDiagram
  participant Core as Web Core (DomainWorkbench)
  participant Host as devdesk-host
  Core->>Host: GET /capabilities
  alt HTTP 401 (未建会话)
    opt 本页内存中有本次登录的连接密钥
      Core->>Host: POST /session (用该密钥重建会话)
      Core->>Host: GET /capabilities (重试)
    end
    Core-->>Core: 仍为 401 时渲染 <KernelAuthentication /> 登录表单
  else HTTP 403 (受限身份)
    Core-->>Core: 只显示工作列表
  end
  Host-->>Core: { protocol_version: 1, setup_required, lifecycle }
  alt setup_required === true
    Core-->>Core: 渲染 <DatasetSetup />，提交 POST /setup 打开或初始化数据集
    Note over Core: 若 lifecycle.status === "initializing"，每 1000ms 轮询直至就绪
  else 就绪
    Core->>Host: 并行 RPC query.domain.active + query.domain.installed
    Core->>Host: 订阅 GET /domain-events?tail=true
  end
```

- 协议版本检查：若 `capabilities.protocol_version` 既不是 `1` 也不是 `undefined`，直接拒绝进入并提示更新。
- 数据集初始化（`DatasetSetup`）：向 `POST /setup` 提交 `path`（默认 `./data`）、`command_id`、`lifecycle.instance_id` 与 `lifecycle.revision`（乐观并发控制）；当后端异步初始化返回 `status: "initializing"` 时，前端以 `1s` 间隔轮询 `/capabilities` 直至完成。
- 停机退出（`shutdown`）：通过 `POST /shutdown` 提交最新 `instance_id` 与 `expected_revision`；成功后置 `stopped = true`、关闭 SSE、卸载领域页面并展示 `<KernelConnection />` 以便重新连接其他或重启后的内核。

## Host 重启检测、SSE 保活与流预算控制

### Host 重启检测
`AppRoot` 通过 `loadedHost` 引用记录上次成功加载时的 `capabilities.lifecycle.instance_id`。一旦检测到新的 `instance_id`，以 `replace = true` 强制刷新 `directory` 与 `packages`（忽略单调递增 `epoch` 防倒退保护），并在 `DomainPage` 上使用包含 `${lifecycle?.instance_id}:${directory.active?.id}:${directory.epoch}:${directory.active?.digest}:${contribution.id}` 的 React `key` 触发完整重挂载，旧 Host 的内存状态不会残留。

### 共享尾流、HTTP/1 预算与重连

- Web Core 和核心配置页共用 `/domain-events?tail=true`。项目页按项目、领域代次及配置订阅范围共享 `/events?tail=true`。同源标签页优先使用 SharedWorker 持有这些连接，浏览器禁用 SharedWorker 时各标签页仍在页内合并相同订阅。最后一个订阅关闭时断开相应连接。
- iframe 通过父桥申请项目订阅。Host 核验租约、项目和代次，父桥只转发请求范围内的事件及游标；仅 `stream.ready` 另带配置版本（不含各项目时钟 `source_epochs`），领域页比较其中的 `host`、`global`、`project` 和 `project_sources` 及游标，首次读取仍是最新时不再重读。无项目订阅只接收领域目录变更提示。项目或代次切换关闭旧订阅。
- 传输按作用域保存游标，重连时续接。超出尾窗后收到 `stream.reset`，前台重新读取权威视图。AppRoot 在真断线时重查会话及目录，从 250 ms 退避到 5 秒。HTTP/1 预算让渡时共享传输在 1.5 秒后重试。
- 标签页隐藏时 AppRoot 暂停目录重试，并解除自己的目录订阅。页面恢复可见时重新检查会话及项目。其他订阅仍可维持共享连接。HTTP/1 连接池保留两条普通请求通道，认证与进程限制见 [RPC 协议参考](../design/reference/rpc.md#sse-事件流与连接配额)。

## URL 路由所有权与版本兼容检查

### URL 参数分工
浏览器 URL 是路由状态的唯一来源，所有跳转先写 `history.pushState`/`replaceState` 再由 `readLocation()` 回读并监听 `popstate`：

- Core 持有 `view`、`project_id` 和 `domain`。`view` 除 Core 页面和领域贡献外，还可取 `operations`（工作与待办）、`services`（领域服务）、`overview`（领域包概览）和 `service:<id>@<version>`（平台提供的服务页）。领域页通过 `route.push()` 或 `route.replace()` 管理其余参数，传入 `null` 可删除对应值。
- 跨贡献保留项目：调用 `navigate({ view, project, params })` 时，若未显式指定 `project` 且源 `view` 与目标 `view` 均为当前领域的 Contribution，则自动延续当前 `project_id`；跳转至 Core 视图（如 `packages`、`core`、`history`、`settings`）时则丢弃 `project_id`。若刷新检查发现 URL 中的 `project_id` 已被删除（`query.project_directory` 返回 `not_found`），Core 自动清理失效项目参数。
- 重新进入领域：Core 在当前浏览器标签页的会话中按领域记住上次选择的项目。通过侧栏或领域管理重新进入时，Core 在 Host 确认项目可用后恢复 `project_id`。手动清空选择或确认项目已移除时，Core 清除该领域保存的选择。

### SDK / Kit 版本兼容门禁
SDK 与 Kit 的主版本由 `workbench-domain.ts` 声明。
- `WEB_SDK_MAJOR = 1`
- `WEB_KIT_MAJOR = version.split(".")[0]`（取自 `web/package.json`）

`supportedTarget(directory)` 仅接受 `renderer === "web.react"` 且 `sdk === 1` 且（未声明 `kit` 或 `kit` 的主版本等于 `WEB_KIT_MAJOR`）的目标。若领域包声明了 `web.react` 目标但版本不匹配，Web Core 整包拒绝装载并显示 `领域包与 Web Core 版本不兼容。`。

## 动态领域页面装载（`DomainPageHost`）

当贡献匹配受支持的 `web.react` 绑定时，Web Core 默认交由 `DomainSandboxHost`。父页面持有 RPC 凭证，iframe 使用短时资产令牌加载页面和共享模块，经 `MessageChannel` 调用获授 RPC。Host 再核对项目、代次与包摘要。当前受信任签名的包可以声明 `isolation: "inline"`，由 Web Core 使用下面的同源装载流程。

隔离页面通过同一通道交由 Web Core 打开工作流材料、原始记录和 Agent 讨论链接。Web Core 校验目标视图和项目，将站内导航写入工作台 URL。显式新标签链接和外部 HTTPS 链接需要浏览器的用户激活，新标签与源页面断开 opener 关系。原始记录读取仍通过该目标页面的获授 RPC。

工作流输入材料链接按冻结来源选择产物范围。子流程接收父流程的 Design Document 等产物时，链接使用生产方的工作范围和该产物 ID。

1. 资源基址与样式注入：
   - 资源基址为 `/domain-assets/{domain_id}/{epoch}/{digest}/`。
   - 样式节点按资源基址及样式路径复用，目录刷新时保持原节点。页面等样式加载完成后再挂载。卸载、切换版本或页面错误会清理样式节点。
2. 带 12 秒超时的动态 `import()`：
   - 动态模块及样式都使用 12 秒加载超时。模块导出必须是页面组件。加载或渲染失败时可在当前页面重试，领域页重试使用新的资源请求地址。
3. 按项目作用域的 `AbortController` 与错误边界：
   - 每次 `shell.project` 变更时，`useLayoutEffect` 会中止上一个项目的 `AbortController` 并为新项目建立新的 `lifetime.signal`，该 signal 与调用方传入的 `options.signal` 通过 `AbortSignal.any` 合并后传给 `request` 与 `invoke`，确保切项目后旧请求不会回写。
   - `<PageBoundary>` 包裹领域页和 `CorePages`。页面异常时侧栏仍可用，也可从错误面板返回领域管理。

贡献没有可用的 `web.react` 绑定时，`DomainPage` 用通用组件 `CoreQuery` 渲染输入及结果，按贡献类型调用 `query.domain.contribution` 或 `query.domain.invoke`。

## 空领域工作台与领域管理

### 全局导航和工作与待办

全局侧栏按工作与待办、领域管理、已激活包、领域服务、角色讨论、流程与规范、角色与代理、基础组件、历史记录、设置的顺序排列。工作台首页和业务菜单在各自的包内展开。

流程与规范、角色与代理、基础组件合并展示全部已启用包、平台和自建的条目，每条标明来源：包名缩写（如 DO、SD）、`Core` 或 `Custom`，可按来源过滤和搜索。页面顶部可选一个项目范围。前端逐个领域读取目录（`web/src/core/catalog-request.ts`），写入按条目引用路由到所属领域；一个定义不能同时引用两个包。Agent 按 Role 折叠，组内以 Harness 与 Model 命名。角色讨论和历史记录先选项目；选中某个包的项目时，讨论打开该包自己的讨论页。

全局基础组件的 Extended Tools 按中文名或接口标识搜索，工具协议标识和冻结修订不变。

工作与待办默认展开领域和项目。领域每页 8 个，平台项目在首页独立显示。每个领域每页 6 个项目，每个项目每页 10 项工作。各层独立翻页，工作翻页使用当前项目的快照。审批人等受限身份只读授权项目和允许处理的决定。

发出委托按 `root`、收到委托按 `target_root` 关联本项目主流程。展开委托行可查看回报并执行受理、答复、签收等操作。尚无本地主流程的请求先占用工作列表中的一个位置。代理决定在主流程中标记，操作仍校验决定版本。接单入口在项目的接单设置中维护。

### 空领域工作台

工作台提供以下 Core 级能力，启用领域包后入口保持不变。
- 导航视图：角色讨论（默认 `builtin-devdesk-agent-administrator`）、流程与规范、角色与代理（`AgentCatalog`）、基础组件（`ConfigurationPage`）、历史记录（`CallHistory`）、设置（`WorkbenchSettings`）。
- 执行镜像准备期间，设置页在准备按钮旁显示动态进度条，并从 `runtime.preparation_status` 读取所选 Harness 的阶段和已用时间。

### 项目改进

入口有两处，内容相同：领域包左侧菜单的「项目设置」，以及工作台「设置」页顶部的「项目范围」选定项目后。每个领域包都在项目设置里显示「项目改进」，「角色讨论」不再重复显示。「设置」页选中的项目写在地址参数 `settings_project` 里，刷新后仍在。

页面只列需要人办的事：

- 右上角两个开关：自动发现问题、用 GPT 诊断。
- 「等您处理」每条一句话，标出平台、流程或 Agent，写明出现次数和步骤。每条只有一个主要操作：交给源码项目修复，或写成经验教训。证据点开才读取。
- 「源码项目」显示平台类和流程类问题各由哪个项目修复，由平台按仓库确定，不能选择。接收策略由平台生成并在首次转交时保存。领域包页面点“到设置里转交修复”会跳到设置页的那条问题。
- 点开证据可以看到关联问题、同因组、诊断更正，以及修复进度：每个阶段的执行者和当前位置。修复请求停止后，点“退回待处理，重新转交”，同因的问题一起退回，再次转交算新的一轮。「重新归因」把诊断得出的结论逐条送回诊断。
- 「生效中的经验教训」可停用。

跨项目经验、对比试验策略和个人工作方法收在「高级」里，日常使用不需要。配置策略时，先指定基线、失败条件、提案 Agent 和反馈流程，核对允许修改的内容、验收用例和尝试上限。预览只展示待提交内容。新策略首次保存为停用状态，启用时 Host 核对项目选择和操作员身份，并冻结授权版本。

在同一项目的「角色讨论」中引用一到五条经验，可以移除选错的引用。使用策略指定的 Agent 发送改进反馈，展开请求详情核对原作者、经验摘要、各轮候选和验收结果。浏览器只记住当前标签页内按项目和会话区分的请求 ID。刷新后重新读取 Host 回执，也可以到项目改进中输入请求 ID 查阅。

采用由 Host 按已授予的策略执行。回退前请核对预演的修订、入口和权限变化。确认时提交预演摘要及策略版本，授权或选择已变化时应先重新读取当前状态。领域包须声明对应能力，Host 仍会验证操作员权限。

### 领域管理界面（`view=packages`）

- 侧栏保留所有已激活的包，超过 4 个时另提供搜索切换。其余布局保留领域管理入口，并允许从已安装列表直接打开激活项。
- 领域管理按领域 ID 分组显示已安装版本，支持搜索、状态筛选和 `.mjs` / `.wasm` 运行时标识。激活、卸载和删除按包摘要显示等待与失败状态。删除会请用户确认，已有项目数据保留。
- 可批量选择 ZIP。`domain.review` 返回签名、风险与权限，用户逐项确认后才调用 `domain.install`，并携带对应 `approved_review_digest`。
- 受信任发布者面板支持查看、添加和移除 Ed25519 公钥。信任更改使待确认项的审阅过期，用户可用原 ZIP 重新审阅。
- `CorePages` 将 200 毫秒窗口内的相关资源事件合并为一次 `query.ui_bootstrap` 刷新，卸载时清理事件流和定时器。

## 集群管理页

`cluster.html` 是独立于工作台的页面，审批人、请求方和运维人员在这里处理集群中单个服务的事项。Control 配置 `web_root`（Web Core 构建目录的绝对路径）后，在 `/cluster.html` 提供它，未配置时返回 404。它不依赖开发 Host，也没有领域页面、配置和工作流。

登录表单填写项目、服务、服务版本和访问令牌。令牌至少 32 个字符，只保存在页面内存里，只放在 `Authorization` 头中，刷新或断开后重新输入。页面从浏览器往返缓存恢复时也会回到登录表单。身份与角色由服务器告知，不需要选择。

| 令牌角色 | 页面 | 可以做什么 |
| --- | --- | --- |
| approver、reviewer | 待审批 | 批准或拒绝业务操作和 Agent 写入，答复问题 |
| requester | 待我答复、我的调用 | 答复问题，查看和取消自己的调用 |
| admin | 需要处置、调用查询、服务状态、OCR 部署策略 | 检索调用，恢复、停止、重新登记退回、按残留结案、允许再做一次、增加查询、指定核对责任人，暂停和恢复受理，修改 OCR 策略 |

其他角色没有页面上的事项。

- **能做什么由服务器决定。** 待办来自 `service.approvals`，处置来自 `service.review` 的 `actions`。页面只有措辞和表单，不判断规则。
- **决定绑定到看见的版本。** 提交批准或拒绝之前重新读取这一项，内容变了就显示新内容，要求重新确认。处置在提交前同样重新读取：请求的修订变了就不提交；期间只多了几次查询的，按最新的操作修订提交。
- **结果未知不当作失败。** 没有收到确定答复时，页面保留同一个 `command_id`，说明结果未知，由用户重复提交同一操作。同一人在两个标签页批准同一项，使用相同的编号，只生效一次。
- **自动更新。** 页面跟随 `/service/feed`，收到变化后重新读取。断线时标明内容可能过时，恢复后自动刷新。权限被收回时清除内容。服务状态每 10 秒读取一次。
- 数量按契约的计量单位显示，平台不知道币种的最小单位，不作换算。
- 原因、责任人和工单各为一行文字，最多 256 字节，约 85 个汉字。
- 页面按自己的地址找接口，可以放在反向代理的子路径下，也可以从 `/services/<别名>/cluster.html` 打开成员服务。
- 不能提交新请求、上传和下载文件。提交签名回执、对账识别费用和发布仍用接口。
- 除本机地址外，页面须经 HTTPS 打开，它使用只在安全上下文中可用的 `crypto.randomUUID()`。

代码在 `web/src/core/cluster/`：`transport.ts` 发送请求并区分被拒绝、没有生效和结果未知，`command.ts` 保证一次只有一个冻结的命令，`live.ts` 跟随事件，`wording.ts` 是全部中文措辞。页面复用 Web Kit 的 `ManagerPage` 版式与 `ServiceDecision` 表单。静态文件路由不要求令牌，只提供 `cluster.html` 与 `assets/` 下单层的 css、js、woff2、svg、png 文件，见 [`web.rs`](../../crates/host/src/cluster/web.rs)。所用方法和角色见 [Control 的 RPC 方法](../design/reference/rpc.md#control-的-rpc-方法与角色)。

## 状态一致性

- SSE 刷新只更新只读视图，不覆盖正在编辑的草稿与原始 `expected_revision`。提交遇到 `revision_conflict` 时保留草稿并提示用户对比。
- 写操作显示 busy、错误与操作结果，前端不推定持久化业务终态。

编码约定见[构建、规范、样式与测试](build-and-standards.md)。
