# Agent 工具与 Host 调度原语

工具定义和处理器的位置、注册方式、Agent 如何看到工具和一次调用的执行过程，见 [L0/L1 Agent 工具](../../kernel/agent-tools.md)。

本页列出两类能力：Agent 在授权范围内可调用的工具，以及 Host 内部使用的 Rust 端口和 Docker 原语。前者需要工具定义、Capability 采纳与每轮会话授权，后者不向模型暴露。两者都属于开发 Host。集群不运行这些工具，它的 Agent 轮次、工具模板和材料能力见[能力绑定](../../runtime/capabilities.md)。

## 发布目录与授权层次

- 内核目录（[`kernel/core/manifest.json`](../../../kernel/core/manifest.json)）：发布 95 个 `builtin-` 工具定义，其中 88 个由内核平台处理器执行，7 个声明 7 种受管 Harness 的原生能力（`harness.native`）。同一工具的新旧修订分别计数。`spec.lint`、`material.process` 与 `workflow.inspect` 的新旧修订并存，内置领域包使用新修订。
- 工程扩展目录（[`kernel/engineering/manifest.json`](../../../kernel/engineering/manifest.json)）：发布 1 个带 Rust 的沙箱和 13 个 `engineering-` 工具定义（其中 `git.candidate`、`git.advance`、`git.publish` 为 `internal`，不进入领域包），仅向在 `requires.extensions` 中声明 `engineering.git/1` 或 `engineering.tests/1` 的领域项目开放。
- 通用工作区扩展：内置 `core.workspace/1` 另提供文件工作区的准备、写入、快照和导出，四个工具定义在 [`kernel/core-workspace/tools`](../../../kernel/core-workspace/tools)，处理器见 [`core_workspace.rs`](../../../crates/adapters/src/extensions/core_workspace.rs)。
- 已注册平台处理器：默认 Host 的处理器来自 L0、L1 通用工作区、工程 Git 和工程测试，一个处理器可以绑定多个工具定义，例如材料检查与处理共用 `material.process`。Git 组的 `git.candidate`、`git.advance`、`git.publish` 是内部处理器。注册情况可由 `capabilities --print` 核对，实际工具调用仍按项目、Capability 与冻结授权检查。
- 领域工具：由领域包发布（`implementation: "domain"`），名称位于包命名空间下，`handler` 指向包内注册的处理器，参数由处理器输入 Schema 定义（示例：[`software-development.detect-test-entry-v3.json`](../../../plugins/software-development/catalog/tools/software-development.detect-test-entry-v3.json)）。

平台与领域工具给模型的调用名为 `devdesk_` 前缀加点号转下划线后的 `qualified_name`（本文以 `qualified_name` 展示）。下表“Schema 必需字段”仅列出 JSON Schema 的 `required`，运行时还会强制核对项目作用域、会话/轮次身份、版本前置条件与权限锁。

## 1. 内核平台工具（88 个）

### 全局能力目录与操作（5 个）

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `capability.search` | [查询](../../../kernel/core/tools/builtin-devdesk-tool-assistant-search-v1.json) | 无 |
| `capability.describe` | [详情](../../../kernel/core/tools/builtin-devdesk-tool-assistant-describe-v1.json) | `reference` |
| `capability.prepare` | [准备](../../../kernel/core/tools/builtin-devdesk-tool-assistant-prepare-v1.json) | `reference`、`input` |
| `capability.execute` | [执行](../../../kernel/core/tools/builtin-devdesk-tool-assistant-execute-v1.json) | `operation_id` |
| `capability.result` | [回执](../../../kernel/core/tools/builtin-devdesk-tool-assistant-result-v1.json) | 无，省略操作号时查询近期操作 |

### Agent 讨论与经验（3 个）

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `agent.message` | [Agent Message](../../../kernel/core/tools/builtin-tool-agent-message-v1.json) | `{}` 读通信记录，发送时 `message` 需要 `message_id`、`kind`、`text`，答复另附原回执 ID `reply_to` |
| `agent.experience.list` | [List Agent Experience](../../../kernel/core/tools/builtin-tool-agent-experience-list-v1.json) | 无 |
| `agent.experience.read` | [Read Agent Experience](../../../kernel/core/tools/builtin-tool-agent-experience-read-v1.json) | `snapshot_id`、`source_project_id` |

