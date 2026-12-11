# 配置发布、编译与权限资源

本专题负责将不可变的源定义编译为可执行的工作流计划、Agent 任务输入、项目规范快照与权限绑定。核心原则是**历史冻结**：编辑当前目录或重置模板只影响未来新建工作，绝不反向篡改已启动的执行计划与历史视图。

## 配置目录、发布与编译链路

| 阶段 | 模块 | 关键入口与职责 |
|---|---|---|
| 目录查询与可见性 | [configuration.rs](../../../crates/core/src/configuration/adoption/configuration.rs)、[configuration_catalog.rs](../../../crates/core/src/configuration/catalog/configuration_catalog.rs)、[configuration_queries.rs](../../../crates/core/src/configuration/catalog/configuration_queries.rs) | 显式复用能力、可见性检查、`configuration_index` / `configuration_records` / `configuration_reference_usages` / `project_configuration_context` |
| 变更预览与诊断 | [configuration_changes.rs](../../../crates/core/src/configuration/adoption/configuration_changes.rs) | `ConfigurationChangeSet`、`ConfigurationOperation`、`ConfigurationDiagnostic`、退役前引用检查与指纹计算 |
| 不可变发布 | [configuration_publication.rs](../../../crates/core/src/configuration/catalog/configuration_publication.rs) | `prepare_configuration_publication`、`validate_domain_configuration`、`configuration_transfer_witness` |
| 跨作用域迁移 | [configuration_transfers.rs](../../../crates/core/src/configuration/adoption/configuration_transfers.rs) | 配置跨范围采用（`stage` / `apply` / `cancel` / `status`）与原版本守卫 |
| 后台目录同步 | [catalog_sync.rs](../../../crates/core/src/configuration/catalog/catalog_sync.rs) | 显式后台发布与目录同步；普通读请求只拼装一次性目录，绝不隐式写库 |
| 工作流编译 | [configured_workflows.rs](../../../crates/core/src/workflow/execution/configured_workflows.rs) | `compile_workflow_sources`：将显式源修订闭合解析为冻结执行计划，校验扩展组依赖与处理器合法性 |
| 任务输入渲染 | [configured_runtime.rs](../../../crates/core/src/workflow/execution/configured_runtime.rs) | 生成单轮执行的固定任务正文、材料、Skill 与规范输入 |
| 结构静态检查 | [spec_lint.rs](../../../crates/core/src/configuration/policy/spec_lint.rs) | 统一的结构校验器，同时服务编辑期预览与发布期不可变准入 |

## 模板、默认安装与重置作业

- **[builtin_defaults.rs](../../../crates/core/src/configuration/catalog/builtin_defaults.rs)** 与 **[default_permissions.rs](../../../crates/core/src/configuration/policy/default_permissions.rs)**：管理出厂内核默认选择与权限预设（`template_permission_defaults`、`ensure_default_permissions`）。
- **[templates.rs](../../../crates/core/src/configuration/adoption/templates.rs)** 与 **[command_catalog.rs](../../../crates/core/src/application/command_catalog.rs)**：定义模板目录读写命令（`template_definition_write`、`template_catalog_query`）与重置语义。
- **[template_reset_jobs.rs](../../../crates/core/src/configuration/adoption/template_reset_jobs.rs)**：持久化全量模板重置作业的推进进度；只重置当前目录，已绑定到历史项目与工作流的不可变源修订保持完整。

## 规范快照与冻结视图

- **[standards.rs](../../../crates/core/src/configuration/adoption/standards.rs)** 与 **[project_standards.rs](../../../crates/core/src/configuration/adoption/project_standards.rs)**：`compare_work_standards`、`work_standard_choices`、`work_standard_selection` 处理项目级与领域实体级规范（Standard）的覆盖组合、冻结消费者记录与溯源比较。
- **[frozen_views.rs](../../../crates/core/src/configuration/adoption/frozen_views.rs)**：按原执行冻结的源修订集合重建只读历史视图；带内联计划变更的历史记录优先读取其冻结计划内的定义正文，不受目录最新默认值影响。

## 权限资源与安全切换

- **[permission_resources.rs](../../../crates/core/src/configuration/policy/permission_resources.rs)**：版本化的 Permission Profile 与目标分配共享持久配置命令账本，记录精确修订与反向引用。
- **[permission_switch.rs](../../../crates/core/src/configuration/policy/permission_switch.rs)**：切换项目或目标权限前先冻结原切换请求，再要求停止旧的写权限 worker，避免旧容器在权限收紧后继续写入工作区。

相关验证：[configuration_catalog.rs](../../../crates/adapters/tests/configuration_catalog.rs)、[configuration_changes.rs](../../../crates/adapters/tests/configuration_changes.rs)、[configuration_resources.rs](../../../crates/adapters/tests/configuration_resources.rs)、[project_standards.rs](../../../crates/adapters/tests/project_standards.rs)、[standard_snapshots.rs](../../../crates/adapters/tests/standard_snapshots.rs)、[configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs)。
