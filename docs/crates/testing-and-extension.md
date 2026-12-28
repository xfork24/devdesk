# 测试分层与扩展指南

测试按所覆盖的边界分层放置。许多验证 `devdesk-core` 行为的集成测试位于 `crates/adapters/tests/`，因为它们需要真实 SQLite、文件系统或受控的端口夹具。

## 测试分层地图

| 层级 | 位置 | 覆盖重点 | 是否需要外部依赖 |
|---|---|---|---|
| 纯领域单元测试 | `crates/domain/src/` 下的模块单元测试，例如 `workflow/tests.rs` | DAG 拓扑、配置引用图、`CompletionRule`、失败处置与序列化合同 | 否（零 I/O） |
| SPI 合同测试 | `crates/spi/src/protocol/`、`extensions/`、`resources/` | 协议版本协商、RPC 作用域、动态注册和资源并发契约 | 否 |
| 核心应用单元测试 | `crates/core/src/workflow/controller/`、`workflow/recovery/`、`entity/` 等子目录 | 控制事件、人类治理不变量、工作流重试与结果核对 | 否 |
| 服务内核单元测试 | `crates/core/src/service_runtime.rs`、`service_runtime/`、`service_binding/`、`service_transactions/` 内的测试 | 步骤推进、检查点恢复、能力核对、计划解析、账本与 Saga 判断 | 否 |
| 工程元数据单元测试 | `crates/engineering/src/lib.rs`、`testing/`、`platform/` | `engineering.git/1` / `engineering.tests/1` 注册幂等与 `.git` 受保护路径门控 | 否 |
| 核心 + 存储/适配集成测试 | `crates/adapters/tests/*.rs`（启用 `test-fixtures` feature） | 真实 SQLite OCC 提交、读模型边界、工作流并发、v65 起的领域实体恢复、权限编译、OAuth/集成、来件登记领域端到端 | 多数离线；Docker 夹具按需 |
| 工程适配器集成测试 | `crates/engineering-adapters/tests/*.rs` | `CliGit` 工作树与交付投影、`CommandTests`、GitHub PR marker 恢复、项目测试发现与配置工作流 | 本地 Git；`delivery_acceptance` 需 Docker |
| Host 服务与性能回归 | `crates/host/src/services/`、`domains/`、`transport/`、`workspace/` 和 `diagnostics/` | 领域服务与 REST、委托交接与发布、材料传输、多库历史隔离、工作流实跑调度、活动前端与冷加载基准（opt-in） | 离线或显式隔离备份集 |
| 集群角色单元测试 | `crates/host/src/cluster/release/tests.rs` 与 `transactions.rs`、`rollback.rs`、`webhook.rs`、`worker.rs` 内的测试 | 发布固定与回退、事务授权、本地撤销、Webhook。`worker.rs` 和 `webhook.rs` 各有一个 `#[ignore]` 用例 | `#[ignore]` 用例需要 PostgreSQL，前者还需要对象存储 |
| 跨进程合同与验收 | `tests/entrypoints/*`、`tests/browser/*`、`tests/live/*` | HTTP/SSE/Lifecycle 合同、领域包 SDK 与独立发布验收、原生 Harness 协议探针与浏览器端到端 | 按脚本声明 |
| 集群运行时验收 | `tests/entrypoints/domain_runtime.py` 与 `runtime_*.py` | 多进程 Control/Runtime/Adapter，接管、归档、发布、Saga、换主与恢复 | Docker、PostgreSQL、MinIO |

`devdesk-core`、`devdesk-adapters` 与 `devdesk-engineering-adapters` 定义了 `test-fixtures` feature，只在 `dev-dependencies` 或测试构建中启用，提供可复现的时钟、ID 和测试夹具。

集群运行时验收由人工按需运行，`check.sh` 和 CI 都不执行。`runtime_preparation.py` 名字相近，但它验证开发 Host 的运行环境准备，属于常规检查。

## 按改动范围选择验证

