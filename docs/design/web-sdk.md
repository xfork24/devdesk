# Web SDK 契约

| 项 | 内容 |
|---|---|
| 版本 | `sdk: 1`，Web Core 0.6 对应 `kit: "0.6"` |
| 源码 | [SDK 入口](../../web/src/sdk/domain-sdk.ts)、[组件套件入口](../../web/src/kit/kit-main.ts) |
| 变更记录 | [架构独立性改造](../plans/arch-independency/EXECUTION.md) |

## 1. 原则

1. **核心拥有外壳，领域拥有内容。** 文档、路由外壳、布局骨架、主题、请求边界、事件、会话、错误边界、生命周期属于 Web Core。页面内容、领域导航项、领域路由参数、领域样式属于领域。
2. **两者只经 SDK 交往。** 领域 UI 不 import Web Core 的源码，不读写 Web Core 的 DOM，也不依赖核心类名的内部结构。
3. **插槽显式化。** 核心要放进领域页面的东西，由 SDK 以组件形式交给领域渲染。
4. **约束由工具保证。** import 边界、样式前缀、入口形态由 lint 与类型检查执行。
5. **不做兼容。** 不保留 DOM 探测、`api: 1` 与 `api: 2` 两套渲染、按文件名匹配的别名。软件开发包随 Web Core 重发。

## 2. 两个入口

Web Core 提供两个带版本的 ES 模块入口。

| 入口 | 运行时路径 | 内容 | 版本 |
|---|---|---|---|
| `@devdesk/web-sdk` | `/assets/devdesk-ui.mjs` | React 本体、上下文、布局、插槽组件、请求与事件、反馈组件、设计令牌、类型 | `web_sdk` 主版本，独立于 Web Core |
| `@devdesk/web-kit` | `/assets/devdesk-kit.mjs` | 内核概念的通用界面：配置编辑器、工作流视图、运行时设置、接入、权限 | 与 Web Core 的 major.minor 一致 |

分成两个入口的原因是变化速度不同。外壳契约应当很少变化，可以给领域一个稳定的目标；配置编辑器和工作流视图随内核功能演进，把它们放进 SDK 会让 SDK 无法稳定，不让领域使用又要各自重写一遍。

领域源码中两者都是普通的包名，由构建配置重定向到运行时路径并设为 external：

```ts
import { DomainLayout, useDomain } from "@devdesk/web-sdk";
import { WorkflowInstanceView } from "@devdesk/web-kit";
```

## 3. 清单声明

```json
"ui": {
  "contributions": "ui/contributions.json",
  "style_prefix": "eo-",
  "targets": [{
    "renderer": "web.react",
    "sdk": 1,
    "kit": "0.6",
    "styles": ["ui/web/outbound.css"],
    "bindings": [
      { "contribution": "ecommerce-outbound.orders", "entry": "ui/web/workbench.mjs", "export": "OrdersQueue", "home": true },
      { "contribution": "ecommerce-outbound.fulfillment", "entry": "ui/web/workbench.mjs", "export": "FulfillmentWorkbench" },
      { "contribution": "ecommerce-outbound.settings", "entry": "ui/web/workbench.mjs", "export": "OutboundSettings" }
    ]
  }]
}
```

| 字段 | 含义 |
|---|---|
| `style_prefix` | 含样式的包通过此字段声明 CSS 类选择器前缀，由 `devdesk-domain check` 校验 |
| `sdk` | 必填。与 Web Core 的 `web_sdk` 主版本一致才加载 |
| `kit` | 可选。使用了组件套件时填写所依赖的 Web Core 次版本，不一致时不加载 |
| `bindings[].home` | 可选。标记“领域工作台”首页，取代基线中的“第一个绑定” |
| `styles` | `web.react` 目标的包内样式表路径，位于 `ui/web/` 下并以 `.css` 结尾 |

版本不匹配时页面区域显示“领域包与 Web Core 版本不兼容”，导航与领域管理保持可用。

## 4. 契约条目

**W1 入口。** 领域 UI 是 ES 模块。每个绑定指向的导出必须是 React 组件，不接受必填 props。模块顶层只允许定义导出。

