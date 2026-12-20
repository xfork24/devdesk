# devdesk-host 多机多进程水平扩展改造计划

**状态：2026-12-21 待评审，未实施。** 本文是方案，不代表已实现的 API、表结构或已通过的验收。依据 `restore/cleanup-regressions`（`b33f2197`）的源码盘点编写，行号以该提交为准。

## 0. 目标与非目标

**目标**

1. **调度水平扩展。** 工作流、会话（Agent turn）、工具和领域服务请求的调度可以分布到 N 个 Host 节点。单个节点故障后，它承担的负载在有界时间内由其他节点接管。
2. **存储水平扩展。** 项目数据、制品和载荷的总容量与写吞吐随节点数线性增长，不再受单机磁盘和单个 SQLite 写者的限制。
3. **保留现有正确性不变量。** 包括：Intent-First；`command_id` + `resource_versions` 乐观并发；`epoch`/`domain_epoch` 过期拒绝；配置源按 `identity:revision` 只增；四种驱动共用派发、准入和完成规则。
4. **单机模式仍是默认形态。** 不配置集群时，行为与今天完全一致：同一个二进制，同一套 SQLite 布局。

**非目标**

- **单个项目内多写者。** 同一时刻一个项目只有一个属主节点。单个项目的负载超过一台机器的情况不在本计划范围内，见 §9。
- **跨组织联邦。** 已由 [阶段六 组织协作与多 Host](../agent-teams-roadmap/06-organization/PLAN.md) 的 `PeerTransport` 覆盖。本计划针对同一运营方内部的集群，节点之间互信。
- **项目数据整体迁到 Postgres。** 理由见 §2.3。

## 1. 现状：Host 被绑在单进程、单机上的地方

| 类别 | 现状（证据） | 对分布式的影响 |
|---|---|---|
| 数据集独占锁 | 在 `.devdesk.lock` 上用 `fs2::try_lock_exclusive` 加锁（`crates/adapters/src/storage/dataset.rs:99-107`）；每个项目库再加一次（`sqlite_store.rs:56`），全局库同样（`configuration/catalog.rs:31-33`） | advisory flock 只在本地文件系统上可靠；没有属主身份、租期和故障转移 |
| 项目已经是分区单位 | 每个项目有独立的 `project.sqlite3` 和目录；`workspace/projects.rs:557-566` 已会跳过被其他 Host 锁住的项目 | **这是最大的可利用点**：按项目分片几乎现成 |
| 布局契约 | `dataset_layout.contract = 'single-host-resource-v2'`（`dataset.rs:158-176`） | 需要新增集群布局契约 |
| 启动核对 | `bootstrap_recovery.rs:44-70` 把所有处于 `dispatching/running/waiting_interaction` 的 turn 标为 `needs_reconciliation`；`live_runs.rs` 在关停时也做全量处理 | 第二个进程一启动，就会把第一个进程的在途 turn 全部打断；必须收窄到本属主 |
| 内存序号 | `crates/core/src/lib.rs` 的 `event()` 用 `last+1`；`write.rs:156` 用 `max(sequence)+1` | 依赖单写者。单项目单属主时可以保留，但要显式断言 |
| 调度循环 | `scheduler_loop`（`main.rs:946-1016`）加 `tick_on_host`（`scheduler.rs:75-506`），只遍历本进程 `opened` 的引擎；8 线程固定池（`runtime/background.rs:15`）；预留计数在内存里 | 只调度本进程打开的项目，天然可以按项目分片；但**全局并发上限**只在进程内生效 |
| 领域服务运行器 | `services/runner.rs:15-70` 选出 `queued/running/cancelling` 的行，只靠内存里的 `active` 去重 | 两个进程会重复执行同一个请求，必须改成数据库认领 |
| 领域服务账本 | `services/store.rs:47-90` 直接用 rusqlite 打开 `core/domain-services.sqlite3`，有自己的 schema，绕过端口；webhook outbox 没有认领者 | 属于全局共享状态，必须进入共享控制面 |
| Agent 会话 | `RuntimeWorkers` 放在内存（`harness/mod.rs:57-77`）；`docker start --attach` 的 stdin/stdout 管道属于本进程（`docker.rs:1689-1697`）；运行中的 worker 不能重新附着（`runtime_workers.rs:525`） | 会话与发起它的进程同生共死，故障转移只能走"停止 + 核对" |
| MCP 桥 | 每轮起一个本机临时端口的 axum 服务（`harness/bridge.rs:21-60`），Mailbox 在内存 | 容器只能回连本机 |
| Docker | `require_local_daemon` 只接受 `unix://`（`docker.rs:389-410`）；bind mount 用宿主路径；容器标签是 `devdesk.root=<本地路径>` | 执行必须与项目目录在同一台机器 |
| Git 工作区 | `<project>/repository` 和 `execution/worktrees/*`，用 flock `GitLease` 协调（`engineering-adapters/src/git/mod.rs:18-47`） | 同上 |
| 载荷与制品 | `payloads/packs` 的 `pread`、`artifacts/`、`history/`、`feature.sqlite3` 缓存全在本地盘；`ProjectStore::root() -> String`（`ports.rs:772`）把路径泄漏给调用方 | 没有远端存储层，端口里带着文件系统假设 |
| SSE | `event_hub.rs` 的 `Notify/watch` 由进程内的 `store.subscribe_changes` 驱动，另有 1 s 兜底轮询；回放读持久 `events` 表的游标，用 `Last-Event-ID scope:cursor` 续传 | **游标协议已能跨进程**，只有唤醒路径是本地的 |
| 会话与租约 | 浏览器会话存在 `core/sessions-{port}.json`；领域页面沙箱租约在内存（`domains/sandbox.rs:13`）；`domain_epoch` 是 `tokio::watch` | 请求落到别的节点就失效 |
| 凭据 | 存在 OS Keychain，服务名是 `devdesk.<sha256(数据集路径)>`（`security/credentials.rs:260-268`）；Codex OAuth 放在 `core/credentials/codex/` | 与机器和路径绑定 |
| 进程级静态量 | `GLOBAL_POOL`（领域 worker）、`REGISTRY`（外部扩展）、`PROJECTIONS`、`CREATE_LOCKS`、`DRIVING`，以及连接池里的 `archive_publication/payload_publication` RwLock（`connection_pool.rs:196-202`） | 单项目单属主时大多无害；跨项目的要逐个甄别 |
| 已有的分布式地基 | `operations`（按 `command_id` 重放）、`resource_versions` CAS、单调递增的 `events.id`、`extension_operations.dedup_key`、`orchestration_leases(epoch, expires_at)`、`session_live_workers` 与显式核对授权、跨连接失效用的 `catalog_clock` | 正确性全部落在 SQL 里，可以直接沿用 |

