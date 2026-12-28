# Web 工具链与 UI 契约

本页面向编写领域页面的前端作者，说明 `ui` 清单声明、页面契约 W1–W11，以及 `@devdesk/domain-sdk` 提供的 Vite、ESLint、TypeScript 配置和样式检查。

标准服务包不需要前端：公开服务由平台服务页承接，包里没有 `ui` 也能使用。只有需要定制工作台时才读这一页。最小示例见[领域界面与外部客户端](../onboard/web-and-clients.md)，组件与 API 见 [Web SDK](../web/sdk.md) 和 [Web Kit](../web/kit.md)。

分工：Web Core 提供认证、路由外壳、侧栏、请求边界、事件流和共享 React 运行时。领域包只编译自己的组件与样式，通过固定路径导入共享模块。

## 1. `ui` 清单声明

领域包在 `domain.json` 的 `ui` 块中声明客户端贡献文件、样式类前缀及目标平台绑定：

| 字段 | 必填 | 校验与语义 |
|---|---|---|
| `ui.contributions` | 是 | 指向符合 `schemas/domain-contributions.schema.json` 的贡献目录文件（如 `ui/contributions.json`） |
| `ui.style_prefix` | 声明了 `styles` 时必填 | 匹配 `^[a-z][a-z0-9]*-$`（例如 `"example-"`、`"sd-"`），`devdesk-domain check` 检查样式表中的选择器都带该前缀 |
| `ui.targets[].renderer` | 是 | 浏览器端固定为 `"web.react"`；同包内 `renderer` 不可重复 |
| `ui.targets[].sdk` | 是 | Web SDK 主版本号（当前 `1`），与 Web Core 不一致时拒绝加载页面但保留领域管理能力 |
| `ui.targets[].kit` | 使用 `@devdesk/web-kit` 时必填 | 形如 `major.minor`（当前 `"0.6"`），与 Web Core 套件主版本一致即可，小版本更新不阻止加载 |
| `ui.targets[].styles` | 否 | 包内 CSS 路径数组，必须匹配 `^ui/web/.*\.css$`（仅 `web.react` 目标可用） |
| `ui.targets[].bindings[]` | 是 | 将 `contribution` 绑定到包内 ES 模块 `entry`（`^ui/`）的具名导出 `export`；`home: true` 标记进入领域时打开的首页，每个目标最多允许一个 `home: true` |

[来件登记测试包](../../tests/fixtures/intake/build.py)用 `--ui` 增加一个浏览器贡献，省略该参数时构建纯后台服务：

```json
{
  "ui": {
    "contributions": "ui/contributions.json",
    "targets": [{
      "renderer": "web.react",
      "sdk": 1,
      "isolation": "iframe",
      "bindings": [{"contribution": "intake-register.letters", "entry": "ui/web/list.mjs", "export": "Letters", "home": true}]
    }]
  }
}
```

带样式前缀、Kit 和多个绑定的完整例子见 [`plugins/software-development/domain.json`](../../plugins/software-development/domain.json)。

## 2. Web SDK 契约条目（W1–W11）

