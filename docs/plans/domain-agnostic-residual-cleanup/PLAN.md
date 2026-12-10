# 领域中立残留清零与规模演进计划

- **状态**：Wave 1 已完成并验收（R1–R5 全部清零并纳入硬门禁）；Wave 2 按生态规模按需启动（基于 [执行后架构复审报告](../domain-agnostic-platform/EXECUTION.md)）
- **目标**：
  1. **Wave 1（100% 领域中立洁癖清零）**：彻底消除 L0 生产代码中残留的最后 4 处工程词汇、字段与 SQL 投影毛刺，并将对应词法纳入架构硬门禁，确保多个 L1 扩展可以平等共存。
  2. **Wave 2（超大规模生态按需演进）**：在保持现有协议与外部领域包 100% 稳定兼容的前提下，为单机 100+ 并发领域、增量编译加速与动态 L1 扩展预留清晰落地路径（按业务规模触发，不阻塞当前第三方接入）。
- **原则**：继续坚持零历史数据兼容直切（不保留旧字段双轨与历史回退分支），每完成一个子阶段即全量验收并提交。

---

## Wave 1：L0 最后 4 处残留毛刺彻底清零 ✅ 已完成

- **R1 ✅**：`EngineExtension::provided_configuration_slots()` + `standards.rs` / `configured_workflows.rs` 通用 `extension_configurations` 多扩展槽位落地，`crates/core` 零 `test_configuration` / `verification_configuration` 硬编码；`crates/engineering` 同步优先读取 `extension_configurations["test_configuration"]`。
- **R2 ✅**：`EngineExtension::derive_platform_operations()` 落地，`crates/core/src/platform/platform_preparation.rs` 彻底移除 `publish-base` / `publish-candidate` / `publish-pr` 与 `base` / `candidate` / `pull_request` 硬编码，由 `crates/engineering` 自主派生。
- **R3 ✅**：`crates/core/src/read_models.rs` 删除 `WorkflowDeliverySummary` 并泛化为 `delivery: Option<Value>`；`crates/adapters/src/read_models.rs` 删除 PR/Git SQL 投影，改为在 `SqliteStore::workflow_management_summary` 通过 `EngineExtension::workflow_delivery_summary` 按点读委托给扩展（不触发 `project.full_snapshot`）。
- **R4 ✅**：`ExtensionDescriptor` 新增 `privileged: bool` 与 `extension_is_privileged()` 查询；`crates/adapters/src/domain_packages.rs` 移除 `"engineering."` 前缀硬编码；`extension_spi.rs` 新增自定义高权限扩展与 `core.workspace/1` 对比断言。
- **R5 ✅**：将 `"engineering.`、`test_configuration`、`verification_configuration`、`pull_request_url`、`pull_request_number`、`WorkflowDeliverySummary`、`publish-base`、`publish-candidate`、`publish-pr`、`git.delivery.merge` 全部纳入 `scripts/check/check-architecture.py` 硬门禁，实测 **0 files / 0 hits**。
- **Wave 1 验收结果**：`cargo fmt --all --check`、双模式 `clippy -D warnings`、`check-architecture.sh`（0 files / 0 hits）、`check-defaults.sh`、`rpc_contract_inventory.py`、`check-docs.py`、`devdesk-domain`(31)、`devdesk-core --lib`(58)、`devdesk-engineering`、`devdesk-engineering-adapters --lib` + `git_resources`、`devdesk-host --no-default-features`、`devdesk-host`(90)、`domain_packages`(26)、`extension_spi`(1)、`read_models`(15)、`configuration_resources`(22)、`phase4_l2_capabilities`(1)、`phase5_scale_and_trust`(2)、Node 边界(15/15)、`phase5_ecosystem_contract.mjs` 与全部 5 项 Python 实机契约测试全绿。

### R1：泛化项目/工作配置中的 `test_configuration` 为通用多扩展配置槽位
- **现状痛点**：
  - `crates/core/src/configuration/standards.rs:227-236` 与 `crates/core/src/workflow/configured_workflows.rs:417-438` 仍以顶层字段 `test_configuration` 承载测试运行器配置，虽校验已走 `EngineExtension::resolve_provided_input / validate_provided_input`，但外层结构只能挂这一个特例字段，未来接入第 2、第 3 个需要项目级配置的 L1 扩展时会再次冲突。
