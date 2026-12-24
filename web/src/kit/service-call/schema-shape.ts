import { Validator } from "@cfworker/json-schema";
import type { Row } from "../../sdk/rpc-types";

/** What a form knows about a JSON Schema: which fields apply to the values
 * entered so far, and what a field looks like. Pure functions; the Host checks
 * every submission again with the same contract. */

const isObject = (value: unknown): value is Row =>
  !!value && typeof value === "object" && !Array.isArray(value);

/** Follows `$ref` inside the same schema document. */
export function resolve(schema: Row | undefined, root: Row): Row {
  let current = schema ?? {};
  for (let hops = 0; typeof current.$ref === "string" && hops < 32; hops++) {
    if (!current.$ref.startsWith("#")) return current;
    const { $ref, ...beside } = current;
    let target: unknown = root;
    for (const part of $ref.slice(1).split("/").filter(Boolean))
      target = (target as Row | undefined)?.[
        decodeURIComponent(part).replaceAll("~1", "/").replaceAll("~0", "~")
      ];
    if (!isObject(target)) return beside;
    current = { ...target, ...beside };
  }
  return current;
}

/** Whether a value satisfies a schema of the document `root`. */
export function matches(schema: unknown, value: unknown, root: Row): boolean {
  if (typeof schema === "boolean") return schema;
  const document = {
    ...(schema as Row),
    ...(root.$defs ? { $defs: root.$defs } : {}),
    ...(root.definitions ? { definitions: root.definitions } : {}),
  };
  return new Validator(document, "2020-12").validate(value ?? null).valid;
}

function merge(left: Row, right: Row): Row {
  const properties: Row = { ...left.properties };
  for (const [key, schema] of Object.entries(right.properties ?? {}))
    properties[key] =
      isObject(properties[key]) && isObject(schema)
        ? merge(properties[key], schema)
        : (properties[key] ?? schema);
  return {
    ...left,
    ...right,
    ...(left.enum && right.enum
      ? { enum: left.enum.filter((item: unknown) => right.enum.includes(item)) }
      : {}),
    ...(Object.keys(properties).length ? { properties } : {}),
    ...(left.required || right.required
      ? {
          required: [
            ...new Set([...(left.required ?? []), ...(right.required ?? [])]),
          ],
        }
      : {}),
  };
}

/** The fields `not` rules out: `{not: {required: [x]}}`, alone or in an `anyOf`. */
function ruledOut(schema: Row): string[] {
  const single = (item: Row) =>
    item?.required?.length === 1 && Object.keys(item).length === 1
      ? [item.required[0] as string]
      : [];
  const not = schema.not;
  if (!isObject(not)) return [];
  return Array.isArray(not.anyOf) && Object.keys(not).length === 1
    ? not.anyOf.flatMap(single)
    : single(not);
}

/** The object schema that holds for this value: `allOf`, the branch of `if`
 * that applies, and what the present fields require. Fields that a condition
 * rules out are gone from `properties`. */
export function effective(schema: Row, value: unknown, root: Row): Row {
  const {
    allOf,
    if: test,
    then,
    else: otherwise,
    ...own
  } = resolve(schema, root);
  let out: Row = own;
  const excluded = new Set(ruledOut(own));
  const apply = (part: unknown) => {
    if (!isObject(part)) return;
    const branch = effective(part, value, root);
    ruledOut(resolve(part, root)).forEach((key) => excluded.add(key));
    const { not: _, ...rest } = branch;
    out = merge(out, rest);
  };
  (allOf ?? []).forEach(apply);
  if (test !== undefined) apply(matches(test, value, root) ? then : otherwise);
  if (isObject(value))
    for (const key of Object.keys(value)) {
      const needs = out.dependentRequired?.[key];
      if (needs) out = merge(out, { required: needs });
      apply(out.dependentSchemas?.[key]);
    }
  if (!excluded.size) return out;
  return {
    ...out,
    properties: Object.fromEntries(
      Object.entries(out.properties ?? {}).filter(
        ([key]) => !excluded.has(key),
      ),
    ),
    ...(out.required
      ? { required: out.required.filter((key: string) => !excluded.has(key)) }
      : {}),
  };
}

/** The one type a field is edited as; `null` beside it only makes it optional. */
export function typeOf(schema: Row): string | undefined {
  const types = [schema.type ?? []].flat().filter((type) => type !== "null");
  if (types.length === 1) return types[0];
  if (types.length) return undefined;
  if (schema.properties) return "object";
  if (schema.items) return "array";
  const values = schema.enum ?? ("const" in schema ? [schema.const] : []);
  return values.length && values.every((v: unknown) => typeof v === "string")
    ? "string"
    : undefined;
}

/** The alternatives a person chooses among. An `anyOf` that only adds
 * conditions to the fields beside it is not a choice. */