**结论。** 正确性已经由数据库保证，活性（准入、在途 worker、桥、唤醒）留在进程里。风险最低的路线是**按项目分片 + 共享控制面**，不走共享数据库多写者。

## 2. 目标架构

```
                ┌──────────────── 边缘路由（无状态，N 个）─────────────────┐
 浏览器 / L3 ──▶│ 认证会话；按 project_id / request_id 路由；代理 SSE        │
                └───────────────┬──────────────────────────┬──────────────┘
                                │ 内部 RPC（mTLS）            │
        ┌───────────────────────▼───┐              ┌───────▼───────────────────┐
        │ Host 节点 A（属主：P1、P2） │    ...       │ Host 节点 C（属主：P7…）   │
        │ 调度器 / 运行器 / 领域 worker│             │                           │
        │ 本地：project.sqlite3      │             │ 本地：project.sqlite3      │
        │       repository/worktrees │             │       repository/worktrees │
        │ Docker（本地 unix socket） │             │ Docker                     │
        └──────┬──────────────┬─────┘              └──────┬──────────────┬─────┘
               │              │                           │              │
      ┌────────▼──────┐  ┌────▼────────────────┐          │              │
      │ 控制面数据库    │  │ 对象存储（S3/MinIO） │◀─────────┘              │
      │ Postgres       │  │ 载荷包、制品、历史归档 │                        │
      │ 节点、项目租约、 │  │ 项目库连续复制（WAL）│◀───────────────────────┘
      │ 全局配置、服务账本│  └─────────────────────┘
      │ 会话、授权、配额 │   通知总线：Postgres LISTEN/NOTIFY（可换成 NATS）
      └───────────────┘
```

### 2.1 四个平面

