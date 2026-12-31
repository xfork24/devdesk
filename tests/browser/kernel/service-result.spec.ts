import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import type { Row } from "../../../web/src/sdk/rpc-types";
import {
  needsAttention,
  plainFields,
  resultLayout,
  statedConfidence,
  recordCorrections,
  recordsReview,
  recordGrid,
  serviceFileLabel,
} from "../../../web/src/kit/service-view-data";

test("同名交付按文件类型区分初稿和正式稿，顺序不影响签收标识", () => {
  const name = "report.xlsx";
  const draft = { file_id: "d", name, kind: "intermediate" };
  const final = { file_id: "f", name, kind: "final" };
  const input = { file_id: "i", name, kind: "input" };
  for (const files of [
    [draft, final, input],
    [input, final, draft],
  ]) {
    expect(serviceFileLabel(files, draft)).toBe("初稿 · report.xlsx");
    expect(serviceFileLabel(files, final)).toBe("正式稿 · report.xlsx");
    expect(serviceFileLabel(files, input)).toBe("原件 · report.xlsx");
  }
  expect(serviceFileLabel([final], final)).toBe(name);
  const other = { ...final, file_id: "f2" };
  expect(serviceFileLabel([final, other], other)).toBe(
    "正式稿 2 · report.xlsx",
  );
});

test("服务把表格也列进结果字段时，文字部分不重复显示表格和置信度", () => {
  const result = {
    sequence: 1,
    rows: [{ amount: "2" }],
    confidence: [{ row: 0, field: "amount", confidence: 1 }],
    range: { from: 1 },
  };
  const layout = resultLayout(
    {
      properties: {
        rows: table("amount"),
        confidence: table("row", "field", "confidence"),
      },
    },
    { result: { fields: ["sequence", "rows", "confidence", "range", "note"] } },
    result,
  );
  expect(plainFields(layout, result)).toEqual([
    ["sequence", "1"],
    ["range", '{"from":1}'],
  ]);
});

const layoutCases: { cases: Row[] } = JSON.parse(
  readFileSync(
    new URL("../../../schemas/result-layout-cases.json", import.meta.url),
    "utf8",
  ),
);
const pick = (layout: ReturnType<typeof resultLayout>) => ({
  table: layout.table,
  confidence: layout.confidence ?? null,
});
function table(...fields: string[]) {
  return {
    type: "array",
    items: {
      type: "object",
      properties: Object.fromEntries(
        fields.map((name) => [name, { type: "string" }]),
      ),
    },
  };
}
const output = {
  properties: {
    attachments: table("file", "name"),
    annotations: table("field", "row", "confidence"),
    records: table("amount", "quantity"),
  },
};
const data = {
  attachments: [{ file: 0, name: "input.png" }],
  annotations: [{ row: 1, field: "quantity", confidence: 0.98 }],
  records: [{ amount: "42", quantity: "3" }],
};

test("结果表按服务契约和关联字段选择，不受附件排序影响", () => {
  expect(resultLayout(output, undefined, data)).toMatchObject({
    table: "records",
    confidence: "annotations",
    columns: ["amount", "quantity"],
  });
  expect(
    resultLayout(output, { result: { table: "attachments" } }, data).table,
  ).toBe("attachments");
  expect(
    resultLayout(
      output,
      { result: { view: "fields", fields: ["total"] } },
      data,
    ).table,
  ).toBeUndefined();
  expect(resultLayout(output, undefined, { ...data, records: [] }).table).toBe(
    "attachments",
  );
});
test("主表按两边共用的判例选择", () => {
  // The same cases drive the trial runner's test (test_trial_delivery.py).
  for (const { name, output_schema, ui, result, ...want } of layoutCases.cases)
    expect(
      { name, ...pick(resultLayout(output_schema, ui, result)) },
      name,
    ).toEqual({ name, ...want });
});
test("没有标注时优先展示行记录，常规置信度列仍属业务数据", () => {
  const schema = {
    properties: {
      attachments: table("name"),
      rows: table("value", "confidence"),
    },
  };
  expect(resultLayout(schema)).toMatchObject({
    table: "rows",
    columns: ["value", "confidence"],
  });
});