| 改动内容 | 首选测试入口 |
|---|---|
| 领域规则、错误码或 JSON 合同 | `cargo test -p devdesk-domain`、[schema_contracts.rs](../../crates/adapters/tests/schema_contracts.rs) |
| 配置发布、模板重置或工作流编译 | [configuration_catalog.rs](../../crates/adapters/tests/configuration_catalog.rs)、[configuration_changes.rs](../../crates/adapters/tests/configuration_changes.rs)、[configured_workflows.rs](../../crates/engineering-adapters/tests/configured_workflows.rs) |
| 工作流派发、接纳、返工、并发或领域实体恢复 | [workflows.rs](../../crates/adapters/tests/workflows.rs)、[workflow_resource_concurrency.rs](../../crates/adapters/tests/workflow_resource_concurrency.rs)、[v65_entity_recovery.rs](../../crates/adapters/tests/v65_entity_recovery.rs)、[entities_create.rs](../../crates/adapters/tests/entities_create.rs) |
| 经理编排与平台工具权限 | [manager_workspace.rs](../../crates/adapters/tests/manager_workspace.rs)、[orchestration.rs](../../crates/adapters/tests/orchestration.rs)、[controller_event_tests.rs](../../crates/core/src/workflow/controller/controller_event_tests.rs) |
| SQLite 提交、读模型或存储迁移/扩展 | [resource_commits.rs](../../crates/adapters/tests/resource_commits.rs)、[collection_versions.rs](../../crates/adapters/tests/collection_versions.rs)、[advisory_read_bounds.rs](../../crates/adapters/tests/advisory_read_bounds.rs)、[workflow_storage_scaling.rs](../../crates/adapters/tests/workflow_storage_scaling.rs) |
| Git / GitHub / 测试执行器 | [git_resources.rs](../../crates/engineering-adapters/tests/git_resources.rs)、[github_resources.rs](../../crates/engineering-adapters/tests/github_resources.rs)、[command_tests.rs](../../crates/engineering-adapters/tests/command_tests.rs)、[delivery_acceptance.rs](../../crates/engineering-adapters/tests/delivery_acceptance.rs) |
| Harness 协议、Docker、权限或凭据 | [docker_resources.rs](../../crates/adapters/tests/docker_resources.rs)、[permissions.rs](../../crates/adapters/tests/permissions.rs)、[permission_profiles.rs](../../crates/adapters/tests/permission_profiles.rs)、[credential_updates.rs](../../crates/adapters/tests/credential_updates.rs) |
| 外部 HTTP/MCP/OAuth 接入 | [tool_integrations.rs](../../crates/adapters/tests/tool_integrations.rs)、[integration_operations.rs](../../crates/adapters/tests/integration_operations.rs) |
| 领域包与独立构建 | [intake.rs](../../crates/adapters/tests/intake.rs)、`tests/entrypoints/domain_sdk.mjs`、`tests/entrypoints/domain_packages.mjs` |
| 领域服务、委托与发布 | `cargo test -p devdesk-host --locked services::`、`cargo test -p devdesk-host --locked domains::`、`tests/entrypoints/domain_services.py`、`tests/entrypoints/service_lifecycle.py` |
| 服务步骤、检查点或能力核对 | `cargo test -p devdesk-core --locked service_runtime`、[effect_tests.rs](../../crates/host/src/services/effect_tests.rs)、`tests/entrypoints/runtime_boundary.py`、`tests/entrypoints/runtime_parity.py`（同一 ZIP 在两种 Host 上的逐步轨迹，分别与期望表核对） |
| 事务账本与 Saga | `cargo test -p devdesk-core --locked service_transactions`、`tests/entrypoints/runtime_transactions.py`、`tests/entrypoints/runtime_binding.py`、`tests/entrypoints/runtime_saga.py`、`tests/entrypoints/runtime_saga_faults.py`、`tests/entrypoints/runtime_saga_matrix.py`、`tests/entrypoints/runtime_saga_{settlement,targets,manual,contract,payment,isolation,orders,tls}.py`。随机模型测试失败时打印种子，用 `DEVDESK_SEED=<种子>` 重放 |
| 集群领取、租约、归档与发布 | `cargo test -p devdesk-host --locked cluster::`、`tests/entrypoints/runtime_scheduler.py`、`tests/entrypoints/runtime_pool.py`、`tests/entrypoints/runtime_recovery.py`、`tests/entrypoints/runtime_release.py` |
| 集群存储布局、换主与协议升级 | `tests/entrypoints/runtime_failover.py`（真实的 Patroni）、`tests/entrypoints/runtime_storage_checks.py`、`tests/entrypoints/runtime_standby.py`、`tests/entrypoints/runtime_cutover.py`、`tests/entrypoints/runtime_upgrade.py` |
| 集群的数据库、对象存储与目标连接 | `cargo test -p devdesk-adapters --locked --lib service_cluster`、`tests/entrypoints/runtime_clients.py`（静默断连、应答丢失、TLS）、`tests/entrypoints/runtime_objects.py`（单份与两份存储停机、区域、临时凭据、分段上传） |
| 离线迁移、备份与恢复 | `cargo test -p devdesk-adapters --locked schema_migration`、`tests/entrypoints/dataset_protocol.py` |
| HTTP / SSE / 生命周期 | `tests/entrypoints/http_contract.py`、`tests/entrypoints/event_tail_contract.py`、`tests/entrypoints/lifecycle_contract.py` |

集群场景由 `domain_runtime.py` 按代号组合运行，参数和前置依赖见[运行时手册](../runtime/README.md)。

## 扩展检查清单

### 1. 新增 RPC 命令或查询
1. 在 [RPC 数据清单](../../crates/spi/src/rpc_contracts.json) 登记方法、访问分类、作用域与前置条件，由 [SPI 合同加载器](../../crates/spi/src/protocol/rpc_contracts.rs) 解析和验证。同步更新 `schemas/rpc.schema.json`、相关 JSON Schema 与 [RPC 参考](../design/reference/rpc.md)。
2. 写命令校验 `InvocationContext` 来源、`command_id` 幂等重放与 `ReadSet` 原版本。查询走有界读模型，不修改状态，也不恢复完整 `ProjectState`。
3. 在 `devdesk-host` 对应模块接入分发，项目 ID 由请求显式给出。
4. 补齐未授权、过期版本冲突（`revision_conflict`）、跨项目越界与重复提交幂等测试。

