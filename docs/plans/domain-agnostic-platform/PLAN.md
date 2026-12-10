# DevDesk 彻底领域无关化、多领域扩展与代码瘦身演进方案

- **状态**：✅ 已完成（Phase 0 → Phase 5 全部完成并通过全量验收）
- **决策基线**：
  1. **彻底领域无关化**：`devdesk-host`（及 `domain`/`core`/`adapters`）零工程依赖、零工程专有词汇与业务状态机滞留；通过 Cargo feature `builtin-engineering` 装配工程扩展，CI 同时校验 `--no-default-features` 纯净核与完整版。
  2. **核心稳定 + 多领域扩展**：保留不可变冻结配置、OCC、Intent-First 核对、证据门禁与两层权限隔离；建立真正可执行的 L1 扩展 SPI 与多领域并发运行时；绝大多数第三方外部对接走 L2 声明式 `integration_template`（HTTP/OpenAPI/MCP + 只读 Reconcile），重度本地能力走 L1 扩展。
  3. **同步瘦身 + 零历史数据兼容**：不做存量数据兼容、不保留历史兼容层/双轨回退/废弃协议，每阶段同步删除无用与历史兼容代码。
  4. **Domain Worker 长期演进**：优先演进为常驻只读禁网 Docker Worker 池，后续按需补充进程内 WASM 后端。

---

## 一、深入剖析：阻碍大规模接入第三方包的 5 个根因

1. **L1 伪插拔与 L2 断网牢笼之间的“能力断层”**：
   - `PlatformRegistry` 只注册元数据，缺少执行器/核对器/钩子分发接口；`platform_facts.rs` 与 `platform_delivery.rs` 硬编码 12 个 `git.*`/`workspace.*`/`tests.*` 工具；`ProvidedSource` 仅 1 个变体；`domain_packages.rs` 的 `Handler` 带 `deny_unknown_fields` 且将扩展选择硬写进 `git_snapshot`；`WorkspaceViewProvider` 单槽绑定 `RepositoryContext`。
   - L2 领域处理器断网只读，而内核已有的通用 HTTP/OpenAPI/MCP `Integration` 能力因 `template-manifest.schema.json` 闭集与安装期闭合校验无法随包声明模板；且 `tool_calls` 与 `platform_runtime` 是两套割裂管线，外部集成缺少远端只读核对钩子。
2. **全局“单活动领域”硬互斥**：
   - `domain_projects` 已按项目记录领域归属，但运行时被 `active_domain(singleton=1)` 与 `Workspace::tick` 的 `permits_project` 锁死为全局同时仅能启用 1 个领域；`adopt_domain_sources_globally` 将领域源永久灌入 `global.sqlite3`；非活动项目因缺少 SQL 元数据索引被迫反复解压 2 MiB ZIP BLOB。
3. **软件工程穿透全部 6 个 Crate + 内核结构塌陷**：
   - `domain` 残留 `EngineeringState`/`GitHead`/`GitHubRepositoryPolicy`/`TestRunner` 与 `workflow.rs` 工程字面量、`execution_recipe.rs` Dockerfile 拼装；`core` 滞留 10,000+ 行 Git/PR/Test 状态机且 146 文件平铺、106 个 `impl Engine`、`EngineeringStore` 86 方法（56 个 `unsupported` 默认）；`adapters` 编译嵌入 `kernel/engineering`、内建 `github_projects` 与 `git.%` SQL 触发器；`engineering-adapters` 独占 `execution_adapters()`；`host` 编译强依赖工程 crate 并持有 `Workspace.github` 与 23 条工程 RPC。
4. **数据与工作区原语过窄**：
   - 实体单条上限 16 KiB、处理器读上限 200 条/512 KiB 全量拉取无索引过滤、工作流只能新增实体不能受 OCC 原子更新；可写工作区被 `FrozenResourceSource::GitWorktree` 垄断，非 Git 领域只有只读 1 MiB `Artifact`。
5. **规模化生态机制缺失**：
   - 每次领域处理器调用冷启 `node-24` Docker 容器；`role × harness × model` 配置笛卡尔积爆炸（`software-development` 达 161 个 agent 文件）；缺少第三方包签名与权限清单审阅。

