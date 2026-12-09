# 领域协议、实体与动态扩展注册

本专题是 DevDesk “通用内核 + 领域包 + 可选扩展组”架构的核心实现层：内核本身不认识具体业务对象（如软件需求或电商订单），而是通过协议协商、通用实体存储、动态扩展注册表与适配器能力上报来安全组合各类领域。架构背景见[领域平台设计](../../design/domain-platform.md)。

## 1. 领域包协议协商（[domain_protocol.rs](../../../crates/core/src/extension_spi/domain_protocol.rs)）

- **协议常量**：当前内核要求 `PACKAGE_FORMAT = 2` 与 `DOMAIN_PROTOCOL = 2`。
- **`Requires`**：领域包在构建期由 SDK 自动推导并写入 manifest 的内核依赖清单，包括 `host`（最低 Host 语义版本）、`handlers`（所需平台处理器）、`extensions`（所需扩展组引用，如 `engineering.git/1`）与 `rpc`（前端所需 RPC 方法）。
- **`Capabilities::current()`**：汇总本 Host 版本、协议常数、已注册的 `platform_handlers`、所有内核级 `core_inputs`、已注册的 `extensions` 能力详情以及未退役的 `rpc` 清单（供 `/capabilities` HTTP 接口与 `devdesk-host capabilities --print` 输出）。
- **两段准入校验**：
  - `Capabilities::admit(format, protocol)`：格式或协议号不匹配直接返回 `domain_protocol_unsupported`。
  - `Capabilities::negotiate(&Requires)`：逐项比较 `major.minor.patch` 数值版本与缺失列表，分别返回精准错误码：`host_version_unsupported`、`handler_unsupported`、`extension_unavailable`、`rpc_unsupported`。

## 2. 领域实体与工作流绑定（[domain_entities.rs](../../../crates/core/src/entity/domain_entities.rs)）

所有领域工作项均以统一资源类型 `KIND = "domain_entity"` 持久化在项目作用域内，跨领域包版本保持项目归属：

- **关系与工作区归属**：`DomainRelation` 表达实体间关系，`workspace_parent` 与 `workspace_target_owner` 解析实体在工作副本/上下文中的父级归属。
- **工作流与输出绑定**：`DomainWorkflowBinding`、`DomainOutputBinding` 与 `workflow_binding_key` 将工作流根实例及其输出锚定到具体领域实体，替代历史上硬编码的 Feature/Task 关系。
- **有界查询契约**：`EntitySelection`、`EntityQuery`、`EntityFilter`、`EntityWindow`、`EntitySearch` 与 `entity_page` / `handler_entities` 提供带严格上限的分页读取（`MAX_ENTITY_PAGE = 100`、`MAX_ENTITY_ITEMS = 200`），配合 `adapters` 的 `domain_entity_page.rs` 在 SQL 层完成筛选排序。

## 3. 动态平台注册表与工具语义（[handler_registry.rs](../../../crates/core/src/extension_spi/handler_registry.rs)）

为彻底消除核心工作流引擎对工程工具名称字符串的硬编码，`handler_registry.rs` 提供进程级动态注册表 `PlatformRegistry`（默认仅含领域中立的 `KERNEL_HANDLERS`，如 `spec.lint`、`project.*`、`configuration.*`、`workflow.*`、`entities.create`）：

- **`ToolSemantics`**：用领域中立的语义位描述每个平台 handler 的行为特征：
  - `read_only_agent_call`：只读文件系统权限下是否允许 Agent 调用；
  - `requires_network`：是否要求有效权限 Profile 开放网络；
  - `requires_runtime_lease`：是否要求工作流计划冻结执行运行时（Harness + Sandbox）；
  - `produces_workspace_snapshot` / `is_workspace_checkpoint`：是否产出工作区快照或保留跨返工检查点；
  - `supports_test_recovery`：是否产出可供自动测试恢复分析的结构化测试报告；
  - `optional_when_input_field_null`：指定输入端口字段为 `null` 时按未配置跳过；
  - `reconciliation: ReconciliationKind`：标记持久副作用核对类别（`None`、`SourcePublication`、`DeliveryOpen`、`DeliveryMerge`、`RemotePublish`）。
- **`ExtensionDescriptor`**：扩展组（如 `devdesk-engineering` 注册的 `engineering.git/1`、`engineering.tests/1`）通过 `register_extension` 一次性登记其 `handlers`、`core_inputs`、`core_input_selections`、`hooks`、`resources`、`provided_inputs` 与 `protected_workspace_paths`（仅当项目所属领域包声明依赖该扩展组时，对应受保护路径与 handler 才生效）。
- **外部提供者钩子**：`register_core_input_provider` 登记 `CoreInputProvider` 实现；`register_workspace_view_provider` 登记 `WorkspaceViewProvider` 实现。

## 4. 扩展 Hook 与资源消费（[extensions.rs](../../../crates/core/src/extension_spi/extensions.rs)）

`extensions.rs` 定义 `Hook`、`ProvidedSource`（如 `VerificationConfiguration`）与 `ProvidedInput`，并封装内核通过 `ports::DomainReader` 调用领域包绑定策略的标准入口：

- `worktree_branch`：调用绑定到 `worktree_branch` hook 的领域策略计算分支名，并校验归属不变与分支名安全（≤240 字符、不以 `-` 开头、无控制字符）。
- `pull_request_creation`：调用 `pull_request_creation` hook 生成 PR 标题与正文，并校验原始 `ChangeRequestParams` marker 完整保留。
- `project_test_discovery`：结合 `ports::Git::registered_revision` 与 `test_discovery` hook 发现固定修订上的测试入口，拒绝篡改原修订号。
- `test_reporter` / `test_authoring_guidance`：读取领域包在 `reporters` 与 `authoring_guidance` 集合中发布的资源（对自检说明限制非空且 ≤8192 字节）。

## 5. 适配器运行能力登记（[driver_capabilities.rs](../../../crates/core/src/extension_spi/driver_capabilities.rs)）

可执行协议事实由已安装的适配器在启动时通过 `install_driver_capabilities` 注册为 `DriverCapabilities`，绝不轻信配置源 JSON 的单方面声明；工作流与会话层通过 `driver_supports(provider, feature)` 查询真实驱动支持项。

相关验证：[domain_protocol.rs](../../../crates/core/src/extension_spi/domain_protocol.rs) 内联测试、[entities_create.rs](../../../crates/adapters/tests/entities_create.rs)、[v64_entity_recovery.rs](../../../crates/adapters/tests/v64_entity_recovery.rs)、[configured_workflows.rs](../../../crates/engineering-adapters/tests/configured_workflows.rs)。
