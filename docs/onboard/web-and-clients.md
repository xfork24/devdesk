# Web 界面与非浏览器客户端

DevDesk 将**呈现语义**与**具体前端实现**拆成两层：
- `ui/contributions.json` 声明与客户端无关的页面、上下文与数据投影；
- `domain.json` 的 `ui.targets` 将贡献绑定到浏览器渲染目标 `web.react`。Web Core 默认在隔离 iframe 中加载页面，通过消息桥提供 `DomainContext`。在 `requires.rpc` 中列出页面使用的 RPC，Host 继续校验方法与项目归属。

正式接口规格见 [Web SDK 参考](../web/sdk.md)、[Web Kit 参考](../web/kit.md) 与 [前端构建与规范](../web/build-and-standards.md)。

---

## 1. 声明 `ui/contributions.json`

`ui/contributions.json` 必须满足 [`schemas/domain-contributions.schema.json`](../../schemas/domain-contributions.schema.json)。每个条目支持两种常见形态：

| 形态 | 适用场景 | 关键字段 |
|---|---|---|
| **处理器驱动页面** | 页面主数据来自本包某个自定义处理器（如 `onboard-demo.ping`） | `"query": "onboard-demo.ping"`，不设或设 `"projection": false` |
| **通用投影页面** | 页面数据直接来自平台查询 RPC，既给 Web 页面用，也让 CLI/原生客户端直接读取 | `"projection": true` + 平台查询方法（如 `query.domain.entities`、`query.domain.workflow`、`query.configuration_index`）+ `inputs` + `fields` |

以下使用假设的 `my-domain` 展示投影和工作台绑定。

```json
[
  {
    "id": "my-domain.fulfillment",
    "title": "履约工作台",
    "kind": "page",
    "context": "project",
    "projection": true,
    "query": "query.domain.workflow",
    "inputs": [
      { "key": "project_id", "label": "项目 ID" },
      { "key": "execution_id", "label": "流程实例 ID" }
    ],
    "fields": [
      { "key": "record", "label": "流程状态" },
      { "key": "domain_submission", "label": "产物交付" }
    ]
  }
]
```

然后在 `domain.json` 的 `ui.targets` 中绑定到编译后的 ES 模块入口与导出组件名：

```json
"ui": {
  "contributions": "ui/contributions.json",
  "style_prefix": "demo-",
  "targets": [
    {
      "renderer": "web.react",
      "sdk": 1,
      "kit": "0.6",
      "styles": ["ui/web/workbench.css"],
      "bindings": [
        {
          "contribution": "my-domain.fulfillment",
          "entry": "ui/web/workbench.mjs",
          "export": "FulfillmentWorkbench",
          "home": true
        }
      ]
    }
  ]
}
```

只使用 Web SDK 时声明 `"sdk": 1` 即可。使用 Web Kit 时还需声明 `"kit": "0.6"`，主版本须与目标 Web Core 一致。目标默认使用 `isolation: "iframe"`，显式声明 `"inline"` 还需当前受信任的包签名。Host 可强制全部使用 iframe。

---

## 2. 使用 `@devdesk/web-sdk` 构建业务页面

### `useDomain()` 上下文

所有被 Web Core 挂载的领域组件都通过 `useDomain()` 获取与核心通信的唯一合法通道：

| 属性 / 方法 | 类型与用途 |
|---|---|
| `epoch` | 当前活动领域代次（数字）；调用领域 RPC（如 `domain.entity.put`、`domain.workflow.start`、`query.domain.entities`）时显式传入 |
| `contribution` | 当前激活的贡献 ID |
| `project` | `{ id: string, select: (id: string) => void }` —— **注意**：它只包含当前项目 ID 和切换方法，**不是**完整项目记录 |
| `route` | `{ params, replace, push }` —— 读写当前页面的 URL 查询参数（`view` 与 `project_id` 由 Core 持有，业务参数用 `route.replace` / `route.push`，传 `null` 删除键） |
| `navigate` | `({ view, project?, params? }) => void` —— 在本包贡献或核心页之间跳转 |
| `request` | `(method, params?, options?) => Promise<Row>` —— 统一 JSON-RPC 边界（内置超时、错误归一化、`domain_epoch` 注入、缓存与失效；读刷新传 `{ fresh: true, signal }`） |
| `invoke` | `(handler, input) => Promise<unknown>` —— 便捷调用**不依赖 `project_id`** 的本包处理器 |
| `events` | `(projectId?) => EventSource` —— 创建受管 SSE 项目事件流 |
| `streamGeneration` | `number \| undefined` —— 当 Web Core 重新建立 Host 会话时递增；务必将其加入订阅 `events()` 的 `useEffect` 依赖数组，确保断线重连后自动重建事件流 |
| `shutdown` | `() => Promise<void>`。隔离页面调用会返回 `permission_denied`，Host 停机由核心工作台发起 |