---

## 二、代码瘦身与历史包袱清零清单（Clean-Slate Slimming Inventory）

| 类别 | 目标文件 / 模块 | 瘦身处理 |
|---|---|---|
| 离线迁移与多布局历史层 | `crates/adapters/src/global_migration.rs`、`project_migration.rs`、`sql/global/migrate-24-to-25.sql`、`host/main.rs` 旧 `storage` 迁移子命令 | 整文件/整命令删除；收敛为单一干净 SQLite 基线 |
| 冷热归档中的历史双轨 | `feature_pack.rs`、`feature_cache.rs`、`feature_projection.rs`、`history_archive.rs` 中的 `legacy` 回退与多布局切换分支 | 砍掉历史回退与多布局分支，收敛为通用 `work_pack`/`work_cache` |
| 历史只读/模拟项目机制 | `Project.execution_mode`、`project_live` 及全仓 `"历史项目只读"`/`"不再支持模拟场景参数"` 守卫 | 全仓彻底删除 |
| 旧协议与未接线双轨代码 | `platform_delivery.rs` 旧 `delivery_policy` 与 `legacy_unapplied_pr_preflight`、`workflow_delivery_migration.rs`、`bootstrap_recovery.rs`、未启用的 `repository_dispatch/projection/updates`、`harness_workspace.rs` 无租约 `code_view`、`docker.rs` `legacy_digest`、`runtime_images.rs` `remove_legacy_tag`、`source_views.rs` 旧 `$source: "task"`、`domain_entities.rs` 旧 child slot 回退 | 全部删除，保留单一权威协议 |
| 废弃 RPC 与遗留分发 | `rpc_contracts.json` 11 条 `retired` RPC、遗留 `project.open_github`、`workspace.rs` `dispatch_legacy` 与 `core` 冗余旧路径 | 删除废弃合同与旧入口 |
| 旧出厂源兼容与上帝 trait 桩 | `configuration_publication.rs` `installed_catalog`/`archived_sources` 兼容、`domain` `#[serde(skip)]` 旧字段、`EngineeringStore` 56 个 `unsupported` 默认桩与重复方法 | 全部删除并拆分小 trait |
| `core` 碎片与双工具管道 | 39 个 `workflow_*` 重叠模块、`tool_calls` 与 `platform_runtime` 重复 Intent-First 状态机、`Engine::tick_until` 重复调度表 | 合并同类模块、统一调度与核对管道 |
| 插件 Agent 笛卡尔积 | `plugins/software-development/catalog/agents/` 161 个文件 | Phase 5 解耦 Role 与 Runtime 绑定后删减 > 90% |

---

## 三、分阶段演进与瘦身计划（Phase 0 → Phase 5）

### Phase 0：护栏加固、止血与第一轮历史包袱大清理 ✅ 已完成
- **护栏与可靠性**：
  - CI（`.github/workflows/rust.yml`）已接入 `cargo build --bin devdesk-host --locked`、`rpc_contract_inventory.py`、`lifecycle_contract.py`、`event_tail_contract.py`；修复 `check-defaults.py` 忽略 `.DS_Store`。
  - 删除 `Engine::tick_until` 重复 10 闭包调度表，统一走 `SchedulingStage::ALL` + `run_scheduling_stage`。
  - 修复 `handler_registry.rs` 锁中毒 `.unwrap()`；修复 `docker.rs` 无 AppArmor 宿主静默降级为 `permission_unsupported`；`domain-packages.sqlite3` 开启 WAL。
  - 升级 `scripts/check/check-architecture.py`：修复 3 处非递归 `glob`，收紧 `crates/domain` 禁用 import，建立 `scripts/check/engineering-debt-ratchet.json` 全量工程词汇棘轮（基线锁定 **132 files / 665 hits**，只减不增）。
