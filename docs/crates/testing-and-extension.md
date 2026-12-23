# 测试分层与扩展指南

DevDesk 的测试按所覆盖的边界分层放置。许多验证 `devdesk-core` 应用行为的集成测试位于 `crates/adapters/tests/`，因为它们需要真实 SQLite 与文件系统或受控的端口夹具；测试所在 Crate 不等于被测责任只属于该 Crate。

## 测试分层地图

| 层级 | 位置 | 覆盖重点 | 是否需要外部依赖 |
|---|---|---|---|
| 纯领域单元测试 | `crates/domain/src/` 下的模块单元测试，例如 `workflow/tests.rs` | DAG 拓扑、配置引用图、`CompletionRule`、失败处置与序列化合同 | 否（零 I/O） |
| SPI 合同测试 | `crates/spi/src/protocol/`、`extensions/`、`resources/` | 协议版本协商、RPC 作用域、动态注册和资源并发契约 | 否 |
| 核心应用单元测试 | `crates/core/src/workflow/controller/`、`workflow/recovery/`、`entity/` 等职责子目录 | 控制事件、人类治理不变量、工作流重试与结果核对 | 否 |
| 工程元数据单元测试 | `crates/engineering/src/lib.rs`、`testing/`、`platform/` | `engineering.git/1` / `engineering.tests/1` 注册幂等与 `.git` 受保护路径门控 | 否 |
| 核心 + 存储/适配集成测试 | `crates/adapters/tests/*.rs`（启用 `test-fixtures` feature） | 真实 SQLite OCC 提交、读模型边界、工作流并发、v65 起的领域实体恢复、权限编译、OAuth/集成、来件登记领域端到端 | 多数离线；Docker 夹具按需 |
| 工程适配器集成测试 | `crates/engineering-adapters/tests/*.rs` | `CliGit` 工作树与交付投影、`CommandTests`、GitHub PR marker 恢复、项目测试发现与配置工作流 | 本地 Git；`delivery_acceptance` 需 Docker |
| Host 服务与性能回归 | `crates/host/src/services/`、`domains/`、`transport/`、`workspace/` 和 `diagnostics/` | 领域服务与 REST、委托交接与发布、材料传输、多库历史隔离、工作流实跑调度、活动前端与冷加载基准（opt-in） | 离线或显式隔离备份集 |
| 跨进程合同与验收 | `tests/entrypoints/*`、`tests/browser/*`、`tests/live/*` | HTTP/SSE/Lifecycle 合同、领域包 SDK 与独立发布验收、原生 Harness 协议探针与浏览器端到端 | 按脚本声明 |

> **`test-fixtures` Feature**：`devdesk-core`、`devdesk-adapters` 与 `devdesk-engineering-adapters` 均定义了 `test-fixtures` feature，仅在 `dev-dependencies` 或测试构建中启用，用于暴露可复现时钟/ID 环境与确定性测试夹具。生产路径绝不回退到测试替身。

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
| 离线迁移、备份与恢复 | `cargo test -p devdesk-adapters --locked schema_migration`、`tests/entrypoints/dataset_protocol.py` |
| HTTP / SSE / 生命周期 | `tests/entrypoints/http_contract.py`、`tests/entrypoints/event_tail_contract.py`、`tests/entrypoints/lifecycle_contract.py` |

## 扩展检查清单

### 1. 新增 RPC 命令或查询
1. 在 [RPC 数据清单](../../crates/spi/src/rpc_contracts.json) 登记方法、访问分类、作用域与前置条件。由 [SPI 合同加载器](../../crates/spi/src/protocol/rpc_contracts.rs) 解析和验证。同步更新适用的 JSON Schema 与 [RPC 参考](../design/reference/rpc.md)。
2. 明确区分写命令与只读查询：写命令必须校验 `InvocationContext` 来源、`command_id` 幂等重放与 `ReadSet` 原版本；查询路径走有界读模型，不顺便修改状态或恢复完整 `ProjectState`。
3. 在 `devdesk-host` 对应模块接入分发，确认不会破坏项目隔离（绝不依赖全局“当前活动项目”）。
4. 补齐未授权、过期版本冲突（`revision_conflict`）、跨项目越界与重复提交幂等测试。

