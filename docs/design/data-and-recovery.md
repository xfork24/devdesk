# 存储、并发与恢复

DevDesk 采用嵌入式 SQLite 承载结构化状态与索引，采用内容寻址与分层归档存储承载大体积正文、产物与终态工作包。由于 Docker 容器、Git 仓库与远端服务位于数据库事务之外，系统通过**乐观并发控制（OCC/CAS）**、**命令幂等**与 **Intent-First 异步核对**保证单机高并发写入与崩溃后的可追踪恢复。

## SQLite 基线与数据目录布局

### 数据集契约与版本基线

| 契约项 | 当前值 | 兼容性规则 |
|---|---|---|
| 数据集标记文件 | `devdesk-profile-runtime-v2` | 不兼容旧数据集原地拒载，避免静默破坏数据 |
| 全局库布局与版本 | `single-host-domain-packages-v1` / **`user_version = 25`** | 全局库 `v24` 须停机运行离线升级命令 `devdesk-host storage upgrade-global --data PATH` 升至 `v25` |
| 项目库与全局讨论库版本 | **`user_version = 65`** | 在写入前拒绝 `v64` 及更早的库，包括旧的 `engineering.sqlite3` 布局。保留并归档旧目录，再使用空目录初始化 |

项目工程库通过 `dataset_layout` 表记录其演进形态，当前包含 4 种布局契约：

1. `single-host-resource-v2`：基础单 Host 资源与版本化提交布局。
2. `single-host-resource-v2-cold-history`：启用冷历史分块压缩归档（`$devdesk_history_v1`）。
3. `single-host-resource-v2-feature-packs`：启用终态工作项不可变打包（`devdesk-feature-pack/v1`）。
4. `single-host-resource-v2-feature-projection`：启用可随时丢弃重建的 SQLite 只读工作流展示投影。

### `./data` 目录拓扑

默认数据父目录为 `./data`（可通过 `--data` 指定）：

```text
data/
├── core/
│   ├── global.sqlite3                           # 全局配置源、默认选择、项目目录与全局设置 (v25)
│   ├── domain-packages.sqlite3                  # 领域包安装登记、活动代次与 ZIP 索引
│   ├── conversations/global/project.sqlite3 # 全局讨论库 (v65，虚拟项目 ID 00000000-0000-4000-8000-000000000000)
│   └── projects/<project-id>/                   # 空领域 / Core 项目目录
└── <domain-id>/
    ├── .devdesk-domain-storage                  # 领域目录归属校验标记
    └── projects/<project-id>/                   # 领域项目目录（或位于用户配置的外部 domain_storage）
        ├── project.sqlite3                  # 项目工程库 (v65)
        ├── artifacts/                           # 封存产物元数据与引用
        ├── payloads/                            # 内容寻址大正文存储
        ├── history/                             # 32 MiB Gzip 冷历史归档块
        ├── workflows/<work-id>.pack             # 终态工作项不可变归档包
        └── cache/<work-id>/                     # 已归档工作项的按需 SQLite 读缓存 (7 天 TTL)
```

外部调用者必须通过带显式作用域的 RPC 接口访问数据，严禁直接修改 SQLite 表或目录文件绕过校验。SQL 迁移基线索引见 [`sql/README.md`](../../sql/README.md)。

### v65 通用扩展账本

| 表 | 作用 |
|---|---|
| `extension_operations` | 保存扩展操作的意图、回执及 `runnable`、`blocking` 状态，供后台 `Extensions` 阶段调度和项目活动检查。 |
| `extension_resources` | 保存扩展资源及其版本。Git 工作区和代码版本使用此表。 |
| `extension_state` | 保存扩展命名空间内的版本化状态。外部扩展可经 Host 回调在当前作用域内读写。 |

L0 通过 `resource_versions` 核对并发版本。封存终态工作项时，Host 按归属带走相关操作、资源、状态和版本，清理时保留其他工作仍引用的记录。工程扩展的仓库操作已迁入此账本。项目维护命令 `storage migrate` 适用于 Host 能打开的布局，旧 v64 项目库和讨论库需遵守上面的归档与重建流程。参见[项目基线 SQL](../../sql/project/schema.sql)和[扩展账本实现](../../crates/adapters/src/extensions/extension_ledger.rs)。

