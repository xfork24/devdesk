# 领域平台架构

DevDesk 0.6.0 采用 **L0 / L1 / L2 三层领域平台架构**，使核心控制平面与具体行业工作台彻底解耦并独立发行：

- **L0 内核（Core Host + Web Core）**：提供领域中立的项目管理、15 类配置源、工作流引擎、6 种 Harness 运行时、权限与凭据、分层存储以及浏览器外壳。Host 可从空领域状态启动，并提供内置的基础自检流程（[`builtin-devdesk-workflow-smoke-v1.json`](../../kernel/core/workflows/builtin-devdesk-workflow-smoke-v1.json)）。
- **L1 可选扩展组（Host Extensions）**：包含随 Host 装配的 `engineering.git/1`、`engineering.tests/1`，也支持经审阅后独立注册的外部扩展进程。领域包显式声明依赖后，Host 才向对应领域项目开放相关工具、内核输入与生命周期钩子。[外部 L1 注册与运行](../crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)
- **L2 领域包（Domain Package ZIP）**：完全独立构建与版本化的业务扩展包，打包领域实体 Schema、不可变配置目录、沙箱运行处理器与前端贡献模块。例如 `software-development`（声明工程扩展）与 `ecommerce-outbound`（纯 L0 通用能力）。

SDK 命令行与开发教程见[领域 SDK 文档](../sdk/README.md)与[内核 SDK 契约](../sdk/kernel-sdk.md)，官方领域包业务设计见[软件开发工作台](../plugins/software-development.md)与[电商出库工作台](../plugins/ecommerce-outbound.md)。

## 构建与运行依赖

DevDesk 发行五类独立制品，开发期以领域 SDK 衔接契约，运行期由 Host 与 Web Core 动态装载领域包：

| 发行制品 | 源码位置 | 核心职责 |
|---|---|---|
| **Core Host** (`0.6.0`) | `crates/host/` 及 Workspace Crate | 持有数据与执行状态，安装、激活并运行领域包，暴露 HTTP / JSON-RPC / SSE；支持无前端纯 API 模式 |
| **Web Core** (`0.6.0`) | `web/` | 浏览器外壳及 `@devdesk/web-sdk`、`@devdesk/web-kit` 共享运行时，由 Host 通过 `--web-dir` 提供静态资源 |
| **Domain SDK** (`0.6.0`) | `sdk/domain/` | `@devdesk/domain-sdk` 开发工具集，内置 CLI、JSON Schema、Host 能力快照（`catalog.json`）、Worker 引导模块与 Web `.d.ts` 类型声明 |
| **software-development ZIP** | `plugins/software-development/` | 软件开发领域的实体、配置、证据验证器与页面，声明依赖 `engineering.git/1` 与 `engineering.tests/1` |
| **ecommerce-outbound ZIP** | `plugins/ecommerce-outbound/` | 电商出库领域的实体、配置、业务处理器与页面，仅依赖 L0 通用内核能力 |

```mermaid
flowchart TB
    subgraph Build["构建与发行期"]
        HS["devdesk-host"] -->|"capabilities --print 生成 catalog.json"| SDK["Domain SDK (@devdesk/domain-sdk)"]
        WS["Web Core 源码"] -->|"导出 Web SDK/Kit .d.ts"| SDK
        SDK -->|"校验契约并打包"| SD["software-development.zip"]
        SDK -->|"校验契约并打包"| EC["ecommerce-outbound.zip"]
    end
    subgraph Run["安装与运行期"]
        H["devdesk-host"]
        W["浏览器 · Web Core"]
        UI["活动领域页面 (iframe)"]
        WK["Docker 领域 Worker"]
        H -->|"--web-dir 提供静态资产"| W
        W -->|"JSON-RPC / SSE"| H
        W -->|"MessageChannel 能力桥"| UI
        H -->|"受限的页面与资源令牌"| UI
        H -->|"按需调用领域处理器"| WK
    end
    SD -->|"安装、校验并激活"| H
    EC -->|"安装、校验并激活"| H
```

领域包 ZIP 包含四部分：`manifest.json`（包 ID、版本、格式/协议版本、依赖声明、全文件 SHA-256 及绑定）、`configurations/`（不可变源定义、实体 Schema、默认绑定与索引）、`runtime/`（单文件纯 JS 处理器模块）以及 `ui/`（客户端贡献声明与前端构建产物）。打包流程见 [`scripts/release/package.sh`](../../scripts/release/package.sh) 与 [`.github/workflows/domain-release.yml`](../../.github/workflows/domain-release.yml)。

