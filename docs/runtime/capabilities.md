# 能力绑定

领域包声明需要什么能力，部署方决定由谁提供。连接地址和凭据只写在部署配置里，包和处理器看不到。

候选选择由[共享规则](../../crates/core/src/service_runtime/provider.rs)完成，OCR 与 Agent 模型都使用它。规则先排除不满足契约、区域、部署方式、版本锁、质量、事务要求、预算或容量的候选，再按声明的策略（质量、延迟或费用）排序。每个候选的取舍原因会记入绑定记录。

## 材料与 OCR

生产运行时支持 `recognize`（识别）、`sheet_write`（用 `document` 写表格）和 `workbook`（用 `workbook.sheets` 创建工作簿）。两种生成操作分别声明，只接受无路径的 .xlsx 文件名，使用 SDK 回读校验并核对摘要后交付，不授予读取已有工作簿的权限。处理器需要的识别能力写在契约的 `recognition` 中，`contract` 固定为 `ocr/1`。没有该声明的旧包按原引擎列表执行。

| 配置 | 位置 | 说明 |
|---|---|---|
| `ocr.enabled`、`ocr.concurrency`、`ocr.budget_micros` | Control | 项目级开关、并发和费用上限。未配置时为启用、1、0，只能使用不计费的本地识别 |
| `ocr.candidates` | Control | 最多 4 个候选的公开信息：提供方、模型、修订、能力、区域、单价、延迟和质量 |
| `ocr.selection` | Control | 可选的选择条件，只能在包签名声明的范围内收窄 |
| `ocr_connections` | Runtime | 按提供方给出私有连接 |

本地候选可以是已登记的本地识别模型、Tesseract 或 Apple Vision。远程候选的 `kind` 为 `ocr_model` 或 `vision_llm`，连接必须同时满足：

- `package_digest` 等于当前包，模型、修订、区域、单价和能力与候选一致。
- 向外部服务发送时，包的 `recognition.allow_external` 和连接的 `allow_external` 都为 `true`，并用 `credential_env` 指定凭据变量名，变量名以 `DEVDESK_OCR_KEY_` 开头。
- 提供 `receipt_public_key`，用来核对对方签发的计费回执。
- 默认只能发送 `allowed_rects` 列出的裁剪区域，设置 `allow_full_image: true` 才能发送整图。`allowed_sha256` 可进一步限定图片。

费用在发送前预留，回执核对后结清。发出后没有收到结果时，请求转为 `ocr_needs_reconciliation`，不会改用另一个模型重发。管理员用 `service.providers` 查看绑定，用 `service.providers.reconcile` 提交签名证明。未取消时，证明已收费但正文丢失的请求以 `ocr_body_unavailable` 失败。核清前可以取消，进入 `cancelling` 并保留 `pending=ocr_needs_reconciliation`。此后不再派发新业务动作，已发出的费用仍须核对。有效证明到达且其余义务结清后自动完成取消，不必再次提交取消。

运行中调整策略使用 `service.providers.update` 并带 `expected_revision`，也可以在管理页 `/cluster.html` 操作。

## Agent 岗位

Runtime 不启动模型进程。工作流效果把请求转为 `waiting_agent`，由[执行端](agent-executor.md)以 `agent` 角色领取一轮，执行后交付。执行端是单独的角色 `devdesk-host --role agent`，也可以按下面的方法自己实现。

```json
{
  "agents": {
    "<岗位>": {
      "principal": "<执行主体>",
      "model": "<模型标识>",
      "max_turns": 8,
      "grant_ms": 120000
    }
  }
}
```

