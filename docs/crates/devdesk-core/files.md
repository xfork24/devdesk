# `devdesk-core` 文件索引

返回 [core 概览](overview.md)。本表用于按文件名定位源码；理解完整用例流程请先读概览中的 8 篇专题。

由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/core/Cargo.toml) | Crate 清单（依赖 `devdesk-domain`，含 `test-fixtures` feature） |
| [src/agent_context.rs](../../../crates/core/src/agent_context.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/agent_output.rs](../../../crates/core/src/agent_output.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（从已完成 Turn 解码单份结构化结果） |
| [src/bootstrap_recovery.rs](../../../crates/core/src/bootstrap_recovery.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/builtin_defaults.rs](../../../crates/core/src/builtin_defaults.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/candidate_test_evidence.rs](../../../crates/core/src/candidate_test_evidence.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（交付计划声明的只读候选测试证据） |
| [src/catalog_sync.rs](../../../crates/core/src/catalog_sync.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（显式后台目录同步与发布） |
| [src/command_catalog.rs](../../../crates/core/src/command_catalog.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（`template_definition_write`、`template_catalog_query`） |
| [src/concurrency.rs](../../../crates/core/src/concurrency.rs) | [Engine、端口与资源提交](engine-and-ports.md)（`ReadSet`、`ResourceKey`、`PreparedChangeSet`） |
| [src/configuration.rs](../../../crates/core/src/configuration.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（可复用能力、可见性与引用检查） |
| [src/configuration_catalog.rs](../../../crates/core/src/configuration_catalog.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configuration_changes.rs](../../../crates/core/src/configuration_changes.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configuration_publication.rs](../../../crates/core/src/configuration_publication.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configuration_queries.rs](../../../crates/core/src/configuration_queries.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configuration_transfers.rs](../../../crates/core/src/configuration_transfers.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configured_runtime.rs](../../../crates/core/src/configured_runtime.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/configured_workflows.rs](../../../crates/core/src/configured_workflows.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/controller_automation_event_tests.rs](../../../crates/core/src/controller_automation_event_tests.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（分段委托自动通知合并测试） |
| [src/controller_calls.rs](../../../crates/core/src/controller_calls.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/controller_definitions.rs](../../../crates/core/src/controller_definitions.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（从完整源目录与显式根事实推导控制者配置） |
| [src/controller_event_tests.rs](../../../crates/core/src/controller_event_tests.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/controller_events.rs](../../../crates/core/src/controller_events.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/controller_interaction_reads.rs](../../../crates/core/src/controller_interaction_reads.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（基于权威工作流资源的人类交互投影） |
| [src/controller_interactions.rs](../../../crates/core/src/controller_interactions.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（人工声明与不可变交互证据） |
| [src/controller_lifecycle.rs](../../../crates/core/src/controller_lifecycle.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（人工经理生命周期与后继快照封存） |
| [src/controller_runtime.rs](../../../crates/core/src/controller_runtime.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/controllers.rs](../../../crates/core/src/controllers.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（`CONTROL_TOOLS`） |
| [src/conversation_admission.rs](../../../crates/core/src/conversation_admission.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_captures.rs](../../../crates/core/src/conversation_captures.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_controls.rs](../../../crates/core/src/conversation_controls.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_observations.rs](../../../crates/core/src/conversation_observations.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_runtime.rs](../../../crates/core/src/conversation_runtime.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_start.rs](../../../crates/core/src/conversation_start.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_submission.rs](../../../crates/core/src/conversation_submission.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversation_workers.rs](../../../crates/core/src/conversation_workers.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/conversations.rs](../../../crates/core/src/conversations.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（有界对话查询分发） |
| [src/credential_updates.rs](../../../crates/core/src/credential_updates.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/default_permissions.rs](../../../crates/core/src/default_permissions.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（默认权限与出厂预设） |
| [src/delivery_recovery.rs](../../../crates/core/src/delivery_recovery.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/domain_entities.rs](../../../crates/core/src/domain_entities.rs) | [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md)（项目级领域实体、关系与工作流绑定） |
| [src/domain_protocol.rs](../../../crates/core/src/domain_protocol.rs) | [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md)（`PACKAGE_FORMAT=2`、`DOMAIN_PROTOCOL=2` 与能力协商） |
| [src/driver_capabilities.rs](../../../crates/core/src/driver_capabilities.rs) | [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md)（适配器运行能力登记） |
| [src/environment.rs](../../../crates/core/src/environment.rs) | [Engine、端口与资源提交](engine-and-ports.md)（作用域化 ID 与时钟环境） |
| [src/experience_directory.rs](../../../crates/core/src/experience_directory.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/extensions.rs](../../../crates/core/src/extensions.rs) | [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md)（扩展 Hook 与资源消费入口） |
| [src/formal_inputs.rs](../../../crates/core/src/formal_inputs.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/formal_sessions.rs](../../../crates/core/src/formal_sessions.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/frozen_views.rs](../../../crates/core/src/frozen_views.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/governance.rs](../../../crates/core/src/governance.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（配置治理命令、不可变发布与运行协调） |
| [src/handler_registry.rs](../../../crates/core/src/handler_registry.rs) | [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md)（`PlatformRegistry`、`ExtensionDescriptor`、`ToolSemantics`、`ReconciliationKind`） |
| [src/human_governance.rs](../../../crates/core/src/human_governance.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（业务决定始终归属真实 Human 的回归测试） |
| [src/in_flight.rs](../../../crates/core/src/in_flight.rs) | [Engine、端口与资源提交](engine-and-ports.md)（进程内技术尝试去重表） |
| [src/integration_operations.rs](../../../crates/core/src/integration_operations.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/integrations.rs](../../../crates/core/src/integrations.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/interaction_delivery.rs](../../../crates/core/src/interaction_delivery.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/invocation.rs](../../../crates/core/src/invocation.rs) | [Engine、端口与资源提交](engine-and-ports.md)（应用边界构造的可信 `InvocationContext`） |
| [src/lib.rs](../../../crates/core/src/lib.rs) | [Engine、端口与资源提交](engine-and-ports.md)（`Engine` 与 9 个 `SchedulingStage`） |
| [src/live_runs.rs](../../../crates/core/src/live_runs.rs) | [Engine、端口与资源提交](engine-and-ports.md)（`stop_owned_runtime`、`stop_owned_external_tools`） |
| [src/manager_publication.rs](../../../crates/core/src/manager_publication.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/manager_workspace.rs](../../../crates/core/src/manager_workspace.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（`MANAGER_TOOLS`、`ManagerServices`） |
| [src/material_commands.rs](../../../crates/core/src/material_commands.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（人工材料与手动上下文写入） |
| [src/native_context_calls.rs](../../../crates/core/src/native_context_calls.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/orchestration.rs](../../../crates/core/src/orchestration.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（冻结计划发布与有界控制读取） |
| [src/permission_resources.rs](../../../crates/core/src/permission_resources.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（版本化权限 Profile 与目标绑定） |
| [src/permission_switch.rs](../../../crates/core/src/permission_switch.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（冻结切换请求并先停旧写 worker） |
| [src/platform_cleanup.rs](../../../crates/core/src/platform_cleanup.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（测试容器一次性清理授权与只读核对） |
| [src/platform_delivery.rs](../../../crates/core/src/platform_delivery.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（交付发布与 `operation_evidence` 门禁） |
| [src/platform_delivery_projection.rs](../../../crates/core/src/platform_delivery_projection.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（源工作项保留验证材料，门禁全部通过后仅发布经审代码投影） |
| [src/platform_facts.rs](../../../crates/core/src/platform_facts.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（平台调用事实收集与 `entities.create`） |
| [src/platform_observations.rs](../../../crates/core/src/platform_observations.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_preparation.rs](../../../crates/core/src/platform_preparation.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_publish.rs](../../../crates/core/src/platform_publish.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_reads.rs](../../../crates/core/src/platform_reads.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（精确源合同驱动的只读平台工具） |
| [src/platform_reconciliation.rs](../../../crates/core/src/platform_reconciliation.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_replies.rs](../../../crates/core/src/platform_replies.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_runtime.rs](../../../crates/core/src/platform_runtime.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/platform_tools.rs](../../../crates/core/src/platform_tools.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/ports.rs](../../../crates/core/src/ports.rs) | [Engine、端口与资源提交](engine-and-ports.md)（全部 15 个核心端口 trait） |
| [src/project_creation.rs](../../../crates/core/src/project_creation.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（预留后的原子项目元数据创建） |
| [src/project_reservation.rs](../../../crates/core/src/project_reservation.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（幂等项目身份预留） |
| [src/project_standards.rs](../../../crates/core/src/project_standards.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/project_updates.rs](../../../crates/core/src/project_updates.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（有限项目元数据更新准备） |
| [src/proposal_commands.rs](../../../crates/core/src/proposal_commands.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（基于已完成讨论的提案命令） |
| [src/provider_tools.rs](../../../crates/core/src/provider_tools.rs) | [团队主管与平台工具](manager-and-platform-tools.md) |
| [src/publication_retry.rs](../../../crates/core/src/publication_retry.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（同谱系已完成发布的显式重试采纳） |
| [src/read_models.rs](../../../crates/core/src/read_models.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（有界展示投影，绝不用于授权） |
| [src/repository_dispatch.rs](../../../crates/core/src/repository_dispatch.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/repository_projection.rs](../../../crates/core/src/repository_projection.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/repository_runtime.rs](../../../crates/core/src/repository_runtime.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/repository_updates.rs](../../../crates/core/src/repository_updates.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md)（显式仓库元数据准备上下文） |
| [src/resource_receipts.rs](../../../crates/core/src/resource_receipts.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（物化回执与经验导入记录） |
| [src/rpc_contracts.json](../../../crates/core/src/rpc_contracts.json) | [Engine、端口与资源提交](engine-and-ports.md)（JSON-RPC 入口合同清单） |
| [src/rpc_contracts.rs](../../../crates/core/src/rpc_contracts.rs) | [Engine、端口与资源提交](engine-and-ports.md)（RPC 合同装载、准入与回归检查） |
| [src/runtime_callbacks.rs](../../../crates/core/src/runtime_callbacks.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（已授权操作的有界回调恢复） |
| [src/runtime_registry.rs](../../../crates/core/src/runtime_registry.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md)（不可变运行安装登记） |
| [src/sealed_commands.rs](../../../crates/core/src/sealed_commands.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（跨文件 I/O 保持原准入计划的封存写入） |
| [src/session_assembly.rs](../../../crates/core/src/session_assembly.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/session_commands.rs](../../../crates/core/src/session_commands.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/settings.rs](../../../crates/core/src/settings.rs) | [Engine、端口与资源提交](engine-and-ports.md)（全局偏好设置独立并发版本） |
| [src/spec_lint.rs](../../../crates/core/src/spec_lint.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（统一配置结构静态检查器） |
| [src/standards.rs](../../../crates/core/src/standards.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/template_reset_jobs.rs](../../../crates/core/src/template_reset_jobs.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md)（全量模板重置持久进度） |
| [src/templates.rs](../../../crates/core/src/templates.rs) | [配置发布、编译与权限资源](configuration-and-catalog.md) |
| [src/tool_calls.rs](../../../crates/core/src/tool_calls.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/tool_creation.rs](../../../crates/core/src/tool_creation.rs) | [外部集成、凭据与仓库调度](integrations-and-repositories.md) |
| [src/work_owners.rs](../../../crates/core/src/work_owners.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（材料与对话共用的显式归属事实） |
| [src/worker_reconciliation.rs](../../../crates/core/src/worker_reconciliation.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md) |
| [src/workflow_authorization.rs](../../../crates/core/src/workflow_authorization.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_budget.rs](../../../crates/core/src/workflow_budget.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_change_commit.rs](../../../crates/core/src/workflow_change_commit.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_change_preview.rs](../../../crates/core/src/workflow_change_preview.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_children.rs](../../../crates/core/src/workflow_children.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_commits.rs](../../../crates/core/src/workflow_commits.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_control_reads.rs](../../../crates/core/src/workflow_control_reads.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（精确只读控制事实） |
| [src/workflow_controls.rs](../../../crates/core/src/workflow_controls.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（公开工作流暂停/恢复/取消控制） |
| [src/workflow_delivery_migration.rs](../../../crates/core/src/workflow_delivery_migration.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（保留源证据的人工交付传输迁移） |
| [src/workflow_detail.rs](../../../crates/core/src/workflow_detail.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（单实例展示详情投影） |
| [src/workflow_dispatch.rs](../../../crates/core/src/workflow_dispatch.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_driver.rs](../../../crates/core/src/workflow_driver.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（确定性与经理驱动共用控制内核） |
| [src/workflow_driving.rs](../../../crates/core/src/workflow_driving.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（资源级命令与租约驱动推进） |
| [src/workflow_eligibility.rs](../../../crates/core/src/workflow_eligibility.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_evaluation.rs](../../../crates/core/src/workflow_evaluation.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_execution_controls.rs](../../../crates/core/src/workflow_execution_controls.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_facts.rs](../../../crates/core/src/workflow_facts.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_failure.rs](../../../crates/core/src/workflow_failure.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（有界失败消息解析） |
| [src/workflow_material_inputs.rs](../../../crates/core/src/workflow_material_inputs.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_materials.rs](../../../crates/core/src/workflow_materials.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_observation_facts.rs](../../../crates/core/src/workflow_observation_facts.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（祖先证据、独立测试自检说明与不可变续跑输入） |
| [src/workflow_outputs.rs](../../../crates/core/src/workflow_outputs.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_readiness.rs](../../../crates/core/src/workflow_readiness.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_reading.rs](../../../crates/core/src/workflow_reading.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（作用域感知的有界原生投影读取） |
| [src/workflow_reconciliation.rs](../../../crates/core/src/workflow_reconciliation.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_recovery.rs](../../../crates/core/src/workflow_recovery.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（基于独立测试失败回执重开生产步骤） |
| [src/workflow_repair_attempts.rs](../../../crates/core/src/workflow_repair_attempts.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（修复尝试去重与升级提醒） |
| [src/workflow_resources.rs](../../../crates/core/src/workflow_resources.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_retries.rs](../../../crates/core/src/workflow_retries.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_retry_drafts.rs](../../../crates/core/src/workflow_retry_drafts.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（读取前驱尝试草稿，无正式输出授权） |
| [src/workflow_review.rs](../../../crates/core/src/workflow_review.rs) | [返工、计划变更与故障恢复](workflow-changes.md)（精确产物人工评审与例外签署） |
| [src/workflow_rework.rs](../../../crates/core/src/workflow_rework.rs) | [返工、计划变更与故障恢复](workflow-changes.md) |
| [src/workflow_rule_hints.rs](../../../crates/core/src/workflow_rule_hints.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（带原生版本见证的展示提示，不用于授权） |
| [src/workflow_rules.rs](../../../crates/core/src/workflow_rules.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_runtime.rs](../../../crates/core/src/workflow_runtime.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_runtime_facts.rs](../../../crates/core/src/workflow_runtime_facts.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（脱敏后的公开执行事实投影） |
| [src/workflow_segment_actions.rs](../../../crates/core/src/workflow_segment_actions.rs) | [团队主管与平台工具](manager-and-platform-tools.md)（有限委托下的可选确定性动作与正常回收合并） |
| [src/workflow_segments.rs](../../../crates/core/src/workflow_segments.rs) | [工作流启动、派发与输出接纳](workflow-execution.md) |
| [src/workflow_start.rs](../../../crates/core/src/workflow_start.rs) | [工作流启动、派发与输出接纳](workflow-execution.md)（含 `start_domain_workflow`） |
| [src/workspace_commands.rs](../../../crates/core/src/workspace_commands.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（仅处理 Human 来源的 `project.update` 元数据更新） |
| [src/workspace_continuation.rs](../../../crates/core/src/workspace_continuation.rs) | [会话、项目材料与上下文读取](session-resources-and-permissions.md)（同执行跨轮次保留未提交静止工作区） |

<!-- crate-files:end -->
