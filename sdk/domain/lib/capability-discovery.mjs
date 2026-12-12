import { Failure } from "./sdk.mjs";

function validateNames(names, field, context) {
  const seen = new Set();
  for (const [index, name] of names.entries()) {
    if (typeof name !== "string" || name.trim() === "")
      throw new Failure(`${context} ${field}[${index}] 名称必须是非空白字符串`);
    if (seen.has(name))
      throw new Failure(`${context} ${field}[${index}] 名称重复`);
    seen.add(name);
  }
  return seen;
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

  const context = discovery ? "Host 能力详情关联的登记列表" : "Host 能力快照的登记列表";
  const registered = validateNames(platform_handlers, "platform_handlers", context);
  validateNames(rpc, "rpc", context);

  if (discovery) {
    const sameKeys = (names, entries) =>
      entries &&
      names.length === Object.keys(entries).length &&
      names.every((name) => Object.hasOwn(entries, name));
    if (
      discovery.schema_version !== 1 ||
      !sameKeys(platform_handlers, discovery.handlers) ||
      !sameKeys(rpc, discovery.rpc)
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
