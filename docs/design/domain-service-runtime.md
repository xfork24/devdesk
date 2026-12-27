# DevDesk 领域服务架构与使用说明书

**适用版本**　`codex/domain-service-runtime` 分支，2026-12-27。基线 `92b3ada2c` 和[增强计划](../plans/domain-service-runtime-enhancement/PLAN.md)的分支初验范围。单库、单服务与旧交易协议仍可使用。启用增强配置前请按对应指南核验依赖。

**本地继续做研发，集群运行通过能力检查的领域服务。** 领域接入和软件开发仍由本地 Host 承担。可以将同一个业务 ZIP 交给不同环境执行，前提是部署提供了包需要的操作、授权、数据和外部能力。开发数据不会随包自动迁移。

**增强功能入口**　[双态执行与签名包预检](../plans/domain-service-runtime-enhancement/KERNEL.md) · [事务适配器与 Saga](../plans/domain-service-runtime-enhancement/TRANSACTIONS.md) · [多服务部署](../plans/domain-service-runtime-enhancement/DIRECTORY.md) · [账本迁移](../plans/domain-service-runtime-enhancement/STORAGE.md) · [运行监控、交接与恢复](../plans/domain-service-runtime-enhancement/OPERATIONS.md)

| 我想做什么 | 从哪里开始 |
|---|---|
| 在本地开发，判断包能否部署 | [运行形态与支持范围](#一运行形态与支持范围) |
| 从本地构建到第一次集群调用 | [部署与使用](#三部署与使用) |
| 配置 OCR、模型和工具 | [能力绑定](#四能力绑定) |
| 查一笔业务的进度及接管依据 | [持久化与跨实例恢复](#五持久化与跨实例恢复) |
| 发现节点宕机、接管调用与恢复容量 | [宕机与网络分区](#宕机与网络分区) |
| 处理重复扣款风险、部分失败与退款 | [业务事务](#六业务事务)和[故障处置](#七故障处置) |
| 做发布回退、RSI 与验收 | [升级与证据回流](#八升级与证据回流)和[验收证据](#九验收证据) |

## 一、运行形态与支持范围

当前只有一个 `devdesk-host` 二进制。默认启动开发 Host，带 `--role` 选择集群、预检或证据导入入口。把开发 Host 监听地址改成远程地址，只会改变访问方式。它仍独占原数据集。

| 入口 | 谁使用 | 权限与职责 |
|---|---|---|
| 默认启动 | 领域分析师、研发、验收人 | 领域接入、软件开发、试装、工作流、讨论及项目数据管理 |
| `--role control` | 业务应用、审核人、运维、受信适配器 | 鉴权、受理、交互、事务命令、发布、事件、Webhook 和归档 |
| `--role runtime` | 部署方启动的执行进程 | 领取符合条件的调用，运行包处理器，提交步骤，等待时让出资源 |
| `--role adapter` | 独立受信事务执行者 | 领取到期的 Saga 操作，依照已批准的意图派发、查单、收取签名回执和补偿 |
| `--role preflight` | 开发与部署方 | 运行共享能力预检，或对已记录的检查点离线回放 |
| `--role import-rsi` | 获准导入证据的研发方 | 一次性离线导入，完成后退出 |

`devdesk-core` 是两端链接的 Rust 库。当前没有单独的 `devdesk-daemon` 命令。[启动分支](../../crates/host/src/main.rs)和[角色装配](../../crates/host/src/cluster/mod.rs)定义了实际入口。

### 本地开发是否就绪

可以继续使用 `domain-onboarding` 和 `software-development` 做本地研发。[开发态回归记录](../plans/domain-service-runtime/AGENT.md)覆盖了两个内置包的构建、领域接入证据、需求主题、业务启用、研发接单、嵌套授权、取消和四种驱动模式。这个结论限于已验证的开发路径，完整业务验收仍需按各包标准执行。生产池不承担把整套研发环境搬到集群的任务。

### 一个本地包能否原样运行

“生产适配”指执行端能识别操作、授权所需资源、实际执行、保存回执，并能在接管时核对结果。评估对象是**包中某个公开服务及其全部可达分支**。一个 ZIP 内的其他服务不会随选中的服务自动对外开放。

| 包所需能力 | 当前集群行为 | 发布前应做的检查 |
|---|---|---|
| 公开 Handler、文件、普通等待、结果 Schema | 在冻结的包上运行并验证交付 | 使用相同 ZIP 比较确认、取消、拒绝和文件内容 |
| 输入材料、OCR | 可按部署登记的候选及授权选择 | 核对区域、能力、版本、预算、凭据和核销证据 |
| 人工交互 | 支持 requester、reviewer 和契约授权的会签 | 按不同审批人计票，不能降低已声明的门槛。事务审批另行授权 |
| 嵌套服务 | 同包多层私有依赖和单层受权跨包计算 | 逐级校验角色转交和采纳。跨包子单不能独立出站或承担业务写入 |
| 工作流与 Agent | `workflow.step.dispatch` 走受控岗位、工具及交付桥 | 校验岗位、模型、工具、上下文和 Spec，不能依赖任意项目 RPC |
| 业务实体 | `state_get`、`state_put` 在集群自己的实体记录上做版本检查 | 明确生产数据来源和初始化，开发库中的实体不会随 ZIP 出现 |
| 业务事务 | 声明经验证后登记，外部执行依赖受信适配器、审批和观察者 | 验证业务键、目标防重时限、结果查询、补偿与最小权限 |
| Git、工程容器、任意宿主扩展 | 当前加载器拒绝含非空 `requires.extensions` 或缺少公开 Handler 的包 | 留在开发侧，或先提供经过验证的生产能力适配 |

[包加载器](../../crates/adapters/src/domain_packages/invocation.rs)会在加载时拒绝部分不兼容包。[执行端](../../crates/host/src/cluster/worker.rs)和[子调用](../../crates/host/src/cluster/nested.rs)还会在运行时检查具体操作。因此加载成功不能证明每条分支都可执行。

## 二、两种环境怎样共享执行内核

```mermaid
flowchart TB
  subgraph Dev[开发环境]
    D[开发 Host] --> L[本地执行适配]
    L --> DB[(SQLite 与本地文件)]
  end
  D -->|构建与签名| Z[领域 ZIP]
  Z -->|发布| C
  subgraph Cluster[生产环境]
    U[业务客户端] --> C[Control 副本]
    C --> P[(PostgreSQL)]
    C --> S[(S3 兼容对象存储)]
    R[Runtime 实例池] --> P
    R --> S
    R --> M[材料和 OCR 能力]
    X[受信业务适配器及 Agent 桥] --> C
    X --> T[外部业务系统及模型]
  end
  L -.调用.-> K[共享执行规则与事务裁定]
  R -.调用.-> K
  C -.调用.-> K
  C -->|授权证据页| D
```

- **L0** 管理调用身份、执行范围、步骤、等待、命令幂等及事务判断。开发态 [runner](../../crates/host/src/services/runner.rs)、生产态 [worker](../../crates/host/src/cluster/worker.rs) 和私有子调用都调用 [`reduce`](../../crates/core/src/service_runtime/continuation.rs)。
- **L1** 通过适配器提供模型、材料、工程或外部系统能力。Rust Host 装配具体实现。模型网络、凭据和数据存储由环境控制。
- **L2** 在领域包内声明服务、输入输出、岗位、处理器、事务与依赖，依据业务规则提出下一步操作。
- **L3** 是本地工作台、集群管理页和外部业务应用。它们通过授权接口发命令和读取事实。

一次调用以 `request_id` 标识。处理器接收冻结输入、文件引用、上一步 `state` 和可信 `receipt`，返回下一份状态和待执行的 `effect`。内核在提交前后核对项目、调用、包、契约、节点、代次、输入、交互模式和步号。外部 I/O 放在短事务之外，实际结果由受信端口提供。成功提交后才能使用新的步号和状态。

**无状态约束执行实例。** 调用内状态放入检查点，库存、订单等跨调用状态归属业务库或外部系统。处理器不能依赖上一次请求留在内存中的变量、某台机器的目录或尚未登记的临时文件。共享内核保证两端采用共同的步骤规则，访问具体资源的适配器各自负责持久化、授权和恢复。

**共享范围。** [共享内核](../../crates/core/src/service_runtime/decision.rs)按冻结输入、已核对事实与操作类别区分技术退避、查证、停止、补偿与结案。宿主负责取得事实、验证执行权和原子提交。旧包保留兼容路径。新增服务应显式声明 `resources.execution_v1`，在签名后对每个公开入口用目标能力快照运行[同一校验器](../plans/domain-service-runtime-enhancement/KERNEL.md)。

## 三、部署与使用

### 1. 在开发机上启动和构建

在仓库根目录构建。示例使用独立的空目录，已有用户可沿用自己的数据根。完整开发环境另按[运行指南](run-binary.md)准备工作台、Docker、模型与凭据。

```sh
cargo build --locked -p devdesk-host
DEV_DATA="$(mktemp -d)"
./target/debug/devdesk-host --data "$DEV_DATA" --port 4317
```

使用工作台时追加 `--web-dir` 指向构建好的 Web Core。先用领域接入明确需求及验收标准，由软件开发包完成实现，再按[领域开发指南](../onboard/README.md)试装和验收。停止或重启开发 Host 时保留数据根目录。

以下命令适用于已准备好构建资源的独立领域源码目录。`DOMAIN_SRC`、`OUT` 和签名参数由发布人提供。需要前端构建或额外资源的包优先采用包内构建脚本。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" check "$DOMAIN_SRC"
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" build "$DOMAIN_SRC" \
  --out "$OUT/service.zip" --sign-key "$SIGNING_KEY" \
  --key-id "$KEY_ID" --publisher "$PUBLISHER"
shasum -a 256 "$OUT/service.zip"
```

签名私钥仅在构建端使用。保存最终 ZIP、摘要、验收依据与发布者身份。生产端配置受信公钥。详见[打包命令](../sdk/cli-and-packaging.md)。

### 2. 从本地切换到集群

| 准备项 | 开发态 | 当前集群需要额外准备 |
|---|---|---|
| 结构化数据 | SQLite，数据集独占 | PostgreSQL 写端点、数据库账号、运行时表和写入世代。初验使用 PostgreSQL 17 |
| 文件正文 | 项目目录及内容寻址文件 | S3 兼容桶、读写权限、对象校验与备份。初验使用 MinIO，可另配 `mirror` |
| 运行配置 | 项目、领域包登记和本地凭据 | 独立的 Control 与 Runtime 私有配置、包副本、节点网络和权限 |
| 模型及外部操作 | 本机 Harness、材料能力、开发凭据 | 候选能力、连接授权、Agent 桥、业务适配器、审批人与观察者 |
| 业务初始数据 | 开发项目库和试验材料 | 从业务权威系统导入或连接，核对主键、版本、余额、在途事项和文件摘要 |

**新环境首次上线**可以使用空的运行时数据库和桶，前提是业务允许从空状态开始。**承接已有业务**时，先停止原入口接受新写入，盘点未决调用与外部流水，在旧环境结清或制定经验证的迁移方案。导入后比对业务键、防重记录、余额和文件，再切流。当前没有把本地 SQLite、工作流会话与在途调用一键转换为集群检查点的工具。不得通过复制 SQLite 或重放全部历史请求来初始化生产业务。

### 3. 准备 ZIP 并启动服务

1. 按[运行手册的配置样例](../plans/domain-service-runtime/RUNBOOK.md#启动与身份)准备两个普通 JSON 文件。Unix 下使用 `0600`，避免符号链接。每个作用域由 `namespace + tenant` 定位，绑定一个项目、公开服务和契约版本。首次基础包由各进程的 `packages` 映射从本机读取，键为 ZIP 摘要，值为本机绝对路径。路径可不同，字节必须匹配。
2. 在隔离的新库中，仅允许首个 Control 使用 `bootstrap=true` 初始化。随后关闭该开关。全部副本使用相同的作用域和当前 `generation`。Control 持有角色令牌映射。Runtime 不带 Control 的 `tokens`、Webhook 密钥及网页根目录。需要多个执行实例时，在各节点分别启动进程。
3. 只在受保护的网络使用数据库连接。当前 PostgreSQL 客户端使用 `NoTls`，跨机需安全隧道或代理。Control 监听回环地址，对外由网关提供 TLS、限流和负载均衡。不要把任何凭据放进 ZIP、日志或事件。

分别在两个终端运行，变量指向各自机器上的文件。

```sh
DEVDESK_CLUSTER_CONFIG="$CONTROL_CONFIG" ./target/debug/devdesk-host --role control --port 4318
```

```sh
DEVDESK_CLUSTER_CONFIG="$RUNTIME_CONFIG" ./target/debug/devdesk-host --role runtime
```

`GET /health` 返回 200 只证明 Control 能在当前世代打开权威事务。还应检查节点上报、可用包、对象存储与业务探针。配置 `web_root` 后可访问 `/cluster.html` 查看调用、时间线、文件摘要及归档状态。

### 4. 分发后续版本

| 方式 | 如何取得 ZIP | 适用范围 |
|---|---|---|
| 固定包 | 部署工具分发 ZIP，登记 `digest` 与 `packages`。严格部署使用受信签名或 `strict_trust=true` 配合 `authorized_digests`，支持实时撤销 | 首次启动、隔离验证和固定部署 |
| 受管发布 | 管理员通过 `POST /release` 的 `distribute` 提交摘要与 Base64 编码的签名 ZIP。Control 校验后把 ZIP 放入对象存储，PostgreSQL 登记 `release_package` 回执 | 已准备基础包、信任策略和 `managed_release=true` 的部署 |

固定包路径用[包加载器](../../crates/adapters/src/domain_packages/invocation.rs)检查字节摘要及服务契约。[启动逻辑](../../crates/host/src/cluster/mod.rs)在受管模式下另做发布信任验证。固定部署必须通过受信渠道取得授权摘要并保护配置文件，单独比较 ZIP 摘要不能证明发布人身份。

受管模式按 `distribute → stage → status → promote` 操作。Control 与 Runtime 刷新已登记候选，从共享存储按摘要取包，验证分发回执、作用域、长度、摘要、签名和兼容性，装入进程缓存。Runtime 报告可执行版本。候选通过授权和就绪检查后才切换新请求。单独往桶里放一个 ZIP 不会使它获得执行资格。[分发实现](../../crates/host/src/cluster/release/distribution.rs)及[完整发布示例](../../tests/entrypoints/runtime_release.py)给出实际字段和操作次序。

### 5. 提交、查询与取件

下面使用[中立来件包](../../tests/fixtures/intake/build.py)的无交互文件路径。前提是已部署 `intake-register.register` v1、项目为 `test`，且环境变量 `REQUESTER_TOKEN` 属于该服务的请求人。其他服务需替换项目、服务、契约版本及业务输入。示例依赖 `curl` 与 `jq`。

```sh
BASE=http://127.0.0.1:4318
curl -fsS "$BASE/health"
rpc() {
  curl -fsS "$BASE/rpc" -H "Authorization: Bearer $REQUESTER_TOKEN" \
    -H 'Content-Type: application/json' --data-binary "$1"
}
REQUEST='{"jsonrpc":"2.0","id":1,"method":"service.submit","params":{
  "project_id":"test","service":"intake-register.register","version":1,
  "request_key":"guide-file-001","interaction_mode":"none",
  "input":{"title":"file-parity"}}}'
RECEIPT="$(rpc "$REQUEST")"
RID="$(printf '%s' "$RECEIPT" | jq -er '.result.request_id')"
QUERY="$(jq -nc --arg rid "$RID" '{jsonrpc:"2.0",id:2,method:"service.get",
  params:{project_id:"test",service:"intake-register.register",version:1,request_id:$rid}}')"
rpc "$QUERY" | jq '.result | {status,revision,interaction,files,result,error}'
```

提交成功表示已受理。可重复最后一行查看进度。网络中断时使用**相同请求键和相同输入**重取受理回执。新业务使用新键。要获得 HTTP 失败时的错误正文，可用 `curl --fail-with-body` 替代 `-f`。

- `waiting_interaction` 时，获授权角色通过 `service.respond` 带上当前 `interaction_id`、`revision`、`action`、`answer` 和稳定的 `command_id`。题目过期后重新读取，旧答复会被拒绝。
- `blocked` 时，先看 `error`、`pending_transactions` 和 `tx_discrepancy`。`waiting_agent` 需要已配置的 Agent 桥领取。两者都不应靠重新提交业务来唤醒。
- `completed` 时，用 `service.download` 按 `file_id` 获取最终文件，核对摘要。管理员用 `service.archive` 查看归档，可传 `metadata_only=true`。归档异步生成，`pending` 时稍后再查。
- `service.events` 按请求序号续读，跨请求 Feed 使用自己的游标。Webhook 可能重投，接收方按签名和稳定投递 ID 去重。通知到达不能替代业务目标回执。
- 取消使用 `service.cancel` 和稳定的 `command_id`。返回 `cancelling` 时继续查询核对或补偿进度。调用示例见[客户端](../../sdk/service-client/index.mjs)及[双态对照](../../tests/entrypoints/runtime_parity.py)。

## 四、能力绑定

以点检日报的 OCR 为例。相同业务定义可以复用多种识别实现，前提是声明的能力和数据授权均满足。

| 决策 | 当前负责位置 |
|---|---|
| 需要读什么、允许哪些模型和区域、是否锁版本 | L2 的 `recognition`、`ocr/1` 及材料声明。旧包沿用原引擎列表 |
| 环境有哪些可用能力 | L1 本地识别实现及外部连接。Control 管理部署策略，Runtime 提供私有连接和访问凭据 |
| 谁做选择 | **当前代码在 Host 材料处理模块**。[`select_provider`](../../crates/host/src/transport/ocr_policy/selection.rs) 按授权、契约、能力、区域、模型修订、健康、容量、质量、费用等筛选排序。[集群 `decide`](../../crates/host/src/cluster/material.rs) 组装候选，部署策略不能放宽签名包约束 |
| 谁保存决定、谁负责付费核对 | 集群按请求与步骤保存 `ocr.binding`，预留项目用量和并发，出站前记录派发事实。需要按图及区域核对时查 `service.providers` 和签名回执 |

OCR 与声明 `agent/1` 的岗位共用[候选选择规则](../../crates/core/src/service_runtime/provider.rs)。部署环境提供受信候选和凭据，模型的实际执行及费用核对由各自端口负责。

- **OCR** 可使用已登记的本地模型（点检日报用过 GLM-OCR）、Tesseract、Apple Vision，以及受权的 `ocr_model` 或 `vision_llm` 远端连接。各依赖、系统支持与网关契约必须单独满足。详见[OCR 配置与核对](../plans/domain-service-runtime/RUNBOOK.md#ocr-绑定和签名核对)。
- **Agent** 开发侧已有 [六种 Harness](agent-runtime.md#6-种受管-harness-与-docker-sandbox)，包括 Codex、Pi 等。Harness 是模型执行工具，模型由对应配置提供。生产侧 `agents` 将岗位绑定到主体、模型和许可工具。本轮已有真实验证的是 macOS 沙箱中的 [Pi 桥](../../scripts/domain/agent_bridge.py)与 `zai-coding-cn/glm-5.3-flash`。开发侧支持某个 Harness 并不保证它已有生产桥。
- **工具** 生产桥只提供受权输入和预声明动作。写入需要独立批准，批准绑定岗位轮次、授权及具体变更。交付由冻结 Spec 验证。Agent 完成一次回答、交付通过、领域服务完成是三个不同的事实。

## 五、持久化与跨实例恢复

### 开发数据怎样保存

| 数据位置 | 主要内容 |
|---|---|
| `<data>/core/global.sqlite3` | 全局配置、项目目录、默认选择 |
| `<data>/core/domain-packages.sqlite3` | 安装登记、活动代次、ZIP 索引 |
| `<data>/core/domain-services.sqlite3` | 领域服务请求、事件、交互、命令回执及服务操作账本 |
| 项目目录的 `project.sqlite3` | 领域实体、资源修订、工作流、会话、任务和项目写入回执 |
| 项目的 `artifacts/`、`payloads/`、`history/`、`workflows/` | 产物引用、内容寻址正文、冷历史及符合条件的终态工作包 |

默认项目目录在 `<data>/<domain-id>/projects/<project-id>/`，可另配领域目录。备份要覆盖关联数据库、外部领域目录和正文。[开发存储](data-and-recovery.md)使用 SQLite WAL、短写事务、资源预期修订和幂等命令。服务账本在同一事务保存当前请求、事件、就绪时间及 Webhook 任务。项目库和服务库分开提交，跨库恢复依靠原命令身份及权威回执。

### 集群数据怎样保存

[运行时表](../../sql/runtime/001.sql)与[存储适配器](../../crates/adapters/src/storage/service_cluster.rs)共同定义了写入边界。

| 位置 | 职责 |
|---|---|
| `runtime_authority` | 控制作用域写权、`generation`、启停及事件游标。短事务先锁权威行，再读数据库时钟 |
| `runtime_record` | 按作用域、类型和键存当前 JSONB 记录。包括请求、幂等映射、实体、发布、授权、事务账本、待发送任务。`due` 是调度索引 |
| `runtime_events` | 保存全局游标、请求修订、事件及当次检查点。同一请求同一修订只能提交一次 |
| S3 兼容对象存储 | 输入、中间产物、交付文件、分发包与归档正文。先暂存和校验对象，再在数据库提交引用。未被引用的对象按代次回收 |

生产端无需常驻内存队列。就绪记录、到期索引及补扫共同驱动领取。慢速处理和对象上传在数据库事务外执行。数据库内的保存点可以撤销被拒绝步骤的写入，无法撤销已发出的网络请求。

### 检查点可以恢复什么

检查点是**最近一次提交后，下一执行者继续调用所需的事实**。一次点检日报等待复核时，已冻结包摘要与契约、输入文件引用、当前步骤、识别回执、业务状态、交互编号和修订。计费意图、子调用、Agent 上下文和交易明细还可能引用独立的账本记录。它不包含进程调用栈、未提交的局部变量或模型内部状态。

1. Runtime A 领取请求，取得节点身份、`epoch` 与租约期限。正常执行时持续续租，尽量在原实例推进。
2. OCR 已核销后，A 提交复核问题与状态，等待期间释放执行资源。Control 在授权答复和当前问题修订匹配时写入决定并重新入队。
3. B 领取后读原包和已提交事实，从复核后的步骤继续。若 A 意外退出，租约到期后由合格实例重新领取。提交时复查作用域、节点、步号、修订和代次，旧实例不能覆盖新结果。
4. 若 A 恰好在远程服务扣费后失联，B 先核对原派发，再决定如何推进。租约保护平台写入，外部效果仍由事务协议保护。

首次终态同时登记归档截止修订。Control 异步封存该版本以前的事件及检查点，文件由引用关联。迟到的争议继续写入时间线及业务账本，保留原交付归档。恢复或审计时应同时核对归档、引用对象和后续事件。

### 宕机与网络分区

**应用层没有 Raft、成员投票或常驻调度主节点。** 各 Control 和 Runtime 连接同一个 PostgreSQL 写权威。[存储事务](../../crates/adapters/src/storage/service_cluster.rs)先锁定本作用域有效的 `runtime_authority` 行并检查 `generation`，拿锁后取数据库时钟，再裁定本次领取、续约或提交。两个 Runtime 同时认为一单可接管时，后拿锁的一方会读到前一方已提交的新租约。多数应用节点存活也不能绕过数据库取得写权。

**Control 多活。** 同一部署的[每个 Control](../../crates/host/src/cluster/mod.rs)都可以处理请求并运行归档、清理及已配置的 Webhook 后台任务。`bootstrap` 只用于首次初始化，不赋予长期主节点地位。Control 之间没有成员投票或请求转发，外部入口负责路由。受理键、命令回执和共享授权代次支持切换入口。各副本仍要配置一致的授权与外部目标。`/health` 会进入与业务共享的存储事务，长锁可能同时影响多个入口的探测。

**Runtime 的租约粒度。** 同一 `scope` 下每个 `request_id` 只有一份当前调用租约。`node` 包含每次启动生成的 UUID，同机进程和同名重启均获得不同身份。[执行循环](../../crates/host/src/cluster/worker.rs)在 `running` 期间直接推进连续步骤并续租。等待交互、定时重新入队或等待业务结清时会退出循环。再次可运行时没有原机器优先权。

| 故障 | 如何发现 | 如何恢复，谁负责 |
|---|---|---|
| Runtime 退出、整机掉电或失去数据库连接 | 该调用停止续租。其他 Runtime 在领取工作时查到期记录 | 合格实例重新领取。没有合格副本就继续积压。重新拉起进程、更换机器、恢复包和配置由进程管理器、部署平台或运维负责 |
| 业务处理卡住，但续租线程正常 | 仅看租约、发布心跳或 HTTP 健康都可能正常。需要看最后进度、当前步骤耗时和外部请求状态 | 先排除正常等待和长操作，再隔离异常进程及其出口、停止续租并核对在途效果。当前缺少通用的自动卡死修复器 |
| Control 退出或丢失当前世代写权 | 外部负载均衡探测 [`GET /health`](../../crates/host/src/cluster/api.rs)，失败、超时或 503 时摘除 | 其余 Control 用同库记录继续服务。客户端用原提交键查询或重放，事件按游标续读。禁用代理对业务派发的自动重投。外部重启并复检后再接流 |
| PostgreSQL 主库不可达或主备分区 | 事务失败或超时，Control 健康探测失败，Runtime 无法领取或续约 | 短暂中断恢复后重新检查租约。需换主时按下节隔离、核验、切换。不能确认旧主失权或数据连续时保持禁写 |
| 主对象端点失效 | 读写或内容校验失败，待归档积压 | 配置 `mirror` 时可从同代次镜像校验读取。新双写仍须两端验证，依赖未满足的工作等待。运维恢复存储和冗余后复查对象与积压 |
| 事务执行者在发送后失联 | 交易租约和外部流水独立于调用租约。`sent` 可能已经生效 | 受信执行者接管交易后查原键，观察者补证。恢复 Runtime 本身无法证明目标是否已执行 |

**三个时间信号分别使用。**

1. [调用租约](../../crates/host/src/cluster/mod.rs)的 `lease_ms` 默认 30000，限制在 1000 到 120000 毫秒。[执行线程旁的续租线程](../../crates/host/src/cluster/worker.rs)每隔约三分之一租期尝试续约，失败就退出。默认每约 10 秒续约，最后一次成功续约后约 30 秒才过期。已过期的原节点不能补续。
2. [调度循环](../../crates/host/src/cluster/scheduling.rs)空闲时等待约 150 毫秒再查。按数据库时间找出到期的 `queued` 或过期的 `running`，只在有并发容量、包与授权匹配且无争议时推进。缺失的到期索引可依据已存 `scheduled_for` 修复，不会唤醒等人的调用。每次领取增加 `epoch`。成功推进步骤会清零 `lease_losses`。连续未推进时，过期接管次数超过 `retry_limit`（默认 8）时转 `blocked / lease_losses_exhausted`，需排查原因。该次数与扣款的重试额度无关。
3. [受管发布](../../crates/host/src/cluster/release.rs)另有约 3 秒一次的 Runtime 能力上报，时效 20 秒，用于判断版本就绪与领取资格。超时不会撤销仍有效的调用租约，也不会自动将失联节点永久退役。

**排障顺序。** 先查网关和各 Control 的 `/health`，再以管理员身份调用 `service.health` 看过期、阻塞、排队和待归档计数。受管部署另查 `/release` 的 `status` 确认仍有兼容旧包的执行者。按请求查看 `request.started` 的节点和代次、最后一个步骤、未结账本和终态次数。替换节点使用当前世代和受信配置启动，取得新的进程身份。复查新旧版本的领取资格、积压消退、原键回执和取件结果。整台机器同时承载多个角色时，逐项检查其余副本，尤其避免只剩 Control 可访问却没有执行者。

[历史本机故障演练](../plans/domain-service-runtime/HIGH_AVAILABILITY.md)中，E 使用 3 秒租约，约 3.37 秒取得接管结果。HA 暂停 A 并断开数据库隧道后，B 在 3.63 秒内完成，A 恢复后旧提交被拒绝，只有一次终态。实际延迟还包括剩余租期、数据库与排队等待、执行或对账耗时。上述时间不能当作默认配置或生产恢复承诺。

### PostgreSQL 是否能分布式部署

可以按一主多备部署。PostgreSQL 17 支持[物理流复制与同步备库](https://www.postgresql.org/docs/17/warm-standby.html)，主库失效时可以[提升备库并隔离原主](https://www.postgresql.org/docs/17/warm-standby-failover.html)。异步复制存在已提交数据尚未传到备库的窗口。同步复制的保护范围取决于配置、实际同步状态和故障域。

每个仲裁范围只有一个有效写入权威。旧布局按域串行处理整份交易账本。可选 [v2 存储](../plans/domain-service-runtime-enhancement/STORAGE.md)将账本拆分并对符合条件的操作缩小锁范围。仍需共同仲裁的路径保留同域锁。只读副本不参与执行权裁定。

**接入高可用数据库前。** 普通单库配置仅校验应用世代和开闸状态，无法自行识别透明换主。严格部署还需设置 `durability`，约束数据库系统标识、写入时间线、同步接收者、时钟和 WAL 持久化进度。按[交接指南](../plans/domain-service-runtime-enhancement/OPERATIONS.md)隔离旧主、核验末尾记录并完成五步交接。数据库选主和物理隔离由外部管理器承担。以下原有离线工具仅用于已隔离的兼容部署。

**数据库主备切换与 Runtime 接管是两件事。** 同库内接管一单只增加执行代次。数据库换主涉及整个写入世代，单纯修改连接地址不能证明旧库已经停写。当前受控演练按以下顺序操作。

1. 隔离旧写者及业务出口，保留只读核对能力，关闭原写入权威。保存源端事件水位和独立保管的[末尾状态摘要](../../sql/runtime/witness.sql)。
2. 确认复制进度，提升备库或恢复备份。核验受理、撤权、调用、账本、事件和引用对象的连续性。候选库不能自证与源端一致。
3. 通过[写入世代切换](../../sql/runtime/rotate.sql)检查后，以新 `generation` 启动应用，旧世代继续拒写。核对原请求键、未结扣款和退款，按 `resync_required` 提示重建事件订阅。
4. 突发整体丢失而无法取得所需证明时保持禁写。应用副本多数在线也不能安全推断是否丢失了一笔已确认业务。

已有[本地同步备机与冷切回演练](../plans/domain-service-runtime/HIGH_AVAILABILITY.md)，正式部署仍需独立故障域、故障检测、受保护的网络和恢复演练。

## 六、业务事务

“统一的业务操作和事务契约”约定了**谁有权对哪笔业务做什么，如何判断已经生效，出错后谁能重试或撤销**。本地与集群共享声明解析和账本裁定。实际数据存放、外部调用与操作员入口由各环境提供。

### 三种提交边界

| 范围 | 已有保证 | 失败后怎么办 |
|---|---|---|
| 同一数据库、同一笔事务 | 状态、修订和相关回执按同一次提交生效。集群实体 `state_put` 要求 `expected_revision` | 本次未提交的修改一起撤销，已完成的其他步骤仍有效 |
| 本地项目库和服务账本 | 先存操作意图。项目库提交业务变更及原命令回执，再推进服务账本 | 项目提交后中断，恢复时复用项目回执。不能把两个 SQLite 库当成一次提交 |
| 平台与外部系统 | 外部系统在自己的事务中原子执行，平台登记业务键、派发、证据与补偿责任 | 未知先查原交易，已提交操作按外部撤销协议或逆向业务命令处理 |

本地 `service.transaction.local` 当前限每次调用一个 `mode=atomic`、`target=local.inventory` 的资源组。Host 操作员先 `review`，再按摘要 `approve`。项目库一次提交整组调整、修订和逆操作。`rollback` 检查后继修订，拒绝覆盖其他人后来的写入。没有外部出口的本地操作保持 `transaction_authorization_required`。[本地实现](../../crates/host/src/services/operations/atomic.rs)与[故障用例](../../crates/host/src/services/effect_tests.rs)可用于核对范围。

### 如何判断业务操作能否从领域包调用

区分三种入口可避免把底层账本功能误当成领域包可直接调用的操作。

| 入口 | 现有含义 |
|---|---|
| 开发 Host 的 `service.transaction.local` | 操作员执行前述本地库存原子组，按项目库的修订和回执核对 |
| 集群原版事务契约 | L2 通过签名契约和 `transaction` 提出计划。受信角色通过受限入口审批、发送、核对和补偿。[绑定检查](../../crates/host/src/cluster/binding.rs)会拒绝直接下发 `reserve`、`confirm`、`release` 或任意 `atomic` 等底层命令 |
| 独立的 `transaction_only` 配置 | 用于独立账本和事务协议验证。该模式不提供正常领域包的调用链，不能据此推断普通包已支持任意库存预留或跨服务事务编排 |

签名服务可以通过 `transactions.<操作名>.saga` 使用 v2。新链路分别裁定步骤唤醒、操作许可和整单结清，支持跨步骤预留、支付、履约、释放和部分退款。配置与实测见[普通领域服务事务](../plans/domain-service-runtime-enhancement/TRANSACTIONS.md)。未使用 Saga 的批次仍可参照[原测试适配器](../../tests/entrypoints/runtime_binding_batch.py)。

### 业务键和重试身份

| 身份 | 谁提供或维护 | 保证范围 |
|---|---|---|
| `request_key` 与 `request_id` | 调用方给稳定提交键，平台生成调用号 | 同一提交作用域重放取回受理回执。同键不同输入拒绝 |
| `command_id` | 发命令者生成并在重试时沿用 | 同身份同指纹复用回执。改参数复用原号会冲突。派发重放不重新下发可发送正文 |
| `key_namespace` 与业务键 | 领域包声明业务空间及输入、载荷指针 | 另换请求号不能在同一账本再次占用原业务键。命名空间应跨版本稳定 |
| `attempt` 与一次性许可 | 事务账本维护 | 区分技术尝试。重试保留原外部幂等身份 |
| `message_id` 与目标流水 | 可信观察者及外部系统提供 | 消息去重、证据绑定及跨业务键流水冲突检测 |
| `epoch`、`tx_epoch`、`generation` | 权威存储维护 | 分别约束领域执行权、业务事务租约和整个存储写入世代 |

共享同一商户、库存或退款余额的操作必须在同一权威范围仲裁。两个独立部署各自有一份账本时，相同业务键字符串本身不能实现跨库防重。原始订单真实性与调用权限仍需业务接入方校验。

### 一笔外部扣款怎样执行

以订单 A 扣款 10000 个最小货币单位为例，假定目标支持原子提交、幂等、按键查单和撤销。实际字段见[挂载包样例](../../tests/entrypoints/runtime_binding.py)和[事务配置](../plans/domain-service-runtime/RUNBOOK.md#通过领域包发起有副作用的命令)。

1. **登记。** L2 提出 `transaction`。两端共用[计划解析](../../crates/core/src/service_binding.rs)，检查冻结输入、载荷、键和数量。集群新受理要求 `business_key`，可逆操作还要求 `compensation`。Control 和 Runtime 复查目标能力与期限。Runtime 登记整批计划后让出执行，调用进入 `blocked`。
2. **批准。** 受信 worker 通过事务入口领取独立租约。独立审批人按计划摘要和有效期批准。执行者在许可与派发时仍须满足当前身份、撤权、目标策略及业务时限。
3. **出站。** 先 `permit`，再 `dispatch`。后者提交后才返回一次可发送正文。`sent` 表示许可已消耗，目标可能已经执行。适配器带原业务幂等键请求目标，禁用绕开账本的隐式重投。
4. **核对。** 观察者用 `observe` 原子登记证据，或 `receive` 收件后由当前执行者按修订 `consume`。核对目标、原操作摘要、尝试、流水、数量及要求的结果正文。已交付或已封存操作的迟到信封可在同次提交内裁定，无需重开前向租约。
5. **继续。** [`binding::next`](../../crates/host/src/cluster/binding.rs) 检查整批足额生效、正文就绪和其他结清条件，合成可信回执，重新排队，恢复原调用。独立批次只重试已证明未生效的成员。声明为原子组的操作必须交给能整体提交的单个目标。

[事务 HTTP 接口](../../crates/host/src/cluster/api.rs)提供 `POST /transactions/{request_id}`，也可通过 `POST /rpc` 的 `service.transaction` 传 `request_id` 和 `action`。worker 和 compensator 除领取外还需携带 `X-Lease`。可通过 `GET /transactions/openapi.json` 查投影，参考[命令结构](../../schemas/service-transactions.schema.json)。生产适配器需自行提供目标连接和真实执行逻辑。

**提交超时怎样处理。** 数据库或 HTTP 连接中断可能发生在服务端提交前，也可能发生在提交后。先确认当前权威和待查命令身份。用原提交键或命令号查询、核对，不能因为连接断开就换新键。对于 `dispatch`，重放不会重新给出发送正文。如果许可已经消耗而发送结果未知，应查目标流水。审批、撤权和退款也要先查原决定或原交易。自动跨库切换时的确认条件见[高可用增强计划](../plans/domain-service-runtime-enhancement/PLAN.md#切换顺序与可用性判定)。

### Saga 控制器在哪里

[Saga 内核](../../crates/core/src/service_transactions/saga.rs)根据账本选择下一动作，[宿主驱动](../../crates/host/src/cluster/saga/driver.rs)由 `--role adapter` 运行。每个业务目标都要明确授权、幂等期限、查单依据、补偿能力和审批责任。以下为原版事务契约的处理分工。

| 职责 | 实现 |
|---|---|
| 记住命令结果、停止正向动作、判断能否结案 | [core 账本的 `apply`、`cancel`、`can_finish`](../../crates/core/src/service_transactions/mod.rs) |
| 检查许可、发送、依赖、累计退款额度和冲正 | [effects.rs](../../crates/core/src/service_transactions/effects.rs)、[预留与资源](../../crates/core/src/service_transactions/resources.rs)、[子调用结清](../../crates/core/src/service_transactions/children.rs) |
| 收件、按证据修订核对、冲突与处置 | [reconciliation.rs](../../crates/core/src/service_transactions/effects/reconciliation.rs) |
| 控制租约、角色和 finish，连接调用状态与业务账本 | [transactions.rs](../../crates/host/src/cluster/transactions.rs)、[binding.rs](../../crates/host/src/cluster/binding.rs) 的 `guard`、`next`、`terminal_gate` |
| 执行逆向业务 | 受信 compensator 提交计划、取得批准、派发和核对。Agent 原子工具另有[逆操作入口](../../crates/host/src/cluster/rollback.rs)。[批次用例](../../tests/entrypoints/runtime_binding_batch.py) 中由测试适配器实际发起退款 |

## 七、故障处置

**先确定最后一笔已提交事实，再决定向前恢复还是逆向结清。** 外部目标即使支持事务和幂等，通常也只能回滚它自己仍未提交的事务。已经提交的扣款若可撤销，平台还需按原流水发起一次可审计、可幂等的撤销或退款。DevDesk 没有把整段跨系统流程放进 XA 或两阶段提交。

| 发现的事实 | 可以继续吗 | 可以回滚吗 |
|---|---|---|
| 当前数据库步骤失败且未提交 | 从最近已提交检查点重新判断，原执行权过期时重新领取 | 当前事务或保存点撤销，不动历史步骤 |
| 执行进程退出，仍有有效的调用与检查点 | 租约到期后由合格实例接管。先检查意图、未决交易和授权 | 进程退出本身不触发全流程退款 |
| 已批准或已许可，尚未消耗许可 | 对账本中确认未发送的许可按规则封闭，重新检查预算和审批 | 可撤销未发送操作，最后一次未发许可撤回后封闭 |
| 已消耗许可，响应丢失或返回 `processing`、`unknown` | 暂停前向动作，以原键查单。仅“查无记录”不足以证明不会迟到 | 结果未明时不能当成未发生，也不能对未知金额退款 |
| 已确证未生效且尝试封闭 | 审批、绑定、防重期限、尝试额度及退避均满足后才允许新尝试 | 未生效部分无需冲正 |
| 已生效，回执未入库或要求的正文丢失 | 补取原回执或正文，验证后继续。禁止再扣一次 | 按原实付额和规则补偿 |
| 处理器明确失败，已存在未结业务 | 可能转为 `cancelling`。没有通用接口任意重开已失败步骤 | 先停止正向派发，逆序处理依赖和资源，结清后进入 `failed` 或 `cancelled` |
| 证据冲突、不可逆动作或补偿失败 | 保留事实并进入核对。人工工单不能替代证明 | 不能承诺全部恢复原状，保留责任人、实际净额和残留 |
| 已经完成后发生争议 | 初始完成和归档保持不变，查看 `tx_discrepancy`、后续事件和账本 | 另走授权的差异处置，不修改原交付历史 |

**例一，继续。** 假定目标已持有有效库存预留，受信执行者 A 扣款后在写回平台前崩溃。接管交易的受信执行者 B 用原业务键查到 10000 的已生效流水，补回证据并确认预留仍有效后才继续履约。预留已过期时按业务策略重新取得资源或进入退款处置。若查到明确封闭的未生效结果，B 可按剩余额度重新申请许可。恢复粒度是已提交步骤和已确认外部操作，不能从 Handler 内部某行代码续跑。

**例二，撤销。** 扣款成功后下一步明确失败。先停止前向操作，检查子调用及可能迟到的发送。补偿者用原订单、流水、币种和金额登记退款，审批后派发。已退 4000 时，剩余最多 6000，已在途的退款也要占额度。退款超时先查原退款。按依赖解除预留，再用 `finish` 请求结案。若在此期间有无法证明结果的操作，调用应保留未决状态。

**限制。** 普通 `state_put`、任意文件生成及外部通知不会因为后续步骤失败而自动获得逆操作。开发 Host 的人工步骤重试也不等价于集群任意断点重启。已经撤销的业务不得沿用旧授权继续正向执行。若需要恢复已终结业务，先设计经批准的新业务代次和防重关系。

## 八、升级与证据回流

**发布回退与业务回滚相互独立。** 兼容包可由受管发布热切换。已有调用继续使用冻结版本，回退发布指针仅影响后续受理。变更公开契约、业务键语义或补偿规则时不能直接热替换。平台构建升级按相邻协议兼容、节点就绪、停止旧节点领取、排空或安全交接、提高协议下限、最后收缩存储的顺序进行。[升级说明](../plans/domain-service-runtime/UPGRADE.md)列出实际命令与门禁。

**`import-rsi` 的用途。** 生产端可以提供“哪个已发布版本在某个步骤发生交付拒绝、失败或成功”等事实。研发方用它定位重复问题并验证改进。该命令不复制生产库、不启动业务重放、不自动部署修复。

1. 受管发布在提交终态时记录可用的[改进证据](../../crates/host/src/cluster/release/feedback.rs)。使用受限 `evidence_reader` 从 `/release` 请求 `evidence`，按租户、环境、项目、服务和岗位限制可见范围。岗位流有自己的游标和前序链。只传获准的证据页及可信来源、摘要。
2. 停止持有对应开发数据集的 Host，在开发侧运行下列命令。导入核对项目、来源、页摘要和游标，按稳定事件 ID 去重，记录和游标共同提交。

```sh
./target/debug/devdesk-host --role import-rsi --data "$DEV_DATA" \
  --project-id "$PROJECT_ID" --source "$SOURCE" \
  --evidence "$PAGE" --page-digest "$PAGE_DIGEST"
```

3. 研发侧可另附已批准的 `--proposal` 和 `--proposal-sha256` 登记改进事项。例如同一岗位多次交付不符合 Spec，可分别评估岗位 Skill、流程包或平台实现。使用冻结事实隔离重放，候选经独立批准才可构建、应用、必要时重启或回退。
4. 发布后核对实际使用与复发情况。可离线导入，或通过[增量进程](../../scripts/domain/sync_evidence.py)按来源及游标同步，支持暂停与撤权。

## 九、验收证据

在仓库根目录使用已构建的 Host、Node、Python 3、Docker、`postgres:17-alpine`、MinIO 及支持 AWS SigV4 的 curl。测试仅启动临时资源。`machines` 用本机的不同进程、端口、私有目录及 ZIP 副本模拟多机。

```sh
export DEVDESK_SDK="$PWD/sdk/domain"
OUT="$(mktemp -d)"
python3 -B tests/entrypoints/domain_runtime.py --topology machines \
  --suite P,J,T,E --out "$OUT"
```

下表前四项是编写说明书时在 `92b3ada2c` 上的定向复跑结果。其余项目来自链接中的历史报告。本次 E0–E5 的实测另见[增强验收记录](../plans/domain-service-runtime-enhancement/PLAN.md#实施进度)。

| 证据 | 实际验证过的行为 |
|---|---|
| 本说明书复跑 [P](../../tests/entrypoints/runtime_parity.py) | 同一 ZIP 在本地和集群对照，确认、拒绝、取消、文件、重放和越权检查通过 |
| 本说明书复跑 [J](../../tests/entrypoints/runtime_boundary.py) | 3 秒等待实测约 3.26 秒，迟到回调未提前唤醒。旧答复拒绝，跨请求冲突阻断，首次终态归档保持修订 16 |
| 本说明书复跑 [T](../../tests/entrypoints/runtime_binding.py) 和[独立批次](../../tests/entrypoints/runtime_binding_batch.py) | 独立目标只扣款一次，丢失响应后恢复完成。四类非法批次拒绝，三项尝试数 1、2、1。取消后两项冲正、一项封闭。唤醒后处理器失败先补偿再结案 |
| 本说明书复跑 [E](../../tests/entrypoints/runtime_recovery.py) | 暂停运行中的进程，另一节点约 3.48 秒完成（测试租约 3 秒）。执行代次 1、2，完成事件一次。对象停服后恢复可读，旧世代、缺失请求和历史断层均拒写 |
| [分支复审](../plans/domain-service-runtime/REVIEW.md) 的 A、C、S、E | 同库回滚、并发争抢、双 Control、审批撤权、已消耗许可、旧租约、断层拒写等定向测试 |
| [高可用记录](../plans/domain-service-runtime/HIGH_AVAILABILITY.md) 的 K、WAL、HA | 同步备库晋升、切回、旧写权隔离、对象中断、扣款和退款在途核对 |
| [Agent 记录](../plans/domain-service-runtime/AGENT.md) 和[复验](../plans/domain-service-runtime/REVIEW.md) | 真实 Pi 岗位执行与工具撤销、点检日报识别及模拟 HTTPS 计费核对，区分真实模型与模拟目标 |

这些结果覆盖指定故障路径。物理跨机灾备、真实银行或 ERP 的事务语义、长期负载以及所有在途版本组合仍须按[上线判定](../plans/domain-service-runtime/ACCEPTANCE.md#上线判定)另行验证。