| 平面 | 内容 | 存放 |
|---|---|---|
| 控制面（共享） | 节点注册与心跳、项目租约与放置、全局配置源（global scope 的 `source_definitions`）、领域包注册与 epoch、领域服务账本（请求、事件、webhook outbox、授权）、浏览器会话与沙箱租约、全局并发和模型配额、凭据（加密） | Postgres；单机模式下仍用现有 SQLite（同一端口，两种实现） |
| 项目数据面（分片） | `project.sqlite3`、项目内事件、operations、resource_versions、编排租约 | 属主节点本地盘；连续复制到对象存储，用于灾备和迁移 |
| 大对象面（共享） | payload packs、artifacts、history 归档、工作流 pack | 对象存储，按内容寻址；本地盘只做读缓存 |
| 执行面（跟随属主） | Agent 容器、MCP 桥、领域 worker、git 仓库与 worktree | 属主节点本机；仓库可以从远端 git 加 checkpoint 重建 |

### 2.2 一个项目只有一个属主（fencing）

- 控制面建表 `project_leases(project_id PK, node_id, epoch, expires_at, state)`。每次换属主，`epoch` 单调递增，作为 **fencing token**。
- 属主在项目库里写入 `ownership(id=1, node_id, epoch)`。每个写事务在 `resource_commits/commit.rs` 的 `BEGIN IMMEDIATE` 之后，先确认本地缓存的租约还没过期且留有安全余量（例如 TTL 30 s，余量 10 s），否则拒绝提交，返回 `project_not_owned`。
- 外部副作用（Intent-First 写下的 intent）带上 `ownership_epoch`。对账时，旧 epoch 的 intent 只能被核对，不能再次执行。
- flock 保留，作为同机双进程的第二道防线，但不再是唯一防线。

### 2.3 为什么项目库不迁 Postgres

项目库大量依赖 SQLite 专有特性：
- json_extract 生成列及其索引；
- 大量触发器；
- `WITHOUT ROWID`；
- ATTACH 挂载的投影（`feature_projection::mount`）；
- `PRAGMA user_version` 迁移；
- `SqliteStore::load_with` 全量装载 `ProjectState`。

整体迁移等于重写存储层，而单项目单属主时 SQLite 已经够用。按项目分片后，存储容量和写吞吐随节点线性扩展，这正是本计划的目标。Postgres 只承载控制面：那部分 SQL 简单、数据量小、又必须共享。

## 3. 分阶段实施

每个阶段都可以独立合入，合入门槛是单机模式回归全绿。后一阶段依赖前一阶段的接口，不依赖前一阶段的部署。

### P0 端口收口与节点身份（只重构，不改行为）

| 工作项 | 内容 | 主要位置 |
|---|---|---|
| P0.1 节点身份 | 引入持久的 `node_id`：单机模式在数据目录内生成，集群模式由配置指定。用它替换零散的进程标识，包括 `Lifecycle.instance`、`materials::HOST` 和 `bootstrap` 里的 `startup` | `host/src/lifecycle/authority.rs`、`transport/materials.rs` |
| P0.2 服务账本端口化 | 把 `services/store.rs`、`webhooks.rs`、`release.rs`、`feedback.rs` 里的裸 rusqlite 收到 `ServiceLedger` 端口后面：core 声明，adapters 实现 | `crates/host/src/services/*` → `crates/core/src/application/ports.rs` |
| P0.3 去掉 `root()` 泄漏 | `ProjectStore::root()` 的调用方（`FileArtifacts`、`NativeTools::for_host`、`workspace/mod.rs:79-83` 的 scratch 目录）改为向端口要能力（`ArtifactStore`、`ScratchSpace`），路径只出现在 adapters 内部 | `ports.rs:772` |
| P0.4 会话与沙箱租约端口化 | 把 `sessions-{port}.json`、内存里的 `sandboxes` 租约和 `domain_epoch` watch 分别抽象为 `SessionStore`、`LeaseStore`、`EpochFeed` | `transport/sessions.rs`、`domains/sandbox.rs`、`main.rs:51-64` |
| P0.5 序号显式化 | 给 `event()` 和 `write.rs:156` 的内存序号加断言（调用时必须持有项目写租约），并写进代码注释和 `docs/design/data-and-recovery.md` | `crates/core/src/lib.rs` |
| P0.6 架构守卫 | 在 `check-architecture.sh` 增加规则：host 不得直接依赖 rusqlite。迁移期用白名单，逐项清零 | `scripts/check/` |

**验收。** `cargo test --workspace` 和 `check-style.sh` 全绿；行为无变化；每个新端口都有 SQLite 实现和契约测试。

### P1 抽离控制面（仍以单节点运行）

