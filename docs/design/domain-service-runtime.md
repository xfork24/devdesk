# 领域服务运行时架构

同一个领域包 ZIP 可以在两种环境执行：本地的开发 Host，以及由 Control、Runtime、Adapter 与 Agent 执行端组成的生产集群。本页说明两种环境共用什么、各自负责什么，以及由此产生的限制。部署、发布和排障步骤见[运行时手册](../runtime/README.md)。

## 为什么分成两种环境

| | 开发 Host | 生产集群 |
|---|---|---|
| 目的 | 建模、写代码、跑工作流和 Agent、试装、验收 | 受理业务请求，稳定执行并保留证据 |
| 使用者 | 领域分析师、研发、验收人 | 业务应用、审批人、运维 |
| 状态 | SQLite 与本地目录，一个进程独占一个数据集 | PostgreSQL 与对象存储，多个进程共用 |
| 可用能力 | L0 全部能力，加上工作区、Git、测试等宿主扩展 | 服务契约内的操作：文件、材料、交互、实体、事务、受控 Agent、嵌套调用 |
| 进程故障 | 重启同一个 Host，从数据集恢复 | 其他实例从最近的检查点接管 |
| 外部业务出口 | 没有生产凭据，外部操作停在待授权 | 只由 Adapter 持有凭据并派发 |

两边是同一个可执行文件 `devdesk-host`，用 `--role` 区分入口。它们不共享数据，开发库中的实体、会话和在途请求不会随包进入集群。

```mermaid
flowchart TB
  subgraph Dev["开发环境"]
    D["开发 Host"] --> DB[("SQLite 与本地文件")]
  end
  subgraph Prod["生产环境"]
    U["业务应用"] --> C["Control 副本"]
    C --> P[("PostgreSQL<br/>唯一写权威")]
    C --> S[("对象存储")]
    R["Runtime 实例"] --> P
    R --> S
    A["Adapter"] --> P
    A --> T["外部业务系统"]
    G["Agent 执行端"] --> C
  end
  D -->|"构建、签名"| Z["领域包 ZIP"]
  Z -->|"预检、分发"| C
  K["共享执行内核<br/>crates/core"]
  D -.->|"链接"| K
  C -.->|"链接"| K
  R -.->|"链接"| K
  A -.->|"链接"| K
  C -->|"获准的证据页"| D
```

## 共享执行内核

内核是 `devdesk-core` 中的纯规则代码，不做 I/O。两种环境都用它判断一步能否执行、执行后状态如何变化、失败后该做什么。

| 模块 | 负责 |
|---|---|
| [`service_runtime/continuation.rs`](../../crates/core/src/service_runtime/continuation.rs) | `reduce`：核对执行范围，应用一个效果，推进步号，写出检查点 |
| [`service_runtime/decision.rs`](../../crates/core/src/service_runtime/decision.rs) | 把结果和错误归类为继续、等待、退避、停止、补偿或结案。检查点格式与语义标识 `devdesk.service/1` |
| [`service_runtime/transition.rs`](../../crates/core/src/service_runtime/transition.rs) | 请求怎样停住、停止和结束：取消、期限、丢失租约、失去许可、委托失败。`blocked`、`cancelling`、`cancelled`、`failed` 只在这里写入 |
| [`service_runtime/completion.rs`](../../crates/core/src/service_runtime/completion.rs) | 随办结一起提交的业务写入：核对写法与授权，给出办结和冲突的回执，规定提交点之后的取消和期限怎样处理 |
| [`service_runtime/deadline.rs`](../../crates/core/src/service_runtime/deadline.rs) | 判断请求是否超期（等待人工响应的时长不计入期限） |
| [`service_runtime/capability.rs`](../../crates/core/src/service_runtime/capability.rs) | 从服务契约算出能力清单，与目标环境的授权逐项比对 |
| [`service_runtime/provider.rs`](../../crates/core/src/service_runtime/provider.rs) | 在授权范围内选择 OCR、模型等候选 |
| [`service_binding.rs`](../../crates/core/src/service_binding.rs) | 解析事务声明和业务键，生成整批计划 |
| [`service_transactions/`](../../crates/core/src/service_transactions/) | 业务事务账本、许可、核对、补偿和 Saga 的下一动作 |

开发 Host 的 [runner](../../crates/host/src/services/runner.rs)、集群的 [worker](../../crates/host/src/cluster/worker.rs) 和[嵌套调用](../../crates/host/src/cluster/nested.rs)都调用同一个 `reduce`。取得事实、验证执行权和原子提交由宿主负责，因此存储和并发模型可以不同。宿主把发生的事交给内核，按返回的动作保存、释放和安排唤醒，不自行决定状态。[state_tests.rs](../../crates/host/src/cluster/state_tests.rs) 检查两个宿主的源码。

取消在两种环境中都先进入 `cancelling`，外部没有未结清的内容时随即成为 `cancelled`。

`complete.state` 列出的业务写入与办结一起生效，两种环境的做法不同：

