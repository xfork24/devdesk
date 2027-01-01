# 运行时处理器

处理器是领域包里唯一的服务端业务代码。它只做计算：收到输入、已保存的状态和上一步的回执，返回下一步要做什么。读写材料、保存数据、等人、调用其他服务和外部系统，都由平台代为执行。

包里有两类处理器，写法不同：

| 类别 | 谁来调用 | 签名 |
|---|---|---|
| 服务处理器 | 服务请求的每一步 | `(step) => ({ state, effect, progress? })` |
| 普通处理器 | 工作流工具、证据门禁、项目接入、页面的 `invoke` | `(input, core) => 结果` |

两类处理器都在同一个禁网、只读的沙箱里运行，限制和错误映射见 [Worker 运行时](../sdk/worker-runtime.md)。

## 1. 服务步骤协议

每一步，平台传入：

| 字段 | 内容 |
|---|---|
| `request_id`、`mode` | 请求编号，本次请求的模式 `none` 或 `interactive` |
| `input` | 受理时按 `input_schema` 校验过的输入 |
| `files` | 输入文件的 `file_id`、`name`、`sha256`、`size` 等元数据。读取内容用 `material` |
| `state` | 上一步返回的状态，第一步为 `null` |
| `receipt` | 上一个 effect 的结果，第一步为 `null` |
| `delegation` | 由工作流委托发起时的委托信息，其他情况为 `null` |
| `requester_id`、`created_at` | 提交人的稳定标识和受理时间（Unix 毫秒）。契约声明了 `state_get` 或 `state_put` 时提供，开发 Host 与集群一致 |

处理器返回新的 `state` 和一个 `effect`，可附带展示用的 `progress` 对象。拒绝请求时抛出带 `code` 的错误，`code` 匹配 `^[a-z][a-z0-9_]{0,63}$`。

## 2. 检查点规则

平台在每一步提交 `state`、回执和步骤号。进程崩溃、超时或换机器后，从最近一次提交的位置继续。因此：

- 不依赖进程内状态。模块级变量只放常量。Worker 会被回收，也会被其他请求复用。
- 结果只由入参决定。同一步可能重算，不要用 `Date.now()`、随机数或迭代次数。需要时间时使用输入中的字段。
- 一步只做一件事。一次只能返回一个 effect。需要两个外部动作时分成两步，用 `state` 记录走到哪里。
- 按回执继续。平台先保存意图，再执行外部动作。恢复时复用已有的回执，所以不要假设动作没有发生过，也不要自己重做。
- `state` 只放业务数据。不放令牌、密码、临时目录、进程号。声明了 `execution_v1` 的服务违反时返回 `incompatible_checkpoint`。

一个请求最多 20,000 步，等待和随后的一次检查不计入。

## 3. effect 与回执