| 工作项 | 内容 |
|---|---|
| P1.1 控制面 schema | 新增 `sql/cluster/schema.sql`，包含：`nodes(node_id, address, version, capacity, heartbeat_at)`、`project_leases`、`project_placement`、`service_requests` 及其事件和 outbox（带 `claimed_by, claim_expires_at`）、`sessions`、`sandbox_leases`、`quotas`、`credentials`（密文） |
| P1.2 Postgres 适配器 | 在 `adapters/src/cluster/postgres/*` 实现 P0 的各个端口。全局 `source_definitions` 保持只增：用 Postgres 触发器复刻现有 `catalog_source_update` 规则和 `catalog_clock` 递增 |
| P1.3 双实现开关 | `devdesk-host --control-plane sqlite`（默认，即现状）或 `postgres://...`。单机模式不引入新依赖 |
| P1.4 凭据 | `CredentialStore` 增加"控制面加密存储"实现：信封加密，主密钥来自 KMS 或环境注入。Keychain 实现保留给单机。Codex OAuth 文件迁入同一存储 |
| P1.5 通知总线 | 新增 `ChangeFeed` 端口：单机沿用进程内的 `subscribe_changes`，集群用 Postgres `LISTEN/NOTIFY`，只通知"scope X 有新游标"，不带数据。SSE 保持"持久游标回放 + 唤醒"的模型 |

**验收。** 同一套集成测试分别用 SQLite 和 Postgres 控制面运行（CI 矩阵）；`schema_contracts` 测试覆盖 cluster schema。

### P2 项目租约与按项目分片（核心阶段）

| 工作项 | 内容 |
|---|---|
| P2.1 租约获取与续约 | 节点启动后注册并发送心跳；从 `project_placement` 取出分配给自己的项目，用 CAS 获取 `project_leases`（`epoch+1`）；后台续约。续约失败时，立即停止该项目的调度和提交 |
| P2.2 写入 fencing | 在 `resource_commits/commit.rs` 的提交路径上校验租约；intent 记录 `ownership_epoch`；`orchestration_leases` 的 `epoch` 与项目 epoch 组合使用 |
| P2.3 收窄启动与关停核对 | `bootstrap_recovery.rs` 只在获取租约之后，处理本节点新获取的项目；`stop_owned_runtime` 只处理本节点持有的项目；`session_live_workers` 记录 `node_id` |
| P2.4 调度器按租约打开项目 | `scheduler.rs` 的 `opened` 改由租约集合驱动。租约丢失时卸载引擎，本地 worker 走"停止 + 待核对"，不再写库 |
| P2.5 服务请求认领 | `services/runner.rs` 用 `UPDATE ... SET claimed_by, claim_expires_at WHERE <认领已过期> RETURNING` 认领请求。请求按 `project_id` 路由给项目属主执行；webhook outbox 同样认领 |
| P2.6 全局并发与配额 | `global.concurrency()` 和模型提供方的并发改为控制面 `quotas` 上带租期的令牌：节点批量预取，到期归还。替代进程内的 `reserve_count` |
| P2.7 跨项目调用 | `workflow.delegation.*` 和领域服务的 `call` 效果：目标项目不在本节点时，经内部 RPC 投递给目标属主。沿用现有的持久 outbox 和 `command_id` 幂等，保证至少一次投递且幂等 |
| P2.8 布局契约 | 新增 `dataset_layout.contract = 'cluster-project-v1'`。单机数据可以一次性纳管（写入 ownership 行），不改数据格式 |

**验收。** 在 `tests/cluster/` 下用 docker compose 搭 3 个节点 + Postgres + MinIO，覆盖以下场景：
- 项目在节点间均匀分布；
- 对一个节点 `kill -9` 后，它的项目在 ≤ 2×TTL 内被接管，在途 turn 进入 `needs_reconciliation`，按现有核对流程收敛；
- 僵尸节点（进程暂停后恢复）的提交被 fencing 拒绝，外部副作用不重复；
- 两个节点并发认领同一个服务请求时只执行一次；
- 全局并发上限在集群层面成立。

### P3 大对象面与项目库复制

