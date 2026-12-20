# 领域包源码编写（domain-package-authoring）

你的仓库里没有 DevDesk 文档，也没有 SDK 副本。Host 会在合并后的提交上用自带 SDK 构建你的源码。构建或候选核验失败，交付就被打回。按本文逐步做，不要凭想象设计目录。

## 1. 先定位包根目录

- 包根目录 = `implementation_context.package_path`，缺省为 `.`（仓库根）。全部包文件都放在这个目录下，不得另建子目录套一层。
- 包根目录必须有名为 `domain.json` 的**普通文件**（不是符号链接）。不要写 `manifest.json`、`package.json` 之类的自定义清单代替它。`manifest.json` 由 SDK 构建时生成。
- 所有文件必须 `git add` 并提交，Host 只导出已提交的树。不要提交 `dist/`、`node_modules/`、`.env`。

## 2. 从已签契约取值

下表左列是契约字段，右列是模板里的占位符。模板中所有 `<...>` 都要替换为实际值。

| 契约字段 | 占位符 | 约束 |
|---|---|---|
| 委托的 `request_key` | `<request_key>` | `domain.json` 的 `id` 必须与它逐字相同 |
| `business_id` | `<business_id>` | 业务 `id`，小写字母开头，仅含 `a-z0-9_-` |
| `service` | `<service>` | 必须以 `<request_key>.` 开头 |
| `version` | `<version>` | 正整数，不加引号；包自身 `version` 是字符串如 `"0.1.0"`，两者不同 |
| `delivery_modes` | `<delivery_modes>` | 如 `["none"]` 或 `["none","interactive"]`，必须与契约完全相同 |
| `acceptance_criteria` | 服务块等字段 | 见下方“验收标准”，委托方构建和候选核验都按它 |
| 业务名称 | `<业务标题>` | 非空文本 |
| `frontend` | 决定第 5 节 | `workbench`/`internal` 要 `entry`，`headless`/`external` 不得有 |

`inputs`/`outputs` 契约要改写成 `input_schema`/`output_schema`（JSON Schema），并让 worker 的返回值满足 `output_schema`。

### 验收标准（facts.acceptance_criteria）

委托里随需求描述一起给出**验收标准**，在任务说明的 `facts.acceptance_criteria` 里。它由 Host 按已签契约写出，不可更改。委托方构建时和你交付前的候选核验，都按它验收：你交付的包满足它，委托方就通过并继续往下走。包里写的不能少于，也不能多于它。

| 验收标准字段 | 包里怎么写 |
|---|---|
| `package_id` | `domain.json` 的顶层 `id` |
| `business` | `businesses[]` 中有这个 `id` 的业务，列出该服务；`entry` 为 `required` 时有 `ui/` 入口，为 `none` 时不写 `entry` |
| `service.id`、`service.version` | `services[]` 中对应的服务；验收标准里的 `"handler":"string"` 表示 `handler` 写成字符串（运行时处理器名），`"internal":false` 表示 `internal` 不得为 `true`（写 `false` 或不写均可） |
| `service.modes` | 服务的 `modes`，集合相同 |
| `service.input_schema`、`service.output_schema` | 原样写入同名字段（`description`、`title`、`$comment`、`examples` 不参与比对，`required` 顺序无关） |
| `service.materials`、`service.dependencies` | 原样写入；验收标准里是空数组就不写 |
| `service.operations`、`service.resources` | 原样写入；验收标准里是 `null` 就不写 |
| `service.min_files`、`service.max_files` | 原样写入整数（没有上限）。`max_files` 不写则 Host 不接收任何文件 |
| `service.interactions` | 原样写入服务的 `interactions`（交互协议）。worker 按它发起交互：同一 `role`、同样的 `actions`，答复按 `answer_schema` 解析；验收用例的 `responses` 就按它作答 |
| `requires_rpc` | `requires.rpc`，集合相同 |
| `first_package` | 首次交付才有：只有一个业务、只有这一个服务，`has_ui` 为 `first_package.has_ui` |
| `unchanged_services` | 修改已有包时才有（R10）：基线包（`baseline_digest`）里除 `changed` 列出的服务以外，每个服务都必须原样保留：`services[]` 里的条目逐字不变；它若有自己的模块（`runtime.handlers.<处理器>.entry` 指向 `services/<服务>/handler.mjs`），该文件逐字节不变。不得删除这些服务 |