- **同步瘦身（净减 4,617 行，51 文件，+293 / -4,910）**：
  - 删除 `global_migration.rs`、`sql/global/migrate-24-to-25.sql`、`project_migration.rs` 离线迁移 CLI、`host/main.rs` 旧 `storage` 迁移子命令；
  - 删除未接线死模块 `repository_dispatch.rs`、`repository_projection.rs`、`repository_updates.rs`、`project_updates.rs`、`repository_contexts.rs` 及 4 个废弃测试文件；
  - 删除 `feature_pack.rs` / `payload_store.rs` / `workflow_projection.rs` 离线迁移与历史归档分支；删除 `platform_delivery.rs` 与 `domain/workflow.rs` 旧 `delivery_policy` / `legacy_unapplied_pr_preflight` / `delivery_test_gate`；删除 `docker.rs` `legacy_digest` 与 `runtime_images.rs` `remove_legacy_tag`；删除 `rpc_contracts.json` 11 条 `retired` RPC 与 `Access::Retired`；删除 `EngineeringStore` 3 个死方法。
  - 注：`bootstrap_recovery.rs`（实为现役启动恢复）、`project_migration::relocate()`（域名存储搬迁）、`workflow_delivery_migration.rs`（`workflow.delivery.republish` 现役 RPC，将在 Phase 2a 随工程状态机迁出）与 `Project.execution_mode`（跨 SQL/domain/host，将在 Phase 2b/2c 随 `ProjectState` 与干净 SQLite 基线一并删除）按依赖顺序延后至 Phase 1/2 清理。
