# Web Core 工作台外壳（`web/src/core/`）

`web/src/core/` 是 DevDesk 浏览器应用的唯一入口和容器外壳，由 **7 个文件**组成，负责内核连接认证、数据集初始化、事件流保活、URL 路由所有权、领域包生命周期管理与领域页面的动态安全装载。

| 文件 | 职责 |
| --- | --- |
| `index.html` | 最小 HTML 入口（无 `<script type="importmap">`），挂载 `#root` 并加载 `core-main.tsx` |
| `core-main.tsx` | 在 React `StrictMode` 下渲染 `AppRoot`，引入 `style.css` 与 `browser-compat.ts` |
| `browser-compat.ts` | 为非 HTTPS 远端 HTTP 来源补齐 `crypto.randomUUID()`（基于 `crypto.getRandomValues`），确保命令幂等 ID 可用 |
| `DomainWorkbench.tsx` | 工作台主状态机 `AppRoot`：认证/启动、SSE、路由、领域包管理、`DomainPage` 动态装载与 `<CoreQuery />` 兜底 |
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

- **Core 独占参数（`CORE_KEYS`）**：`view` 与 `project_id`。
- **领域自由参数（`route.params`）**：除 `view`、`project_id` 以外的所有查询参数由领域页通过 `route.push()` / `route.replace()` 读写（传入 `null` 删除键），写入时 Core 自动过滤掉 `CORE_KEYS`。
- **跨贡献保留项目**：调用 `navigate({ view, project, params })` 时，若未显式指定 `project` 且源 `view` 与目标 `view` 均为当前领域的 Contribution，则自动延续当前 `project_id`；跳转至 Core 视图（如 `packages`、`core`、`history`、`settings`）时则丢弃 `project_id`。若刷新检查发现 URL 中的 `project_id` 已被删除（`query.project_directory` 返回 `not_found`），Core 自动清理失效项目参数。

### SDK / Kit 版本兼容门禁
`DomainWorkbench.tsx` 声明两个硬性版本常量：
- `WEB_SDK_MAJOR = 1`
- `WEB_KIT_RELEASE = version.split(".").slice(0, 2).join(".")`（当前 `web/package.json` 为 `0.6.0` → `"0.6"`）

`supportedTarget(directory)` 仅接受 `renderer === "web.react"` 且 `sdk === 1` 且（未声明 `kit` 或 `kit === "0.6"`）的目标。若领域包声明了 `web.react` 目标但版本不匹配，Web Core 整包拒绝装载并显示 `领域包与 Web Core 版本不兼容。`，避免运行期渲染错位。

---

## 动态领域页面装载（`DomainPage`）

当选中的 Contribution 匹配到受支持的 `web.react` 绑定时，`DomainPage` 按以下机制隔离并挂载领域组件：

1. **资源基址与样式注入**：
   - 资源路径固定为 `/domain-assets/${epoch}/${directory.active?.digest}/`，带摘要天然防旧缓存污染。
   - 通过 `useLayoutEffect` 将 `target.styles` 以 `<link rel="stylesheet">` 注入 `document.head`，在卸载或切换领域包/版本时自动 `link.remove()` 清理，防止样式泄漏。
2. **带 12 秒超时的动态 `import()`**：
   - `loadDomainPage(entry, exportName)` 使用 `Promise.race` 对 `import(/* @vite-ignore */ entry)` 施加 **12,000 ms** 超时，并校验导出符号 `typeof module[exportName] === "function"`；失败后展示 `DomainPageError` 及「重新载入当前页面」按钮。
3. **按项目作用域的 `AbortController` 与错误边界**：
   - 每次 `shell.project` 变更时，`useLayoutEffect` 会中止上一个项目的 `AbortController` 并为新项目建立新的 `lifetime.signal`，该 signal 与调用方传入的 `options.signal` 通过 `AbortSignal.any` 合并后传给 `request` 与 `invoke`，确保切项目后旧请求不会回写。
   - `<PageBoundary key={lifetime.project}>` 捕获领域组件渲染期异常，阻止单个领域页崩溃拖垮整个工作台外壳（左侧「领域管理」入口始终可用）。
4. **未绑定 UI 的 `<CoreQuery />` 兜底**：
   - 若领域包未声明 `web.react` 绑定（或仅声明了纯数据投影 Contribution），`DomainPage` 自动退化为通用表单组件 `<CoreQuery />`，按 `contribution.inputs` 渲染输入项并调用 `query.domain.contribution`（投影型）或 `query.domain.invoke`（直调型），按 `contribution.fields` 展示结构化结果。

---

## 空领域工作台与领域管理

### 空领域工作台（`CorePages` 与 `CoreSmokeWorkflow`）
当未激活任何领域包（`directory.active === null`）时，工作台不会空白，而是完整开放 Core 级能力：
- **导航视图**：角色讨论（默认 `builtin-devdesk-agent-administrator`）、流程与规范（含基础测试）、角色与代理（`AgentCatalog`）、基础组件（`ConfigurationPage`）、历史记录（`CallHistory`）、设置（`WorkbenchSettings`）。
- **内建冒烟测试（`CoreSmokeWorkflow`）**：在「流程与规范」页提供「运行基础测试」按钮，自动创建独立测试项目（`project.create`）并启动内置工作流 **`builtin-devdesk-workflow-smoke:1`**（标准 `builtin-devdesk-standard-maintenance:1`，`orchestration.mode: "rust"`），通过 `/events?project_id=...&tail=true` 实时驱动 `<WorkflowInstanceView />` 展示回执并交由人工确认，用于快速核验内核、事件流与存储链路。

### 领域管理界面（`view=packages`）
- **批量导入 ZIP**：支持多选 `.zip` 文件，前端先校验单文件大小 **≤ 2 MiB**（`2 * 1024 * 1024` 字节），转 Base64 逐个调用 `domain.install`，汇总成功计数与失败明细列表。
- **生命周期操作**：对已安装包列表提供**激活（`domain.activate`）**、**卸载（`domain.deactivate`）**、**删除（`domain.uninstall`，弹确认框且明示保留项目数据）**，并按包摘要提供**「强制 (`force`)」**勾选框以允许在存在在途工作流或待核对操作时执行变更。激活成功后若新包声明了 `home: true` 贡献，自动跳转进入该领域首页。

---

## 交互与状态一致性保障

Web Core 与底层 Kit/SDK 共同贯彻以下行为保障（详见 [构建、规范、样式与测试](build-and-standards.md)）：
- **草稿保护与乐观锁**：SSE 实时刷新只更新只读视图，不覆盖用户正在编辑的草稿与原始 `expected_revision`；提交遭遇 `revision_conflict` 时保留草稿并提示用户对比决定，绝不静默覆盖。
- **真实表达 Host 状态**：所有写操作明确展示 busy、错误与操作锚点反馈，前端绝不自行伪造或推定持久化业务终态。
