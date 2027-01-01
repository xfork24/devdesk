// 格式表必须等于平台真实返回的内容：直接运行处理材料的 Python 代码来核对。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { MATERIAL_RECEIPTS, RECEIPT_SHAPES, receiptProblems } from "../lib/material-receipts.mjs";
import { EFFECT_KINDS, effectProblems, runService } from "../testing.mjs";

const python = process.env.DEVDESK_PYTHON ?? "python3";
const materials = fileURLToPath(new URL("../lib/materials/", import.meta.url));
const probe = spawnSync(python, ["-c", "import openpyxl, PIL"]);
const PDF = ["pdftotext", "pdftoppm", "pdfinfo", "pdfunite"]
  .every((tool) => !spawnSync(tool, ["-v"]).error);

const SCRIPT = `
import base64, io, json, sys
sys.path.insert(0, sys.argv[1])
from PIL import Image
import documents, ocr_engines, recognition
buf = io.BytesIO(); Image.new("RGB", (120, 160), "white").save(buf, "PNG"); png = buf.getvalue()
buf = io.BytesIO(); Image.new("RGB", (120, 160), "white").save(buf, "PDF"); pdf = buf.getvalue()
seen = {}
def run(operation, files, options):
    result = documents.process_document(operation, files, options)
    data = result.pop("output_base64", None)
    seen[operation] = result
    return base64.b64decode(data) if data else None
run("image_info", [("a.png", png)], {})
run("image_transform", [("a.png", png)], {})
sheet = run("sheet_write", [], {"sheets": [{"name": "S", "columns": ["a"], "rows": [["1"]]}]})
run("sheet_read", [("a.xlsx", sheet)], {})
word = run("word_write", [], {"blocks": ["hi"]})
run("word_read", [("a.docx", word)], {})
if sys.argv[2] == "pdf":
    run("pdf_read", [("a.pdf", pdf)], {})
    run("pdf_render", [("a.pdf", pdf)], {})
    run("pdf_merge", [("a.pdf", pdf), ("b.pdf", pdf)], {})
recognition._read = lambda call, engine, path, receipt, prepared: {"text": "T", "confidence": 0.9}
recognition.profiles = lambda: [{"id": "local", "engines": [{"kind": "tesseract"}]}]
import run as runner
def item(name, data):
    return {"name": name, "sha256": documents.digest(data), "content_base64": base64.b64encode(data).decode()}
def call(operation, files=(), entry=runner.process, **more):
    result = entry({"operation": operation, "materials": [item(*f) for f in files], **more})
    data = result.pop("output_base64", None)
    seen[operation] = result
    return base64.b64decode(data) if data else None
def table(name, rows):
    from openpyxl import Workbook
    book = Workbook(); book.active.title = name
    for row in rows: book.active.append(row)
    buf = io.BytesIO(); book.save(buf); return (name + ".xlsx", buf.getvalue())
from run_v4 import process as v4
csv = ("a.csv", b"no,n\\n1,2\\n")
call("inspect", [csv])
book = call("workbook", workbook={"sheets": [{"name": "S", "columns": ["a"], "rows": [["1"]]}]})
call("workbook_read", [("a.xlsx", book)])
call("extract", [csv], v4, document={"table": {"columns": [{"key": "no"}, {"key": "n"}]}})
call("layout", [("a.png", png)], v4, document={"quad": [[0, 0], [1, 0], [1, 1], [0, 1]],
    "templates": [{"id": "t", "regions": [{"key": "k", "rect": [0, 0, 1, 1]}]}]})
call("ocr_options"); call("document_capabilities")
plan = json.load(open(sys.argv[3])); day = "2026-12-14"
sources = [table("工程量", [["项目", "工区", "工程量", "日期", "单位"], ["一", "A", 12, day, "m3"]]),
           table("人工", [["项目", "工区", "工时", "日期"], ["一", "A", 3, day]])]
for operation in ("preview", "render"): call(operation, sources, plan=plan, day=day)
seen["recognize"] = recognition.transcribe([("a.png", png)], [{"key": "k", "rect": [0, 0, 1, 1]}])
print(json.dumps(seen))
`;

