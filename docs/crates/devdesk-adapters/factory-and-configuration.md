# 出厂配置嵌入与全局目录

本页说明出厂配置如何嵌入 Host，以及 `GlobalStore` 如何打开数据集、缓存配置目录与执行模板重置。执行适配器的工厂 `execution_adapters(root)` 在 [`devdesk-engineering-adapters`](../devdesk-engineering-adapters/overview.md)。

## 1. 编译期出厂资产嵌入（[build.rs](../../../crates/adapters/build.rs)）

`crates/adapters/build.rs` 从 `kernel/core/` 与 `kernel/core-workspace/` 读取领域无关的内核出厂配置，用 `schemas/` 中的 JSON Schema 校验清单和每条源定义，并收集 `*_file` 正文，分别生成 `OUT_DIR/template_files.rs`（`TEMPLATE_FILES`）和 `OUT_DIR/core_workspace_files.rs`（`CORE_WORKSPACE_FILES`）。模型、Harness、Sandbox、权限预设、内核平台工具与通用工作区工具均从这两张表读取。

`kernel/engineering/` 由工程扩展自己的构建脚本嵌入，并随扩展注册。其工具在领域包声明 `engineering.git/1` 或 `engineering.tests/1` 后按扩展组装配。 [工程构建脚本](../../../crates/engineering/build.rs) · [工程扩展目录](../../kernel/engineering-catalog.md)

## 2. 内嵌配置装载与配方导出

- **[factory_bundle.rs](../../../crates/adapters/src/configuration/factory_bundle.rs)**：
  - `initialize()`：解析 `TEMPLATE_FILES` 并初始化进程级核心出厂配置集合；
  - `packaged_harness`、`packaged_runtime`、`packaged_permission_presets`：读取内嵌的 7 种 Harness 配方与权限预设；`packaged_runtime_in` 把配方换到指定的 Sandbox，例如工程扩展提供的 Rust Sandbox。
- **[examples/export_runtime_recipes.rs](../../../crates/adapters/examples/export_runtime_recipes.rs)**：用同一套编译器导出当前出厂运行配方，供原生验收脚本使用。参数 `名称=文件` 追加扩展自带的 Sandbox。

## 3. `GlobalStore` 与配置目录缓存

| 模块 | 核心职责 |
|---|---|
| [catalog.rs](../../../crates/adapters/src/configuration/catalog.rs) | `GlobalStore`：获取数据集独占文件锁、校验布局标记与 `GLOBAL_SCHEMA_VERSION = 26`，管理全局配置库、全局偏好设置与项目预留目录 |
| [configuration_backend.rs](../../../crates/adapters/src/configuration/configuration_backend.rs) | 实现 `ports::ConfigurationBackend`，提供底层源定义校验与后端能力检查 |
| [configuration_cache.rs](../../../crates/adapters/src/configuration/configuration_cache.rs) | 版本化目录缓存，减少重复 JSON 解码。只读，不作为第二套源存储 |
| [catalog_records.rs](../../../crates/adapters/src/configuration/catalog_records.rs) | 各项目目录快照共用逐字段完全相同的不可变记录，只按实际新增的部分计入缓存预算 |
| [source_views.rs](../../../crates/adapters/src/configuration/source_views.rs) | 精确源修订的只读视图 |
| [configuration_reset.rs](../../../crates/adapters/src/configuration/configuration_reset.rs) | 模板目录重置的存储提交动作，校验当前目录代次，防止旧编辑页面覆盖重置后的新目录 |

相关验证：[configuration_catalog.rs](../../../crates/adapters/tests/configuration_catalog.rs)、[catalog_commit_cache.rs](../../../crates/adapters/tests/catalog_commit_cache.rs)、[dataset_preflight.rs](../../../crates/adapters/tests/dataset_preflight.rs)、[schema_contracts.rs](../../../crates/adapters/tests/schema_contracts.rs)。
