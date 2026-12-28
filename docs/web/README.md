# Web 前端架构总览（`web/`）

`web/` 构建两个浏览器入口和两个共享前端库：

| 产物 | 说明 |
| --- | --- |
| `index.html` | 工作台，连接开发 Host。领域、配置、工作流和讨论都在这里 |
| `cluster.html` | [集群管理页](core-workbench.md#集群管理页)，连接集群 Control，审批、处置和查看单个领域服务的调用 |
| `/assets/devdesk-ui.mjs`、`/assets/devdesk-kit.mjs` | Web SDK 与 Web Kit，供领域页面在运行时共用 |

自带 L3 领域页面可在 `plugins/*/web/` 独立构建，也可由包脚本生成。外部 L3 独立发布。平台层级 L0/L1/L2/L3 的职责见[领域平台架构](../design/domain-platform.md#四层职责与源码)。

自带和外部 L3 都通过同一 L2 业务契约提交、查询和恢复，见[领域服务设计](../design/domain-services.md)。

## 三层目录与单向依赖

```mermaid
flowchart TD
  Core["web/src/core/<br/>工作台外壳、认证启动、SSE、动态装载、领域管理"]
  Kit["web/src/kit/<br/>@devdesk/web-kit (/assets/devdesk-kit.mjs)<br/>配置、流程、讨论、设置与阅读"]
  SDK["web/src/sdk/<br/>@devdesk/web-sdk (/assets/devdesk-ui.mjs)<br/>React 出口、DomainContext、请求边界与缓存"]
  Domain["L3 自带领域页面<br/>plugins/*/web"]

  Core --> Kit
  Core --> SDK
  Kit --> SDK
  Domain -. "Rollup external + output.paths" .-> SDK
  Domain -. "Rollup external + output.paths" .-> Kit
```

依赖只能向下。SDK 不得导入 Kit 与 Core、Kit 不得导入 Core，由 `web/eslint.config.js` 的 `no-restricted-imports` 检查。三者都不得导入 `plugins/`，由 `scripts/check/check-web-boundaries.mjs` 和 Vite 构建守卫检查。

| 源码目录 | 产物入口 | 允许依赖 | 禁止依赖 |
| --- | --- | --- | --- |
| `web/src/sdk/` | `assets/devdesk-ui.mjs` | SDK 与第三方运行时 | `kit/`、`core/`、`plugins/` |
| `web/src/kit/` | `assets/devdesk-kit.mjs` | Kit、SDK 与第三方运行时 | `core/`、`plugins/` |
| `web/src/core/` | `index.html`、`cluster.html` 与沙箱入口 | Core、Kit、SDK | `plugins/` |

## 隔离页面与共享模块

领域页面默认在隔离 iframe 内运行。在各自的页面上下文内，领域组件与 Web Kit 使用同一份 React 和 SDK 构建产物。iframe 经 `MessageChannel` 取得领域上下文、授权 RPC 和项目事件。受信任签名的包可请求 `isolation: "inline"`，此时页面和外壳共享 React 树与请求缓存。

页面声明中的 `sdk` 是协议代号，当前为 1。`kit` 是依赖的最低主、次版本。例如声明 `"0.6"` 要求 Web Kit 主版本为 0，次版本至少为 6。旧包未声明时保留加载路径。开发者应以实际依赖的导出确定最低版本，同时用部署机器上的 Web Core 验证。旧版加载器可能只检查主版本，应先更新 Web Core 再升级依赖新组件的领域包。

宿主先检查声明，再加载模块。缺少静态共享导出时，浏览器在执行模块前拒绝链接并给出缺项。动态访问组件的包仍需自行检查导出。未签名、签名不受信任或启动时设置 `DEVDESK_FORCE_DOMAIN_IFRAME=1` 时，Host 将请求内联的包改为隔离方式。只对可与工作台共享页面权限的签名来源授信。项目、制品摘要、装载代次或贡献入口改变时，页面重新建立加载边界，旧错误可以随升级恢复。

1. Web Core 固定路径导出：`web/vite.core.config.ts` 将 `src/sdk/domain-sdk.ts` 与 `src/kit/kit-main.ts` 以 `preserveEntrySignatures: "exports-only"` 分别构建为固定文件名 `/assets/devdesk-ui.mjs` 与 `/assets/devdesk-kit.mjs`。其中 `domain-sdk.ts` 显式重新导出 `react`、`react-dom`（`createPortal`）与 `react/jsx-runtime`（`jsx`/`jsxs`）。
2. 领域构建期路径重写：领域插件通过 `sdk/domain/vite.mjs` 的 `createDomainConfig` 构建。Rollup 将 `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk` 与 `@devdesk/web-kit` 标记为 `external`（`makeAbsoluteExternalsRelative: false`），并通过 `output.paths` 在打包输出阶段重写为绝对模块路径：
   - `@devdesk/web-kit` → `/assets/devdesk-kit.mjs`
   - `react`、`react/jsx-runtime`、`react-dom`、`@devdesk/web-sdk` → `/assets/devdesk-ui.mjs`
3. 运行时按隔离模式解析：同源内联直接使用固定的 `/assets/` 模块 URL。隔离 iframe 的引导文档提供自己的 import map，把这些 URL 映射到受令牌保护的 `/sandbox-assets/`，主外壳入口继续使用静态模块路径。

## 阅读导航

| 文档 | 内容摘要 |
| --- | --- |
| [Web Core 工作台外壳](core-workbench.md) | `web/src/core/` 启动认证、数据集初始化、Host 重启检测、SSE、URL 路由、动态领域装载、领域管理，以及集群管理页 |
| [Web SDK 参考（`@devdesk/web-sdk`）](sdk.md) | `web/src/sdk/` 全部公开导出、`DomainContext`、布局插槽、`ActionFeedback`、统一请求边界、`QueryCache` 与运行态事件订阅 |
| [Web Kit 组件参考（`@devdesk/web-kit`）](kit.md) | `web/src/kit/` 的主要模块（公开导出见 `kit-main.ts`），覆盖配置管理、工作流编排/执行、角色讨论与经验、设置/运行环境/权限与阅读器 |
| [构建、规范、样式与测试](build-and-standards.md) | Vite/TypeScript 构建、边界守卫、ESLint/Prettier 规范、状态/异步/草稿约定、`--devdesk-*` CSS Design Tokens 与 Playwright E2E |

## 常用 npm 脚本

以下命令均在仓库根目录通过 `npm --prefix web run <script>` 执行：

```bash
# 类型检查并构建工作台与集群管理页（输出到 web/dist/core/）
npm --prefix web run build:core        # 等价于 npm --prefix web run build

# 全量 ESLint 静态检查（零警告门禁 --max-warnings 0，覆盖 web/ 与 tests/browser/）
npm --prefix web run lint

# Prettier 格式检查（覆盖 web/、plugins/software-development/web 与 tests/browser/）
npm --prefix web run format:check

# TypeScript 类型检查（覆盖 web/src 与 tests/browser）
npm --prefix web run typecheck

# 运行 Playwright 浏览器端到端测试（启动真实 devdesk-host 与正式构建产物）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e
```

相关文档：[Web 构建工具链](../sdk/web-tooling.md) · [Web 与客户端上手](../onboard/web-and-clients.md) · [Host HTTP 与安全边界](../crates/devdesk-host/http-and-security.md) · [内置领域插件总览](../plugins/README.md)