### 2. 新增 `devdesk-core` 端口（Port）
1. 先核对 [application/ports.rs](../../crates/core/src/application/ports.rs) 的现有端口。确实需要新端口时，用领域类型建模输入输出，存储连接和容器调度参数留在适配器内。
2. 对有外部副作用的能力同时设计 `start/begin`、`poll/inspect`、`stop/cleanup` 与只读 `reconcile` 语义，区分 `NotApplied` / `Applied` / `Unknown`。
3. 在 `devdesk-adapters` 或 `devdesk-engineering-adapters` 提供生产实现，在 [workspace/mod.rs](../../crates/host/src/workspace/mod.rs)（或 `execution_adapters`）注入 `Engine`，并补充超时与未知副作用恢复测试。

### 3. 新增 Harness Provider
1. 在 `devdesk-domain` 的 [runtime.rs](../../crates/domain/src/execution/runtime.rs) 增加 `HarnessProvider` 变体与 `HarnessTraits` 静态特征，更新 [execution_recipe.rs](../../crates/domain/src/execution/execution_recipe.rs) 配方编译规则与 `schemas/`。
2. 在 `devdesk-adapters` 的 [harness/mod.rs](../../crates/adapters/src/harness/mod.rs) 登记适配器驱动能力（`install_driver_capabilities`）与路由逻辑，实现启动、协议帧、工具桥（如 ACP/MCP）、停止证明与清理核对；在 [runtime_preparation.rs](../../crates/adapters/src/runtime/runtime_preparation.rs) / [runtime_verification.rs](../../crates/adapters/src/runtime/runtime_verification.rs) 实现离线无凭据协议探针。
3. 在 `kernel/core/harnesses/` 发布对应出厂定义并更新 `manifest.json`，补齐协议转换单元测试、权限边界测试及 `tests/entrypoints/` 探针验证。

### 4. 新增扩展组（Extension Group）
1. 内置扩展在 `kernel/<扩展>/extension.json` 声明 `id`、`version`、`core_inputs`、`hooks`、`resources`、`provided_inputs` 与 `protected_workspace_paths`，处理器的 `HandlerContract` 与 `ToolSemantics` 写在实现模块的 `HANDLERS` 中（参考 `devdesk-engineering`），两者由 `BuiltinExtensionManifest::embedded_descriptor` 合成 `ExtensionDescriptor`。外部扩展见[外部 L1 扩展](devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展)。**严禁**将扩展专属词汇引入 `devdesk-domain`、`devdesk-core` 或 `devdesk-adapters` 生产源码（`check-architecture.py` 会直接拦截）。
2. 在对应的执行适配器 Crate 实现 `CoreInputProvider` / `WorkspaceLeaseProvider` 或端口适配器，提供幂等的 `register()`，再登记到 Host 的 [composition.rs](../../crates/host/src/composition.rs)。架构检查不允许 Host 的其他生产代码引用 L1 crate。
3. 在 `kernel/` 维护该扩展组的出厂工具定义并在 `build.rs` 嵌入；若领域包使用该扩展，需在其 manifest 的 `requires.extensions` 显式声明。
4. 补充“未声明该扩展时拒绝调用 handler / 不保护扩展路径”以及“已注册时正常协商和执行”的测试。

## 常用本地校验命令

```bash
python3 scripts/check/check-docs.py
python3 tests/entrypoints/test_docs_checker.py
./scripts/check/check-architecture.sh
./scripts/check/check-style.sh
cargo test --workspace --locked
```

完整门禁脚本为 `./scripts/check/check.sh`；结果汇报时请如实记录执行命令、通过范围与未覆盖的外部依赖边界（如真实 Docker、真实模型或签名的 macOS Keychain 授权）。
