# 存储、并发与恢复

DevDesk 采用嵌入式 SQLite 承载结构化状态与索引，采用内容寻址与分层归档存储承载大体积正文、产物与终态工作包。由于 Docker 容器、Git 仓库与远端服务位于数据库事务之外，系统通过**乐观并发控制（OCC/CAS）**、**命令幂等**与 **Intent-First 异步核对**保证单机高并发写入与崩溃后的可追踪恢复。

## SQLite 基线与数据目录布局

### 数据集契约与版本基线

| 契约项 | 当前值 | 兼容性规则 |
|---|---|---|
| 数据集标记文件 | `devdesk-profile-runtime-v2` | 不兼容旧数据集原地拒载，避免静默破坏数据 |
| 全局库布局与版本 | `single-host-domain-packages-v1` / **`user_version = 25`** | 全局库 `v24` 须停机运行离线升级命令 `devdesk-host storage upgrade-global --data PATH` 升至 `v25` |
| 项目库与全局讨论库版本 | **`user_version = 66`** | v64 可离线迁移到 v66。v65 和 v64 以前的版本没有迁移路径，在写入前拒绝，使用只读归档导出 |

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
│   ├── domain-services.sqlite3                  # 服务账本，按需创建，含请求与事件正文
│   ├── conversations/global/project.sqlite3 # 全局讨论库 (v66，虚拟项目 ID 00000000-0000-4000-8000-000000000000)
│   └── projects/<project-id>/                   # 空领域 / Core 项目目录
└── <domain-id>/
    ├── .devdesk-domain-storage                  # 领域目录归属校验标记
    └── projects/<project-id>/                   # 领域项目目录（或位于用户配置的外部 domain_storage）
        ├── project.sqlite3                  # 项目工程库 (v66)
        ├── artifacts/                           # 封存产物元数据与引用
        ├── payloads/                            # 内容寻址大正文存储
        ├── history/                             # 32 MiB Gzip 冷历史归档块
        ├── workflows/<work-id>.pack             # 终态工作项不可变归档包
        └── cache/<work-id>/                     # 已归档工作项的按需 SQLite 读缓存 (7 天 TTL)
