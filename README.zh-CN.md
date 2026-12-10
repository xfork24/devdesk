<div align="center">

# DevDesk

**一个本地优先的工作台，用 Agent 自主调度构建黑灯工厂。**

`software-development` 插件实现了**软件开发「黑灯工厂」**：团队主管 Agent 可以自主协调需求分析、
设计、实现、测试、独立评审和交付，将需求持续推进到 PR 合入。DevDesk 核验工作区 checkpoint、
真实测试运行、独立评审结论和远端合入回执，并在工作流要求人工决定时暂停等待。

![Version](https://img.shields.io/badge/version-v0.6.0-365c49?style=flat-square)
![Rust](https://img.shields.io/badge/Rust-1.99.1-365c49?style=flat-square)
![Node](https://img.shields.io/badge/Node-24-365c49?style=flat-square)
![Protocol](https://img.shields.io/badge/protocol-JSON--RPC%202.0%20%C2%B7%20SSE-365c49?style=flat-square)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%C2%B7%20Linux-365c49?style=flat-square)

[English](README.md) | **简体中文**

[总览](#总览) · [快速开始](#快速开始) · [部署形态](#部署形态) · [系统架构](#系统架构) · [深入功能](#深入功能) · [协议与 Agent 面](#协议与-agent-面) · [文档](#文档)

</div>

---

一个 DevDesk Host 可以同时运行多个领域。**L0 Host 与 Web Core** 提供流程引擎、本地存储、权限和浏览器外壳。
**L1 宿主扩展**提供 Git、测试和文件工作区等可复用能力。**L2 领域包**通过独立版本化的 ZIP 交付业务对象、
流程、角色、校验规则以及可选的 JavaScript 或 WASM 处理器和 React 页面。非浏览器客户端可通过
HTTP、JSON-RPC 2.0 与 SSE 使用同一 Host。

## 总览

| 能力 | 说明 |
| :--- | :--- |
| **多领域工作台** | 一个 Rust Host 可同时运行软件开发、电商等领域，各标签页独立选择领域与项目。 |
| **可安装的领域插件** | 业务目录、沙箱处理器与 React 页面以带逐文件 SHA-256 的确定性 ZIP 发布；运行时即可批量导入、激活、停用和删除，无需重新构建 Host。 |
| **基于证据的交付** | 流程门禁核验真实回执——工作区 checkpoint、Docker 实际测试、独立评审结论、远端源提交与合入回执——而非采信模型自述。 |
| **统一工作流驱动** | `agent`、`rust` 和 `manual` 三种驱动共用同一套依赖、权限、输出校验、接纳与人工来源规则。 |
| **可替换的 Agent 运行时** | Codex（`0.167.0`）、DeepSeek Harness / DSH（`0.2.2-rc.1`）、Pi（`1.6.0`）、OpenCode（`2.4.1`）、MiniMax Code / mcode（`0.7.9`）和 ZCode（`3.18.2`）均运行于 Docker 沙箱，通过岗位绑定选择模型、工具、Skill 与权限。 |
| **双层强制权限** | Harness 与 Sandbox 两层 v2 权限由 8 个固定执行后端落实；任一规则无法落实即返回 `permission_unsupported` 并阻止启动，绝不静默降级。 |
| **一套协议，多种客户端** | 浏览器与非浏览器客户端使用 HTTP、SSE 与 JSON-RPC 2.0。Agent 通过 Harness 会话调用获授权的平台、领域与外部工具。 |
| **分层存储与可追踪恢复** | 全局库 v25 和项目库 v65 支持版本化扩展账本、冷历史、终态工作包及基于操作意图的恢复。 |

## 快速开始

### 1. 启动 Host 与 Web Core

下载或构建 Host 与 Web Core 压缩包，并将对应的 `.sha256` 校验文件放在同一目录，校验解压后启动
（按实际平台替换 `aarch64-apple-darwin`）：

```bash
host_archive=devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz
web_archive=devdesk-core-web-0.6.0.tar.gz
if command -v sha256sum >/dev/null; then
  sha256sum -c "$host_archive.sha256" "$web_archive.sha256"
else
  shasum -a 256 -c "$host_archive.sha256" "$web_archive.sha256"
fi &&
  tar -xzf "$host_archive" &&
  tar -xzf "$web_archive" &&
  "./${host_archive%.tar.gz}/devdesk-host" --data ./data --web-dir "./${web_archive%.tar.gz}"
```

打开 **<http://127.0.0.1:4317>**。省略 `--data` 时默认打开或初始化 `./data`；使用 `--setup` 可在
浏览器设置页选择数据父目录；仅服务 API 客户端时省略 `--web-dir`。

空领域工作台自带内置管理员与共享视图。在「流程与规范」中，可以用 `rust` 驱动运行内置自检工作流
（`builtin-devdesk-workflow-smoke:1`），无需模型凭据即可验证回执生成与人工确认。

#### 发行制品清单

| 制品 | 内容 |
| :--- | :--- |
| `devdesk-core-host-0.6.0-<target>.tar.gz` | Rust Host 二进制、内嵌 `kernel/core` 与 `kernel/engineering` 目录及权限执行后端资产。 |
| `devdesk-core-web-0.6.0.tar.gz` | Web Core 应用、共享 `@devdesk/web-sdk` / `@devdesk/web-kit` 运行时与领域包 Schema。 |
| `devdesk-domain-sdk-0.6.0.tar.gz` | `@devdesk/domain-sdk`：CLI、Host 能力快照、Worker 引导模块、Schema、内核目录、Web `.d.ts` 与构建基线。 |
| `software-development-0.6.44.zip` | Engineering Standard v17、Feature v17 / Task v14 工作流、6 个运行处理器、测试报告器与工程工作台页面。 |
| `ecommerce-outbound-0.1.18.zip` | 下单、库房操作、物流配送流程、13 个处理器与履约工作台页面（不依赖任何工程扩展）。 |

> `devdesk-core-host` / `devdesk-core-web` 中的 `core` 指**领域无关的核心发行版**，不是
> `devdesk-core` 这个 Rust crate。

### 2. 安装并运行领域插件

启用内置领域包或使用 ESM Worker 的领域包前，在 Host 的 Docker 引擎中拉取固定的 Node Worker 镜像。WASM 领域处理器在 Host 内运行。

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

打开「领域管理」，导入 ZIP，核对签名与申报权限，确认安装后激活。多个领域可以同时启用，在各标签页用领域切换器选择工作台。

- **软件开发插件（`software-development-0.6.44.zip`）**：
  1. 在「设置 → GitHub 连接」核验 GitHub 认证，再通过「打开 GitHub 项目」接入仓库并选定主分支。
  2. 配置模型凭据、准备 Harness/Sandbox，并在项目设置核对 Engineering Standard v17 的岗位绑定与测试识别结果（可选择 `agent`、`rust` 或 `manual` 调度）。
  3. 创建 Feature 并填写需求，在「执行与交付」启动流程；在配置的人工节点确认确切版本，跟踪源发布、回归测试、PR 合入与本地同步回执。见[软件开发插件指南](docs/plugins/software-development.md)。
- **电商出库插件（`ecommerce-outbound-0.1.18.zip`）**：
  1. 按标题创建店铺项目（无需 Git 仓库或工程扩展）。
  2. 在「履约设置」配置仓库、承运商与库存商品，在「履约工作台」录入订单并推进下单、库房处理和物流配送流程。见[电商出库插件指南](docs/plugins/ecommerce-outbound.md)。

### 3. 开发自己的领域插件

使用发行版 **领域 SDK**（`devdesk-domain-sdk-0.6.0.tar.gz`），无需克隆本仓库即可初始化、校验并构建
独立的领域包 ZIP：

- 按 [15 分钟快速上手](docs/onboard/quickstart.md) 与 [领域插件上手指南](docs/onboard/README.md) 完成首个处理器与页面。
- 查阅 [领域开发 SDK 文档](docs/sdk/README.md) 了解内核 SDK 契约、`devdesk-domain` CLI、Worker 运行时与前端构建工具链。
- [电商出库插件](docs/plugins/ecommerce-outbound.md)是仅使用 L0 的 L2 示例。[软件开发插件](docs/plugins/software-development.md)展示 L2 如何采用 L1 的 Git 和测试扩展。
- 新建工程类领域时，可在 `requires.extensions` 声明 `engineering.git/1` 和 `engineering.tests/1`，把自己的流程、交付标准和页面放在 L2。新增宿主能力时再开发 L1。已有的 HTTP、OpenAPI 和 MCP 接入可以通过 L2 模板配置。参见[接入新领域时改哪一层](docs/design/domain-platform.md#接入新领域时改哪一层)。

### 4. 从源码构建与验证

仓库在 `rust-toolchain.toml`（**Rust 1.99.1**）、`.nvmrc`（**Node 24**）与 `.python-version`
（本地 **Python 3.12**，CI Rust 作业使用 Python 3.13）中固定了工具链版本。

```bash
# 本地开发启动（补齐前端依赖、构建 Web Core 与 debug Host，macOS 自动签名）
./scripts/dev/dev.sh --data ./data --port 4317

# 按目标构建独立发行制品到 dist/（附带 .sha256）
./scripts/release/package.sh host
./scripts/release/package.sh web
./scripts/release/package.sh sdk
./scripts/release/package.sh software-development
./scripts/release/package.sh ecommerce-outbound
```

Host 默认使用体积优先配置（`host --profile speed` 启用速度优化，`host --profile symbols` 保留诊断
符号），且不依赖 Node、Web 产物或插件源码。macOS 如需访问系统钥匙串，构建前请配置稳定签名身份，见
[macOS 签名与钥匙串](docs/crates/devdesk-adapters/signing-and-keychain.md)。

```bash
# 运行完整本地回归套件（需 Docker 与 Playwright Chromium）
python3 -m venv .venv
source .venv/bin/activate
python3 -m pip install -r scripts/check/requirements.txt
npm --prefix web ci
(cd web && npx playwright install chromium)
./scripts/check/check.sh
```

## 部署形态

| 形态 | 数据与进程 | 访问与安全 |
| :--- | :--- | :--- |
| **本地（默认）** | Host 独占数据集（`./data`）及按需启动的 Docker worker | 仅 loopback（`127.0.0.1:4317`），本地免密会话 |
| **远程** | Host 所在机器采用相同布局；Git、Docker 与凭据均留在 Host 侧 | 必须设置 `DEVDESK_ACCESS_TOKEN`（32–512 个可打印无空格 ASCII 字符）；HTTPS 反向代理或监听 `0.0.0.0`/`::` 时须指定 `--public-url` |

```bash
# 先导出 DEVDESK_ACCESS_TOKEN，再在制品解压目录执行：
"./${host_archive%.tar.gz}/devdesk-host" --host 192.168.1.10 --port 4317 --data ./data \
  --web-dir "./${web_archive%.tar.gz}"
```

在启用 AppArmor 的 Linux 上，受限嵌套沙箱（`docker-nested-v1`）需先安装 DevDesk 命名 AppArmor 策略
（`devdesk-harness-v1`）：

```bash
./devdesk-host sandbox-policy --print
./devdesk-host sandbox-policy --check
sudo ./devdesk-host sandbox-policy --install
```

HTTPS 反向代理、Ollama 容器回环配置与故障排查见[运行与部署指南](docs/design/run-binary.md)。

## 系统架构

| 层 | 职责 | 源码位置 |
| --- | --- | --- |
| **L0 · 通用内核** | 项目状态、配置修订、工作流调度、证据、权限、Agent/Harness 会话、存储和浏览器外壳。 | `crates/{domain,spi,core,adapters,host}/`、`kernel/core/`、`sql/`、`web/src/core/` |
| **L1 · 宿主扩展** | `core.workspace/1` 通用文件工作区、`engineering.git/1` Git 和 GitHub PR、`engineering.tests/1` 测试执行，以及独立注册的外部扩展进程。 | `crates/engineering/`、`crates/engineering-adapters/`、`kernel/engineering/`、`crates/adapters/src/extensions/` |
| **L2 · 领域包** | 业务对象、角色、流程、交付标准、集成模板、Worker 和可选页面。 | `plugins/software-development/`、`plugins/ecommerce-outbound/` |

`sdk/domain/` 的领域 SDK 可以独立校验和构建 L2 ZIP。默认 Host 装配工程扩展。用
`--no-default-features` 构建 `devdesk-host` 可省去工程依赖，仍提供 `core.workspace/1`。
参见[领域平台架构](docs/design/domain-platform.md)。

### 客户端、Host 与存储

```mermaid
flowchart TB
    P["领域插件 ZIP"] -->|导入| W["浏览器<br/>Web Core 与领域页面"]
    B["解压后的 Web Core"] -->|--web-dir| API
    W <-->|HTTP、JSON-RPC 2.0 与 SSE| API
    N["非浏览器客户端"] <-->|JSON-RPC 2.0 与 SSE| API

    subgraph H["DevDesk Host 进程"]
        API["HTTP 与 SSE 入口<br/>认证、Origin 与 CSRF 校验"]
        WS["工作台路由<br/>项目作用域与领域代次"]
        S["后台调度器<br/>9 阶段调度循环"]
        Pkg["领域包适配器"]
        C["Core 引擎<br/>派发、规则与 OCC 提交"]
        A["存储与执行适配器"]
        API --> WS
        S --> WS
        WS -->|领域包 RPC 与静态资源| Pkg
        WS -->|应用命令与查询| C
        C -->|端口| A
    end

    Pkg --> R[("领域包登记库<br/>ZIP、启用版本与各领域代次")]
    A --> G[("全局数据库<br/>目录、设置与全局讨论")]
    A --> E[("项目目录<br/>项目库、正文、归档与仓库")]
```

### 执行与外部服务

```mermaid
flowchart LR
    Pkg["领域包<br/>适配器"] <-->|"ESM 走标准输入输出或使用 WASM ABI v1"| D["领域处理器<br/>Docker ESM 或进程内 WASM"]
    A["执行<br/>适配器"] <-->|Harness 协议与 MCP 桥| K["Agent Harness<br/>Docker worker"]
    K <-->|模型 API| M["模型服务商"]
    A <-->|封存测试与回执| T["项目测试<br/>Docker worker"]
    A <-->|Git 与 Pull Request| R["Git 远端与 GitHub"]
    A <-->|NDJSON RPC| X["外部 L1 扩展"]
    A -->|凭据访问| V["macOS 钥匙串 / Linux Secret Service"]
```

### Rust Workspace 与分层依赖

```mermaid
flowchart TD
    H["devdesk-host<br/>HTTP/SSE、CLI、项目路由、调度与装配"]
    EA["devdesk-engineering-adapters<br/>CliGit、CommandTests、GitHubPullRequests 与钩子"]
    E["devdesk-engineering<br/>engineering.git/1 与 engineering.tests/1 描述符"]
    A["devdesk-adapters<br/>SQLite、归档、Docker、6 种 Harness、OAuth、领域包"]
    C["devdesk-core<br/>引擎、工作流、OCC、扩展注册表与端口 trait"]
    D["devdesk-domain<br/>纯业务类型、源合同与校验"]
    H --> EA
    H --> E
    H --> A
    H --> C
    H --> D
    EA --> E
    EA --> A
    EA --> C
    EA --> D
    E --> C
    E --> D
    A -->|实现端口| C
    A --> D
    C --> SPI["devdesk-spi<br/>领域协议、RPC 与扩展契约"]
    C --> D
    SPI --> D
```

`scripts/check/check-architecture.sh` 强制守护上述编译期 DAG：保持 `devdesk-domain` 零 I/O、零时钟、
零环境访问，阻止 `devdesk-host` 直接修改业务状态，并确保内核生产代码零领域包引用、零工程词汇泄漏。

## 深入功能

### 领域包、内核目录与扩展组

- **内嵌内核目录**。Host 内嵌 `kernel/core/` 通用配置。工程工具向声明相应 L1 组的领域包开放。见[内核目录文档](docs/kernel/README.md)。
- **版本化领域 ZIP（`plugins/` 与 `sdk/domain/`）**：采用清单格式 `2` 与领域协议 `3`，打包不可变 `configurations/`、可选的 ESM 或 WASM `runtime/` 处理器和 `ui/` 贡献。ESM 使用只读、禁网的常驻 Docker Worker 池，WASM 在 Host 内按内存和执行预算运行。
- **生命周期控制**。每个启用的领域保有一个活动版本和自己的代次。激活、停用或升级一个领域时，其他领域继续运行。停用保留安装包，删除包保留项目数据与历史。参见[领域包生命周期](docs/design/domain-platform.md#安装激活和版本)。

### Web Core、`@devdesk/web-sdk` 与 `@devdesk/web-kit`

Web Core（`web/src/core/`）默认在隔离 iframe 中加载领域页面。页面通过 `MessageChannel` 使用共享 SDK
接口，Host 按页面、清单声明与项目归属授权资源和 RPC。持有当前受信任签名的包可显式申请内联。
Web SDK 与 Kit 仍由 Web Core 作为共享模块交付。

- `@devdesk/web-sdk`（`sdk: 1`）提供 `DomainLayout`、`useDomain()`（含 `epoch`、`project`、`route`、带作用域的 `request`/`invoke`、`events`、`streamGeneration`）、`ProjectSelector`、`DomainStorageSection`、`ActionFeedback`、`QueryCache` 与运行事件失效订阅。
- `@devdesk/web-kit`（`kit: "0.6"`）提供可复用配置编辑器、`WorkflowManager`、`WorkflowInstanceView`、`RoleConversation`、`AgentCatalog`、`PermissionResources`、`Integrations`、`CallHistory` 与 `WorkbenchSettings`。
- `scripts/check/check-web-boundaries.mjs` 与 `sdk/domain/eslint.mjs` 强制执行三层单向依赖（`core` → `kit` → `sdk`）及 Web Core 与插件间零越界引用。见[Web 前端文档](docs/web/README.md)。

### 工作流、驱动与证据门禁

步骤通过具名输入/输出端口建立显式数据依赖，由 `Delivery`、`Spec` 与 `Standard` 固定格式、内容与规范
闭包。`manual`、`rust`、`agent` 三种驱动共享同一套就绪判断、预算（`max_turns: 8`、`timeout_seconds: 300`、
`retry_limit: 5`）、显式 `time_limits`、接纳与完成规则。

```mermaid
flowchart TD
    R["Agent 返回结构化结果"] --> V{"校验结果状态"}
    V -->|needs_input| I["waiting_input"]
    V -->|self_repair| S{"是否允许修复？"}
    S -->|是| N["在原会话中<br/>启动下一轮"]
    N --> R
    S -->|否| M["交由经理核对"]
    V -->|needs_manager| M
    V -->|blocked 或状态无效| F["记录失败"]
    V -->|completed| O{"输出是否有效？"}
    O -->|否| F
    O -->|是| H{"是否需要人工确认？"}
    H -->|是| C["waiting_confirmation"]
    H -->|否| A["awaiting_acceptance"]
    C -->|批准且通过接纳| D["步骤完成"]
    A -->|通过接纳| D
    D --> X["检查下游就绪<br/>及工作流完成条件"]
```

领域包可通过 `operation_evidence` 声明自定义交付门禁。在 `software-development` 中，
`software-development.delivery.authorize` 强制核对版本绑定的评审结论、封存的独立 Red/Green 测试、
项目回归、精确源发布、主线人工审批与同步后的 PR 合入回执，并在 `delivery_conflict` 时由架构师规划
返工范围。见[工作流架构](docs/design/workflow.md)与[软件开发插件](docs/plugins/software-development.md)。

### 权限、凭据与沙箱

每次执行必须同时满足 Harness 与 Sandbox 两层 v2 权限 Profile，由 8 个固定执行后端落实
（`docker-default-v1`、`docker-nested-v1`、`codex-native-v1`、`dsh-native-v1`、`pi-extension-v1`、
`opencode-plugin-v1`、`mcode-hooks-v1`、`zcode-hooks-v1`）。保存的 API Key 与 OAuth 令牌存入系统
凭据库（macOS 由签名 `devdesk-host` 直接访问钥匙串；Linux 使用 `secret-tool` / Secret Service），
配置中只保留不透明引用。注意默认全权限绑定以整个 Harness 容器为单一信任范围。见[权限与凭据](docs/design/security.md)
与[权限与执行后端](docs/kernel/permissions-and-backends.md)。

### 数据、分层存储、并发与恢复

Host 默认以 `./data` 为数据父目录：核心数据库、凭据与领域包登记库位于 `data/core/`，各领域项目位于
`data/<domain-id>/projects/<project-id>/`（亦可在「设置 → 数据与运行」为领域指定外部父目录，受 Host
独占锁与单项目锁保护）。

- **数据库基线与兼容性**。全局库为 **v25**，支持用 `devdesk-host storage upgrade-global` 从 v24 离线升级。项目库与全局讨论库为 **v65**。Host 在写入前拒绝 v64 及更旧版本。保留并归档原目录，再使用空目录初始化。 [存储与恢复](docs/design/data-and-recovery.md#sqlite-基线与数据目录布局)
- **通用扩展账本**。L0 通过 `extension_operations`、`extension_resources` 与 `extension_state` 持久化版本化的操作、资源和状态。工程扩展用这些表保存仓库操作、Worktree 和代码版本。
- **分层存储**：热 SQLite 状态配合内容寻址 `payloads/`、冷历史 gzip 块归档（`history_archive`）、终态不可变工作包（`feature_pack`）、7 天只读缓存（`feature_cache`）、一次性投影（`feature_projection`）以及永久清除（`domain.entity.purge`）。
- **并发与先记录意图恢复**：写命令携带 `command_id` 与预期版本，在 `resource_versions` 短事务内原子核对；外部操作先落盘意图再在事务外执行，重启后按原操作核对回执。见[数据、并发与恢复](docs/design/data-and-recovery.md)。

### 质量与限制

五层测试体系（领域/核心单测、适配器存储与协议测试、HTTP 与 Playwright E2E、Docker 原生协议验收、
专用资源真实工程验收）各司其职，不以替身结果替代真实验收。100 活跃前端容量目标与门禁见
[并发验收合同](docs/plans/single-host-concurrency/ACCEPTANCE.md)。见[质量与限制](docs/design/quality-and-limits.md)。

## 协议与 Agent 面

| 路由 | 作用 | 关键约束 |
| :--- | :--- | :--- |
| `GET /connection` | 探测产品名、协议版本与认证要求 | 允许跨源探测，不签发会话 |
| `POST /session` | 用连接密钥换取会话 Cookie | `HttpOnly`、`SameSite=Strict`；密钥不进入 URL |
| `POST /rpc` | 执行应用命令与查询 | JSON-RPC 2.0（4 MiB 上限），必须带 `id`；不支持 batch/notification |
| `GET /oauth/integrations/callback` | 外部集成 OAuth 授权回调 | PKCE S256 状态校验 |
| `GET /events` | 项目/配置 SSE 事件流 | 显式作用域；每浏览器源 4 连接上限（超额返回 `stream-deferred`） |
| `GET /domain-events` | 领域目录 SSE 事件流 | 报告目录时钟及各已启用领域的代次 |
| `GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` | 读取同源领域资源 | 校验会话及目标领域版本 |
| `GET /domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}` | 加载隔离领域页面 | 校验资产令牌，返回独立 CSP |
| `GET /sandbox-assets/{asset_token}/{*path}` | 读取隔离页面资产 | 仅提供令牌授权的资源 |
| `GET /artifacts/{id}` | 读取经摘要校验的项目产物 | 需传 `project_id`（领域项目另需 `domain_epoch`） |
| `GET /capabilities` | 查询协议、扩展组、处理器与生命周期 | 能力声明不代表真实验收已通过 |
| `POST /setup` | 打开或初始化数据集 | 需要原 Host 实例 ID 与生命周期版本 |
| `POST /shutdown` | 请求优雅停机 | 需要可信用户来源与生命周期前置条件 |

Agent 使用获授权的工具。平台工具、领域工具
（`implementation: "domain"`）、Harness 原生工具、外部 HTTP/MCP 工具与只读经验工具
（`agent.experience.*`）均受 Capability 绑定、会话/轮次身份与冻结权限严格门控。见[工具与接口](docs/design/interfaces.md)、
[RPC 与 SSE 参考](docs/design/reference/rpc.md)及[平台工具与内部原语](docs/design/reference/tools-and-primitives.md)。

## 文档

全部项目文档组织在 [docs/README.md](docs/README.md) 下的**七个独立主题目录**中：

| 目录 | 覆盖范围 | 推荐入口 |
| :--- | :--- | :--- |
| `docs/design/` | 领域无关的系统架构、运行机制、存储恢复、安全、运行指南与协议参考 | [架构设计目录](docs/design/README.md) · [系统总览](docs/design/overview.md) · [运行指南](docs/design/run-binary.md) |
| `docs/crates/` | 六个 Rust workspace crate 的代码手册、调用链、测试与 Rust 规范 | [Crates 手册](docs/crates/README.md) · [跨模块调用链](docs/crates/execution-flows.md) · [Rust 规范](docs/crates/standards/rust.md) |
| `docs/onboard/` | 面向领域插件开发者的端到端上手与发布实战 | [上手导览](docs/onboard/README.md) · [15 分钟快速上手](docs/onboard/quickstart.md) |
| `docs/kernel/` | 内嵌 `kernel/core`、`kernel/engineering` 目录及 8 个权限执行后端 | [内核目录文档](docs/kernel/README.md) · [核心目录](docs/kernel/core-catalog.md) · [权限与后端](docs/kernel/permissions-and-backends.md) |
| `docs/sdk/` | `@devdesk/domain-sdk` 契约、CLI、确定性打包、Worker 运行时与前端工具链 | [SDK 文档](docs/sdk/README.md) · [内核 SDK 契约](docs/sdk/kernel-sdk.md) · [CLI 与打包](docs/sdk/cli-and-packaging.md) |
| `docs/plugins/` | 内置 `software-development`（0.6.44）与 `ecommerce-outbound`（0.1.18）插件 | [插件总览](docs/plugins/README.md) · [软件开发插件](docs/plugins/software-development.md) · [电商出库插件](docs/plugins/ecommerce-outbound.md) |
| `docs/web/` | Web Core 外壳、`@devdesk/web-sdk`、`@devdesk/web-kit`、构建打包与前端规范 | [Web 文档](docs/web/README.md) · [Core 工作台](docs/web/core-workbench.md) · [构建与规范](docs/web/build-and-standards.md) |

其他仓库级索引：[仓库开发指南（AGENT.md）](AGENT.md) · [测试索引](tests/README.md) · [脚本索引](scripts/README.md) · [SQLite 基线](sql/README.md) · [JSON Schema](schemas/README.md) · [术语表](docs/design/glossary.md) · [计划归档](docs/plans/README.md) · [性能基准](docs/benchmarks/README.md)。

## 许可

仓库目前未提供根级 `LICENSE` 文件。第三方组件的许可随依赖或权限资产保留——例如
`permissions/backends/docker/upstream/` 下的 Moby seccomp 与 AppArmor 基线，OpenAI Codex CLI
（`Apache-2.0`）和 DeepSeek Harness（`MIT`）的 Harness 定义。