export function alternatives(schema: Row, root: Row): Row[] | undefined {
  const branches = schema.oneOf ?? schema.anyOf;
  if (!Array.isArray(branches) || schema.properties) return undefined;
  const { oneOf: _one, anyOf: _any, ...shared } = schema;
  const all = branches.map((branch: Row) =>
    merge(shared, resolve(branch, root)),
  );
  return all.every(
    (branch) => typeOf(branch) || branch.enum || "const" in branch,
  )
    ? all
    : undefined;
}

/** Orders field names: the required ones as the contract lists them, then the
 * rest as they stand. The Host sends `properties` sorted by name. */
export function requiredFirst(required: string[] = []) {
  const rank = new Map(required.map((key, index) => [key, index]));
  const of = (key: string) => rank.get(key) ?? required.length;
  return (a: string, b: string) => of(a) - of(b);
}

export type FieldRow = {
  path: string;
  type: string;
  required: "yes" | "no" | "conditional";
  constraints: string[];
  fallback?: string;
  description?: string;
};

const show = (value: unknown) =>
  typeof value === "string" ? value : JSON.stringify(value);

const typeNames: Record<string, string> = {
  string: "文本",
  integer: "整数",
  number: "数字",
  boolean: "布尔",
  object: "对象",
  array: "列表",
};

function typeText(schema: Row, root: Row): string {
  if (schema.enum || "const" in schema) return "固定取值";
  const type = typeOf(schema);
  if (type === "array") {
    const item = resolve(schema.items, root);
    return schema.items ? `列表（${typeText(item, root)}）` : "列表";
  }
  if (type === "string" && schema.format) return `文本（${schema.format}）`;
  return type ? (typeNames[type] ?? type) : "任意 JSON";
}

export function constraintsOf(schema: Row): string[] {
  const out: string[] = [];
  const range = (low: unknown, high: unknown, unit: string) => {
    if (low != null && high != null) out.push(`${low}–${high}${unit}`);
    else if (low != null) out.push(`至少 ${low}${unit}`);
    else if (high != null) out.push(`至多 ${high}${unit}`);
  };
  if ("const" in schema) out.push(`固定为 ${show(schema.const)}`);
  if (schema.enum) out.push(`可选 ${schema.enum.map(show).join("、")}`);
  range(schema.minLength, schema.maxLength, " 个字符");
  range(schema.minItems, schema.maxItems, " 项");
  range(schema.minProperties, schema.maxProperties, " 个键");
  range(schema.minimum, schema.maximum, "");
  if (schema.exclusiveMinimum != null)
    out.push(`大于 ${schema.exclusiveMinimum}`);
  if (schema.exclusiveMaximum != null)
    out.push(`小于 ${schema.exclusiveMaximum}`);
  if (schema.uniqueItems) out.push("不能重复");
  if (schema.pattern === "\\S") out.push("不能为空");
  else if (schema.pattern) out.push(`格式 ${schema.pattern}`);
  return out;
}

/** Every field of a schema as one flat table, nested fields by their path. */
export function describeFields(
  schema: Row | undefined,
  root: Row = schema ?? {},
  prefix = "",
  depth = 0,
): FieldRow[] {
  const top = resolve(schema, root);
  const conditional = new Set<string>();
  const parts: Row[] = [];
  const visit = (part: Row, always: boolean) => {
    const own = resolve(part, root);
    parts.push(own);
    if (!always)
      (own.required ?? []).forEach((key: string) => conditional.add(key));
    Object.values(own.dependentRequired ?? {}).forEach((keys) =>
      (keys as string[]).forEach((key) => conditional.add(key)),
    );
    (own.allOf ?? []).forEach((item: Row) => visit(item, always));
    for (const branch of [
      own.then,
      own.else,
      ...(own.oneOf ?? own.anyOf ?? []),
    ])
      if (isObject(branch)) visit(branch, false);
  };
  visit(top, true);
  const properties: Row = {};
  for (const part of parts)
    for (const [key, field] of Object.entries(part.properties ?? {}))
      properties[key] ??= field;
  const always = new Set<string>([
    ...(top.required ?? []),
    ...(top.allOf ?? []).flatMap(
      (part: Row) => resolve(part, root).required ?? [],
    ),
  ]);
  const first = requiredFirst([...always]);
  const ordered = Object.entries(properties).sort(([a], [b]) => first(a, b));
  return ordered.flatMap(([key, raw]) => {
    const field = resolve(raw as Row, root);
    const path = prefix + key;
    const row: FieldRow = {
      path,
      type: typeText(field, root),
      required: always.has(key)
        ? "yes"
        : conditional.has(key)
          ? "conditional"
          : "no",
      constraints: constraintsOf(field),
      ...("default" in field ? { fallback: show(field.default) } : {}),
      ...((field.description ?? field.title)
        ? { description: field.description ?? field.title }
        : {}),
    };
    if (depth >= 6) return [row];
    const item = typeOf(field) === "array" ? resolve(field.items, root) : field;
    const inner = typeOf(field) === "array" ? `${path}[].` : `${path}.`;
    return [row, ...describeFields(item, root, inner, depth + 1)];
  });
}