## 存储分层与数据生命周期

为避免长期运行导致单 SQLite 数据库膨胀并拖慢高频事务，项目存储划分为六层协同子系统：

| 子系统 | 源码入口 | 机制与职责 |
|---|---|---|
| **内容寻址正文存储** | [`payload_store.rs`](../../crates/adapters/src/storage/payload_store.rs) | 将大体积交付、协议与观察正文按内容摘要外置至 `payloads/`（单产物上限 64 MiB，读取时核验 SHA-256），库内仅保留轻量索引 |
| **冷历史分块归档** | [`history_archive.rs`](../../crates/adapters/src/lifecycle/history_archive.rs) | 将已消费的旧 `workflow_output`、操作回执与历史正文打包写入 32 MiB 上限的 Gzip 压缩块（`history/`），库内替换为 `$devdesk_history_v1` 指针并回收散文件 |
| **不可变终态工作包** | [`feature_pack`](../../crates/adapters/src/lifecycle/feature_pack/mod.rs) | 当工作项及其整个工作流树终结（无活动写者、主管调度权或待核对操作，且无需原地重试）后，Host 自动将其封包为 `workflows/<work-id>.pack`（格式 `devdesk-feature-pack/v1`，含 `feature.sqlite3`、带成员摘要的 `feature.json`、正文与可归属的 Git 操作日志），核验成员后从主项目库清退原记录并回收空闲页；干净且可由分支恢复的 Git 工作树一并清理 |
| **归档工作读缓存** | [`feature_cache.rs`](../../crates/adapters/src/lifecycle/feature_cache.rs) | 查看已归档工作项时，Host 在后台将其预取解压至 `cache/<id>/` 提供索引化分页与 SHA-256 原文件读取；按最后访问时间自动淘汰超过 **7 天**的缓存，缓存删除后可从 `.pack` 无损重建 |
| **可丢弃展示投影** | [`feature_projection.rs`](../../crates/adapters/src/lifecycle/feature_projection.rs) | 维护面向工作台列表与流程详情的加速 SQLite 投影表；投影严格派生自已提交事实与事件游标，可随时通过重建命令按固定事件位置重新生成 |
| **永久清理（Purge）** | [`domain_work_purge.rs`](../../crates/adapters/src/lifecycle/domain_work_purge.rs) | 对应 `domain.entity.purge`，仅允许人工对无阻塞活动（无活跃执行、工作流步骤、平台操作或仓库操作）的领域父子对象执行物理清除：先退役项目索引再删 `.pack` 文件，并保护仍被其他在线记录共享的旧正文；受阻时返回带 `error.data.blocker` 的 `domain_entity_busy` |

已有项目在 Host 独占打开时将 `features/` 原子改名为 `workflows/`。包内容、文件名和索引摘要沿用原值。一个工作包按工作项保存，可以包含同一工作项的根流程和子流程。

### 离线存储维护 CLI

停机状态下（不再有 Host 持有数据集锁），运维人员可通过 `devdesk-host storage` 执行显式维护命令：

| 子命令 | 作用 |
|---|---|
| `storage upgrade-global --data PATH` | 持独占锁在数据集外备份 `v24` 全局库后，将其离线升级至 `v25` 并保留全部领域包安装记录 |
| `storage migrate --data PATH --project ID` | 执行项目存储结构迁移与布局对齐 |
| `storage compact --data PATH --project ID` | 合并仍被引用的正文对象，逐条校验摘要后回收散落文件 |
| `storage archive --data PATH --project ID` | 对已停止且无在途容器的项目执行冷历史归档与终态原生会话目录清退 |
| `storage archive-feature --data PATH --project ID` | 将符合条件的旧终态工作项发布为 `.pack`（核验读回后可带 `--retire-sources` 清退旧文件与干净工作树） |
| `storage split-feature --data PATH --project ID --feature FID` | 为既有旧格式工作包补齐命令回执与版本索引，并清退主项目库中的冗余副本 |
| `storage rebuild-workflow-display --data PATH --project ID` | 按固定项目事件位置批量重建 `v65` 工作流展示投影并校验数量与引用 |