| 工作项 | 内容 |
|---|---|
| P3.1 对象存储端口 | 新增 `BlobStore`（put/get/range/exists，按 sha256 内容寻址），实现两种：本地目录（即现状）和 S3 兼容存储 |
| P3.2 载荷与制品迁移 | `payload_store.rs` 的 pack 改为"先写本地，异步上传；读时先查本地缓存，未命中再按 range 拉取"。`file_artifacts.rs`、`history_archive.rs` 和工作流 pack 同样处理。`feature_cache` 保持纯本地（可重建） |
| P3.3 项目库连续复制 | 属主把 `project.sqlite3` 的 WAL 帧和定期快照推到对象存储（Litestream 方式），并记录复制位点。新属主获取租约后，先从对象存储恢复到本地再打开 |
| P3.4 发布锁 | 单属主下保留 `connection_pool.rs` 里的进程内锁 `archive_publication/payload_publication`。先上传对象，再发布指针，保证读者不会看到悬空引用 |
| P3.5 迁移与再平衡 | `project_placement` 支持主动迁移，步骤：源节点停顿（复用 `preview -> quiesce -> apply` 的停顿机制）→ 刷完复制 → 释放租约 → 目标节点获取租约并恢复 → 核对。放置器按节点容量和项目负载打分 |

**验收。**
- 某节点整盘丢失后，它的项目在另一节点恢复。RPO 等于复制滞后，目标 ≤ 5 s；已发布的载荷和制品零丢失。
- 主动迁移时，前端只看到一次短暂的 `project_moving`；SSE 用 `Last-Event-ID` 无缝续上。

### P4 边缘路由与前端接入

| 工作项 | 内容 |
|---|---|
| P4.1 路由角色 | `devdesk-host --role edge`：无状态，用控制面的 `sessions` 认证会话，按 `project_id` / `request_id` / `domain_id` 查放置表，把请求转发给属主节点。内部通信用 mTLS，可复用 `peer_link` 的 ed25519 身份，或单独建集群 CA |
| P4.2 RPC 分类 | 依据 `crates/spi/src/rpc_contracts.json` 的 access class，给每个方法标注路由键：项目内方法按 `project_id` 路由；全局只读方法（配置目录、领域包列表）任意节点都能回答；全局写方法（配置发布、领域包上线、授权）走控制面，完成后广播失效 |
| P4.3 SSE | 边缘直接代理到属主。属主切换时边缘断开连接，客户端带 `Last-Event-ID` 自动重连到新属主（现有游标协议已支持） |
| P4.4 领域页面沙箱 | `query.domain.sandbox` 租约和 `asset_token` 存入控制面；静态资源按包 digest 从对象存储或任意节点提供 |
| P4.5 领域服务外部接入 | `/v1/...` 和 `/service/*` 先在边缘按 `project_id` 路由；`ds_…` 令牌校验和失败节流计数移入控制面 |
| P4.6 Host/Origin 校验 | `main.rs:127-136` 的单一 authority 改为集群对外域名；内部节点地址不对外暴露 |

**验收。** 按 [单 Host 并发](../single-host-concurrency/PLAN.md) 的浏览器容量矩阵测试，3 个节点下吞吐接近线性增长；任意一个边缘实例重启不影响会话。

### P5 执行面解耦（可选，按需实施）

只有当执行资源（CPU/内存/GPU）需要独立于项目属主扩展时才做。

| 工作项 | 内容 |
|---|---|
| P5.1 Runner 守护进程 | 执行节点运行 `devdesk-runner`，管理本机 Docker。属主通过网络流驱动 JSONL 协议，替代 `docker start --attach` 的管道；帧带序号，支持断线后重新附着 |
| P5.2 工作区同步 | 属主把 worktree 以 git bundle 或 checkpoint 下发给 runner，结果以提交回传；不再 bind mount 属主的路径 |
| P5.3 MCP 桥网络化 | 桥监听在 runner 上，经认证隧道回连属主执行工具；`require_local_daemon` 只在 runner 内部检查 |
| P5.4 会话可迁移 | `session_live_workers` 记录 runner 和流位点。属主切换后，新属主可以重新附着，不必强制停止 |

## 4. 关键设计决定

| 决定 | 选择 | 理由 |
|---|---|---|
| 分区单位 | 项目 | 已有独立的库和锁；工作流、会话、OCC 都在项目内闭合 |
| 共享控制面 | Postgres | 需要跨节点 CAS 和 LISTEN/NOTIFY，运维成熟；数据量小，SQL 简单 |
| 互斥机制 | 租约 + 单调 epoch fencing | flock 跨机不可靠；fencing 能挡住 GC 停顿或网络分区之后的僵尸写 |
| 事件分发 | 持久游标回放 + 轻量唤醒 | 现有协议已支持跨进程；总线只通知"有新数据"，丢消息时退化为 1 s 轮询 |
| 项目库 | 保持 SQLite：属主本地存放，复制到对象存储 | 不必重写存储层；单个项目的负载远小于一台机器的能力 |
| 单机模式 | 同一个二进制，默认配置不变 | 本地优先是产品定位 |

