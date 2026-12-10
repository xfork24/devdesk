# Web Core 工作台外壳（`web/src/core/`）

`web/src/core/` 负责浏览器工作台的内核连接、数据集初始化、事件订阅、路由、领域包管理和页面挂载。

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
| `PageBoundary.tsx` | 捕获页面错误，提供页内重试与返回领域管理 |
| `WorkbenchSetup.tsx` | 数据集初始化和无首页领域的工作流查询 |
| `CorePages.tsx` | 通用核心页与空领域工作台视图（基础组件、流程与规范、角色讨论、角色与代理、历史记录、设置） |
| `CoreSmokeWorkflow.tsx` | 空领域下验证内核可用性的内建基础测试（运行 `builtin-devdesk-workflow-smoke:1`） |
| `style.css` | 全局布局样式与 `--devdesk-*` 设计令牌（Design Tokens） |

---

## 启动、认证与数据集初始化序列

`AppRoot` 启动时通过 `reload()` 执行确定性握手（每次请求均带 `10s` `AbortSignal.timeout`）：

```mermaid
sequenceDiagram
  participant Core as Web Core (DomainWorkbench)
  participant Host as devdesk-host
  Core->>Host: GET /capabilities
  alt HTTP 401 (未建会话)
    Core->>Host: POST /session {} (尝试无口令本机自动建会话)
    alt 200 OK
      Core->>Host: GET /capabilities (重试)
    else 401 Unauthorized (启用了访问口令)
      Core-->>Core: 渲染 <KernelAuthentication /> 登录表单
    end
  end
  Host-->>Core: { protocol_version: 1, setup_required, lifecycle }
  alt setup_required === true
    Core-->>Core: 渲染 <DatasetSetup />，提交 POST /setup 打开或初始化数据集
    Note over Core: 若 lifecycle.status === "initializing"，每 1000ms 轮询直至就绪
  else 就绪
    Core->>Host: 并行 RPC query.domain.active + query.domain.installed
    Core->>Host: 打开 SSE GET /domain-events
  end
```

关键校验规则：
- **协议版本检查**：若 `capabilities.protocol_version` 既不是 `1` 也不是 `undefined`，直接拒绝进入并提示更新。
- **数据集初始化（`DatasetSetup`）**：向 `POST /setup` 提交 `path`（默认 `./data`）、`command_id`、`lifecycle.instance_id` 与 `lifecycle.revision`（乐观并发控制）；当后端异步初始化返回 `status: "initializing"` 时，前端以 `1s` 间隔轮询 `/capabilities` 直至完成。
- **停机退出（`shutdown`）**：通过 `POST /shutdown` 提交最新 `instance_id` 与 `expected_revision`；成功后置 `stopped = true`、关闭 SSE、卸载领域页面并展示 `<KernelConnection />` 以便重新连接其他或重启后的内核。

---

## Host 重启检测、SSE 保活与流预算控制

### Host 重启检测
`AppRoot` 通过 `loadedHost` 引用记录上次成功加载时的 `capabilities.lifecycle.instance_id`。一旦检测到新的 `instance_id`，以 `replace = true` 强制刷新 `directory` 与 `packages`（忽略单调递增 `epoch` 防倒退保护），并在 `DomainPage` 上使用包含 `${lifecycle?.instance_id}:${directory.epoch}:${directory.active?.digest}:${contribution.id}` 的 React `key` 触发完整重挂载，确保旧 Host 的任何内存态不会残留。

### `/domain-events` SSE、HTTP/1 预算与重连策略
浏览器对同一源的 HTTP/1.1 并发连接数存在严格上限（通常为 6 条），内核为 SSE 预留了 **4 条并发流预算**，超额时会发送 `stream-deferred` 事件主动让渡连接给普通 RPC 请求：

