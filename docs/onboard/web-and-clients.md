# 领域界面与外部客户端

领域服务有三种使用入口，按需要选择：

| 入口 | 适用 | 要写什么 |
|---|---|---|
| 平台服务页 | 操作员在开发 Host 工作台提交、查看和答复 | 不用写，由契约生成 |
| 服务客户端 | 网站后端、CLI、移动端等外部系统 | 调用代码，开发 Host 与集群通用 |
| 自带页面 | 工作台里需要专用的操作界面 | React 页面，随包发布，只在开发 Host 显示 |

## 平台服务页

激活包后，工作台按服务契约生成提交表单、文件上传、进度、待办答复和结果展示。`devdesk-domain service-page <包目录>` 输出页面链接。

默认展示不合适时，在 `service.json` 的 `ui` 里给出提示，例如字段控件和顺序、结果表的列、置信度字段。它只是数据，不含代码，全部选项见[统一服务页面](../design/reference/service-page.md)。

## 服务客户端

[`sdk/service-client`](../../sdk/service-client/index.mjs) 是官方 JavaScript 客户端，可在 Node 24 和浏览器运行，没有第三方依赖。

```js
import { createServiceClient } from "@devdesk/service-client";

const client = createServiceClient({
  baseUrl: "https://services.example.com",
  token: process.env.SERVICE_TOKEN,
  scope: { project_id: "site-a", service: "onboard-demo.receipt", version: 1 },
});

const { request_id } = await client.call("submit", {
  request_key: "order-1001",
  input: { text: "3 号门送货" },
  files: [],
});
for await (const event of client.events(request_id)) console.log(event.type);

const request = await client.call("get", { request_id });
for (const file of request.files) await client.download(request_id, file);
```

| 方法 | 作用 |
|---|---|
| `call(操作, 参数)` | 调用 `service.<操作>`，自动带上 `scope`。常用操作有 `submit`、`get`、`respond`、`cancel` |
| `upload({ name, bytes })` | 分块上传并返回 `file_id`，断线后从已收到的位置继续 |
| `download(request_id, file)` | 下载并核对 SHA-256 |
| `events(request_id)` | 跟踪一个请求，断线按游标续接，请求结束时停止 |
| `feed({ cursor })` | 跟踪该令牌可见的全部事件 |

- 两种环境只差 `baseUrl` 和令牌。开发 Host 的令牌由操作员用 `service.grant` 签发，集群的令牌写在 Control 配置里。一个 Control 提供多个服务时，`baseUrl` 带上 `/services/<别名>`。
- `request_key` 由调用方按业务生成并保存。同一范围内所有服务永久防重。相同输入可重取在线回执，输入不一致或提交回执已清理时返回 `idempotency_conflict`。新业务必须使用新键。
- 查询及带稳定标识的受支持操作遇到 429、503 和网络错误自动重试，默认每项共 4 次。分块按偏移量和摘要重放，确认丢失时可额外查询一次已保存的位置。明确拒绝不重发。未知写操作只发一次，遇到 `result_unknown` 先核对回执。
- 处理完一条事件才保存 SDK 返回的 `cursor`。旧 Host 可能重放未消费完的一页，按请求编号和事件序号去重。集群历史清理后，`feed` 在交付事件前抛出 `resync_required`，首次读取的清理位置见 `error.data.compacted_through`。重新列出请求，用快照的 `feed_cursor` 继续。需要完整历史时另查归档。
- 请求事件流已在终态末尾时直接结束。无进展断流重连受 `retry.attempts` 限制，收到 `stream_interrupted` 后核对快照。
- 令牌只放在服务端。浏览器页面通过自己的后端转发。
- 接收 Webhook 时用同一模块的 `verifyWebhook` 校验签名和时间戳。

请求处于 `waiting_interaction` 时，`request.interaction` 含问题、可选动作和答复 Schema：

