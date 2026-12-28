# 数据格式与契约

数据分三层校验：JSON Schema 约束静态形状，`devdesk-domain` 校验结构关系与规则闭包，`devdesk-core` 结合调用者身份、版本与运行时状态判定执行资格。通过 Schema 校验不代表具备执行授权。

## JSON Schema 地图

[`schemas/`](../../../schemas/README.md) 有 45 个 `.schema.json` 契约文件，另有两份 JSON 数据：服务验收规则登记表 [`service-acceptance-rules.json`](../../../schemas/service-acceptance-rules.json) 和结果主表选取用例 [`result-layout-cases.json`](../../../schemas/result-layout-cases.json)。

| 类别 | Schema 文件 | 运行时补充校验 |
|---|---|---|
| 配置源与清单（4） | [`source-definition`](../../../schemas/source-definition.schema.json)、[`source-reference`](../../../schemas/source-reference.schema.json)、[`manifest`](../../../schemas/manifest.schema.json)、[`template-manifest`](../../../schemas/template-manifest.schema.json) | 15 类源允许的根引用类型、依赖闭包闭合、修订身份唯一 |
| Agent、角色与模型（5） | [`role`](../../../schemas/role.schema.json)、[`capability`](../../../schemas/capability.schema.json)、[`agent-composition`](../../../schemas/agent-composition.schema.json)、[`model`](../../../schemas/model.schema.json)、[`sandbox`](../../../schemas/sandbox.schema.json) | Role/Capability 搭配、驱动真实编排能力、模型服务商唯一路由与容量 |
| 工作流、编排与任务输入（4） | [`workflow`](../../../schemas/workflow.schema.json)、[`orchestration`](../../../schemas/orchestration.schema.json)、[`agent-task`](../../../schemas/agent-task.schema.json)、[`agent-input`](../../../schemas/agent-input.schema.json) | DAG 无环、端口类型兼容、执行器与预算合法、会话/Turn/步骤身份与材料来源 |
| 交付、规范与项目配置（6） | [`delivery-type`](../../../schemas/delivery-type.schema.json)、[`spec`](../../../schemas/spec.schema.json)、[`standard`](../../../schemas/standard.schema.json)、[`standard-snapshot`](../../../schemas/standard-snapshot.schema.json)、[`project-configuration`](../../../schemas/project-configuration.schema.json)、[`work-configuration`](../../../schemas/work-configuration.schema.json) | 实际生产者来源、冻结输入证据、标准快照绑定范围与工作配置适用性 |
| 权限体系（4） | [`permission`](../../../schemas/permission.schema.json)、[`permission-profile`](../../../schemas/permission-profile.schema.json)、[`permission-binding`](../../../schemas/permission-binding.schema.json)、[`permission-backend`](../../../schemas/permission-backend.schema.json) | 8 个后端实际可落地性（Fail-Closed）、目标层匹配与受保护路径 |
| 工具、外部接入与技能（5） | [`tool`](../../../schemas/tool.schema.json)、[`tool-call`](../../../schemas/tool-call.schema.json)、[`integration`](../../../schemas/integration.schema.json)、[`integration-binding`](../../../schemas/integration-binding.schema.json)、[`skill-package`](../../../schemas/skill-package.schema.json) | 目录发现一致性、凭据绑定归属、出站白名单与冻结工具锁 |
| 领域包扩展（7） | [`domain-package`](../../../schemas/domain-package.schema.json)、[`domain-entity-types`](../../../schemas/domain-entity-types.schema.json)、[`domain-contributions`](../../../schemas/domain-contributions.schema.json)、[`domain-integration-templates`](../../../schemas/domain-integration-templates.schema.json)、[`domain-service`](../../../schemas/domain-service.schema.json)、[`domain-model-v1`](../../../schemas/domain-model-v1.schema.json)、[`domain-capability-discovery`](../../../schemas/domain-capability-discovery.schema.json) | 清单格式 2 / 协议 3 协商、实体关系基数、集成模板与前端 SDK/Kit 兼容 |
| 服务验收与受理（4） | [`acceptance-opinion`](../../../schemas/acceptance-opinion.schema.json)、[`delegation-acceptance-criteria`](../../../schemas/delegation-acceptance-criteria.schema.json)、[`delegation-acceptance-receipt`](../../../schemas/delegation-acceptance-receipt.schema.json)、[`preflight-receipt`](../../../schemas/preflight-receipt.schema.json) | 意见绑定被决定的确切输出，回执由 Host 签发，受理前检查未通过时不启动 |
| Host 协议与生命周期（3） | [`rpc`](../../../schemas/rpc.schema.json)、[`service-api`](../../../schemas/service-api.schema.json)、[`host-lifecycle`](../../../schemas/host-lifecycle.schema.json) | 会话认证、显式 `project_id`/`domain_epoch`、CAS 版本与 `command_id` 幂等 |
| 集群部署与事务（3） | [`runtime-deployment`](../../../schemas/runtime-deployment.schema.json)、[`target-protocol`](../../../schemas/target-protocol.schema.json)、[`service-transactions`](../../../schemas/service-transactions.schema.json) | 生产部署配置跨字段规则、目标适配器能力证书与签名协议，以及角色、租约、审批摘要与尝试次数校验 |