- **正常监听**：收到 `domain` 事件时将退避延迟重置为 `250ms`；若此前处于断线重连态（`reconnecting`），递增 **`streamGeneration`** 通知已挂载的领域页和核心页重建项目级 `/events` 流；若事件携带的 `epoch !== directoryEpoch.current`，立刻触发 `synchronize(true)` 拉取最新目录。
- **连接让渡（`stream-deferred`）**：收到该事件后标记 `deferred = true`，`onerror` 不主动关闭，交由浏览器 `EventSource` 按服务端下发的 `retry` 间隔自动续连。
- **断线指数退避**：非 `deferred` 断线时关闭旧流、置 `reconnecting = true`，按 **`250ms → 500ms → 1000ms → 2000ms → 4000ms → 5000ms`** 指数退避重试 `synchronize(true)`。
- **标签页可见性管理（`visibilitychange`）**：页面切至后台（`hidden`）时暂停重试定时器并主动关闭 `/domain-events` 释放连接；重新可见时立即执行 `synchronize(true)` 并递增 `streamGeneration` 恢复实时推送。
- **断连与切核**：当连接失败或内核退出时，页面始终提供 `<KernelConnection />` 允许用户切换内核地址或重试。

---

## URL 路由所有权与版本兼容检查

### URL 参数分工
Web Core 将浏览器 URL 作为单一真实来源（Single Source of Truth），所有跳转均先写 `history.pushState`/`replaceState` 再由 `readLocation()` 回读并监听 `popstate`：

- Core 持有 `view`、`project_id` 和 `domain`。领域页通过 `route.push()` 或 `route.replace()` 管理其余参数，传入 `null` 可删除对应值。
- **跨贡献保留项目**：调用 `navigate({ view, project, params })` 时，若未显式指定 `project` 且源 `view` 与目标 `view` 均为当前领域的 Contribution，则自动延续当前 `project_id`；跳转至 Core 视图（如 `packages`、`core`、`history`、`settings`）时则丢弃 `project_id`。若刷新检查发现 URL 中的 `project_id` 已被删除（`query.project_directory` 返回 `not_found`），Core 自动清理失效项目参数。
- **重新进入领域**：Core 在当前浏览器标签页的会话中按领域记住上次选择的项目。通过侧栏或领域管理重新进入时，Core 在 Host 确认项目可用后恢复 `project_id`。手动清空选择或确认项目已移除时，Core 清除该领域保存的选择。

### SDK / Kit 版本兼容门禁
SDK 主版本和 Kit 版本由 `workbench-domain.ts` 声明。
- `WEB_SDK_MAJOR = 1`
- `WEB_KIT_RELEASE = version.split(".").slice(0, 2).join(".")`（当前 `web/package.json` 为 `0.6.0` → `"0.6"`）

`supportedTarget(directory)` 仅接受 `renderer === "web.react"` 且 `sdk === 1` 且（未声明 `kit` 或 `kit === "0.6"`）的目标。若领域包声明了 `web.react` 目标但版本不匹配，Web Core 整包拒绝装载并显示 `领域包与 Web Core 版本不兼容。`，避免运行期渲染错位。

---

## 动态领域页面装载（`DomainPageHost`）

当贡献匹配受支持的 `web.react` 绑定时，Web Core 默认交由 `DomainSandboxHost`。父页面持有 RPC 凭证，iframe 使用短时资产令牌加载页面和共享模块，经 `MessageChannel` 调用获授 RPC。Host 再核对项目、代次与包摘要。当前受信任签名的包可以声明 `isolation: "inline"`，由 Web Core 使用下面的同源装载流程。

隔离页面通过同一通道交由 Web Core 打开工作流材料、原始记录和 Agent 讨论链接。Web Core 校验目标视图和项目，将站内导航写入工作台 URL。显式新标签链接和外部 HTTPS 链接需要浏览器的用户激活，新标签与源页面断开 opener 关系。原始记录读取仍通过该目标页面的获授 RPC。

工作流输入材料链接按冻结来源选择产物范围。子流程接收父流程的 Design Document 等产物时，链接使用生产方的工作范围和该产物 ID。

