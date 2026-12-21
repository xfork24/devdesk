// A declaration may project scalar fields, require text and optionally produce
// a JSON receipt. No model string is evaluated as code or used as a source path.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { Failure } from "./sdk.mjs";
import { isV3, mergeServices } from "./layout.mjs";
import { TEMPLATE_ID, TEMPLATE_VERSION } from "./template.mjs";

/** The platform's standard service page for one service: the fixed template
 * followed by one line naming the service. Both acceptance checks compare a
 * delivered page with this exact text (the title may differ). */
export function servicePageModule(service) {
  return (
    readFileSync(new URL("./service-page.mjs", import.meta.url), "utf8") +
    "\nconst service = " +
    JSON.stringify({
      id: service.id,
      version: service.version,
      title: service.title,
    }) +
    ";\n"
  );
}

/** `devdesk-domain service-page DIR [--service ID]`: give a workbench
 * business the standard page for its service. Writes ui/web/service.mjs,
 * the page contribution, the business entry and the home binding; leaves
 * everything the acceptance criteria sign (services, requires) untouched. */
export function writeServicePage(directory, serviceId) {
  const manifestPath = path.join(directory, "domain.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  // 包结构 v3 的服务契约在 services/<服务>/service.json。
  const services = isV3(directory)
    ? (mergeServices(directory, manifest).declared.services ?? [])
    : (manifest.services ?? []);
  const offered = services.filter((s) =>
    serviceId
      ? s.id === serviceId
      : typeof s.handler === "string" && s.internal !== true,
  );
  check(offered.length === 1, "请用 --service 指定唯一的对外服务");
  const service = offered[0];
  const business = (manifest.businesses ?? []).find((b) =>
    (b.services ?? []).some(
      (s) => s.id === service.id && s.version === service.version,
    ),
  );
  check(business, "没有列出该服务的业务");
  const entry = "ui/web/service.mjs";
  const contribution = service.id + ".workbench";
  const title = business.title ?? service.title;
  mkdirSync(path.join(directory, "ui", "web"), { recursive: true });
  writeFileSync(
    path.join(directory, entry),
    servicePageModule({ id: service.id, version: service.version, title }),
  );
  const ui = manifest.ui ?? {
    contributions: "ui/contributions.json",
    targets: [],
  };
  // The page this replaces: its bindings and their contributions go.
  const replaced = new Set([contribution]);
  for (const target of ui.targets)
    for (const binding of target.bindings ?? [])
      if (binding.entry === entry) replaced.add(binding.contribution);
  const contributionsPath = path.join(directory, ui.contributions);
  const contributions = existsSync(contributionsPath)
    ? JSON.parse(readFileSync(contributionsPath, "utf8")).filter(
        (c) => !replaced.has(c.id),
      )
    : [];
  contributions.push({
    id: contribution,
    title,
    kind: "collection",
    context: "project",
    projection: true,
    query: "query.workspace",
    fields: [],
  });
  writeFileSync(
    contributionsPath,
    JSON.stringify(contributions, null, 2) + "\n",
  );
  if (!ui.targets.length)
    ui.targets.push({
      renderer: "web.react",
      sdk: 1,
      isolation: "iframe",
      bindings: [],
    });
  for (const target of ui.targets)
    target.bindings = (target.bindings ?? []).filter(
      (b) => !replaced.has(b.contribution),
    );
  for (const target of ui.targets)
    for (const binding of target.bindings)
      if (binding.home) binding.home = false;
  ui.targets[0].bindings.push({
    contribution,
    entry,
    export: "Workbench",
    home: true,
  });
  manifest.ui = ui;
  business.entry = entry;
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n");
  return { entry, contribution, service: service.id, version: service.version };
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
      service.modes[0] === "none" &&
      ["external", "headless", "internal"].includes(
        model.frontend ?? "external",
      ),
    "仅声明装配支持直接交付，交互式处理器请通过领域研发交付",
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
          (!output.required.includes(out) || input.required.includes(key)) &&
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
  const context = { mapping, nonempty, file: model.file };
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
  files.set(`${directory}/service.json`, { ...service, handler });
  files.set(
    `${directory}/CHANGELOG.md`,
    `# ${service.id}\n\n## v${service.version}\n\n- 由声明模型生成。\n`,
  );
  files.set(
    `${directory}/src/handler.mjs`,
    [
      "const spec = " + JSON.stringify(context) + ";",
      "function process({input, state, receipt}) {",
      "  for (const key of spec.nonempty) if (!input[key]?.trim()) return {state:null,effect:{kind:'fail',code:'missing_text',message:key+' 不能为空'}};",
      "  const result = Object.fromEntries(Object.entries(spec.mapping).filter(([,key]) => Object.hasOwn(input,key)).map(([out,key]) => [out,input[key]]));",
      "  if (spec.file && !state) return {state:{saved:true},effect:{kind:'file',name:spec.file,content:result}};",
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
  if (model.frontend === "internal") {
    const entry = "ui/web/service.mjs",
      contribution = domain.id + ".validation";
    declaration.businesses[0].entry = entry;
    declaration.requires = { rpc: ["query.workspace"] };
    declaration.ui = {
      contributions: "ui/contributions.json",
      targets: [
        {
          renderer: "web.react",
          sdk: 1,
          isolation: "iframe",
          bindings: [{ contribution, entry, export: "Validation", home: true }],
        },
      ],
    };
    files.set(declaration.ui.contributions, [
      {
        id: contribution,
        title: business.title,
        kind: "collection",
        context: "project",
        projection: true,
        query: "query.workspace",
        fields: [],
      },
    ]);
    files.set(
      entry,
      servicePageModule({
        id: service.id,
        version: service.version,
        title: business.title,
      }),
    );
  }
  return files;
}
