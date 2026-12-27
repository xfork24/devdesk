# `devdesk-core`：应用用例、端口与执行内核

`devdesk-core` 是应用层内核（分层秩 2，`#![forbid(unsafe_code)]`）。它依赖 `devdesk-domain`、`devdesk-spi`、`serde`、`serde_json` 与 `uuid`，通过端口使用存储和执行适配器。它包含两部分：

- `Engine` 及其端口，供开发 Host 使用。用户、经理或调度器发起操作后，应用层核对身份、读取有界事实、调用领域规则，在事务外执行外部动作，再以乐观并发控制（OCC）提交状态。
- 领域服务执行内核，由开发 Host 和集群角色共用。它不依赖 `Engine`，只推进一次服务调用的步骤、检查点和事务账本。

## 专题与源码目录

| 专题 | 关键模块与职责 |
|---|---|
| [Engine、端口与资源提交](engine-and-ports.md) | `lib.rs` 汇总 `Engine` 与调度阶段。`application/` 定义端口和可信调用上下文。并发与 RPC 合同由 `devdesk-spi` 提供 |
| [领域协议、实体与动态扩展注册](domain-protocol-and-extensions.md) | `extension_spi/` 装配运行期扩展，`entity/` 处理项目和实体。领域包格式 2 与领域协议 3 定义在 `devdesk-spi` 的 `protocol/domain_protocol.rs` |
| [配置发布、编译与权限资源](configuration-and-catalog.md) | `configuration/catalog/` 负责目录与发布，`adoption/` 保存和解析采用关系与工具选择，`policy/` 校验权限和 Spec，`runtime/` 管理运行配置 |
| [工作流启动、派发与输出接纳](workflow-execution.md) | `workflow/execution/` 负责启动、就绪、预算和驱动，`workflow/evidence/` 负责事实与产物接纳，`workflow/reads/` 提供有界读取 |
| [发现问题与归类](improvement-findings.md) | `workflow/improvement/` 中的观察器、证据整理和归类：从运行记录认定问题，合并成事项，再判断该改哪里。生产运行时的证据也从这里导入 |
| [返工、计划变更与故障恢复](workflow-changes.md) | `workflow/planning/` 负责评审、返工、计划变更与运行环境切换，`workflow/recovery/` 负责重试、服务商等待和结果核对，`workflow/improvement/` 负责持续改进，`runtime/` 提供重启与回调恢复。工程交付恢复见 `devdesk-engineering` 的 `delivery_recovery/` |
| [团队主管与平台工具](manager-and-platform-tools.md) | `workflow/controller/` 负责主管与控制者，`workflow/delegation/` 负责同 Host 委托，`workflow/approval/` 负责代批授权，`platform/` 负责平台工具生命周期，`session/provider_tools.rs` 处理先绑定的工具调用 |
| [会话、项目材料与上下文读取](session-resources-and-permissions.md) | `session/` 负责冻结绑定和轮次，`session/conversation/` 处理对话，`entity/` 提供工作归属、材料与经验 |
| [领域服务执行内核](service-runtime.md) | `service_runtime/` 推进步骤并写检查点，`service_binding/` 解析事务声明，`service_transactions/` 是事务账本与 Saga 判断 |
| [外部集成、凭据与仓库调度](integrations-and-repositories.md) | `integration/` 提供调用与核对，`configuration/runtime/` 管理凭据更新和运行目录。工程仓库规则位于 `devdesk-engineering` 的 `repository/` |

## 不变量

- 适配器不推进业务状态。`Engine` 调用端口只取得事实或执行已授权的动作，接纳与状态流转由 `core` 决定。
- `InvocationContext`（[invocation.rs](../../../crates/core/src/application/invocation.rs)）由 Host 在应用边界构造，不从 RPC 参数解码 `actor`。
- `core` 源码不写死工程工具名。工程语义通过 `devdesk-spi` 的 `handler_registry.rs` 注册。

入口：[lib.rs](../../../crates/core/src/lib.rs) · 全量文件索引：[files.md](files.md) · 架构背景：[分层设计](../../design/layers.md) / [领域平台设计](../../design/domain-platform.md)。