### 关键细节：`invoke` vs `request("query.domain.invoke", ...)`

- 如果处理器**不声明 `core`**，直接调用 `await invoke("my-domain.ping", {})`。
- 如果处理器声明了 **`core: "domain.entities"`**（需要读取项目内的业务对象），**必须改用 `request`** 显式传入 `epoch` 和 `project_id`：

```ts
const result = await request("query.domain.invoke", {
  epoch,
  project_id: project.id,
  handler: "my-domain.order.validate",
  input: { order },
});
```

### 订阅项目事件（含 `streamGeneration` 与清理）

```tsx
const { events, project, streamGeneration } = useDomain();

useEffect(() => {
  if (!project.id) return;
  const source = events(project.id);
  let timer: number | undefined;
  source.onmessage = () => {
    if (timer !== undefined) return;
    timer = window.setTimeout(() => {
      timer = undefined;
      setRefreshVersion((v) => v + 1);
    }, 180);
  };
  return () => {
    source.close();
    window.clearTimeout(timer);
  };
}, [events, project.id, streamGeneration]);
```

### 内置布局与核心槽位组件

`@devdesk/web-sdk` 提供与 Web Core 风格一致的布局和槽位，直接组合即可：

- **`<DomainLayout navigation={...}>`**：标准左侧导航 + 主内容区布局；导航顶部放置 `<ProjectSelector create={<CreateProjectButton />} />`。
- **`<DomainProjectActions />`**：放在领域项目设置页中，提供「移除项目」（调用 `domain.project.remove`，保留磁盘数据）。
- **`<DomainStorageSection />`**：放在工作台「设置」页中，显示并配置当前领域的外部数据父目录（调用 `query.domain.storage` / `domain.storage.configure`）。
- **交互控件**：`ActionButton`、`ActionForm`、`ActionInput`、`ActionSelect` 自动集成动作反馈与无障碍属性。

业务写入（如 `domain.entity.put`、`domain.entity.delete`、`domain.workflow.start`）务必保留读取到的 `expected_revision`（新建传 `0`）并生成幂等的 `command_id: crypto.randomUUID()`，避免盲目覆盖并发修改。详见 [数据与并发恢复](../design/data-and-recovery.md)。

---

## 3. 正确接入 `@devdesk/web-kit` 共享工作台标签页

业务侧栏放自己的核心业务页和项目设置。**角色讨论、流程与规范、角色与代理、基础组件、历史记录**由工作台外层统一提供，并按来源标记各包的条目；使用 `workbench` 声明的包仍要在 `pages` 中列出它们（讨论页和流程详情依赖声明与权限），导航不再显示。自带导航的包可用 `@devdesk/web-sdk` 的 `sharedDestination` 把旧链接指向外层页面，并用 `SHARED_TABS` 隐藏这五项。

> **重要避坑（Kit 组件 Props 与 Scope）**：
> `@devdesk/web-kit` 中的 `RoleConversation`、`ConfigurationPage`、`AgentCatalog`、`CallHistory` **不能直接传入 `useDomain().project`**（那只是 `{ id, select }`）。它们要求：
> 1. 先调用 `request("query.ui_bootstrap", { project_id: project.id || undefined, limit: 1 })` 读取启动数据 `data`；
> 2. 将完整项目记录 `const selected = data?.active_project ?? undefined`（`Row`）作为 `project` prop 传入，并传入 `installations={data?.runtime_installations || []}` 与 `refresh` 回调；
> 3. 最外层必须包裹 `<ConfigurationScope.Provider value={{ request, projectId: project.id || undefined, storageNamespace: DOMAIN_ID }}>`；
> 4. 「设置」标签页可复用 `WorkbenchSettings`，只展示当前页面具备权限的功能。隔离页面省略 `onShutdown`，全局管理操作交给核心工作台。

下例展示手工接入 Kit 的方式。直接装配通用页面可参考 [DomainWorkspace](../../web/src/kit/DomainWorkspace.tsx) 和[最小工作台](../../tests/fixtures/intake/list.mjs)。

