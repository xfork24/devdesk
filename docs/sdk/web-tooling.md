# Web 工具链与 UI 契约

DevDesk 的浏览器工作台遵循“**核心拥有外壳，领域拥有内容**”的分离架构：Web Core 提供认证、路由外壳、侧栏布局、请求边界、事件流与共享 React 运行时；领域包只编译自己的 React 组件与样式，运行时通过固定路径导入 Web Core 暴露的共享模块。

本文面向领域前端作者，说明清单声明、契约条款 W1–W11 以及 `@devdesk/domain-sdk` 提供的 Vite、ESLint、TypeScript 与样式守卫工具。完整的运行时组件与 API 列表请参见 [Web SDK 运行时参考](../web/sdk.md) 与 [Web Kit 组件参考](../web/kit.md)。

## 1. `ui` 清单声明

领域包在 `domain.json` 的 `ui` 块中声明客户端贡献文件、样式类前缀及目标平台绑定：

| 字段 | 必填 | 校验与语义 |
|---|---|---|
| `ui.contributions` | 是 | 指向符合 `schemas/domain-contributions.schema.json` 的贡献目录文件（如 `ui/contributions.json`） |
| `ui.style_prefix` | 声明了 `styles` 时必填 | 匹配 `^[a-z][a-z0-9]*-$`（例如 `"eo-"`、`"sd-"`），`devdesk-domain check` 强制检查样式表中所有选择器均携带该前缀 |
| `ui.targets[].renderer` | 是 | 浏览器端固定为 `"web.react"`；同包内 `renderer` 不可重复 |
| `ui.targets[].sdk` | 是 | Web SDK 主版本号（当前 `1`），与 Web Core 不一致时拒绝加载页面但保留领域管理能力 |
| `ui.targets[].kit` | 使用 `@devdesk/web-kit` 时必填 | 形如 `major.minor`（当前 `"0.6"`），需与 Web Core 次版本一致 |
| `ui.targets[].styles` | 否 | 包内 CSS 路径数组，必须匹配 `^ui/web/.*\.css$`（仅 `web.react` 目标可用） |
| `ui.targets[].bindings[]` | 是 | 将 `contribution` 绑定到包内 ES 模块 `entry`（`^ui/`）的具名导出 `export`；`home: true` 标记进入领域时打开的首页，每个目标最多允许一个 `home: true` |

### 真实清单示例

#### 电商出库（`plugins/ecommerce-outbound/domain.json`）

```json
"ui": {
  "contributions": "ui/contributions.json",
  "style_prefix": "eo-",
  "targets": [
    {
      "renderer": "web.react",
      "sdk": 1,
      "kit": "0.6",
      "styles": ["ui/web/outbound.css"],
      "bindings": [
        { "contribution": "ecommerce-outbound.orders", "entry": "ui/web/workbench.mjs", "export": "FulfillmentWorkbench", "home": false },
        { "contribution": "ecommerce-outbound.fulfillment", "entry": "ui/web/workbench.mjs", "export": "FulfillmentWorkbench", "home": true },
        { "contribution": "ecommerce-outbound.settings", "entry": "ui/web/workbench.mjs", "export": "OutboundSettings", "home": false },
        { "contribution": "ecommerce-outbound.workbench", "entry": "ui/web/workbench.mjs", "export": "OutboundWorkbench", "home": false }
      ]
    }
  ]
}
```

#### 软件开发（`plugins/software-development/domain.json`）

```json
"ui": {
  "contributions": "ui/contributions.json",
  "style_prefix": "sd-",
  "targets": [
    {
      "renderer": "web.react",
      "sdk": 1,
      "kit": "0.6",
      "styles": ["ui/web/workbench.css"],
      "bindings": [
        { "contribution": "software-development.branches", "entry": "ui/web/workbench.mjs", "export": "BranchQueue", "home": true },
        { "contribution": "software-development.delivery", "entry": "ui/web/workbench.mjs", "export": "DeliveryWorkbench", "home": false },
        { "contribution": "software-development.engineering-settings", "entry": "ui/web/workbench.mjs", "export": "EngineeringSettings", "home": false }
      ]
    }
  ]
}
```