const schema = {
  properties: {
    values: { type: "object", additionalProperties: { type: "string" } },
  },
};
test("逐格复核保留零基答复键并合并全部格和待核格", () => {
  const rows = [
    { row: 0, file: 0, values: { name: "A", code: "12" } },
    { row: 1, file: 1, values: { name: "B", code: "34" } },
  ];
  const box = { x: 0.1, y: 0.2, w: 0.3, h: 0.1 };
  const cells = rows.flatMap(({ row, file }) => [
    { row, file, field: "code", confidence: 0.95, box },
    { row, file, field: "name", confidence: row ? 0.8 : 0.99, box },
  ]);
  const review = recordsReview({
    schema,
    data: { rows, cells, keys: [{ key: "1:name", current: "B" }] },
  });
  expect(review?.columns).toEqual(["code", "name"]);
  expect(review?.zeroBased).toBe(true);
  expect(review?.rows).toEqual(rows.map((row) => row.values));
  expect(review?.cells.size).toBe(4);
  expect(review?.cells.get("0:code")).toMatchObject({
    pending: false,
    file: 0,
    box,
  });
  expect(review?.cells.get("1:name")).toMatchObject({
    pending: true,
    file: 1,
    box,
  });
  expect(review?.prefill).toEqual({ "1:name": "B" });
  expect(
    recordGrid(rows, ["file", "row", "values"], review!.cells).columns,
  ).toEqual(["code", "name"]);
  expect(recordGrid(rows, ["values"], review!.cells, ["values"]).rows).toEqual(
    rows,
  );
  expect(rows[0].values.code).toBe("12");
});
test("结果页提示未识别和低于阈值的格，其余不提示", () => {
  const shown = (confidence: number | null, threshold?: number) =>
    needsAttention(
      { flags: [], pending: false, ...statedConfidence({ confidence }) },
      threshold,
    );
  // A silent delivery has no review page, so this is the only place to see it.
  expect(shown(null)).toBe(true);
  expect(shown(null, 0.9)).toBe(true);
  expect(shown(0.9, 0.9)).toBe(true);
  expect(shown(0.91, 0.9)).toBe(false);
  expect(shown(0.2)).toBe(false);
  expect(needsAttention(undefined, 0.9)).toBe(false);
});
test("原有平铺行、一基键与显示顺序保持兼容", () => {
  const rows = [{ row: 1, code: "A", extra: "E" }];
  const review = recordsReview({
    schema,
    data: {
      rows,
      keys: [{ key: "1:code", current: "A" }],
      prefill: { values: { "1:code": "X" } },
    },
  });
  expect(review?.zeroBased).toBe(false);
  expect(review?.rows).toEqual(rows);
  expect(review?.columns).toEqual(["code", "extra"]);
  expect(review?.prefill).toEqual({ "1:code": "X" });
  expect(review?.cells.get("1:code")?.pending).toBe(true);
});

test("原值确认只提交更正，允许清空，保留不同的预填建议和要求全量的契约", () => {
  const interaction = {
    schema,
    data: {
      rows: [{ row: 0, values: { name: "A", code: "12" } }],
      keys: [
        { key: "0:name", current: "A" },
        { key: "0:code", current: "12" },
      ],
    },
  };
  const review = recordsReview(interaction)!;
  expect(recordCorrections(interaction, review, review.prefill)).toEqual({});
  expect(
    recordCorrections(interaction, review, { ...review.prefill, "0:name": "" }),
  ).toEqual({ "0:name": "" });
  expect(
    recordCorrections(interaction, review, {
      ...review.prefill,
      "0:code": "34",
    }),
  ).toEqual({ "0:code": "34" });
  const full = {
    ...interaction,
    schema: { properties: { values: { minProperties: 2 } } },
  };
  expect(recordCorrections(full, review, review.prefill)).toEqual(
    review.prefill,
  );
});