### 2. 新增 `devdesk-core` 端口（Port）
1. 先核对 [application/ports.rs](../../crates/core/src/application/ports.rs) 的现有端口。确实需要新端口时，用领域类型建模输入输出，存储连接和容器调度参数留在适配器内。
2. 对有外部副作用的能力同时设计 `start/begin`、`poll/inspect`、`stop/cleanup` 与只读 `reconcile` 语义，区分 `NotApplied` / `Applied` / `Unknown`。
3. 在 `devdesk-adapters` 或 `devdesk-engineering-adapters` 提供生产实现，在 [workspace/mod.rs](../../crates/host/src/workspace/mod.rs)（或 `execution_adapters`）注入 `Engine`，并补充超时与未知副作用恢复测试。

### 3. 新增 Harness Provider
1. 在 `devdesk-domain` 的 [runtime.rs](../../crates/domain/src/execution/runtime.rs) 增加 `HarnessProvider` 变体与 `HarnessTraits` 静态特征，更新 [execution_recipe.rs](../../crates/domain/src/execution/execution_recipe.rs) 配方编译规则与 `schemas/`。
2. 在 `devdesk-adapters` 的 [harness/routing.rs](../../crates/adapters/src/harness/routing.rs) 增加路由并在 `driver_capability_registry` 登记驱动能力，实现启动、协议帧、工具桥（ACP 或 MCP）、停止证明与清理核对。在 [runtime_preparation.rs](../../crates/adapters/src/runtime/runtime_preparation.rs) / [runtime_verification.rs](../../crates/adapters/src/runtime/runtime_verification.rs) 实现离线无凭据协议探针。
3. 在 `kernel/core/harnesses/` 发布对应出厂定义并更新 `manifest.json`，补齐协议转换单元测试、权限边界测试及 `tests/entrypoints/` 探针验证。

### 4. 新增扩展组（Extension Group）
1. 内置扩展在 `kernel/<扩展>/extension.json` 声明 `id`、`version`、`core_inputs`、`hooks`、`resources`、`provided_inputs` 与 `protected_workspace_paths`，处理器的 `HandlerContract` 与 `ToolSemantics` 写在实现模块的 `HANDLERS` 中（参考 `devdesk-engineering`），两者由 `BuiltinExtensionManifest::embedded_descriptor` 合成 `ExtensionDescriptor`。外部扩展见[外部 L1 扩展](devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。`devdesk-domain`、`devdesk-core` 和 `devdesk-adapters` 的生产源码不得出现扩展专属词汇，由 `check-architecture.py` 检查。
2. 在对应的执行适配器 Crate 实现 `CoreInputProvider` / `WorkspaceLeaseProvider` 或端口适配器，提供幂等的 `register()`，再登记到 Host 的 [composition.rs](../../crates/host/src/composition.rs)。架构检查不允许 Host 的其他生产代码引用 L1 crate。
3. 在 `kernel/` 维护该扩展组的出厂工具定义并在 `build.rs` 嵌入；若领域包使用该扩展，需在其 manifest 的 `requires.extensions` 显式声明。
4. 补充“未声明该扩展时拒绝调用 handler / 不保护扩展路径”以及“已注册时正常协商和执行”的测试。

### 5. 新增领域服务效果
1. 在 [service_step.rs](../../crates/domain/src/execution/service_step.rs) 的 `ServiceOperation` 增加变体，在 [service_runtime.rs](../../crates/core/src/service_runtime.rs) 的 `prepare` 中校验，并在 [decision.rs](../../crates/core/src/service_runtime/decision.rs) 的 `boundary` 归类为纯计算、同库原子或外部效果。
2. 声明 `execution_v1` 的服务需要对应的能力项，见 [capability.rs](../../crates/core/src/service_runtime/capability.rs)。
3. 分别接入两个宿主：开发 Host 的 [runner.rs](../../crates/host/src/services/runner.rs) 和集群的 [worker.rs](../../crates/host/src/cluster/worker.rs)。集群不支持的效果要明确拒绝。
4. 同步 SDK 与 `schemas/`，在 `tests/fixtures/parity/expected.json` 中按契约写出期望轨迹，用 `runtime_parity.py` 核对两端。期望表不由运行结果生成。

## 常用本地校验命令

```bash
python3 scripts/check/check-docs.py
python3 tests/entrypoints/test_docs_checker.py
./scripts/check/check-architecture.sh
./scripts/check/check-style.sh
cargo test --workspace --locked
```

完整门禁为 `./scripts/check/check.sh`。汇报结果时写明执行的命令、通过范围，以及没有覆盖的外部依赖，例如真实 Docker、真实模型或 macOS 钥匙串授权。
