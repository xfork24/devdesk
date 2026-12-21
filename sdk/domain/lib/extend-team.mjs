// Assemble in a sibling directory. The original repository, manual source
// files, old catalog revisions, tests, defaults and existing assets stay put.
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { Failure, readJson } from "./sdk.mjs";
import { teamArchive } from "./team-audit.mjs";
import { auditSuccessor } from "./team-extension.mjs";
import { digest } from "./model-revision.mjs";
import { isV3 } from "./layout.mjs";

const requireThat = (ok, msg) => {
  if (!ok) throw new Failure(msg);
};
const safe = (part) =>
  typeof part === "string" && /^[a-zA-Z0-9_-][a-zA-Z0-9_.-]*$/.test(part);
const inside = (root, file) =>
  file === root || file.startsWith(root + path.sep);
// v3 包：服务契约在 services/<短名>/service.json，源码在 services/<短名>/src/。
// 增量只能写本次业务所列服务的目录，不能碰其他服务或 shared/；整块替换 worker 的 runtime 写法不再接受。
function applyServiceDirectories(root, dir, manifest, business, delta, write) {
  requireThat(!delta.runtime, "v3 包按服务提交源码：用 modules 列出 services/<服务>/src/ 下的文件，不用 runtime");
  const prefix = manifest.id + ".";
  const owned = new Set();
  for (const item of delta.services ?? []) {
    requireThat(
      business.services.some((ref) => ref.id === item.id && ref.version === item.version),
      "不得通过当前增量修改无关服务",
    );
    const name = item.id?.startsWith(prefix) ? item.id.slice(prefix.length) : "";
    requireThat(safe(name) && !name.includes("."), "服务标识需要是 " + prefix + "<短名>：" + item.id);
    owned.add(name);
    write(`services/${name}/service.json`, item);
    if (item.handler) {
      manifest.runtime ??= { entry: "runtime/worker.mjs", handlers: {} };
      manifest.runtime.handlers ??= {};
      manifest.runtime.handlers[item.handler] = {
        ...manifest.runtime.handlers[item.handler],
        entry: `services/${name}/handler.mjs`,
      };
    }
  }
  // Copied as data only. Never execute patch code in this process.
  for (const file of delta.modules ?? []) {
    const parts = typeof file === "string" ? file.split("/") : [];
    requireThat(
      parts.length >= 4 && parts[0] === "services" && parts[2] === "src" &&
        file.endsWith(".mjs") && parts.every(safe),
      "modules 只接受 services/<服务>/src/ 下的 MJS：" + file,
    );
    requireThat(owned.has(parts[1]), "modules 只能写本次增量所列服务的目录：" + file);
    const origin = realpathSync(path.join(dir, file));
    requireThat(inside(dir, origin), "源码文件越界 " + file);
    write(file, readFileSync(origin));
  }
}