```js
const { interaction } = await client.call("get", { request_id });
await client.call("respond", {
  request_id,
  command_id: crypto.randomUUID(),
  interaction_id: interaction.interaction_id,
  revision: interaction.revision,
  action: "overwrite",
  answer: { note: "更正名称" },
});
```

提交时要传 `interaction_mode: "interactive"`，服务才会发起待办。不使用 JavaScript 的系统可以直接调用 JSON-RPC 和 SSE，开发 Host 另有 REST 接口和生成的 OpenAPI，见[服务接入参考](../design/reference/domain-service-api.md)。

### 事务客户端

审批、核对和补偿外部业务操作使用单独的客户端，只连接集群 Control：

```js
import { createTransactionClient } from "@devdesk/service-client/transactions";

const transactions = createTransactionClient({
  baseUrl: "https://control.example.com",
  token: process.env.APPROVER_TOKEN,
});
const reply = await transactions.execute(requestId, body);
```

- `body` 的格式见 [`service-transactions.schema.json`](../../schemas/service-transactions.schema.json)，操作顺序见[业务事务](../runtime/transactions.md)。
- 它从不自动重试。响应丢失时用原来的命令再查询，不要换键重发。
- `baseUrl` 必须是不带路径的源地址。

## 自带页面

工作台把领域页面放进隔离的 iframe，页面通过 Web SDK 访问 Host。以下示例给一个已有的处理器加一个页面。

### 声明

用 `devdesk-domain init onboard-ui --layout v2` 生成带示例处理器 `onboard-ui.ping` 的包，在 `domain.json` 加入：

```json
{
  "exclude": ["web"],
  "ui": {
    "contributions": "ui/contributions.json",
    "style_prefix": "od-",
    "targets": [
      {
        "renderer": "web.react",
        "sdk": 1,
        "styles": ["ui/web/demo.css"],
        "bindings": [
          { "contribution": "onboard-ui.home", "entry": "ui/web/workbench.mjs", "export": "Home", "home": true }
        ]
      }
    ]
  }
}
```

`ui/contributions.json`

```json
[
  {
    "id": "onboard-ui.home",
    "kind": "page",
    "context": "global",
    "title": "示例页面",
    "query": "onboard-ui.ping",
    "fields": [{ "key": "pong", "label": "处理器回执" }]
  }
]
```

`ui/web/demo.css`

```css
.od-main { display: grid; gap: 1rem; }
```

每条样式都要带 `style_prefix`，否则 `check` 失败。

### 页面

`web/entry.tsx`

```tsx
import { useState } from "react";
import { ActionButton, DomainLayout, useDomain } from "@devdesk/web-sdk";

export function Home() {
  const { invoke } = useDomain();
  const [message, setMessage] = useState("");

  async function ping() {
    try {
      setMessage(JSON.stringify(await invoke("onboard-ui.ping", {})));
    } catch (error) {
      setMessage(String(error));
    }
  }

  return (
    <DomainLayout navigation={null}>
      <main className="od-main">
        <ActionButton type="button" onClick={() => void ping()}>
          调用处理器
        </ActionButton>
        {message && <p role="status">{message}</p>}
      </main>
    </DomainLayout>
  );
}
```

`web/vite.config.mjs`

```js
import { resolve } from "node:path";

const { createDomainConfig } = await import(resolve(process.env.DEVDESK_SDK, "vite.mjs"));

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: resolve(import.meta.dirname, "dist"),
});
```

`web/eslint.config.js`

```js
import { resolve } from "node:path";

const { createDomainEslintConfig } = await import(resolve(process.env.DEVDESK_SDK, "eslint.mjs"));

export default await createDomainEslintConfig({ packageDir: import.meta.dirname });
```

`web/tsconfig.json`，路径按 SDK 的实际位置填写：

