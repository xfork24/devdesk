# 领域包复用 L0 / L1 平台能力开发标准

本文规定开发业务领域包（L2）和自带前端（L3）时，如何复用平台的 L0 核心能力与 L1 扩展，以及服务要在集群运行时运行必须满足的条件。人工开发者、领域接入包、软件开发包和受托开发的外部领域包都按本文执行。

先用 `devdesk-host capabilities --print` 或 `--describe` 核对目标 Host 已有的能力。能用配置、Skill、工作流、平台工具和扩展解决的，直接复用。确属通用能力缺口时，在蓝图中标为 `platform` 上报平台，不在单个领域包里复制一份。

## 1. 分层职责

| 层级 | 平台已提供 | 领域包负责 |
|---|---|---|
| L0 平台核心 | 权威状态机、会话、权限、冻结历史、工作流调度、服务注册与委托、个人经验与 RSI。平台工具：材料处理 `material.process`、`materials.capture`，业务对象 `entities.create`、`entities.patch`，规范预检 `spec.lint` 等 | 只声明与组合。流程用 `workflow` 和 `standard` 表达，业务能力用 `services` 和 `businesses` 注册 |
| L1 宿主扩展 | `core.workspace/1`（通用工作区）、`engineering.git/1`、`engineering.tests/1`、`ocr.local/1`、`ocr.lighton/1`，以及签名的外部扩展 | 按需在 `requires.extensions` 声明。不重新实现文件解析、Git、测试运行器或工作区管理 |
| L2 领域包 | — | 业务对象（`entity-types/`）、配置目录（`catalog/`）、处理器与服务契约（`domain.json`） |
| L3 交互层 | `@devdesk/web-sdk`、`@devdesk/web-kit`、服务客户端 | 自带工作台页面，或由外部平台经服务接口接入。无界面服务声明 `workbench: false` |

L0 工具清单见[通用内核目录](../kernel/core-catalog.md)，L1 工具清单见 [Agent 工具](../kernel/agent-tools.md)。

## 2. 复用规则

### 2.1 岗位方法写成版本化 Skill

- 职责写入 `role`，方法、输出约定和自检流程写入 `skill`。
- 工作流的每个 `agent` 步骤声明 `required_skill_refs`，并与 `capability.skills` 一致。
- `task_instructions` 只写当前步骤的输入输出、范围与衔接条件。这样 RSI 可以单独修订 Skill。

### 2.2 产物用 Delivery 与 Spec 管理

- 步骤的每个输入输出端口绑定版本化 `delivery_type`，带 `content_schema` 与 `spec_refs`。`agent` 步骤声明步骤级 `spec_refs`。
- 文件只保存一次，跨步骤和跨包按引用传递，不在步骤消息、审批快照或接收项目中复制正文。
- 机器可判定的规则写进 `content_schema`、`spec` 与 `operation_evidence`，不能只写在提示词里。

### 2.3 推理用 Agent，确定性操作用工具与处理器

- 需求分析、设计、开发、复核和验收判断使用 `executor.type = "agent"`，绑定 `role_ref`、`harness_permission_ref` 与 `sandbox_permission_ref`。
- 文件解析、对象写入、规范预检、Git、测试和包构建使用平台工具或 L1 扩展工具。业务计算写成无外部依赖的确定性处理器。

### 2.4 通过服务注册暴露能力

- 对外或跨包能力在 `domain.json` 的 `services` 与 `businesses` 中声明输入输出 Schema、交付模式、文件规则与处理器。
- 跨包协作经 `workflow.service` 或 `workflow.delegation.*` 调用已授权服务，不依赖对方的内部状态。

### 2.5 最小权限与客户隔离

- 不用的 `requires.rpc`、`requires.extensions` 和处理器权限不声明。只读步骤使用只读权限预设。
- 客户领域包的业务数据、文件、经验、RSI 上下文与成本归属要与运营团队分开。提示词、公开错误码和跨客户产物中不能出现原始文件、内部编号或留验答案。

### 2.6 契约不依赖位置

服务的输入输出、文件引用、回调与取消只使用逻辑服务标识、版本号、文件引用与内容摘要，不使用本机绝对路径、进程内对象或共享目录。

### 2.7 前端复用 Web SDK 与 Web Kit

自带页面通过 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 接入，遵守 `scripts/check/check-web-boundaries.mjs` 与 `sdk/domain/eslint.mjs` 的导入边界。

## 3. 能在集群运行时运行的服务

[集群运行时](../runtime/README.md)只执行满足以下条件的服务。开发 Host 能运行不代表集群能运行，发布前用预检核对。

### 3.1 包与契约

- 目标服务是公开服务并声明 `handler`，包的 `requires.extensions` 为空。需要 Git、工程测试或工作区扩展的功能放到另一个只在开发 Host 运行的包。
- 契约中声明 `resources.execution_v1`，列出服务用到的全部能力。未列出的效果在执行时以 `capability_denied`（`reason: undeclared_effect`）拒绝。部署方可以用 `require_execution_v1` 拒绝没有声明的包。字段和格式见 [Kernel SDK](../sdk/kernel-sdk.md)。
- 声明后，每个私有依赖服务也必须有自己的声明，`interactions` 的每一项必须列出允许的 `actions`。
- 声明后，处理器的 `operations` 只能指向 `workflow.step.dispatch`、`domain.entity.put`（效果 `state_put`）和 `query.domain.entity`（效果 `state_get`）。
- approver 会签必须声明 `max_quorum`（1 到 25），处理器返回的人数与它相同。
- 输出须符合 `output_schema`。集群不支持 `answer` 效果和 `publish_key`。

