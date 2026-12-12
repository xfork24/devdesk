# 工作流执行模型

工作流将业务流程定义为一个带显式数据端口、预算边界、门禁规则与完成条件的有向无环图（DAG）。**驱动（Driver）**负责选择下一步动作，**内核（core）**负责校验依赖、版本、权限、额度与输出证据。无论推进者是用户、规则引擎还是编排 Agent，都经过同一套准入与接纳逻辑。

## 四种步骤执行器与四种驱动

### 步骤执行器（`StepExecutor`）

每个 `StepDefinition` 指定唯一执行器类型：

| 执行器 | 语义与输入输出 | 典型用途 |
|---|---|---|
| `agent` | 按绑定角色与 Capability 启动或续用受管 Agent 会话，接收冻结输入与端口引用，提交结构化 JSON 封套 | 需求分析、方案设计、代码实现、代码评审、单据核验 |
| `tool` | 调用注册的内核平台工具、工程扩展工具或领域工具（`implementation: "domain"`），按参数绑定输入并映射输出端口 | 封存材料、创建领域实体、运行独立测试、创建检查点、发布与合入 PR |
| `workflow` | 嵌套调用子工作流；支持 `foreach` 集合扇出与 `work_binding` 归属绑定（最大嵌套深度 8，单实例上限 1000 步） | Feature 按任务列表扇出执行多个 Task 子工作流 |
| `control` | 控制与人工门禁节点，不启动外部 Agent 或工具，用于显式汇聚或人工确认 | 阶段性人工签核、业务门禁放行 |

### 工作流驱动（Driver）

| 驱动 | 推进机制 | 共同约束 |
|---|---|---|
| `manual` | 用户在工作台手动触发派发、输入、重试、返工与接纳 | 全部依赖、版本、权限、输出 Schema 与完成规则 |
| `rust` | 内核规则调度器自动推进就绪步骤；若冻结计划绑定了 `orchestrator_role_ref` 与编排 Agent，遇到可恢复异常时自动移交该 Agent 接手，解决后或手动切回时可恢复规则调度 | 同上；绝不能伪造 Human 决定 |
| `agent` | 编排 Agent（经理/团队主管）通过平台控制工具检视状态、派发步骤或分段委托（`workflow.segment.dispatch`）、处理故障并发起人工决定请求 | 同上，且额外受会话身份、工具授权锁与编排预算约束；不能以口头声称替代规则校验或代签 Human 决定 |
| `agent_auto` | Agent 根据本次目标生成依赖图，内核接纳后由同一主管安排执行 | 原有约束、唯一运行身份、规划授权和不可省略的交付义务 |

### 全自动启动

`workflow.start` 在工作归属上登记目标、材料摘要、配置与角色选择，返回 `workflow_planning` 回执。此时 `id` 是保留的根 ID。使用 `query.orchestration` 的 `owner_id` 或主管 ID 查询进度。重放原命令始终返回原回执。规划中可用 `orchestration.input` 补充说明，用 `orchestration.takeover` 暂停，携带 `cancel_planning: true` 则关闭本次规划租约。拒绝重复根、过期提案和冒用其他会话的提交。

主管读取 `planning` 后按原 `expected_revision`、`workflow_ref` 和 `role_agent_bindings` 调用 `workflow.start`，仅在 `inputs.plan` 提交理由与节点。已有入口流程时，必须逐一列出既有节点，保留依赖与条件，允许补充顺序约束和 Agent 的任务说明。无入口流程时，由已授权角色生成 1 到 8 个文档节点，每条依赖都提供上游文档，`result` 指定覆盖全部节点的最终交付。两条路径均在运行范围编译，提案不能自选工具、权限或跳过审核。

首次业务派发依赖接纳事务成功。该事务将冻结计划、绑定、工作配置、主管租约、执行证据和驱动写入同一根。项目默认值保持原样。进入运行后，`query.orchestration` 可读首版规划的来源与摘要。不能把已建好的普通流程直接改标为 `agent_auto`。

## 步骤状态机与完成校验

