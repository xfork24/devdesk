# 出厂配置嵌入与全局目录

本专题说明出厂内核与工程配置资产如何在编译期校验并内嵌进二进制，以及运行期 `GlobalStore` 如何打开数据集、缓存配置目录与执行模板重置。

> **装配归属说明**：构造 `ports::ExecutionAdapters`（`RoutingHarness`、`CliGit`、`CommandTests`、`GitHubPullRequests`）的工厂函数 `execution_adapters(root)` 位于 [`devdesk-engineering-adapters`](../devdesk-engineering-adapters/overview.md)，不属于本 Crate。

## 1. 编译期出厂资产嵌入（[build.rs](../../../crates/adapters/build.rs)）

`build.rs` 是整个内核唯一允许直接读取 `kernel/` 目录的源文件（受 `check-architecture.py` 严格限制）。它在构建期加载 `schemas/` 中的 JSON Schema，逐一校验 `template-manifest.schema.json`、`source-definition.schema.json` 以及所有 `*_file` 正文，生成两份独立的 Rust 静态资产表：

1. **`kernel/core/` → `OUT_DIR/template_files.rs`（`TEMPLATE_FILES`）**：领域中立的内核出厂配置（模型、Harness、Sandbox、权限预设与内核平台工具定义）。
2. **`kernel/engineering/` → `OUT_DIR/engineering_files.rs`（`ENGINEERING_FILES`）**：工程扩展组的内置工具与配置定义，与核心工厂隔离内嵌，**仅当**项目所属领域包声明需要 `engineering.git/1` 或 `engineering.tests/1` 时才装配进入项目目录。

## 2. 内嵌配置装载与配方导出

- **[factory_bundle.rs](../../../crates/adapters/src/configuration/factory_bundle.rs)**：
  - `initialize()`：解析 `TEMPLATE_FILES` 并初始化进程级核心出厂配置集合；
  - `engineering_bundle()`：按需返回由 `ENGINEERING_FILES` 构建的静态 `devdesk_core::ConfigurationBundle`；
  - `packaged_harness`、`packaged_runtime`、`packaged_permission_presets`：读取内嵌的 6 种 Harness 配方与权限预设。
- **[examples/export_runtime_recipes.rs](../../../crates/adapters/examples/export_runtime_recipes.rs)**：可执行示例入口，直接复用同一套编译器导出当前出厂运行配方，供原生验收脚本消费，避免在外部脚本中复制配方编译逻辑。

## 3. `GlobalStore` 与配置目录缓存

| 模块 | 核心职责 |
|---|---|
| [catalog.rs](../../../crates/adapters/src/configuration/catalog.rs) | `GlobalStore`：获取数据集独占文件锁、校验布局标记与 `GLOBAL_SCHEMA_VERSION = 25`，管理全局配置库、全局偏好设置与项目预留目录 |
| [configuration_backend.rs](../../../crates/adapters/src/configuration/configuration_backend.rs) | 实现 `ports::ConfigurationBackend`，提供底层源定义校验与后端能力检查 |
| [configuration_cache.rs](../../../crates/adapters/src/configuration/configuration_cache.rs) | 版本化目录缓存，减少重复 JSON 解码；仅作为只读加速层，绝不充当第二套可写源存储 |
| [source_views.rs](../../../crates/adapters/src/configuration/source_views.rs) | 整理精确源修订的只读读取视图 |
| [configuration_reset.rs](../../../crates/adapters/src/configuration/configuration_reset.rs) | 模板目录重置的存储提交动作，校验当前目录代次，防止旧编辑页面覆盖重置后的新目录 |

相关验证：[configuration_catalog.rs](../../../crates/adapters/tests/configuration_catalog.rs)、[catalog_commit_cache.rs](../../../crates/adapters/tests/catalog_commit_cache.rs)、[dataset_preflight.rs](../../../crates/adapters/tests/dataset_preflight.rs)、[schema_contracts.rs](../../../crates/adapters/tests/schema_contracts.rs)。
