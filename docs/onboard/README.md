# DevDesk 领域插件开发者上手指南

本套指南面向准备在 DevDesk 0.6.0 上开发、调试和发布**领域插件（Domain Package）**的开发者。示例与说明对应当前基线：**清单格式 2（`format: 2`）**、**领域协议 3（`domain_protocol: 3`）**、**Web SDK 主版本 1（`sdk: 1`）** 与 **Web Kit 0.6（`kit: "0.6"`）**。

> 本目录只讲**怎么动手做、怎么测、怎么避坑**；正式契约、Schema 字段与内核设计请参阅 [SDK 文档](../sdk/README.md)、[内置插件说明](../plugins/README.md)、[Web 运行时文档](../web/README.md) 与 [设计文档](../design/domain-platform.md#构建与运行依赖)。

---

## 1. 核心心智模型：领域、项目、对象与组件分工

在写第一行代码前，先建立四个核心边界：

- **领域（Domain）**：围绕一类业务发布的规则、配置目录、受限处理器与界面（如领域接入 `domain-onboarding`、软件开发 `software-development`）。领域 `id` 决定数据归属；同一领域的不同兼容版本共享项目与历史。
- **项目（Project）**：领域内的数据、配置与执行隔离边界（例如一个工地，或一个代码仓库）。默认存放在 `<data>/<domain-id>/projects/<project-id>`。
- **领域对象（Entity）**：项目内由类型修订（`<domain-id>.<type>:<rev>`）与 JSON Schema 定义的业务记录（例如订单、发货单、Feature、Task），支持有向无环关系和工作流绑定。
- **活动代次（`epoch`）**：同一 Host 可以启用多个领域，每个领域保有自己的活动版本和代次。标签页切换视图不会停用其他领域。写入、查询和 SSE 使用目标领域及其代次。

```mermaid
flowchart LR
  Source["领域源码<br/>domain.json / catalog / runtime / web"] --> SDK["领域 SDK<br/>devdesk-domain check & build"]
  SDK --> ZIP["领域包 ZIP<br/>≤ 2 MiB"]
  ZIP --> Host["devdesk-host<br/>安装 / 激活 / 冻结 / 调度"]
  Host --> Worker["领域 Worker<br/>常驻 Docker ESM 或进程内 WASM"]
  Host --> Web["Web Core<br/>以 iframe 加载领域页面"]
  Web -->|"JSON-RPC + SSE (/events, /domain-events)"| Host
  Native["非浏览器客户端"] -->|"query.domain.active / contribution + SSE"| Host
```

### 各组件职责与开发入口

| 组件 | 职责 | 开发者打交道的入口 |
|---|---|---|
| **L0 Host 与 Web Core** | 管理项目、领域对象、配置、流程调度、会话、权限与证据。提供 HTTP / JSON-RPC / SSE、连接认证、领域切换和页面隔离。 | 使用公开 RPC、通用工具和 Web SDK。用目标 Host 的 `/capabilities` 校验部署依赖。 |
| **L1 宿主扩展** | 提供通用工作区、Git/GitHub、测试或第三方本机能力。 | 复用现有扩展时在 `requires.extensions` 声明所需组。新增宿主原语才需开发和注册扩展。 |
| **L2 领域服务** | 定义业务对象、规则、流程与交付标准，按需提供集成模板和 ESM/WASM 处理器。 | 在 `domain.json`、`entity-types/`、`catalog/`、`runtime/` 声明或实现业务。 |
| **L3 领域前端** | 按用户角色提供输入、查询、进度、复核、取消与文件展示。 | 自带界面通过 `ui.targets` 登记，常用 `web/` 或 `ui/`。外部前端独立发布。业务统一接入 L2 的方式见[目标设计](../design/domain-services.md)。 |
| **领域 SDK** | 打包 `devdesk-domain` CLI、JSON Schema、Host 能力快照、Worker 引导模块、Web `.d.ts` 类型、Vite/ESLint 配置工厂 | 在开发机或 CI 独立完成校验、构建与远端能力核对，无需克隆内核源码 |

部署浏览器工作台需要 **Host + Web Core + 领域 ZIP**；开发端只需要 **领域 SDK 制品 + 领域源码**。详见 [制品依赖与运行关系](../design/domain-platform.md#构建与运行依赖)。

---

## 2. 按业务需求选择扩展点

开发工程类领域包时，可以直接复用软件开发包使用的 Git、Worktree、测试和 PR 能力。将对象、角色、流程和交付标准放在 L2，并在清单中声明所需 L1 组。L0 和已有 L1 无需修改。具体分工见[接入新领域时改哪一层](../design/domain-platform.md#接入新领域时改哪一层)。

| 你想解决的问题 | 推荐扩展点 | 对应指南 |
|---|---|---|
| 管理业务数据模型、父子/引用关系与分页筛选 | 在 `entity-types/` 定义对象 Schema、关系与工作流绑定，通过 `domain.entity.put` / `query.domain.entity` / `query.domain.entities` 读写 | [业务建模与配置目录](./modeling-and-catalog.md) |
| 编排多步骤流程、人工审批、返工与 Agent 协作 | 在 `catalog/` 定义 `role`、`skill`、`capability`、`agent`、`delivery_type`、`spec`、`standard`、`workflow` 与 `defaults.json` | [业务建模与配置目录](./modeling-and-catalog.md) |
| 执行确定性业务计算、规则校验或门禁裁决 | 声明 `runtime.handlers`，使用导出 `handlers` 的 ESM 或实现 ABI v1 的 WASM | [处理器、工具与证据门禁](./runtime-handlers.md) |
| 让工作流步骤或 Agent 直接调用你的处理器 | 发布 `implementation: "domain"` 的 `tool` 源，由步骤 `tool_ref` 或 Capability `tools` 采用（Agent 侧调用名为 `devdesk_<点转下划线>`） | [处理器、工具与证据门禁](./runtime-handlers.md) |
| 在关键写入或流程完成前强制校验已封存事实 | 在工作流声明 `operation_evidence` 合同并绑定本包无 `core` 依赖的 `verifier` 处理器 | [处理器、工具与证据门禁](./runtime-handlers.md) |
| 读取项目对象、仓库快照或运行工程测试 | 声明处理器 `core` 输入（`domain.entities` / `engineering.git.snapshot`）或采用平台工具，按需声明扩展组 | [处理器、工具与证据门禁](./runtime-handlers.md) |
| 接入企业内部 HTTP、OpenAPI 或 MCP 服务 | 在 L2 声明集成模板，由 Host 实例化来源，配置凭据、绑定和工具授权 | [领域包集成模板](../design/reference/integrations.md#领域包集成模板) |
| 提供新的可复用本机工具、输入提供者或工作区租约 | 发布签名的外部 L1 扩展，经 Host 审阅并登记 | [外部 L1 扩展契约](../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展) |
| 提供自定义业务页面并复用平台通用标签页 | 在 `ui/contributions.json` 声明贡献，在 `requires.rpc` 声明页面所需方法，用 Web SDK 编写隔离页面 | [Web 界面与非浏览器客户端](./web-and-clients.md) |
| 支持 CLI、移动端等非浏览器客户端渲染 | 声明 `projection: true` 贡献，经 `query.domain.active`、`query.domain.contribution` 与 `/domain-events` 对接 | [Web 界面与非浏览器客户端](./web-and-clients.md) |

---

## 3. 环境前置条件

开始动手前，请确保本机具备以下环境且 **Host、Web Core、领域 SDK 三者同属 0.6.0 发行版本**：

| 依赖 | 版本要求 | 用途说明 |
|---|---|---|
| **Node.js** | 24.x | 运行 `devdesk-domain` CLI、本地 `worker/bootstrap.mjs` 冒烟、Vite/ESLint/TypeScript 构建 |
| **Python** | 3.12+ | 执行 SDK 内的 JSON Schema 校验器（`devdesk-domain` 通过 `DEVDESK_PYTHON` 或 `python3` 调用） |
| **`jsonschema`** | `4.26.0` | Python 虚拟环境中安装：`python3 -m pip install 'jsonschema==4.26.0'` |
| **Docker Engine** | ESM 教程需要本机或 Host 可访问 | 运行 ESM Worker 前拉取固定摘要的 Node 24 镜像。WASM 领域处理器使用 Host 进程内运行时 |
| **DevDesk 发行制品（0.6.0）** | `devdesk-host`、`devdesk-core-web-0.6.0`、`devdesk-domain-sdk-0.6.0.tar.gz` | 可直接从发行包获取；若在源码仓库内，可通过 [`scripts/release/package.sh`](../../scripts/release/package.sh) 生成 |

> **零外部服务起步**：完成前两篇教程（处理器、Web 页面、本地构建与激活）完全不需要配置大模型 API Key、GitHub Token 或外部数据库。只有执行 `agent` 类型步骤或调用受管集成时才需要准备对应模型服务、Harness 与 Sandbox。

---

## 4. 推荐阅读路径

按顺序阅读以下 6 篇实操与规范文档，可从零跑通一个完整领域插件的生命周期：

0. **[领域包复用 L0 / L1 平台能力开发标准](./l0-l1-reuse-standard.md)** — 新建或受托开发领域包前必读：明确如何复用 L0 通用抽象（Skill、Delivery、Spec、Role、Agent、Workflow、服务注册、步骤会话）与 L1 扩展/工具能力，避免在 L2 重复造轮子。
1. **[15 分钟快速上手](./quickstart.md)** — 解压 SDK 制品 → `init onboard-demo` → 本地 `bootstrap.mjs` 自测 → 启动 Host 并正确拉取 `node@$worker_image` 镜像 → 导入激活并调用 RPC → 升级至 `0.1.1` 加入第一个带 ESLint/TypeScript/Vite 构建的 Web 页面。
2. **[业务建模与配置目录](./modeling-and-catalog.md)**。对照仅采用 L0 的来件登记测试包和采用 L1 工程扩展的软件开发包，学习 L2 的实体关系、配置目录、工作流及返工策略。
3. **[处理器、工具与证据门禁](./runtime-handlers.md)** — 编写零依赖纯 ESM `runtime/worker.mjs`、区分业务拒绝（`domain_handler_rejected`）与运行故障（`domain_worker_failed`）、使用 `{"$file": "..."}` 拆分 Schema、接入 `core` 输入与 `project_connection`、发布领域工具、编写 `operation_evidence` 验证器，并掌握 Docker 沙箱边界。
4. **[Web 界面与非浏览器客户端](./web-and-clients.md)** — 声明 `ui/contributions.json`、使用 `@devdesk/web-sdk` 布局与上下文、正确接入 `@devdesk/web-kit` 共享工作台（`ConfigurationScope.Provider`、`query.ui_bootstrap`、`WorkbenchSettings` 等）、配置 CSS `style_prefix` 与 `--asset` 防清空构建、启用 `eslint.mjs` 边界规则，以及对接非浏览器客户端。
5. **[日常测试、排查与发布上线](./testing-and-release.md)** — 建立日常开发与 CI 自动化脚本（`build.py` 模式）、按症状快速定位 `check`/激活/前端/`domain_epoch_conflict`/流程卡住等高频问题、掌握 ZIP 体积限制、热更新与「强制」操作边界，以及上线前验收清单。

### 延伸参考索引

- **SDK 与打包细节**：[CLI 与打包](../sdk/cli-and-packaging.md) · [包格式与限制](../sdk/kernel-sdk.md#包格式与限制) · [Worker 运行时](../sdk/worker-runtime.md) · [Web 构建工具](../sdk/web-tooling.md)
- **内置参考实现**：[领域接入](../plugins/domain-onboarding.md)（[构建入口](../../plugins/domain-onboarding/build.py)） · [软件开发插件](../plugins/software-development.md)（[`domain.json`](../../plugins/software-development/domain.json)）
- **前端契约参考**：[Web SDK](../web/sdk.md) · [Web Kit](../web/kit.md) · [前端构建与规范](../web/build-and-standards.md)
- **平台机制与运维**：[配置冻结](../design/configuration.md) · [工作流引擎](../design/workflow.md) · [RPC 接口](../design/reference/rpc.md#领域包接口) · [安全与凭据](../design/security.md) · [发行与启动](../design/run-binary.md#领域工作台独立发行)

- [场地预订与宣传素材审核的双域演练](business-pair.md)