模型停止生成、格式校验通过、步骤被接纳、人工批准与工作流完成是五个严格分离的阶段。`Agent` 返回 `completed` 后，内核校验端口完整性、Delivery/Spec 约束、输入摘要与 `operation_evidence` 门禁，再决定流转方向：

```mermaid
flowchart TD
    D["步骤派发 (running)"] --> R["收到执行结果"]
    R --> V{"内核校验状态与输出"}
    V -->|"needs_input"| NI["needs_input (等待补充输入)"]
    NI -->|"补充业务输入或转交材料"| D
    V -->|"self_repair"| SR["self_repair (校验修复动作与额度)"]
    SR -->|"原会话下一轮真实执行"| R
    SR -->|"重复动作或额度耗尽"| NM
    V -->|"needs_manager"| NM["needs_manager (经理核对证据与恢复)"]
    NM -->|"补充技术指导 / 重试 / 返工 / 升级人工"| D
    V -->|"blocked / output_invalid / 运行失败"| F["failed (保留原始失败记录)"]
    V -->|"有效 completed"| H{"ConfirmationPolicy == Human?"}
    H -->|"是"| WC["waiting_confirmation (等待人工确认)"]
    H -->|"否"| AA["awaiting_acceptance (等待接纳)"]
    WC -->|"人工签署通过且满足接纳条件"| DONE["accepted / completed"]
    WC -->|"人工退回"| NM
    AA -->|"满足接纳条件"| DONE
```

整个工作流实例的结束由配置的 **`CompletionRule`** 求值决定（组合 `all` / `any` / `not` 与可信执行事实、独立评审、测试回执、人工批准及 `operation_evidence.$completion` 校验器），绝不等同于“所有步骤的最后一条消息已结束”。

## 预算与显式时间上限

每个步骤在 `ExecutionBudget` 中声明独立的执行边界，避免无限循环或失控重试：

| 预算项 | 默认值 | 允许范围 | 语义 |
|---|---|---|---|
| `max_turns` | `8` | `1..=100` | 单次逻辑步骤的会话轮次上限 |
| `timeout_seconds` | `300` | `1..=86400` | 传统有效执行时限（秒）；校验拒绝后等待经理提交补正的停工区间不计入有效执行耗时 |
| `retry_limit` | `5` | `0..=10` | 首次实际执行之外，实际开始的修复轮次（`self_repair`）、技术补正与替代重试的总次数上限；排队、纯业务澄清、更换 Agent 或 Host 重启均沿用同一逻辑步骤的计数 |
| `time_limits`（v1 可选） | 无 | `version: 1`，`wall_seconds: 1..=2_592_000`，`human_wait_seconds: 1..=wall_seconds` | 显式墙钟与人类等待上限 |

### 显式 `time_limits` v1（有效执行时限 vs 墙钟期限）

配置 `time_limits` 后，内核为步骤维护 `ExecutionTimeBudget` 与单调时钟锚点 `ExecutionClockAnchor`：

- **总墙钟期限（`wall_seconds`）**：自首个执行（`origin_execution_id`）启动时刻起算，**人工等待与技术重试均不重置**；超时返回 `execution_wall_timeout`。
- **单次人类等待期限（`human_wait_seconds`）**：约束进入 `needs_input` 或 `waiting_confirmation` 后的单段等待时长；超时返回 `human_wait_timeout`。
- **时钟一致性保护**：同一进程周期内使用单调时钟推进；跨 Host 重启若检测到系统墙钟早于已持久化锚点，返回 `execution_clock_uncertain` 要求先核对原执行，防止时钟回拨破坏期限判定。

## 重试草稿、返工与计划变更

继续执行区分三种不可混用的机制：

