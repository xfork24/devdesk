// @devdesk/domain-sdk/testing：按 Host 的 service_step 协议逐步调用一个服务，并按 Host 的
// 规则校验每一步的 effect。包里的测试只导入这里，不各自实现一套“假 Host”。
//
//   import { loadService, runService, runPackageFixtures } from "@devdesk/domain-sdk/testing";
//   const svc = await loadService(packageDir, "report");          // services/report/
//   const run = await runService(svc, { input, receipts: [{ file_id: "f1" }] });
//   assert.equal(run.last.effect.kind, "complete");
//
// 处理器收到的参数与 Host 相同。使用跨请求状态的服务另有 requester_id 与 created_at。
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { bundleServices, mergeServices } from "./lib/layout.mjs";
import { completionStateProblems, conflicted } from "./lib/completion-state.mjs";
import { callProblems } from "./lib/material-operations.mjs";
import { receiptProblems } from "./lib/material-receipts.mjs";
export { materialDesk } from "./lib/material-desk.mjs";

// Host 认识的 effect 种类（crates/host/src/services/runner.rs 的 advance）。
export const EFFECT_KINDS = [
  "complete", "fail", "interaction", "file", "material", "wait", "continue",
  "business", "workflow", "transaction", "call", "observe", "adopt", "cancel_call", "answer", "forward",
];
const INTERACTION_ROLES = ["requester", "reviewer", "approver", "developer_authorizer", "release_approver"];
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const TERMINAL = new Set(["complete", "fail"]);
const MAX_STEPS = 20000;
const toPath = (where) => (where instanceof URL || String(where).startsWith("file:") ? fileURLToPath(where) : path.resolve(String(where)));
const readJson = (file) => JSON.parse(readFileSync(file, "utf8"));

// 加载 services/<目录>/ 的服务。bundled 为 true 时先按构建规则链接成单文件再导入，
// 与 Host 运行的字节相同；默认直接导入源码，便于看覆盖率和报错位置。
export async function loadService(packageDir, name, { bundled = false } = {}) {
  const root = toPath(packageDir);
  const declared = readJson(path.join(root, "domain.json"));
  const short = name.startsWith(`${declared.id}.`) ? name.slice(declared.id.length + 1) : name;
  const { dirs, libs, declared: merged } = mergeServices(root, declared);
  const dir = dirs.find((item) => item.name === short);
  if (!dir) throw new Error(`没有服务目录 services/${short}/`);
  if (!dir.source) throw new Error(`services/${short}/ 没有 src/handler.mjs`);
  let module;
  if (bundled) {
    const { files } = bundleServices(root, [dir], libs);
    const temporary = mkdtempSync(path.join(os.tmpdir(), "devdesk-testing-"));
    try {
      const file = path.join(temporary, "entry.mjs");
      writeFileSync(file, files.get(dir.entry));
      module = await import(pathToFileURL(file).href);
    } finally {
      rmSync(temporary, { recursive: true, force: true });
    }
  } else module = await import(pathToFileURL(dir.source).href);
  const contract = dir.contract ?? null;
  const handlerName = contract?.handler ??
    Object.entries(merged.runtime?.handlers ?? {}).find(([, body]) => body?.entry === dir.entry)?.[0];
  const handler = module.handlers?.[handlerName];
  if (typeof handler !== "function") throw new Error(`services/${short}/src/handler.mjs 没有导出处理器 ${handlerName}`);
  return { root, directory: dir.where, contract, handlerName, handler, handlers: module.handlers };
}

// 记录复核页只允许修改待确认格列表里的格，按 key 定位（Host 的 page_data::check_prompt 用同一条规则）。
function pendingCellProblems(data, page) {
  const list = (name) => (Array.isArray(data?.[name]) ? data[name] : []);
  // cells 也用来放全部格：其中没有一项带 key 而 keys 存在时，待确认格就是 keys。
  const own = page?.cells ?? "keys";
  const name = list(own).some((cell) => typeof cell?.key === "string") || !Array.isArray(data?.keys) ? own : "keys";
  const listed = page?.view === "records" ? list(name) : [];
  const at = listed.findIndex((cell) => typeof cell?.key !== "string");
  return at < 0 ? [] : [`契约 ui.interaction.cells 指定 data.${name} 是待确认格列表，每项须有 key（"行号:字段"）和 current，第 ${at + 1} 项没有 key。只把待确认的格放进 data.${name}`];
}