```tsx
import { useCallback, useEffect, useMemo, useState } from "react";
import { DomainStorageSection, useDomain, type Row } from "@devdesk/web-sdk";
import {
  AgentCatalog,
  CallHistory,
  ConfigurationPage,
  ConfigurationScope,
  RoleConversation,
  RuntimePreparationStatus,
  WorkbenchSettings,
} from "@devdesk/web-kit";

const DOMAIN_ID = "my-domain";

export function MyDomainWorkbench() {
  const { project, request, route } = useDomain();
  const tab = route.params.tab || "discussion";
  const [data, setData] = useState<Row>();
  const [error, setError] = useState("");

  const scope = useMemo(
    () => ({
      request,
      projectId: project.id || undefined,
      storageNamespace: DOMAIN_ID,
    }),
    [request, project.id],
  );

  const refresh = useCallback(async () => {
    const reply = await request(
      "query.ui_bootstrap",
      { project_id: project.id || undefined, limit: 1 },
      { fresh: true },
    );
    setData(reply);
  }, [request, project.id]);

  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.ui_bootstrap",
      { project_id: project.id || undefined, limit: 1 },
      { signal: controller.signal },
    ).then(
      (reply) => setData(reply),
      (failure: unknown) => {
        if (!controller.signal.aborted) setError(String(failure));
      },
    );
    return () => controller.abort();
  }, [request, project.id]);

  const selected = data?.active_project ?? undefined;
  const installations = data?.runtime_installations || [];

  return (
    <ConfigurationScope.Provider value={scope}>
      {error && <p role="alert">{error}</p>}
      {data && tab === "discussion" && (
        <RoleConversation
          request={request}
          project={selected}
          refresh={refresh}
          preferredAgentId="my-domain.agent-manager"
          initialOwner={project.id || "global"}
        />
      )}
      {data && (tab === "workflows" || tab === "components") && (
        <ConfigurationPage
          key={tab}
          group={tab === "workflows" ? "processes" : "foundations"}
          request={request}
          project={selected}
          installations={installations}
          refresh={refresh}
        />
      )}
      {data && tab === "actors" && (
        <AgentCatalog
          request={request}
          project={selected}
          installations={installations}
        />
      )}
      {data && tab === "history" && (
        <CallHistory
          request={request}
          project={selected}
          historyScope={project.id ? "project" : "global"}
        />
      )}
      {data && tab === "settings" && (
        <>
          <RuntimePreparationStatus request={request} />
          <WorkbenchSettings
            data={data}
            request={request}
            refresh={refresh}
            storageSection={<DomainStorageSection />}
          />
        </>
      )}
    </ConfigurationScope.Provider>
  );
}
```

---

## 4. 样式隔离、构建防清空与边界 Lint

### CSS `style_prefix` 规则与 `--asset` 构建模式

由于领域样式表会与 Web Core 共享同一文档上下文，SDK 在 `check` / `build` 阶段强制执行样式隔离（契约 W6）：

1. 当任意目标声明了 `styles` 时，包必须在 `ui.style_prefix` 声明前缀，正则为 `^[a-z][a-z0-9]*-$`（例如 `"demo-"`、`"sd-"`、`"od-"`）。
2. `styles` 中的每个路径必须匹配 `^ui/web/.*\.css$`。
3. 样式表里**每一条规则选择器**（包括 `@media`、`@supports`、`@container` 内部规则）都必须包含至少一个以该前缀开头的类选择器（`\.${style_prefix}[a-z0-9][a-z0-9-]*`），否则 `devdesk-domain check` 直接报错。

**防止 Vite 清空手写 CSS**：
[`sdk/domain/vite.mjs`](../../sdk/domain/vite.mjs) 的 `createDomainConfig` 默认设置了 `build.emptyOutDir = true`。请始终把 Vite 输出指向包外的构建目录（例如 `web/dist` 或 `target/web/<domain-id>`），手写 CSS 留在源码的 `ui/web/<name>.css`，打包时通过 `--asset` 合并：

```bash
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" build "$PLUGIN_DIR" \
  --asset "$PLUGIN_DIR/web/dist:ui/web" \
  --out "$PWD/my-domain-0.1.0.zip"
```

### ESLint 边界检查（`sdk/domain/eslint.mjs`）

