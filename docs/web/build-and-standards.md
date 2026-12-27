# Web 构建、规范、样式与测试

本页说明 Web Core、SDK/Kit 与领域插件 Web 工程的构建、边界与风格检查、编码约定、`--devdesk-*` 设计令牌和 Playwright 测试。

## 构建与发布打包

### Vite 与 TypeScript 配置

1. `web/vite.core.config.ts`（Web Core 生产构建）：
   - 以 `root: "src/core"` 构建输出到 `web/dist/core/`，多入口配置包含：
     - `app`: `src/core/index.html` → `index.html` + `assets/app-[hash].js`
     - `cluster`: `src/core/cluster.html` → `cluster.html` + `assets/cluster-[hash].js`
     - `devdesk-ui`: `src/sdk/domain-sdk.ts` → 固定路径 `assets/devdesk-ui.mjs`
     - `devdesk-kit`: `src/kit/kit-main.ts` → 固定路径 `assets/devdesk-kit.mjs`
     - `domain-sandbox`: `src/core/sandbox-entry.tsx` → 固定路径 `assets/domain-sandbox.mjs`
   - 插件 `domain-sandbox-assets` 从 SDK、Kit 和沙箱入口出发，把隔离页面可用的共享资产列入 `sandbox-assets.json`。集群入口不在其中
   - 插件 `core-workbench-imports` 遍历全部输出 Chunk 的模块清单，发现 `../plugins/` 下的源码或已迁出的领域模块（`src/core/App.tsx`、`src/kit/FeatureBranchQueue.tsx`、`src/kit/RepositorySettings.tsx`）就中止构建。
2. 三份 TypeScript 配置：
   - `web/tsconfig.json`：全量严格类型检查（`ES2022`、`moduleResolution: "bundler"`、`strict: true`、`noUnusedLocals`、`noUnusedParameters`、`noEmit: true`）。
   - `web/tsconfig.core.json`：继承基础配置，入口为 `src/core/core-main.tsx` 与 `src/core/cluster-main.tsx`，由 `npm --prefix web run build:core` 在打包前执行。
   - `web/tsconfig.sdk.json`：仅针对 `src/sdk/domain-sdk.ts` 与 `src/kit/kit-main.ts` 开启 `declaration: true` 与 `emitDeclarationOnly: true`，向 `dist/core/sdk`（或发布 SDK 包的 `web/`）输出类型声明文件。

### 发布打包命令（`scripts/release/package.sh`）

```bash
# 打包正式 Web Core 静态站点与 SDK 类型/Schema（输出 dist/devdesk-core-web-<版本>.tar.gz）
./scripts/release/package.sh web

# 打包独立领域开发 SDK（含 CLI、Worker 引导、Vite/ESLint 配置、.d.ts、Schemas、kernel/core 与 engineering 目录）
./scripts/release/package.sh sdk
```

## 边界守卫与静态风格门禁

1. ESLint（`web/eslint.config.js`）：
   - 继承 `@eslint/js` recommended、`typescript-eslint` recommended、`eslint-plugin-react-hooks`（`rules-of-hooks: error`、`exhaustive-deps: warn`）、`eslint-plugin-react-refresh`（`only-export-components: warn`）与 `eslint-config-prettier`。
   - `npm --prefix web run lint` 携带 `--max-warnings 0`，警告也会失败。
   - 禁止 `any`（`@typescript-eslint/no-explicit-any`）。唯一例外是 `web/src/sdk/rpc-types.ts` 中的 `Row` 别名（仅用于承载内核 RPC JSON 结构；`tests/browser/**/*.ts` 辅助夹具除外）。
   - 限制导入：`web/src/sdk/**` 禁止导入 `**/kit/**` 与 `**/core/**`；`web/src/kit/**` 禁止导入 `**/core/**`。对 `plugins/` 的限制由第 3 项检查。
   - 禁止逗号表达式（`no-sequences: error`）；允许空 `catch {}` 用于显式忽略可预期的后台读失败。
2. 领域插件 ESLint（`sdk/domain/eslint.mjs`）：
   - 领域工程使用 `createDomainEslintConfig`：禁止导入 `**/web/src/**` 与 `**/web/dist/**`；全局与 `window.*` 都禁止直接调用 `fetch`、`EventSource`、`location`、`history`，改用 `useDomain()`；对入口文件 `entry.tsx` 将 `react-refresh/only-export-components` 提升为 `error`（确保每个导出都是 React 组件）。
