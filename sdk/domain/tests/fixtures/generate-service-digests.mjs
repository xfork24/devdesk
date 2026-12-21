// 重新生成 service-digests.json：node sdk/domain/tests/fixtures/generate-service-digests.mjs。
// 改了用例后两边测试都要通过（SDK 的 node --test 和 devdesk-adapters 的 service_digests_agree_with_the_sdk_case_table）。
import { writeFileSync } from "node:fs";
import { serviceDigests } from "../../lib/service-digests.mjs";
const schema = { type: "object", required: ["b", "a"], properties: { "名称": { type: "string", description: "中文键与转义 \"\\\n\t" }, a: { type: "integer", minimum: 0 }, B: { type: "number" } } };
const svc = (id, handler, extra = {}) => ({ id, version: 1, title: `服务 ${id}`, handler, modes: ["none"], input_schema: schema, output_schema: { type: "object" }, ...extra });
const base = (services, handlers) => ({ format: 2, id: "sample", version: "1.0.0", domain_protocol: 3,
  businesses: [{ id: "daily", title: "Daily", services: services.map(({ id, version }) => ({ id, version })) }],
  services, runtime: { entry: "runtime/worker.mjs", handlers } });
const h = (entry) => ({ input_schema: { type: "object" }, output_schema: { type: "object" }, ...(entry ? { entry } : {}) });
const cases = [
  {
    name: "v3: each service has its own linked module",
    manifest: base(
      [svc("sample.report", "sample.report.process", { max_files: 3 }), svc("sample.query", "sample.query.process")],
      { "sample.report.process": h("services/report/handler.mjs"), "sample.query.process": h("services/query/handler.mjs") },
    ),
    files: {
      "runtime/worker.mjs": "// v3 stub\nexport const handlers = {};\n",
      "services/report/handler.mjs": "// devdesk-domain bundle 1: services/report/src/handler.mjs + text@1.2.0\nexport const handlers = { \"sample.report.process\": () => ({}) };\n",
      "services/query/handler.mjs": "export const handlers = { \"sample.query.process\": () => ({ q: \"中文\" }) };\n",
    },
  },
  {
    name: "v2: services sharing runtime.entry share its code digest",
    manifest: base(
      [svc("sample.report", "sample.report.process"), svc("sample.query", "sample.query.process", { min_files: 0 })],
      { "sample.report.process": h(), "sample.query.process": h() },
    ),
    files: { "runtime/worker.mjs": "export const handlers = { \"sample.report.process\": () => ({}), \"sample.query.process\": () => ({}) };\n" },
  },
];
for (const item of cases) item.expected = serviceDigests(item.manifest, Object.fromEntries(Object.entries(item.files).map(([k, v]) => [k, Buffer.from(v)])));
writeFileSync(new URL("./service-digests.json", import.meta.url),
  JSON.stringify({ description: "SDK 的 serviceDigests 与 Host 的 service_digests 共用的用例表：两边对每个用例都必须算出 expected。", cases }, null, 2) + "\n");
console.log(JSON.stringify(cases.map((c) => c.expected), null, 1).slice(0, 600));
