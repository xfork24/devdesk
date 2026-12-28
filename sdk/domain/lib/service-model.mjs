// A declaration may project scalar fields, require text and optionally produce
// a JSON receipt. No model string is evaluated as code or used as a source path.
import { readFileSync } from "node:fs";
import path from "node:path";
import { reviewPlan, reviewFiles } from "./review-model.mjs";
import { Failure } from "./sdk.mjs";
import { isV3, mergeServices } from "./layout.mjs";
import { TEMPLATE_ID, TEMPLATE_VERSION } from "./template.mjs";

/** Resolve a platform route without changing the source or granting UI access. */
export function servicePageRoute(directory, serviceId) {
  const manifestPath = path.join(directory, "domain.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  // 包结构 v3 的服务契约在 services/<服务>/service.json。
  const services = isV3(directory)
    ? (mergeServices(directory, manifest).declared.services ?? [])
    : (manifest.services ?? []);
  const offered = services.filter((s) =>
    (!serviceId || s.id === serviceId) && typeof s.handler === "string" && s.internal !== true,
  );
  check(offered.length === 1, "请用 --service 指定唯一的对外服务");
  const service = offered[0];
  const business = (manifest.businesses ?? []).find((b) =>
    (b.services ?? []).some(
      (s) => s.id === service.id && s.version === service.version,
    ),
  );
  check(business, "没有列出该服务的业务");
  return "/?" + new URLSearchParams({
    domain: manifest.id,
    view: "service:" + service.id + "@" + service.version,
  });
}

function check(ok, message) {
  if (!ok) throw new Failure(message);
}

function fields(value, names, required) {
  check(
    value &&
      typeof value === "object" &&
      !Array.isArray(value) &&
      Object.keys(value).every((key) => names.includes(key)) &&
      required.every((key) => Object.hasOwn(value, key)),
    "服务模型存在未知字段或缺少必要字段",
  );
}

export function compileService(model) {
  fields(
    model,
    [
      "schema_version",
      "kind",
      "domain",
      "business",
      "service",
      "mapping",
      "nonempty",
      "file",
      "example",
      "frontend",
      "review",
    ],
    [
      "schema_version",
      "kind",
      "domain",
      "business",
      "service",
      "mapping",
      "example",
    ],
  );
  const { domain, business, service, mapping, nonempty = [], example } = model;
  fields(
    domain,
    ["id", "version", "revision", "name"],
    ["id", "version", "revision"],
  );
  fields(business, ["id", "title", "description"], ["id", "title"]);
  fields(
    service,
    ["id", "version", "title", "input_schema", "output_schema", "modes"],
    ["id", "version", "title", "input_schema", "output_schema", "modes"],
  );
  check(
    model.schema_version === 1 &&
      model.kind === "service" &&
      Number.isSafeInteger(domain.revision) &&
      domain.revision >= 1 &&
      /^[a-z][a-z0-9-]*$/.test(domain.id) &&
      service.id.startsWith(domain.id + ".") &&
      service.modes?.length === 1 &&
      service.modes[0] === (model.review === undefined ? "none" : "interactive") &&
      ["external", "headless", "internal", "workbench"].includes(
        model.frontend ?? "external",
      ),
    "直接交付须选 none，声明 review 须选 interactive。其他交互请使用自定义处理器",
  );
  const input = service.input_schema,
    output = service.output_schema;
  function inline(value) {
    return (
      value === null ||
      typeof value !== "object" ||
      (!Object.hasOwn(value, "$file") && Object.values(value).every(inline))
    );
  }
  check(inline(service), "声明装配必须内联输入输出契约");
  check(
    ["input_schema", "output_schema"].every((key) => {
      const type = service[key];
      return (
        type &&
        type.additionalProperties === false &&
        Array.isArray(type.required) &&
        type.required.every((key) => Object.hasOwn(type.properties ?? {}, key))
      );
    }),
    "声明模型须明确必填字段并关闭额外属性",
  );
  check(
    input.type === "object" &&
      output.type === "object" &&
      input.properties &&
      output.properties &&
      example &&
      typeof example === "object" &&
      !Array.isArray(example),
    "请提供对象输入、输出和示例",
  );
  const simple = (name) =>
    /^[A-Za-z][A-Za-z0-9_]*$/.test(name) &&
    !["constructor", "prototype"].includes(name);
  check(
    mapping &&
      typeof mapping === "object" &&
      !Array.isArray(mapping) &&
      Object.keys(mapping).length &&
      Object.entries(mapping).every(
        ([out, key]) =>
          simple(out) &&
          typeof key === "string" &&
          simple(key) &&
          Object.hasOwn(input.properties, key) &&
          Object.hasOwn(output.properties, out) &&
          ["string", "integer", "number", "boolean"].includes(
            input.properties[key]?.type,
          ) &&
          input.properties[key].type === output.properties[out]?.type &&
          (!output.required.includes(out) || input.required.includes(key) || model.review?.field === key) &&
          Object.hasOwn(example, key),
      ) &&
      (output.required ?? []).every((name) => Object.hasOwn(mapping, name)) &&
      Array.isArray(nonempty) &&
      nonempty.every(
        (key) =>
          simple(key) &&
          input.properties[key]?.type === "string" &&
          typeof example[key] === "string" &&
          example[key].trim(),
      ),
    "请逐项核对输入、输出、示例和非空字段",
  );
  check(
    model.file === undefined ||
      (typeof model.file === "string" &&
        /^[a-zA-Z0-9_-]+\.json$/.test(model.file)),
    "交付文件请使用安全的 JSON 名称",
  );
  const review = model.review === undefined ? undefined : reviewPlan(model);
  const context = { mapping, nonempty, file: model.file, review };
  const handler = service.id + ".process";
  // 包结构 v3：服务契约、处理器源码、测试和变更记录都在 services/<服务短名>/。
  const short = service.id.slice(domain.id.length + 1);
  check(/^[a-z0-9][a-z0-9-]{0,63}$/.test(short), "服务短名只能用小写字母、数字和 -");
  const directory = `services/${short}`;
  const declaration = {
    id: domain.id,
    version: domain.version,
    template: { id: TEMPLATE_ID, version: TEMPLATE_VERSION },
    workbench: false,
    businesses: [
      { ...business, services: [{ id: service.id, version: service.version }] },
    ],
    runtime: {
      entry: "runtime/worker.mjs",
      handlers: { [handler]: { entry: `${directory}/handler.mjs` } },
    },
  };
  const files = new Map([["domain.json", declaration]]);
  files.set(`${directory}/service.json`, {
    ...service, handler,
    ...(review && { interactions: review.interactions, resources: { execution_v1: review.execution_v1 } }),
  });
  files.set(
    `${directory}/CHANGELOG.md`,
    `# ${service.id}\n\n## v${service.version}\n\n- 由声明模型生成。\n`,
  );
  if (review) {
    reviewFiles(files, directory, handler, context, example);
    return files;
  }
  files.set(
    `${directory}/src/handler.mjs`,
    [
      "const spec = " + JSON.stringify(context) + ";",
      "function process({input, state, receipt}) {",
      "  for (const key of spec.nonempty) if (!input[key]?.trim()) return {state:null,effect:{kind:'fail',code:'missing_text',message:key+' 不能为空'}};",
      "  const result = Object.fromEntries(Object.entries(spec.mapping).filter(([,key]) => Object.hasOwn(input,key)).map(([out,key]) => [out,input[key]]));",
      "  if (spec.file && !state) return {state:{saved:true},effect:{kind:'file',name:spec.file,content:JSON.stringify(result,Object.keys(result).sort())}};",
      "  return {state:null,effect:{kind:'complete',result,files:spec.file?[receipt.file_id]:[]}};",
      "}",
      "export const handlers = {" + JSON.stringify(handler) + ": process};",
      "",
    ].join("\n"),
  );
  files.set(
    `${directory}/tests/service.test.mjs`,
    [
      'import assert from "node:assert/strict";',
      'import test from "node:test";',
      'import { handlers } from "../src/handler.mjs";',
      'test("declared service mapping",()=>{',
      "  const run=handlers[" + JSON.stringify(handler) + "];",
      "  const input=" + JSON.stringify(example) + ";",
      "  let response=run({input});",
      '  if(response.effect.kind==="file") response=run({input,state:response.state,receipt:{file_id:"receipt"}});',
      '  assert.equal(response.effect.kind,"complete");',
      "  assert.deepEqual(response.effect.result," +
        JSON.stringify(
          Object.fromEntries(
            Object.entries(mapping).map(([out, key]) => [out, example[key]]),
          ),
        ) +
        ");",
      "  for(const key of " +
        JSON.stringify(nonempty) +
        ') assert.equal(run({input:{...input,[key]:" "}}).effect.kind,"fail");',
      "});",
      "",
    ].join("\n"),
  );
  return files;
}
