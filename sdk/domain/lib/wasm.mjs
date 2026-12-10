import { Failure } from "./sdk.mjs";

const MAX_BYTES = 2 * 1024 * 1024;
const MAX_MEMORY_PAGES = 2048;
const MAX_MEMORY_BYTES = MAX_MEMORY_PAGES * 65536;
const magic = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
export const wasmNodeArgs = [`--wasm-max-mem-pages=${MAX_MEMORY_PAGES}`];

// Importing Wasm functions with these types lets the engine verify exact signatures.
// JS function calls alone accept an extra argument to a guest function of lower arity.
let signatureChecker;

function checkSignatures(exports) {
  signatureChecker ??= new WebAssembly.Module(
    Buffer.concat([
      magic,
      // Type section: (i32) -> i32 and (i32, i32) -> i64.
      Buffer.from([1, 12, 2, 96, 1, 127, 1, 127, 96, 2, 127, 127, 1, 126]),
      // Import section: guest.devdesk_alloc (type 0), guest.devdesk_handle (type 1).
      Buffer.from([2, 46, 2, 5]),
      Buffer.from("guest"),
      Buffer.from([13]),
      Buffer.from("devdesk_alloc"),
      Buffer.from([0, 0, 5]),
      Buffer.from("guest"),
      Buffer.from([14]),
      Buffer.from("devdesk_handle"),
      Buffer.from([0, 1]),
    ]),
  );
  try {
    new WebAssembly.Instance(signatureChecker, { guest: exports });
  } catch (error) {
    throw new Failure(`WASM ABI v1 函数签名无效：${error.message}`);
  }
}

export function inspectWasmModule(bytes) {
  if (bytes.byteLength > MAX_BYTES)
    throw new Failure("WASM 模块超过 2 MiB 上限");
  const view = ArrayBuffer.isView(bytes)
    ? Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    : Buffer.from(bytes);
  if (!view.subarray(0, magic.length).equals(magic))
    throw new Failure("WASM magic 或二进制版本无效");
  let module;
  try {
    module = new WebAssembly.Module(view);
  } catch (error) {
    throw new Failure(`WASM 模块无效：${error.message}`);
  }
  if (WebAssembly.Module.imports(module).length)
    throw new Failure("WASM ABI v1 禁止任何导入（包括 WASI）");
  const exports = new Map(
    WebAssembly.Module.exports(module).map(({ name, kind }) => [name, kind]),
  );
  for (const [name, kind] of [
    ["memory", "memory"],
    ["devdesk_alloc", "function"],
    ["devdesk_handle", "function"],
  ]) {
    if (exports.get(name) !== kind)
      throw new Failure(`WASM ABI v1 缺少 ${name} 导出`);
  }
  return module;
}

export function invokeWasm(bytes, request) {
  if (
    request?.jsonrpc !== "2.0" ||
    !(typeof request.id === "string" || Number.isFinite(request.id)) ||
    typeof request.method !== "string"
  )
    throw new Failure("WASM 请求需要 JSON-RPC 2.0、方法和请求 ID");
  const input = Buffer.from(
    JSON.stringify({
      id: request.id,
      jsonrpc: request.jsonrpc,
      method: request.method,
      params: request.params ?? {},
    }),
  );
  if (input.length > MAX_BYTES) throw new Failure("WASM 请求超过 2 MiB 上限");
  const { exports } = new WebAssembly.Instance(inspectWasmModule(bytes));
  checkSignatures(exports);
  const { memory, devdesk_alloc: allocate, devdesk_handle: handle } = exports;
  const pointer = allocate(input.length);
  if (
    !Number.isInteger(pointer) ||
    pointer < 0 ||
    memory.buffer.byteLength > MAX_MEMORY_BYTES ||
    pointer + input.length > memory.buffer.byteLength
  )
    throw new Failure("WASM 请求内存范围无效");
  new Uint8Array(memory.buffer).set(input, pointer);
  const result = handle(pointer, input.length);
  if (typeof result !== "bigint")
    throw new Failure("WASM devdesk_handle 必须返回 i64");
  const packed = BigInt.asUintN(64, result);
  const outPointer = Number(packed >> 32n);
  const outLength = Number(packed & 0xffffffffn);
  if (
    !outLength ||
    outLength > MAX_BYTES ||
    memory.buffer.byteLength > MAX_MEMORY_BYTES ||
    outPointer + outLength > memory.buffer.byteLength
  )
    throw new Failure("WASM 响应内存范围无效");
  const response = JSON.parse(
    new TextDecoder("utf-8", { fatal: true }).decode(
      new Uint8Array(memory.buffer, outPointer, outLength),
    ),
  );
  if (
    response?.jsonrpc !== "2.0" ||
    response.id !== request.id ||
    Object.hasOwn(response, "result") === Object.hasOwn(response, "error")
  )
    throw new Failure("WASM 响应的 JSON-RPC 版本、请求 ID 或结果无效");
  return response;
}
