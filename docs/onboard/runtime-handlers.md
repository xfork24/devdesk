# 处理器、工具与证据门禁

领域处理器（Domain Handler）是领域包中唯一由开发者编写的服务端逻辑。它以**纯计算、可复验、强沙箱隔离**的方式运行：Host 负责持久化、工作流调度、权限校验与外部操作，处理器只接收经 Schema 验证的 `input` 和内核按声明准备好的 `core` 事实，返回结构化 JSON 结果。

完整运行时规范参见 [Worker 运行时参考](../sdk/worker-runtime.md)。

---

## 开发前先查 L1

打开「基础组件 → Extended Tools」。按名称、方法或接口查找当前 Host 的通用服务和扩展。比如搜索 `pdf_merge` 可查看 PDF 合并操作，搜索 `engineering.git` 可核对扩展版本及输入。浏览目录不会改变项目授权。

对 OCR、表格或图片任务，先核对[文档操作与运行环境](../sdk/office-materials.md)。进入对应领域包、选定项目后再查看[识别方案](../sdk/ocr.md)。材料处理接口须由领域包显式声明，业务字段含义、异常决定和交付规则由领域包定义。

## 1. 编写 `runtime/worker.mjs`

### 纯 ESM 入口契约

在 `domain.json` 中 `runtime.entry` 必须匹配 `^runtime/.+[.](?:mjs|wasm)$`（ESM 通常为 `runtime/worker.mjs`）。包结构 v3 的源码写在 `services/<服务>/src/handler.mjs`，由 SDK 链接成单文件，处理器用 `entry` 指向 `services/<服务>/handler.mjs`，每个入口使用独立的 Worker，下列规则对每个入口分别适用。容器内真正启动的进程是内核提供的引导模块 `bootstrap.mjs`（挂载在 `/bootstrap.mjs`），它会读取 stdin 上的 JSON-RPC 请求、动态 `import("/entry.mjs")`、调用对应处理器并写回 stdout。

因此你的入口文件必须遵守以下规则：

1. **单文件零依赖**：容器只以只读方式挂载 `/bootstrap.mjs` 与 `/entry.mjs` 两个文件，**不能有相对路径 `import`、不能引用 `node_modules`、不能访问文件系统或网络**。
2. **只导出 `handlers` 表**：导出的键集合必须与 `domain.json` 中归属该入口的 `runtime.handlers` 键**完全一致**（激活时 Host 会执行 `describe` 握手核对，多一个或少一个都会拒绝激活）。
3. **不向 stdout 写日志**：不要在模块顶层或处理器内调用 `console.log`；所有返回值必须直接由函数返回（同步或 `async` 返回 Promise 均可）。

```js
// runtime/worker.mjs
function reject(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

export const handlers = {
  "my-domain.order.validate": (input, core) => {
    if (!input?.order?.order_number) {
      throw reject("invalid_order_structure", "订单缺少 order_number");
    }
    const stocks = (core?.entities ?? [])
      .filter((e) => e.type_ref === "my-domain.stock-item:1")
      .map((e) => e.data);
    return { valid: true, sku_count: stocks.length };
  },
};
```

### 业务拒绝 vs 运行故障

| 场景 | 处理器写法 | Host 返回错误码 | 调用方收到的信息 |
|---|---|---|---|
| **业务拒绝（带 `code`）** | `throw Object.assign(new Error("库存不足"), { code: "insufficient_stock" })` | `domain_handler_rejected` | `message` 保留；`data.context` 含 `{ handler, handler_code: "insufficient_stock" }`。`code` 必须匹配 `^[a-z][a-z0-9_]{0,63}$` |
| **处理器抛普通 Error** | `throw new Error("未预期分支")`（无合法 `code`） | `domain_handler_rejected` | `data.context.handler_code` 退化为 `"handler_failed"` |
| **模块加载/协议/沙箱失败** | 语法错误、未导出 `handlers`、内存超限、容器异常退出 | `domain_worker_failed` | 基础设施或包入口故障。激活握手超时报 `domain_worker_unavailable`，单次调用超时报 `needs_reconciliation`，Docker 未启动报 `docker_daemon_unavailable` |
| **证据门禁拒绝放行** | `return { allowed: false, reason: "质检未通过" }` | **正常返回（非错误）** | 步骤进入阻塞并记录 `reason`，事实未变前不重复调用验证器 |