```

外部调用者必须通过带显式作用域的 RPC 接口访问数据，严禁直接修改 SQLite 表或目录文件绕过校验。SQL 迁移基线索引见 [`sql/README.md`](../../sql/README.md)。

### 通用扩展账本

| 表 | 作用 |
|---|---|
| `extension_operations` | 保存扩展操作的意图、回执及 `runnable`、`blocking` 状态，供后台 `Extensions` 阶段调度和项目活动检查。 |
| `extension_resources` | 保存扩展资源及其版本。Git 工作区和代码版本使用此表。 |
| `extension_state` | 保存扩展命名空间内的版本化状态。外部扩展可经 Host 回调在当前作用域内读写。 |

L0 通过 `resource_versions` 核对并发版本。封存终态工作项时，Host 按归属带走相关操作、资源、状态和版本，清理时保留其他工作仍引用的记录。工程扩展的仓库操作已迁入此账本。`storage migrate` 离线迁移 v64 项目与全局讨论。终态封存包的原始字节和摘要保持不变，旧工程记录在打开该包的临时读取副本时转换。参见[项目基线 SQL](../../sql/project/schema.sql)和[扩展账本实现](../../crates/adapters/src/extensions/extension_ledger.rs)。

### 客户数据隔离目标

上述目录描述当前实现。项目分库、外部领域目录和独占锁分别解决存放与并发问题。服务账本仍位于数据集级目录，所以不能以项目分库证明客户内容已经隔离。目标是按[客户数据归属](organization-boundaries.md#存储与信息安全)分开保存正文与副本，公共索引只保留必要引用。自动重新接入项目、归档回读、缓存命中、备份恢复及清理都要沿用这一约束。旧数据归属不清时保留原范围核对，禁止按目录名猜测客户或自动向新组织开放。

## 存储分层与数据生命周期

为避免长期运行导致单 SQLite 数据库膨胀并拖慢高频事务，项目存储划分为六层协同子系统：

| 子系统 | 源码入口 | 机制与职责 |
|---|---|---|
| **内容寻址正文存储** | [`payload_store.rs`](../../crates/adapters/src/storage/payload_store.rs) | 将大体积交付、协议与观察正文按内容摘要外置至 `payloads/`（单产物不设上限，读取时核验 SHA-256），库内仅保留轻量索引 |
| **冷历史分块归档** | [`history_archive.rs`](../../crates/adapters/src/lifecycle/history_archive.rs) | 将已消费的旧 `workflow_output`、操作回执与历史正文打包写入 32 MiB 上限的 Gzip 压缩块（`history/`），库内替换为 `$devdesk_history_v1` 指针并回收散文件 |
| **不可变终态工作包** | [`feature_pack`](../../crates/adapters/src/lifecycle/feature_pack/mod.rs) | 当工作项及其整个工作流树终结（无活动写者、主管调度权或待核对操作，且无需原地重试）后，Host 自动将其封包为 `workflows/<work-id>.pack`（格式 `devdesk-feature-pack/v1`，含 `feature.sqlite3`、带成员摘要的 `feature.json`、正文与可归属的 Git 操作日志），核验成员后从主项目库清退原记录并回收空闲页；干净且可由分支恢复的 Git 工作树一并清理 |
| **归档工作读缓存** | [`feature_cache.rs`](../../crates/adapters/src/lifecycle/feature_cache.rs) | 查看已归档工作项时，Host 在后台将其预取解压至 `cache/<id>/` 提供索引化分页与 SHA-256 原文件读取；按最后访问时间自动淘汰超过 **7 天**的缓存，缓存删除后可从 `.pack` 无损重建 |
| **可丢弃展示投影** | [`feature_projection.rs`](../../crates/adapters/src/lifecycle/feature_projection.rs) | 维护面向工作台列表与流程详情的加速 SQLite 投影表；投影严格派生自已提交事实与事件游标，可随时通过重建命令按固定事件位置重新生成 |
| **永久清理（Purge）** | [`domain_work_purge.rs`](../../crates/adapters/src/lifecycle/domain_work_purge.rs) | 对应 `domain.entity.purge`，仅允许人工对无阻塞活动（无活跃执行、工作流步骤、平台操作或仓库操作）的领域父子对象执行物理清除：先退役项目索引再删 `.pack` 文件，并保护仍被其他在线记录共享的旧正文；受阻时返回带 `error.data.blocker` 的 `domain_entity_busy` |

已有项目在 Host 独占打开时将 `features/` 原子改名为 `workflows/`。包内容、文件名和索引摘要沿用原值。一个工作包按工作项保存，可以包含同一工作项的根流程和子流程。

### 离线存储升级与回退

| 命令 | 作用 |
|---|---|
| `storage plan --data PATH` | 列出源路径、作用域、版本、WAL 和内容摘要。已有切换时返回待处理清单 |
| `storage migrate --data PATH` | 迁移全局 v24、项目 v64 和全局讨论 v64。已在当前版本的库可混用 |
| `storage upgrade-global --data PATH` | 单独升级全局 v24，保留安装登记、配置、凭据引用与领域包登记 |
| `storage rollback --data PATH` | 在切换回执持久化前恢复仍处于切换中的全部原库 |

先停机，确认外部领域存储已挂载，且项目路径和归属登记保持原样。按 Core 数据集锁、规范绝对路径排序的项目锁获取独占访问。外部项目候选文件写在原目录，确保替换在同一文件系统内原子完成。旧模型不兼容、项目锁已占用、归属不清楚或正文缺失时，升级会给出失败原因。

迁移将在数据父目录的同级 `.devdesk-storage-backups/<迁移ID>/` 保存备份。每个需转换的库有一份可打开的 `original.sqlite3`，原库有非空 WAL 时另存检查点前的 SQLite 与 WAL。已是当前版的参与库有独立快照。清单保存数据库、版本、文件摘要及备份路径。已封存正文、归档包、冷历史、登记库和服务账本 `domain-services.sqlite3` 随备份保留。系统凭据与工作树继续由运维备份负责，迁移保持其路径和不透明凭据引用。

所有候选完成 SQLite 完整性检查、外键检查及其引用文件核对后，Host 才持久化切换清单。中断后再次运行 `storage migrate` 可继续。也可在回执持久化前执行 `storage rollback`。Host 有未完成清单时会在数据库写入前拒绝启动；共享外部项目在切换完成前也有自己的写入门禁。切换回执为 `receipt.json`。成功后再次运行升级返回 `unchanged`。备份保存期限按现有备份保留政策处理。

历史 v24 Host 的 `--data` 直接指向包含 `global.sqlite3` 的目录。若其目录已命名为 `core`，为新版选择其父目录，可保留凭据存储使用的规范绝对路径。其他目录布局先完整归档，在新版数据父目录下单独安置 Core 拷贝，再执行全局升级。移动 Core 路径后，系统凭据需要按新路径重新授权或配置。若旧项目数据库仍是 `engineering.sqlite3`，按下面的只读流程导出。

#### 旧版只读导出

为无法迁移的旧库保留完整目录，并记录实际使用的二进制版本或源码提交。停机后运行：

```bash
python3 scripts/storage/export-legacy.py --core /path/to/old-data \
  --database /path/to/old-data/projects/ID/engineering.sqlite3 --output /path/to/new-export