3. 导入边界检查（`scripts/check/check-web-boundaries.mjs`）：
   - 使用 TypeScript 编译器 `preProcessFile` 扫描所有静态 `import`、重导出、`require` 与动态 `import()`，核对四条硬边界：
     - `core-to-domain`：`web/src` 不得引用 `plugins/`
     - `domain-to-core`：`plugins/*` 不得引用 `web/src` 或 `web/dist`
     - `L2-to-L3`：`plugins/*/runtime` 不得引用领域包的 `web/`、`ui/` 或 `web.mjs`
     - `L3-to-L2`：`plugins/*` 的 `web/`、`ui/` 和 `web.mjs` 不得引用 `runtime/`
   - 历史豁免清单保存在 `scripts/check/web-boundaries.json`，当前四项均为空，任何新增越界导入都会使检查失败。
   - `web/src/core/`、`kit/` 和 `sdk/` 禁止工程专用词汇及工程 RPC 名称。与特定领域相关的 Markdown 转换由领域插件传入 `remarkPlugins`。
4. 全仓库风格检查（`./scripts/check/check-style.sh`）：
   - 依次执行 `cargo fmt --check`、Web Core 与 `plugins/software-development/web` 的 `lint` 与 `typecheck`、Prettier `format:check`、`npm --prefix web run build` 以及 `cargo clippy --workspace --all-targets --locked -- -D warnings`。

## Web 编码与交互行为规范

### 模块与类型
- 组件文件采用 `PascalCase`，工具/状态/样式辅助模块采用 `kebab-case`。
- 组件优先具名导出；组件文件仅导出组件，状态 store、hooks、路由与规范化逻辑放入独立模块。
- Props 使用明确 `type`，未知输入使用 `unknown` 并收窄；优先使用字符串联合与判别联合而非运行时 `enum`；不复制本地 `any` 别名（需要承接内核宽 JSON 时统一导入 `Row`）。

### 状态、异步、取消与 SSE
- 局部 UI 状态使用 `useState`；跨模块共享状态沿用轻量模块 store + `useSyncExternalStore`，不为单个特性引入额外全局状态框架。
- 所有请求经过统一 `request` 边界，组件不自写 `fetch`；异步响应须核对请求序号或取消信号，在卸载和项目切换时通过 `AbortController` 中止或丢弃过期结果。
- `useEffect` 诚实声明完整依赖，不通过漏写依赖抑制请求，也避免把每次渲染重建的新对象直接放入依赖引发请求死循环。
- 写操作明确展示 busy、错误与操作锚点结果，并在 `finally` 复位状态；浮动 Promise 显式 `void` 或捕获异常；轮询使用可停止的 `setTimeout` 链。
- SSE 仅用于精准失效相关查询（如 `useRuntimeRefresh` 的 250ms 合并刷新），不对每个模型 Token 或工具日志事件触发整页查询；缓存 Key 必须区分 Host、项目与版本身份。

### 草稿保护、并发冲突与可访问性
- 后台展示刷新只更新只读视图，不重置用户未提交的表单草稿或原 `expected_revision`。
- 提交遭遇 `revision_conflict` 时保留用户草稿，让用户对比版本差异后自行决定，不自动拉取新版本覆盖保存。
- 模型消息、平台回执与人工裁定须清晰区分来源；前端不自行推定持久化业务终态。
- 静态样式使用语义类名，仅数据驱动尺寸/坐标采用行内样式或 CSS 变量；交互控件使用原生语义标签与准确 ARIA 属性（`role="alert"`、`role="status"`、`aria-current`、`aria-expanded`），方便键盘与测试稳定定位。

## CSS Design Tokens 与响应式断点

`web/src/core/style.css` 在 `:root` 中定义了一套供 Web Core、Kit 与领域样式表共同引用的 `--devdesk-*` 令牌（领域插件自定义类名须带各自 `style_prefix`，如 `sd-`、`example-`）：

