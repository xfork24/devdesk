# Agent 运行与通信

Agent 通过受管 Harness 与模型服务交互，Harness 运行在 Docker Sandbox 容器内。Host 持有与每个容器的协议通道，负责派发任务、鉴权工具调用、校验结构化输出、续接会话和提供跨项目经验。Agent 之间的协作（例如经理与执行步骤的 Agent）都经由 Host 保存的状态中转。

本页说明开发 Host。生产运行时不启动 Harness，由部署方的执行端领取 Agent 轮次并交付结果，见[能力绑定](../runtime/capabilities.md)。

## 7 种受管 Harness 与 Docker Sandbox

内置目录提供 7 种受管 Harness，都支持根工作流编排、工作流步骤与独立角色讨论。它们共用一个 Docker 沙箱，默认修订为 `builtin-sandbox-docker:4`：

| Harness | 配置标识与修订 | 受管运行时版本 | 会话协议 | 动态工具传输方式 |
|---|---|---|---|---|
| Codex | `builtin-harness-codex-managed:2` | `0.167.0` | app-server（`thread/start`、`thread/resume`、`turn/start`） | 会话内 `item/tool/call` 请求与回复 |
| DeepSeek Harness (DSH) | `builtin-harness-dsh-multi-provider:3` | `0.2.2-rc.1` | 受管 SDK 会话（`session/prompt`） | 会话内 `devdesk/tool/call` 请求与回复 |
| Pi | `builtin-harness-pi-managed:2` | `1.6.0` | 受管 RPC（固定 `--session-id` + `get_state`、`prompt`） | 受管私有扩展 `extension_ui_request` / `extension_ui_response` |
| OpenCode | `builtin-harness-opencode-managed:2` | `2.4.1` | 受管 ACP v1（`session/new`、`session/load`、`session/prompt`） | 宿主 MCP 桥 `tools/call`（按 worker 与轮次授权） |
| MiniMax Code (mcode) | `builtin-harness-mcode-managed:2` | `0.7.9` | 受管 ACP v1（`session/new`、`session/load`、`session/prompt`） | 宿主 MCP 桥 `tools/call`（按 worker 与轮次授权） |
| ZCode | `builtin-harness-zcode-managed:3` | `3.18.2` | 内置适配将 ACP 转换为原生 `session/create` / `session/resume` / `session/subscribe` / `session/send` | 共用宿主 MCP 桥，原生事件映射回统一观察 |
| Claude Code | `builtin-harness-claude-code-managed:1` | `2.1.358` | 常驻 `stream-json`（`control_request` / `control_response`，`--session-id`、`--resume`） | 会话内 `mcp_message` 请求与回复 |

适配器将选定的 Harness 与 Sandbox 组合为执行配方（Recipe），按需构建或核验共享镜像并执行协议探针。每个会话拥有独立的状态目录、进程通道与执行身份；共享镜像不会随单个会话结束而销毁。容器内不挂载 Docker daemon socket。

## 经理调度与执行通信时序

编排 Agent（经理）派发一个分析步骤并回收结果的过程如下：

```mermaid
sequenceDiagram
    participant M as 经理 Harness
    participant H as Host (Core + Adapters)
    participant DB as SQLite 与产物存储
    participant W as 分析师 Harness (Docker)

    M->>H: workflow.step.dispatch (携带版本与参数)
    H->>DB: 校验依赖/权限/预算，写入执行与 session.open Intent
    H-->>M: 返回派发回执 (非同步完成)
    M->>H: workflow.controller.wait (挂起等待关键事件)
    H->>W: 启动容器、准备权限、发送冻结任务输入
    W-->>H: 返回 completed 与结构化 JSON 封套
    H->>DB: 解析/修复格式、校验 Delivery/Spec、封存 Artifact 与事件
    H->>M: 唤醒经理新回合，投递持久化工作流事件
    M->>H: workflow.outputs.read (按 output_id 分块读取)
    H->>DB: 校验归属与摘要
    H-->>M: 返回内容片段与 next_offset
```

### 编排检视分页与事件等待

- 经理调用 `workflow.inspect` 默认每页返回 4 个步骤，可用 `limit` 指定 1 至 64。回执在 `page.next_arguments` 与 `children_page.next_arguments` 中给出翻页参数。同一轮次重复请求相同页面且状态未变时，只返回原回执引用与翻页参数。返工工作区的完整信息不在页面中，须按执行查询。
- 经理调用 `workflow.controller.wait` 时提供原 `plan_revision_id`、本轮 `delivery_id` 与工作摘要。可省略 `waiting_for` 等待整个根流程事件，也可指定流程实例、步骤名或步骤执行、委托或人工决定。根流程的事件都会唤醒经理，与列出的目标无关。无法识别的目标不影响等待，在回执的 `waiting_for_ignored` 中列出。缺少必填参数或投递编号不符时拒绝，并返回可重试参数。经理唤醒依赖持久化工作流事件，与浏览器是否在线无关。
- 收到 `waiting` 或 `pending_events` 后结束本轮。后者表示已有事件等待下一轮投递，反复调用 `workflow.events.read` 不会推进投递游标。收到 `pending_dispatch` 时先处理已就绪的工作，再登记等待。根取消后，主管已有轮次仍须停止，不能把尚可返工的步骤失败当作停止回执。