const ITEM_FIELDS = ["key", "payload", "units", "expires_at"];
const positive = (value) => Number.isSafeInteger(value) && value > 0;
// JSON Pointer 取值，路径不存在时为 undefined。
const at = (value, pointer) => pointer.split("/").slice(1)
  .reduce((found, part) => found?.[part.replaceAll("~1", "/").replaceAll("~0", "~")], value);

// 一项事务的字段，以及它与声明、冻结输入的对应关系。
function itemProblems(item, rule, input) {
  if (!isObject(item)) return ["须为对象"];
  const problems = Object.keys(item).filter((name) => !ITEM_FIELDS.includes(name)).map((name) => `不接受字段 ${name}`);
  const need = (ok, message) => ok || problems.push(message);
  const { key, payload, units, expires_at } = item;
  need(typeof key === "string" && key.trim() === key && key.length > 0 && Buffer.byteLength(key) <= 256
    && !/\p{Cc}/u.test(key), "key 须为 1 到 256 字节的文本，首尾没有空格，不含控制字符");
  need(positive(units), "units 须为正整数");
  need(positive(expires_at), "expires_at 须为 Unix 毫秒的正整数");
  need(isObject(payload), "payload 须为对象");
  if (problems.length) return problems;
  const { business_key: source, compensation: undo, saga, batch } = rule ?? {};
  if (source) {
    const admitted = at(input, source.input_pointer);
    need(batch === "independent" ? Array.isArray(admitted) && admitted.includes(key) : admitted === key,
      `业务键 ${key} 与输入的 ${source.input_pointer} 不一致`);
    need(at(payload, source.payload_pointer) === key, `业务键 ${key} 与载荷的 ${source.payload_pointer} 不一致`);
  }
  for (const name of undo?.copy_fields ?? []) need(payload[name] != null, `补偿需要 payload.${name}`);
  need(!undo || payload[undo.units_field] === units, `补偿要求 payload.${undo?.units_field} 等于 units`);
  if (saga) {
    need(payload.action === saga.action, `payload.action 须为声明的 ${saga.action}`);
    need(payload.amount === undefined || payload.amount === units, "payload.amount 须等于 units");
  }
  return problems;
}

// 与 Host 登记事务时的规则相同（crates/core/src/service_binding.rs 的 plans）。
function transactionProblems({ kind, operation, ...facts }, contract, input) {
  const rule = contract?.transactions?.[operation];
  if (contract && !rule) return [`服务契约没有声明事务操作 ${operation}`];
  const batch = rule ? rule.batch === "independent" : "items" in facts;
  if (!batch) return "items" in facts
    ? ["契约没有声明 batch 为 independent，不能提交 items"] : itemProblems(facts, rule, input);
  const { items } = facts;
  if (!Array.isArray(items) || Object.keys(facts).length !== 1)
    return ["契约声明 batch 为 independent，只能提交 operation 和 items"];
  if (items.length < 1 || items.length > 128) return ["items 须有 1 到 128 项"];
  const problems = items.flatMap((item, i) => itemProblems(item, rule, input).map((text) => `第 ${i + 1} 项：${text}`));
  if (new Set(items.map((item) => item?.key)).size !== items.length) problems.push("items 的 key 须互不相同");
  return problems;
}

// Saga 的一批操作须覆盖受理时的全部业务键，总量等于输入声明的总量。前面的批次里被拒的项
// （refused，每项 { operation, key, units }）不再提交，也从总量中减去。
function sagaProblems({ items, units }, contract, input, operation, refused) {
  const { saga, batch, business_key: source } = contract?.transactions?.[operation] ?? {};
  if (!saga) return [];
  if (!source) return [`契约的 Saga 操作 ${operation} 没有声明 business_key`];
  const problems = [];
  const rules = contract.transactions;
  const gone = refused.filter(({ operation: name }) =>
    rules[name]?.business_key?.input_pointer === source.input_pointer);
  const missing = new Map(gone.map((item) => [item.key, item.units]));
  if (batch === "independent") {
    const left = at(input, source.input_pointer)?.filter((key) => !missing.has(key)) ?? [];
    if (left.length !== items.length || !left.every((key) => items.some((item) => item.key === key)))
      problems.push(`批次须覆盖输入 ${source.input_pointer} 的全部业务键${missing.size ? "，已被拒的除外" : ""}`);
  }
  const total = (items ?? [{ units }]).reduce((sum, item) => sum + item.units, 0);
  const expected = saga.total_pointer && at(input, saga.total_pointer);
  const comparable = gone.every(({ operation: name }) => rules[name].saga?.total_pointer === saga.total_pointer);
  const less = [...missing.values()].reduce((sum, part) => sum + part, 0);
  if (saga.total_pointer && !(comparable ? total + less === expected : total <= expected))
    problems.push(`units 合计 ${total}，与输入的 ${saga.total_pointer} 不一致`);
  if (saga.original_pointer && typeof at(input, saga.original_pointer) !== "string")
    problems.push(`退款须在输入的 ${saga.original_pointer} 注明目标的原流水号`);
  return problems;
}

