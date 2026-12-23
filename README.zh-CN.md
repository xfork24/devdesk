# DevDesk

**一个本地优先、领域中立的工作流与 Agent 编排平台。**

DevDesk 把 Agent、确定性工具和人工决策组织成可追踪的业务流程。一个 Host 可以同时运行多个领域。
每个领域通过独立版本的领域包提供自己的数据模型、流程、规则和可选工作台。平台统一负责执行、权限、
证据核验与恢复。

[English](README.md) · **简体中文**

## 目录

- [DevDesk 能做什么](#devdesk-能做什么)
- [L0-L3 四层架构](#l0-l3-四层架构)
- [快速开始](#快速开始)
- [领域包开发与运行](#领域包开发与运行)
  - [开发领域包](#开发领域包)
  - [加载与激活](#加载与激活)
  - [运行与升级](#运行与升级)
- [部署与数据](#部署与数据)
- [从源码构建与验证](#从源码构建与验证)
- [文档](#文档)
- [许可](#许可)

## DevDesk 能做什么

- **在同一 Host 运行不同领域。** 各浏览器标签页独立选择领域和项目，项目拥有各自的数据、配置与执行历史。
- **编排 Agent、工具和人员。** `agent`、`rust` 与 `manual` 驱动共用工作流规则。Host 冻结本次采用的配置、
  核验产物和证据，并在流程要求的人工节点等待确认。
- **记录执行并支持恢复。** Host 先记录外部操作意图，结果不明时先核对再重试。项目状态、产物与归档随
  Host 数据集保存。

[发行清单](scripts/release/domains.json)包含本仓维护的两个领域包和独立仓库维护的日报包。

| 领域包 | 实现示例 |
| --- | --- |
| [领域接入](docs/plugins/domain-onboarding.md) | 在接入工作台完成业务访谈、定义、研发交接、试装和上线确认。 |
| [打桩日报](docs/plugins/README.md) | 支持图片异步识别、逐值置信度、直接交付与交互送审。 |
| [软件开发](docs/plugins/software-development.md) | 软件工程「黑灯工厂」示例。团队主管 Agent 调度实现、独立测试、评审和 PR 合入，复用 L1 Git 与测试能力，并保留流程配置的人工审批。 |

## L0-L3 四层架构

| 层 | 负责什么 | 边界与实现 |
| --- | --- | --- |
| **L0 · 通用内核** | Host 与 Web Core。管理项目状态、配置修订、流程调度、人工确认、证据核验、Agent/Harness 会话、凭据、存储、RPC/SSE 和浏览器外壳。 | 定义通用的执行与授权机制，注册 L1 能力、加载领域包、隔离其处理器与页面。主要源码在 `crates/{domain,spi,core,adapters,host}/`、`web/src/core/` 和 `kernel/core/`。 |
| **L1 · 宿主能力扩展** | 提供可复用的执行能力，例如工具、流程输入、工作区租约和生命周期钩子。 | `core.workspace/1` 提供通用文件工作区，`engineering.git/1` 提供 Git、Worktree 和 GitHub PR，`engineering.tests/1` 提供测试执行。Host 按领域包声明向其项目开放能力。新增原生能力也可通过审阅后独立注册的外部进程交付。 |
| **L2 · 领域服务** | 定义业务对象与规则、Agent、流程、处理器、证据和交付条件。 | 在领域包中声明所需的 L0 接口和可选的 L1 能力。业务决策由服务负责，可脱离浏览器独立运行。 |
| **L3 · 领域前端** | 在工作台、验证页、外部网站或移动端提交业务、查看进度、复核、取消和取件。 | 自带页面可随领域 ZIP 一起交付。外部前端独立部署。共享 Web Core、SDK 与 Kit 属于 L0。 |

按[领域服务设计](docs/design/domain-services.md)，自带和外部前端都经 L0 Host 使用相同版本的 L2 业务契约。[统一服务接口](docs/design/reference/domain-service-api.md)支持限定范围的请求、事件续传、交互、取消和文件交换。受信工作台操作需要 Host 会话。

```mermaid
flowchart TB
    SDK["领域 SDK"] -->|"构建"| ZIP["领域 ZIP · L2 与可选的自带 L3"]
    ZIP -->|"审阅与激活"| Host["L0 · Host"]
    Host -->|"派发工具"| Ext["L1 · 宿主扩展"]
    Host -->|"运行处理器"| Worker["L2 · ESM 或 WASM Worker"]
    Web["L0 · Web Core"] <-->|"RPC 与 SSE"| Host
    Web <-->|"能力桥"| UI["L3 · 自带领域页面"]
    External["L3 · 外部网站"] -->|"经网站后端 · 服务接口"| Host
```

默认 Host 装配工程扩展。用 `--no-default-features` 构建可省去工程 crate，仍提供 `core.workspace/1`。
领域 SDK 可独立构建领域包。新工程类领域可以直接采用现有的 Git、Worktree、测试和 PR 能力，在 L2 编写
自己的业务规则与流程。需要新增宿主能力时再实现 L1。参见[架构与源码位置](docs/design/domain-platform.md)
和[外部扩展契约](docs/crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。

## 快速开始

1. 获取 Host 与 Web Core 的[构建制品](#从源码构建与验证)，用附带的 SHA-256 文件校验并解压。
   下面的命令使用 macOS arm64 Host 制品。

   ```bash
   ./devdesk-core-host-0.6.0-aarch64-apple-darwin/devdesk-host \
     --data ./data --web-dir ./devdesk-core-web-0.6.0
   ```

2. 打开[本地工作台](http://127.0.0.1:4317)。启用领域包前可以使用配置、角色讨论、历史和设置。
3. 要进入行业工作台，[安装并激活领域 ZIP](#加载与激活)。首次体验业务流程可从
   [领域接入工作台](docs/plugins/domain-onboarding.md)开始。

Host 默认使用 `./data`，传入 `--setup` 可在浏览器选择数据集目录。已有数据集请先核对[版本兼容性](#部署与数据)。
更多制品和部署参数见[运行指南](docs/design/run-binary.md)。

## 领域包开发与运行

### 开发领域包

准备独立领域 SDK（`devdesk-domain-sdk-0.6.0.tar.gz`）、Node.js 和 Python 的 `jsonschema` 依赖。
SDK 从源码生成包清单和文件摘要。

```bash
export DEVDESK_SDK=/absolute/path/to/unpacked-sdk
domain_sdk() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }

domain_sdk init work-requests ./work-requests
domain_sdk add-service intake ./work-requests
domain_sdk check ./work-requests
domain_sdk test ./work-requests
domain_sdk build ./work-requests --out ./work-requests-0.1.0.zip
```

| 包内源码 | 用途 |
| --- | --- |
| `domain.json` | 包 ID 与版本、`requires.rpc`、`requires.extensions`，以及运行时和页面入口。 |
| `entity-types/` 与 `catalog/` | 业务对象 Schema 与关系、角色绑定、流程、标准和工具定义。 |
| `services/` | 每个服务一个目录，包含服务契约、ESM 处理器、样例和测试，用 `add-service` 生成。 |
| `runtime/` | 单一 Worker 布局，存放共用的 ESM 或 WASM 处理器。用 `init --layout v2` 或 `init --runtime wasm` 创建。 |
| `ui/` 与 `web/` | 可选的页面贡献和 React 源码，复用 Web SDK 与 Kit。 |

包可以声明 HTTP、OpenAPI 或 MCP 集成模板。目标连接、凭据和项目绑定由 Host 管理。用
`devdesk-domain sign` 签名，用 `devdesk-domain verify` 核对签名或目标 Host 的能力依赖。
[开发者指南](docs/onboard/README.md) · [CLI 与打包](docs/sdk/cli-and-packaging.md)

### 加载与激活

1. 使用 ESM Worker 时，在 Host 使用的 Docker 引擎上拉取该 Host 的 `/capabilities` 固定的 Node 镜像。
   WASM Worker 在 Host 内运行。
2. 在「领域管理」导入 ZIP，核对签名与申报能力后确认安装。Host 校验清单格式 2、领域协议 3 和能力依赖，
   包内带有 Ed25519 签名时一并验证。
3. 激活已安装的版本。一个 Host 可同时启用多个领域，每个领域有一个活动版本。在领域切换器中选择当前
   标签页要打开的工作台。

### 运行与升级

- **流程和工具。** 在领域工作台创建或选择项目，再启动流程。L0 调度各步骤，调用领域获准使用的 L1 和 L2
  工具，核对证据并保存结果。运行 Agent 步骤时，在 Host 准备模型凭据、Harness 和 Sandbox。
- **处理器和页面。** ESM 处理器使用只读、禁网的 Docker Worker 池，WASM 处理器受内存和执行预算限制。
  Web Core 默认在隔离 iframe 中加载领域页面，能力桥与 Host 校验 RPC 权限和项目归属。
- **独立升级。** 安装新版 ZIP 后，在同一领域激活新版本。Host 核对兼容性和在途工作，其他领域继续使用
  各自的版本。停用保留已安装的 ZIP，删除包也保留项目数据和历史。

[领域生命周期](docs/design/domain-platform.md#安装激活和版本) ·
[Worker 运行时](docs/sdk/worker-runtime.md) ·
[日常测试与发布](docs/onboard/testing-and-release.md)

## 部署与数据

- **本地或远程。** 默认监听 `127.0.0.1:4317`。远程连接需配置 `DEVDESK_ACCESS_TOKEN`。通配地址绑定
  或公开来源与监听地址不同时，设置 `--public-url`。[运行指南](docs/design/run-binary.md)涵盖 HTTPS 代理、
  macOS 钥匙串和 Linux 沙箱设置。
- **浏览器或纯 API。** 省略 `--web-dir` 即可只运行 API。两类客户端都使用 HTTP、JSON-RPC 2.0 和 SSE。
  [RPC 参考](docs/design/reference/rpc.md)
- **本地数据。** 核心数据库和包登记库位于 `data/core/`，项目默认位于
  `data/<domain-id>/projects/<project-id>/`。Host 独占数据集，项目库也有各自的独占锁。
- **版本兼容。** 全局 SQLite 库为 v25，项目库与全局讨论库为 v66。Host 在写入前拒绝更旧的项目库
  和讨论库。v64 数据集可用 `devdesk-host storage migrate --data PATH` 离线迁移，v65 及其他版本请保留并
  归档旧数据集，再用空目录初始化。[存储与恢复](docs/design/data-and-recovery.md)

## 从源码构建与验证

使用 `rust-toolchain.toml`、`.nvmrc` 与 `.python-version` 固定的 Rust、Node.js 和 Python 版本。
开发脚本从源码启动本地工作台。发行脚本的 `all` 目标会分别打包 Host、Web Core、SDK 和两个本仓领域包。
显式构建 `pile-driving-report` 时，从[发行清单](scripts/release/domains.json)的 `path` 字段读取独立日报仓库根目录（支持绝对路径或相对本仓根目录的路径，也可用 `DEVDESK_REPORT_SOURCE` 临时覆盖）。单独构建平台可执行 `./scripts/release/package.sh host web sdk`。

```bash
./scripts/dev/dev.sh --data ./data --port 4317

./scripts/release/package.sh all
```

发行脚本默认将归档与校验文件写入 `dist/`。[测试指南](tests/README.md)说明 Rust、SDK、HTTP 和浏览器
测试的前置条件。完整的本地回归入口是 `./scripts/check/check.sh`。

## 文档

| 目标 | 入口 |
| --- | --- |
| 开发或集成领域包 | [开发者上手指南](docs/onboard/README.md) · [领域 SDK](docs/sdk/README.md) · [内置领域包](docs/plugins/README.md) |
| 理解或扩展平台 | [L0/L1/L2/L3 架构](docs/design/domain-platform.md) · [Rust crate 手册](docs/crates/README.md) · [Web 架构](docs/web/README.md) |
| 部署或接入客户端 | [运行指南](docs/design/run-binary.md) · [RPC 参考](docs/design/reference/rpc.md) · [权限与凭据](docs/design/security.md) |
| 查找项目资料 | [文档总览](docs/README.md) · [测试索引](tests/README.md) · [仓库指南](AGENT.md) |

## 许可

第三方组件沿用各自的许可。仓库根目录暂无统一的 `LICENSE` 文件。