把 `facts.acceptance_criteria.service` 存成仓库外的 JSON 文件（例如 `/tmp/service_schema.json`，字段 `input_schema`、`output_schema`、`materials`、`dependencies`、`operations`、`resources`、`min_files`、`max_files`、`interactions` 取自它），第 7 节的自检脚本会逐项比对。

### 验收用例（facts.acceptance_criteria.verification）

验收标准里的 `verification.cases` 是这次交付的验收测试（正例、反例、回归，以及首单 `first`）。交付前的候选核验会把你的包装进一个隔离 Host，逐条提交这些用例；委托方构建时也跑同一组用例：

- 正例：服务必须成功完成，`result` 中 `expected` 列出的每个字段逐字相等。
- 反例：服务必须失败，错误信息必须**包含**该用例的 `reason` 原文，且不产出结果和最终文件。
- 首单：与首单输入相同的正例，产出必须与 `first.expected` 一致。

任一用例不过，候选被拒，交付不会被回报。所以写 `tests/service.test.mjs` 时，把每条公开用例都写成一个测试（输入照抄，正例断言 `expected` 字段，反例断言错误信息包含 `reason`），本地全部通过再提交。验收标准之外不会有别的验收；留验用例不决定这次交付是否合格。

## 3. 必备文件

- `domain.json`（清单源）
- `runtime/worker.mjs`（处理器，单文件，零依赖）
- `tests/*.test.mjs`（node:test 测试；`exclude` 让它不进 ZIP）
- 一个服务一个目录时：`services/<服务短名>/handler.mjs` 和 `services/<服务短名>/tests/`（见下）
- 仅当 frontend 为 workbench/internal：`ui/contributions.json`、`ui/web/service.mjs`

不要在 `domain.json` 里写 `format`、`domain_protocol`、`files`、`source`（SDK 与 Host 会写入），不要写 `requires.handlers`。

### 一个服务一个目录

包里有两个及以上服务，或修改已有包时，每个服务放在自己的目录里，这样一次只改一个服务：

```
services/<服务短名>/handler.mjs      # 该服务的处理器模块：单文件、零依赖，导出 handlers，只含本服务的处理器
services/<服务短名>/tests/*.test.mjs  # 该服务的测试（SDK test 会运行，不进 ZIP）
```

`domain.json` 里给该服务的处理器写 `"entry": "services/<服务短名>/handler.mjs"`（`runtime.handlers.<处理器>.entry`）；`runtime.entry` 仍是 `runtime/worker.mjs`，只放没有独立目录的处理器（可以是空的 `export const handlers = {};`）。每个模块在自己的 worker 里运行，一个服务出错不影响另一个；模块之间不能互相 import，也没有共享状态。

修改已有包时（`facts.acceptance_criteria.unchanged_services` 存在）：只改 `changed` 列出的服务的目录和它在 `domain.json` 里的条目，别的服务的目录、`services[]` 条目和处理器声明一律不动。旧包是单文件 `runtime/worker.mjs` 时，可以把要改的服务搬进 `services/<服务短名>/handler.mjs`；未改的服务留在 `runtime/worker.mjs` 里时只检查它的 `services[]` 条目，所以 `runtime/worker.mjs` 里它们的代码也不要改。

### 仓库里已经有旧包时

基线仓库可能已有另一次交付的包（旧的顶层 `id`、旧的处理器名）。已签的 `request_key` 才是这次包的 `id`，Host 的包校验对**整个 `runtime.handlers`** 按这个 `id` 检查：

- `runtime.handlers` 的**每一个键**（包括旧包遗留、“留着回滚/兼容”的键）都必须以 `<request_key>.` 开头。任何不以它开头的键都会让候选核验失败（`candidate_check_failed`），交付被打回，重试也无法通过。
- 所以迁移旧包时：把旧处理器改名到 `<request_key>.` 下，或直接删除，并同步 `services[].handler`、`worker.mjs` 的 `handlers` 和测试。不要保留旧命名空间的处理器，也不要为“回滚”保留它们；回滚靠 Git，不靠兼容键。
- 旧的顶层 `id`、`businesses[].id`、`ui` 绑定同理：`domain.json` 顶层 `id` 必须改成 `<request_key>`，业务和 UI 贡献标识要和已签契约一致，不能沿用旧值。

## 4. 模板（已用 SDK 的 check、test、build 验证通过）

