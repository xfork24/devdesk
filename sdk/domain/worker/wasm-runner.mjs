import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { invokeWasm } from "../lib/wasm.mjs";

export function runWasmWorker(entry, request) {
  return invokeWasm(readFileSync(entry), request);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    const response = runWasmWorker(
      process.argv[2],
      JSON.parse(readFileSync(0, "utf8")),
    );
    process.stdout.write(`${JSON.stringify(response)}\n`);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
