# JSON Schema 契约

所有 Schema 均遵循 JSON Schema Draft 2020-12，支持离线解析相对引用，并随运行包一并发布。出厂 `manifest.json` 的 `types` 键仅接受当前支持的源分类，拼写错误或未支持的分类会在构建期校验时被拒绝。

| 入口 | 当前合同 |
|---|---|
| `orchestration.schema.json` | 工作流调度配置、控制权限视图、执行主体（Actor）、变更集（ChangeSet）、类型化材料与运行时变更。 |
| `rpc.schema.json` | JSON-RPC 请求与响应、配置修订、原生执行，以及工作流实例与步骤执行记录（StepExecution）。 |
| `domain-package.schema.json` / `domain-contributions.schema.json` | 领域包 ZIP 的文件清单、处理器声明及多端界面贡献（含查询、输入与展示字段）。 |
| `domain-entity-types.schema.json` | 领域包可选的业务实体类型目录，按精确类型修订携带实体的 JSON Schema。 |
| `host-lifecycle.schema.json` | Host 启动初始化与优雅退出时的实例信息、版本前置条件与生命周期快照。 |
| `workflow.schema.json` | Workflow v6：阶段（Stage）、四种执行器、显式端口、访问范围、资源预算与有界完成规则。 |
| `agent-task.schema.json` | `ConfiguredAgentTask`（渲染器 `agent-task/v9`，历史任务兼容 v6/v7/v8），保存实际轮次、Agent、输入正文、来源与摘要。 |
| `spec.schema.json` / `standard.schema.json` | Spec v3 与 Standard v4：动态内容检查项及不可变规范快照。 |
| `project-configuration.schema.json` / `work-configuration.schema.json` | 项目配置 v4 与通用工作采用记录 v1。 |
| `manifest.schema.json` | 原始材料清单、会话快照（Snapshot）与产物（Artifact）清单。 |
| `role.schema.json` / `capability.schema.json` / `agent-input.schema.json` / `agent-composition.schema.json` | 角色（Role）、能力（Capability）及 Agent 组合；角色本身不隐式推导工作类型或写权限。 |
| `tool.schema.json` / `integration*.schema.json` / `tool-call.schema.json` / `skill-package.schema.json` | 平台工具、HTTP/OpenAPI/MCP 外部接入、授权绑定、工具调用记录与 Skill 技能包。 |
| `delegation-acceptance-criteria.schema.json` | 软件开发委托的验收标准：由委托方发起委托时固化在委托契约中，双方共同以此验收（包结构与公开验收用例）。 |
| `acceptance-opinion.schema.json` | 决策点验收意见：判据与证据、阻断项及责任步骤、延后核验事项与最终结论，供人工审批与受托主管共用。 |
| `preflight-receipt.schema.json` | 受理前检查（Preflight）回执：逐项状态、缺项补齐方式及延后检查步骤。 |
| `delegation-acceptance-receipt.schema.json` / `service-acceptance-rules.json` | Host 对受托交付签发的验收回执，以及全部验收规则的统一登记表。 |
| `domain-service.schema.json` / `service-api.schema.json` | 单个领域服务的契约，以及 `service.*` 与 `/service/*` 的响应、事件与错误格式（`saga.*` 等内部事件仅由生产集群 Control 记录，经 `service.events` 返回）。 |
| `service-transactions.schema.json` | 独立事务端点的请求、命令、响应与错误格式（仅用于启用 `transaction_only` 或 `transaction_targets` 的 Control，OpenAPI 3.1 与 SDK 类型由此生成）。 |
| `runtime-deployment.schema.json` | 生产进程配置文件 Schema，覆盖 Control、Runtime、Adapter、Agent 执行端与迁移命令；`--role preflight --config` 与启动自检共用，[字段表](../docs/runtime/configuration.md#字段表)由此自动生成。 |
| `target-protocol.schema.json` | Adapter 与外部业务目标系统之间的通信协议：调用、签名回执、路由、能力证书与契约。目标适配器开发包据此校验，与 Host 的一致性由 `cluster/saga/contract_tests.rs` 保证。 |
| `source-definition.schema.json` / `source-reference.schema.json` / `template-manifest.schema.json` | 配置源的统一包装格式、`identity:revision` 引用语法，以及内置目录与领域包目录的清单格式。 |
| `delivery-type.schema.json` / `standard-snapshot.schema.json` | 交付物类型定义，以及项目冻结的 Standard 快照。 |
| `domain-model-v1.schema.json` / `domain-capability-discovery.schema.json` | SDK 领域模型导出格式与 Host 能力发现清单格式。 |
| `domain-integration-templates.schema.json` | 领域包声明的 HTTP、OpenAPI 与 MCP 集成模板。 |
| `model.schema.json` | 模型配置源的参数与能力声明。 |
| `result-layout-cases.json` | 标准服务页面排版结果的共用测试判例（供 Web 实现与试装器核对，非 JSON Schema）。 |
| `permission*.schema.json` / `sandbox.schema.json` | 权限预设（Profile）、精确绑定、冻结权限闭包及执行后端配置。 |

## 校验边界与约定

- **Schema 只校验数据结构。** 跨修订引用、作用域隔离、依赖 DAG、角色与 Agent 兼容性、证据来源、权限落盘与人工确认摘要，均由领域层与执行器进一步核验——通过 Schema 不代表业务内容合规。
- **Agent 输出格式统一。** 所有 Agent 输出统一为 `{ status, summary, outputs }`；各端口按显式 Delivery 的格式与内容 Schema 接纳，内容评审检查项由当前 Spec 动态决定。测试与 Git 回执必须来自真实的平台工具调用，模型生成的 JSON 不能冒充执行证据。
- **仅接受当前契约。** 已移除的旧版协议结构不再兼容；讨论提案 v2 统一保存 `delivery_ref`、`title`、`value` 与 `input_refs`。
- **可执行断言与定位证据。** Spec 中的 `assertion`、`evidence_required` 以及 `ContentCheckReport` 中的 `locations` 属于可执行校验结构，未知原语、越界位置或复杂度超限均会被拒绝；证据摘要与机器结果由冻结输入检查器负责核对。
- **字符与字节长度差异。** JSON Schema 的长度限制按字符计数，不能替代 Rust 对 UTF-8 字节数的精确校验。

## 离线验证命令

```bash
cargo test -p devdesk-adapters --features test-fixtures --test schema_contracts --locked
cargo test -p devdesk-engineering-adapters --test configured_workflows --locked
```

上述回归测试会离线编译每个 Schema 及其 `$defs`，校验出厂配置、Serde 默认值、冻结计划与运行实例、权限预设及非法输入。配置源与执行期解析规则详见[源配置与执行解析](../docs/design/configuration.md)。