- **验收门禁**：`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace`、`check-architecture.sh`、`check-defaults.sh`、`check-docs.py`、`rpc_contract_inventory.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`domain_sdk.mjs` / `domain_worker.mjs` 全绿。

### Phase 1：内核模块化瘦身与真正 L1 Extension SPI 落地 ✅ 已完成
- **内核模块化与瘦身**：
  - `crates/core/src/` 由 143 个平铺文件重构为 **12 个内核主干文件 + 7 个清晰子目录**（`extension_spi/`、`configuration/`、`entity/`、`integration/`、`session/`、`platform/`、`workflow/`），并将 8 个碎片化 `workflow_*` 微模块合并回对应主模块；`rpc_contract_inventory.py` 同步修复递归扫描并更新全仓文档与链接。
  - `crates/domain` 引入类型化 `ErrorCode`（与 `Error::error_code()` / `Error::is()` / `err_code()`），与线协议 100% 兼容。
- **上帝存储 Trait 正交拆分**：
  - `EngineeringStore` 拆分为 6 个正交端口 trait：`ResourceCommitStore`、`CatalogStore`、`EntityStore`、`WorkflowReadStore`、`RuntimeQueueStore`、`ExtensionStateStore`（并新增领域无关组合外观 `ProjectStore`，`SqliteStore` 与 `GlobalStore` 实现基于 SQLite 的 OCC 隔离 `extension_state` 表）；删除 3 个零调用死方法（`conversation_running_count`、`workflow_runtime_pending` + `WorkflowRuntimeWork` + `runtime_queries::pending`/`running`、`platform_calls_pending`）。
- **真正可执行的 L1 Extension SPI**：
  - 落地 `crates/core/src/extension_spi/extension_spi.rs`：`PlatformExtension`（`prepare_tool` / `execute_tool` / `reconcile_tool` / `tick_stage` / `dispatch_rpc` / `resolve_provided_input` / `validate_connection` / `on_entity_purge`）、多槽 `WorkspaceLeaseProvider`、`HookDispatcher`、`ExtensionContext`；接入 `PlatformAction::Extension` 完整 OCC + 核对链路、`Engine::tick_extensions()` 与 Host RPC 扩展分发。
  - 泛化 `ProvidedInput`（删除单变体 `ProvidedSource`）、泛化 `FrozenResourceSource` 为 `Artifact | ExtensionWorkspace` 并移除 `harness_workspace.rs` 无租约旧 `code_view` 分支；`Handler` manifest、Schema 与 `software-development` 包将 `git_snapshot` 替换为通用 `core_selection`；`crates/adapters` 抽离通用 `CoreExecutionAdapters` / `core_adapters(root)`。
- **验收门禁**：独立 mock 扩展集成测试 `crates/adapters/tests/extension_spi.rs` 零修改 `core` 全链路通过；`cargo clippy --workspace --all-targets --locked -- -D warnings`、各 crate 单元与集成测试、`check-architecture.sh`（工程债务棘轮收紧至 **130 files / 657 hits**）、`check-defaults.sh`、`check-docs.py`、`rpc_contract_inventory.py` 及 `domain_sdk.mjs`/`domain_worker.mjs` 全绿。

### Phase 2：彻底剥离软件工程逻辑，实现 `devdesk-host` 零工程依赖 ✅ 已完成
- **2a（Core 迁出）**：10 个工程状态机模块与 12 个工程 platform tool 处理器（~10,000 行）迁入 `crates/engineering`（新增 `Eng`/`EngCommit` 零成本封装、`platform_plan.rs`、`workspace_views.rs`、`ports.rs`）；`devdesk_core::PlatformAction` 收缩为 4 个领域无关变体（`Value` / `DomainRead` / `Extension` / `EngineExtension`）；`Git`/`Tests`/`PullRequests` 端口移入 `crates/engineering/src/ports.rs` 并通过类型化扩展服务袋注入 `Engine`；通用操作证据门禁拆至 `crates/core/src/workflow/operation_evidence.rs`；`Turn.code_view` / `SessionStart.code_view` 泛化为 `Option<Value>`；`ToolInvocation.workspace_dir` 与 `connected_only` 全仓统一。
- **2b（Domain 净化）**：`repository.rs` 与 `testing.rs` 及 `GitHead`/`TestResult`/`RepositoryContext`/`FrozenCode` 等全部迁入 `crates/engineering`；`EngineeringState` 精简重命名为 `ProjectState` 并用通用 `extension_tables: BTreeMap<String, Vec<Value>>` 承载扩展状态（由 `EngineExtension::validate_project_state` 校验）；移除 `workflow.rs` 的 `REPOSITORY_DELIVERY_EVIDENCE` 字面量；Dockerfile 生成下沉至 `crates/adapters/src/runtime_recipe.rs`。
- **2c（Adapters & SQL 统一基线与清理）**：`kernel/engineering` 嵌入移至 `crates/engineering/build.rs`；移除 `UnavailableRepositoryAdapter`/`UnavailableVerificationAdapter`、`WorkspaceViewProvider`、`docker.rs` 私有 Git rebase 脚本与 `feature_pack.rs` `owned_git_journal`（改走 `WorkspaceLeaseProvider` 与 `PlatformExtension::matches_owned_journal`）；`resource_commits.rs` `conversation_writers` 改为通用 `workspace_view_path` / `workspace_path`；项目库直切统一干净基线 `project.sqlite3`；清理 `catalog.rs` `domain_connected_project`/`copied_connected_project` 命名与 `dataset_protocol.py` 过时迁移检查。
- **2d（Host 零工程依赖与契约拆分）**：`devdesk-host` 通过可选 Cargo feature `builtin-engineering` 装配工程扩展，纯 L0 构建（`--no-default-features`）依赖树零 `devdesk-engineering*` crate；删除 `crates/host/src/github_projects.rs` 与遗留 `project.open_github` RPC，将项目连接回调移至 `EngineExtension::on_project_connected`；RPC 契约拆分为内核 `crates/core/src/rpc_contracts.json`（275 条）与扩展 `crates/engineering/src/rpc_contracts.json`（23 条），纯 L0 `/capabilities` 零工程扩展与零工程 RPC，未注册/未装配 RPC 统一返回 `method_not_found`；CI 已接入 `--no-default-features` 编译与测试门禁。
- **验收门禁**：`cargo clippy --workspace --all-targets --locked -- -D warnings` 与 `cargo clippy -p devdesk-host --no-default-features --all-targets --locked -- -D warnings` 零告警；`cargo test -p devdesk-host --no-default-features --locked`（59/59）、`devdesk-domain`（31/31）、`devdesk-core`（57/57）、`devdesk-engineering`（5/5）、`devdesk-adapters`（48 个目标 486/486）、`devdesk-engineering-adapters`（含 `configured_workflows` 127/127、`git_resources` 15/15、unit 23/23 等 171/171）、默认 `devdesk-host`（89/89）全绿；`check-architecture.sh` 工程词汇 **0 hits** 且深层工程债务棘轮清零（**0 files / 0 hits**，从基线 132 files / 665 hits 归零）；`check-defaults.sh`、`check-docs.py`、拆分后的 `rpc_contract_inventory.py`、`http_contract.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`dataset_protocol.py` 及全部 11 个 Python/Node 入口测试全绿。

