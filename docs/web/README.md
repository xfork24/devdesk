# Web 前端架构总览（`web/`）

`web/` 目录（包名 `devdesk-web`，当前版本 `0.6.0`）是 DevDesk 的官方浏览器端工作台内核与共享前端库，面向 React 19、Vite 7、TypeScript ~5.9、ESLint 10 与 Playwright 构建。整个 `web/src/` 包含 **81 个源文件（约 27.7k 行）**，严格按三层架构划分，不包含任何特定业务领域（如软件开发或电商出库）的页面代码。

---

## 三层目录与单向依赖 DAG

```mermaid
flowchart TD
  Core["web/src/core/ (7 文件)<br/>工作台外壳、认证启动、SSE、动态装载、领域管理"]
  Kit["web/src/kit/ (56 文件)<br/>@devdesk/web-kit (/assets/devdesk-kit.mjs)<br/>内核概念通用 UI：配置/流程/讨论/设置/阅读"]
  SDK["web/src/sdk/ (18 文件)<br/>@devdesk/web-sdk (/assets/devdesk-ui.mjs)<br/>React 共享出口、DomainContext、请求边界与缓存、插槽"]
  Domain["领域插件 Web 包<br/>plugins/*/web -> /domain-assets/{epoch}/{digest}/ui/web/workbench.mjs"]

  Core --> Kit
  Core --> SDK
  Kit --> SDK
  Domain -. "Rollup external + output.paths" .-> SDK
  Domain -. "Rollup external + output.paths" .-> Kit
```

三层单向依赖由 `web/eslint.config.js` 的 `no-restricted-imports` 规则作为**编译级错误（error）**强制执行，零反向导入：

| 层级 | 目录 | 文件数 | 产物入口 | 允许依赖 | 禁止依赖 |
| --- | --- | --- | --- | --- | --- |
| **SDK** | `web/src/sdk/` | 18 | `assets/devdesk-ui.mjs` | 自身 + 第三方运行时（`react`、`react-dom`、`lucide-react`） | `kit/`、`core/`、`plugins/` |
| **Kit** | `web/src/kit/` | 56 | `assets/devdesk-kit.mjs` | 自身 + `sdk/` + 第三方运行时 | `core/`、`plugins/` |
| **Core** | `web/src/core/` | 7 | `index.html` + `assets/app-[hash].js` | 自身 + `kit/` + `sdk/` | `plugins/` |

---

## 单例 React 共享架构（无 `<script type="importmap">`）

领域插件的 Web 页面在运行期由 Web Core 通过原生 `import()` 从 `/domain-assets/{epoch}/{digest}/ui/web/workbench.mjs` 动态加载。为确保核心外壳、Kit 与领域页面共享**同一个 React 运行时实例、同一个 `DomainProvider` Context、以及同一个查询缓存与请求边界**：

1. **Web Core 固定路径导出**：`web/vite.core.config.ts` 将 `src/sdk/domain-sdk.ts` 与 `src/kit/kit-main.ts` 以 `preserveEntrySignatures: "exports-only"` 分别构建为固定文件名 `/assets/devdesk-ui.mjs` 与 `/assets/devdesk-kit.mjs`。其中 `domain-sdk.ts` 显式重新导出 `react`、`react-dom`（`createPortal`）与 `react/jsx-runtime`（`jsx`/`jsxs`）。
2. **领域构建期路径重写**：领域插件通过 `sdk/domain/vite.mjs` 的 `createDomainConfig` 构建。Rollup 将 `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk` 与 `@devdesk/web-kit` 标记为 `external`（`makeAbsoluteExternalsRelative: false`），并通过 **`output.paths`** 在打包输出阶段直接重写为绝对模块路径：
   - `@devdesk/web-kit` → `/assets/devdesk-kit.mjs`
   - `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk` → `/assets/devdesk-ui.mjs`
3. **不依赖 HTML Import Map**：`web/src/core/index.html` **没有** `<script type="importmap">`。所有共享依赖完全在领域插件构建期通过 Rollup `output.paths` 静态改写为可由浏览器直接解析的同源 ES Module URL，避免运行时映射表兼容性问题与二级加载延迟。

---

## 阅读导航

| 文档 | 内容摘要 |
| --- | --- |
| [Web Core 工作台外壳](core-workbench.md) | `web/src/core/` 启动认证、数据集初始化、Host 重启检测、`/domain-events` SSE、URL 路由、动态领域装载、空领域冒烟与领域管理 |
| [Web SDK 参考（`@devdesk/web-sdk`）](sdk.md) | `web/src/sdk/` 全部公开导出、`DomainContext`、布局插槽、`ActionFeedback`、统一请求边界、`QueryCache` 与运行态事件订阅 |
| [Web Kit 组件参考（`@devdesk/web-kit`）](kit.md) | `web/src/kit/` 47 个公开模块与 8 个内部模块，覆盖配置管理、工作流编排/执行、角色讨论与经验、设置/运行环境/权限与阅读器 |
| [构建、规范、样式与测试](build-and-standards.md) | Vite/TypeScript 构建、边界守卫、ESLint/Prettier 规范、状态/异步/草稿约定、`--devdesk-*` CSS Design Tokens 与 Playwright E2E |

---

## 常用 npm 脚本

以下命令均在仓库根目录通过 `npm --prefix web run <script>` 执行：

```bash
# 类型检查并构建正式 Web Core 静态产物（输出到 web/dist/core/）
npm --prefix web run build:core        # 等价于 npm --prefix web run build

# 全量 ESLint 静态检查（零警告门禁 --max-warnings 0，覆盖 web/ 与 tests/browser/）
npm --prefix web run lint

# Prettier 格式检查（覆盖 web/、两套内置插件 web/ 与 tests/browser/）
npm --prefix web run format:check

# TypeScript 类型检查（覆盖 web/src 与 tests/browser）
npm --prefix web run typecheck

# 运行 Playwright 浏览器端到端测试（启动真实 devdesk-host 与正式构建产物）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e
```

相关文档：[Web 构建工具链](../sdk/web-tooling.md) · [Web 与客户端上手](../onboard/web-and-clients.md) · [Host HTTP 与安全边界](../crates/devdesk-host/http-and-security.md) · [内置领域插件总览](../plugins/README.md)
