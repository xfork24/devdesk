# `devdesk-domain`：纯领域模型与无 I/O 规则

`devdesk-domain` 是整个 Workspace 的最底层（分层秩 0），在 [lib.rs](../../../crates/domain/src/lib.rs) 顶部强制声明 `#![forbid(unsafe_code)]`。它仅依赖纯计算库（`serde`、`serde_json`、`thiserror`、`sha2`、`url`），不访问文件系统、进程、环境变量、系统时钟或随机数，也不依赖任何外层 Crate。

> **核心定位澄清**：内核不再内置 `Feature` / `Task` 结构体。具体业务工作项（如软件需求、任务或电商订单）全部作为**领域包实体（domain-package entities）**存放在项目作用域内，由领域包声明 Schema 与关系；`devdesk-domain` 只表达领域中立的通用内核对象（`Project`、`Document`、`Session`、`Snapshot`、`Artifact`、工作流、配置源与权限类型）和通用扩展数据结构。

## 专题阅读顺序

| 专题 | 覆盖模块与核心内容 |
|---|---|
| [工作归属、产物与工程契约](work-and-materials.md) | `lib.rs`（`MaterialOwner`、`EngineeringState`、`Error`）、`artifact.rs`（`ArtifactSeal`）、`deliverable.rs`、`spec_checks.rs`、`repository.rs`、`testing.rs` |
| [配置源、引用图与规范](configuration-and-sources.md) | `source.rs`、`configuration*.rs`、`governance.rs`、`standards.rs`（`WorkReference`、`domain_entity_key`）、`template_catalog.rs`、`agents.rs` |
| [工作流结构、规则与编排](workflows-and-checks.md) | `workflow.rs`、`workflow_change.rs`、`workflow_driver.rs`、`workflow_failure.rs`、`workflow_time.rs`、`orchestration.rs` |
| [运行环境、会话、权限与接入](runtime-and-permissions.md) | `conversation.rs`、`agent_task.rs`、`agent_context.rs`、`execution*.rs`、`runtime.rs`（6 种 `HarnessProvider`）、`model_provider.rs`、`permission*.rs`、`integrations.rs` |

## 使用边界

- `devdesk-core` 负责采集真实事实（含通过 `ApplicationEnvironment` 提供的 ID 与时间）并调用本包的纯校验/求值函数。
- `devdesk-adapters` 负责把本包类型持久化到 SQLite 或编码为 Docker/Harness/HTTP 协议帧。
- 一个结构体能够通过 `serde` 反序列化，只代表格式有效，**绝不等于**调用方已经获得执行或批准授权。

入口：[lib.rs](../../../crates/domain/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[领域平台设计](../../design/domain-platform.md) / [分层设计](../../design/layers.md)。