**`domain.json`**

```json
{
  "id": "<request_key>",
  "version": "0.1.0",
  "exclude": ["tests"],
  "workbench": false,
  "businesses": [{
    "id": "<business_id>",
    "title": "<业务标题>",
    "entry": "ui/web/service.mjs",
    "services": [{ "id": "<service>", "version": <version> }]
  }],
  "services": [{
    "id": "<service>",
    "version": <version>,
    "title": "<业务标题>提交",
    "handler": "<service>.process",
    "modes": <delivery_modes>,
    "input_schema": {
      "type": "object", "required": ["site", "count"], "additionalProperties": false,
      "properties": { "site": { "type": "string", "minLength": 1 }, "count": { "type": "integer", "minimum": 0 } }
    },
    "output_schema": {
      "type": "object", "required": ["site", "count"], "additionalProperties": false,
      "properties": { "site": { "type": "string" }, "count": { "type": "integer" } }
    }
  }],
  "runtime": {
    "entry": "runtime/worker.mjs",
    "handlers": { "<service>.process": {} }
  },
  "requires": { "rpc": ["query.workspace"] },
  "ui": {
    "contributions": "ui/contributions.json",
    "targets": [{
      "renderer": "web.react", "sdk": 1, "isolation": "iframe",
      "bindings": [{ "contribution": "<request_key>.<business_id>", "entry": "ui/web/service.mjs", "export": "Workbench", "home": true }]
    }]
  }
}
```

要点：`services[].handler` 必须是字符串并登记在 `runtime.handlers`，该登记项写 `{}`，**不要加 input_schema**（Host 传给它的是整个请求对象）。`internal` 不得为 `true`。`businesses[].services` 必须列出已签服务。

**`runtime/worker.mjs`**

```js
// Host 每步传入 { request_id, mode, input, files, state, receipt }，须返回 { state, effect }。
const fail = (code, message) => ({ state: null, effect: { kind: "fail", code, message } });

function handle({ input }) {
  if (typeof input?.site !== "string" || !input.site.trim()) return fail("missing_site", "site 不能为空");
  return { state: null, effect: { kind: "complete", files: [], result: { site: input.site, count: input.count } } };
}

export const handlers = { "<service>.process": handle };
```

带交互和交付文件的完整顺序（`mode` 为 `interactive`）：

```js
function handle({ input, files, state, receipt }) {
  if (!state) return { state: { stage: "verify" }, effect: { kind: "interaction", role: "reviewer", actions: ["confirm"], data: { /* 待确认值 */ }, schema: ANSWER_SCHEMA } };
  if (state.stage === "verify") {
    const bytes = buildReport(receipt.answer);            // Uint8Array
    return { state: { stage: "file", result: summary(receipt.answer) }, effect: { kind: "file", name: "report.xlsx", content_base64: toBase64(bytes) } };
  }
  return { state: null, effect: { kind: "complete", files: [receipt.file_id], result: state.result } };
}
```

规则：
- 只 `export const handlers`，键集合必须与 `runtime.handlers` 完全相同；不要 `import`、不要联网、不要读写文件、不要 `console.log`。
- 每步返回 `{state, effect}`。`effect.kind` 取 `complete`（必带 `files` 数组和符合 `output_schema` 的 `result`）、`fail`（带稳定 `code` 和 `message`）、`interaction`、`file`、`wait`、`continue`。
- **交付文件分两步**。worker 没有文件系统，文件由 Host 保存：
  1. 先返回 `{state:{...记住进度}, effect:{kind:"file", name:"<文件名>", content_base64:"<字节的 base64>"}}`。二进制文件（xlsx、图片）必须用 `content_base64`；纯文本也可以用 `content:"<文本>"`（按 UTF-8 写入）。
  2. Host 保存后再调一次 handler，这次的 `receipt.file_id` 就是该文件的 id。这时返回 `{kind:"complete", files:[receipt.file_id], result:{...}}`。
  `complete.files` 只能写这样得到的 `file_id`，**不能**放 `{name, content}` 之类的文件对象，否则 Host 以 `domain_service_protocol` 拒绝。多个文件就重复第 1 步，把每次的 `receipt.file_id` 记进 `state`。不交付文件时写 `files: []`。