```json
{
  "extends": "../../sdk/domain/tsconfig.web.json",
  "compilerOptions": {
    "paths": {
      "@devdesk/web-sdk": ["../../sdk/domain/web/sdk/domain-sdk.d.ts"],
      "@devdesk/web-kit": ["../../sdk/domain/web/kit/kit-main.d.ts"],
      "react": ["./node_modules/@types/react"],
      "react/*": ["./node_modules/@types/react/*"],
      "react-dom/*": ["./node_modules/@types/react-dom/*"]
    },
    "typeRoots": ["./node_modules/@types"]
  },
  "include": ["entry.tsx"]
}
```

### 检查与构建

```bash
cd onboard-ui/web
npm init -y && npm pkg set type=module
npm install 'react@^19' 'react-dom@^19'
npm install -D 'vite@^7' 'typescript@~5.9' '@types/react@^19' '@types/react-dom@^19' \
  'eslint@^10' '@eslint/js@^10' 'globals@^17' 'typescript-eslint@^8' \
  'eslint-plugin-react-hooks@^7' 'eslint-plugin-react-refresh@^0.5' 'eslint-config-prettier@^10'
npx eslint . --max-warnings 0
npx tsc --noEmit -p tsconfig.json
npx vite build
cd ..

devdesk-domain check . --asset web/dist:ui/web
devdesk-domain build . --asset web/dist:ui/web
```

Vite 每次构建都会清空输出目录，所以输出到 `web/dist`，再用 `--asset` 合并进包内的 `ui/web/`。手写样式留在源码的 `ui/web/`。

### 访问平台

`useDomain()` 是页面访问 Host 的唯一通道。`fetch`、`EventSource`、`location` 和 `history` 被 ESLint 规则禁止。

| 成员 | 用途 |
|---|---|
| `invoke(handler, input)` | 调用本包处理器 |
| `request(method, params, options)` | 调用平台 RPC，方法须列在 `requires.rpc` |
| `project` | 当前项目的 `id` 与切换函数 `select`，不含完整项目记录 |
| `route`、`navigate` | 读写页面参数，跳转到其他页面 |
| `events(projectId)` | 项目事件流。把 `streamGeneration` 放进 `useEffect` 依赖，重连后重建订阅 |
| `epoch` | 当前领域代次，写入和项目查询时传入 |

- 处理器声明了 `core: "domain.entities"` 时必须带项目，改用 `request("query.domain.invoke", { epoch, project_id: project.id, handler, input })`。
- 写入时传读到的 `expected_revision`（新建传 0）和新生成的 `command_id`，避免覆盖他人的修改。
- 角色讨论、流程与规范、角色与代理、基础组件和历史记录由工作台统一提供，页面不用重复实现。

完整成员见 [Web SDK](../web/sdk.md)，契约条款和构建配置见 [Web 工具链](../sdk/web-tooling.md)。

### 使用 Web Kit

[Web Kit](../web/kit.md) 提供讨论、配置、材料复核和设置等组件。使用时在目标中加 `"kit": "0.6"`，并注意：

1. 先用 `request("query.ui_bootstrap", { project_id, limit: 1 })` 取得完整项目记录 `active_project` 和 `runtime_installations`，传给组件。`useDomain().project` 只有编号，不能直接传。
2. 最外层包 `<ConfigurationScope.Provider value={{ request, projectId, storageNamespace }}>`。

装配示例见[最小工作台](../../tests/fixtures/intake/list.mjs)和 [`DomainWorkspace`](../../web/src/kit/DomainWorkspace.tsx)。

## 读取工作台数据

客户端要展示开发 Host 上的对象或流程时，在 `ui/contributions.json` 用 `"projection": true` 声明，`query` 写平台查询方法，如 `query.domain.entities` 或 `query.domain.workflow`。客户端的步骤：

1. `POST /session` 提交连接密钥，保存返回的 Cookie。
2. 调用 `query.domain.active` 取得 `epoch` 和贡献列表。
3. 调用 `query.domain.contribution`，参数为 `epoch`、`contribution` 和 `input`。
4. 订阅 `GET /domain-events`。收到新的代次后回到第 2 步。

接口字段见 [RPC 参考](../design/reference/rpc.md)。只提交业务请求的外部系统使用服务客户端，不需要这组接口。
