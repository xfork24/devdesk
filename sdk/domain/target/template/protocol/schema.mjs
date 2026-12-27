// Checks a value against one definition of target-protocol.schema.json. It knows only the
// keywords that file uses and refuses to start on any other, so it cannot pass over a rule.
const NOTES = new Set(["$schema", "$id", "$defs", "title", "description", "default"]);
const CHILDREN = ["if", "then", "else", "not", "items"];
const LISTS = ["allOf", "anyOf"];

const kind = (value) =>
  value === null ? "null" : Array.isArray(value) ? "array" : typeof value;
const isType = (value, type) =>
  type === "integer" ? Number.isInteger(value) : kind(value) === type;

const RULES = {
  type: (value, type) => isType(value, type) || `应为 ${type}`,
  const: (value, wanted) => value === wanted || `应为 ${JSON.stringify(wanted)}`,
  enum: (value, allowed) => allowed.includes(value) || `应为 ${allowed.join("、")} 之一`,
  minimum: (value, least) => typeof value !== "number" || value >= least || `不能小于 ${least}`,
  maximum: (value, most) => typeof value !== "number" || value <= most || `不能大于 ${most}`,
  minLength: (value, least) => typeof value !== "string" || [...value].length >= least || "太短",
  maxLength: (value, most) => typeof value !== "string" || [...value].length <= most || "太长",
  minItems: (value, least) => !Array.isArray(value) || value.length >= least || "项数不足",
  pattern: (value, text) =>
    typeof value !== "string" || new RegExp(text, "u").test(value) || "格式不符",
};

function supported(schema, at = "#") {
  for (const [name, rule] of Object.entries(schema)) {
    if (name === "$defs" || name === "properties")
      for (const [key, child] of Object.entries(rule)) supported(child, `${at}/${name}/${key}`);
    else if (CHILDREN.includes(name)) supported(rule, `${at}/${name}`);
    else if (LISTS.includes(name)) rule.forEach((child, n) => supported(child, `${at}/${name}/${n}`));
    else if (name === "additionalProperties" ? rule !== false : !NOTES.has(name) && !RULES[name] && !["$ref", "required"].includes(name))
      throw new Error(`Schema 用到了本检查器不支持的关键字：${at}/${name}`);
  }
}

/** `check(name, value)` lists what is wrong with `value` as `$defs/<name>`. */
export function checker(document) {
  supported(document);
  const passes = (schema, value) => visit(schema, value, "").length === 0;

  function object(schema, value, at) {
    const problems = [];
    for (const name of schema.required ?? [])
      if (!Object.hasOwn(value, name)) problems.push(`${at}/${name} 缺少`);
    for (const [name, child] of Object.entries(value)) {
      const known = schema.properties && Object.hasOwn(schema.properties, name);
      if (known) problems.push(...visit(schema.properties[name], child, `${at}/${name}`));
      else if (schema.additionalProperties === false) problems.push(`${at}/${name} 不在协议中`);
    }
    return problems;
  }

  function visit(schema, value, at) {
    const problems = [];
    for (const [name, rule] of Object.entries(schema)) {
      const verdict = RULES[name]?.(value, rule) ?? true;
      if (verdict !== true) problems.push(`${at || "/"} ${verdict}`);
    }
    if (schema.$ref) problems.push(...visit(document.$defs[schema.$ref.split("/").at(-1)], value, at));
    if (kind(value) === "object") problems.push(...object(schema, value, at));
    if (Array.isArray(value) && schema.items)
      value.forEach((item, n) => problems.push(...visit(schema.items, item, `${at}/${n}`)));
    for (const child of schema.allOf ?? []) problems.push(...visit(child, value, at));
    if (schema.anyOf && !schema.anyOf.some((child) => passes(child, value))) {
      // `null` or something: say what is wrong with the something.
      problems.push(...visit(schema.anyOf.at(-1), value, at));
    }
    if (schema.not && passes(schema.not, value)) problems.push(`${at || "/"} 含有不允许的内容`);
    if (schema.if) {
      const branch = passes(schema.if, value) ? schema.then : schema.else;
      if (branch) problems.push(...visit(branch, value, at));
    }
    return problems;
  }

  return (name, value) => {
    if (!document.$defs[name]) throw new Error(`Schema 没有定义 ${name}`);
    return [...new Set(visit(document.$defs[name], value, ""))];
  };
}