- 本地测试要按两步协议模拟 Host：第一次调用断言得到 `file` 效果，再带 `receipt:{file_id:"f1"}` 调第二次，断言 `complete.files` 等于 `["f1"]`。
- 声明了 `interactive` 模式时，首步（`state` 为空）返回 `{state:{stage:"verify"}, effect:{kind:"interaction", role:"reviewer", actions:["confirm"], data:{...}, schema:{type:"object"}}}`。收到 `receipt.action === "confirm"` 后再返回 `complete`。`mode` 为 `none` 时直接 `complete`。

## 5. 前端

**frontend 为 `workbench` 或 `internal`**：业务必须有 `entry`，指向 `ui/` 下已提交的预构建 ES 模块；同一路径必须出现在 `ui.targets[].bindings[].entry`；`bindings[].export` 必须是该模块导出的组件名；`home: true` 只设一处。再加两个文件：

**`ui/contributions.json`**

```json
[{ "id": "<request_key>.<business_id>", "title": "<业务标题>", "kind": "collection",
   "context": "project", "projection": true, "query": "query.workspace", "fields": [] }]
```

**`ui/web/service.mjs`**

```js
import { createElement as h, useDomain, useState } from "/assets/devdesk-ui.mjs";

export function Workbench() {
  const { project, request } = useDomain();
  const [text, setText] = useState('{"site":"A区","count":1}');
  const [out, setOut] = useState("");
  if (!project.id) return h("p", null, "请先选择项目。");
  const submit = () =>
    request("service.submit", {
      project_id: project.id, service: "<service>", version: <version>,
      request_key: crypto.randomUUID(), input: JSON.parse(text), files: [],
    }).then((r) => setOut(JSON.stringify(r)), (e) => setOut(String(e.message ?? e)));
  return h("section", null, h("h2", null, "<业务标题>"),
    h("textarea", { value: text, onChange: (e) => setText(e.target.value) }),
    h("button", { onClick: submit }, "提交"), h("pre", null, out));
}
```

页面只能从 `/assets/devdesk-ui.mjs` 导入，不引用 `node_modules`，不联网，不用 TSX 源码（只提交可直接运行的 `.mjs`）。保留 `"workbench": false` 和 `requires.rpc`。

**frontend 为 `headless` 或 `external`**：业务**不得有 `entry`**。从模板中删除三处：`businesses[].entry`、顶层 `ui`、顶层 `requires`，并且不建 `ui/` 目录。其余不变。

## 6. 测试

写 `tests/service.test.mjs`（见下），用 `node:test` 和 `node:assert/strict`，只从 `../runtime/worker.mjs` 导入。至少一个正例（检查 `effect.kind === "complete"` 和 `result`）、一个反例（检查 `fail` 与 `code`）。契约的每条异常说明都要有对应反例。

**`tests/service.test.mjs`**

```js
import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../runtime/worker.mjs";

const run = handlers["<service>.process"];

test("正例", () => {
  const { effect } = run({ mode: "none", input: { site: "A区", count: 3 } });
  assert.equal(effect.kind, "complete");
  assert.deepEqual(effect.result, { site: "A区", count: 3 });
});

test("反例：缺 site", () => {
  const { effect } = run({ mode: "none", input: { site: " ", count: 3 } });
  assert.deepEqual([effect.kind, effect.code], ["fail", "missing_site"]);
});
```

## 7. 离线自检（交付前必须跑）

1. 在包根目录运行 `node --test`，必须全部通过。
   有 `services/*/tests/` 时它们也要通过（`devdesk-domain test .` 会一起运行）。修改已有包时，用 `git diff --stat <基线提交>` 确认改动只在 `changed` 服务的目录和它自己的 `domain.json` 条目里（R10）。
2. 找 SDK：环境变量 `DEVDESK_SDK` 指向 SDK 目录，则用 `node "$DEVDESK_SDK/cli/devdesk-domain.mjs"`；若 `devdesk-domain` 在 PATH 上则直接用它。可用时依次运行 `check .`、`test .`、`build . --out /tmp/pkg.zip`，都要 exit 0。`check` 需要装有 `jsonschema` 的 python3（`DEVDESK_PYTHON`）。
3. 两者都没有时，明确说明“SDK 不可用，未运行 check/build”，并保存下面的脚本为 `/tmp/selfcheck.mjs`（放在仓库外），运行 `node /tmp/selfcheck.mjs . <request_key> <business_id> <service> <version> <delivery_modes 逗号分隔> <frontend> /tmp/service_schema.json`，必须输出 `SELFCHECK OK`。它按 Host 候选核验的规则检查，不能代替 SDK 的 `check`。