```

`raw/` 保存能独立打开的 SQLite 快照和保留的归档文件，`MANIFEST.json` 记录源版本与 SHA-256。 `facts.jsonl` 是这些物理行的展示，包含原始引用，按记录需要交给其配套旧 Host 解码。旧 Host 启动可能写入，应用层历史只在导出后的另一个副本上读取。验收覆盖真实项目 v62。固定源码和验证记录见[存储兼容性验收](../plans/architecture-review-2026-12-11/storage-compatibility/ACCEPTANCE.md)。

## 并发控制与命令幂等

- **乐观并发控制（OCC / CAS）**：所有可变资源在 `resource_versions` 表维护单调版本号。命令提交时必须携带读取到的 `expected_revision` 或精细 `preconditions`（如 `plan_revision_id`、`control_version`、`expected_step_revision`）。`core` 构造有限读写集合，存储适配器在极短 SQLite 事务内原子校验版本并递增提交；一旦冲突立即返回 `revision_conflict`，绝不静默覆盖他人修改。
- **幂等性（`command_id`）**：每条写命令携带唯一 `command_id`。相同 `command_id` 与相同请求指纹重放时直接返回原提交回执；相同 `command_id` 篡改参数则被拒绝。SQLite 锁忙仅对同一已准备事务做有限退避重试，绝不重新触发外部进程或重复派发。
- **读写解耦**：普通查询从已提交快照或有版本视图读取，不持长业务写锁；权限判定、版本比对与终态提交始终以主存储强校验为准。

### 新建项目的 v68 调度试点

生产默认仍为 v66。显式选择对象 WAL 的新项目按工作流保存步骤变化及其增量统计。一次调度读取在同一快照中核对原生控制记录、已发布投影和已确认但尚未发布的变化。可用的事件位置以连续提交前缀为准。排在缺口后面的已确认步骤可先参与判断，补齐缺口时再次通知调度器。普通背景编辑及其审计记录仍通知订阅者。

Host 按项目保存短期候选和最近到期时间。重开引擎即重新读取。不同根可在共享任务上限内推进，同一根只接纳一个本地驱动任务。所有实际命令仍须复核授权和版本。详情参见 [S0–S5 实施与功能验收](../plans/sqlite-read-models/SCHEDULING.md)。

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
- **原生终态交接**：供应商终态先形成持久交接，再停止原 Worker 并提交会话结果。本地提交暂时繁忙时，活动扫描优先恢复该交接；真实取消和版本变化仍按原守卫核对。已有停止证明与待提交终态可跨轮询保留，原输入只派发一次。
- **观察保存竞争**：对已从供应商读取的同一批观察，回执查询、记录编码与提交作为整体做有限本地重试。查询繁忙不能通过重新轮询供应商替换原观察；持久交接完成后，投影恢复继续使用原版本与授权。
- **原生工具批次身份**：Codex 后续工具批次携带同一 Worker 已收到的输入确认，再按原线程、输入、权限及版本接纳调用。输入确认只能补全缺失身份，不能替换已绑定的另一输入；外来线程或轮次在 Worker 侧即被拒绝。重复确认不重新发送模型输入。
- **主管启动回执重放**：原生 `workflow.start` 的业务提交已完成、响应读取暂时繁忙时，恢复原授权命令的持久回执，并按正常启动路径展开运行记录后交还主管。存储引用不直接充当运行计划；恢复不重新创建根流程或接纳计划。

实现细节：[存储与编解码手册](../crates/devdesk-adapters/storage-and-source-codecs.md) · [工作流变更与恢复](../crates/devdesk-core/workflow-changes.md)。

## 在线备份与隔离恢复

从带权限的运维终端执行。以下三个命令使用同版本的发行 Host。每次选择新的目标目录。备份与恢复副本都是受限业务数据，需要独立保存和访问控制。

```sh
devdesk-host storage backup --data /data/team --out /backup/team-01
devdesk-host storage restore --data /rehearsal/team --from /backup/team-01
devdesk-host storage admit --data /rehearsal/team --reconciliation /rehearsal/decision.json
```

1. 备份对全局、登记、服务账本、项目及讨论库短暂取得写入屏障，固定同一时点的只读事务，释放屏障后再复制。返回切点、屏障耗时、待核对清单和 manifest 摘要。繁忙、迁移未完成、文件变化或引用缺失时保留上一份已封存备份，以新目录重试。校验制品、正文、历史、工作包、库完整性和外键。外部领域目录以独立归属标记保存。服务账本中未结束的请求以 `services/request/<请求ID>`、仍有未送达投递的 Webhook 以 `services/webhook/<WebhookID>` 列入待核对清单。系统凭据、外部仓库与运行环境需另行保管。
2. 恢复只写新目录。正式打开前先核实清单与源备份摘要，重新绑定副本中的领域存储，核对实际项目。存在 `.devdesk-recovery` 时 Host 拒绝启动。不要直接删除该文件。查看返回的 `pending`，逐项从外部系统及业务记录核对真实结果。先隔离外发、停止原写者、核对切点以后的已确认写入和外部回执并重新授权。离线核对不等于自动重放增量，缺失已确认写入时改用补齐后取得的新快照。无法证明时继续隔离。
3. 操作员提供独立保存的核对记录。JSON 应包含恢复输出的 `manifest`、`copy`、实际 `operator`、原始证据引用 `evidence`，以及经核对为真的 `old_writer_stopped`、`journal_checked`、`reauthorized`。`resolutions` 是从每个待核对 ID 到对应核对回执的对象。无待核对项时传空对象。准入重新计算副本摘要并保留本次运维决定，外部事实由操作员负责核实。准入后仍按正常 Host 权限和未决操作核对流程接续，禁止重发效果未知的操作。

停止证明与已运行镜像记录分别保存。原生 Worker 在附加容器前被停止时，仍按原轮次、会话、操作 ID 与不可变停止事件核对撤销证明；该证明不表示模型或容器已运行。只读失败恢复仍须核对原步骤身份、终态、无业务写权限及工具边界。