## 能力协商与扩展模型

### 清单格式 2 与协议 2 协商

领域包使用清单 `format: 2` 与 `domain_protocol: 3`。`requires` 声明最低 Host 版本 (`host`)、平台处理器 (`handlers`)、所需扩展组 (`extensions`) 和可选的 RPC 方法 (`rpc`)。SDK 从引用推导平台处理器。Host 通过 `GET /capabilities` 发布对等的能力目录及 `worker` 沙箱规格。

安装时 Host 逐项比对，不满足即拒绝并给出精确错误码：

| 错误码 | 触发原因 |
|---|---|
| `domain_protocol_unsupported` | 包清单格式或领域协议版本不被当前 Host 接受 |
| `host_version_unsupported` | 包声明的最低 Host 版本高于当前版本 |
| `handler_unsupported` | Host 缺少所声明的平台处理器，或处理器引用了未知的 `core_inputs` |
| `extension_unavailable` | Host 未提供所需扩展组，或包使用了某扩展组的工具、内核输入、钩子或资源却未在 `requires.extensions` 声明 |
| `rpc_unsupported` | 包依赖了当前 Host 不支持的 RPC 方法 |

浏览器端另按呈现目标（`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`）协商版本兼容性；前端版本不匹配时 Web Core 阻止加载不兼容页面，但仍允许用户操作领域管理页进行切换或升级。非浏览器客户端通过 `query.domain.active` 与 `/domain-events` 消费同一贡献目录，无需加载 Web 资产。

### 领域页面隔离

领域页面默认在 sandboxed iframe 中运行。Host 为当前领域代次、包摘要和页面贡献签发只读资产令牌，并将独立的 RPC 凭证交给 Web Core。页面经专用 `MessagePort` 访问 `DomainContext`，Host 对照 `requires.rpc` 和项目归属校验请求。事件订阅随页面能力释放或包版本切换结束。

目标可声明 `isolation: "inline"`。Host 仅对当前受信任签名启用该选项。`DEVDESK_FORCE_DOMAIN_IFRAME=1` 统一使用 iframe。审阅安装包时，领域管理页展示清单申报的 RPC。

### 扩展组与 `core_inputs`

- **通用内核输入（`core_inputs`）**：面向所有领域包开放。当前提供 **`domain.entities`**，处理器在声明 `core` 依赖后可指定读取本包声明的实体 `types` 与上限（`max_items` 默认 100，最大 200）；内核在调用前从项目库组装实体及 `workflow` 摘要注入请求的 `core` 字段，并在达到条数上限或 512 KiB 体积上限时以 `truncated: true` 标记截断。
- **工程扩展组**：
  - `engineering.git/1`：提供 Git 处理器工具、内核输入 `engineering.git.head` 与 `engineering.git.snapshot`，以及 `worktree_branch`、`pull_request_creation` 钩子。
  - `engineering.tests/1`：提供测试处理器工具、工作流输入提供者 `provided_by`（自动填充 `test_configuration`），以及 `test_discovery` 钩子、`reporters` 与 `authoring_guidance`（如独立 Red 测试编写自检指导）资源集合。

### 领域工具与 `operation_evidence` 门禁

- **领域工具（`implementation: "domain"`）**：位于领域包命名空间下，`handler` 指向包内注册的处理器，输入 Schema 与处理器对齐。既可作为工作流 `tool` 步骤执行，也可被 Capability 采纳后以 `devdesk_<qualified_name>` 暴露给 Agent 调用（在冻结工具锁中独立成类，经与平台只读工具相同的准入后在沙箱 Worker 中运行）。
- **操作证据门禁（`operation_evidence`）**：工作流可为受守护工具的 `qualified_name` 或 `$completion` 绑定本包注册的 `verifier` 处理器。执行前或完成前，内核组装 `{contract, operation, context, facts}`（其中 `facts` 由内核从封存步骤产物构建，并按配置核对 `platform_operation` 或 `human_confirmation` 记录；`context` 支持从 `owner`、`input`、`arguments`、`platform` 按 JSON Pointer 取值）交给 `verifier` 求值。返回 `{allowed: false, reason}` 时阻止操作并保留原因；回答按事实摘要缓存，事实未变时不重复调用。

## 沙箱化领域 Worker 隔离