## Host 与容器通信协议及每轮 MCP 桥

Host 通过 `docker start --attach --interactive` 与容器建立标准输入输出上的 JSONL 协议通道，容器不开放管理 HTTP 接口：

- JSONL 协议与标准错误分开，单帧不设大小上限。接收队列按 8 MiB 计量，占满时读取端等待消费，不断开连接。恢复会话时保留完整脱敏日志，队列不重复传输旧轮次。
- 受管 Codex 的命令完成通知超过 1 MiB 时，队列中的 `aggregatedOutput` 换成脱敏字节数与文件名，执行状态和退出码照常保留。脱敏协议日志和不可覆盖的命令文件均写入成功后，队列才接收该记录。普通命令事件仍保留正文。落盘失败须核对原执行。这些文件只作工具观察，不能代替平台测试回执。
- 适配器将各 Harness 的异构事件流统一规整为 `ConversationObservation` 交给 `core` 处理。
- 每轮宿主 MCP 桥：OpenCode、mcode 与 ZCode 通过本地 Docker 访问宿主 MCP 桥调用 DevDesk 工具。Host 在派发 Turn 前为该 worker 与当前轮次动态绑定最小权限令牌与冻结工具锁；提前到达的工具请求可触发宿主调度，每次调用都经 `core` 鉴权并留下记录。该轮次结算、超时或取消后，Host 立即撤销授权。

## 结构化输出封套与格式修复

工作流 Agent 的最终答复必须包含唯一的 JSON 对象封套（裸 JSON 或标准 JSON 代码围栏）：

```json
{
  "status": "completed",
  "summary": "完成业务分析并输出规范文档",
  "outputs": {
    "result": "# 交付文档正文..."
  }
}
```

- `outputs` 中每个命名端口的值必须匹配该步骤冻结的 Delivery Schema（结构化交付直接提交 JSON 对象或数组，文本文档提交 JSON 字符串）。
- 格式修复：[`agent_output.rs`](../../crates/core/src/session/agent_output.rs) 只做结果唯一的确定性修复。标点方面限于字符串字面量之外的尾逗号、多余单个右花括号，以及完整 `completed` 封套缺失的一个右花括号。封套前的普通说明文字可以忽略，严格可解析的裸 `completed` 封套容忍已知格式的独立尾注（如并发警告或固定英文存档尾注）。步骤只有一个交付端口时，写在端口旁边的已声明字段会归回交付，纯文本交付旁的附注会忽略。
- 拒绝条件：任意非受控尾随文本、重复键、多个候选封套或截断字段一律拒绝为 `output_invalid`。
- 修复记录：原 Turn 文本原样保留，另外提交格式修复记录与 `execution.output_format_repaired` 事件（含原文摘要及每处编辑从 0 起算的 UTF-8 字节偏移）。解析通过后再校验端口、Delivery/Spec 与输入证据，最终封存 `Artifact` 与 `workflow_output`。

技术重试时，Host 将原失败执行、失败回执及修复动作写入新任务的 `runtime_context.retry_instruction`，同时按需挂载上一轮的只读草稿引用（`runtime_context.retry_drafts`）。

## 角色讨论、会话续接与提案

独立角色讨论复用同一套 `Session` / `Turn` 引擎，但不具备改变工作流状态或签核工程验证的权限：

- 会话续接：正常结束的讨论可原地继续发送；取消、失败或运行绑定（模型、权限等）变更后，须按边界创建后继会话。「继续此会话」继承已保存上下文；「从此轮次继续」以指定 `turn_id` 与 `turn_revision` 划定快照边界，开启独立的新讨论。
- 清理讨论：支持在确认无活跃运行并完成必要核对后删除独立 Session（`session.delete`）或单个已结束轮次（`conversation.delete_turn`）。删除仅将其移出角色讨论视图，后续生成的上下文跳过被删轮次，而原始审计事件与已封存快照仍保留可查。
- 提案（Proposal）：用户可从已完成的普通讨论轮次生成提案，经编辑、拒绝或由 Human 显式采用为项目/全局材料（`Material`）。提案保留源轮次与目标版本，采用后仅作为输入材料，不伪造测试或评审结论。

## Agent 与角色经验子系统

经验（Experience）子系统保存已验证的讨论与执行快照，供 Agent 跨项目只读检索，全量历史不进入提示词：