在同一项目中为两个不同 Agent 实例各开一个普通项目讨论。两个 Capability 仅配上述平台工具，分别选择只读 Sandbox 和只读、禁网的 Harness。具有 `conversation.send` 权限的操作员通过 `agent.channel.configure` 指定发起会话、对端会话、过期时间和额度，初始版本为 0。每个会话只能加入一组，重新授权需新会话。授权人可按最新修订撤销。仅具项目操作员授权而无讨论发送权限时，创建请求会在占用两个会话之前被拒绝。双方凭原消息工具读写，授权人和项目审计员通过 `query.agent_messages` 核查。通信会话的控制权保留给原授权人。后继讨论不会继承私有快照，通信内容也不会自动进入共享经验。

问题和委托各触发一次答复机会，接单再触发一次独立的只读工作准入。建议、答复、拒绝、进度、结果、取消不会自动派发。接单回执、工作轮次和结果分别可查。工作结果仅表明接单者报告完成，不会改变正式工作流。材料仅可引用本会话已完成、尚未删除轮次的摘要。发送身份来自原生调用，拒绝伪造来源、自动转委托和未结束任务上的循环委托。

授权最长 24 小时，消息条数、全部消息 JSON 的总字节数和自动轮次由 `budget` 的 `max_messages`、`max_bytes`、`max_turns` 限定。额度用尽时仍可发送不带材料的取消。可选 `spend` 覆盖双方会话累计的已核算模型估价，按币种及百万分之一货币单位在准入前检查，缺价或币种不符时停止投递。计量存在延迟，单次在途调用可能超过预估额度。撤权、取消或过期后停止新增执行，保留原投递与已发生的效果。

### 项目之间的委托

同一 Host 上的两个不同项目分别配置下文的 `remote.peer`，将 `host` 写为 `project/<对端项目ID>`。Host 使用同一收发协议在进程内交接，只把已授权消息传给目标项目，仍需双方事先开通并核对绑定。这个流程无需启用网络扩展。

`agent.channel.configure` 在开通时接受可选的 `contract`。双方以相同的业务约定开通，`deadline` 不得超过通信期限，变更条款须先停用旧委托再以新版本开通。只读 Agent 消息不会因此取得执行外部操作的授权。独立项目可分别指定 `local_spend`，字段和计量规则同 `budget.spend`，只计算本端实际用量。双方不能用单一共享余额互相支付。

```json
{"goal":"核对会议时段","version":1,"acceptance":"时间与确认单一致","deliverables":["时段确认单"],"allowed_effects":[],"deadline":1800000000000}
```

使用 `query.agent_messages` 的 `view=audit` 时，仅返回授权绑定、期限和按消息关联的摘要、收发、接单及签收标记，隐藏正文、附件和授权资料。带任职的项目审计员自动使用这个范围。用另一端的 `compare:{binding,id,digest}` 核对原件，绑定错误、缺失和摘要不同会分别失败。摘要匹配不表示已签收。

`query.agent_messages` 的 `delegations` 按原始委托返回目标、版本、截止、接单、阶段进度、交付摘要和状态。收到结果后由原发起方在原授权记录上提交 `result_review` 的精确消息和摘要，区分待收、已交付、已退回与已签收。退回后需新委托。使用 `rule_handoff.peer` 启动全自动子图时，接单证明、委托、绑定和条款随规划冻结。每个项目每条委托只允许一次新规划登记，重复命令按照原始回执核对。

启动受托工作、继续会话、派发工具和确认结果前，按冻结的项目、会话、委托及消息摘要复核双方现有授权。条款中 `allowed_effects` 按外部工具的 `qualified_name` 逐项放行。空列表仅允许只读工具。失去联系时暂停相关工作，仍可取消和核对已发生的效果。发件回执未知时读取 `data.reconciliation` 的负责人、首次时间和动作，撤销优先。等待达到一分钟或先遇到授权截止时标明 `requires_escalation`。恢复后看 `last_reconciliation` 和原始收件凭据。

### 跨项目改进建议

原通信授权人用 `agent.channel.configure` 的 `payload.learning` 逐项批准共享。每次均使用本地会话和最新通道修订。与普通 Agent 建议分开，授权消息用 `command-context` 标明操作来源，无模型轮次。双方从 `query.agent_messages.suggestions` 按接收顺序核对 ID 和摘要。

