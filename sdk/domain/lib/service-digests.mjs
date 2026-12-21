// 每个服务的两个摘要，与 Host 的 service_digests
// （crates/adapters/src/domain_packages/service_upgrade.rs）同一算法：
//   contract_sha256 = 服务在清单 services[] 里的条目按键排序后的紧凑 JSON 的 SHA-256
//                     （serde_json 默认的 BTreeMap 顺序，即键的 UTF-8 字节序）；
//   code_sha256     = 处理器所在模块文件（handler.entry，缺省 runtime.entry）字节的 SHA-256。
// 两边用同一张用例表（sdk/domain/tests/fixtures/service-digests.json）核对结果一致。
import { createHash } from "node:crypto";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const byBytes = (a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b));

// serde_json::to_vec(&Value) 的输出：对象键按字节序，紧凑，无多余空白。
export function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object")
    return `{${Object.keys(value)
      .sort(byBytes)
      .map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`)
      .join(",")}}`;
  return JSON.stringify(value);
}

export const contractDigest = (service) => sha256(canonicalJson(service));

// files：Map 或对象，包内路径 → 字节。返回 { "id:version": { entry, contract_sha256, code_sha256 } }。
export function serviceDigests(manifest, files) {
  const get = (name) => (files instanceof Map ? files.get(name) : files[name]);
  const runtime = manifest.runtime;
  const out = {};
  for (const service of manifest.services ?? []) {
    const handler = typeof service.handler === "string" ? runtime?.handlers?.[service.handler] : undefined;
    const entry = handler ? (handler.entry ?? runtime.entry) : null;
    const bytes = entry ? get(entry) : undefined;
    out[`${service.id ?? ""}:${JSON.stringify(service.version ?? null)}`] = {
      entry,
      contract_sha256: contractDigest(service),
      code_sha256: bytes ? sha256(bytes) : null,
    };
  }
  return out;
}

// 构建产物第三行记录每个模块的源码摘要（见 bundle.mjs）。
export function bundledModules(bytes) {
  const line = bytes?.toString("utf8").split("\n", 4).find((row) => row.startsWith("// modules: "));
  if (!line) return null;
  return Object.fromEntries(
    line.slice("// modules: ".length).split(" ").filter(Boolean).map((item) => {
      const at = item.lastIndexOf("@");
      return [item.slice(0, at), item.slice(at + 1)];
    }),
  );
}

const libOf = (module) => /^shared\/([^/]+)\//.exec(module)?.[1];

// 两个包之间的 R10 视图：哪些服务没变、哪些变了、变在契约还是代码、代码变化来自哪些
// 模块；并按共享库汇总“共享库变更 → 受影响的服务”。
export function compareServices(before, after) {
  const a = serviceDigests(before.manifest, before.files);
  const b = serviceDigests(after.manifest, after.files);
  const get = (pkg, name) => (pkg.files instanceof Map ? pkg.files.get(name) : pkg.files[name]);
  const report = { unchanged: [], changed: [], added: [], removed: [], shared_impact: {} };
  for (const key of Object.keys(a).sort()) {
    if (!b[key]) {
      report.removed.push(key);
      continue;
    }
    const old = a[key];
    const next = b[key];
    if (old.contract_sha256 === next.contract_sha256 && old.code_sha256 === next.code_sha256 && old.entry === next.entry) {
      report.unchanged.push(key);
      continue;
    }
    const row = {
      service: key,
      contract_changed: old.contract_sha256 !== next.contract_sha256,
      code_changed: old.code_sha256 !== next.code_sha256 || old.entry !== next.entry,
    };
    const was = old.entry && bundledModules(get(before, old.entry));
    const now = next.entry && bundledModules(get(after, next.entry));
    if (row.code_changed && was && now) {
      const modules = [...new Set([...Object.keys(was), ...Object.keys(now)])].sort();
      row.modules_changed = modules.filter((module) => was[module] !== now[module]);
      const libs = [...new Set(row.modules_changed.map(libOf).filter(Boolean))];
      if (libs.length) row.shared_changed = libs;
      for (const lib of libs) (report.shared_impact[lib] ??= []).push(key);
    } else if (row.code_changed && !was && now) {
      row.baseline_switch = "基线是未链接的单文件模块，代码摘要按打包口径重新计算";
    }
    report.changed.push(row);
  }
  for (const key of Object.keys(b).sort()) if (!a[key]) report.added.push(key);
  return report;
}