const INSTALLED = ["material_version", "report_versions", "calibration_version"];
const SOMETIMES = {
  preview: ["projection_digest"], render: ["projection_digest"], layout: ["issue", "ocr_command"],
  extract: ["page_count", "next_page", "pages"], ocr_options: INSTALLED, document_capabilities: INSTALLED,
};

test("格式表与平台真实回执的字段逐一相同", { skip: probe.status !== 0 && "没有文档处理依赖" }, () => {
  const plan = fileURLToPath(new URL("../../../tests/fixtures/domain-models/report-plan.json", import.meta.url));
  const run = spawnSync(python, ["-c", SCRIPT, materials, PDF ? "pdf" : "", plan], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  const seen = JSON.parse(run.stdout);
  if (PDF) assert.deepEqual(Object.keys(seen).sort(), Object.keys(MATERIAL_RECEIPTS).sort());
  for (const [operation, receipt] of Object.entries(seen)) {
    const effect = { kind: "material", operation };
    assert.deepEqual(receiptProblems(effect, receipt), [], operation);
    // command_id 和 output 由 Host 补上；其余写在表里的字段都必须真的返回过，
    // 只在某种材料、规则版本或安装下才有的除外。
    const added = new Set(["command_id", "output", "$open", ...(SOMETIMES[operation] ?? [])]);
    for (const field of Object.keys(MATERIAL_RECEIPTS[operation]))
      if (!added.has(field)) assert.ok(field in receipt, `${operation} 不返回 ${field}`);
  }
  assert.deepEqual(seen.image_info.size, [120, 160]);
  assert.deepEqual(seen.recognize.materials[0].image.size, [120, 160]);
});

test("夹具用了平台不会返回的回执时本地测试就报错", async () => {
  const service = {
    contract: { materials: ["image_info"] },
    handler: ({ receipt }) => ({ state: null, effect: receipt
      ? { kind: "complete", files: [], result: {} }
      : { kind: "material", operation: "image_info", materials: ["f1"] } }),
  };
  await assert.rejects(runService(service, { receipts: [{ width: 1200, height: 1600 }] }),
    /第 1 步 image_info 的夹具回执与平台不符.*没有 width 字段.*真实回执字段：.*size/);
  await assert.rejects(runService(service, { receipts: [{ size: "1200x1600" }] }), /size 应为数组/);
  const run = await runService(service, { receipts: [{ size: [1200, 1600] }] });
  assert.equal(run.last.effect.kind, "complete");
});

// 静默第一轮：只有材料操作核对回执，读写状态的假回执 { value } 在本地通过，到平台试运行才失败。
const uses = (effect, contract = {}) => ({
  contract: { modes: ["interactive"], materials: ["sheet_write"], ...contract },
  handler: ({ receipt, state }) => ({ state: state === null ? "asked" : "done", effect: state === null
    ? effect : { kind: "complete", files: [], result: { seen: receipt } } }),
});
const operation = (effect, target, more = {}) => ({ operations: { act: { kind: "query", effect, target, ...more } } });
const call = { kind: "business", operation: "act", key: "k" };
const pay = { kind: "transaction", operation: "pay", key: "o-1", units: 5, expires_at: 1893456000000, payload: { order: "o-1" } };
const CASES = [
  // [名称, effect, 契约, 平台会返回的回执, 编造的回执, 报错]
  ["state_get", call, operation("state_get", "query.domain.entity"),
    [{ key: "k", revision: 0, data: null }, { key: "k", revision: 2, data: { n: 1 } }],
    [{ value: { n: 1 } }, { key: "k", revision: "2" }, { key: "k", data: [1] }, null], /state_get/],
  ["state_put", { ...call, on_conflict: "receipt" }, operation("state_put", "domain.entity.put"),
    [{ key: "k", revision: 3 }, { key: "k", conflict: true }], [{ ok: true }, { key: "k", conflict: "yes" }], /state_put/],
  ["没有要求冲突回执的 state_put", call, operation("state_put", "domain.entity.put"),
    [{ key: "k", revision: 3 }], [{ key: "k", conflict: true }], /on_conflict/],
  ["intake", call, operation("intake", "domain.entity.put"),
    [{ entity_id: "e", revision: 1 }], [{ id: "e" }], /intake/],
  ["start", call, operation("start", "domain.workflow.start"),
    [{ execution_id: "x", entity_id: "e", planning: null }], [{ workflow_id: "x" }], /start/],
  ["受理前检查", call, operation("status", "domain.preflight"),
    [{ passed: false, message: "缺少授权", items: [] }], [{ ok: true }], /domain.preflight/],
  ["流程进度", call, operation("status", "query.workflow_instance"),
    [{ status: "running" }], [{ state: "running" }], /query.workflow_instance/],
  ["委托", { ...call, kind: "workflow" }, operation("workflow", "domain.entity.put", { fixed: { binding: "delegate" } }),
    [{ entity_id: "e" }], [{ delegation_id: "e" }], /delegate/],
  ["流程查询", { ...call, kind: "workflow" }, operation("workflow", "query.workflow_instance"),
    [{ runtime: {} }], ["done"], /应为对象/],
  ...["call", "observe", "adopt", "cancel_call", "answer", "forward"].map((kind) => [
    kind, { kind, service: "s", version: 1, call_key: "k", call_revision: 1 }, {},
    [{ call_key: "k", status: "completed", result: { n: 1 }, files: [{ file_id: "f", name: "a.txt" }] }],
    [{ status: "completed", output: { n: 1 } }, { status: "completed", files: ["f"] }], new RegExp(kind)]),
  ["file", { kind: "file", name: "a.txt", content: "a" }, {}, [{ file_id: "f1", sha256: "0" }], [{ id: "f1" }], /file/],
  ["interaction", { kind: "interaction", role: "requester", actions: ["ok"], data: {}, schema: {} }, {},
    [{ action: "ok", answer: { values: {} } }, { closed: true }], [{ values: {} }], /interaction/],
  ["transaction", pay, { transactions: { pay: { target: "bank" } } },
    [{ kind: "transaction", items: [{ key: "ab12", units: 5, receipt: "r-1", result_digest: null }] },
      { items: [{ units: 5 }] }],
    [{ status: "applied" }, { items: [{ order: "o-1", units: 5 }] }, { items: [{ units: "5" }] }, null], /transaction/],
  ["本地库存原子组", pay, { transactions: { pay: { target: "local.inventory", mode: "atomic" } } },
    [{ changes: { bolt: { available: 0, revision: 2 } } }], [{ items: [{ units: 5 }] }], /changes/],
  ["continue", { kind: "continue" }, {}, [null], [{ ok: true }], /continue/],
  ["wait", { kind: "wait", seconds: 1 }, {}, [null], [{ ok: true }], /wait/],
  ["workbook", { kind: "material", operation: "workbook", filename: "a.xlsx", workbook: { sheets: [] } }, { materials: ["workbook"] },
    [{ verified: true, output: { file_id: "f" } }], [{ file_id: "f" }], /workbook/],
];
for (const [name, effect, contract, real, invented, message] of CASES)
  test(`本地夹具核对 ${name} 的回执`, async () => {
    for (const receipt of real) {
      const run = await runService(uses(effect, contract), { mode: "interactive", receipts: [receipt] });
      assert.deepEqual(run.last.effect.result.seen, receipt);
    }
    for (const receipt of invented)
      await assert.rejects(runService(uses(effect, contract), { mode: "interactive", receipts: [receipt] }),
        (error) => /夹具回执与平台不符/.test(error.message) && message.test(error.message), JSON.stringify(receipt));
  });

// 写入和办结一起生效。冲突时两样都没有发生，处理器凭回执换下一个号再办结。
const numbering = (more = {}) => ({
  contract: { operations: {
    load: { kind: "query", effect: "state_get", target: "query.domain.entity" },
    save: { kind: "command", effect: "state_put", target: "domain.entity.put" } }, materials: ["sheet_write"] },
  handler: ({ state, receipt }) => {
    if (state === null || receipt?.conflict) return { state: "read", effect: { kind: "business", operation: "load", key: "daily" } };
    const number = (receipt.data?.number ?? 0) + 1;
    return { state: "done", effect: { kind: "complete", files: [], result: { number }, on_conflict: "receipt",
      state: [{ operation: "save", key: "daily", data: { number }, expected_revision: receipt.revision }], ...more } };
  },
});
const read = (revision) => ({ key: "daily", revision, data: revision ? { number: revision } : null });
const taken = { conflict: true, conflicts: [{ operation: "save", key: "daily" }] };

test("随办结一起写号：冲突时处理器收到回执并换下一个号", async () => {
  const once = await runService(numbering(), { receipts: [read(0)] });
  assert.deepEqual(once.last.effect.result, { number: 1 });
  assert.deepEqual(once.last.effect.state[0].data, { number: 1 });
  const again = await runService(numbering(), { receipts: [read(0), taken, read(1)] });
  assert.equal(again.steps.length, 4);
  assert.deepEqual([again.last.effect.result.number, again.last.effect.state[0].expected_revision], [2, 1]);
  // 没有冲突的办结就是终点，多余的回执不再交给处理器。
  assert.equal((await runService(numbering(), { receipts: [read(0), read(1)] })).steps.length, 2);
});

test("办结冲突的夹具回执与平台相同", async () => {
  const run = (receipt, more) => runService(numbering(more), { receipts: [read(0), receipt, read(1)] });
  await assert.rejects(run({ ...taken, key: "daily" }), /complete.*没有 key 字段/);
  await assert.rejects(run({ conflict: true, conflicts: [{ operation: "save", key: "other" }] }), /conflicts.*本步骤写入/);
  await assert.rejects(run({ conflict: true, conflicts: [] }), /conflicts/);
  await assert.rejects(run(taken, { on_conflict: undefined }), /on_conflict/);
});

test("办结一起提交的写入按平台的规则核对", () => {
  const { contract } = numbering();
  const item = { operation: "save", key: "daily", data: {}, expected_revision: 0 };
  const problems = (more) => effectProblems({ kind: "complete", files: [], result: {}, ...more }, contract);
  assert.deepEqual(problems({}), []);
  assert.deepEqual(problems({ state: [] }), []);
  assert.deepEqual(problems({ state: [item, { ...item, key: "order-1" }], on_conflict: "receipt" }), []);
  for (const [more, message] of [
    [{ state: item }, /数组/],
    [{ state: [item, item] }, /重复写入 daily/],
    [{ state: [{ ...item, operation: "other" }] }, /没有声明业务操作 other/],
    [{ state: [{ ...item, operation: "load" }] }, /state_put/],
    [{ state: [{ ...item, key: " " }] }, /key/],
    [{ state: [{ ...item, data: [1] }] }, /data/],
    [{ state: [{ ...item, expected_revision: undefined }] }, /expected_revision/],
    [{ state: [{ ...item, on_conflict: "receipt" }] }, /on_conflict/],
    [{ state: [item], on_conflict: "retry" }, /on_conflict/],
    [{ state: [item], publish_key: "daily" }, /publish_key/],
  ]) assert.match(problems(more).join("；"), message, JSON.stringify(more));
  const execution = { ...contract, resources: { execution_v1: { effects: ["complete"] } } };
  assert.match(effectProblems({ kind: "complete", files: [], result: {}, state: [item] }, execution).join("；"), /business/);
});

test("等待之后处理器看到的仍是等待前那一步的回执", async () => {
  const steps = [call, { kind: "wait", seconds: 5 }, { kind: "complete", files: [], result: {} }];
  const service = {
    contract: operation("state_get", "query.domain.entity"),
    handler: ({ state }) => ({ state: (state ?? 0) + 1, effect: steps[state ?? 0] }),
  };
  const read = { key: "k", revision: 1, data: {} };
  await runService(service, { receipts: [read, read] });
  await assert.rejects(runService(service, { receipts: [read, { status: "completed" }] }), /第 2 步 wait/);
});

test("事务回执按提交顺序给出每一项，数量与提交的一致", async () => {
  const items = [["a", 1], ["b", 2]].map(([key, units]) => ({ key, units, expires_at: 1893456000000, payload: {} }));
  const service = uses({ kind: "transaction", operation: "pay", items },
    { transactions: { pay: { target: "bank", batch: "independent" } } });
  const replay = (...units) => runService(service, { receipts: [{ items: units.map((n) => ({ units: n })) }] });
  assert.equal((await replay(1, 2)).last.effect.kind, "complete");
  await assert.rejects(replay(1), /提交了 2 项.*回执有 1 项/);
  await assert.rejects(replay(2, 1), /第 1 项.*units/);
  const partly = { items: [{ units: 1, receipt: "r-1" }, { units: 0, receipt: null, refused: true }] };
  await assert.rejects(runService(service, { receipts: [partly] }), /on_refused/);
  // 契约允许在缺少被拒项的情况下继续时，处理器收到这份回执。
  const goingOn = uses({ ...service.handler({ state: null }).effect,
    items: items.map((item) => ({ ...item, payload: { id: item.key, action: "charge" } })) },
  { transactions: { pay: { target: "bank", batch: "independent",
    business_key: { input_pointer: "/ids", payload_pointer: "/id" },
    saga: { action: "charge", on_refused: "continue" } } } });
  const input = { ids: ["a", "b"] };
  assert.deepEqual((await runService(goingOn, { input, receipts: [partly] })).last.effect.result.seen, partly);
  const none = { items: [1, 2].map(() => ({ units: 0, refused: true })) };
  await assert.rejects(runService(goingOn, { input, receipts: [none] }), /整单停止/);
});

test("格式表收录平台的每一种 effect 和材料操作", () => {
  const known = new Set([...Object.keys(RECEIPT_SHAPES.effects), "business", "workflow", "material"]);
  // 拒绝之后没有下一步。wait 沿用前一步的回执，服务间调用的六种共用 call 的格式。
  const without = ["fail", "wait", "observe", "adopt", "cancel_call", "answer", "forward"];
  assert.deepEqual(EFFECT_KINDS.filter((kind) => !known.has(kind)), EFFECT_KINDS.filter((kind) => without.includes(kind)));
  const registry = JSON.parse(readFileSync(new URL("../../../schemas/service-acceptance-rules.json", import.meta.url), "utf8"));
  assert.deepEqual(Object.keys(MATERIAL_RECEIPTS).sort(), Object.keys(registry.platform_operations).sort());
  for (const row of registry.service_operations)
    assert.ok(RECEIPT_SHAPES.business[row.effect] ?? RECEIPT_SHAPES.business[`${row.effect} ${row.target}`], `${row.effect} ${row.target}`);
});

test("编写规则写明了处理器要读的回执字段", () => {
  const rules = readFileSync(new URL("../rules/authoring.md", import.meta.url), "utf8");
  // 表格规则、版面和能力查询类操作的字段由规则指到格式表。
  const elsewhere = ["inspect", "preview", "render", "layout", "extract", "workbook", "workbook_read", "ocr_options", "document_capabilities"];
  for (const operation of Object.keys(MATERIAL_RECEIPTS).filter((name) => !elsewhere.includes(name)))
    assert.ok(rules.includes("`" + operation + "`"), `编写规则没有说明 ${operation} 的回执`);
  assert.ok(rules.includes("lib/material-receipts.mjs"));
  // SDK 接受的每一种 effect 都要写进规则，否则编写服务的 Agent 不知道可以用它。
  for (const kind of EFFECT_KINDS) assert.ok(rules.includes("`" + kind + "`"), `编写规则没有说明 effect ${kind}`);
  const [settled] = RECEIPT_SHAPES.effects.transaction.items;
  const line = rules.split("\n").find((text) => text.trimStart().startsWith("- `transaction`：")) ?? "";
  for (const field of ["items", ...Object.keys(settled)])
    assert.ok(line.includes("`" + field), `编写规则的 transaction 回执没有说明 ${field}`);
});