- 索引：经验按 `agent_instance_id`、`source_project_id` 与 `snapshot_id` 索引。角色/Agent 经验列表将同一轮讨论的输入快照与完成快照折叠为一条展示（优先呈现完成快照），同时支持按 `snapshot_id` 精确读取任意一份原快照。领域界面可传入 `work_name_relation`，使经验列表动态展示关联业务对象的现行名称并支持跳回原实体页。
- 读取：Agent 在运行时用 `agent.experience.list` 检索可见目录与引用，用 `agent.experience.read` 按确切引用读取快照正文。读取跨项目经验不授予修改来源项目的权限，也不能跳过当前会话的权限 Profile。
- 引用：在角色讨论中，用户可分页浏览（每页 10 条）、筛选、展开快照或追溯源会话，并将选中的经验引用固定在讨论上方随消息提交，供后续轮次持续引用。
- 删除与恢复：`experience.delete` 提交删除记录，把快照从当前 Agent 的经验目录与检索结果中移除。来源会话、已封存的快照和其他 Agent 的目录不受影响。`experience.restore` 恢复目录可见性。

### 个人经验与递归自我改进

经验按实际 Agent 实例保存。同一角色的不同实例分别积累事实、尝试、失败、反馈及后续效果。临时会话、调用编号或角色名称不能取代实例身份。读取经验仅提供有来源的参考，不能恢复旧权限、自动采用 Skill 或把过去项目的业务规则当作本项目的决定。

| 改进对象 | 谁提出、怎样验证 | 怎样进入下一轮 |
|---|---|---|
| Agent 的工作方法 | 当事 Agent 按有效 Model、Harness 和项目策略，从个人经验、重复失败或显式人类建议提出 Skill、指导或示例修订。独立验证原失败和未参与生成的案例 | 采用后由后续会话装载精确修订，保留未采用原因与实际使用结果 |
| Workflow 的组织方式 | 团队主管依据交接、返工、等待或漏检证据提出流程修订。用原场景和回归验证岗位、依赖及人审边界 | 项目采用对应 Workflow 和必要的 Standard 修订，新执行按新版本冻结，原执行继续用旧版本 |
| 平台的通用能力 | DevDesk Manager 先排查配置、授权和已有能力组合。可复现的 L0/L1 缺口经独立授权转入工程交付，核对通用性、兼容、权限及回退 | 按实际部署版本复跑原场景，确认收益后反馈给提出者。工程登记或合入本身不足以证明能力已可用 |

每次改进连接来源、候选、基线、独立评价、采用或拒绝、实际使用和反馈。后继证据可触发下一轮，也可以维持原版或回退。改进自身产生的事件不能反复触发改进。每轮重新检查项目授权、额度和评价独立性，不自动扩大权限、降低原验收标准或改写在途决定。

已有实现：[Agent RSI 配置](../../crates/domain/src/configuration/agent_rsi.rs)支持继承、同岗自定义或关闭。项目按策略分别授权观察、触发和采用。人在已启用的项目中可选取经验并显式提交改进建议。跨项目只读参考和正式 Skill 引入分开。后者需获准发布、接收方独立评估和明确采用。普通撤回停止新分发，风险撤销或来源不可核验阻止后续装载。见[Agent RSI 实施范围](../plans/agent-rsi/EXECUTION.md)、[流程改进](../plans/architecture-quality-governance/P5A.md)和[平台改进](../plans/architecture-quality-governance/P5C.md)。生产服务的改进证据由 `--role import-rsi` 离线导入开发数据集，见[日常运维](../runtime/operations.md)。

平台登记事实，DevDesk 管家判断根因。诊断和源码修复提案固定用 Codex + GPT-6.3 Astra High 的管家组合，不继承项目配置，缺登录或额度时等待。诊断能看到本项目其他未结束的问题，可以把同一根因的问题并成一组、记录触发关系、更正先前的误诊。源码项目由平台仓库地址或所属包的声明确定。一组问题一起转交、上线、结束和重开。修复由改进请求的状态机串起多个冻结的工作流：诊断、提案、源码项目自己的研发流程和反馈，不是一个大的工作流定义，因为研发流程要跟随源码项目当时的选择。细节见[发现问题与归类](../crates/devdesk-core/improvement-findings.md)。

`service.trace` 按原项目工作流记录参与者、冻结版本、显式建议摘要及可关联的改进请求。将跨包协作中的经验归还实际参与者，按权限关联业务方反馈和原始证据。业务方的补件、改口径和拒收默认只推进原事项。明确的改进建议或策略允许的失败可触发单独评估。跨包只传批准的结论与引用，不转发个人经验目录、业务原件或隐藏验收数据。

同一 Agent 为甲和乙工作时，须按当前业务归属隔离会话、经验目录和检索结果。可迁移方法先经来源授权和脱敏核验，接收方只能取得获准的派生版本。独立评价样本、反馈与回退同样受约束。参见[个人经验与 RSI 的组织边界](organization-boundaries.md#agent-个人经验与-rsi)。

停止会话时，适配器必须返回 worker 已停止的证明；清理时须确认容器已移除。Host 重启后先核对残留容器与未决操作，再恢复调度。

延伸阅读：[Harness 与协议实现](../crates/devdesk-adapters/harness-and-protocols.md) · [会话资源与权限](../crates/devdesk-core/session-resources-and-permissions.md) · [接入与模型矩阵](reference/integrations.md)。