```js
// 用法: node selfcheck.mjs <包目录> <request_key> <business_id> <service> <version> <modes,逗号分隔> <frontend> [验收标准 service.json 路径]
import { lstatSync, existsSync, readFileSync } from "node:fs";
const [dir, id, biz, svc, ver, modes, fe, schemaFile] = process.argv.slice(2), bad = [];
const need = (ok, msg) => ok || bad.push("FAIL " + msg);
need(lstatSync(`${dir}/domain.json`, { throwIfNoEntry: false })?.isFile(), "domain.json 必须是普通文件");
const m = JSON.parse(readFileSync(`${dir}/domain.json`, "utf8"));
const ref = (x) => x.id === svc && x.version === +ver;
const s = m.services?.find(ref), b = m.businesses?.find((x) => x.id === biz);
need(m.id === id && typeof m.version === "string", "id 必须等于 request_key，且有 version");
need(s?.id.startsWith(id + ".") && s.internal !== true, "services[] 缺已签服务，或 id 前缀错/internal");
need(typeof s?.handler === "string" && s.handler in (m.runtime?.handlers ?? {}), "handler 须为字符串并登记在 runtime.handlers");
const keys = Object.keys(m.runtime?.handlers ?? {});
need(keys.length > 0, "runtime.handlers 不能为空");
for (const k of keys) need(/^[a-z0-9][a-z0-9_.-]*$/.test(k) && k.startsWith(id + "."), `处理器 ${k} 必须以 ${id}. 开头（旧包遗留的键也一样，改名或删除）`);
need(typeof m.runtime?.entry === "string" && /^runtime\/.+\.(mjs|wasm)$/.test(m.runtime.entry) && existsSync(`${dir}/${m.runtime.entry}`), "runtime.entry 须在 runtime/ 下、是 .mjs 或 .wasm 且文件存在");
for (const x of m.services ?? []) need(x.id.startsWith(id + "."), `服务 ${x.id} 必须以 ${id}. 开头`);
need(s && [...s.modes].sort() + "" === modes.split(",").sort() + "", "modes 必须与 delivery_modes 完全相同");
need(b?.services?.some(ref), "businesses[] 缺已签业务或未列出该服务");
if (["headless", "external"].includes(fe)) need(b && b.entry == null, "headless/external 业务不得有 entry");
else need(b?.entry?.startsWith("ui/") && existsSync(`${dir}/${b.entry}`), "workbench/internal 的 entry 须指向已存在的 ui/ 文件");
need(!existsSync(`${dir}/manifest.json`), "不要手写 manifest.json");
// 服务块逐项等于验收标准里的服务字段
const canon = (v) => JSON.stringify(v, (_, x) => x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, x[k]])) : x);
const same = (a, b) => canon([...(a ?? [])].map(canon).sort()) === canon([...(b ?? [])].map(canon).sort());
const DROP = ["description", "title", "$comment", "examples"], NAMED = ["properties", "patternProperties", "$defs", "definitions", "dependentSchemas"];
const SUB = ["items", "additionalProperties", "contains", "not", "if", "then", "else", "propertyNames", "unevaluatedProperties", "unevaluatedItems"], LIST = ["allOf", "anyOf", "oneOf", "prefixItems"];
const norm = (v, node = true) => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return v;
  const out = {};
  for (const [k, x] of Object.entries(v)) {
    if (!node) { out[k] = norm(x, true); continue; }
    if (DROP.includes(k)) continue;
    out[k] = NAMED.includes(k) ? norm(x, false) : SUB.includes(k) ? norm(x, true) : LIST.includes(k) && Array.isArray(x) ? x.map((i) => norm(i, true))
      : k === "required" && Array.isArray(x) && x.every((i) => typeof i === "string") ? [...x].sort() : x;
  }
  return out;
};
if (schemaFile) {
  const f = JSON.parse(readFileSync(schemaFile, "utf8"));
  for (const k of ["input_schema", "output_schema"]) need(s && canon(norm(f[k])) === canon(norm(s[k])), `服务块 ${k} 必须等于验收标准 service.${k}`);
  for (const k of ["materials", "dependencies"]) need(s && same(f[k], s[k]), `服务块 ${k} 必须等于验收标准 service.${k}（契约有就写，没有就不写）`);
  for (const k of ["operations", "resources"]) need(s && canon(f[k] ?? null) === canon(s[k] ?? null), `服务块 ${k} 必须等于验收标准 service.${k}`);
  for (const k of ["min_files", "max_files"]) need(s && (f[k] ?? 0) === (s[k] ?? 0), `服务块 ${k} 必须等于验收标准 service.${k}（缺省按 0）`);
  need(s && canon(f.interactions ?? null) === canon(s.interactions ?? null), "服务块 interactions 必须等于验收标准 service.interactions");
}
console.log(bad.join("\n") || "SELFCHECK OK"); process.exit(bad.length ? 1 : 0);
```