// 子调用。一步可以写一个，也可以用 calls 列出几个，until 决定等到全部还是第一个
// （与 crates/core/src/service_runtime/children.rs 的 group 相同）。
function childProblems({ kind, calls, until, ...own }, contract) {
  const edge = (one) => typeof one?.call_key === "string" && one.call_key.length > 0 && positive(one.call_revision);
  const known = ({ service, version }) => !contract?.dependencies
    || contract.dependencies.some((item) => item.service === service && item.version === version);
  const listed = calls !== undefined && (kind === "call" || kind === "observe");
  const problems = [];
  if (listed) {
    if (!Array.isArray(calls) || !calls.length) return ["calls 须为非空数组"];
    if (until !== undefined && until !== "all" && until !== "first") problems.push("until 只能是 all 或 first");
    for (const name of Object.keys(own)) problems.push(`带 calls 列表时，${name} 写在列表的每一项里`);
    if (new Set(calls.map((one) => one?.call_key)).size !== calls.length) problems.push("calls 的 call_key 须互不相同");
  }
  for (const one of listed ? calls : [own]) {
    if (!edge(one)) problems.push(`${kind} 需要 call_key 和从 1 开始的 call_revision`);
    else if (kind === "call" && !(typeof one.service === "string" && positive(one.version)))
      problems.push(`call ${one.call_key} 需要 service 和 version`);
    else if (kind === "call" && !known(one))
      problems.push(`服务契约的 dependencies 没有声明 ${one.service}@${one.version}`);
  }
  return problems;
}

