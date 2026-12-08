# `devdesk-core`：应用用例引擎、端口与扩展内核

`devdesk-core` 是应用层内核（分层秩 1，`#![forbid(unsafe_code)]`），仅依赖 `devdesk-domain`、`serde`/`serde_json` 与 `uuid`，不包含任何具体存储、Docker、Git 或网络实现。它将用户、经理或调度器发出的操作转化为受约束的应用用例：核对调用身份、通过端口读取有界事实、调用 `devdesk-domain` 校验规则、在事务外执行必要外部动作、最后以乐观并发控制（OCC）提交状态。

## 8 篇专题地图

| 专题 | 关键模块与职责 |
|---|---|
| [Engine、端口与资源提交](engine-and-ports.md) | `lib.rs`（`Engine`、9 个 `SchedulingStage`）、`ports.rs`（15 个端口 trait）、`concurrency.rs`、`rpc_contracts.*`、`settings.rs`、`live_runs.rs` |
| [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md) | `domain_protocol.rs`（`PACKAGE_FORMAT=2`、`DOMAIN_PROTOCOL=2`）、`domain_entities.rs`、`extensions.rs`、`handler_registry.rs`、`driver_capabilities.rs` |
| [配置发布、编译与权限资源](configuration-and-catalog.md) | `configuration*.rs`、`configured_workflows.rs`、`configured_runtime.rs`、`catalog_sync.rs`、`templates*.rs`、`standards.rs`、`project_standards.rs`、`frozen_views.rs`、`spec_lint.rs`、`permission_*.rs` |
| [工作流启动、派发与输出接纳](workflow-execution.md) | `workflow_start.rs`、`workflow_dispatch.rs`、`workflow_driver*.rs`、`workflow_readiness.rs`、`workflow_eligibility.rs`、`workflow_budget.rs`、`workflow_children.rs`、`workflow_segments*.rs`、`workflow_outputs.rs`、`agent_output.rs`、`workflow_rules.rs`、`workflow_materials*.rs`、`workflow_reading.rs` |
| [返工、计划变更与故障恢复](workflow-changes.md) | `workflow_change_*.rs`、`workflow_review.rs`、`workflow_rework.rs`、`workflow_retries.rs`、`workflow_retry_drafts.rs`、`workflow_repair_attempts.rs`、`workflow_recovery.rs`、`workflow_reconciliation.rs`、`workflow_delivery_migration.rs`、`bootstrap_recovery.rs`、`delivery_recovery.rs`、`publication_retry.rs`、`candidate_test_evidence.rs` |
| [团队主管与平台工具](manager-and-platform-tools.md) | `controllers*.rs`（`CONTROL_TOOLS`）、`manager_workspace.rs`（`MANAGER_TOOLS`）、`orchestration.rs`、`platform_*.rs`、`provider_tools.rs` |
| [会话、项目材料与上下文读取](session-resources-and-permissions.md) | `conversations*.rs`、`session_*.rs`、`formal_*.rs`、`workspace_continuation.rs`、`work_owners.rs`、`material_commands.rs`、`sealed_commands.rs`、`workspace_commands.rs`、`project_*.rs`、`agent_context.rs`、`native_context_calls.rs`、`experience_directory.rs` |
| [外部集成、凭据与仓库调度](integrations-and-repositories.md) | `integrations.rs`、`integration_operations.rs`、`tool_calls.rs`、`tool_creation.rs`、`credential_updates.rs`、`runtime_registry.rs`、`repository_*.rs` |

## 阅读核心不变量

- **适配器不能推进领域状态**：`Engine` 调用端口仅获取技术事实或执行受授权的物理动作，业务接纳与状态流转始终由 `core` 负责。
- **可信调用边界**：`InvocationContext`（[invocation.rs](../../../crates/core/src/invocation.rs)）由 Host 在应用边界构造，严禁直接从 RPC JSON 解码 `actor` 字段。
- **内核零工程词汇**：工程专属语义通过 `handler_registry.rs` 动态注入，不在 `core` 源码中硬编码业务工具名。

入口：[lib.rs](../../../crates/core/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[分层设计](../../design/layers.md) / [领域平台设计](../../design/domain-platform.md)。