**W2 模块来源。** 领域只能 import 三类模块：`@devdesk/web-sdk`、`@devdesk/web-kit`、自己包内的模块。React、ReactDOM 与全部 Hooks 必须来自 SDK。其他 npm 依赖可以打包进领域包。

**W3 上下文。** 页面经 `useDomain()` 取得全部能力：

| 成员 | 含义 |
|---|---|
| `epoch`、`contribution` | 当前代次与贡献 |
| `project` | 当前项目及其切换方法（`{ id, select }`）。由核心持有并写入 URL |
| `route` | 领域自己的查询参数读写（`{ params, replace, push }`）；`view` 与 `project_id` 归核心 |
| `request` | 与核心页面是同一条请求边界：超时、错误格式、缓存、失效、配置目录代次 |
| `invoke` | 调用领域处理器，结构化错误原样抛出（含 `RpcError.code` 与 `data`） |
| `events` | 事件流工厂 `events(projectId?)`，绑定当前代次与项目 |
| `navigate` | 前往另一贡献或核心页面（`{ view, project?, params? }`） |
| `shutdown` | 停止已连接的 Host（`() => Promise<void>`）；外壳随后卸载领域页面并切回连接引导，页面无需直接 `fetch("/shutdown")` |

领域页面可以直接使用 SDK 请求领域 RPC。通用客户端通过 `query.domain.contribution` 读取声明了 `projection: true` 的贡献。读取域对象时，Host 将调用转到相应的领域接口并应用当前代次和项目范围。

**W4 布局与插槽。** 页面根必须是 `DomainLayout`，导航由它送入核心侧栏。核心提供的插槽改为 SDK 组件，由领域在自己的页面里渲染：

| 组件 | 内容 | 基线中的做法 |
|---|---|---|
| `DomainStorageSection` | 领域数据目录设置 | 探测 `data-domain-storage-outlet` |
| `DomainProjectActions` | 移除项目等核心操作 | 探测类名、属性和按钮文案 |
| `ProjectSelector` | 当前项目选择与新建 | 默认使用当前领域的项目选择，领域可通过 `onSelect` 同时更新项目和领域路由 |
| `CoreLinks` | 通往基础组件、历史记录、设置、领域管理的导航项 | 领域重复一份 |

领域导航可用 `ActionButton` 的 `nav` 类复用工作台的图标、文字和悬停样式。桌面工作台可拖动侧栏右边缘，或聚焦分隔条后用左右方向键调整宽度。窄屏时导航和项目选择器显示在内容上方。

建议领域工作台将业务入口排在上方，随后依次提供「角色讨论」「流程与规范」「角色与代理」「基础组件」「历史记录」「设置」。前四项是领域工作台约定。领域可按业务调整配置与界面，安装协议未要求这些页面。工作台内的通用页面通过 `useDomain()` 取得请求和项目，复用 Kit 的 `RoleConversation`、`ConfigurationPage`、`AgentCatalog` 和 `CallHistory` 等组件，读取活动领域及当前项目的配置和记录。Workflow 默认显示列表，带 `workflow_id` 的链接打开指定流程。

Web Core 不再探测领域 DOM，不再使用 `MutationObserver`，不再需要知道领域的类名和文案。

**W5 路由。** 核心拥有 `view` 与 `project_id`。领域只能经 `route` 读写其余参数，不直接访问 `location`。

**W6 样式。** 领域选择器必须带领域前缀，前缀在 `domain.json` 中声明。只能使用 SDK 文档化的设计令牌与组件类，不得改写核心类的规则。核心样式表不含任何领域的专有选择器。

**W7 生命周期。** 页面在切换 `view`、代次变化、领域停用时被卸载，核心以 `key` 保证重新挂载。页面负责清理自己的定时器、订阅和观察器；在途请求在卸载时中止。

**W8 失败隔离。** 页面的渲染错误只影响页面区域。页面不得覆盖核心的认证、数据集和领域管理状态。