export function extendTeam(source, patch, zip, out, sdk, check) {
  const base = realpathSync(source),
    output = path.resolve(out),
    dir = realpathSync(path.dirname(patch));
  requireThat(
    !existsSync(output) && !inside(base, output),
    "输出应是原源码目录之外的新目录",
  );
  const delta = readJson(patch),
    prior = teamArchive(zip, sdk);
  requireThat(
    prior.archive_sha256 &&
      prior.archive_sha256 === delta.digest &&
      prior.manifest.id === delta.domain,
    "目标包与基线 ZIP 不一致",
  );
  const input = teamArchive(base, sdk);
  // The trusted packager freezes provenance after resolving the merge commit.
  const comparable = (manifest) => {
    if (!manifest.businesses) return manifest;
    const { source, ...contract } = manifest;
    return contract;
  };
  requireThat(
    digest(comparable(input.manifest)) === digest(comparable(prior.manifest)),
    "当前源码与签署基线不一致，请重新合并",
  );
  const { business } = delta;
  const service =
    Array.isArray(business?.services) && business.services.length > 0;
  requireThat(
    service ||
      (business &&
        Array.isArray(business.workflows) &&
        business.workflows.length),
    "请声明新增业务和入口流程",
  );
  mkdirSync(path.dirname(output), { recursive: true });
  const root = mkdtempSync(path.join(path.dirname(output), ".extend-"));
  try {
    requireThat(!inside(base, realpathSync(root)), "输出不能位于原源码目录内");
    cpSync(base, root, {
      recursive: true,
      filter: (src) => {
        if (src === base) return true;
        if (
          [".git", "dist", "node_modules", "target"].includes(
            path.basename(src),
          ) ||
          path.basename(src).startsWith(".env")
        )
          return false;
        const stat = lstatSync(src);
        requireThat(
          stat.isFile() || stat.isDirectory(),
          "不复制符号链接或特殊文件",
        );
        return true;
      },
    });
    const read = (file) => {
      requireThat(file.split("/").every(safe), "目录路径无效 " + file);
      return readJson(path.join(root, file));
    };
    const write = (file, data, flag = "w") => {
      requireThat(file.split("/").every(safe), "文件路径无效 " + file);
      const target = path.join(root, file);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(
        target,
        Buffer.isBuffer(data) ? data : JSON.stringify(data, null, 2) + "\n",
        { flag },
      );
    };
    const manifest = read("domain.json");
    manifest.version = delta.version;
    if (service) {
      const intent = delta.intent ?? "extend";
      const index = manifest.businesses?.findIndex((b) => b.id === business.id);
      requireThat(
        Array.isArray(manifest.businesses) &&
          ["extend", "modify"].includes(intent) &&
          (intent === "modify") === index >= 0,
        "增设需要新业务标识，修改需要原业务标识",
      );
      if (index >= 0) manifest.businesses[index] = business;
      else manifest.businesses.push(business);
      manifest.upgrade = {
        intent,
        digest: delta.digest,
        business: business.id,
      };
      if (delta.source) manifest.source = delta.source;
      else delete manifest.source;
      if (isV3(root)) applyServiceDirectories(root, dir, manifest, business, delta, write);
      else for (const item of delta.services ?? []) {
        requireThat(
          business.services.some(
            (ref) => ref.id === item.id && ref.version === item.version,
          ),
          "不得通过当前增量修改无关服务",
        );
        const old = manifest.services.findIndex(
          (s) => s.id === item.id && s.version === item.version,
        );
        if (old < 0) manifest.services.push(item);
        else manifest.services[old] = item;
      }
      // A reviewed JS module supplies all old handlers and the new code.
      // It is copied as data only. Never execute patch code in this process.
      if (delta.runtime) {
        const file = delta.runtime.entry;
        requireThat(
          /^runtime\/.+[.]mjs$/.test(file) && file.split("/").every(safe),
          "处理器入口应为包内 MJS",
        );
        const origin = realpathSync(path.join(dir, file));
        requireThat(
          inside(dir, origin) &&
            (file === manifest.runtime.entry ||
              !existsSync(path.join(root, file))),
          "处理器入口越界或覆盖无关文件",
        );
        write(file, readFileSync(origin));
        manifest.runtime.entry = file;
        Object.assign(manifest.runtime.handlers, delta.runtime.handlers ?? {});
      }
    } else {
      // An implicitly wrapped home is present in the frozen package index even
      // when no workbench declaration was needed in the source.
      const index = prior.files.get("ui/web/devdesk-businesses.json");
      const first = index && JSON.parse(index.toString())[0];
      const spec = (manifest.workbench ??=
        delta.workbench ??
        (first && {
          home: first.id,
          label: first.label,
          pages: [],
        }));
      requireThat(spec, "旧版包须提供 workbench 声明以保留原页面");
      spec.businesses ??= [
        {
          id: spec.home ?? "overview",
          label: spec.label,
          workflows: first?.workflows ?? delta.original_workflows ?? [],
        },
      ];
      spec.businesses.push(business);
      spec.upgrade = { digest: delta.digest, business: business.id };
      // Never present a previous publisher's commit as the new release's source.
      if (delta.source) spec.source = delta.source;
      else delete spec.source;
    }
    if (delta.rpc) {
      manifest.requires ??= {};
      manifest.requires.rpc = [
        ...new Set([...(manifest.requires.rpc ?? []), ...delta.rpc]),
      ];
    }
    for (const file of delta.files ?? []) {
      requireThat(
        /^ui\/web\/.+/.test(file) && file.split("/").every(safe),
        "仅接受包内页面文件",
      );
      const origin = realpathSync(path.join(dir, file));
      requireThat(
        inside(dir, origin) && !existsSync(path.join(root, file)),
        "原文件冲突或路径越界 " + file,
      );
      write(file, readFileSync(origin), "wx");
    }
    if (
      delta.catalog?.length ||
      delta.standard_ref ||
      delta.role_agent_bindings
    ) {
      const index = read("catalog/manifest.json");
      for (const source of delta.catalog ?? []) {
        requireThat(
          safe(source.type) &&
            safe(source.identity) &&
            Number.isSafeInteger(source.revision) &&
            source.revision > 0 &&
            !Object.keys(source.data ?? {}).some((key) =>
              key.endsWith("_file"),
            ),
          "目录增量需要内联内容和精确修订",
        );
        const existing = prior.sources.find(
          (x) =>
            x.identity === source.identity && x.revision === source.revision,
        );
        if (existing) {
          requireThat(
            digest(existing) === digest(source),
            "原目录修订冲突 " + source.identity,
          );
          continue;
        }
        const name =
          source.type +
          "/" +
          source.identity +
          "-v" +
          source.revision +
          ".json";
        write("catalog/" + name, source, "wx");
        (index.types[source.type] ??= []).push(name);
      }
      const defaults = read("catalog/" + index.defaults);
      if (delta.standard_ref) defaults.standard_ref = delta.standard_ref;
      for (const [role, agent] of Object.entries(
        delta.role_agent_bindings ?? {},
      )) {
        defaults.role_agent_bindings ??= {};
        requireThat(
          !Object.hasOwn(defaults.role_agent_bindings, role) ||
            defaults.role_agent_bindings[role] === agent,
          "默认岗位绑定冲突 " + role,
        );
        defaults.role_agent_bindings[role] = agent;
      }
      // A manual delta cannot inherit a generated model's authority.
      delete defaults.authoring;
      write("catalog/" + index.defaults, defaults);
      write("catalog/manifest.json", index);
    }
    if (delta.entities) {
      const contracts = manifest.entity_types
        ? read(manifest.entity_types)
        : {};
      for (const [key, value] of Object.entries(delta.entities)) {
        requireThat(
          !Object.hasOwn(contracts, key) ||
            digest(contracts[key]) === digest(value),
          "原对象契约冲突 " + key,
        );
        contracts[key] = value;
      }
      manifest.entity_types ??= "configurations/entity-types/model.json";
      write(manifest.entity_types, contracts);
    }
    write("domain.json", manifest);
    check(root, sdk);
    const trace = auditSuccessor(prior, teamArchive(root, sdk), {
      domain: delta.domain,
      digest: delta.digest,
      version: prior.manifest.version,
      business: business.id,
      ...(service
        ? { intent: manifest.upgrade.intent, services: business.services }
        : {}),
      workflows: business.workflows,
    });
    renameSync(root, output);
    return trace;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