`check` 通过不等于候选通过：它不核对 `modes`、业务归属、`entry` 是否为空、处理器名的 `<request_key>.` 前缀，也不核对服务块与验收标准是否一致，这些由上面的表和自检脚本保证。自检脚本与 Host 候选核验使用同一组规则；两者不一致时以 Host 为准，并把差异写进交付说明。

## 8. 禁止事项

- 不要自创清单（`manifest.json`、`package.json`、`plugin.json`），不要把包放进未被 `package_path` 指定的子目录。
- 不要改服务 `id`、`version`、`delivery_modes`、业务 `id`，不要增减 `modes`：它们是已签契约。要改就退回定义阶段。
- 不要联网，不要读取或写入密钥、令牌、`.env`；worker 里没有文件和网络权限。
- 不要用原型、手工 ZIP 或提交 `dist/` 代替源码；构建由 Host 执行。
- 不要把测试数据、内部评审或留验答案写进包。


## 统一服务页面与服务能力（实现每个领域服务时必须满足）

平台用**统一服务页面**呈现每个服务（规范见 docs/design/reference/service-page.md），页面完全由服务契约和服务输出驱动。你不开发页面：签了 workbench/internal 时运行 `devdesk-domain service-page <包目录>` 生成标准页面（不得手写或修改）；只有委托里明确签了 `ui.slots` 区块时，才在包内实现那一个界面贡献。页面能否好用，取决于服务是否按下列约定提供数据——委托请求会逐项写明，逐项实现并写成测试：

1. **调用平台能力，不自己实现**：委托里 `service_schema.materials` 授权了哪些材料处理操作，就通过 `{kind:"material", operation:"<操作>", materials:[输入文件 file_id], ...}` 效果调用；结果在下一步的 `receipt` 里。OCR 用 `recognize`：传 `regions:[{key:"<字段>", rect:[x,y,w,h]}]`（相对图片宽高 0–1，每张图 1–12 个区域，每次最多 32 张图，图多时分批），回执里每个区域有 `text`、`confidence`（0–1，可能为空）。worker 沙箱没有网络和模型，严禁自带或模拟识别引擎。
2. **识别值的置信度与框**：每个字段输出置信度，并把该字段的区域作为 `box:{x,y,w,h}`、所在图片序号 `file` 一起输出；置信度为空按需人工确认处理。
3. **自动接纳与复核**：按委托写的阈值自动接纳高置信值；只把不超过阈值或识别不出的值放进交互；全部高置信时直接 `complete`，不发起交互。
4. **交互数据**：交互 `data` 给出 `rows`（各行当前值）、`keys`（待确认格 `{key:"<行号>:<字段>", current, confidence, box, file}`）、`cells`（全部格的置信度与框）和 `prefill`（符合 `answer_schema` 的预填答复，例如 `{"values":{"1:pile_id_1":"TTF3-21940"}}`）。
5. **结果**：表格类结果用对象数组；置信度列表元素为 `{row, field, confidence, box, file}`；每行的待复核等标记用字段名列表；交付文件按两步文件协议（`file` 效果 `content_base64` → `receipt.file_id` → `complete.files`）。委托写了 `ui`（列名 `labels`、显示字段 `fields`、上传类型 `files.accept`）就原样写进服务的 `ui`。
6. **跨请求的业务状态**（序号、撤销、历史批次）：通过服务 `operations` 声明的领域实体读写持久化，**不得放在模块级变量或 worker 内存**（进程会被回收，状态会丢）。
7. **本地测试**：按上面的数据约定断言输出（置信度、框、待确认格只含低置信值、全部高置信时不发起交互、连续两次提交的跨请求规则）。
