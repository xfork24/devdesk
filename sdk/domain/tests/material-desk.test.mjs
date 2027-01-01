// 合成的识别结果经处理器得到真实的工作簿，再逐格回读。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { materialDesk, runService } from "../testing.mjs";

const installed = spawnSync(process.env.DEVDESK_PYTHON ?? "python3", ["-c", "import openpyxl, PIL"]).status === 0;
const skip = installed ? false : "没有安装 openpyxl";

// 识别，写表，交付。
const service = {
  contract: { materials: ["recognize", "sheet_write"] },
  async handler({ state, receipt, files }) {
    if (!state) return { state: { step: 1 }, effect: { kind: "material", operation: "recognize",
      materials: files.map(({ file_id }) => file_id), regions: [{ key: "no", rect: [0, 0, 1, 1] }] } };
    if (state.step === 1) return { state: { step: 2 }, effect: { kind: "material", operation: "sheet_write", filename: "日报.xlsx",
      document: { sheets: [{ name: "日报", columns: ["编号", "原文"],
        rows: receipt.materials.map((item, i) => [i + 1, item.regions[0].text]) }] } } };
    return { state, effect: { kind: "complete", files: [receipt.output.file_id], result: { file: receipt.output.file_id } } };
  },
};
const recognized = (...texts) => ({ materials: texts.map((text, i) => ({
  name: `${i}.png`, sha256: "x", regions: [{ key: "no", rect: [0, 0, 1, 1], text, confidence: 0.9 }] })) });

test("处理器写出的工作簿在测试里真正生成，并能逐格回读", { skip }, async () => {
  const desk = materialDesk();
  const long = "长".repeat(900);
  const run = await runService(service, {
    files: [{ file_id: "a" }, { file_id: "b" }, { file_id: "c" }],
    receipts: [recognized("007", "=1+1", long), desk.run],
  });
  assert.equal(run.last.effect.kind, "complete");
  const [id] = run.last.effect.files;
  assert.equal(desk.file(id).name, "日报.xlsx");
  const cells = desk.read(id, { sheet: "日报" }).rows.map((row) => row.map((cell) => [cell.data.type, cell.data.value]));
  assert.deepEqual(cells.slice(1).map((row) => row[1]), [["s", "007"], ["s", "=1+1"], ["s", long]]);
});

test("拒绝的参数、不能本地执行的操作和不存在的文件都说明原因", { skip }, () => {
  const desk = materialDesk({ files: { a: { name: "a.png", bytes: "not an image" } } });
  assert.throws(() => desk.run({ kind: "material", operation: "image_info", materials: ["a"] }), (error) => Boolean(error.code));
  assert.throws(() => desk.run({ kind: "material", operation: "recognize", materials: ["a"], regions: [{ key: "k", rect: [0, 0, 1, 1] }] }), /夹具/);
  assert.throws(() => desk.run({ kind: "material", operation: "image_info", materials: ["b"] }), /没有文件 b/);
  assert.throws(() => desk.run({ kind: "complete", files: [] }), /不是 material/);
});
