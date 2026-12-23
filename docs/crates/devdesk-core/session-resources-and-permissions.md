# 会话、项目材料与上下文读取

本专题涵盖普通讨论与工作流 Agent 会话的统一执行管道、工作区续跑、项目元数据与材料写入，以及跨项目只读上下文与经验目录访问。

## 1. 会话与轮次（Conversation & Session）主管道

| 阶段 | 核心模块 | 职责 |
|---|---|---|
| 命令与查询入口 | [conversations.rs](../../../crates/core/src/session/conversation/conversations.rs)、[session_commands.rs](../../../crates/core/src/session/session_commands.rs)、[conversation_submission.rs](../../../crates/core/src/session/conversation/conversation_submission.rs) | 有界对话查询分发；接收带身份与原版本守卫的会话建立与发言命令 |
| 运行资源装配 | [session_assembly.rs](../../../crates/core/src/session/session_assembly.rs)、[formal_sessions.rs](../../../crates/core/src/session/formal_sessions.rs)、[resource_receipts.rs](../../../crates/core/src/platform/resource_receipts.rs) | 经 `SessionResources` 解析并冻结本次会话采用的 Agent、Harness/Sandbox 安装、权限 Profile、连接与物化回执 |
| 固定输入与准入 | [formal_inputs.rs](../../../crates/core/src/session/formal_inputs.rs)、[conversation_admission.rs](../../../crates/core/src/session/conversation/conversation_admission.rs) | 构造单轮不可变输入并校验并发与准入条件 |
| 启动与轮询推进 | [conversation_start.rs](../../../crates/core/src/session/conversation/conversation_start.rs)、[conversation_runtime.rs](../../../crates/core/src/session/conversation/conversation_runtime.rs) | 通过 `ports::Harness` 推进会话启动、轮次派发、协议观察与终态判定 |
| 观察、捕获与交互 | [conversation_observations.rs](../../../crates/core/src/session/conversation/conversation_observations.rs)、[conversation_captures.rs](../../../crates/core/src/session/conversation/conversation_captures.rs)、[interaction_delivery.rs](../../../crates/core/src/session/interaction_delivery.rs) | 落盘供应商消息/终态、生成对话捕获快照，以及把合法人工回答回传给挂起的 `PendingInteraction` |
| 控制、回收与核对 | [conversation_controls.rs](../../../crates/core/src/session/conversation/conversation_controls.rs)、[conversation_workers.rs](../../../crates/core/src/session/conversation/conversation_workers.rs)、[worker_reconciliation.rs](../../../crates/core/src/session/worker_reconciliation.rs) | 取消轮次、核对 worker 停止证明与容器清理；结果不明时保留核对状态 |
| 工作区续跑 | [workspace_continuation.rs](../../../crates/engineering/src/workspace/workspace_continuation.rs) | 在同一执行的不同轮次之间保留静止且未提交的工作区现场，确保续跑仅复用经内核核验的同一冻结输入与权限边界 |
| 双边通信 | [agent_messages.rs](../../../crates/core/src/session/agent_messages.rs)、[delegation.rs](../../../crates/core/src/session/delegation.rs)、[peer_relay.rs](../../../crates/core/src/session/peer_relay.rs)、[peer_learning.rs](../../../crates/core/src/session/peer_learning.rs) | 项目讨论会话之间的 Agent 来信、委托进展与跨 Host 转发；操作者只负责开通或撤销通道，经验摘要须本地批准后才能分享 |
| 讨论提案 | [proposal_commands.rs](../../../crates/core/src/entity/proposal_commands.rs) | `native_proposal_command`：基于真实完成讨论与精确目标版本创建、修订、拒绝或采用提案，绝不赋予工作流或平台执行证明 |

原输入的成功派发观察已持久化后，本地接纳回调遇到 `storage_busy` 会延后到下一调度轮，继续同一持久状态机。恢复须核对确切会话、轮次、Worker、原开启意图及不可变 `dispatch` 成功观察，原派发资格不会授予第二次发送。缺少或不匹配回执时仍保留未知并要求核对，不能因本地存储繁忙推断外部输入未发送。

原生上下文工具的读取结果和回复观察由 [context_observations.rs](../../../crates/core/src/session/context_observations.rs) 在进程内有界保留，最多 128 份、32 MiB 编码材料，按原存储命名空间、调用版本、阶段和提交指纹恢复同一观察。存储 I/O 不持有缓冲互斥锁，后台 Platform 阶段继续调度，配置视图共享原缓冲。读取与回复均不重新执行。Worker 已完成或停止时，仍先保存已实际返回的原回复观察；取消后迟到的读取结果只保留事实，不回复已停止模型。进程中断丢失尚未持久化的观察时，仍保留原核对要求。

## 2. 项目生命周期、归属与材料封存

- **[project_reservation.rs](../../../crates/core/src/entity/project_reservation.rs)** 与 **[project_creation.rs](../../../crates/core/src/entity/project_creation.rs)**：两阶段项目创建——先在全局库耐久预留唯一项目身份（支持并发/重试返回同一预留库），再由 Host 完成目录与数据库初始化并提交原子项目元数据。
- **[workspace_commands.rs](../../../crates/core/src/entity/workspace_commands.rs)**：处理原生 **`project.update`** 命令，仅允许真实 `Human` 来源修改项目白名单元数据字段（`title`、`workspace`、`concurrency`（1–32）、`workspace_definition`），带幂等回执与 `ReadSet` 版本校验。不再承担任何领域工作项创建。
- **[work_owners.rs](../../../crates/core/src/entity/work_owners.rs)**：为材料、对话与项目编辑提供统一的显式归属事实读取（`WorkOwnerFacts`）。
- **[material_commands.rs](../../../crates/core/src/entity/material_commands.rs)** 与 **[sealed_commands.rs](../../../crates/core/src/entity/sealed_commands.rs)**：处理人工材料上传与手动上下文编辑。文件封存在 SQL 事务外通过 `ArtifactStore` 执行并保留原始有限准入计划，崩溃恢复前先核验文件身份与 SHA-256。

## 3. 上下文工具与经验目录

- **[agent_context.rs](../../../crates/core/src/session/agent_context.rs)** 与 **[native_context_calls.rs](../../../crates/core/src/session/native_context_calls.rs)**：暴露受控的上下文读取工具定义（`context_tool_definition`）与调用事实追踪（`ContextCallFacts`），经 `AgentContextReader` 端口按显式引用读取项目资料、经验或上游输出。
- **[lesson_records.rs](../../../crates/core/src/entity/lesson_records.rs)**：个人经验条目的权威记录。每条经验是一份带修订的治理记录，使用与结果是按派发编号的不可变事实。
- **[experience_directory.rs](../../../crates/core/src/entity/experience_directory.rs)** 与 **[manager_publication.rs](../../../crates/core/src/workflow/controller/manager_publication.rs)**：维护跨库经验目录与共享目录投影；衍生索引支持后台修复，但不替代来源项目库的权威授权。

相关验证：[conversations.rs](../../../crates/adapters/tests/conversations.rs)、[project_reservations.rs](../../../crates/adapters/tests/project_reservations.rs)、[project_creation.rs](../../../crates/adapters/tests/project_creation.rs)、[experience_directory.rs](../../../crates/adapters/tests/experience_directory.rs)、[experience_imports.rs](../../../crates/adapters/tests/experience_imports.rs)。
