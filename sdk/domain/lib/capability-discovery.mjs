import { Failure } from "./sdk.mjs";

function requireJsonObject(value, field) {
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    const prototype = Object.getPrototypeOf(value);
    if (prototype === Object.prototype || prototype === null) return;
  }
  throw new Failure(`Host 能力快照的 ${field} 必须为 JSON 对象`);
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
    requireJsonObject(discovery, "discovery");
    const handlers = Object.hasOwn(discovery, "handlers") ? discovery.handlers : undefined;
    requireJsonObject(handlers, "discovery.handlers");
    const rpcDetails = Object.hasOwn(discovery, "rpc") ? discovery.rpc : undefined;
    requireJsonObject(rpcDetails, "discovery.rpc");

    const sameKeys = (names, entries) =>
      new Set(names).size === names.length &&
      names.length === Object.keys(entries).length &&
      names.every((name) => Object.hasOwn(entries, name));
    if (
      discovery.schema_version !== 1 ||
      !sameKeys(platform_handlers, handlers) ||
      !sameKeys(rpc, rpcDetails)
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
