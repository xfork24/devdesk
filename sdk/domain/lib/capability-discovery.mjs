import { Failure } from "./sdk.mjs";
import { digest } from "./model-revision.mjs";

// Schemas and tool revisions come from the SDK. Availability comes from the
// selected Host snapshot, which may have a different extension set.
export function discoverCapabilities(sdk, catalog, source = "sdk") {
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
  if (discovery) {
    const sameKeys = (names, entries) =>
      entries &&
      new Set(names).size === names.length &&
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
  const exported = {
    snapshot_version: 1,
    source,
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
  return { ...exported, capabilities_sha256: digest(exported) };
}

// A snapshot is an input pinned by the caller. It cannot add executable
// code or silently change the ABI of a tool the SDK already ships.
export function bindCapabilities(sdk, snapshot, expected) {
  const { capabilities_sha256: hash, ...payload } = snapshot;
  if (!expected || expected !== hash || digest(payload) !== hash)
    throw new Failure("目标能力快照缺少外部确认摘要或已发生变化");
  const { tools, snapshot_version, source, ...catalog } = payload;
  if (
    snapshot_version !== 1 ||
    !source ||
    !tools ||
    catalog.package_format !== sdk.catalog.package_format ||
    catalog.domain_protocol !== sdk.catalog.domain_protocol ||
    !catalog.host_version
  )
    throw new Failure("目标 SDK 协议或能力快照版本不兼容");
  const known = discoverCapabilities(sdk, catalog).tools;
  const extensions = new Map();
  const ids = new Set();
  for (const group of catalog.extensions) {
    if (
      !group.id ||
      ids.has(group.id) ||
      !Number.isSafeInteger(group.version) ||
      group.version < 1 ||
      !Array.isArray(group.handlers) ||
      group.enabled === false
    )
      throw new Failure("目标扩展未启用、版本无效或重复");
    ids.add(group.id);
    const ref = group.id + "/" + group.version;
    for (const name of group.handlers) {
      const detail = catalog.discovery?.handlers[name];
      if (
        extensions.has(name) ||
        !catalog.platform_handlers.includes(name) ||
        (detail && (detail.layer !== "L1" || detail.extension !== ref))
      )
        throw new Failure("扩展登记或版本与处理器不匹配 " + name);
      extensions.set(name, ref);
    }
  }
  const bound = new Map();
  for (const [ref, api] of Object.entries(tools)) {
    if (!api?.available) continue;
    if (Object.hasOwn(known, ref)) {
      if (digest(known[ref]) !== digest(api))
        throw new Failure("已发布工具契约不匹配 " + ref);
      bound.set(ref, sdk.tools.get(ref));
      continue;
    }
    if (
      sdk.tools.has(ref) ||
      !/^[a-z][a-z0-9.-]*:[1-9][0-9]*$/.test(ref) ||
      !extensions.has(api.handler) ||
      api.input_schema?.type !== "object" ||
      typeof api.output_schema?.type !== "string" ||
      !Array.isArray(api.required_capabilities) ||
      !api.required_capabilities.every((value) => typeof value === "string")
    )
      throw new Failure("缺少独立扩展的工具定义或准确修订 " + ref);
    bound.set(ref, {
      implementation: "platform",
      qualified_name: api.handler,
      input_schema: api.input_schema,
      output_schema: api.output_schema,
      capabilities: api.required_capabilities,
    });
  }
  return {
    ...sdk,
    tools: bound,
    catalog,
    capability_pin: { source, sha256: hash },
  };
}
