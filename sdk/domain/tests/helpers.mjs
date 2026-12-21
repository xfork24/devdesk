// 测试用：在临时目录里写一个包。
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

export function writePackage(files) {
  const root = mkdtempSync(path.join(os.tmpdir(), "devdesk-sdk-test-"));
  for (const [name, body] of Object.entries(files)) {
    const file = path.join(root, name);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, typeof body === "string" ? body : `${JSON.stringify(body, null, 2)}\n`);
  }
  return root;
}

const schema = { type: "object" };
export const contract = (pkg, name, extra = {}) => ({
  id: `${pkg}.${name}`, version: 1, title: name, handler: `${pkg}.${name}.process`,
  modes: ["none"], input_schema: schema, output_schema: schema, ...extra,
});
export const declaration = (pkg, names) => ({
  id: pkg, version: "0.1.0",
  runtime: {
    entry: "runtime/worker.mjs",
    handlers: Object.fromEntries(names.map((name) => [`${pkg}.${name}.process`, { entry: `services/${name}/handler.mjs` }])),
  },
});