1. 已签收结果的一方发出 `action=offer`，附 `result_id`、`result_digest` 和获准的 `issue`、`obligation`、`difference`、`scope`。四项摘要每项限 320 字节。不得附送评测答案、内部配置或凭据。
2. 收件方引用 `offer_id` 和 `digest`，附 `reason` 发出 `clarify`、`reject` 或 `evaluate`。发件方可用 `withdraw` 撤回。撤回会阻止新的采用，不更改已采用版本。
3. 收件方选择评价后，在本地 `workflow.improvement.configure` 的 `payload.peer_suggestion` 写入 `session_id`、`message_id`（建议 ID）和 `digest`，另填本地工作流或 Skill 改进策略。须具备配对评价、未见案例和独立评审。只有本地问题符合策略才会触发，提案方只收到该建议的获准摘要。采用前再次核对来源、接收方授权、当前项目选择及活动包修订。遇到岗位、规则或 Skill 变更，按[领域模型更新与切回](../../sdk/cli-and-packaging.md#采用更新与切回)处理冲突并重新评价。选中的本地版本、候选差异和实际后继使用回执按原改进流程保存。
4. 收件方可预览并调用 `workflow.improvement.rollback` 独立切回。经明确批准发出 `action=feedback`，给定 `offer_id`、`digest` 和本地 `request_id`。仅传处理结果和证据摘要，不传评测材料或本地请求正文。

### 不同 Host 之间的讨论

两个独立数据目录的 Host 可通过 [通信扩展](../../../crates/spi/src/extensions/peer_transport.rs) 沿用上面的工具。默认关闭。在每端设置环境变量 `DEVDESK_PEER_LINK` 指向各自的私有 JSON 文件（Unix 权限 `0600`，放在 Agent 无权读取的目录）。`listen_port` 与 `peer_port` 是互相对应的两个不同端口。`signing_seed` 是本端独立随机生成的 32 字节 Ed25519 私钥种子，`peer_public_key` 是经双方核实的对端 32 字节公钥，均用标准 Base64 编码。只交换公钥。默认只监听 `127.0.0.1`，校验身份、协议 `devdesk-peer/1` 和每次请求的签名。未配置网络时仅用于受信任的本机环境。

独立机器通信在该文件增加 `network` 对象。两端各自配置明确的本地 IP、目标 IP 和目标证书名称。证书由运维独立发放，必须同时允许客户端和服务端用途，私钥仅本人可读。文件相对配置文件解析。此模式强制双向 TLS，仍核对独立签名。配置错误、证书错误和不同协议不会降级为明文。不同机器可使用相同端口。

```json
{"listen_address":"192.0.2.1","peer_address":"192.0.2.2","peer_name":"site-b.example","ca":"ca.pem","certificate":"site-a.pem","key":"site-a.key"}
```

可用系统搜索路径分隔符给 `DEVDESK_PEER_LINK` 指定最多 32 份独立配置。每条连接绑定单一对端、独立监听端口和同一本地 Host 身份。只按显式通信绑定中的对端公钥选择，授权仍按项目、角色、会话和消息分别核验。单报文最多 65536 字节，套接字读写超时为两秒，未获回执先查原件。停用时移除对应配置并重启。

双方原授权人各自在自己的项目调用 `agent.channel.configure`，指定各自的受限讨论和不同项目的 `remote.peer`。其中 `host` 填对端公钥，另填对端项目、会话、Agent 实例和修订 ID。`peer_session_id` 必须和对端会话一致。核对双方 `query.agent_messages` 的 `binding` 相同，确保地址、有效期、消息额度、委托权限和 `allow_excerpts` 一致。两端各自记账，缺价保留未知，跨端不支持合并的 `spend` 上限。

默认不传材料。跨 Host 授权不接受本地确认的 `rules` 引用或共享的 `budget.spend`。双方同意 `allow_excerpts` 后，每端可在 `remote.exports` 中预先批准至多三项本会话已完成输入的文字摘录，逐项指定 `source` 和 `excerpt`。仅发送当前消息实际引用的摘录。正文、摘录各限 2048 字节，禁止发送文件路径和凭据。接收方落库后确认收件，答复或委托执行前重新核对原件与授权。

`outbox` 的 `pending` 表示投递未确认。重连先按原 ID 和摘要查 `inbox`，无需重新发起业务。撤销后即停止新增授权，`withdraw` 标明对端是否已确认。原授权人按本地条件核验结果后，可在最新修订上调用同一配置命令，提交 `result_review` 中的结果回执 `message_id`、`digest`、`accepted` 和 `reason`。每份结果只能核验一次，记录保留在本端，不授予对方工作流审批权。

### 项目读取与内容检查（10 个）

> 副作用：纯只读或校验，不改变工作流终态。授权重点：`project.read`；`spec.lint` 属于 `configuration.preview`。

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `project.overview` | [Project Overview](../../../kernel/core/tools/builtin-tool-project-overview-v3.json) | 无（仍需运行上下文） |
| `project.records.list` | [List Project Records](../../../kernel/core/tools/builtin-tool-project-records-list-v3.json) | `kind` |
| `project.record.read` | [Read Project Record](../../../kernel/core/tools/builtin-tool-project-record-read-v2.json) | `kind`、`id` |
| `project.artifact.read` | [Read Project Artifact](../../../kernel/core/tools/builtin-tool-project-artifact-read-v2.json) | `id` |
| `project.resources` | [Inspect Project Resources](../../../kernel/core/tools/builtin-tool-project-resources-v2.json) | 无（仍需运行上下文） |
| `spec.lint` | [Validate Specification v2](../../../kernel/core/tools/builtin-tool-spec-lint-v2.json) | `value` 配 `delivery_ref`、`delivery` 或 `specification` 之一，或 `edits` 配 `delivery_ref` |
| `spec.lint` | [Validate Specification v4](../../../kernel/core/tools/builtin-tool-spec-lint-v4.json)、[v5](../../../kernel/core/tools/builtin-tool-spec-lint-v5.json) | 同 v2，另可用 `text_edit` 配 `delivery_ref` 分段写文本（`read`、`append`、`replace`），多个文本端口时用 `port` 指明 |
| `spec.lint` | [Validate Step Delivery v1](../../../kernel/core/tools/builtin-tool-workflow-spec-lint-v1.json)、[v2](../../../kernel/core/tools/builtin-tool-workflow-spec-lint-v2.json) | `delivery_ref`，另附 `value` 或 `edits`。工作流步骤中使用的变体，同一处理器 |

`spec.lint` 预检评审草稿时可接受完整 JSON 字符串，行号与字符偏移兼容十进制字符串；但正式输出交付时仍须按冻结的 Delivery/Spec 契约提交规范 JSON 对象、整数坐标、字符串 JSON Pointer 及匹配的来源与摘要（见 [`platform_reads.rs`](../../../crates/core/src/platform/platform_reads.rs)）。

工作流步骤检查已声明的普通输出时，若 `structure_valid=true` 且平台已保存校验值，回执提供 `output_reference`。长稿可直接把这个对象放入 `outputs.<端口>`，例如 `{"result":{"spec_lint_digest":"<value_digest>"}}`。平台也兼容只包一层 `output_reference` 的引用，含其他同级字段的对象仍按普通交付值处理。同一执行才能取回该值，重试产生新执行后需要重新校验。最终回复仍须包含顶层 `status`、非空 `summary` 和 `outputs`，取回的内容仍按完整交付合同验收。内容检查报告按原格式提交。对象草稿的 JSON 语法错误会返回解析位置，修订后的草稿按实际参数重新检查。

### 配置查询与变更（9 个）

> 副作用：查询返回配置与引用图；`preview` 计算影响；`apply` / `transfer` 持久化变更。授权重点：`configuration.read` / `preview` / `apply`。

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `configuration.catalog` | [Configuration Catalog](../../../kernel/core/tools/builtin-tool-configuration-catalog-v2.json) | 无（仍需运行上下文） |
| `configuration.read` | [Read Configuration Revision](../../../kernel/core/tools/builtin-tool-configuration-read-v2.json) | `id` |
| `configuration.usage` | [Find Configuration References](../../../kernel/core/tools/builtin-tool-configuration-usage-v2.json) | `id` |
| `configuration.change.preview` | [Preview Configuration Changes](../../../kernel/core/tools/builtin-tool-configuration-change-preview-v2.json) | `changeset` |
| `configuration.change.apply` | [Apply Configuration Changes](../../../kernel/core/tools/builtin-tool-configuration-change-apply-v2.json) | `changeset`、`preview_hash` |
| `configuration.transfer.stage` | [Stage Configuration Transfer](../../../kernel/core/tools/builtin-tool-configuration-transfer-stage-v2.json) | `global_changeset`、`project_changeset` |
| `configuration.transfer.status` | [Check Configuration Transfer Status](../../../kernel/core/tools/builtin-tool-configuration-transfer-status-v2.json) | `id` |
| `configuration.transfer.apply` | [Apply Configuration Transfer](../../../kernel/core/tools/builtin-tool-configuration-transfer-apply-v3.json) | `id`、`expected_revision` |
| `configuration.transfer.cancel` | [Cancel Configuration Transfer](../../../kernel/core/tools/builtin-tool-configuration-transfer-cancel-v3.json) | `id`、`expected_revision` |

### 工作流与编排控制（25 个）

> 副作用：检视状态/输出，或执行派发、控制、返工与计划变更（写操作可触发后台执行）。授权重点：工作流控制权、`plan_revision_id` 与 `control_version`。不能伪造人工决定。

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `workflow.inspect` | [Inspect Workflow](../../../kernel/core/tools/builtin-tool-workflow-inspect-v4.json) | 无（默认每页 4 步，支持翻页） |
| `workflow.events.read` | [Read Workflow Events](../../../kernel/core/tools/builtin-tool-workflow-events-read-v2.json) | 无（仍需运行上下文） |
| `workflow.outputs.read` | [Read Workflow Outputs](../../../kernel/core/tools/builtin-tool-workflow-outputs-read-v4.json) | `ids`（支持 `pointer`、`offset`、`max_bytes` 分块） |
| `workflow.execution.inspect` | [Inspect Workflow Execution](../../../kernel/core/tools/builtin-tool-workflow-execution-inspect-v2.json) | `execution_id` |
| `workflow.change.preview` | [Preview Workflow Changes](../../../kernel/core/tools/builtin-tool-workflow-change-preview-v7.json) | `changeset`。只读预演的错误记入调用历史，不计入连续三次提交失败的暂停条件，也不能重置已有失败次数。 |
| `workflow.controller.wait` | [Wait for Workflow Events](../../../kernel/core/tools/builtin-tool-workflow-controller-wait-v3.json) | `plan_revision_id`、`delivery_id`、`summary` |
| `workflow.controller.notify` | [Notify Workflow Operators](../../../kernel/core/tools/builtin-tool-workflow-controller-notify-v3.json) | `plan_revision_id`、`interaction` |
| `workflow.start` | [Start Workflow](../../../kernel/core/tools/builtin-tool-workflow-start-v5.json) | `workflow_ref`、`role_agent_bindings`、`expected_revision` |
| `workflow.step.dispatch` | [Dispatch Workflow Step](../../../kernel/core/tools/builtin-tool-workflow-step-dispatch-v4.json) | `plan_revision_id`、`step`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.step.accept` | [Accept Step Outputs](../../../kernel/core/tools/builtin-tool-workflow-step-accept-v4.json) | `plan_revision_id`、`step`、`execution_id`、`input_digest`、`outputs`、`expected_revision`、`control_version`、`expected_step_revision` |
| `workflow.step.input` | [Provide Step Input](../../../kernel/core/tools/builtin-tool-workflow-step-input-v4.json) | `plan_revision_id`、`step`、`input`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.step.retry` | [Retry Failed Step](../../../kernel/core/tools/builtin-tool-workflow-step-retry-v3.json) | `plan_revision_id`、`step`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.step.rework` | [Rework Workflow Step](../../../kernel/core/tools/builtin-tool-workflow-step-rework-v4.json) | `plan_revision_id`、`step`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.execution.stop` | [Stop Workflow Execution](../../../kernel/core/tools/builtin-tool-workflow-execution-stop-v3.json) | `plan_revision_id`、`step`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.pause` | [Pause Workflow Dispatch](../../../kernel/core/tools/builtin-tool-workflow-pause-v3.json) | `plan_revision_id`、`expected_revision`、`control_version` |
| `workflow.resume` | [Resume Workflow](../../../kernel/core/tools/builtin-tool-workflow-resume-v3.json) | `plan_revision_id`、`expected_revision`、`control_version` |
| `workflow.cancel` | [Cancel Workflow](../../../kernel/core/tools/builtin-tool-workflow-cancel-v3.json) | `plan_revision_id`、`expected_revision`、`control_version` |
| `workflow.change.apply` | [Apply Workflow Changes](../../../kernel/core/tools/builtin-tool-workflow-change-apply-v8.json) | `plan_revision_id`、`changeset`、`preview_hash`、`expected_revision`、`control_version` |
| `workflow.materials.import` | [Import Workflow Artifacts](../../../kernel/core/tools/builtin-tool-workflow-materials-import-v3.json) | `plan_revision_id`、`delivery_ref`、`value`、`source`、`expected_revision`、`control_version` |
| `workflow.execution.reconcile` | [Reconcile Workflow Execution](../../../kernel/core/tools/builtin-tool-workflow-execution-reconcile-v3.json) | `plan_revision_id`、`step`、`expected_revision`、`control_version`、`expected_step_revision`、`execution_id` |
| `workflow.complete` | [Complete Workflow](../../../kernel/core/tools/builtin-tool-workflow-complete-v3.json) | `plan_revision_id`、`expected_revision`、`control_version` |
| `workflow.segment.dispatch` | [Dispatch Workflow Segment](../../../kernel/core/tools/builtin-tool-workflow-segment-dispatch-v5.json) | `plan_revision_id`、`reason`、`steps`、`expected_revision`、`control_version`。显式启用 `complete_instance` 时须覆盖所有未结束节点。续派可省略已完成或跳过的节点，系统绑定其原执行编号，不授予重派权。收尾仍核验整体合同、证据和人审签署 |
| `workflow.decision.accept` | [Decide Under a Silent Grant](../../../kernel/core/tools/builtin-tool-workflow-decision-accept-v1.json) | `plan_revision_id`、`step`、`execution_id`、`input_digest`、`outputs`、`expected_revision`、`control_version`、`expected_step_revision`、`opinion_digest`、`reason`。只在申请人授权静默审批、且 `possible_actions` 列出时可用，记为主管受托决定 |
| `workflow.decision.request` | [Request Human Decision](../../../kernel/core/tools/builtin-tool-workflow-decision-request-v6.json) | `plan_revision_id`、`reason`、`operation`、`arguments`、`interaction`、`expected_revision`、`control_version` |
| `workflow.rework.preview` | [Preview Workflow Rework](../../../kernel/core/tools/builtin-tool-workflow-rework-preview-v3.json) | `instance_id`、`plan_revision_id`、`rework` |

### 领域对象与材料（7 个）

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `entities.create` | [Create Entities](../../../kernel/core/tools/builtin-tool-entities-create-v1.json) | `items`（单次 1–64 条；关系中 `$owner` 指向当前归属对象，重放保持确定性 ID） |
| `entities.patch` | [Patch Entities](../../../kernel/core/tools/builtin-tool-entities-patch-v1.json) | `items`（每项含 `id`、`expected_revision`、`set`） |
| `materials.capture` | [Capture Input Artifacts](../../../kernel/core/tools/builtin-tool-materials-capture-v2.json) | 无（仍需运行上下文） |
| `material.process` | [Inspect Authorized Materials v1](../../../kernel/core/tools/builtin-tool-material-inspect-v1.json)、[v2](../../../kernel/core/tools/builtin-tool-material-inspect-v2.json) | `operation=inspect`、`materials`，最多 8 项。v2 支持工作流步骤的材料短引用 `ref` |
| `material.process` | [Process Project Materials v4](../../../kernel/core/tools/builtin-tool-material-process-v4.json)、[v7](../../../kernel/core/tools/builtin-tool-material-process-v7.json) | `operation`、`materials`，v7 支持材料短引用 `ref`。操作包括试算与制表、`recognize`/`workbook`/`workbook_read` 及 [layout、extract、可选校准与报表规则 v2](../../sdk/material-v4.md) |

材料以项目范围内带修订和 SHA-256 的引用传递。Host 负责收件、校验、授权与封存，SDK 中的独立处理进程只接收授权字节。分析返回位置和是否截断。制表核对原件后回读成品，返回材料引用。参见[双表日报接入指南](../../sdk/grouped-reports.md)。

### 工作流委托与受管发布（7 个）

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `workflow.service` | [Delegate and Manage Authorized Services](../../../kernel/core/tools/builtin-tool-workflow-service-v1.json) | `action` 取 `catalog`、`call`、`answer` 或 `cancel`。调用绑定实际执行、服务修订和请求键 |
| `workflow.delegation.offer` | [Delegate Project Work](../../../kernel/core/tools/builtin-tool-workflow-delegation-offer-v2.json) | `destination`、`entry`、`request_key`、`revision`、`data` |
| `query.workflow_delegation` | [Inspect Work Delegations and Escalated Questions](../../../kernel/core/tools/builtin-tool-workflow-delegation-inspect-v1.json) | 无。可用 `delegation_id` 读取当前根工作的一次委托 |
| `workflow.delegation.adopt` | [Review and Adopt Delegation Results](../../../kernel/core/tools/builtin-tool-workflow-delegation-adopt-v1.json) | 仅已授权的当前主管核对本根回报后使用。须匹配 `delegation_id`、`expected_revision` 和 `report_digest`，不授予业务签署权限 |
| `workflow.delegation.withdraw` | [Withdraw a Stuck Work Delegation](../../../kernel/core/tools/builtin-tool-workflow-delegation-withdraw-v1.json) | `delegation_id`、`reason`。只撤回本根工作发出、尚在 offered/received/blocked/waiting_input 的委托 |
| `package.prepare` | [Build and Verify Domain Package](../../../kernel/core/tools/builtin-tool-package-prepare-v2.json) | 生命周期：`definition`、`implementation`、`review`、`title`；或旧制表：`plan`、`day`、`materials`、`title`、`implementation` |
| `package.release` | [Publish Approved Domain Package](../../../kernel/core/tools/builtin-tool-package-release-v1.json) | `candidate` |

工作流委托与上文的讨论消息分别登记。目标项目通过 `workflow.delegation.publish` 发布可用入口和授权源项目，并声明证据信任 `trust`（`internal` 本运营方内部直接引用对方证据，默认 `external` 只认 Host 签发且绑定平台的证据）；入口上的服务类型 `service_kinds` 由 Host 从受托包 `service.json` 的 `delegation_kind` 派生，使用当前项目保存的配置创建和启动工作。委托可从嵌套流程发起，源根工作保留待签收记录。对方需要澄清时，按确切问题和步骤修订答复。源方用 `workflow.delegation.review` 核对报告版本和摘要后签收。传输目前只在同一 Host 内执行。

受管构建和发布须由工作流具名步骤执行。构建核对完整需求签署并在临时 Host 试装。发布复核需求、业务验收和上线三份不可覆盖的人审记录，核对可信候选和影响范围。可用 `query.workflow_release` 查安装、激活、目标项目选择和首单状态。收到客户端回执并独立复算首单后完成交接。

## 2. 工程扩展工具（对外 10 个）

由 `engineering.git/1` 与 `engineering.tests/1` 扩展组提供。领域包须在 `requires.extensions` 声明依赖，且步骤需具备相应授权与证据门禁。

| 工具 | 完整定义 | Schema 必需字段 |
|---|---|---|
| `workspace.snapshot` | [Fork an Isolated Evaluation Snapshot](../../../kernel/engineering/tools/engineering-tool-trial-snapshot-v1.json) | `trial_owner_id` |
| `workspace.current` | [Inspect Current Workspace](../../../kernel/engineering/tools/engineering-tool-workspace-current-v2.json) | 无（仍需运行上下文） |
| `tests.run` | [Run Independent Tests](../../../kernel/engineering/tools/engineering-tool-tests-run-v3.json) | `workspace`、`recipe` |
| `tests.project` | [Run Project Regression Tests](../../../kernel/engineering/tools/engineering-tool-project-tests-v3.json) | `workspace` |
| `workspace.checkpoint` | [Create Workspace Checkpoint](../../../kernel/engineering/tools/engineering-tool-checkpoint-v2.json) | `workspace`、`allowed_paths` |
| `git.source.publish` | [Publish Source Branch](../../../kernel/engineering/tools/engineering-tool-source-publish-v2.json) | `workspace` |
| `git.delivery.open` | [Open or Update Pull Request](../../../kernel/engineering/tools/engineering-tool-delivery-open-v3.json) | `workspace`、`target` |
| `git.delivery.checks` | [Read Remote CI of a Pull Request Head](../../../kernel/engineering/tools/engineering-tool-delivery-checks-v2.json) | `publication` |
| `git.delivery.merge` | [Merge Pull Request and Sync Workspace](../../../kernel/engineering/tools/engineering-tool-delivery-merge-v2.json) | `workspace`、`publication` |
| `workspace.target` | [Inspect and Sync Target Branch](../../../kernel/engineering/tools/engineering-tool-target-v2.json) | `workspace` |
| `github.repository.prepare` | [Prepare Selected GitHub Repository](../../../kernel/engineering/tools/engineering-tool-repository-prepare-v1.json) | 无 |

## 授权分组与其余工具类别

- `control_tools()` 与 `manager_tools()`：两者是不同的内核授权分组，由处理器登记的 `categories` 派生，分别见 [`controllers.rs`](../../../crates/core/src/workflow/controller/controllers.rs) 与 [`manager_workspace.rs`](../../../crates/core/src/workflow/controller/manager_workspace.rs)。平台工具统一经 [`platform_tools.rs`](../../../crates/core/src/platform/platform_tools.rs) 进入准备、执行、核对与回复流程；经理项目读取自动核对摘要并脱敏已知凭据字段。
- 其余四类工具：

| 类别 | 入口与来源 | 执行位置与边界 |
|---|---|---|
| 领域工具 | 领域包发布的 `implementation: "domain"` 定义 | 受限 Docker 领域 Worker（禁网、只读、128 MiB、15s），在冻结工具锁中独立成类 |
| Harness 原生工具 | 6 个内置 `builtin-tool-*-native-v2.json`（`harness.native`） | 容器内模型程序原生执行，受 Harness 与 Sandbox 双层权限后端拦截 |
| 外部 HTTP / MCP 工具 | 已发现的 `ToolDefinition` + 项目 `IntegrationBinding` | 独立受管 Docker 工具 Worker，受项目绑定凭据与出站白名单限制 |
| 经验上下文接口 | `agent.experience.list` / `agent.experience.read` | 由 [`agent_context.rs`](../../../crates/core/src/session/agent_context.rs) 处理，定义由 `tool_selections` 的 `agent_context.v1` 选定，使用上下文协议时自动附加，提供跨项目只读检索 |

## 3. Host 内部 Rust 端口与 Docker 原语

以下为 `devdesk-core` 定义、适配器实现并由 Host 编排的内部原语，不向模型直接暴露：

| 端口 / 原语类别 | 核心方法 | 职责与实现入口 |
|---|---|---|
| Harness 会话生命周期 | `open_session`、`begin_session`、`poll_session_start` | 异步启动/恢复会话并返回 `SessionReceipt` 或待续状态（[`ports.rs`](../../../crates/core/src/application/ports.rs)、[`harness.rs`](../../../crates/adapters/src/harness/mod.rs)） |
| Harness 轮次与交互 | `dispatch_turn`、`poll_session`、`answer_tool_call`、`answer_interaction`、`session_log` | 派发轮次、轮询 `ConversationObservation`、回复工具/交互与读取日志（同上） |
| Worker 停止与清理 | `stop_session`、`inspect_worker_stop`、`cleanup_worker`、`inspect_worker_cleanup` | 区分进程停止与容器清理，返回可核对的停止/移除证明（同上） |
| Docker 容器原语 | `create`、`inspect`、`start`、`attach_command`、`logs`、`logs_split`、`stop`、`remove` | 底层容器管理与 stdio 附着，不删除共享镜像（[`docker.rs`](../../../crates/adapters/src/harness/docker.rs)） |
| 安装与权限准备 | `prepare_harness`、`ensure_runtime`、`validate_installation`、`verify_permissions`、`compile_permissions` | 镜像配方构建、协议探针与双层权限编译（[`session_resources.rs`](../../../crates/adapters/src/conversation/session_resources.rs)） |
| 外部接入执行器 | `ToolExecutor`：`start`、`poll`、`inspect`、`cancel`、`discover` | 驱动外部 HTTP/MCP 工具发现、执行与状态核对（[`integrations.rs`](../../../crates/adapters/src/integrations/integrations.rs)） |
| 工程资源端口 | `Git`、`Tests`、`PullRequests` 及其核对方法 | 仓库同步、工作树、独立/回归测试与 PR 交付。 [工程端口](../../../crates/engineering/src/extension/ports.rs) · [工程适配器](../../crates/devdesk-engineering-adapters/overview.md) |
| 存储与产物端口 | `ProjectStore`（版本化读/提交）、`ArtifactStore`（`seal`/`inspect`/`read`） | 短事务 CAS 提交、内容寻址与产物摘要核验（[存储与编解码](../../crates/devdesk-adapters/storage-and-source-codecs.md)） |

异步的 `start`/`poll` 用于推进已知运行，`inspect`/`reconcile` 用于在中断或超时后查证真实外部状态；完整跨模块调用链见[平台工具手册](../../crates/devdesk-core/manager-and-platform-tools.md)与[跨模块调用链](../../crates/execution-flows.md)。

### 异步业务回执

集成模板可以在已有写工具的 `reconcile_operation` 中指定 `observation`。请求被接收后仍须通过冻结的只读操作核对。同一项目和调用以持久化的派发意图为准。写工具设置支持的幂等头，查询参数由 `argument_map` 构造，凭据和网络边界沿用项目绑定。

```json
{
  "matches": {"/key":"/arguments/body/key","/version":"/arguments/body/version"},
  "event_id":"/event_id","sequence":"/sequence","interval_ms":2000,"deadline_ms":120000
}
```

从派发时间计算期限。查询结果必须同时匹配原业务键和版本，也可绑定 `/invocation_id`。每次有效观察保留事件标识、序号和摘要。过期与重复事件不推进，同号不同内容、序号空缺、对象不符、互斥判据同时满足时保留未决状态。重启后按原时点继续。超时、取消或截止后才到达的结果交人工核对。没有自动重发写操作的权限。补偿需使用自己的操作 ID、原外部编号与独立批准。