| 机制 | 触发场景 | 语义与保留内容 |
|---|---|---|
| **技术重试（`retry`）与重试草稿** | 同一任务条件下的可恢复故障或输出校验失败 | 沿用原冻结输入与配置，消耗一次 `retry_limit`。创建新重试执行时，内核可将同一流程实例、同一步骤直接上一执行中声明了相同 Delivery 的输出草稿冻结为只读材料（通过 `runtime_context.retry_drafts` 提供文件名、材料 ID 与分块读取参数）。草稿不进入正式交付或评审证据，新输出仍须完整通过校验与审批 |
| **业务返工（`rework`）** | 评审拒绝、独立测试断言失败或需回退至上游责任步骤重新处理 | 受冻结的 `rework_policies` 授权与额度约束；保留原拒绝记录、旧测试报告与检查点，按依赖图精准重置最小影响范围。通过 `workflow.rework.preview` 预演范围后以 `workflow.step.rework` 执行 |
| **运行计划变更（Plan Change）** | 流程运行中需增删步骤、调整依赖或修改后续配置 | 严格三阶段：**Preview**（计算影响与 `preview_hash`）→ **Quiesce**（停止受影响在途执行并撤销写权）→ **Apply**（校验 `plan_revision_id`、`control_version` 与 `preview_hash` 后原子切换计划）。旧计划、已停止记录与迟到回执均保留在历史中 |

用 `set_bindings` 更换当前流程直接 Agent 步骤的角色绑定时，预演只重置该角色的步骤及其依赖者，并保留其他步骤的原执行与回执。预演同时检查编排角色、子流程和共享冻结资源，无法确认影响仅限本流程时按全计划计算。新绑定仍须通过角色归属、权限和配置校验。

## 异常恢复与人工升级

内核对故障处理坚持“先核对证据、先由授权自动化在额度内收敛、不可收敛或涉及业务决断再升级人工”的原则：

| 异常情形 | 编排 Agent / 内核先处理 | 升级至人工的条件 |
|---|---|---|
| **启动、派发或工具环境失败** | 读取原始错误、检查点与历史尝试；拒绝在相同冻结输入上重复启动已执行过的相同修复动作；在 `retry_limit` 内发起 `self_repair`、技术补正或重构重试 | 需人类完成外部登录/环境修复，或 `retry_limit` 耗尽 |
| **超时、失联或结果未知** | 先通过 `workflow.execution.reconcile` 核对最深层原执行、worker 停止证明与外部回执；若冻结权限证明仅只读且未提交结果，可标为未应用后重试 | 核对后仍缺少足以判定外部副作用的证据 |
| **Agent 请求 `needs_input`** | 经理核对冻结输入与已有材料；若是已有平台材料（`platform_material`），直接转交精确引用；若属技术问题，在原会话补充技术指导（计入重试） | 确属 `business_decision`（范围/验收/权限变更）或 `human_fact`（仅人类掌握的外部事实），通过绑定原步骤的正式输入请求收集 |
| **输出格式或校验失败** | 若留有同轮次工作区检查点，经理可在原会话补充技术修正（消耗一次重试），补正后仍须通过原 Delivery/Spec 与门禁校验 | 额度耗尽或无法满足冻结交付契约 |
| **评审退回或独立测试失败** | 经理读取原始评审意见（长意见可分块读取）或测试报告，按 `rework_policies` 选择责任步骤返工并重新验证 | 返工额度耗尽后按冻结策略转人工例外处置 |
| **子流程失败或取消** | 由根编排 Agent 接手最深处失败执行；恢复完成后原分段委托可继续核对与接纳父步骤 | 遵循子步骤恢复边界，保留原有人工确认门禁 |
| **编排 Agent 自身超时** | 平台先停止旧轮次并确认旧 worker 已撤销，确认归属未变后以相同角色和权限自动接续一次，由后继经理核对待办与外部副作用 | 接续仍失败或需人工介入时升级，且同一次失败仅生成一条升级通知 |

产物在工作流步骤、材料目录、上下文与审批卡片中统一以冻结的 Delivery 名称与原始生成执行标识展示，避免在多轮返工中混淆历史版本与现行交付。

实现入口：[工作流执行代码手册](../crates/devdesk-core/workflow-execution.md) · [工作流变更与恢复](../crates/devdesk-core/workflow-changes.md)。
