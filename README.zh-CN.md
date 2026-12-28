# DevDesk

**把行业业务做成领域服务的开发平台和运行平台。**

[English](README.md) · **简体中文**

一项行业业务，例如识别现场照片并生成日报、审核一笔费用、受理一份研发需求，在 DevDesk 中是一个领域服务。它有明确的输入输出、版本、交付条件和审批要求，由 Agent、确定性工具和人协作完成。领域服务写在领域包里，在本地的开发 Host 上完成建模、开发和验收，签名后部署到生产集群，供网站、业务系统或其他服务调用。

平台不含行业知识。它负责每个领域都需要、却很难各自做好的部分：执行调度、权限、证据、人工决定、故障恢复，以及对外部系统的扣款、发货一类操作。

- [定位](#定位)
- [从业务到生产](#从业务到生产)
- [核心抽象](#核心抽象)
- [四层架构与扩展](#四层架构与扩展)
- [运行时](#运行时)
- [架构选择](#架构选择)
- [快速开始](#快速开始)
- [开发一个领域服务](#开发一个领域服务)
- [部署到生产](#部署到生产)
- [当前状态](#当前状态)
- [仓库与文档](#仓库与文档)

## 定位

DevDesk 面向需要让 Agent 参与正式业务的团队。这类业务的结果要能交付、能追责，出错后要能查清并继续。单靠和模型对话做不到三件事：

| 问题 | DevDesk 的处理 |
|---|---|
| 模型说“已完成”，但没有证据 | 步骤的完成由测试报告、工具回执、目标系统流水或人的签署判定 |
| 执行中换了模型、提示词或流程，失败无法复盘 | 启动时冻结配置、包和契约，重试和恢复使用同一份依据 |
| 进程崩溃或请求超时后，不知道外部操作有没有发生 | 先记录意图，再执行，结果不明时按原身份核对，不盲目重发 |

它同时是两样东西：

- **开发平台。** 内置的领域接入和软件开发两个领域包，用 Agent 团队协助业务访谈、建模、编码、测试和试装。也可以不用它们，直接用 SDK 写包。
- **运行平台。** 同一个可执行文件以集群方式运行，受理业务请求，在节点故障时接管，并管理版本灰度和外部业务事务。

它不是通用的聊天应用，也不提供某个行业的现成业务规则。

## 从业务到生产

```mermaid
flowchart LR
  subgraph Dev["开发 Host"]
    A["访谈与建模"] --> B["签定需求"] --> C["开发与测试"] --> D["试装与验收"]
  end
  D --> E["签名 ZIP"] --> F["预检"]
  subgraph Prod["生产集群"]
    G["分发与灰度"] --> H["受理业务请求"]
  end
  F --> G
  H -.->|"获准导出的失败与反馈"| A
```

1. **访谈与建模。** 业务人员用自然语言和真实材料说明业务，确认可读的规则、流程和例子。
2. **开发与测试。** 把规则写成服务契约和处理器，需要多岗位协作时加上工作流、岗位和技能。
3. **试装与验收。** 在隔离环境中用真实材料验证，由业务人员签署。
4. **签名与预检。** 用目标环境的能力和授权核对签名包，缺少的能力在部署前就报出来。
5. **分发与灰度。** 新版本先预备，执行节点就绪后按比例切换。已受理的请求继续使用原版本。
6. **回流。** 生产中获准导出的失败记录回到开发侧，作为改进岗位技能、流程或平台的依据。

## 核心抽象

```mermaid
flowchart TB
  Pkg["领域包<br/>签名 ZIP"] -->|"声明"| Svc["领域服务<br/>契约 + 整数版本"]
  Svc -->|"受理"| Req["服务请求<br/>request_id"]
  Req -->|"逐步推进"| H["处理器<br/>(输入, state, receipt) → (state, effect)"]
  H -->|"文件、材料、完成"| Out["交付"]
  H -->|"interaction"| Person["人的答复或审批"]
  H -->|"transaction"| Biz["外部业务操作"]
  H -->|"workflow"| WF["工作流"]
  WF --> Team["岗位 + 能力 = Agent<br/>工具、子流程、人"]
  Team -->|"产物按 Delivery 与 Spec 检查"| Out
```

| 抽象 | 含义 |
|---|---|
| **领域包** | 发布和签名的单位。包含服务、业务对象、岗位、流程、规范、处理器和可选页面 |
| **领域服务** | 对外承诺的一项业务。契约写明输入输出、交互模式、可用操作、依赖和事务 |
| **服务请求** | 一次受理。按 `request_key` 去重，可以查询、答复、取消和取件，只有一个终态 |
| **处理器与效果** | 处理器是无状态函数，只能返回下一步想做的事。是否执行、结果如何，由平台决定并写成回执 |
| **检查点** | 每次提交后保存的可恢复状态。任何兼容的节点都能从这里继续 |
| **工作流** | 由步骤组成的有向图。步骤可以是 Agent、工具、子流程或控制步骤，由人工、规则或主管 Agent 推进 |
| **岗位、能力与 Agent** | 岗位（Role）说明职责，能力（Capability）组合模型、Harness、工具和技能，两者绑定成 Agent |
| **Delivery、Spec、Standard** | 分别规定交付物的结构、内容检查规则，以及一组固定搭配的流程与规范 |

所有配置用 `identity:revision` 引用，启动时冻结。详见[数据模型](docs/design/domain-model.md)和[术语表](docs/design/glossary.md)。

## 四层架构与扩展

| 层 | 负责 | 位置 |
|---|---|---|
| **L0 通用内核** | 项目与实体、配置、调度、Agent 会话、权限、证据、领域服务协议、存储、共享 Web 组件 | `crates/`、`kernel/core`、`web/` |
| **L1 可复用能力** | 不含业务含义的操作：文件工作区、Git 与 PR、测试执行、OCR、文档与表格处理 | `crates/engineering*`、`extensions/`、`sdk/domain/lib/materials` |
| **L2 领域服务** | 业务对象、规则、流程、处理器、交付条件 | `plugins/` 或独立仓库 |
| **L3 领域前端** | 提交、进度、复核、审批、取件 | 包内页面、外部网站、移动端 |

业务调用的方向是 L3 → L2 → L0 与按需声明的 L1。业务执行不依赖页面在线，同一服务可以没有前端，也可以有多个。

**扩展 L2** 是常见情况：写一个领域包，不需要改内核。业务规则只放在包里，包用逻辑名声明需要的能力，不写地址和凭据。

**扩展 L1** 用于缺少可复用操作的情况。能力通过带版本的接口注册，例如 `engineering.git/1`，包在 `requires.extensions` 中声明后才能使用。新能力可以编译进 Host，也可以做成独立进程的签名扩展。[`material.document/1`](extensions/material-document/README.md) 是后者的例子。

**修改 L0** 只在缺少领域中立的通用机制时才需要。内核源码禁止出现领域包名称和行业词汇，由[架构检查](scripts/check/check-architecture.sh)守护。

需要部署到生产的包不能声明 `requires.extensions`。依赖 Git 或工程容器的工作留在开发 Host。

详见[领域平台架构](docs/design/domain-platform.md)和[外部 L1 契约](docs/crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。

## 运行时

DevDesk 只有一个可执行文件 `devdesk-host`。默认启动开发 Host，`--role` 启动生产角色。

```mermaid
flowchart TB
  subgraph Dev["开发 Host · 单进程"]
    DH["工作台、工作流、Agent、试装"] --> SQ[("SQLite 与本地文件")]
  end
  subgraph Prod["生产集群"]
    App["业务应用"] --> C["Control<br/>受理、交互、发布"]
    C --> PG[("PostgreSQL")]
    C --> S3[("对象存储")]
    R["Runtime<br/>执行步骤"] --> PG
    R --> S3
    AD["Adapter<br/>派发与查单"] --> PG
    AD --> Ext["支付、库存等外部系统"]
    AG["Agent 执行端<br/>受控模型轮次"] --> C
  end
  K["共享执行内核 · crates/core"]
  DH -.-> K
  C -.-> K
  R -.-> K
  AD -.-> K
```

除常驻服务角色（`control`、`runtime`、`adapter`、`agent`）外，还提供离线运维入口 `--role preflight`（配置校验、部署预检与离线回放）、`--role migrate`（PostgreSQL 表结构升级与租户账号管理）和 `--role import-rsi`（生产证据回流）。

| | 开发 Host | 生产集群 |
|---|---|---|
| 用途 | 建模、开发、工作流与 Agent 协作、试装、验收 | 受理业务请求 |
| 状态 | SQLite，一个进程独占一个数据集 | PostgreSQL 与对象存储，进程不保留业务状态 |
| 可运行的包 | 全部领域包，可同时启用多个 | 签名包中的公开服务，不含宿主扩展 |
| 故障恢复 | 重启后从数据集继续 | 租约到期后由其他节点从检查点继续 |
| 外部业务操作 | 停在待授权 | 由 Adapter 按账本派发、查单和补偿 |

**同一个包，同一套判断。** 步骤推进、能力校验、错误分类和事务裁定都在 `crates/core` 中，开发 Host 和集群调用同样的代码，差异只在存储和执行权。

**执行权由数据库裁定。** 集群不引入选主协议。每个请求的执行者持有数据库租约，提交时核对执行代次、步号和写入世代（`generation`，用于防止旧节点或脑裂节点继续写入），旧节点的提交会被直接拒绝。

**外部业务操作有独立账本。** 每笔操作以业务键为唯一身份，依次经过审批、签发许可、派发和取证。需要多个系统协同时，通过 Saga 声明依赖与逆向补偿。外部目标系统需支持幂等防重、结果查询（查单）以及终止未决尝试（防止迟到请求再被执行）。

详见[运行时架构](docs/design/domain-service-runtime.md)。

## 架构选择

| 选择 | 理由 | 代价 |
|---|---|---|
| 开发用 SQLite 单进程，生产用 PostgreSQL 多角色 | 开发不需要准备数据库，生产可以换节点 | 两套存储适配，用同包对照测试保证行为一致 |
| 处理器无状态，只返回效果 | 平台能拦截、授权、重放和接管每一步 | 跨调用的状态要显式建模 |
| 先记意图，再执行，再核对 | 崩溃后能查清真实结果 | 每类外部操作都要定义核对方法 |
| 单一写权威，不自建共识 | 执行权判断集中在一次数据库事务里 | 换主依赖外部的数据库高可用方案 |
| 不使用跨系统两阶段提交 | 外部系统通常不支持 | 失败时靠业务补偿，不可逆操作需要人工处置 |
| 配置按修订发布，运行时冻结 | 执行、重试和审计能还原当时的依据 | 新旧版本长期并存，更新要显式采用 |
| 业务规则只放在领域包 | 同一内核承载不同行业 | 通用接口要经得起多个领域检验 |

## 快速开始

Rust 与 Node.js 的版本由 `rust-toolchain.toml` 和 `.nvmrc` 固定，Python 使用 3.13（与 CI 一致）。运行 Agent、测试和 ESM 处理器需要 Docker。

```bash
python3 -m venv .venv && .venv/bin/pip install -r scripts/check/requirements.txt
```

```bash
./scripts/dev/dev.sh --data ./data --port 4317
```

脚本构建 Web Core 与 Host，打包并启用领域接入和软件开发两个内置包，然后启动开发 Host。macOS 首次运行会安装本机开发签名，用来访问钥匙串。打开 <http://127.0.0.1:4317> 进入工作台。

使用打包好的制品时：

```bash
./devdesk-host --data ./data --web-dir ./devdesk-core-web-0.6.0
```

省略 `--web-dir` 只提供接口。模型凭据、镜像准备、远程访问和已有数据集的升级见[开发 Host 运行指南](docs/design/run-binary.md)。

## 开发一个领域服务

```bash
export DEVDESK_SDK="$PWD/sdk/domain"
sdk() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }

sdk init work-requests ./work-requests
sdk add-service intake ./work-requests
sdk check ./work-requests
sdk test ./work-requests
```

每个服务是一个目录，`service.json` 写契约，`src/handler.mjs` 写处理器。下面的服务在静默模式下直接交付，在交互模式下先请人复核：

```js
function process({ mode, input, state, receipt }) {
  const text = input.text.trim();
  if (mode === "none") {
    return { state: null, effect: { kind: "complete", files: [], result: { text, reviewed: false } } };
  }
  if (!state) {
    return {
      state: { asked: true },
      effect: { kind: "interaction", role: "reviewer", message: text, actions: ["accept", "reject"] },
    };
  }
  if (receipt.action === "reject") return { state, effect: { kind: "fail", message: "复核未通过" } };
  return { state, effect: { kind: "complete", files: [], result: { text, reviewed: true } } };
}

export const handlers = { "work-requests.intake.process": process };
```

对应的契约要在 `modes` 中加入 `interactive`，在 `interactions` 中声明复核人的动作和答复格式，并在 `output_schema` 中加入 `reviewed`。等待答复期间不占用进程，答复到达后带着 `receipt` 再次调用处理器。

| 包内位置 | 内容 |
|---|---|
| `domain.json` | 包标识、版本、依赖的接口与扩展 |
| `services/<服务>/` | 契约、处理器、样例和测试 |
| `shared/` | 多个服务共用的代码 |
| `entity-types/`、`catalog/` | 业务对象、岗位、技能、流程、交付和规范 |
| `ui/`、`web/` | 可选的自带页面 |

连接正在运行的开发 Host 做热加载：

```bash
sdk dev ./work-requests --url http://127.0.0.1:4317 --watch
```

构建并签名：

```bash
sdk keygen --out-private ./publisher.pem --out-public ./publisher.pub
sdk build ./work-requests --out ./work-requests.zip --sign-key ./publisher.pem --key-id my-key --publisher "My Team"
```

私钥只留在构建端，不要提交到仓库。在工作台的「领域管理」导入 ZIP，审阅后激活，就可以在项目中试用。完整教程见[上手指南](docs/onboard/README.md)，业务方参与的接入流程见[领域接入](docs/plugins/domain-onboarding.md)。

## 部署到生产

生产环境需要 PostgreSQL、S3 兼容对象存储和提供 TLS 的网关。每个部署作用域对应一个环境、一个租户、一个项目和一个公开服务版本，多个服务可以共用进程。

**1. 校验配置与预检。** 启动前先离线检查部署配置文件，再用目标配置核对领域包的能力、信任与依赖。

```bash
./devdesk-host --role preflight --config /etc/devdesk/runtime.json --for runtime
sdk preflight ./work-requests.zip --host ./devdesk-host --target ./target.json --inventory
sdk preflight ./work-requests.zip --host ./devdesk-host --target ./target.json
```

**2. 启动角色。** 每个角色使用独立的私有配置文件（权限 `0600`）。文件中的并发、配额、令牌、发布公钥和停滞门槛仅为初始值，运行后可[在线修改](docs/runtime/operations.md#配置变更)；路由、目标和依赖等规则[在首次启动后固定](docs/runtime/deployment.md#配置文件与现行规则)，需提前确认。执行 ESM 处理器的节点需要容器运行时和预先拉取的处理器镜像。在 Linux 上可按[安装步骤](docs/runtime/deployment.md#在-linux-上安装)使用随附的 systemd 单元。

```bash
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/control.json ./devdesk-host --role control --port 4318
```

```bash
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/runtime.json ./devdesk-host --role runtime
```

服务使用 Saga 外部事务时，另行启动持有外部系统凭据的 `--role adapter`；包含受控 Agent 步骤时，另行启动 `--role agent` 执行端。

**3. 提交请求。** 调用方用稳定的 `request_key` 提交，断线后用同一个键取回原结果。

```bash
curl -fsS http://127.0.0.1:4318/rpc \
  -H "Authorization: Bearer $REQUESTER_TOKEN" -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","id":1,"method":"service.submit","params":{"project_id":"<项目>","service":"work-requests.intake","version":1,"request_key":"order-001","interaction_mode":"none","input":{"text":"hello"}}}'
```

**4. 发布新版本。** 受管发布按“分发、预备、确认节点就绪、灰度、全量”推进。回退只影响之后的新请求，已经发生的业务操作走补偿。

| 要做的事 | 手册 |
|---|---|
| 编写配置、接入网关、部署多个服务 | [部署](docs/runtime/deployment.md) |
| 离线校验配置与查询全部字段 | [配置检查与字段表](docs/runtime/configuration.md) |
| 预检、信任方式、灰度、回退、平台升级 | [发布与升级](docs/runtime/releases.md) |
| 绑定 OCR、模型、Agent 岗位和配额 | [能力绑定](docs/runtime/capabilities.md) |
| 部署 Agent 执行端与模型网关 | [Agent 执行端](docs/runtime/agent-executor.md) |
| 接入扣款、库存等外部系统 | [业务事务](docs/runtime/transactions.md) |
| 节点接管、数据库主备切换、备份与租户账号隔离 | [存储与恢复](docs/runtime/storage-and-recovery.md) |
| 健康检查、告警、排查、离线回放、证据回流 | [日常运维](docs/runtime/operations.md) |

## 当前状态

版本 0.6.0。

- 生产集群已在本机多隔离进程、容器化 PostgreSQL 17、MinIO 与模拟业务目标环境中验证，并在 Ubuntu 24.04 arm64 虚拟机上验证了 systemd 部署与重启恢复；x86_64、独立物理机、真实商户或 ERP、跨机房切换和生产容量尚未验证，上线前须在目标环境复验。
- 领域接入和软件开发两个内置包声明了工程扩展，仅在开发 Host 运行。
- 生产集群支持通过[按租户声明独立数据库账户](docs/runtime/storage-and-recovery.md#数据库账户与租户隔离)实施行级隔离；使用单一数据库账户时仅为逻辑隔离，且对象存储及开发 Host 尚无组织级统一隔离。不同客户的生产数据建议使用独立的数据库、存储桶和密钥。
- 开发 Host 的数据不会自动转换为生产数据，已有业务上线需制定单独的数据导入方案。

## 仓库与文档

| 目录 | 内容 |
|---|---|
| `crates/` | 七个 Rust crate，依赖方向见[分层与依赖](docs/design/layers.md) |
| `kernel/`、`permissions/` | 内置配置目录、工程扩展定义和权限资产 |
| `plugins/` | 内置领域包：[领域接入](docs/plugins/domain-onboarding.md)、[软件开发](docs/plugins/software-development.md) |
| `extensions/` | 独立进程的 L1 扩展 |
| `sdk/` | 领域 SDK 与领域服务的 JavaScript 客户端 |
| `web/` | Web Core、Web SDK 与 Kit |
| `schemas/`、`sql/` | JSON Schema 契约与数据库结构 |
| `scripts/`、`tests/` | 构建、检查、运维脚本和测试 |

| 目标 | 从这里开始 |
|---|---|
| 理解设计 | [系统总览](docs/design/overview.md) |
| 开发领域服务 | [上手指南](docs/onboard/README.md) · [SDK 参考](docs/sdk/README.md) |
| 部署和运维 | [运行时手册](docs/runtime/README.md) |
| 从外部系统调用 | [领域服务接入参考](docs/design/reference/domain-service-api.md) |
| 参与内核开发 | [仓库指南](AGENT.md) · [Crates 手册](docs/crates/README.md) · [测试索引](tests/README.md) |
| 全部文档 | [文档首页](docs/README.md) |

常用的构建与检查命令：

```bash
cargo test --workspace --locked
./scripts/check/check-style.sh
./scripts/release/package.sh host web sdk
```

发行制品写入 `dist/`。完整的本地检查入口是 `./scripts/check/check.sh`，前置条件见[测试索引](tests/README.md)。

## 许可

第三方组件沿用各自的许可。仓库根目录暂无统一的 `LICENSE` 文件。
