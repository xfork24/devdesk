// Pure checking for the SDK's bounded model grammar. Binding pointers stop at a
// declared field. An opaque object cannot prove the type of its children.
import { Failure } from "./sdk.mjs";

export const entries = (items = {}) =>
  Object.entries(items).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
export const object = (items, transform) =>
  Object.fromEntries(entries(items).map(transform));

export function lookup(items, key, location) {
  if (!items || !Object.hasOwn(items, key))
    throw new Failure(`${location} 引用了未定义的 ${key}`);
  return items[key];
}

const scalar = (val) =>
  Number.isSafeInteger(val)
    ? "integer"
    : Array.isArray(val)
      ? "array"
      : typeof val;

export function match(field, value, path) {
  if (
    value == null ||
    (scalar(value) !== field.type &&
      !(field.type === "number" && typeof value === "number")) ||
    (field.enum && !field.enum.includes(value)) ||
    value < field.minimum ||
    value > field.maximum
  )
    throw new Failure(
      `${path} 应为 ${JSON.stringify(field)}，实际为 ${JSON.stringify(value)}`,
    );
}

export function shape(fields, path, lifecycle) {
  const required = [];
  const properties = object(fields, ([key, field]) => {
    const { optional, unit, ...spec } =
      typeof field === "string" ? { type: field } : field;
    const here = `${path}/fields/${key}`;
    if (!optional) required.push(key);
    if (
      (unit && spec.type !== "integer") ||
      (spec.format && spec.type !== "string") ||
      ((spec.minimum !== undefined || spec.maximum !== undefined) &&
        (!["integer", "number"].includes(spec.type) ||
          spec.minimum > spec.maximum ||
          (spec.type === "integer" &&
            [spec.minimum, spec.maximum].some(
              (v) => v !== undefined && !Number.isSafeInteger(v),
            ))))
    )
      throw new Failure(`${here} 需要一致类型、有效上下界及整数计量单位`);
    for (const val of spec.enum ?? []) match(spec, val, here);
    if (unit) spec["x-unit"] = unit;
    return [key, spec];
  });
  const schema = { type: "object", required, properties };
  if (Object.values(properties).some((field) => field.format))
    schema["x-devdesk-formats"] = true;
  if (lifecycle) {
    const { field, initial, transitions } = lifecycle;
    const states = lookup(properties, field, path);
    if (
      !required.includes(field) ||
      states.type !== "string" ||
      !states.enum?.includes(initial)
    )
      throw new Failure(`${path} 生命周期需要包含起点的必填状态枚举`);
    const reached = new Set([initial]);
    const active = new Set(),
      finished = new Set();
    function visit(state) {
      if (active.has(state))
        throw new Failure(`${path} 状态 ${state} 存在无界循环`);
      if (finished.has(state)) return;
      active.add(state);
      for (const next of Object.hasOwn(transitions, state)
        ? transitions[state]
        : []) {
        if (!states.enum.includes(next))
          throw new Failure(`${path} 未声明目标状态 ${next}`);
        reached.add(next);
        visit(next);
      }
      active.delete(state);
      finished.add(state);
    }
    visit(initial);
    if (
      [...states.enum, ...Object.keys(transitions)].some((s) => !reached.has(s))
    )
      throw new Failure(`${path} 存在不可达的状态或转换`);
    schema["x-devdesk-lifecycle"] = lifecycle;
  }
  return schema;
}

export function resolveBindings(step, path, inputs, previous, shapes) {
  const parents = new Set();
  for (const id of step.after ?? []) {
    const predecessor = lookup(previous, id, path);
    parents.add(id);
    for (const ancestor of predecessor.parents) parents.add(ancestor);
  }
  function read(value, location, probe = false) {
    if (Object.hasOwn(value, "literal"))
      throw new Failure(`${location} 条件必须引用实际输入或前序输出`);
    const item = value.step && lookup(previous, value.step, location);
    if (
      item &&
      (!parents.has(value.step) ||
        (item.step.when &&
          JSON.stringify(step.when) !== JSON.stringify(item.step.when)))
    )
      throw new Failure(
        `${location} 未依赖 ${value.step} 或其分支不能保证交付`,
      );
    const source = item
      ? { step: value.step, port: item.step.port ?? "result" }
      : { step: "$input", port: value.input };
    const schema =
      shapes[item ? item.step.output : lookup(inputs, value.input, location)];
    let field = schema;
    if (value.pointer !== undefined) source.pointer = value.pointer;
    if (value.pointer) {
      const key = value.pointer.slice(1);
      field = lookup(schema.properties, key, location);
      if (!probe && !schema.required.includes(key))
        throw new Failure(`${location} ${key} 为可选值，不能直接绑定`);
    }
    return { field, source };
  }

  function predicate(rule, depth = 0) {
    if (depth > 16) throw new Failure(`${path}/when 条件嵌套过深`);
    for (const op of ["all", "any"])
      if (rule[op])
        return { op, rules: rule[op].map((r) => predicate(r, depth + 1)) };
    const { source, field } = read(
      rule.exists ?? rule.equals,
      path + "/when",
      true,
    );
    if (rule.exists) return { op: "exists", source };
    match(field, rule.value, path + "/when");
    return { op: "equals", source, value: rule.value };
  }
  const types = new Map();
  const args = object(step.arguments, ([key, value]) => {
    if (Object.hasOwn(value, "literal")) {
      types.set(key, { type: scalar(value.literal) });
      return [key, { type: "constant", value: value.literal }];
    }
    const { source, field } = read(value, path + "/arguments/" + key);
    types.set(key, field);
    return [key, { type: "source", source }];
  });
  previous[step.id] = { step, parents };
  return {
    args,
    condition: step.when ? predicate(step.when) : undefined,
    types,
  };
}

export function checkPorts(shape, types, path) {
  if (!shape) return;
  for (const key of shape.required ?? [])
    if (!types.has(key)) throw new Failure(`${path}/${key} 缺少必要端口`);
  for (const [key, field] of types) {
    const spec = shape.properties?.[key];
    if (!spec && shape.additionalProperties === false)
      throw new Failure(`${path}/${key} 未声明`);
    if (!spec) continue;
    const expected = [spec.type].flat();
    if (
      (spec.type &&
        field.type &&
        !expected.includes(field.type) &&
        !(expected.includes("number") && field.type === "integer")) ||
      spec["x-unit"] !== field["x-unit"]
    )
      throw new Failure(
        `${path}/${key} 类型或单位不匹配，应为 ${JSON.stringify(spec)}，实际为 ${JSON.stringify(field)}`,
      );
  }
}