**W9 数据。** 领域页面与核心页面共用同一个请求边界和同一份缓存实例。基线中两个 bundle 各持一份模块级状态的情况随重复编译一起消失。[Web 开发规范](../crates/standards/web.md)对草稿、版本冲突和刷新的要求同样适用于领域页面。

**W10 构建。** 领域 UI 随领域包构建，构建配置由 SDK 提供。`web/` 下不再有针对具体领域的配置、类型检查范围或 npm script。

**W11 信任。** 领域 UI 与核心同源、同权限执行，领域包被视为可信代码。这一点写进 SDK 文档。不可信领域的隔离是另一个设计。

**作者清单。** 上面的条目落成领域页面作者可以直接对照的做法：

| 应该 | 不应该 |
|---|---|
| `import { ... } from "@devdesk/web-sdk"` | import `web/src` 下的任何路径 |
| 用 `useDomain()` 取项目、请求、事件 | 自己 `fetch("/rpc")` |
| 用 `<DomainLayout>` 包住页面 | 查询或依赖核心的 DOM 结构 |
| 样式选择器带领域前缀 | 改写 `.panel`、`.sidebar` 等核心类 |
| 经 `route` 读写领域参数 | 直接读写 `location.search` |
| 在卸载时清理副作用 | 在模块顶层执行代码 |
| 使用 SDK 的类型，缺类型时向 SDK 提需求 | 自行复制核心模块或类型 |

**入口示例。**

```tsx
import {
  DomainLayout,
  DomainStorageSection,
  useDomain,
} from "@devdesk/web-sdk";

export function Overview() {
  const { project, request } = useDomain();
  return (
    <DomainLayout navigation={<WorkbenchNavigation />}>
      <BranchQueue project={project.id} request={request} />
    </DomainLayout>
  );
}

export function Settings() {
  return (
    <DomainLayout navigation={<WorkbenchNavigation />}>
      <section className="sd-settings">
        <DomainStorageSection />
        <EngineeringSettings />
      </section>
    </DomainLayout>
  );
}
```

可运行的入口见[软件开发领域](../../plugins/software-development/web/entry.tsx)和[电商出库领域](../../plugins/ecommerce-outbound/web/entry.tsx)。

## 5. 设计令牌

SDK 文档化一组以 `--devdesk-` 开头的 CSS 自定义属性，覆盖颜色、间距、圆角和字号。它们从核心现有样式中的重复取值提取，首批只保证领域页面实际需要用到的那些。领域样式只能引用令牌，不复制核心的具体数值。核心样式表在 `:root` 上定义它们，领域页面随核心样式表取得。

首批令牌（W-6，取值为改造时核心样式的原值；近似的散落值在后续批次并入）：

| 类别 | 令牌 | 值 |
|---|---|---|
| 文本 | `--devdesk-text` | `#263148` |
| | `--devdesk-text-muted` | `#5b657a` |
| | `--devdesk-text-faint` | `#787d89` |
| 面与边 | `--devdesk-border` | `#dce1ea` |
| | `--devdesk-border-soft` | `#e2e7ef` |
| | `--devdesk-surface` | `#fff` |
| | `--devdesk-surface-sunken` | `#edf0f5` |
| 强调 | `--devdesk-accent` | `#7161c5` |
| | `--devdesk-accent-strong` | `#6051b1` |
| | `--devdesk-accent-soft` | `#f0eefc` |
| 状态 | `--devdesk-status-success` | `#40866c` |
| | `--devdesk-status-warning` | `#d79d3d` |
| | `--devdesk-status-danger` | `#bb675f` |
| 圆角 | `--devdesk-radius-s` ~ `-2xl` | `4px`、`6px`、`8px`、`10px`、`12px` |
| 字号 | `--devdesk-font-xs` ~ `-l` | `10px`、`11px`、`12px`、`13px`（正文 14px 是根字号） |
| 间距 | `--devdesk-space-1` ~ `-9` | `4px`、`5px`、`6px`、`7px`、`8px`、`10px`、`12px`、`16px`、`20px` |

领域自己的配色（软件开发的分支队列紫色、状态色、连线色）不是核心的取值，保留在领域样式表里，不进令牌。