| 编号 | 规则 | 约束内容 |
|---|---|---|
| W1 入口 | 纯组件导出 | 入口为 ES 模块，每个绑定指向的具名导出必须是无必填 props 的 React 组件；模块顶层不执行副作用代码 |
| W2 模块来源 | 三类允许导入 | 仅可导入 `@devdesk/web-sdk`、`@devdesk/web-kit` 与领域包内自有模块；React、ReactDOM 与全部 Hooks 必须从 `@devdesk/web-sdk` 获取；其他纯第三方 npm 依赖可打入领域包 |
| W3 上下文 | 经 `useDomain()` 访问 | 页面只能通过 `useDomain()` 取得外壳能力，字段见下表 |
| W4 布局与插槽 | `DomainLayout` + 显式插槽 | 页面根组件必须为 `DomainLayout`，经其传入领域侧栏导航；核心功能通过 `DomainStorageSection`、`DomainProjectActions`、`ProjectSelector`、`CoreLinks` 插槽组件渲染，不依赖 DOM 探测 |
| W5 路由 | 参数所有权分离 | `view` 与 `project_id` 归 Web Core 管理；领域仅能经 `route` 读写自有查询参数，禁止直接操作 `location` 或 `history` |
| W6 样式 | 前缀与令牌隔离 | 所有类选择器必须携带 `ui.style_prefix`；仅使用文档化的 `--devdesk-*` 设计令牌，不得覆写核心类名 |
| W7 生命周期 | 切换即卸载重挂 | 切换 `view`、活动 `epoch` 变化或停用领域时，核心通过 `key` 卸载并重新挂载页面；页面负责清理自有计时器与订阅，在途请求自动中止 |
| W8 失败隔离 | 错误边界限定页面区 | 页面渲染异常仅影响主内容区，不得影响认证、数据集与领域管理操作 |
| W9 数据一致 | 统一接口与作用域 | 页面通过统一的 `request` 接口访问 Host，遵循版本冲突与缓存失效规则；隔离 iframe 与主工作台各自维护独立查询缓存，经消息桥通信 |
| W10 构建独立 | 配置来自 SDK | 领域 UI 在各自 `web/` 目录独立构建，使用 SDK 提供的配置与类型，不依赖仓库根目录 `web/` 的构建脚本 |
| W11 信任边界 | 默认隔离 iframe | 领域页面默认运行在沙箱 iframe 中，通过消息桥调用受限能力，由 Host 校验 `requires.rpc`、领域代次与项目归属；仅受信任签名的包可申请内联模式（`isolation: "inline"`） |

### `DomainContext` 成员（`web/src/sdk/context.ts`）

以下为常用核心成员；其余扩展字段（`isolated?`、`canRequest?`、`intakeServices?`、`sidebar?`、`receivers?`、`openReceiver?`、`authorizeDelegation?`）详见 [Web SDK 参考](../web/sdk.md)。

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
| `shutdown` | `() => Promise<void>` | 停止已连接的 Host 需要可信宿主会话。隔离页面调用会收到 `permission_denied` |

## 3. Vite 构建配置（`sdk/domain/vite.mjs`）

`@devdesk/domain-sdk/vite` 导出 `createDomainConfig({ entry, outDir, basePath = "/assets/", webSdk?, webKit? })`。构建时 Rollup 将共享依赖改写为稳定 URL。默认隔离模式下，Host 的 iframe 引导文档用 import map 将这些 URL 映射到授权资产路由。

1. 共享依赖外部化：将 `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk`、`@devdesk/web-kit` 以及目标运行时路径均标记为 `external`，并设置 `makeAbsoluteExternalsRelative: false` 与 `preserveEntrySignatures: "strict"`。
2. 输出路径重写（`output.paths`）：
   - `@devdesk/web-kit`（或已解析的 `kit` 路径）重写为 `/assets/devdesk-kit.mjs`；
   - `react`、`react/jsx-runtime`、`react-dom` 与 `@devdesk/web-sdk` 全部重写为 `/assets/devdesk-ui.mjs`（该模块统一再导出 React 本体、Hooks、`createPortal` 与 JSX 运行时）。
3. 产物命名：主入口为 `workbench.mjs`，分块为相对路径 `chunks/[name]-[hash].mjs`。同源领域资源和沙箱资产路由都可解析这些相对路径。
4. 相对路径匹配插件（可选）：传入 `webSdk`/`webKit` 正则时，内置 `web-core-entries` 插件在 `enforce: "pre"` 阶段拦截相对路径导入并转为绝对外部引用。

领域侧典型 `vite.config.ts` 用法：

```ts
import { resolve } from "node:path";
import type { UserConfig } from "vite";

const sdkDir = process.env.DEVDESK_SDK ?? resolve(import.meta.dirname, "../../../sdk/domain");
const { createDomainConfig } = await import(resolve(sdkDir, "vite.mjs"));

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: "../../../target/web/my-domain",
}) as UserConfig;
```

## 4. ESLint 配置（`sdk/domain/eslint.mjs`）

`@devdesk/domain-sdk/eslint` 导出异步工厂 `createDomainEslintConfig({ packageDir, entry = "entry.tsx" })`。SDK 本身没有 npm 依赖，函数通过 `createRequire(resolve(packageDir, "package.json"))` 从领域包自身的 `node_modules` 加载 `@eslint/js`、`globals`、`eslint-plugin-react-hooks`、`eslint-plugin-react-refresh`、`typescript-eslint` 与 `eslint-config-prettier`。