### Phase 3：多领域并发运行时与存储物理隔离 ✅ 已完成
- **多领域 SQLite 与元数据索引**：`domain-packages.sqlite3` 删除单域 `active_domain`，直切 `enabled_domains(domain_id, digest, epoch)` + `domain_epoch_clock(singleton, epoch, primary_domain)` + `domain_package_metadata(digest, id, version, required_extensions, summary)`；`project_allowed_domain_sources` 与 `extension_sources_for_project` 直读 SQL 元数据索引，彻底消除非活动项目反复解压 ZIP BLOB。
- **按域隔离锁与并发调度**：`DomainPackages` 重构为 `clock: RwLock<ClockState>` + `slots: RwLock<BTreeMap<String, Arc<DomainSlot>>>`（每域独立 `RwLock<Option<EnabledDomain>>` 与单调全局时钟下的独立 `slot.epoch`），单域激活/升级/停用/存储配置互不阻塞其他域调用与代次；`permits_project` 与 `Workspace::tick` 支持多领域项目并发调度，启动自动发现全部已启用领域的项目；`experience_domains` 同步适配多启用域。
- **`global.sqlite3` 物理隔离**：在 `devdesk-core` 新增线程局部只读内存覆盖 `with_ephemeral_domain_sources`（RAII 守卫）与 `retain_closed_governance`，删除 `Workspace::adopt_domain_sources_globally` / `domain_sources_adopted` / `global_catalog_mutation` 与 `governance.rs` 的全局领域角色写入；全局目录命令在内存中解析当前领域源且仅持久化用户变更增量，`global.sqlite3` 永不写入领域包副本，卸载零残留。
- **HTTP/SSE 与 Web Core 多领域导航**：HTTP 资产路由与契约升级为 `/domain-assets/{domain_id}/{epoch}/{digest}/{*path}`，`/domain-events` SSE 输出多领域 JSON 快照 `{"epoch": ..., "domains": [...]}`；全链路领域 RPC 支持可选 `domain_id`；`web/src/core/DomainWorkbench.tsx` 支持 `directory.domains[]` 多领域并行切换导航、按域资产/代次请求及独立激活/卸载/删除，并通过 `npm --prefix web run build` / `lint` / `typecheck` 与 `web_boundaries.mjs` 校验。
- **验收门禁**：新增 4 领域并发执行 + 热升级/卸载 + `global.sqlite3` SQL 直查零残留验收测试（`four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution`）及 SQL 元数据零 ZIP 读取与按域并发锁单测；`cargo fmt --all --check`、双 `clippy -D warnings`、`devdesk-core`（57/57）、`devdesk-adapters`（23/23 domain_packages + 全量）、`devdesk-host --no-default-features`（60/60）、默认 `devdesk-host`（90/90）、`check-architecture.sh`（**0 files / 0 hits**）、`check-defaults.sh`、`check-docs.py`、`rpc_contract_inventory.py`、Web Core 构建/ESLint/TS/Node（14/14）与 5 项实机二进制协议测试（`http_contract.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`dataset_protocol.py`、`template_reset.py`）全绿。

### Phase 4：解放 L2 第三方包能力——外部集成模板、实体演进与通用工作区 ✅ 已完成
- **Domain Protocol v3 直切与声明式 `integration_template`**：`DOMAIN_PROTOCOL` 直切 `3`，新增 `schemas/domain-integration-templates.schema.json`、`IntegrationTemplate`/`IntegrationTemplateOperation`/`ReconcileOperationSpec`/`ReconcileCondition` 及 `domain.integration.instantiate` RPC（支持 HTTP/OpenAPI/MCP、认证槽位与冻结只读 `reconcile_operation`）；`@devdesk/domain-sdk`、`plugins/*` 与 v3 fixture 包同步升级。
- **统一 Intent-First 核对引擎与 `operation_evidence` 门禁**：抽离 `crates/core/src/integration/effect_reconciliation.rs` 供 `platform_runtime` 与 `tool_calls` 共享 `ReconcileVerdict`；`ToolExecutor::reconcile_read_only`（`NativeTools` 强约束仅 `read_only` 且仅 HTTP `GET`/`HEAD`）与 `ToolCall::reconcile_automatically` 在 `needs_reconciliation` 时自动执行只读核对（绝不重放写请求）；`operation_evidence::witnessed_platform_evidence` 扩展支持外部 `tool_call`（含自动核对成功回执）证据门禁。
- **实体演进（SQL 索引 + OCC 原子更新 + `artifact_fields`）**：`domain-entity-types.schema.json` 支持最多 8 个 `indexes` 与 8 个 `artifact_fields`；项目库新增 `domain_entity_index` 与 `idx_domain_entity_index_text`/`idx_domain_entity_index_num` 覆盖索引并在 `resource_commits.rs` 中随实体事务同步；新增 `EntityIndexFilter`（`equals`/`prefix`/`min`/`max`）SQL 索引下推查询；新增核平台工具 `builtin-tool-entities-patch:1`（`entities.patch`），支持最多 64 实体受 OCC 保护的原子 merge-patch（版本不符终态 `precondition_failed` 整批零变更）及 `artifact_fields` 存在性 OCC 校验。
- **内置非 Git 通用文件工作区扩展（`core.workspace/1`）**：通过标准 L1 `PlatformExtension`（`core.workspace.prepare/write/snapshot/export`）、`WorkspaceLeaseProvider`（只读/可写隔离挂载）与 `CoreInputProvider`（`core.workspace.snapshot`）在 `crates/adapters/src/core_workspace.rs` 实现，在 `Workspace::open_core` 无条件注册（含 `--no-default-features` 纯净核），并收录于 `sdk/domain/catalog.json`。
- **验收门禁**：新增端到端验收测试 `crates/adapters/tests/phase4_l2_capabilities.rs`（v3 `ecommerce-outbound` 包 + 真实本地模拟 ERP/WMS HTTP 服务器、POST 断连后自动只读 GET Reconcile 证明 Applied/NotApplied 且 POST 零重试 + `operation_evidence` 门禁、5,100 SKU SQL 覆盖索引精确/前缀/范围查询、OCC 原子 `entities.patch` 库存扣减 + 过期版本整批回滚 + `artifact_fields` 校验、`core.workspace/1` 全链路）；`cargo fmt --all --check`、双 `clippy -D warnings`、`devdesk-domain`（31/31）、`devdesk-core`（58/58）、`devdesk-host --no-default-features`、默认 `devdesk-host`（90/90）、`devdesk-adapters`（`domain_packages` 23/23、`ecommerce_outbound` 3/3、`entities_create` 2/2、`extension_spi` 1/1、`phase4_l2_capabilities` 1/1）、`check-architecture.sh`（**0 files / 0 hits**）、`check-defaults.sh`（core-v5 94 源）、`check-docs.py`（107 文档）、`rpc_contract_inventory.py`（277 核心 + 23 工程）、Node 边界测试（14/14）及全部 5 项实机入口契约测试（`http_contract.py`、`lifecycle_contract.py`、`event_tail_contract.py`、`dataset_protocol.py`、`template_reset.py`）全绿。

### Phase 5：规模化生态的性能、配置瘦身与安全信任 ✅ 已完成
- **常驻只读禁网 Docker Worker 池**：升级 `crates/adapters/runtime/domain-worker.mjs` 与 `sdk/domain/worker/bootstrap.mjs` 支持 `--serve` NDJSON 常驻流模式（同时保留单次模式兼容）；在 `crates/adapters/src/domain_packages/worker.rs` 实现 `DomainWorkerPool`（保留全部 `--network=none --read-only --cap-drop=ALL --security-opt=no-new-privileges --memory=128m --cpus=1 --pids-limit=48` 硬限，按 `(digest, entry)` 复用温容器，支持 `max_total=24`/`max_per_package=2`/`max_calls_per_worker=500`/空闲 TTL/LRU 驱逐，超时或异常立即强杀销毁绝不复用污染实例，领域升级/停用/卸载与 Host 优雅停机自动清理容器）。
- **Role 与 Model/Harness 运行时绑定解耦与目录瘦身**：新增 `AgentRuntimeBinding` 与 `ProjectState::resolve_agent_with_runtime`，在 `standards.rs` 与 `configured_workflows.rs` 支持 `role_runtime_bindings` 动态覆盖并冻结至工作流计划（自动替换对应 `harness.native` 工具并校验能力合规，同时修复 `query.workflow_task_preview` 工具定义冻结遗漏）；将 `plugins/software-development/catalog/agents/` 从 **161 文件瘦身至 7 文件（-95.7%）**、`capabilities/` 从 **184 文件瘦身至 7 文件（-96.2%）**（共删除 331 个笛卡尔积 JSON 文件，总源定义 413 → 82，ZIP 体积 330 KB → 125 KB）。
- **Ed25519 离线签名校验、安装期权限审阅与无破坏热更新**：在 `crates/adapters/src/domain_packages/signature.rs` 实现零外部依赖纯 Rust RFC 8032 Ed25519 验签器（通过官方 Section 7.1 Test Vectors 1/2/3 与 Node `node:crypto` 跨运行时互验），基于全包规范化清单摘要拦截任何单字节篡改；新增 `domain_trusted_keys` 表与 `domain.review` / `domain.trust.add` / `domain.trust.list` / `domain.trust.remove` RPC（281 核心 + 23 工程契约），支持 `approved_review_digest`（TOCTOU 防护）与 `require_trusted_signature` / `DEVDESK_REQUIRE_SIGNED_DOMAINS=1` 策略门禁；结合升级前预热握手与升级后精确驱逐旧版本容器实现零中断热更新。
- **`@devdesk/domain-sdk` 独立第三方研发闭环**：新增 `sdk/domain/lib/sign.mjs`，补齐 `devdesk-domain` CLI 的 `init`（含可运行 `tests/handlers.test.mjs`）、`check`（含 `integration_templates` Schema 校验）、`test`（真实 Worker 握手 + `node --test`）、`keygen`、`build`（支持 `--sign-key`）、`sign`、`dev`（支持 `--url` 自动热更新与 `--watch`）及 `verify`（支持本地 ZIP 验签与在线 Host 能力/审阅校验）。
- **验收门禁**：新增 `crates/adapters/tests/phase5_scale_and_trust.rs`（20 并发领域热升级 + 常驻池复用/LRU 驱逐 + Node/Rust 跨运行时 Ed25519 签名、审阅与篡改拦截，2/2 0.54s）与 `tests/entrypoints/phase5_ecosystem_contract.mjs`（完全隔离外部临时目录仅凭独立 SDK 完成 21 个第三方包 `init→check→test→keygen→build→sign→verify→trust→review→install` 闭环 + 100 并发 SSE 活跃前端 + 100 并发 RPC 查询，2.89s 全绿）；`cargo fmt --all --check`、双 `clippy -D warnings`、`check-architecture.sh`（**0 files / 0 hits**）、`check-defaults.sh`、`check-docs.py`（107 文档）、`rpc_contract_inventory.py`（281 核心 + 23 工程）、全套 Rust 单测与集成测试（`devdesk-domain` 31/31、`devdesk-core` 58/58、`devdesk-engineering`、`devdesk-engineering-adapters` 23/23、`devdesk-host --no-default-features`、默认 `devdesk-host` 90/90、`domain_packages` 26/26、`configuration_resources` 22/22、`entities_create` 2/2、`extension_spi` 1/1、`phase4_l2_capabilities` 1/1、`phase5_scale_and_trust` 2/2）、Web TypeScript 检查、Node 边界测试（15/15）及全部 5 项实机入口契约测试（`http_contract`、`lifecycle_contract`、`event_tail_contract`、`dataset_protocol`、`template_reset`）全绿。