- **改造方案**：
  1. 在 `project_configuration` 与 `work_configuration` 中引入领域无关的通用映射字段 `extension_configurations: BTreeMap<String, Value>`（键为扩展声明的 `provided_input` 名称，如 `"verification_configuration"`），彻底移除内核中的 `test_configuration` 顶层字段硬编码。
  2. 在 `EngineExtension` / `PlatformExtension` 上明确 `provided_configuration_keys() -> &'static [&'static str]`，由内核统一遍历 `extension_configurations`，按 key 分发给对应扩展执行 `resolve_provided_input` 与 `validate_provided_input`。
  3. 同步更新 `crates/engineering`（将其 `test_configuration` 读写迁至 `extension_configurations["verification_configuration"]`）、`plugins/software-development` 相关引用、前端设置表单与相关契约测试。
- **验收门禁**：`crates/core` 与 `crates/domain` 生产代码 `rg -n "test_configuration"` 为 **0 hits**；至少用 1 个 mock L1 扩展验证多扩展并行注册各自配置槽位互不干扰。

### R2：移除 `platform_preparation.rs` 中的工程操作键预派生
- **现状痛点**：
  - `crates/core/src/platform/platform_preparation.rs:448` 在创建通用 `platform_call` 记录时硬编码预派生 `operations: { "base", "candidate", "pull_request" }`，这是早期为 `engineering.git` 遗留的特例。
- **改造方案**：
  1. 在 `EngineExtension`（及 `PlatformExtension`）上新增默认返回空映射的钩子 `derive_platform_operations(&self, store: &dyn ProjectStore, request: &PlatformToolRequest) -> Result<BTreeMap<String, Id>>`。
  2. `platform_preparation.rs` 仅调用匹配扩展的 `derive_platform_operations`（结果非空时写入 `data["operations"]`），内核本身不再硬编码任何 `"base"` / `"candidate"` / `"pull_request"` / `"publish-pr"` 字面量。
  3. `crates/engineering` 在自身 `EngineExtension` 实现中派生上述 3 个确定性 ID，保证既有 Git/PR 幂等性与恢复语义不变。
- **验收门禁**：`crates/core/src/platform/platform_preparation.rs` 中零 `publish-base`/`publish-candidate`/`publish-pr`/`pull_request` 出现；`devdesk-engineering-adapters` 的 `git_resources` 与 `configured_workflows` 全绿。

### R3：将 `workflow_delivery` 的 PR/Git 读模型投影迁出 `crates/adapters`
- **现状痛点**：
  - `crates/adapters/src/read_models.rs:457-476` 中的 `delivery_summary()` 与 `crates/core/src/read_models.rs:391-413` 的 `WorkflowDeliverySummary` 硬编码了 `pull_request_url`、`pull_request_number`、`source_revision`、`merged` 及 `'git.delivery.merge'` SQL 联表查询。
- **改造方案**：
  1. 在 `crates/core/src/read_models.rs` 中将 `WorkflowManagementSummary.delivery` 与子流程摘要中的 `delivery` 字段泛化为 `Option<Value>`（不透明扩展摘要 JSON），删除 `WorkflowDeliverySummary` 工程特化结构体。
  2. 在 `crates/core/src/extension_spi/` 新增可选只读扩展钩子 `WorkflowSummaryContributor`（或并入 `EngineExtension::workflow_delivery_summary(store, project, instance) -> Result<Option<Value>>`）。
  3. 将 `workflow_delivery` + `platform_publish_stage` + `git.delivery.merge` 的读取逻辑迁回 `crates/engineering`（通过 `ProjectStore` / `ExtensionStateStore` 读取），`crates/adapters/src/read_models.rs` 彻底删除 PR/Git SQL 投影。
- **验收门禁**：`crates/adapters/src/read_models.rs` 与 `crates/core/src/read_models.rs` 中零 `pull_request` / `git.delivery.merge` 残留；纯 L0 `--no-default-features` 下工作流管理读模型正常返回 `delivery: null`，启用 `builtin-engineering` 后返回完整工程交付摘要。

### R4：权限审阅风险判定元数据化（去除 `engineering.` 前缀硬编码）
- **现状痛点**：
  - `crates/adapters/src/domain_packages.rs:826-834` 中 `permission_review` 通过 `ext.starts_with("engineering.")` 判断 `privileged_extension`，对未来第三方注册的高权限 L1 扩展（如本地数据库/文件系统/硬件控制扩展）无效。