// 一步 effect 是否是 Host 会接受的形状。返回问题列表，空表示通过。
export function effectProblems(effect, contract = null, mode = "none", input = {}, refused = []) {
  const problems = [];
  const need = (ok, message) => ok || problems.push(message);
  if (!effect || typeof effect !== "object") return ["effect 必须是对象"];
  need(EFFECT_KINDS.includes(effect.kind), `未知的 effect.kind：${effect.kind}`);
  const text = (value) => typeof value === "string" && value.trim().length > 0;
  // 契约声明 execution_v1 时，平台拒绝没有列在 effects 里的效果。
  const allowed = contract?.resources?.execution_v1?.effects;
  need(!Array.isArray(allowed) || allowed.includes(effect.kind), `契约的 execution_v1.effects 没有声明 ${effect.kind}`);
  switch (effect.kind) {
    case "complete":
      need(Array.isArray(effect.files) && effect.files.every((id) => typeof id === "string"),
        "complete.files 必须是 file_id 字符串数组（材料回执的 output.file_id 或文件回执的 file_id）");
      need(effect.result !== undefined, "complete 需要 result");
      problems.push(...completionStateProblems(effect, contract));
      break;
    case "fail":
      need(effect.message === undefined || typeof effect.message === "string", "fail.message 必须是文本");
      break;
    case "interaction":
      need(text(effect.role) && Array.isArray(effect.actions) && effect.actions.length > 0,
        "interaction 需要 role 和非空 actions");
      need(!text(effect.role) || INTERACTION_ROLES.includes(effect.role),
        `interaction.role 只能是 ${INTERACTION_ROLES.join("、")}`);
      need(isObject(effect.schema) || (effect.schema == null && (contract?.interactions ?? []).some(
        (item) => item?.role === effect.role && isObject(item.answer_schema))),
      "interaction 需要 schema（答复的 JSON Schema 对象）。省略时取契约 interactions 里同一角色的 answer_schema，契约也没有声明");
      need(mode === "interactive" || !contract || (contract.modes ?? []).includes("interactive"),
        "服务没有声明 interactive 模式，不能发起交互");
      if (contract?.resources?.execution_v1) {
        const limit = contract.resources.execution_v1.max_quorum;
        need(effect.role === "approver"
          ? Number.isInteger(effect.quorum) && effect.quorum >= 1 && effect.quorum <= 25 && effect.quorum === limit
          : effect.quorum === undefined, "签署人数须匹配 execution_v1.max_quorum，其他角色不能声明 quorum");
      }
      problems.push(...pendingCellProblems(effect.data, contract?.ui?.interaction));
      break;
    case "file":
      need(text(effect.name), "file 需要 name");
      need(effect.content !== undefined || typeof effect.content_base64 === "string",
        "file 需要 content 或 content_base64");
      break;
    case "material":
      need(text(effect.operation), "material 需要 operation");
      need(!contract || (contract.materials ?? []).includes(effect.operation),
        `服务契约没有授权材料操作 ${effect.operation}`);
      if (text(effect.operation)) problems.push(...callProblems(effect));
      if (effect.operation === "recognize") {
        const { materials, regions } = effect;
        need(effect.ocr === undefined || (!effect.ocr?.engines
          && (!contract || (!contract.ocr && (contract.materials ?? []).includes("ocr_options")))),
          "识别引擎由服务契约的 ocr 决定，处理器不能另选");
        // 数量没有上限：平台按引擎的单次容量分批，并按传入顺序合并结果。
        need(Array.isArray(materials) && materials.length >= 1 && materials.every(text),
          "recognize 需要至少一个输入文件 id");
        if (regions != null) {
          const keys = Array.isArray(regions) ? regions.map((region) => region?.key) : [];
          need(keys.length >= 1 && keys.every(text) && new Set(keys).size === keys.length,
            "recognize 的 regions 至少一个，key 是互不相同的文本；所有图片共用这份列表，不要按图片数重复区域");
        }
      }
      break;
    case "wait":
      need(effect.seconds === undefined || (Number.isInteger(effect.seconds) && effect.seconds >= 1),
        "wait.seconds 必须是正整数");
      break;
    case "business":
    case "workflow":
      need(text(effect.operation), `${effect.kind} 需要 operation`);
      break;
    case "transaction": {
      const invalid = text(effect.operation)
        ? transactionProblems(effect, contract, input) : ["transaction 需要 operation"];
      problems.push(...(invalid.length ? invalid : sagaProblems(effect, contract, input, effect.operation, refused)));
      break;
    }
    case "call":
    case "observe":
    case "adopt":
    case "cancel_call":
    case "forward":
      problems.push(...childProblems(effect, contract));
      break;
    default:
  }
  return problems;
}

// progress.awaiting 的写法。Host 按同样的规则核对，写错时不接受这一步。
function awaitingProblems(progress) {
  const awaiting = progress?.awaiting;
  if (awaiting === undefined || awaiting === null) return [];
  const text = (value) => typeof value === "string" && value.trim() !== "";
  const names = Object.keys(awaiting);
  const unknown = names.filter((name) => !["from", "question", "answer_at", "where"].includes(name));
  return [
    ...(unknown.length ? [`不接受字段 ${unknown.join("、")}`] : []),
    ...(["requester", "reviewer", "team"].includes(awaiting.from) ? [] : ["from 取 requester、reviewer 或 team"]),
    ...(text(awaiting.question) ? [] : ["question 写明问题"]),
    ...(["request", "team"].includes(awaiting.answer_at) ? [] : ["answer_at 取 request 或 team"]),
    ...(text(awaiting.where) || (awaiting.answer_at === "request" && !("where" in awaiting)) ? [] : ["where 写明答复位置"]),
  ];
}

// 调一步。返回 { state, effect, progress } 或 { error }（处理器抛出拒绝时）。
export async function stepService(service, request) {
  const args = {
    delegation: request.delegation ?? null,
    request_id: request.request_id ?? "request-1",
    mode: request.mode ?? "none",
    input: request.input ?? {},
    files: request.files ?? [],
    state: request.state ?? null,
    receipt: request.receipt ?? null,
  };
  if (Object.values(service.contract?.operations ?? {}).some(
    (op) => op.effect === "state_get" || op.effect === "state_put",
  )) {
    // As on the Host, business input cannot supply or change this context.
    args.requester_id = request.requester_id ?? "fixture-requester";
    args.created_at = request.created_at ?? Date.UTC(2025, 0, 1, 12);
  }
  try {
    const next = await service.handler(structuredClone(args));
    if (!next || typeof next !== "object") throw new Error("处理器必须返回 { state, effect }");
    const problems = effectProblems(next.effect, service.contract, args.mode, args.input, request.refused);
    if (problems.length) throw new Error(`effect 不合规：${problems.join("；")}`);
    const unclear = awaitingProblems(next.progress);
    if (unclear.length) throw new Error(`progress.awaiting 不合规：${unclear.join("；")}`);
    return next;
  } catch (error) {
    if (error?.code) return { error: { code: error.code, message: error.message } };
    throw error;
  }
}