## 2. Web SDK 契约条目（W1–W11）

| 编号 | 规则 | 约束内容 |
|---|---|---|
| **W1 入口** | 纯组件导出 | 入口为 ES 模块，每个绑定指向的具名导出必须是无必填 props 的 React 组件；模块顶层不得执行副作用代码，仅导出组件 |
| **W2 模块来源** | 三类允许导入 | 仅可导入 `@devdesk/web-sdk`、`@devdesk/web-kit` 与领域包内自有模块；React、ReactDOM 与全部 Hooks 必须从 `@devdesk/web-sdk` 获取；其他纯第三方 npm 依赖可打入领域包 |
| **W3 上下文** | 经 `useDomain()` 访问 | 页面只能通过 `useDomain()` 取得外壳能力（完整 `DomainContext` 字段见下表） |
| **W4 布局与插槽** | `DomainLayout` + 显式插槽 | 页面根组件必须为 `DomainLayout`，经其传入领域侧栏导航；核心功能通过 `DomainStorageSection`、`DomainProjectActions`、`ProjectSelector`、`CoreLinks` 插槽组件渲染，不依赖 DOM 探测 |
| **W5 路由** | 参数所有权分离 | `view` 与 `project_id` 归 Web Core 管理；领域仅能经 `route` 读写自有查询参数，禁止直接操作 `location` 或 `history` |
| **W6 样式** | 前缀与令牌隔离 | 所有类选择器必须携带 `ui.style_prefix`；仅使用文档化的 `--devdesk-*` 设计令牌，不得覆写核心类名 |
| **W7 生命周期** | 切换即卸载重挂 | 切换 `view`、活动 `epoch` 变化或停用领域时，核心通过 `key` 卸载并重新挂载页面；页面负责清理自有计时器与订阅，在途请求自动中止 |
| **W8 失败隔离** | 错误边界限定页面区 | 页面渲染异常仅影响主内容区，不得影响认证、数据集与领域管理操作 |
| **W9 数据一致** | 共享请求与缓存边界 | 领域页面与核心页面共用同一 `request` 边界和查询缓存实例，遵循统一的草稿、版本冲突与刷新规范 |
| **W10 构建独立** | 配置来自 SDK | 领域 UI 在各自 `web/` 目录独立构建，使用 SDK 提供的配置与类型，不依赖仓库根目录 `web/` 的构建脚本 |
| **W11 信任边界** | 同源可信执行 | 领域 UI 与 Web Core 在同一浏览器源与会话权限下执行，安装的领域包视为可信代码 |

### `DomainContext` 成员（`web/src/sdk/context.ts`）

| 成员 | 类型 | 说明 |
|---|---|---|
| `epoch` | `number` | 当前活动领域代次 |
| `contribution` | `string` | 当前挂载的贡献 ID |
| `project` | `{ id: string; select: (id: string) => void }` | 当前选中项目（未选时为空字符串）及切换方法 |
| `route` | `{ params: Readonly<Record<string, string>>; replace: (p) => void; push: (p) => void }` | 领域私有查询参数读写（值传 `null` 删除对应键） |
| `request` | `Request` | 共享 RPC 请求边界（超时、错误封装、缓存与失效） |
| `invoke` | `(handler: string, input: Data) => Promise<unknown>` | 调用本包领域处理器，业务拒绝抛出带 `code` 与 `data` 的 `RpcError` |
| `events` | `(projectId?: string) => EventSource` | 创建绑定当前代次与项目的 SSE 事件流 |
| `streamGeneration?` | `number` | 当外壳续期 Host 会话后递增，页面可据此重建项目 SSE 事件流 |
| `navigate` | `(target: { view: string; project?: string; params?: Record<string, string> }) => void` | 跳转到其他领域贡献或核心页面 |
| `shutdown` | `() => Promise<void>` | 停止已连接的 Host，随后外壳卸载页面并切回连接引导 |