默认启用的规则：

| 规则 | 级别 | 目的 |
|---|---|---|
| `no-restricted-imports`（禁止 `**/web/src/**`、`**/web/dist/**`） | `error` | 只经 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 访问核心（W2） |
| `no-restricted-globals` & `no-restricted-properties`（禁止全局与 `window.` 上的 `fetch`、`EventSource`、`location`、`history`） | `error` | 只用 `useDomain()` 的 `request`/`invoke`/`shutdown`、`events`、`route`/`project`/`navigate`（W3/W5） |
| `react-refresh/only-export-components`（对入口文件 `entry` 升级为 `error`，其余文件为 `warn`） | `error`（入口） | 入口模块只导出 React 组件（W1） |
| `@typescript-eslint/no-explicit-any`、`@typescript-eslint/no-unused-vars`、`react-hooks/rules-of-hooks` | `error` | 类型严格、Hooks 用法正确 |

## 5. TypeScript 基线（`sdk/domain/tsconfig.web.json`）

`tsconfig.web.json` 固定编译选项：`target: "ES2022"`、`module: "ESNext"`、`moduleResolution: "bundler"`、`jsx: "react-jsx"`、`strict: true`、`noUnusedLocals: true`、`noUnusedParameters: true`、`noEmit: true`、`skipLibCheck: true`。

领域 `web/tsconfig.json` 通过 `extends` 继承该基线，并按使用场景映射类型声明路径：

- 外部仓库使用发行版 SDK：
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
- 仓库内开发（`plugins/<id>/web/tsconfig.json`）：在 `paths` 数组第二位追加回退路径 `../../../web/src/sdk/domain-sdk.ts`、`../../../web/src/kit/kit-main.ts` 及 `../../../web/node_modules/@types/...`，这样没有生成 `sdk/domain/web/` 时也能对照 Web Core 源码做类型检查。

## 6. 设计令牌（`--devdesk-*`）与样式前缀

Web Core 在 `web/src/core/style.css` 的 `:root` 上定义以下 CSS 自定义属性，领域样式表引用令牌，不要硬编码核心的色值与间距：

| 类别 | 令牌 | 默认值 |
|---|---|---|
| 文本 | `--devdesk-text` / `--devdesk-text-muted` / `--devdesk-text-faint` | `#263148` / `#5b657a` / `#787d89` |
| 面与边框 | `--devdesk-border` / `--devdesk-border-soft` / `--devdesk-surface` / `--devdesk-surface-sunken` | `#dce1ea` / `#e2e7ef` / `#fff` / `#edf0f5` |
| 强调色 | `--devdesk-accent` / `--devdesk-accent-strong` / `--devdesk-accent-soft` | `#7161c5` / `#6051b1` / `#f0eefc` |
| 语义状态 | `--devdesk-status-success` / `--devdesk-status-warning` / `--devdesk-status-danger` | `#40866c` / `#d79d3d` / `#bb675f` |
| 圆角 | `--devdesk-radius-s` / `-m` / `-l` / `-xl` / `-2xl` | `4px` / `6px` / `8px` / `10px` / `12px` |
| 字号 | `--devdesk-font-xs` / `-s` / `-m` / `-l` | `10px` / `11px` / `12px` / `13px`（根正文字号 `14px`） |
| 间距 | `--devdesk-space-1` 至 `--devdesk-space-9` | `4px`、`5px`、`6px`、`7px`、`8px`、`10px`、`12px`、`16px`、`20px` |

`devdesk-domain check` 和 `build` 会检查样式前缀：当 `ui.targets[].styles` 列出 CSS 文件时，`ui.style_prefix` 必须声明且每条顶层及 `@media`/`@supports`/`@container` 内的选择器都必须匹配 `.${style_prefix}[a-z0-9][a-z0-9-]*`。

## 相关文档

- [Web Core 总览](../web/README.md) · [Web 构建与规范](../web/build-and-standards.md)
- [Web SDK 运行时参考](../web/sdk.md)
- [Web Kit 组件参考](../web/kit.md)
- [CLI 与打包参考](cli-and-packaging.md)
- [领域开发者上手指南](../onboard/README.md)