- **集群**把业务对象、文件标记、结果和 `completed` 写在工作进程的同一个 PostgreSQL 提交里，提交时核对租约和请求状态。先提交的取消使这次提交不成立。
- **开发 Host** 的账本和项目库是两个 SQLite 文件，按先记意图的方式分三步：账本核对办结条件并记下提交点，项目库用由请求和步号算出的命令号在一个事务里写入全部对象，账本办结。在任何两步之间中断，恢复后都先按命令号查项目库，已写入就办结，没有写入就继续提交。提交点之后的取消只登记，写入确定没有生效时才执行，所以不会出现“编号已写、请求却已取消”或“已交付、编号却没有写”。

### 一个步骤怎样执行

领域处理器是无状态函数。它接收冻结的输入、上一步的 `state` 和宿主给出的 `receipt`，返回新的 `state` 和一个 `effect`。处理器不能直接访问网络、数据库和本机文件。

```mermaid
sequenceDiagram
    participant H as 宿主（开发 Host 或 Runtime）
    participant W as 领域处理器
    participant K as 共享内核
    participant S as 权威存储
    H->>S: 取得执行权，读取检查点
    H->>W: 输入、state、receipt
    W-->>H: 新 state 与 effect
    H->>S: 需要外部动作时，先提交意图
    H->>H: 在事务外执行慢操作，得到可信回执
    H->>S: 开启提交，重新核对执行权
    H->>K: reduce(范围, 当前行, effect, 回执)
    K-->>H: 新状态、下一动作、检查点
    H->>S: 状态、事件、回执一次提交
```

提交时内核重新核对调用、项目、包摘要、契约、输入、节点、代次和步号。任何一项变化都会拒绝，旧执行者的结果不能覆盖新状态。

### 效果

处理器只能提出下列效果，由宿主决定是否执行。

| 类别 | `effect.kind` |
|---|---|
| 推进 | `continue`、`wait`、`complete`、`fail` |
| 产出与材料 | `file`、`material` |
| 人工 | `interaction` |
| 业务状态与外部操作 | `business`、`transaction` |
| 编排 | `workflow` |
| 嵌套调用 | `call`、`observe`、`forward`、`answer`、`adopt`、`cancel_call` |

处理器声称的文件或外部结果都不算数，只有宿主写入的回执能进入下一步。

### 检查点

检查点保存继续执行所需的已提交事实：包摘要与契约、输入和文件引用、步号、处理器状态、上一步回执、待答问题。令牌、临时路径和进程句柄不写入检查点。调用内的状态放在检查点里，订单、库存这类跨调用的状态归业务实体或外部系统。

## 执行权与并发

集群没有 Raft、成员投票或主节点。每个作用域（`namespace` 加 `tenant`）对应一个项目的一项公开服务，由 PostgreSQL 中的一行 `runtime_authority` 作为唯一写权威。提交先锁定所需的权威范围，再用数据库时钟判断租约。