## 3. Vite 构建配置（`sdk/domain/vite.mjs`）

`@devdesk/domain-sdk/vite` 导出 `createDomainConfig({ entry, outDir, basePath = "/assets/", webSdk?, webKit? })`，其核心设计是**完全依赖 Rollup 的 `external` 与 `output.paths` 重写运行时导入路径，不使用 HTML import map**：

1. **外部化共享依赖**：将 `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk`、`@devdesk/web-kit` 以及目标运行时路径均标记为 `external`，并设置 `makeAbsoluteExternalsRelative: false` 与 `preserveEntrySignatures: "strict"`。
2. **输出路径重写（`output.paths`）**：
   - `@devdesk/web-kit`（或已解析的 `kit` 路径）重写为 `/assets/devdesk-kit.mjs`；
   - `react`、`react/jsx-runtime`、`react-dom` 与 `@devdesk/web-sdk` 全部重写为 `/assets/devdesk-ui.mjs`（该模块统一再导出 React 本体、Hooks、`createPortal` 与 JSX 运行时）。
3. **产物命名**：输出主入口 `workbench.mjs` 与相对路径分块 `chunks/[name]-[hash].mjs`，`base: "./"`、`modulePreload: false`、`emptyOutDir: true`，确保不论 Host 从哪个 `/domain-assets/{epoch}/{digest}/` 前缀提供服务，分块都能正确解析。
4. **相对路径匹配插件（可选）**：当传入 `webSdk`/`webKit` 正则时，内置 `web-core-entries` 插件在 `enforce: "pre"` 阶段拦截相对路径导入并转为绝对外部引用。

领域侧典型 `vite.config.ts` 用法：

```ts
import { resolve } from "node:path";
import type { UserConfig } from "vite";

const sdkDir = process.env.DEVDESK_SDK ?? resolve(import.meta.dirname, "../../../sdk/domain");
const { createDomainConfig } = await import(resolve(sdkDir, "vite.mjs"));

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: "../../../target/web/ecommerce-outbound",
}) as UserConfig;
```

## 4. ESLint 边界守卫（`sdk/domain/eslint.mjs`）

`@devdesk/domain-sdk/eslint` 导出异步工厂 `createDomainEslintConfig({ packageDir, entry = "entry.tsx" })`。为保持 SDK 本身零 npm 依赖，函数通过 `createRequire(resolve(packageDir, "package.json"))` 从领域包自身的 `node_modules` 加载 `@eslint/js`、`globals`、`eslint-plugin-react-hooks`、`eslint-plugin-react-refresh`、`typescript-eslint` 与 `eslint-config-prettier`。

默认启用的关键契约守卫规则：

| 规则 | 级别 | 守卫目标 |
|---|---|---|
| `no-restricted-imports`（禁止 `**/web/src/**`、`**/web/dist/**`） | `error` | 强制所有核心访问仅经 `@devdesk/web-sdk` 与 `@devdesk/web-kit`（W2） |
| `no-restricted-globals` & `no-restricted-properties`（禁止全局与 `window.` 上的 `fetch`、`EventSource`、`location`、`history`） | `error` | 强制走 `useDomain()` 的 `request`/`invoke`/`shutdown`、`events`、`route`/`project`/`navigate`（W3/W5） |
| `react-refresh/only-export-components`（对入口文件 `entry` 升级为 `error`，其余文件为 `warn`） | `error`（入口） | 强制入口模块仅导出 React 组件（W1） |
| `@typescript-eslint/no-explicit-any`、`@typescript-eslint/no-unused-vars`、`react-hooks/rules-of-hooks` | `error` | 维持严格类型与 Hooks 正确性 |