开发 Host 安装或调用带该声明的包时，需要用 `DEVDESK_EXECUTION_PROFILE` 指向授权文件。

### 3.2 状态

- 处理器不保留进程内状态。Worker 容器会被复用和回收，同一请求的下一步可能在另一台机器执行。
- 单次请求的状态写在处理器返回的 `state` 中。跨请求的状态用 `state_get` 与 `state_put` 写入业务实体，写入时带 `expected_revision`。
- 声明了 `execution_v1` 的服务，`state` 和回执不能包含临时目录路径、`file://` 地址，以及名为 `token`、`secret`、`password`、`pid`、`tmpdir` 等的字段，否则以 `incompatible_checkpoint` 拒绝。

### 3.3 外部副作用

- 扣款、库存、发货等操作只能通过契约的 `transactions` 声明。处理器只给出业务事实，地址和凭据来自部署配置。
- 集群要求每个操作声明 `business_key`。`mode` 不是 `irreversible` 时还要声明 `compensation`。
- 使用 Saga 时，同一服务的全部操作都要带 `saga`。
- 开发 Host 没有生产出口，外部操作停在 `blocked`，原因为 `transaction_authorization_required`。

字段含义见[业务事务](../runtime/transactions.md)。

### 3.4 材料、Agent 与嵌套调用

- 材料操作只有 `recognize` 和 `sheet_write`。识别要求写在契约的 `recognition` 中，`contract` 为 `ocr/1`。声明了 `provider_requirements.ocr` 时，两处内容必须相同。
- Agent 步骤用 `workflow.step.dispatch`，操作的 `kind` 为 `command`，写明 `input_schema`，并在 `fixed` 中固定 `role` 与 `spec`。`spec` 指向契约 `resources` 中的对象。
- 同包依赖须标为 `internal: true`，最多 8 层，不能成环。子服务只能使用 `interaction`、`complete`、`fail`、`continue`、`wait`、`call`、`observe`、`forward`、`adopt`、`cancel_call` 效果，不能发布文件或调用 `answer`。
- 跨包依赖只允许由公开服务直接发起一层，并列入 `external_services`。

提供方配置见[能力绑定](../runtime/capabilities.md)。

### 3.5 预检

```sh
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" preflight service.zip --host ./devdesk-host --target target.json --inventory
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" preflight service.zip --host ./devdesk-host --target target.json
```

第一条列出包需要的能力，第二条按目标部署核对授权。预检与 Control、Runtime 使用同一套校验代码，见[发布与升级](../runtime/releases.md)。

## 4. 受托研发的传递要求

> 本节面向平台内置的「领域接入」与「软件开发」受托协作团队；独立编写领域包的开发者可跳过。

领域接入包通过 `sdk.domain-package.v2` 委托软件开发包时，双方按以下方式传递复用边界：

1. 接入侧在 `blueprint`（D01–D12）中用 `method` 区分复用项（`reference`、`configuration`、`skill`、`workflow`）、领域增量（`domain`）与平台缺口（`platform`），发单时在 `scope` 与 `constraints` 中写明。
2. Host 向受托 Feature 的 `implementation_context` 注入 `platform` 能力摘要与脱敏后的 `blueprint_scope`（`reused`、`domain`、`platform_gaps`）。实现见 [`contract.rs`](../../crates/host/src/domains/handoff/contract.rs)。
3. 研发侧：
   - PRD 写明哪些能力复用、哪些由 L2 新建，发现平台缺口时回传确认。
   - 设计优先组合 L0 概念、扩展工具和 SDK 的声明式契约，按最小权限声明。
   - 只为 `blueprint_scope.domain` 的增量与声明式接入拆 Task。

## 5. 上线前自查

- [ ] 已核对目标 Host 的 `capabilities --describe`，没有重复实现已有能力。
- [ ] 每个 `agent` 步骤绑定了 `role_ref`、`required_skill_refs`、`spec_refs` 和两层权限，`task_instructions` 保持精简。
- [ ] 可验收输出使用版本化 `delivery_type` 与 `spec_refs`，文件按引用传递。
- [ ] `requires.rpc`、`requires.extensions` 与 `runtime.handlers` 没有多余声明。
- [ ] 对外能力通过 `services` 与 `businesses` 注册，与运营方的数据、经验及成本分开。
- [ ] `devdesk-domain check` 通过。
- [ ] 要部署到集群的服务声明了 `resources.execution_v1`，并用目标部署的配置通过 `devdesk-domain preflight`。
- [ ] 处理器没有进程内状态，外部副作用都在 `transactions` 中声明。

本仓库内的包另须通过 `./scripts/check/check-defaults.sh`、`node scripts/check/check-web-boundaries.mjs` 与 `./scripts/check/check-architecture.sh`。