1. **资源基址与样式注入**：
   - 资源基址为 `/domain-assets/{domain_id}/{epoch}/{digest}/`。
   - 样式节点按资源基址及样式路径复用，目录刷新时保持原节点。页面等样式加载完成后再挂载。卸载、切换版本或页面错误会清理样式节点。
2. **带 12 秒超时的动态 `import()`**：
   - 动态模块及样式都使用 12 秒加载超时。模块导出必须是页面组件。加载或渲染失败时可在当前页面重试，领域页重试使用新的资源请求地址。
3. **按项目作用域的 `AbortController` 与错误边界**：
   - 每次 `shell.project` 变更时，`useLayoutEffect` 会中止上一个项目的 `AbortController` 并为新项目建立新的 `lifetime.signal`，该 signal 与调用方传入的 `options.signal` 通过 `AbortSignal.any` 合并后传给 `request` 与 `invoke`，确保切项目后旧请求不会回写。
   - `<PageBoundary>` 包裹领域页和 `CorePages`。页面异常时侧栏仍可用，也可从错误面板返回领域管理。

贡献没有可用的 `web.react` 绑定时，`DomainPage` 用通用组件 `CoreQuery` 渲染输入及结果，按贡献类型调用 `query.domain.contribution` 或 `query.domain.invoke`。

---

## 空领域工作台与领域管理

### 空领域工作台（`CorePages` 与 `CoreSmokeWorkflow`）
当未激活任何领域包（`directory.active === null`）时，工作台不会空白，而是完整开放 Core 级能力：
- **导航视图**：角色讨论（默认 `builtin-devdesk-agent-administrator`）、流程与规范（含基础测试）、角色与代理（`AgentCatalog`）、基础组件（`ConfigurationPage`）、历史记录（`CallHistory`）、设置（`WorkbenchSettings`）。
- **内建冒烟测试（`CoreSmokeWorkflow`）**：在「流程与规范」页提供「运行基础测试」按钮，自动创建独立测试项目（`project.create`）并启动内置工作流 **`builtin-devdesk-workflow-smoke:1`**（标准 `builtin-devdesk-standard-maintenance:1`，`orchestration.mode: "rust"`），通过 `/events?project_id=...&tail=true` 实时驱动 `<WorkflowInstanceView />` 展示回执并交由人工确认，用于快速核验内核、事件流与存储链路。

### 领域管理界面（`view=packages`）

- 侧栏在已激活领域超过 4 个时提供可搜索的紧凑切换器。其余布局保留领域管理入口，并允许从已安装列表直接打开激活项。
- 领域管理按领域 ID 分组显示已安装版本，支持搜索、状态筛选和 `.mjs` / `.wasm` 运行时标识。激活、卸载和删除按包摘要显示等待与失败状态。删除会请用户确认，已有项目数据保留。
- 可批量选择每个不超过 2 MiB 的 ZIP。`domain.review` 返回签名、风险与权限，用户逐项确认后才调用 `domain.install`，并携带对应 `approved_review_digest`。
- 受信任发布者面板支持查看、添加和移除 Ed25519 公钥。信任更改使待确认项的审阅过期，用户可用原 ZIP 重新审阅。
- `CorePages` 将 200 毫秒窗口内的相关资源事件合并为一次 `query.ui_bootstrap` 刷新，卸载时清理事件流和定时器。

---

## 交互与状态一致性保障

Web Core 与底层 Kit/SDK 共同贯彻以下行为保障（详见 [构建、规范、样式与测试](build-and-standards.md)）：
- **草稿保护与乐观锁**：SSE 实时刷新只更新只读视图，不覆盖用户正在编辑的草稿与原始 `expected_revision`；提交遭遇 `revision_conflict` 时保留草稿并提示用户对比决定，绝不静默覆盖。
- **真实表达 Host 状态**：所有写操作明确展示 busy、错误与操作锚点反馈，前端绝不自行伪造或推定持久化业务终态。
