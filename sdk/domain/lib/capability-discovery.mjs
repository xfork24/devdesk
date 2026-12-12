import { Failure } from "./sdk.mjs";

function isRecord(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;

  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

// Schemas and tool revisions come from the SDK. Availability comes from the
// selected Host snapshot, which may have a different extension set.
export function discoverCapabilities(sdk, catalog) {
  const {
    package_format,
    domain_protocol,
    platform_handlers,
    extensions,
    core_inputs,
    rpc,
    discovery = null,
  } = catalog;
  if (![platform_handlers, extensions, core_inputs, rpc].every(Array.isArray))
    throw new Failure("Host 能力快照缺少处理器、扩展、内核输入或 RPC 列表");

  const registered = new Set(platform_handlers);
  if (discovery !== null) {
    if (!isRecord(discovery)) throw new Failure("Host 能力详情 discovery 必须是对象");

    const handlers = Object.hasOwn(discovery, "handlers") ? discovery.handlers : undefined;
    if (!isRecord(handlers)) throw new Failure("Host 能力详情 discovery.handlers 必须是自有对象字段");

    const rpcEntries = Object.hasOwn(discovery, "rpc") ? discovery.rpc : undefined;
    if (!isRecord(rpcEntries)) throw new Failure("Host 能力详情 discovery.rpc 必须是自有对象字段");

    const sameKeys = (names, entries) =>
      new Set(names).size === names.length &&
      names.length === Object.keys(entries).length &&
      names.every((name) => Object.hasOwn(entries, name));
    if (
      discovery.schema_version !== 1 ||
      !sameKeys(platform_handlers, handlers) ||
      !sameKeys(rpc, rpcEntries)
    )
      throw new Failure("Host 的能力详情与登记列表不一致");
  }
  const tools = Object.fromEntries(
    [...sdk.tools]
      .sort(([left], [right]) => left.localeCompare(right, "en"))
      .filter(([, tool]) => tool.implementation === "platform")
      .map(([reference, tool]) => [
        reference,
        {
          handler: tool.qualified_name,
          available: registered.has(tool.qualified_name),
          input_schema: tool.input_schema,
          output_schema: tool.output_schema,
          required_capabilities: tool.capabilities ?? [],
        },
      ]),
  );
  return {
    host_version: catalog.host_version ?? catalog.version,
    package_format,
    domain_protocol,
    extensions,
    core_inputs,
    platform_handlers,
    rpc,
    discovery,
    tools,
  };
}
