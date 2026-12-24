import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import {
  compile,
  initial,
  problems,
  Unparsed,
} from "../../../web/src/kit/service-call/draft";
import {
  alternatives,
  describeFields,
  effective,
} from "../../../web/src/kit/service-call/schema-shape";

type Json = Record<string, unknown>;
const lifecycle = (
  JSON.parse(
    readFileSync(
      new URL(
        "../../../plugins/domain-onboarding/services/lifecycle/service.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ) as { input_schema: Json }
).input_schema;

test("条件字段随已填内容出现或消失，不适用的内容不提交", () => {
  const fields = (value: Json) =>
    Object.keys(effective(lifecycle, value, lifecycle).properties as Json);
  const required = (value: Json) =>
    effective(lifecycle, value, lifecycle).required as string[];
  expect(fields({ intent: "create" })).not.toContain("target");
  expect(fields({ intent: "create" })).not.toContain("feedback_ids");
  expect(fields({ intent: "modify" })).toContain("target");
  expect(required({ intent: "modify" })).toContain("target");
  expect(required({ intent: "create" })).not.toContain("target");

  const draft = {
    intent: "create",
    title: "  日报 ",
    request: "生成日报",
    frontend: "workbench",
    delivery_modes: ["none"],
    naming: { package_title: "", service_title: "日报" },
    target: { business_id: "left-over" },
    approval_mode: undefined,
  };
  const input = compile(lifecycle, draft);
  expect(input).toEqual({
    intent: "create",
    title: "日报",
    request: "生成日报",
    frontend: "workbench",
    delivery_modes: ["none"],
    naming: { service_title: "日报" },
  });
  expect(problems(lifecycle, input)).toEqual([]);
});

test("缺项和不合规的值指到具体字段", () => {
  expect(
    problems(lifecycle, {
      intent: "add",
      title: "",
      delivery_modes: [],
      target: { business_id: "日报" },
      surprise: 1,
    }),
  ).toEqual(
    expect.arrayContaining([
      { path: "request", message: "必填" },
      { path: "frontend", message: "必填" },
      { path: "title", message: "不能为空" },
      { path: "delivery_modes", message: "至少 1 项" },
      { path: "target.baseline_ref", message: "必填" },
      {
        path: "target.business_id",
        message: "格式应符合 ^[a-z][a-z0-9.-]{0,127}$",
      },
      {
        path: "surprise",
        message: "契约里没有这个字段，或当前条件下不能填写",
      },
    ]),
  );
  expect(problems({}, { a: [new Unparsed("{")] })).toEqual([
    { path: "a.0", message: "不是有效的 JSON" },
  ]);
});

test("只预填必填项，可选项的默认值留给服务", () => {
  const schema = {
    type: "object",
    required: ["kind", "copies", "urgent", "size"],
    properties: {
      kind: { const: "report" },
      copies: { type: "integer", default: 2 },
      urgent: { type: "boolean" },
      size: { $ref: "#/$defs/size" },
      lang: { type: "string", default: "zh" },
    },
    $defs: {
      size: {
        type: "object",
        required: ["unit"],
        properties: { unit: { enum: ["mm", "cm"], default: "mm" } },
      },
    },
  };
  expect(initial(schema)).toEqual({
    kind: "report",
    copies: 2,
    urgent: false,
    size: { unit: "mm" },
  });
  expect(problems(schema, { ...(initial(schema) as Json), size: {} })).toEqual([
    { path: "size.unit", message: "必填" },
  ]);
});

test("allOf、dependentRequired、嵌套条件和分支", () => {
  const schema = {
    allOf: [
      { properties: { a: { type: "string" } }, required: ["a"] },
      {
        if: { required: ["b"] },
        then: { properties: { c: { type: "string" } }, required: ["c"] },
      },
    ],
    properties: { b: { type: "string" }, d: { type: "string" } },
    dependentRequired: { d: ["b"] },
  };
  expect(effective(schema, {}, schema).required).toEqual(["a"]);
  expect(effective(schema, { b: "1" }, schema).required).toEqual(["a", "c"]);
  expect(effective(schema, { d: "1" }, schema).required).toContain("b");
  const choice = {
    oneOf: [
      { title: "文本", type: "string" },
      { type: "object", properties: { id: { type: "string" } } },
    ],
  };
  expect(alternatives(choice, choice)).toHaveLength(2);
  // Only a condition on the fields beside it: nothing to choose.
  const rule = {
    type: "object",
    properties: { x: {}, y: {} },
    anyOf: [{ required: ["x"] }, { required: ["y"] }],
  };
  expect(alternatives(rule, rule)).toBeUndefined();
});

test("字段表列出嵌套字段、约束、默认值和条件必填", () => {
  const rows = Object.fromEntries(
    describeFields(lifecycle).map((row) => [row.path, row]),
  );
  expect(rows.intent).toMatchObject({
    type: "固定取值",
    required: "yes",
    constraints: ["可选 create、add、modify"],
  });
  expect(rows.target.required).toBe("conditional");
  expect(rows["target.baseline_ref"].required).toBe("yes");
  expect(rows.title.constraints).toEqual(["至多 200 个字符", "不能为空"]);
  expect(rows.delivery_modes.type).toBe("列表（固定取值）");
  expect(rows.approval_mode.fallback).toBe("interactive");
});