> 处理器在调用前后都会由 Host 按声明的 `input_schema` 和 `output_schema` 做 JSON Schema 校验；返回结构不符合 `output_schema` 也会被拒绝。

---

## 2. 使用 `{"$file": "..."}` 拆分 Schema

处理器较多时，把所有 `input_schema` 和 `output_schema` 内联在 `domain.json` 会非常臃肿。SDK 支持用 `{"$file": "<相对包根目录路径>"}` 将 Schema 抽离到 `schemas/` 目录（参考 [`plugins/software-development/domain.json`](../../plugins/software-development/domain.json)）：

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

- 路径相对**领域包根目录**解析（与 `catalog/` 中相对当前源文件的 `*_file` 不同，注意区分）。
- `devdesk-domain check` / `build` 装配时会自动读取并展开为完整 JSON 写入 `manifest.json`，而 `schemas/` 目录本身不会冗余打入 ZIP。

---

## 3. 声明内核输入（`core`）与项目接入（`project_connection`）

Worker 没有磁盘和网络权限，所有需要读取项目数据的处理器都必须通过 `core` 字段向内核显式申请受控只读事实。

### `core: "domain.entities"`（L0 内核通用输入）

适用于任意领域包读取当前项目内的业务对象（例如以下假设的 `my-domain` 读取两类对象）：

```json
"my-domain.warehouse.allocate": {
  "core": "domain.entities",
  "entities": {
    "types": [
      "my-domain.stock-item:1",
      "my-domain.warehouse:1"
    ],
    "max_items": 200
  },
  "input_schema": { "...": "..." },
  "output_schema": { "...": "..." }
}
```

- `entities.types`：需要读取的对象类型修订列表（至少 1 项）。
- `entities.max_items`：每页最多返回条数（至少 1；不设总载荷上限）。
- 处理器中从 `core.entities` 读取对象数组，每项包含 `id`、`type_ref`、`revision`、`relations`、`data` 与 `workflow` 摘要。
- **前端/RPC 调用注意**：通过 `query.domain.invoke` 调用声明了 `core: "domain.entities"` 的处理器时，**必须传入 `project_id`**（详见 [Web 界面与非浏览器客户端](./web-and-clients.md)）。

### `core: "engineering.git.snapshot"` 与 `"engineering.git.head"`（L1 工程扩展）

仅当 `requires.extensions` 声明了 `"engineering.git/1"` 时可用：
- `engineering.git.head`：向处理器传入 `{"head": "<oid>"}`。
- `engineering.git.snapshot`：配合 `core_selection` 声明最多 16 个读取文件（`files`）和最多 8 组文件内容检索（`searches` 的 `glob` + `needles`），Host 按声明收集只读仓库快照后交给处理器（例如 `software-development.tests.discover`）。

### `runtime.project_connection`

当创建项目（`domain.project.create`）需要校验并规范化外部接入参数（如仓库地址、店铺外部编码、ERP 连接标识等）时，可在 `runtime.project_connection` 指定本包的一个处理器名：

```json
"runtime": {
  "entry": "runtime/worker.mjs",
  "project_connection": "my-domain.project.connect",
  "handlers": {
    "my-domain.project.connect": {
      "input_schema": { "$file": "schemas/connect-input.json" },
      "output_schema": { "$file": "schemas/connect-output.json" }
    }
  }
}
```

- 调用 `domain.project.create` 传入 `connection` 时，Host 先调用该处理器解析与校验，将返回值原样保存为项目的 `connection`（JSON 对象），前端可通过 `query.workspace` 读回。
- 校验不通过时抛出带 `code` 的错误即可拒绝建项目。
- 只有同时声明了 `engineering.git/1` 的包，内核工程部分才会进一步从 `connection` 中提取仓库与主分支并登记 Git 仓库。

---

