# `devdesk-domain`：纯领域模型与无 I/O 规则

`devdesk-domain` 是 Workspace 的最底层（分层秩 0），[lib.rs](../../../crates/domain/src/lib.rs) 声明 `#![forbid(unsafe_code)]`。它只依赖纯计算库（`serde`、`serde_json`、`thiserror`、`sha2`、`url`），不访问文件系统、进程、环境变量、系统时钟或随机数，也不依赖任何外层 Crate。

本包只表达领域中立的内核对象：`Project`、`Document`、`Session`、`Snapshot`、`Artifact`、工作流、配置源、权限类型、领域服务的步骤决定和通用扩展数据。软件需求、任务或来件等业务工作项是领域包实体，由领域包声明 Schema 与关系，不在这里定义结构体。

## 专题阅读顺序

| 专题 | 覆盖模块与核心内容 |
|---|---|
| [工作归属、产物与工程契约](work-and-materials.md) | `records/` 保存工作归属与项目状态类型，`delivery/` 保存产物、交付物和 Spec，`error/` 保存跨层错误契约 |
| [配置源、引用图与规范](configuration-and-sources.md) | `configuration/` 保存源、引用图、作用域、标准、用量和模板目录 |
| [工作流结构、规则与编排](workflows-and-checks.md) | `workflow/` 保存工作流定义、驱动、时限、失败、变更、编排、代批授权和改进合同 |
| [运行环境、会话、权限与接入](runtime-and-permissions.md) | `agents/`、`execution/` 和 `permissions/` 保存会话、运行、领域服务步骤及权限合同；`agent_task.rs`、`agent_context.rs`、`model_provider.rs`、`model_usage.rs` 和 `permission_profile.rs` 位于 `src/` 根 |

## 使用边界

- `devdesk-core` 负责采集事实（含通过 `ApplicationEnvironment` 提供的 ID 与时间）并调用本包的纯校验/求值函数。
- `devdesk-adapters` 负责把本包类型持久化到 SQLite 或编码为 Docker/Harness/HTTP 协议帧。
- 一个结构体能够通过 `serde` 反序列化，只说明格式有效，不说明调用方已获得执行或批准授权。

入口：[lib.rs](../../../crates/domain/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[领域平台设计](../../design/domain-platform.md) / [分层设计](../../design/layers.md)。