## 6. Web Core 的内部结构

`web/src` 分成三个互不越界的目录：

| 目录 | 内容 | 允许 import |
|---|---|---|
| `web/src/sdk/` | SDK 入口 | 只限本目录 |
| `web/src/kit/` | 组件套件 | 本目录与 `sdk/` |
| `web/src/core/` | 工作台外壳 | 本目录、`sdk/`、`kit/` |

核心包的构建守卫从三个文件的黑名单改为白名单：核心包的 import 图不得离开 `web/src`。领域包的 lint 保证它不 import `web/src`。

## 7. 领域 UI 的目录与构建

领域 UI 是领域包的一部分，位于领域的 `web/` 目录：

```text
plugins/<id>/web/
  package.json        # UI 的第三方依赖与构建命令
  vite.config.ts      # 从 SDK 目录加载 createDomainConfig
  tsconfig.json       # 继承 SDK 的 tsconfig.web.json 并映射类型入口
  eslint.config.js    # SDK 提供的边界与样式规则
  src/
  <entry>.tsx
```

`@devdesk/domain-sdk` 是一个 npm 包，就是[内核 SDK 契约](kernel-sdk.md)第 10 节的 SDK 制品。对领域作者来说，Schema、命令行工具、处理器引导模块、Web 类型和构建配置都来自这一个包。

| 导出 | 用途 |
|---|---|
| `@devdesk/domain-sdk/vite` | `createDomainConfig()`，生成 Vite 配置：重定向两个入口、设为 external、输出 `workbench.mjs` 与分块 |
| `@devdesk/domain-sdk/tsconfig.web.json` | 领域 UI 的 TypeScript 基线。领域自己的 `tsconfig.json` 把两个共享入口映射到 SDK 制品的 `web/sdk/domain-sdk.d.ts`、`web/kit/kit-main.d.ts` |
| `@devdesk/domain-sdk/eslint` | `createDomainEslintConfig()`，提供 import 边界（禁 `web/src` 与 `web/dist`）、禁直接调用 `fetch`/`EventSource`/`location`/`history` 及入口仅导出 React 组件（W1/W2/W5）的 ESLint 扁平配置 |
| `@devdesk/domain-sdk/worker` | 处理器引导模块 |
| `@devdesk/domain-sdk/schemas/*` | JSON Schema |

SDK 的绝对运行时路径由 `createDomainConfig({ basePath })` 的参数决定，默认是 `/assets/`。

## 8. 测试

单体模式移除后，浏览器用例运行在正式制品上：正式 Host、正式 Web Core、运行时安装的领域 ZIP。

| 用例类别 | 使用的领域包 | 位置 |
|---|---|---|
| 内核 Web 外壳与通用界面 | 测试自建的最小领域包，沿用 [tests/fixtures/domain-packages](../../tests/fixtures/domain-packages/build.py) 的构建器 | `tests/browser/kernel/` |
| 软件开发界面 | 软件开发 ZIP | `tests/browser/software-development/` |
| 电商出库界面 | 电商出库 ZIP | `tests/browser/ecommerce-outbound/` |

测试引导提供安装与激活领域包的公共步骤，每个用例声明自己需要的领域。内核的用例不再依赖软件开发包的配置内容。

## 9. 在领域间复用组件

软件开发工作台通过 `@devdesk/web-kit` 使用 `WorkflowInstanceView`，传入项目 ID、工作流记录、请求函数，以及刷新和打开讨论的回调。电商出库工作台使用同一 SDK 和通用配置组件，以 [FulfillmentWorkbench](../../plugins/ecommerce-outbound/web/src/FulfillmentWorkbench.tsx) 呈现自己的订单、出库和物流状态。组件套件按 Web Core 的次版本使用，目前面向仓库内领域。

领域 UI 的包配置可参考两个领域的 `web/` 目录。独立构建时，把 SDK 解压至构建目录的 `sdk/domain`，在领域的 `web/` 下安装 npm 依赖，并使用[内核 SDK 的构建命令](kernel-sdk.md#10-领域包的构建与脚手架)生成 ZIP。