## 5. 对现有不变量的影响

- **Intent-First。** intent 增加 `ownership_epoch`。新属主对结果未知的副作用先核对再重试（现有规则不变）；旧 epoch 的 intent 禁止再次执行。
- **`command_id` + `resource_versions`。** 不变。P2.7 的跨节点投递正是靠它保证幂等。
- **`epoch`/`domain_epoch`。** `domain_epoch` 由控制面单点递增，经总线广播；节点本地的 watch 改为订阅总线。
- **配置源只增。** Postgres 侧用触发器保持只增，`catalog_clock` 照样跨节点驱动缓存失效。按维护者决定，`source_immutable_update` 目前已移除（见 [清理审计](../../cleanup-audit.md)），集群实现与单机保持一致，不额外加严。
- **四种驱动共用规则。** 调度只在属主节点进行，四种驱动不需要区别对待。

## 6. 风险与对策

| 风险 | 对策 |
|---|---|
| 租约已过期，进程仍在写（GC、挂起、分区） | 每次提交前检查本地租约余量；外部副作用带 epoch；对象存储写入用条件写（If-None-Match） |
| 控制面成为单点 | Postgres 主备。控制面短暂不可用时，节点继续服务已持有且未到期的项目，但不获取新项目 |
| 复制滞后导致故障转移时丢数据 | 提供可选项（默认关闭）：等复制位点追上后才把回执（receipt）返回给外部调用方；对 RPO 设告警 |
| 热点项目 | 只能纵向扩展所在节点；放置器支持"独占节点"标签 |
| 漏掉进程内静态量 | 用 P0.6 的守卫，并逐个评审 §1 列出的静态量；集群测试里在同一台机器上起两个节点进程覆盖这类问题 |
| 改造面大 | 每个阶段独立合入，单机回归全绿才能合入 |

## 7. 测试与验收总表

| 编号 | 场景 | 通过条件 |
|---|---|---|
| C1 | 单机回归 | 默认配置下 `cargo test --workspace` 和 `check.sh` 全绿，数据格式不变 |
| C2 | 控制面双实现 | 同一个集成套件在 SQLite 和 Postgres 控制面上都通过 |
| C3 | 分片与接管 | 3 个节点，`kill -9` 其中一个，≤ 2×TTL 内项目被接管，核对后工作流继续 |
| C4 | 僵尸 fencing | 属主暂停超过 TTL 后恢复，它的写入和副作用全部被拒绝且不重复 |
| C5 | 服务请求唯一执行 | 并发认领时每个请求恰好有一个执行者；webhook 至少投递一次，且签名幂等 |
| C6 | 全局配额 | 集群层面的并发不超过配置上限 |
| C7 | 迁移 | 主动迁移期间前端只出现一次可恢复的中断，SSE 游标连续 |
| C8 | 整盘丢失 | 从对象存储恢复，已发布载荷零丢失，RPO 达标 |
| C9 | 容量 | 同一负载模型下，3 节点吞吐 ≥ 单节点的 2.5 倍 |

## 8. 工作量粗估

| 阶段 | 规模 | 主要风险 |
|---|---|---|
| P0 | 中，约 2–3 周，以重构为主 | `root()` 的调用方很分散 |
| P1 | 中，约 3 周 | 服务账本的 SQL 方言迁移 |
| P2 | 大，约 4–6 周 | 核对收窄；fencing 要覆盖所有提交路径 |
| P3 | 大，约 4 周 | 载荷包按 range 读取的性能；复制位点 |
| P4 | 中，约 3 周 | RPC 路由键要全覆盖 |
| P5 | 大，按需 | 协议的重新附着 |

## 9. 后续可选方向

- **单项目多写者。** 需要把 `operations`/`resource_versions` 迁到共享库，并给 `turns/executions/extension_operations` 加认领列。代价最高，只有出现单个项目负载超出一台机器的实际情况时才评估。
- **与组织联邦合流。** 整个集群对外作为一个"组织 Host"，对接 `PeerTransport`。