## 5. TypeScript 基线（`sdk/domain/tsconfig.web.json`）

`tsconfig.web.json` 固定编译选项：`target: "ES2022"`、`module: "ESNext"`、`moduleResolution: "bundler"`、`jsx: "react-jsx"`、`strict: true`、`noUnusedLocals: true`、`noUnusedParameters: true`、`noEmit: true`、`skipLibCheck: true`。

领域 `web/tsconfig.json` 通过 `extends` 继承该基线，并按使用场景映射类型声明路径：

- **独立发行 SDK（外部仓库）**：
  ```json
  {
    "extends": "../../../sdk/domain/tsconfig.web.json",
    "compilerOptions": {
      "baseUrl": ".",
      "paths": {
        "@devdesk/web-sdk": ["../../../sdk/domain/web/sdk/domain-sdk.d.ts"],
        "@devdesk/web-kit": ["../../../sdk/domain/web/kit/kit-main.d.ts"],
        "react": ["./node_modules/@types/react"],
        "react/*": ["./node_modules/@types/react/*"],
        "react-dom/*": ["./node_modules/@types/react-dom/*"]
      }
    },
    "include": ["entry.tsx", "src"]
  }
  ```
- **仓库内开发（`plugins/<id>/web/tsconfig.json`）**：在 `paths` 数组第二位追加回退路径 `../../../web/src/sdk/domain-sdk.ts`、`../../../web/src/kit/kit-main.ts` 及 `../../../web/node_modules/@types/...`，以便在未生成 `sdk/domain/web/` 时直接对照 Web Core 源码类型检查。

## 6. 设计令牌（`--devdesk-*`）与样式前缀强制检查

Web Core 在 `web/src/core/style.css` 的 `:root` 上定义以下标准 CSS 自定义属性，领域样式表应引用令牌而非硬编码核心色值与间距：

| 类别 | 令牌 | 默认值 |
|---|---|---|
| 文本 | `--devdesk-text` / `--devdesk-text-muted` / `--devdesk-text-faint` | `#263148` / `#5b657a` / `#787d89` |
| 面与边框 | `--devdesk-border` / `--devdesk-border-soft` / `--devdesk-surface` / `--devdesk-surface-sunken` | `#dce1ea` / `#e2e7ef` / `#fff` / `#edf0f5` |
| 强调色 | `--devdesk-accent` / `--devdesk-accent-strong` / `--devdesk-accent-soft` | `#7161c5` / `#6051b1` / `#f0eefc` |
| 语义状态 | `--devdesk-status-success` / `--devdesk-status-warning` / `--devdesk-status-danger` | `#40866c` / `#d79d3d` / `#bb675f` |
| 圆角 | `--devdesk-radius-s` / `-m` / `-l` / `-xl` / `-2xl` | `4px` / `6px` / `8px` / `10px` / `12px` |
| 字号 | `--devdesk-font-xs` / `-s` / `-m` / `-l` | `10px` / `11px` / `12px` / `13px`（根正文字号 `14px`） |
| 间距 | `--devdesk-space-1` 至 `--devdesk-space-9` | `4px`、`5px`、`6px`、`7px`、`8px`、`10px`、`12px`、`16px`、`20px` |

样式前缀强制检查在 `devdesk-domain check` / `build` 中自动执行：当 `ui.targets[].styles` 列出 CSS 文件时，`ui.style_prefix` 必须声明且每条顶层及 `@media`/`@supports`/`@container` 内的选择器都必须匹配 `.${style_prefix}[a-z0-9][a-z0-9-]*`，防止样式污染工作台外壳或其他领域页面。

## 相关文档

- [Web Core 总览](../web/README.md) · [Web 构建与规范](../web/build-and-standards.md)
- [Web SDK 运行时参考](../web/sdk.md)
- [Web Kit 组件参考](../web/kit.md)
- [CLI 与打包参考](cli-and-packaging.md)
- [领域开发者上手指南](../onboard/README.md)
