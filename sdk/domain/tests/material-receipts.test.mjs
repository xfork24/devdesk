// 格式表必须等于平台真实返回的内容：直接运行处理材料的 Python 代码来核对。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { MATERIAL_RECEIPTS, receiptProblems } from "../lib/material-receipts.mjs";
import { runService } from "../testing.mjs";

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
seen["recognize"] = recognition.transcribe([("a.png", png)], [{"key": "k", "rect": [0, 0, 1, 1]}])
print(json.dumps(seen))
`;

test("格式表与平台真实回执的字段逐一相同", { skip: probe.status !== 0 && "没有文档处理依赖" }, () => {
  const run = spawnSync(python, ["-c", SCRIPT, materials, PDF ? "pdf" : ""], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stderr);
  const seen = JSON.parse(run.stdout);
  if (PDF) assert.deepEqual(Object.keys(seen).sort(), Object.keys(MATERIAL_RECEIPTS).sort());
  for (const [operation, receipt] of Object.entries(seen)) {
    const effect = { kind: "material", operation };
    assert.deepEqual(receiptProblems(effect, receipt), [], operation);
    // command_id 和 output 由 Host 补上；其余写在表里的字段都必须真的返回过。
    const added = new Set(["command_id", "output", "$open"]);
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
  // 不在表里的操作和别的 effect 不核对。
  assert.deepEqual(receiptProblems({ kind: "material", operation: "inspect" }, { x: 1 }), []);
  assert.deepEqual(receiptProblems({ kind: "business", operation: "read" }, { x: 1 }), []);
});

test("编写规则写明了处理器要读的回执字段", () => {
  const rules = readFileSync(new URL("../rules/authoring.md", import.meta.url), "utf8");
  for (const operation of Object.keys(MATERIAL_RECEIPTS))
    assert.ok(rules.includes("`" + operation + "`"), `编写规则没有说明 ${operation} 的回执`);
});