| 分组 | 令牌清单 |
| --- | --- |
| 文本与前景色 | `--devdesk-text` (`#263148`)、`--devdesk-text-muted` (`#5b657a`)、`--devdesk-text-faint` (`#787d89`) |
| 边框与表面 | `--devdesk-border` (`#dce1ea`)、`--devdesk-border-soft` (`#e2e7ef`)、`--devdesk-surface` (`#fff`)、`--devdesk-surface-sunken` (`#edf0f5`) |
| 强调色与状态色 | `--devdesk-accent` (`#7161c5`)、`--devdesk-accent-strong` (`#6051b1`)、`--devdesk-accent-soft` (`#f0eefc`)、`--devdesk-status-success` (`#40866c`)、`--devdesk-status-warning` (`#d79d3d`)、`--devdesk-status-danger` (`#bb675f`) |
| 圆角阶梯 | `--devdesk-radius-s` (`4px`)、`m` (`6px`)、`l` (`8px`)、`xl` (`10px`)、`2xl` (`12px`) |
| 字号阶梯 | `--devdesk-font-xs` (`10px`)、`s` (`11px`)、`m` (`12px`)、`l` (`13px`)（正文基准 `14px`） |
| 间距阶梯 | `--devdesk-space-1` (`4px`)、`2` (`5px`)、`3` (`6px`)、`4` (`7px`)、`5` (`8px`)、`6` (`10px`)、`7` (`12px`)、`8` (`16px`)、`9` (`20px`) |

响应式断点（定义于 `web/src/core/style.css`）：
- 大屏扩展：`@media (min-width: 1500px)`
- 中等桌面收窄：`max-width: 1100px`、`1000px`
- 平板与单栏折叠：`max-width: 900px`、`850px`、`760px`、`700px`
- 紧凑窄屏：`max-width: 650px`、`600px`

## Playwright 浏览器端到端测试（`tests/browser/`）

浏览器回归套件位于 `tests/browser/`（配置见 `tests/browser/playwright.config.ts`），主要用例如下：
- `tests/browser/kernel/`：外壳与内核连接（`core-workbench.spec.ts`、`kernel-connection.spec.ts`）、领域服务页和集群管理页（`cluster-workbench.spec.ts`、`cluster-approvals.spec.ts`，用 `cluster-control.ts` 模拟的 Control 接口）
- `tests/browser/software-development/`：软件开发领域全套交互回归（30+ 规格，涵盖配置、工作流、评审返工、审批、并发与项目隔离）
- `tests/browser/kernel/intake.spec.ts` 使用来件登记夹具覆盖切换、卸载、保留项目和重新导入

### 运行架构与关键环境变量
- 正式制品：测试不启动 Vite dev server，而是由 `tests/browser/support/kernel.ts` 为每条用例在临时目录独立启动 `target/<profile>/devdesk-host`，托管正式构建的 `web/dist/core`，并按用例声明安装与激活打包好的 `target/web/*.zip`（如 `software-development.zip`、`intake-register.zip`），避免用例间状态串扰。
- 默认配置：Chromium 无头模式、视口 `1440×1000`、`workers: 1`、用例超时 `120s`、断言超时 `15s`、失败自动截图与报告输出到 `target/web/test-results/`。
- 环境变量：
  - `DEVDESK_E2E_PROFILE=debug|release`（默认 `debug`）：选择测试 debug 或 release 编译的 `devdesk-host`。
  - `DEVDESK_E2E_PORT=<port>`：为需要固定端口的场景或统一检查脚本指定端口，避免占用日常开发端口。

```bash
# 准备正式制品并运行浏览器 E2E
cargo build -p devdesk-host
npm --prefix web run build:core
python3 plugins/software-development/build.py target/web/software-development.zip
python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui

# 运行全部浏览器测试（或指定单个目录/文件）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e -- tests/browser/kernel/
```

定位策略要求优先使用 `getByRole` / `getByLabel` 等用户可见语义定位器，测试标题描述用户可见行为，新增交互需覆盖加载、失败、取消、项目切换与草稿保留中的相关分支；浏览器回归不替代真实模型验收。

相关文档：[Web 前端架构总览](README.md) · [Web Core 工作台外壳](core-workbench.md) · [Web 构建工具链](../sdk/web-tooling.md)