// 从空状态开始逐步运行：每个非终止 effect 之后取下一个回执。回执用完或遇到 complete/fail/
// 拒绝时停止。返回每一步和最后一步。每一步的回执都须是平台真实的格式，编造的字段会报错。
// 回执可以是函数，参数为这一步的 effect。materialDesk().run 就是这样的函数，它真正执行文档操作。
export async function runService(service, { receipts = [], ...request }) {
  const steps = [];
  let state = null;
  let receipt = null;
  const queue = [...receipts];
  let refused = [];
  for (let index = 0; index < MAX_STEPS; index += 1) {
    const next = await stepService(service, { ...request, state, receipt, refused });
    steps.push(next);
    // 带写入的办结遇到冲突时没有办结，处理器凭回执重新计算。
    if (next.error || !queue.length || (TERMINAL.has(next.effect.kind) && !conflicted(next.effect, queue[0]))) break;
    state = next.state ?? null;
    const previous = receipt;
    const given = queue.shift();
    receipt = typeof given === "function" ? await given(next.effect) : given;
    const problems = receiptProblems(next.effect, receipt, service.contract, previous);
    if (problems.length) throw new Error(`第 ${index + 1} 步 ${next.effect.operation ?? next.effect.kind} 的夹具回执与平台不符：${problems.join("；")}`);
    const submitted = next.effect.items ?? [];
    refused = [...refused, ...submitted.filter((_, i) => receipt?.items?.[i]?.refused)
      .map(({ key, units }) => ({ operation: next.effect.operation, key, units }))];
  }
  return { steps, last: steps.at(-1) };
}

// 期望：{ kind, result?（逐字段相等）, files?, code?, message_includes? }
export function assertOutcome(last, expect) {
  if (expect.kind === "error") {
    assert.ok(last.error, `期望处理器拒绝，实际得到 ${last.effect?.kind}`);
    if (expect.code) assert.equal(last.error.code, expect.code);
    if (expect.message_includes) assert.ok(last.error.message.includes(expect.message_includes), last.error.message);
    return;
  }
  assert.ok(!last.error, `处理器拒绝：${last.error?.code} ${last.error?.message}`);
  assert.equal(last.effect.kind, expect.kind);
  for (const [key, value] of Object.entries(expect.result ?? {}))
    assert.deepEqual(last.effect.result?.[key], value, `result.${key}`);
  if (expect.files) assert.deepEqual(last.effect.files, expect.files);
  if (expect.code) assert.equal(last.effect.code, expect.code);
  if (expect.message_includes) assert.ok(String(last.effect.message).includes(expect.message_includes));
}

// 包级测试入口：每个服务目录的 fixtures/*.json 各成一个测试，源码和链接后的单文件各跑一遍。
// fixture：{ "name"?, "mode"?, "input", "files"?, "receipts"?, "expect": {...} }
export async function runPackageFixtures(packageDir) {
  const root = toPath(packageDir);
  const services = path.join(root, "services");
  const names = existsSync(services)
    ? readdirSync(services, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort()
    : [];
  if (!names.length) {
    test("包里还没有服务（用 devdesk-domain add-service 添加）", () => {});
    return;
  }
  for (const name of names) {
    const fixtures = path.join(services, name, "fixtures");
    if (!existsSync(path.join(services, name, "src", "handler.mjs")) || !existsSync(fixtures)) continue;
    for (const file of readdirSync(fixtures).filter((item) => item.endsWith(".json")).sort()) {
      const fixture = readJson(path.join(fixtures, file));
      for (const bundled of [false, true])
        test(`${name}/${file}${bundled ? "（链接后）" : ""}${fixture.name ? `：${fixture.name}` : ""}`, async () => {
          const service = await loadService(root, name, { bundled });
          const run = await runService(service, fixture);
          assertOutcome(run.last, fixture.expect);
        });
    }
  }
}
