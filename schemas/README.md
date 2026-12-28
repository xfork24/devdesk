# JSON Schema 契约

所有 Schema 使用 Draft 2020-12，可离线解析相对引用，随运行包发布。出厂 manifest 的 types 键仅接受当前源分类，拼写错误或未支持分类会在构建校验时被拒绝。

| 入口 | 当前合同 |
|---|---|
| `orchestration.schema.json` | Workflow 内嵌 scheduling、控制权限执行视图、actor、ChangeSet、typed material 和运行时变更。 |
| `rpc.schema.json` | JSON-RPC、配置修订、原生执行，以及 Workflow 运行实例和 StepExecution。 |
| `domain-package.schema.json` / `domain-contributions.schema.json` | 领域 ZIP 的文件、处理器及各端绑定清单。公共贡献含查询、输入和显示字段。 |
| `domain-entity-types.schema.json` | 领域包可选的对象类型目录，按确切类型修订携带对象的 JSON Schema。 |
| `host-lifecycle.schema.json` | 初始化与退出的 Host 实例、版本前置条件和生命周期快照。 |
| `workflow.schema.json` | Workflow v6：Stage、四种执行器、显式端口、访问范围、预算与有界完成规则。 |
| `agent-task.schema.json` | `ConfiguredAgentTask`，renderer `agent-task/v9`，历史任务兼容 v6、v7 与 v8；保存实际 Turn、Agent、输入正文、来源与摘要。 |
| `spec.schema.json` / `standard.schema.json` | Spec v3 / Standard v4，动态内容检查项和不可变规范快照。 |
| `project-configuration.schema.json` / `work-configuration.schema.json` | 项目配置 v4 与通用工作采用记录 v1。 |
| `manifest.schema.json` | 真实材料、会话 Snapshot 与 Artifact，不再描述旧业务 Delivery 清单。 |
| `role.schema.json` / `capability.schema.json` / `agent-input.schema.json` / `agent-composition.schema.json` | 自由 Role、能力及 Agent 组合；Role 不推导工作类型或写权限。 |
| `tool.schema.json` / `integration*.schema.json` / `tool-call.schema.json` / `skill-package.schema.json` | 平台工具、HTTP/MCP 接入、授权绑定、实际调用和 Skill 包。 |
| `delegation-acceptance-criteria.schema.json` | 软件开发委托的验收标准：委托方发起委托时写进委托契约，两侧只按它验收（包结构与公开验收用例）。 |
| `acceptance-opinion.schema.json` | 决策点的验收意见：判据与依据、阻断项及责任步骤、留到后续核对的事项和结论。人和受托主管看同一份。 |
| `preflight-receipt.schema.json` | 受理前检查的回执：逐项状态、缺项的补法，以及受理时还无法知道的事项在哪一步检查。 |
| `delegation-acceptance-receipt.schema.json` / `service-acceptance-rules.json` | Host 对受托交付签发的验收回执，以及各条验收规则的登记表。 |
| `domain-service.schema.json` / `service-api.schema.json` | 单个领域服务的契约，以及 `service.*` 与 `/service/*` 的结果、事件和错误形状。`saga.*` 等内部事件只由生产集群的 Control 记录，经 RPC 方法 `service.events` 返回。 |
| `service-transactions.schema.json` | 独立事务端点的请求、命令、结果及错误。仅用于配置了 `transaction_only` 或 `transaction_targets` 的 Control，发布的 OpenAPI 3.1 和 SDK 类型由此投影。 |
| `runtime-deployment.schema.json` | 生产进程的配置文件：Control、Runtime、Adapter、Agent 执行端和迁移命令。`--role preflight --config` 与启动时的检查都使用它，[字段表](../docs/runtime/configuration.md#字段表)由它生成。 |
| `target-protocol.schema.json` | Adapter 与目标系统之间的协议：调用、签名回执、路由、证书与能力。目标开发包据此校验，与 Host 的一致性由 `cluster/saga/contract_tests.rs` 检查。 |
| `source-definition.schema.json` / `source-reference.schema.json` / `template-manifest.schema.json` | 配置源的统一包络、`identity:revision` 引用，以及内置目录和领域包目录的清单。 |
| `delivery-type.schema.json` / `standard-snapshot.schema.json` | 交付类型的结构，以及项目冻结的 Standard 快照。 |
| `domain-model-v1.schema.json` / `domain-capability-discovery.schema.json` | SDK 的领域模型与 Host 能力清单导出格式。 |
| `domain-integration-templates.schema.json` | 领域包声明的 HTTP、OpenAPI 与 MCP 集成模板。 |
| `model.schema.json` | 模型配置源的参数与能力。 |
| `result-layout-cases.json` | 标准服务页面排版结果时的样例，供 Web 实现与浏览器测试核对，不是 Schema。 |
| `permission*.schema.json` / `sandbox.schema.json` | 完整权限 profile、确切绑定、冻结权限闭包及执行后端。 |

Schema 校验数据形状。跨修订引用、作用域、依赖 DAG、Role→Agent 兼容、真实来源、权限落实与人工确认摘要由领域层和执行器核验。通过 Schema 不等于业务内容通过。

Agent 输出统一为 `status`、`summary`、`outputs`。各输出按显式 Delivery 的格式与内容 Schema 接纳；内容评审检查项来自当前 Spec，不固定为四类。可信测试和 Git 回执只能来自真实平台调用，模型 JSON 不能冒充执行证据。

只接受当前合同，不保留 `workflow-action`、`stage-answer`、`execution_recipe`、旧正式 Run 任务及旧 Proposal 业务枚举。普通讨论提案 v2 保存 `delivery_ref`、`title`、`value`、`input_refs`。

验证命令：

```bash
cargo test -p devdesk-adapters --test schema_contracts --locked
cargo test -p devdesk-engineering-adapters --test configured_workflows --locked
```

回归离线编译每个文件和 `$defs`，验证当前资源、Serde 默认值、实际冻结计划和运行实例、权限预设及非法输入。JSON Schema 的字符限制不能替代 Rust 对 UTF-8 字节数的精确限制。

源配置、权限归属及无持久化投影的存储规则见[源配置与执行解析](../docs/design/configuration.md)。

Spec 的 `assertion` 与 `evidence_required`、ContentCheckReport 的 `locations` 为可执行结构和定位证据。原有 schema_version 继续仅作元数据；未知检查原语、无效位置或资源复杂度超限被拒绝。Schema 本身只描述形状，证据源/摘要与机器结果由冻结输入检查器核对。