SDK 提供 [`sdk/domain/eslint.mjs`](../../sdk/domain/eslint.mjs) 的 `createDomainEslintConfig({ packageDir, entry: "entry.tsx" })`，在本地和 CI 自动拦截违反 Web SDK 契约 W1 / W2 / W5 的代码：

| 拦截规则 | 原因与正确替代 |
|---|---|
| 禁止 `fetch` 与 `window.fetch` | 经 `useDomain()` 的 `request` 或 `invoke` 使用授权能力 |
| 禁止 `EventSource` 与 `window.EventSource` | 必须经 `useDomain().events(projectId)` 订阅受管事件流 |
| 禁止 `location` / `history` 及其 `window.*` 属性 | 必须经 `useDomain()` 的 `route` / `project` / `navigate` 读写路由 |
| 禁止导入 `**/web/src/**` 与 `**/web/dist/**` | 只能从 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 导入 |
| 入口文件（`entry.tsx`）强制 `react-refresh/only-export-components: "error"` | 契约 W1：入口模块的所有导出必须是 React 组件 |
| 强制 `@typescript-eslint/no-explicit-any: "error"` 与 `react-hooks/rules-of-hooks: "error"` | 保证类型安全与 Hook 正确性 |

`createDomainEslintConfig` 会从你的领域 `web/node_modules` 解析 ESLint 插件，因此 SDK 制品本身零 npm 依赖。

### 独立仓库 vs Monorepo 内的 `tsconfig.json`

- **使用独立解压的 SDK 制品开发时**：`paths` 指向解压后的 `sdk/domain/web/sdk/domain-sdk.d.ts`、`sdk/domain/web/kit/kit-main.d.ts` 以及本包的 `./node_modules/@types/react*`（见 [快速上手](./quickstart.md)）。
- **在 DevDesk 源码仓库内开发内置插件时**：可配置回退路径，优先读 SDK 生成的 `.d.ts`，不存在时回退到 `web/src/` 源码与仓库共享 `web/node_modules/@types`：

```json
{
  "extends": "../../../sdk/domain/tsconfig.web.json",
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@devdesk/web-sdk": [
        "../../../sdk/domain/web/sdk/domain-sdk.d.ts",
        "../../../web/src/sdk/domain-sdk.ts"
      ],
      "@devdesk/web-kit": [
        "../../../sdk/domain/web/kit/kit-main.d.ts",
        "../../../web/src/kit/kit-main.ts"
      ],
      "react": ["./node_modules/@types/react", "../../../web/node_modules/@types/react"],
      "react/*": ["./node_modules/@types/react/*", "../../../web/node_modules/@types/react/*"],
      "react-dom/*": ["./node_modules/@types/react-dom/*", "../../../web/node_modules/@types/react-dom/*"]
    },
    "typeRoots": ["./node_modules/@types", "../../../web/node_modules/@types"]
  },
  "include": ["entry.tsx", "src"]
}
```

---

## 5. 对接非浏览器客户端

CLI、桌面端或移动端客户端完全不需要加载 Web 资产，只需走标准 HTTP + JSON-RPC + SSE 协议即可消费你的领域插件：

1. **建立会话**：`POST /session` 传 `{"access_token": "..."}`（本机密钥在 Host 启动时打印的连接密钥文件中，缺少密钥返回 401），保存返回的 `HttpOnly` Cookie。
2. **发现活动领域与贡献目录**：调用 `query.domain.active`，获取 `epoch`、`active`（ID、版本、摘要）、`contributions` 与源修订列表。
3. **读取声明式投影**：对任意 `"projection": true` 的贡献，调用 `query.domain.contribution`：

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "query.domain.contribution",
  "params": {
    "epoch": 3,
    "contribution": "my-domain.orders",
    "input": {
      "project_id": "<project-uuid>",
      "types": ["my-domain.order:1"]
    }
  }
}
```

4. **监听领域切换**：订阅 `GET /domain-events`（SSE）。连接建立时会立刻收到当前 `epoch`，后续每当管理员激活、切换或卸载领域包都会推送 `domain` 事件；客户端收到后重调 `query.domain.active` 并用新 `epoch` 重新订阅项目事件流。

接口字段完整说明见 [领域包接口](../design/reference/rpc.md#领域包接口)。

接下来进入最后一篇 **[日常测试、排查与发布上线](./testing-and-release.md)**，把开发检查、排错思路和上线验收串成标准流水线。