| `effect.kind` | 主要字段 | 下一步的 `receipt` |
|---|---|---|
| `complete` | `files`（`file_id` 数组）、`result`，可选 `state`、`on_conflict` | 请求完成。`result` 按 `output_schema` 校验，文件必须由本请求生成。带 `state` 且修订冲突时不办结，见[写入和办结一起生效](#写入和办结一起生效) |
| `fail` | `message` | 请求以 `domain_service_rejected` 失败。`code` 不会传给调用方 |
| `continue` | 无 | `null`，用来拆分较长的计算 |
| `wait` | `seconds`，1–600 | 保持上一步的回执 |
| `file` | `name`，加 `content` 或 `content_base64` | `file_id` |
| `material` | `operation` 及该操作的参数 | 操作结果，生成的文件在 `output.file_id` |
| `business` | `operation`、`key` 等 | 读取为 `{ key, revision, data }`，写入为 `{ key, revision }` |
| `interaction` | `role`、`actions`、`data`、`schema` | `action`、`answer`、`role`、`interaction_id` |
| `workflow` | `operation`、`input` | 工作流状态，或 Agent 一轮的交付 |
| `call`、`observe`、`adopt`、`forward`、`cancel_call` | `call_key`、`call_revision` 等 | 子请求的 `status`、`interaction`，出错时有 `error_code`，采纳后含 `result` |
| `call`、`observe` 带 `calls` | `calls`（每项的字段与单个相同）、`until`（`all` 或 `first`） | `{ calls: [...] }`，按提交的顺序逐项给出 |
| `answer` | 同单个调用 | 仅开发 Host |
| `transaction` | `operation`、`key`、`units`、`payload`、`expires_at` | `{ kind: "transaction", items: [...] }` |

`material`、`business`、`workflow` 和 `transaction` 的 `operation` 必须先在契约中声明，见[业务建模与服务契约](modeling-and-catalog.md)。材料操作的参数和回执字段见[文档、图像与 Excel](../sdk/office-materials.md)。

### 在两种环境里都能运行

同一个处理器会在开发 Host 和集群里执行，以下写法两边都成立：

- 文件回执只读 `receipt.file_id`。开发 Host 的名称和摘要在回执顶层，集群放在 `receipt.output` 里。
- `file.content` 只写文本。JSON 先 `JSON.stringify`，二进制用 `content_base64`，单个不超过 16 MiB。
- 材料操作只用 `recognize` 和 `sheet_write`。
- `call` 固定写 `budget: 1`，不带文件，并写明 `interaction_mode`。
- 子请求失败时，父处理器收到 `status: "failed"` 和错误，由它决定改用别的结果、把 `call_revision` 加 1 再做一次，还是返回 `fail`。直接 `adopt` 失败的子请求，父请求以子请求的错误结束。
- 不使用 `answer` 和 `complete.publish_key`。
- 写入实体的 `data` 要符合实体 Schema。两端的 `state_put` 和 `complete.state` 都会校验，不符时步骤失败。
- 调用方必须看到的拒绝原因写进 `result`。带 `code` 的错误在两端都保留消息和 `handler_code`，没有 `code` 的异常只显示通用说明。

## 4. 保存数据与等人答复

下面的服务按编号登记卡片。编号已存在时询问提交人，写入时检查修订，避免覆盖别人的更新。示例用 `requester_id` 记录提交人。契约声明见[业务建模与服务契约](modeling-and-catalog.md)。

```js
const refuse = (code, message) => Object.assign(new Error(message), { code });

const load = (code) => ({ kind: "business", operation: "load", key: code });
const save = (input, requester, revision) => ({
  kind: "business",
  operation: "save",
  key: input.code,
  expected_revision: revision,
  data: { title: input.title, by: requester },
  on_conflict: "receipt",
});

function process({ input, state, receipt, requester_id }) {
  const phase = state?.phase ?? "start";
  if (phase === "start") return { state: { phase: "loaded" }, effect: load(input.code) };

  if (phase === "loaded") {
    if (receipt.revision === 0)
      return { state: { phase: "saved" }, effect: save(input, requester_id, 0) };
    return {
      state: { phase: "asked", revision: receipt.revision },
      effect: {
        kind: "interaction",
        role: "requester",
        actions: ["overwrite", "stop"],
        data: { message: `编号 ${input.code} 已登记为“${receipt.data.title}”，是否覆盖？` },
      },
    };
  }

  if (phase === "asked") {
    if (receipt.action === "stop") throw refuse("kept_existing", receipt.answer.note);
    return { state: { phase: "saved" }, effect: save(input, requester_id, state.revision) };
  }

  // 其他请求先写入了同一编号：重新读取后再决定。
  if (receipt.conflict) return { state: { phase: "loaded" }, effect: load(input.code) };
  return {
    state,
    effect: { kind: "complete", files: [], result: { code: input.code, revision: receipt.revision } },
  };
}

export const handlers = { "desk-demo.card.process": process };
```

- 没有记录时 `revision` 为 0、`data` 为 `null`。写入必须带读到的 `expected_revision`。不写 `on_conflict: "receipt"` 时，冲突会让这一步失败。
- `interaction.schema` 可以省略，平台使用契约中同一角色的 `answer_schema`。`mode` 为 `none` 的请求不能发起交互。
- 判断操作人只用 `requester_id`，输入里的姓名不能证明身份。
- 会签使用 `role: "approver"` 和 `quorum`（1–25）。批准达到人数后进入下一步，有人选择 `approve` 以外的动作则立即进入下一步。同一人只能决定一次，集群还要求签署人不是提交人。开发 Host 还要求 `data.file_id` 和 `data.sha256` 指向本请求生成的送审文件。

### 写入和办结一起生效

单独一步的写入在取消前就已经生效，写完编号再取消会留下空号。编号、台账这类交付了才算数的写入随 `complete` 提交：

```js
const finish = ({ day, number, revision, file }) => ({
  kind: "complete",
  files: [file],
  result: { number },
  state: [{ operation: "save", key: day, expected_revision: revision, data: { last: number } }],
  on_conflict: "receipt",
});

// 办结没有发生：别的请求先取了这个号。重新读取，换号后重新生成文件再办结。
if (state.phase === "finishing" && receipt.conflict)
  return { state: { ...state, phase: "loaded" }, effect: load(state.day) };
```

全部写入、文件、结果和办结一起生效，或者一样都不生效。字段、错误码和取消的先后见[服务接口](../design/reference/domain-service-api.md#写入和办结一起生效)。本地测试里把 `{ conflict: true, conflicts: [{ operation, key }] }` 作为 `complete` 之后的回执，`runService` 就会继续走重算的分支。

## 5. 调用其他服务

```js
const refuse = (code, message) => Object.assign(new Error(message), { code });
const grade = { call_key: "grade", call_revision: 1 };

function process({ input, state, receipt }) {
  if (!state)
    return {
      state: { phase: "called" },
      effect: {
        kind: "call",
        ...grade,
        service: "desk-demo.grade",
        version: 1,
        interaction_mode: "none",
        budget: 1,
        input: { amount: input.amount },
      },
    };
  if (state.phase === "adopted")
    return { state, effect: { kind: "complete", files: [], result: { level: receipt.result.level } } };
  if (receipt.status === "completed")
    return { state: { phase: "adopted" }, effect: { kind: "adopt", ...grade, files: [] } };
  if (["failed", "cancelled"].includes(receipt.status)) throw refuse("grade_failed", "分级没有完成");
  // 等待不产生新回执，醒来后重新观察。
  if (state.phase === "waiting")
    return { state: { phase: "called" }, effect: { kind: "observe", ...grade } };
  return { state: { phase: "waiting" }, effect: { kind: "wait", seconds: 1 } };
}

export const handlers = { "desk-demo.apply.process": process };
```

- `call` 登记子请求，`observe` 查看进展，`adopt` 采纳结果。必要的调用没有采纳时，父请求不能完成。
- 子服务提问时，带 `relay: true` 的待办可用 `forward` 转交给父请求的调用方，字段为子待办的 `interaction_id` 和 `revision`。
- 开发 Host 上，操作员用 `service.bind` 把依赖绑定到另一个项目中的内部服务。
- 一步可以同时发起几个子请求，见下面。
- 集群里，同包的内部服务由部署配置授权。子服务只能返回 `interaction`、`complete`、`fail`、`continue`、`wait`、`call`、`observe`、`forward`、`adopt`、`cancel_call`（不支持 `answer`、文件产出或外部事务）。
- 集群里的跨包调用只支持一层只读计算，子服务只能返回 `wait`、`continue`、`complete`、`fail`。完成后回执直接带 `result`，父服务不再 `adopt`。

### 同时发起几个子请求

```js
const one = (name) => ({ call_key: name, call_revision: 1, service: `desk-demo.${name}`, version: 1,
  interaction_mode: "none", budget: 1, input: {} });
return { state, effect: { kind: "call", calls: ["stock", "price", "credit"].map(one), until: "all" } };
```

- 子请求完成、失败、取消或等待人工交互，即视为产生结果。`until: "all"` 等待全部子请求，`"first"` 等待首个结果，处理器无需通过 `wait` 轮询。
- 每一项结果给出 `status`、`error_code`、`handler_code` 和 `error_message`，失败后的应对策略由父服务决定：使用其他结果、递增 `call_revision` 重试，或返回 `fail`。
- 不再需要的子请求用 `cancel_call` 终止（取消时若恰好已完成，已取消的条目不可再 `adopt`）。所有子请求均已终结且必要子请求全部采纳后，父请求方可完成。
- 集群里这些子请求由持有父请求租约的节点执行，处理器并发运行并占用 [`parallel_children`](../runtime/deployment.md) 槽位，无空闲槽位时串行执行。未被父请求等待的子请求会暂停，待父请求再次等待时继续。开发 Host 上各子请求独立推进，不受父请求状态阻塞。

完整示例见[订单核对包](../../tests/fixtures/order-check/services/decide/src/handler.mjs)。

## 6. Agent 与识别

服务步骤可以请一个 Agent 岗位完成一轮工作：契约声明 `effect: "workflow"` 的操作，处理器返回 `{ kind: "workflow", operation, input }`。在集群里，以及声明了 `execution_v1` 的服务在开发 Host 上，回执是 `{ round_id, delivery }`。`delivery` 已按契约里的 Spec 校验，不超过 64 KiB。处理器不能选择模型或工具，它们由部署方绑定，见[能力绑定](../runtime/capabilities.md)。

识别图片用 `material` 的 `recognize`。引擎由契约的 `ocr` 决定，集群可以按 `recognition` 的条件选择提供方，见 [OCR](../sdk/ocr.md)。图片和区域数量不限，平台负责分批。

## 外部业务事务

扣款、库存、发货等外部操作用 `transaction`。处理器只给出业务事实：业务键、数量、载荷和有效期。目标地址、凭据、审批和补偿来自签名的声明与部署配置。

SDK 的 `lib/transaction.mjs` 生成并检查这个 effect。服务代码不能导入 npm 包，需要把它放进共享库：

```bash
devdesk-domain add-shared transaction
cp "$DEVDESK_SDK/lib/transaction.mjs" shared/transaction/src/index.mjs
devdesk-domain add-service charge --shared transaction --title "收款"
```

再把 `shared/transaction/lib.json` 的 `exports` 改为 `["transaction"]`，并替换生成的 `shared/transaction/tests/index.test.mjs`，它测试的是模板里的示例函数。

```js
import { transaction } from "#shared/transaction";

const refuse = (code, message) => Object.assign(new Error(message), { code });

function process({ input, state, receipt }) {
  if (!state) {
    if (!input.order.trim()) throw refuse("missing_order", "缺少订单号");
    return {
      state: { phase: "charging" },
      effect: transaction("charge", {
        key: input.order,
        units: input.amount,
        expires_at: input.deadline,
        payload: { action: "charge", order: input.order, amount: input.amount },
      }),
    };
  }
  const [item] = receipt.items;
  return {
    state,
    effect: { kind: "complete", files: [], result: { order: input.order, amount: item.units } },
  };
}

export const handlers = { "pay-demo.charge.process": process };
```

- `key` 是业务键，同一笔业务始终用同一个值，不要加时间戳或随机数。`expires_at` 是 Unix 毫秒，从输入取得。
- 第二个参数可以是数组，表示一批独立的操作，最多 128 项，键互不相同。
- 登记后请求进入 `blocked`。每一项都有足额生效的证据后，处理器才收到回执，`items` 与提交的各项一一对应、顺序相同，每一项含 `key`、`units`、`receipt` 和 `result_digest`。这里的 `key` 是平台计算的标识，不是提交时的业务键，需要对应业务键时按顺序取。
- 契约的 `saga.on_refused` 为 `continue` 时，被拒的项带 `refused: true`，`units` 为 0，`receipt` 为 null，其余各项照常。后续批次只提交没有被拒的项，否则以 `incomplete_batch` 拒绝。没有声明或全部被拒时整单停止，处理器收不到回执。
- 开发 Host 没有外部出口，请求停在 `transaction_authorization_required`，只有本地库存原子组可以由操作员审批执行。
- `fixtures/` 可以回放事务，`receipts` 中写 `{ "items": [{ "units": 100 }] }`。回放使用与平台相同的登记规则：操作须已声明，业务键须与输入和载荷一致，批次形式、补偿字段和 Saga 总量须与契约相符，回执的项数和数量须与提交的相同。它不核对 `payload_schema`，也不检查是否过期。

声明字段、审批、查单和补偿见[业务事务](../runtime/transactions.md)。

## 7. 普通处理器

普通处理器用 `runtime.handlers` 声明 `input_schema` 和 `output_schema`，调用前后都按 Schema 校验：

```json
{
  "runtime": {
    "entry": "runtime/worker.mjs",
    "handlers": {
      "my-domain.order.validate": {
        "input_schema": { "$file": "schemas/validate-input.json" },
        "output_schema": { "$file": "schemas/validate-output.json" }
      }
    }
  }
}
```

`{"$file": "..."}` 相对包根目录解析，构建时展开，`schemas/` 不进入 ZIP。

### 读取项目数据

需要项目对象时声明 `core: "domain.entities"`，平台把数据放进第二个参数：

```json
{
  "core": "domain.entities",
  "entities": { "types": ["my-domain.stock-item:1"], "max_items": 200 }
}
```

处理器从 `core.entities` 读取，每项含 `id`、`type_ref`、`revision`、`relations`、`data` 和 `workflow` 摘要。用 `query.domain.invoke` 调用这类处理器必须带 `project_id`。按范围读取、分页和仓库快照见[内核 SDK 契约](../sdk/kernel-sdk.md)。服务处理器不要声明 `core`，跨请求数据用 `state_get` 和 `state_put`。

### 项目接入

`runtime.project_connection` 指定一个处理器，在 `domain.project.create` 带 `connection` 时校验并规范化接入参数，返回值保存为项目的 `connection`。校验不通过时抛出带 `code` 的错误。

### 领域工具

工作流步骤或 Agent 要调用处理器时，在 `catalog/tools/` 发布 `implementation: "domain"` 的工具：

- `qualified_name` 以 `<包 id>.` 开头，`handler` 是本包已声明的处理器。
- 工作流步骤写 `"executor": { "type": "tool", "tool_ref": "my-domain.order-validate:1" }`。
- Agent 侧要把工具加入 `capability` 的 `tools`。工具名是 `devdesk_` 加上把 `.` 换成 `_` 的 `qualified_name`，例如 `devdesk_my-domain_order-validate`。

### 证据门禁

工作流用 `operation_evidence` 在关键工具步骤或流程完成前调用验证器。声明格式见[内核 SDK 契约](../sdk/kernel-sdk.md)。验证器收到 `{ contract, operation, context, facts }`：

```js
"my-domain.order.authorize": ({ operation, facts }) => {
  if (!facts?.order_review?.human_confirmation)
    return { allowed: false, reason: "订单审核结论尚未经人工确认" };
  if (operation === "$completion" && !facts?.sales_order?.result?.sales_order_no)
    return { allowed: false, reason: "尚未生成销售订单" };
  return { allowed: true };
}
```

- 验证器必须由本包注册，不能声明 `core`，只能依据传入的封存事实。
- 不放行时正常返回 `allowed: false`，步骤阻塞并保留原因。事实不变时沿用上次裁决。
- 合法跳过的条件步骤不会出现在 `facts` 中，由验证器按业务规则判断。

## 8. 测试

- 服务处理器用 `fixtures/*.json` 回放，或在 `services/<服务>/tests/` 里导入 `@devdesk/domain-sdk/testing` 的 `loadService`、`runService`、`assertOutcome`。
- 普通处理器可以直接导入调用，或用引导模块单步运行，见 [Worker 运行时](../sdk/worker-runtime.md)。
- 在两步之间重新导入模块、对同一步调用两次，结果应当相同。

下一步：[测试与发布](testing-and-release.md)。