## 4. 将处理器发布为领域工具（`implementation: "domain"`）

只声明在 `runtime.handlers` 中的处理器只能被 `query.domain.invoke`、扩展钩子或证据验证器调用。若要让**工作流 `tool` 步骤**或 **Agent** 直接调用你的处理器，需要在 `catalog/tools/` 中发布一条 `implementation: "domain"` 的工具源：

```json
{
  "type": "tool",
  "identity": "my-domain.order-validate",
  "revision": 1,
  "scope": "global",
  "name": "Order Validate",
  "data": {
    "qualified_name": "my-domain.order-validate",
    "implementation": "domain",
    "handler": "my-domain.order.validate",
    "input_schema": { "...": "..." },
    "output_schema": { "...": "..." }
  }
}
```

关键规则：
1. **命名空间与绑定校验**：`qualified_name` 必须以 `<domain-id>.` 开头，`handler` 必须是本包 `runtime.handlers` 中注册的处理器；`devdesk-domain check` 和 Host 安装都会校验。
2. **工作流工具步骤调用**：在工作流步骤中写 `"executor": { "type": "tool", "tool_ref": "my-domain.order-validate:1", ... }`。
3. **Agent 直接调用与命名规则**：将该工具修订加入某个 `capability` 的 `tools` 列表后，绑定该 Capability 的 Agent 在执行时即可直接调用。**Agent 侧看到的工具调用名为 `devdesk_` 加上把 `qualified_name` 中的点号 `.` 全部替换为下划线 `_`**（连字符 `-` 保持不变）：
   - `my-domain.order-validate` → `devdesk_my-domain_order-validate`
   - `my-domain.pricing.quote` → `devdesk_my-domain_pricing_quote`
   - 调用时经平台只读准入校验，在冻结工具锁中独立成类，由领域 Worker 沙箱执行。

---

## 5. 编写 `operation_evidence` 证据门禁验证器

工作流中的关键操作（例如「生成销售订单」「仓库交接」「发起签收」「合并 PR」）可以通过 `operation_evidence` 强制要求上游事实和人工确认全部满足，否则阻止工具执行或工作流完成。

### 工作流合同声明

```json
"operation_evidence": {
  "order-acceptance": {
    "verifier": "my-domain.order.authorize",
    "context": {
      "order_number": { "from": "input", "port": "order", "pointer": "/order_number" }
    },
    "sources": {
      "order_check": { "source": { "step": "validate", "port": "order_check", "pointer": "" } },
      "order_review": {
        "source": { "step": "review", "port": "order_review", "pointer": "" },
        "human_confirmation": true
      },
      "corrected_order": { "source": { "step": "review", "port": "corrected_order", "pointer": "" } },
      "sales_order": { "source": { "step": "accept", "port": "sales_order", "pointer": "" } }
    },
    "checks": {
      "my-domain.order-accept": ["order_check", "order_review", "corrected_order"],
      "$completion": ["order_check", "order_review", "corrected_order", "sales_order"]
    }
  }
}
```

### 验证器签名与硬性限制

- **输入签名**：`{ contract, operation, context, facts }`
  - `contract`：合同名（如 `"order-acceptance"`）。
  - `operation`：被守护的工具 `qualified_name`（步骤派发前触发）或 `"$completion"`（工作流完成前触发）。
  - `context`：按合同声明提取的上下文（来源可为 `owner`、`input`、`arguments` 或 `platform`）。
  - `facts`：内核封存的上游步骤产物映射，每项包含 `result`，若合同中标注了 `human_confirmation: true` 或 `platform_operation`，内核还会核对并附带真实确认/平台操作记录。