## 并发控制与命令幂等

- **乐观并发控制（OCC / CAS）**：所有可变资源在 `resource_versions` 表维护单调版本号。命令提交时必须携带读取到的 `expected_revision` 或精细 `preconditions`（如 `plan_revision_id`、`control_version`、`expected_step_revision`）。`core` 构造有限读写集合，存储适配器在极短 SQLite 事务内原子校验版本并递增提交；一旦冲突立即返回 `revision_conflict`，绝不静默覆盖他人修改。
- **幂等性（`command_id`）**：每条写命令携带唯一 `command_id`。相同 `command_id` 与相同请求指纹重放时直接返回原提交回执；相同 `command_id` 篡改参数则被拒绝。SQLite 锁忙仅对同一已准备事务做有限退避重试，绝不重新触发外部进程或重复派发。
- **读写解耦**：普通查询从已提交快照或有版本视图读取，不持长业务写锁；权限判定、版本比对与终态提交始终以主存储强校验为准。

## Intent-First 外部操作与核对

跨 SQLite、Docker、文件系统与 GitHub 的动作无法放入同一个 ACID 事务，因此严格采用四步 **Intent-First** 模式：

```mermaid
flowchart LR
    I["1. 写入 Intent<br/>(短事务持久化身份与输入)"] --> E["2. 事务外执行<br/>(调用容器/Harness/Git/远端)"]
    E --> O["3. 采集回执 Receipt<br/>(核对原操作归属)"]
    O --> C["4. 状态提交<br/>(推进业务版本与事件)"]
    E -.->|"超时 / 进程中断"| R["Reconcile 核对真实外部状态"]
    R --> O
```

1. **Intent 持久化**：先在数据库记录外部操作的唯一身份、绑定版本与预期动作。
2. **事务外执行**：Host 后台领取执行权，在事务外调用适配器执行物理操作。
3. **结果核对与接纳**：适配器返回观察结果或物理回执，`core` 确认其匹配原操作身份后再提交业务状态迁移。
4. **未知结果核对（`reconcile`）**：若操作超时或 Host 崩溃，重启后绝不假定“未发生”而重放，必须先核对真实容器、文件系统或远端状态。例如，对于已取消的 Agent 轮次，若停止证明、冻结工作区与只读工具集足以证明未产生业务副作用，才允许标记为未应用并按额度重试；具备写权限的执行必须核对实际工作区与外部状态。

## 继续执行、优雅停机与重启恢复

- **四种继续执行路径的边界**：
  - `reconcile`（核对）：外部结果不明时查明真实状态，保留原操作身份与观察。
  - `retry`（重试）：明确可重做同一任务条件，保留失败记录与配置输入，消耗步骤重试额度。
  - `rework`（返工）：业务评审拒绝或测试失败后回退至责任步骤，保留拒绝证据与返工额度。
  - **计划变更**（`preview` → `quiesce` → `apply`）：先计算影响并静默停止受影响执行，再切换流程结构，迟到回执仅记账不覆写新执行。
  - `resume`（恢复推进）：从暂停状态继续调度，保留全部既有历史。
- **优雅停机与重启恢复**：Host 收到停机信号（`POST /shutdown` 或 `Ctrl+C`）后，停止接收新调度，等待当前阶段收敛并核对受管 worker 的停止状态（不会回滚已发生的远端 Git 操作，也不删除共享镜像）。重新启动时，Host 先核对残留容器与未决 Intent；仅在确认执行目录无关联容器后才清理会话缓存与归档日志（Docker 离线时原地保留，待 Docker 恢复后自动复查继续）。

实现细节：[存储与编解码手册](../crates/devdesk-adapters/storage-and-source-codecs.md) · [工作流变更与恢复](../crates/devdesk-core/workflow-changes.md)。
