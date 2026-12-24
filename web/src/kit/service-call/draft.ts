import { Validator } from "@cfworker/json-schema";
import type { Row } from "../../sdk/rpc-types";
import { effective, resolve, typeOf } from "./schema-shape";

/** JSON text that does not parse yet. It stays in the draft as typed and keeps
 * the draft from being submitted. */
export class Unparsed {
  constructor(readonly text: string) {}
}

export type Problem = { path: string; message: string };

const isObject = (value: unknown): value is Row =>
  !!value && typeof value === "object" && !Array.isArray(value);

/** What a new form starts from. Only what must be sent is filled in: a default
 * of an optional field is the service's to apply, not the caller's to repeat. */
export function initial(schema: Row, root: Row = schema): unknown {
  const own = resolve(schema, root);
  if ("const" in own) return own.const;
  if ("default" in own) return own.default;
  const type = typeOf(own);
  if (type === "boolean") return false;
  if (type !== "object") return undefined;
  const required: string[] = own.required ?? [];
  const out: Row = {};
  for (const key of required) {
    const value = own.properties?.[key] && initial(own.properties[key], root);
    if (value !== undefined) out[key] = value;
  }
  return out;
}

/** The value to submit: no blank fields, and nothing the entered values rule out. */
export function compile(
  schema: Row,
  value: unknown,
  root: Row = schema,
): unknown {
  const own = effective(schema, value, root);
  if (value instanceof Unparsed) return value;
  if (typeof value === "string") {
    if (own.enum || "const" in own) return value;
    const text = value.trim();
    return text === "" ? undefined : text;
  }
  if (Array.isArray(value))
    return value
      .map((item) => compile(own.items ?? {}, item, root))
      .filter((item) => item !== undefined);
  if (!isObject(value)) return value;
  const fields: Row = own.properties ?? {};
  const declared: Row = resolve(schema, root).properties ?? {};
  const others = isObject(own.additionalProperties)
    ? own.additionalProperties
    : {};
  const out: Row = {};
  for (const [key, item] of Object.entries(value)) {
    // A field that no longer applies is not sent. One the contract does not
    // know stays, so the person learns about it instead of losing it.
    if (declared[key] && !fields[key]) continue;
    const compiled = compile(fields[key] ?? others, item, root);
    if (compiled !== undefined) out[key] = compiled;
  }
  return out;
}

function unparsed(value: unknown, path: string): Problem[] {
  if (value instanceof Unparsed) return [{ path, message: "不是有效的 JSON" }];
  if (value && typeof value === "object")
    return Object.entries(value).flatMap(([key, item]) =>
      unparsed(item, path ? `${path}.${key}` : key),
    );
  return [];
}

const at = (value: unknown, path: string[]): unknown =>
  path.reduce<unknown>((item, key) => (item as Row | undefined)?.[key], value);

/** The rule a failed keyword stands for, through any `$ref` on the way. */
const ruleAt = (schema: Row, path: string[]): unknown =>
  path.reduce<unknown>(
    (item, key) =>
      key === "$ref"
        ? resolve(item as Row, schema)
        : (item as Row | undefined)?.[key],
    schema,
  );

function explain(keyword: string, value: unknown, limit: unknown): string {
  const text =
    typeof limit === "object" ? JSON.stringify(limit) : String(limit);
  switch (keyword) {
    case "type":
      return `类型应为 ${text}`;
    case "enum":
      return `只能取 ${(limit as unknown[]).join("、")}`;
    case "const":
      return `必须是 ${text}`;
    case "minLength":
      return `至少 ${text} 个字符`;
    case "maxLength":
      return `最多 ${text} 个字符，现在 ${String(value).length} 个`;
    case "pattern":
      return limit === "\\S" ? "不能为空" : `格式应符合 ${text}`;
    case "format":
      return `不是有效的 ${text}`;
    case "minItems":
      return `至少 ${text} 项`;
    case "maxItems":
      return `最多 ${text} 项`;
    case "uniqueItems":
      return "有重复项";
    case "minimum":
      return `不能小于 ${text}`;
    case "maximum":
      return `不能大于 ${text}`;
    case "exclusiveMinimum":
      return `必须大于 ${text}`;
    case "exclusiveMaximum":
      return `必须小于 ${text}`;
    case "minProperties":
      return `至少填写 ${text} 项`;
    case "maxProperties":
      return `最多填写 ${text} 项`;
    default:
      return `不符合约束 ${keyword}`;
  }
}

/** Keywords that only repeat what a field below them already reported. */
const OUTLINE = new Set([
  "properties",
  "items",
  "prefixItems",
  "allOf",
  "anyOf",
  "oneOf",
  "then",
  "else",
  "if",
  "$ref",
  "additionalProperties",
  "dependentSchemas",
  "contains",
  "false",
]);

/** What still keeps a compiled value from being accepted, by field path. */
export function problems(schema: Row, value: unknown): Problem[] {
  const broken = unparsed(value, "");
  if (broken.length) return broken;
  const { valid, errors } = new Validator(schema, "2020-12", false).validate(
    value ?? null,
  );
  if (valid) return [];
  const found = new Map<string, Problem>();
  const add = (path: string, message: string) => {
    if (!found.has(path)) found.set(path, { path, message });
  };
  const missing = (rule: unknown, where: string[]) => {
    const item = at(value, where);
    for (const key of Array.isArray(rule) ? rule : [])
      if (!isObject(item) || !(key in item))
        add([...where, key].join("."), "必填");
  };
  const unknown: string[] = [];
  for (const { keyword, keywordLocation, instanceLocation } of errors) {
    const where = pointer(instanceLocation);
    const rule = ruleAt(schema, pointer(keywordLocation));
    if (keyword === "false") unknown.push(where.join("."));
    if (keyword === "required") missing(rule, where);
    else if (keyword === "dependentRequired")
      for (const [key, needs] of Object.entries((rule as Row) ?? {}))
        if (key in ((at(value, where) as Row) ?? {})) missing(needs, where);
    if (keyword === "required" || keyword === "dependentRequired") continue;
    if (!OUTLINE.has(keyword))
      add(where.join("."), explain(keyword, at(value, where), rule));
  }
  // The validator also names a known field here once its value is wrong.
  for (const path of unknown)
    if (
      ![...found.keys()].some(
        (key) => key === path || key.startsWith(path + "."),
      )
    )
      add(path, "契约里没有这个字段，或当前条件下不能填写");
  // An alternative that fits nothing has no single field to blame.
  if (!found.size) add("", "填写的内容不符合此服务的输入要求");
  return [...found.values()];
}

const pointer = (location: string) =>
  location
    .replace(/^#\/?/, "")
    .split("/")
    .filter(Boolean)
    .map((part) =>
      decodeURIComponent(part).replaceAll("~1", "/").replaceAll("~0", "~"),
    );
