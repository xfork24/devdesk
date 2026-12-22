import { expect, test } from "@playwright/test";
import { resultLayout } from "../../../web/src/kit/service-view-data";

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