- **改造方案**：
  1. 在 `devdesk_core::ExtensionDescriptor`（以及内置扩展清单元数据）新增显式布尔字段 `privileged: bool`（与可选 `risk_tags: &'static [&'static str]`）。
  2. `core.workspace/1` 声明 `privileged: false`（隔离沙箱目录）；`engineering.git/1` 与 `engineering.tests/1` 声明 `privileged: true`。
  3. `domain_packages.rs::permission_review` 改为查询全局扩展注册表的 `descriptor.privileged` 判定 `privileged_extension`，彻底移除 `"engineering."` 字符串前缀判断。
- **验收门禁**：`crates/adapters/src/domain_packages.rs` 非测试代码中零 `"engineering."` 字面量；单测验证自定义 mock 扩展声明 `privileged: true` 时自动触发 `privileged_extension` 风险标记。

### R5：架构门禁升级（永久锁定零回归）
- **改造方案**：
  1. 更新 `scripts/check/check-architecture.py`，将 `test_configuration`、`pull_request_url`、`pull_request_number`、`publish-pr`、`git.delivery.merge` 以及生产代码中对 `"engineering."` 的前缀硬编码全部纳入 L0（`domain`/`core`/`adapters`/`host` 非测试代码）的禁止词表，保持 **0 hits** 硬失败门禁。
- **Wave 1 整体验收**：
  - `cargo fmt --all --check`、双模式 `clippy -D warnings`、`check-architecture.sh`（0 files / 0 hits）、`check-defaults.sh`、`rpc_contract_inventory.py`、`check-docs.py`、全量 Rust 测试、Node 边界与 `phase5_ecosystem_contract.mjs`、5 项 Python 实机入口契约测试、`web` typecheck 全部全绿并提交。

---

## Wave 2：超大规模生态演进预案（按业务规模按需触发）

以下 3 项不属于架构缺陷，在 20~50 个领域包规模下并非瓶颈；当生态规模跨入下一量级时再按需启动：

### E1：进程内 WASM Domain Worker 后端（单机 100+ 并发领域包）
- **触发条件**：单机需要同时常驻运行 **50~200+ 个领域包**，Docker 容器每实例 ~30–50 MB 内存底噪成为主要成本。
- **方案概要**：
  - 复用 `crates/adapters/src/domain_packages/worker.rs` 已抽象的 `WorkerBackend` 边界，新增 `WorkerBackend::Wasm`（基于 Wasmtime + 禁 WASI 网络/文件系统 + Fuel/Epoch 指令超时 + 线性内存上限 128 MiB）。
  - 保持 JSON-RPC `describe` / `invoke` 协议不变，现有 JS 领域包可通过 QuickJS-in-WASM 运行时零改动迁移，或允许领域包直接发布 `.wasm` 入口。
- **验收门禁**：单机 100 并发领域包常驻内存 < 512 MiB，冷启 < 5 ms，超时与内存越界 100% 强制中止且不污染同进程其他领域。

### E2：`devdesk-core` 内部子 Crate 拆分（提升编译速度与边界清晰度）
- **触发条件**：核心团队并发开发频繁，`crates/core`（当前 65k 行 / 127 文件）增量编译耗时成为瓶颈。
- **方案概要**：
  - 沿 Phase 1 已整理好的 7 个子目录边界，将 `crates/core` 拆分为内部子 crate（如 `devdesk-spi`、`devdesk-config`、`devdesk-workflow`、`devdesk-session`），由 `devdesk-core` 作为轻量装配外观重导出，对外 API 与 L1/L2 契约零破坏。
- **验收门禁**：workspace 依赖图严格无环，增量修改单个子模块编译耗时下降 ≥ 50%。

### E3：第三方 L1 扩展外部进程 / WASM Component 动态加载（开放原生扩展生态）
- **触发条件**：出现大量外部第三方希望在不重新编译 `devdesk-host` 的前提下交付带本地宿主原语的新 L1 扩展。
- **方案概要**：
  - 基于现有 `PlatformExtension` / `WorkspaceLeaseProvider` / `CoreInputProvider` SPI，定义受限的本地 IPC / WASM Component 宿主协议，并复用 Phase 5 的 Ed25519 信任签名与 `domain.review` 权限审阅机制执行安装期授权与进程级隔离。
- **验收门禁**：外部独立编译的 L1 扩展二进制/组件无需重编 `devdesk-host`，经签名审阅后动态注册并通过完整 `extension_spi` 契约测试。
