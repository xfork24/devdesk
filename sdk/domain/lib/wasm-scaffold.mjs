import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { Failure } from "./sdk.mjs";
import { wasmNodeArgs } from "./wasm.mjs";

const marker = "devdesk-wasm-abi-v1-template.ping".padEnd(160, "~");

function handlerSlot(handler) {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,159}$/.test(handler))
    throw new Failure("WASM 骨架处理器标识无效");
  return handler.padEnd(marker.length, "~");
}

export function scaffoldWasm(handler) {
  const bytes = readFileSync(new URL("./wasm-scaffold.wasm", import.meta.url));
  const offset = bytes.indexOf(marker);
  if (offset < 0 || bytes.indexOf(marker, offset + 1) >= 0)
    throw new Failure("WASM 骨架缺少唯一的处理器模板字段");
  // The padded UTF-8 field keeps every WASM section length unchanged.
  bytes.write(handlerSlot(handler), offset, marker.length, "utf8");
  return bytes;
}

export function writeWasmScaffold(directory, handler) {
  const worker = readFileSync(
    new URL("./wasm-scaffold.rs", import.meta.url),
    "utf8",
  );
  const cargo = `[package]
name = "devdesk-domain-worker"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[workspace]

[dependencies]
serde_json = "1"

[profile.release]
opt-level = "z"
lto = true
panic = "abort"
strip = true
`;
  const module = scaffoldWasm(handler);
  mkdirSync(path.join(directory, "src"), { recursive: true });
  writeFileSync(path.join(directory, "Cargo.toml"), cargo);
  writeFileSync(
    path.join(directory, "src", "lib.rs"),
    worker.replace(marker, handlerSlot(handler)),
  );
  writeFileSync(path.join(directory, "runtime", "worker.wasm"), module);
  writeFileSync(
    path.join(directory, "tests", "handlers.test.mjs"),
    `import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";

test("${handler} responds via WASM ABI v1", () => {
  const request = { jsonrpc: "2.0", id: "ping", method: "invoke", params: { handler: "${handler}", input: {}, core: {} } };
  const args = ${JSON.stringify(wasmNodeArgs)};
  const response = spawnSync(process.execPath, [...args, process.env.DEVDESK_WASM_RUNNER, "runtime/worker.wasm"], {
    input: JSON.stringify(request), encoding: "utf8", timeout: 15_000,
  });
  assert.ifError(response.error);
  assert.equal(response.status, 0, response.stderr);
  assert.deepEqual(JSON.parse(response.stdout), { jsonrpc: "2.0", id: "ping", result: { pong: "${handler}" } });
});
`,
  );
}