`service-api` 描述领域服务的结果、事件和错误，开发 Host 与 Control 共用。其中 `pending_transactions` 和 `saga_next` 只由声明了外部操作的服务产生。对外事件流只使用公开的事件类型，集群时间线的内部类型见[领域服务 API](domain-service-api.md#结果事件和错误的机器契约)。`service-transactions` 只用于 Control 的 [`/transactions` 接口](rpc.md#事务命令)，OpenAPI 文档和 SDK 类型都由它生成。

服务契约（`domain-service` 与 `domain-package` 的服务项）中的 `transactions` 声明外部业务操作，`recognition` 声明识别要求，`resources.execution_v1` 声明执行时需要的能力。字段说明见[领域服务规范](domain-service-spec.md)和[业务事务](../../runtime/transactions.md)。

## 配置源根引用规则

所有配置源定义文件遵循统一的包络规范：

- 根级元数据与根引用：文件根部声明源类型、`identity`、`revision`、名称、作用域以及该类型允许的精确根引用（例如 Agent 的 Role 与 Capability 引用直接位于根部）；业务内容存放在 `data` 中。
- 精确修订引用：引用一律写作 `identity:revision`（如 `builtin-sandbox-docker:4`）。不得将显示名称、磁盘文件名或“目录里最新的文件”当作有效引用；实际发布集合以对应目录的 `manifest.json` 为唯一真源。

## 输出封套与内容检查规则

工作流步骤的产出必须经过多层验证才能成为正式 `WorkflowOutput` 与 `Artifact`：

1. 封套解析：Agent 最终回复须提供唯一 JSON 对象封套（`status` / `summary` / `outputs`），只接受受限的标点修复并记录每处位置（详见[Agent 运行与通信](../agent-runtime.md#结构化输出封套与格式修复)）。
2. 端口与 Delivery 校验：核对所有必填端口齐全、无未声明多余端口、满足体积预算，且每个端口值符合冻结的 `Delivery` Schema 与允许的生产者类型。
3. Spec 与评审依据校验：开启内容检查或评审步骤时，仅返回 `passed: true` 无法通过校验；输出必须附带指向真实输入产物与要求条款的结构化检查依据。工程测试回执、模型评审意见与 Human 签署决定始终分表独立保存，互不替代。

## 五类独立版本轴

五类版本号用途不同，不能互相替代兼容性检查：

| 版本轴 | 作用对象 | 用途与演进规则 |
|---|---|---|
| 配置源 `revision` | 15 类配置源（`identity:revision`） | 编辑产生新修订，执行冻结所用修订，历史修订保持可读 |
| 内容 `schema_version` | 工作流定义、配置载荷等结构体 | 标识单个 JSON 文档的内部结构演进版本 |
| SQLite `user_version` 与 `dataset_layout` | 开发 Host 的全局库（25）、项目库（66）与 4 种项目布局 | 控制数据库物理表结构与离线升级边界 |
| Host 生命周期 `revision` / 运行态对象 `revision` | Host 实例生命周期、实体、`control_version`、`step_revision` | 控制单次进程生命周期与短事务乐观并发（OCC/CAS） |
| 领域 `format` / `domain_protocol` / `epoch` | 领域包清单（格式 `2` / 协议 `3`）与各领域的活动代次 | 协商 Host 与领域包的运行契约，以及隔离客户端活动领域切换 |

集群运行时另有自己的版本：检查点语义 `devdesk.service/1`、节点协议与存储协议，见[发布与升级](../../runtime/releases.md)。

配置加载与编译实现见[配置与目录手册](../../crates/devdesk-core/configuration-and-catalog.md)。