领域包 `runtime/` 入口为纯单文件 ES 模块，只导出处理器映射表 `export const handlers = { "<pkg>.<handler>": (input, core) => result }`，自身不接触标准输入输出、本地模块导入或第三方 npm 依赖。容器内由内核引导模块负责协议握手、请求路由与结果写回，并按以下硬隔离边界运行（公开在 `GET /capabilities` 的 `worker` 字段）：

| 隔离维度 | 约束值 |
|---|---|
| **网络** | 完全禁网（no network） |
| **文件系统** | 根文件系统只读，仅挂载引导模块与单文件入口 |
| **计算与进程配额** | 内存上限 `128 MiB`、CPU 上限 `1` 核、进程数上限 `48` PIDs |
| **执行超时** | 宿主侧硬超时 `15s` |
| **输入输出校验** | 调用前后由 Host 按处理器 Schema 强校验；带规范 `code` 的 Error 映射为 `domain_handler_rejected`，无代码异常记为 `handler_failed`，引导或传输故障记为 `domain_worker_failed` |

详见[Worker 运行时规范](../sdk/worker-runtime.md)。

## 安装激活和版本

1. **安装（`domain.install`）**：校验 ZIP 体积（归档上限 2 MiB，解压上限 8 MiB）、清单 Schema、逐文件 SHA-256、能力协商与引用闭合。相同内容重复安装幂等重放；同 ID 同版本但内容不同的 ZIP 被拒绝。
2. **激活与代次切换（`domain.activate`）**：全局同一时刻最多只有一个活动领域（为空时即空领域工作台）。每次激活或停用都会单调递增全局 **`epoch`**，并通过 `/domain-events` 通知所有客户端重读目录与静态资源；旧 `domain_epoch` 下的项目 SSE 流自动终止。
3. **停用（`domain.deactivate`）与删除（`domain.uninstall`）**：停用停止当前领域但保留安装包与项目数据；删除移除包记录与 ZIP 但仍保留项目数据。默认状态下，切换与停用会检查在途工作流与待核对仓库操作（已确认取消且仅剩待核对历史记录的流程允许切换，重新激活后仍可核对），删除活动包检查正在执行的工作流；受阻时返回包含项目名称的 `domain_busy`。
4. **强制模式（`force: true`）**：跳过项目活动阻塞检查（仍核对 `epoch` 与包校验），保留所有项目数据、工作流修订与仓库操作记录，原工作流状态不变，重新激活同一领域包后可继续打开原项目。
5. **同领域就地兼容更新**：对于不依赖扩展组的同领域新版本，只要原有运行文件、处理器签名、对象 Schema 与既有源文件保持兼容，允许在仍有未结束流程时平滑更新 UI 并追加新源修订。同一领域的不同版本共享项目目录、实体与历史记录。

## 不透明项目接入与外部领域存储

- **不透明 `project_connection`**：调用 `domain.project.create` 传入 `connection` 时，由活动包的 `project_connection` 处理器校验并规范化，结果作为不超过 64 KiB 的不透明 JSON 原样保存在项目记录中供前端读回。仅当包声明 `engineering.git/1` 时，内核工程部分才解析仓库与主分支以执行仓库登记与 `reuse_connection` 复用。
- **独立领域存储目录（`domain_storage`）与项目独占锁**：
  - 默认布局下，Core 数据位于 `./data/core/`，各领域项目位于 `./data/<domain-id>/projects/<project-id>/`。
  - 通过 `domain.storage.configure` 可为指定领域配置自定义父目录（Host 仍在其下分配 `<domain-id>` 子目录，并通过目录标记文件 `.devdesk-domain-storage` 校验归属，拒绝把 Core、领域或项目自身目录误配为父目录）。
  - 变更存储目录后，新项目写入新位置，既有项目保留原绑定路径；Host 启动、激活或保存目录时会扫描并自动接回归属相符且兼容的未登记项目，同时跳过被其他独立 Host 持有项目库独占锁的项目。
  - 同一台宿主机上，单个 Host 管理的项目可被多个 Web 前端并发访问；多个独立 Host 可指向同一领域外部数据目录，各自维护独立的全局设置与凭据，通过单项目独占锁避免并发写冲突。

延伸阅读：[内核 SDK 契约](../sdk/kernel-sdk.md) · [Web 构建工具](../sdk/web-tooling.md) · [领域包 RPC 参考](reference/rpc.md#领域包接口)。
