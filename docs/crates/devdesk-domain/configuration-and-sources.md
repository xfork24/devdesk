# 配置源、引用图与规范

本专题描述可版本化配置如何定义、引用、组合与冻结。`devdesk-domain` 只校验结构合法性与依赖闭合，不读取磁盘或数据库；目录装载与编译由 [devdesk-core 配置与目录](../devdesk-core/configuration-and-catalog.md) 负责。

## 核心模块与关键类型

| 模块 | 关键类型与职责 |
|---|---|
| [source.rs](../../../crates/domain/src/configuration/source.rs) | `SourceDefinition`、精确修订引用与源类型枚举；根引用与 `data` 内容共同参与不可变配置身份与摘要计算 |
| [configuration.rs](../../../crates/domain/src/configuration/configuration.rs) | 独立配置资源与显式工作流规格的结构和校验 |
| [configuration_graph.rs](../../../crates/domain/src/configuration/configuration_graph.rs) | 配置引用图与依赖闭合检查：验证源类型间允许的引用关系、缺失依赖检测与防循环校验 |
| [configuration_usages.rs](../../../crates/domain/src/configuration/configuration_usages.rs) | 基于精确源修订派生的只读反向引用计算，支持删除/退役前的使用影响分析 |
| [governance.rs](../../../crates/domain/src/configuration/governance.rs) | `ConfigurationRecord` 等版本化配置记录与可执行工作流冻结记录类型（无 I/O） |
| [standards.rs](../../../crates/domain/src/configuration/standards.rs) | 规范（Standard）定义、覆盖规则、固定快照，以及领域工作引用 `WorkReference` 与规范化的 `domain_entity_key` 标识工具 |
| [template_catalog.rs](../../../crates/domain/src/configuration/template_catalog.rs) | 模板目录成员关系与出厂目录视图模型；目录成员变更独立于已冻结的历史配置与执行记录 |
| [agent_rsi.rs](../../../crates/domain/src/configuration/agent_rsi.rs) | Agent 级的个人改进协议选择；资产授权仍归项目 |
| [agents.rs](../../../crates/domain/src/agents/agents.rs) | `AgentProfile` 与 Agent / Role / Capability 的组合规则 |

## 组合与冻结不变量

1. **职责正交**：Agent 只组合 Role 与 Capability；具体步骤在 Workflow 中定义；Skill 提供领域方法与参考资料；Permission Profile 提供执行权限边界。禁止把角色或权限语义塞进名称字符串，以免绕过显式依赖追踪。
2. **精确引用与不可变历史**：`WorkReference` 与 `domain_entity_key` 将规范采用（Standard adoption）绑定到具体的领域实体和精确修订。后续修改目录默认值只影响新启动的工作流，不反向改写已冻结的执行计划或历史规范快照。数据库不再用触发器禁止修改 `source_definitions`（触发器 `catalog_source_update` 只推进目录时钟），所以“新行为用新修订”是写入方必须遵守的约定，不能当作存储层保证。
3. **删除与退役守卫**：变更或退役源定义前，借助 `configuration_usages` 与 `configuration_graph` 确认反向引用闭合，防止悬空引用破坏历史工作流回放或恢复。

修改任何配置源字段时，需同步核对 `schemas/`、`devdesk-core` 的发布/编译模块以及 `kernel/` / `plugins/` 中的配置定义。

相关验证：[configuration_resources.rs](../../../crates/adapters/tests/configuration_resources.rs)、[standard_snapshots.rs](../../../crates/adapters/tests/standard_snapshots.rs)、[project_standards.rs](../../../crates/adapters/tests/project_standards.rs)。