| 标识 | 作用范围 | 何时变化 |
|---|---|---|
| `generation` | 整个作用域的写入权 | 恢复备份或证明不完整的换主后换新，由管理器证明的[自动换主](../runtime/storage-and-recovery.md#自动换主)保持不变。旧世代的进程不能再写 |
| `epoch` | 一个请求的执行权 | 每次领取加一。旧执行者的提交被拒绝 |
| `tx_epoch` | 一个请求的事务处理权 | 每次领取事务租约加一 |
| `attempt` | 一次外部操作尝试 | 证明上一次未生效并封闭后才能新开 |

等待人工答复、定时或外部结果时，请求不占用执行者。恢复后任何兼容实例都能领取。租约时长、接管时机和故障表现见[租约与接管](../runtime/storage-and-recovery.md#租约与接管)。

开发 Host 用数据集独占锁代替这套机制，请求同样带代次和步号，内核的判断保持一致。

## 身份与重试

每类命令都有稳定的身份，重试沿用原身份。

| 身份 | 由谁给出 | 重复使用时 |
|---|---|---|
| `request_key` | 调用方 | 相同输入取回原受理结果，不同输入被拒绝 |
| `command_id` | 发命令的一方 | 取回原命令的结果 |
| 业务键与 `key_namespace` | 领域包声明，从输入中取值 | 同一笔业务不能在同一账本重复登记，换请求号也不行 |
| 目标流水号 | 外部系统 | 不同业务键出现同一流水时停止并核对 |

超时只说明没收到答复。先用原身份查询，再决定下一步。

## 外部业务操作

平台不使用跨系统的两阶段提交。外部操作按“登记、批准、许可、派发、取证”推进，每一步都先写账本。许可被消费后，结果视为未知，直到拿到可信证据。查无记录不能证明请求不会迟到，因此还需要目标支持封闭一次尝试。

需要多个目标配合时，领域包用 Saga 声明依赖、预留和逆向操作，由 Adapter 按内核给出的下一动作推进。失败后先停止正向派发，再按依赖倒序补偿。Saga 目标的出站凭据只配置给 Adapter 角色，处理器接触不到任何凭据。

接口、动作表和故障判断见[业务事务](../runtime/transactions.md)。

## 能力由谁决定

| 决定 | 负责方 |
|---|---|
| 需要什么能力，允许哪些模型、区域和数据用途 | L2 领域包，写在签名契约里 |
| 环境里有哪些实现可用，用什么凭据 | 部署配置 |
| 这一次用哪一个 | 内核的候选选择，在前两者的交集内排序 |
| 实际执行和计费证据 | L1 能力适配或 Agent 执行端 |

部署策略只能收紧包的约束。已经发出、费用未知的调用不会换一个模型重发。配置方法见[能力绑定](../runtime/capabilities.md)。

预检、分发、切换版本和受理新请求时使用同一个能力校验器。声明 `resources.execution_v1` 的服务能逐项核对。没有声明的旧服务走兼容路径，部分不兼容要到运行时才暴露，部署方可用 `require_execution_v1` 拒绝它们。

## 版本

- **请求冻结版本。** 受理时固定包摘要和契约。升级后，旧请求仍由能执行原包的实例完成。
- **发布指针只影响新请求。** 灰度、切换和回退改变后续受理使用的包，不撤销已经发生的业务操作。退款等业务回滚走事务补偿。
- **协议先扩后收。** 平台升级时，新旧进程在共同支持的协议版本内并行，全部就绪后再提高下限。步骤见[平台升级](../runtime/releases.md#平台升级)。
- **证据单向回流。** 生产侧按岗位导出获准的失败与交付记录，研发侧导入后用于改进。导入不会触发部署。

## 取舍与限制

| 选择 | 得到 | 代价 |
|---|---|---|
| 单一二进制、多种角色 | 开发与生产使用同一份内核 | 每个节点都要按角色收紧配置和系统权限 |
| PostgreSQL 单写权威 | 不需要自建共识，执行权判断集中在一次事务里 | 一个作用域的写入能力受单个主库限制，换主依赖外部的数据库高可用方案 |
| 处理器无状态、只返回效果 | 任意实例可以接管，处理器无法绕过授权 | 每一步都要落库，跨调用状态要显式建模 |
| 许可、派发与取证分离 | 崩溃后能查清一笔扣款是否已经发生 | 目标系统必须支持防重、查单和封闭尝试 |
| 生产拒绝宿主扩展 | 执行环境小，权限边界清楚 | 依赖 Git 或工程容器的服务只能留在开发 Host |

`domain-onboarding` 与 `software-development` 声明了工程扩展，只在开发 Host 运行，用来生产能部署到集群的业务包。逐项支持范围见[哪些包能在生产运行](../runtime/README.md#哪些包能在生产运行)。

为每个租户声明数据库账户后，数据库按账户隔离作用域，见[数据库账户与租户隔离](../runtime/storage-and-recovery.md#数据库账户与租户隔离)。只用单一账户时是逻辑隔离，该账户能访问库内的全部作用域。对象存储不做这层隔离。不同客户的生产数据应使用独立的数据库、存储桶和密钥。平台还没有组织级的统一隔离，见[组织归属](organization-boundaries.md)。

<a id="九验收证据"></a>

## 验收证据

自动化用例在本机的独立进程、容器化 PostgreSQL 17、MinIO 和模拟业务目标中运行（详见[已验证的范围](../runtime/README.md#已验证的范围)）。这些套件已接入 [`.github/workflows/runtime.yml`](../../.github/workflows/runtime.yml) CI 流水线自动执行，不在本地 `check.sh` 中，修改运行时代码后建议本地主动运行。

| 场景 | 验证内容 |
|---|---|
| [取消与停止](../../tests/entrypoints/runtime_states.py) | 同一 ZIP 在两种环境中于等待人工交互、执行计算及外部操作已派发时取消，状态序列一致；验证集群中拒绝、撤权与节点失联后的状态及原因 |
| [parity · 逐步对照](../../tests/entrypoints/runtime_parity.py) | 同一 ZIP 在两种环境中的逐步轨迹、原因、写入与外部调用次数，分别与人工编写的[期望表](../../tests/fixtures/parity/expected.json)逐项核对；`planted` 为反例自测模式，刻意启用错误内核规则以验证对照表能够检出差异 |
| [replay · 离线回放](../../tests/entrypoints/runtime_replay.py) | 环境销毁后重算历史，核对清理后的签名归档，解释器不符时停住并保留原单 |
| [J · 边界](../../tests/entrypoints/runtime_boundary.py) | 定时与迟到回调、旧答复、跨请求冲突、终态归档 |
| [T · 事务](../../tests/entrypoints/runtime_binding.py)与[批次](../../tests/entrypoints/runtime_binding_batch.py) | 丢失响应后只扣款一次，批次部分失败，取消后冲正 |
| [E · 恢复](../../tests/entrypoints/runtime_recovery.py) | 节点停顿后由其他实例接管，对象存储中断，旧世代拒写 |

各阶段的实测结果和未覆盖项记录在[运行时计划](../plans/domain-service-runtime/PLAN.md)与[增强计划](../plans/domain-service-runtime-enhancement/PLAN.md#实施进度)。独立物理机、真实商户或 ERP、跨机房切换和生产容量没有验证过。