- **输出签名**：`{ allowed: boolean, reason?: string }`。
- **硬性限制（不能声明 `core`）**：验证器处理器**必须由同一领域包注册**，且**绝对不能声明 `core` 字段**（Host 安装时检查 `handler.core.is_none()`）。门禁裁决只能依赖内核封存并传入的 `{ contract, operation, context, facts }`，不能读取可能随时间漂移的外部对象状态，从而保证裁决可复验、可按事实摘要缓存。
- **条件步骤跳过**：如果 `sources` 指向某个带有 `condition` 且本次合法进入 `skipped` 的步骤，内核会自动豁免该事实的必需性并从 `facts` 中省略该键，验证器只需按业务规则判断（例如仅当 `tracking.result.has_exception === true` 时才要求 `facts.exception_report` 存在）。
- **事实摘要缓存**：同一批事实摘要不变时，Host 直接沿用上次裁决结果，不重复唤醒 Worker；只有上游返工或补充新证据导致事实变化后才会重新校验。

```js
"my-domain.order.authorize"(input) {
  const { operation, facts } = input || {};
  const review = facts?.order_review;
  if (!review?.human_confirmation) {
    return { allowed: false, reason: "订单审核结论尚未经人工确认" };
  }
  if (operation === "$completion" && !facts?.sales_order?.result?.sales_order_no) {
    return { allowed: false, reason: "尚未生成销售订单" };
  }
  return { allowed: true };
}
```

---

## 6. Docker 沙箱边界与本地单元测试

Host 按包摘要与入口复用受限 ESM Worker 容器。各项限制可通过 `GET /capabilities` 的 `worker` 字段读取：

| 限制项 | 0.6.0 默认值 | 开发者注意事项 |
|---|---|---|
| **基础镜像** | `node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f`（Node 24） | Host 使用 `--pull=never`，需预先 `docker pull "node@$worker_image"` |
| **内存** | `128 MiB`（`--memory=128m`） | 避免在处理器内构造超大字符串或深度拷贝巨型数组 |
| **CPU** | `1 CPU`（`--cpus=1`） | 保持算法时间复杂度可控 |
| **进程数** | `48 PIDs`（`--pids-limit=48`） | 禁止 `child_process` / Worker Threads 派生子进程 |
| **超时** | 单次 `invoke` 宿主侧 `15 秒`（激活 `describe` 握手 `45 秒`） | 新容器先按 45 秒时限完成握手，冷启动不计入 15 秒；逻辑计算应控制在毫秒级 |
| **网络与文件系统** | `--network=none`、`--read-only`、`--cap-drop=ALL`、`no-new-privileges` | 无临时目录写入权限；只读挂载 `/bootstrap.mjs` 与 `/entry.mjs` |

### 用 `bootstrap.mjs` 编写快速本地测试

开发阶段无需每次重建 ZIP 和重启容器，可直接用 Node + SDK 的 `worker/bootstrap.mjs` 驱动单元测试，模拟 `input` 与 `core` 注入（覆盖正常路径、业务拒绝错误码和门禁边界）：

```bash
# 从仓库根目录提取当前 SDK 生成的来件登记 Worker
export DEVDESK_SDK="$PWD/sdk/domain"
export FIXTURE="$(mktemp -d)"
python3 tests/fixtures/intake/build.py "$FIXTURE/fixture.zip"
unzip -p "$FIXTURE/fixture.zip" runtime/worker.mjs > "$FIXTURE/worker.mjs"
node --input-type=module <<'JS'
import { spawnSync } from "node:child_process";

const payload = {
  jsonrpc: "2.0",
  id: 1,
  method: "invoke",
  params: {
    handler: "intake-register.save",
    input: { title: "A", category: "normal", confirmed: true },
    core: {
      entities: [
        {
          id: "00000000-0000-4000-8000-000000000001",
          type_ref: "intake-register.letter:1",
          data: { title: "A" },
        },
      ],
    },
  },
};

const run = spawnSync(
  "node",
  [process.env.DEVDESK_SDK + "/worker/bootstrap.mjs", process.env.FIXTURE + "/worker.mjs"],
  { input: JSON.stringify(payload) + "\n", encoding: "utf8" },
);
console.log(run.stdout);
JS
```

验证完本地逻辑后，再打包导入本地 Host 跑一遍真实 Docker 沙箱冒烟，即可确保在只读禁网环境下表现完全一致。

接下来进入 **[Web 界面与非浏览器客户端](./web-and-clients.md)**，为你的业务对象和工作流构建工作台界面与跨端投影。
