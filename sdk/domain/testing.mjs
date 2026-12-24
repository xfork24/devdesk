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
import { callProblems } from "./lib/material-operations.mjs";
import { receiptProblems } from "./lib/material-receipts.mjs";

// Host 认识的 effect 种类（crates/host/src/services/runner.rs 的 advance）。
export const EFFECT_KINDS = [
  "complete", "fail", "interaction", "file", "material", "wait", "continue",
  "business", "workflow", "call", "observe", "adopt", "cancel_call", "answer", "forward",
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

// 一步 effect 是否是 Host 会接受的形状。返回问题列表，空表示通过。
export function effectProblems(effect, contract = null, mode = "none") {
  const problems = [];
  const need = (ok, message) => ok || problems.push(message);
  if (!effect || typeof effect !== "object") return ["effect 必须是对象"];
  need(EFFECT_KINDS.includes(effect.kind), `未知的 effect.kind：${effect.kind}`);
  const text = (value) => typeof value === "string" && value.trim().length > 0;
  switch (effect.kind) {
    case "complete":
      need(Array.isArray(effect.files) && effect.files.every((id) => typeof id === "string"),
        "complete.files 必须是 file_id 字符串数组（材料回执的 output.file_id 或文件回执的 file_id）");
      need(effect.result !== undefined, "complete 需要 result");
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
    case "call":
      need(text(effect.service) && text(effect.call_key), "call 需要 service 和 call_key");
      break;
    default:
  }
  return problems;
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
    const problems = effectProblems(next.effect, service.contract, args.mode);
    if (problems.length) throw new Error(`effect 不合规：${problems.join("；")}`);
    return next;
  } catch (error) {
    if (error?.code) return { error: { code: error.code, message: error.message } };
    throw error;
  }
}

// 从空状态开始逐步运行：每个非终止 effect 之后取下一个回执。回执用完或遇到 complete/fail/
// 拒绝时停止。返回每一步和最后一步。每一步的回执都须是平台真实的格式，编造的字段会报错。
export async function runService(service, { receipts = [], ...request }) {
  const steps = [];
  let state = null;
  let receipt = null;
  const queue = [...receipts];
  for (let index = 0; index < MAX_STEPS; index += 1) {
    const next = await stepService(service, { ...request, state, receipt });
    steps.push(next);
    if (next.error || TERMINAL.has(next.effect.kind) || !queue.length) break;
    state = next.state ?? null;
    const previous = receipt;
    receipt = queue.shift();
    const problems = receiptProblems(next.effect, receipt, service.contract, previous);
    if (problems.length) throw new Error(`第 ${index + 1} 步 ${next.effect.operation ?? next.effect.kind} 的夹具回执与平台不符：${problems.join("；")}`);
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