`max_turns` 默认 8，上限 32，等待人工审批和未产生模型计费的轮次不计入。`instructions` 是可选的岗位说明，随轮次领取下发给执行端。`grant_ms` 是单轮授权时长（毫秒），默认和上限均为 120000。需要工具时，在岗位绑定的 `tools` 中逐个定义，见[工具](#工具)。

| 方法 | 角色 | 作用 |
|---|---|---|
| `service.agent.waiting` | agent | 列出自己现在能领取的轮次，以及没有新事件时下一次查询的时间 `next_at`。不包含输入 |
| `service.agent.claim` | agent | 领取一轮，得到冻结输入、岗位说明、交付的 `spec`、模型、短期授权、可用工具及其参数格式（`tool_definitions`），以及本轮已提出的写入（`tool_calls`）。`tools` 是已经用过的工具名。带 `recorded: true` 表示会逐次登记模型调用 |
| `service.agent.send`、`settle` | agent | 每次模型调用之前取得许可，之后登记结果 `answered`、`refused`、`unsent` 或 `unknown`，附用量和要保存的进展 |
| `service.agent.release` | agent | 退回未产生计费的轮次并附原因，不计入 `max_turns` |
| `service.agent.status` | agent | 手中的一轮是否仍然有效 |
| `service.agent.tool` | agent | 使用工具：`tool`、`parameters`、`command_id` |
| `service.agent.review_tool`、`approve_tool`、`reject_tool` | approver | 按 `call` 查看一次写入，按 `digest` 批准或拒绝，拒绝时附 `reason` |
| `service.agent.provision` | admin | 按 `agent_inventory` 建立资源，每个部署执行一次 |
| `service.agent.checkpoint`、`yield` | agent | 保存上下文，把下一轮交给其他执行者。`yield` 可附原因 `code`。为等待审批而移交时带 `awaiting: true`，移交期间到达的决定保留给下一轮，也不计入 `max_turns` |
| `service.agent.deliver` | agent | 交付结果，按步骤冻结的 Spec 校验 |
| `service.agent.reconcile` | admin | 处理授权过期、结果不明的轮次，见[执行端丢失之后](agent-executor.md#执行端丢失之后) |
| `service.agent.review_rollback`、`rollback` | compensator | 撤销该轮已经提交的库内写入 |

执行端丢失后，仅当登记记录能够证明未产生模型调用或回答已完整保存时，其他执行端才会自动继续，见[执行端丢失之后](agent-executor.md#执行端丢失之后)。未登记或结果不明的轮次交由管理员人工核对，不会自动触发新的计费。交付不符合 Spec 时请求失败，错误码为 `delivery_rejected`。

契约在 `resources.execution_v1.provider_requirements.agent` 中声明 `agent/1` 时，模型由 `agent_providers.<岗位>` 的 `candidates` 与 `budget_micros` 选出，领取时预留费用，之后与执行端计到的费用核对。

[`agent_bridge.py`](../../scripts/domain/agent_bridge.py) 是验收用的脚本化执行端，不逐次登记模型调用，生产中使用上面的角色。macOS 上用系统沙箱运行 Pi；设置 `DEVDESK_AGENT_OCI=sha256:<镜像摘要>` 后，在 Linux 上改用固定摘要的无网容器。`Turn.ask(…, tools=[…])` 把所列工具的参数格式交给模型，`Turn.use` 提交模型选择的工具和参数。开发 Host 的六种 Harness 不会自动成为生产执行端。

### 工具

`{"kind": "input"}` 只读取本轮的冻结输入。写工具由部署方定义，Agent 只填参数：

```json
{
  "agent_inventory": {"stock.bolt": 10, "stock.nut": 10, "issued": 0},
  "agents": {
    "clerk": {
      "principal": "clerk-agent",
      "model": "<模型标识>",
      "tools": {
        "issue": {
          "kind": "atomic",
          "description": "从库存领用零件，并记入已领用数量。",
          "parameters": {
            "type": "object",
            "additionalProperties": false,
            "required": ["item", "count"],
            "properties": {
              "item": {"type": "string", "title": "零件", "enum": ["stock.bolt", "stock.nut"]},
              "count": {"type": "integer", "title": "数量", "minimum": 1, "maximum": 6},
              "why": {"type": "string", "title": "理由", "maxLength": 200}
            }
          },
          "resources": ["stock.bolt", "stock.nut", "issued"],
          "changes": [
            {"resource": {"parameter": "item"}, "delta": {"parameter": "count", "times": -1}},
            {"resource": "issued", "delta": {"parameter": "count"}}
          ],
          "reason": "why",
          "max_calls": 3
        }
      }
    }
  }
}
```

| 字段 | 说明 |
|---|---|
| `parameters` | 参数的 JSON Schema，与领域契约使用同一个校验器。Agent 看到的就是这一份。参数只能是文本、整数、数字或布尔值，文本要写 `maxLength` 或 `enum`，`additionalProperties` 必须为 `false` |
| `resources` | 这个工具允许改动的全部资源，每一项都要列在 `agent_inventory` 里 |
| `changes` | 同一次提交的各项改动。`resource` 与 `delta` 可以写死，也可以取自必填参数。决定资源的参数用 `enum` 列出全部取值，决定数量的参数写明 `minimum` 和 `maximum`，`times` 是每一单位参数对应的改动量，默认为 1 |
| `reason` | 可选，Agent 说明理由的参数。只展示给审批人，不影响改动 |
| `max_calls` | 一轮中可以提出多少次不同的写入，被拒绝的也计入 |

启动和预检时检查全部定义。引用不存在的参数、改动 `resources` 以外的资源、缺少上下限等错误以 `invalid_agent_tool` 指出具体工具和字段。早期写死 `expected` 的模板不再接受。修改岗位绑定会使等待中的轮次失效，改动前先让它们结束。

写入分三步，都是同一条记录：

1. **提出**。Agent 用参数调用 `service.agent.tool`。参数不符时返回 `invalid_tool_parameters` 和具体原因，超出现有数量时返回 `insufficient_capacity`，都不留下提案。通过后，服务器读取资源的当前修订，算出每项资源的现值和写入后的值，返回 `status: "awaiting_approval"`。
2. **决定**。审批人看到工具、参数、理由、每项资源的前后数量和发起人。批准或拒绝的摘要包含这些内容和当时的修订。
3. **写入**。Agent 用同样的参数再次调用，得到 `committed` 和回执，或 `rejected` 和审批人写的原因。被拒绝的写入在本轮不能再提出，可以换参数再提。

资源的修订在提出、展示和批准时各校验一次，批准以当时修订为准，旧页面提交的批准返回 `approval_mismatch`。若批准后至实际写入之间修订再次变化，则不执行写入且原批准作废，同一笔写入会携带最新数量和原因 `resource_changed` 重新进入待审批状态。由于资源只因已批准的写入或撤销而改变，且平台不会自动重试，每次重新询问都对应另一笔已生效的变更，因此不会出现无休止竞争，也不会在未经审批人核对的情况下执行写入。审批人失去权限时原因为 `approval_revoked`，本轮移交后尚未使用的批准以 `turn_ended` 作废；仅当携带 `awaiting` 移交时，本轮刚提出的写入所获批准才会保留。

- 参数相同就是同一次写入，与 `command_id`、执行实例和轮次无关，理由的措辞也不影响。丢失答复或换节点后重复调用只会得到原来的回执。同一 `command_id` 换参数返回 `idempotency_conflict`。确实要重复同样的改动时，在参数中加入区分的字段。
- 等待审批没有期限，也不计入 `max_turns`。Agent 可以保存检查点并移交，审批人在没有人持有这一轮时也能决定，下一次领取时从 `tool_calls` 看到结果。授权过期而没有移交的轮次按[登记](agent-executor.md#执行端丢失之后)处理。
- 请求取消或失败时，`service.agent.rollback` 把它写入的全部数量一次退回，其他请求在同一资源上的写入保留。`review_rollback` 给出当时的前后数量，核对后资源又有变化时要重新核对。

## 内部服务与技能

- `internal_services.<服务>.version` 授权同包的私有依赖。没有授权的，预检和上传新包时就拒绝。
- `role_skills` 保存部署批准的岗位技能，按内容摘要索引。发布清单的 `bindings.skill` 指向其中一项。

## 配额

`limits` 按组限制资源，组内所有部署应填写相同的值：

| 键 | 含义 |
|---|---|
| `queue` | 未结束的请求数 |
| `running` | 持有有效租约的请求数 |
| `micros` | OCR 与 Agent 的预留费用 |
| `bytes` | 已固定对象的总大小 |

配额只在同一个数据库内汇总。第三方服务的实际账单以对方记录为准。
