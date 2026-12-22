// Additive domain upgrades preserve frozen contracts. Omitted objects in a
// proposal are untouched. Only an explicit, independently reviewed edit can
// change a definition, never a committed catalog revision.
import { Failure } from "./sdk.mjs";
import { digest } from "./model-revision.mjs";
import { checkDefinition } from "./team-definition.mjs";

function requireThat(ok, message) {
  if (!ok) throw new Failure(message);
}
const byId = (rows) => new Map(rows.map((row) => [row.id, row]));
const equal = (a, b) => digest(a) === digest(b);

export function mergeTeam(base, patch, current = base) {
  const old = byId(base.items);
  const rows = byId(current.items);
  requireThat(
    base.domain === patch.domain &&
      current.domain === base.domain &&
      patch.base_revision === base.revision &&
      current.revision >= base.revision,
    "目标包或共同基线不匹配",
  );
  requireThat(
    Array.isArray(patch.items) &&
      patch.items.length &&
      byId(patch.items).size === patch.items.length,
    "需要不重复的增量定义",
  );
  const changes = { retained: [], added: [], changed: [], conflicts: [] };
  for (const id of old.keys())
    requireThat(rows.has(id), "当前版本丢失原定义 " + id);
  for (const row of patch.items) {
    const before = old.get(row.id);
    const live = rows.get(row.id);
    if (live && equal(row, live)) continue;
    if (before && equal(row, before)) continue;
    if (
      live &&
      (!before ||
        !equal(before, live) ||
        !patch.change?.includes(row.id) ||
        before.refs.some((ref) => !row.refs.includes(ref)))
    ) {
      changes.conflicts.push(row.id);
      continue;
    }
    rows.set(row.id, row);
    changes[live ? "changed" : "added"].push(row.id);
  }
  changes.retained = current.items
    .map((x) => x.id)
    .filter((id) => !changes.changed.includes(id));
  if (changes.conflicts.length) return { changes, blueprint: null };
  const blueprint = {
    ...current,
    revision: current.revision + 1,
    items: [...rows.values()],
  };
  const errors = checkDefinition(blueprint);
  requireThat(!errors.length, errors.join("，"));
  return { changes, blueprint };
}

const read = (pkg, path, fallback) =>
  pkg.files.has(path) ? JSON.parse(pkg.files.get(path).toString()) : fallback;
const businesses = (pkg) =>
  pkg.manifest.businesses ?? read(pkg, "ui/web/devdesk-businesses.json", []);
const home = (pkg) =>
  pkg.manifest.ui?.targets?.flatMap((t) => t.bindings).find((b) => b.home);
export function auditSuccessor(before, candidate, extension) {
  const a = before.manifest,
    b = candidate.manifest;
  requireThat(a.id === b.id, "升级必须保留领域标识");
  const keep = new Map(
    candidate.sources.map((s) => [s.identity + ":" + s.revision, s]),
  );
  for (const source of before.sources) {
    const key = source.identity + ":" + source.revision;
    requireThat(
      keep.has(key) && equal(source, keep.get(key)),
      "升级未保留目录修订 " + key,
    );
  }
  for (const key of ["rpc", "handlers", "extensions"]) {
    for (const name of a.requires?.[key] ?? [])
      requireThat(b.requires?.[key]?.includes(name), "缺少既有依赖 " + name);
  }
  const entities = read(candidate, b.entity_types, {});
  for (const [key, contract] of Object.entries(
    read(before, a.entity_types, {}),
  )) {
    requireThat(
      entities[key] && equal(entities[key], contract),
      "升级未保留对象契约 " + key,
    );
  }
  const prior = read(before, "configurations/defaults.json", {});
  const current = read(candidate, "configurations/defaults.json", {});
  for (const key of ["workflow_ref", "goal_entry"]) {
    if (prior[key])
      requireThat(
        current[key] && equal(current[key], prior[key]),
        "原默认入口变更 " + key,
      );
  }
  if (prior.standard_ref) {
    const previous = keep.get(prior.standard_ref);
    const next = keep.get(current.standard_ref);
    requireThat(
      previous &&
        next &&
        previous.default_workflow_ref === next.default_workflow_ref &&
        previous.root_workflow_refs.every((ref) =>
          next.root_workflow_refs.includes(ref),
        ),
      "新标准必须保留原默认入口和全部根流程",
    );
  }
  for (const [key, handler] of Object.entries(a.runtime?.handlers ?? {})) {
    const actual = b.runtime?.handlers?.[key];
    requireThat(actual && equal(actual, handler), "未保留原处理器契约 " + key);
  }
  if (b.businesses || a.businesses)
    return auditServices(before, candidate, extension);
  const tabs = businesses(candidate),
    previous = businesses(before);
  const retained = previous.length || (home(before) ? 1 : 0);
  requireThat(
    tabs.length > retained && byId(tabs).size === tabs.length,
    "缺少独立的新业务入口",
  );
  if (home(before))
    requireThat(
      home(candidate)?.contribution === home(before).contribution,
      "必须保留原首页绑定",
    );
  for (const [i, tab] of previous.entries())
    requireThat(
      equal(tabs[i], tab),
      "原业务标识、顺序、授权或流程被修改 " + tab.id,
    );
  if (home(before) && !previous.length)
    requireThat(
      before.files.has(tabs[0].entry) && candidate.files.has(tabs[0].entry),
      "旧包须保留原首页模块",
    );
  const additions = tabs.slice(retained);
  const upgrade = read(candidate, "ui/web/devdesk-upgrade.json", null);
  if (upgrade || extension)
    requireThat(
      upgrade &&
        upgrade.digest === before.archive_sha256 &&
        additions.some((tab) => tab.id === upgrade.business) &&
        (!extension || extension.business === upgrade.business),
      "签署基线与升级声明不一致",
    );
  if (extension) {
    requireThat(
      extension.domain === a.id &&
        extension.digest === before.archive_sha256,
      "签署基线与所选 ZIP 不一致",
    );
    requireThat(
      additions.some(
        (tab) =>
          tab.id === extension.business &&
          equal(tab.workflows, extension.workflows),
      ),
      "新增业务与签署结果不一致",
    );
  }
  return {
    domain: a.id,
    version: b.version,
    baseline: before.archive_sha256,
    retained: tabs.slice(0, retained).map((t) => t.id),
    added: additions.map((t) => t.id),
  };
}

// Older managed builds added a service binding and a directory around it.
// Only retire that pair together. Other workbenches retain their home.
function generatedServiceHome(pkg, target) {
  const { id, businesses, ui } = pkg.manifest;
  const previous = businesses.find((b) => b.id === target);
  const bindings = ui?.targets?.flatMap((t) => t.bindings) ?? [];
  const directory = home(pkg);
  return previous?.entry === "ui/web/service.mjs" &&
    bindings.length === 2 &&
    directory?.contribution === id + ".business-directory" &&
    directory.entry === "ui/web/devdesk-workspace.mjs" &&
    bindings.some((b) => b.entry === previous.entry && !b.home &&
      previous.services.some((s) => b.contribution === s.id + ".workbench"));
}

// Preserve all previous versions, including their permissions. A different
// implementation can service an existing contract only on an explicit edit.
function auditServices(before, candidate, extension) {
  const a = before.manifest,
    b = candidate.manifest;
  const change = b.upgrade,
    target = change?.business;
  const modify = change?.intent === "modify";
  requireThat(
    a.businesses?.length &&
      b.businesses?.length &&
      change &&
      ["extend", "modify"].includes(change.intent) &&
      change.digest === before.archive_sha256 &&
      a.businesses.some((item) => item.id === target) === modify &&
      b.businesses.length === a.businesses.length + Number(!modify) &&
      byId(b.businesses).size === b.businesses.length &&
      (!extension ||
        (extension.domain === a.id &&
          extension.digest === change.digest &&
          extension.business === target &&
          extension.intent === change.intent)),
    "变更意图、原业务或基线不匹配",
  );
  const business = b.businesses.find((item) => item.id === target);
  const retireHome = modify && !b.ui && !business?.entry &&
    generatedServiceHome(before, target);
  const owns = (service) =>
    business.services.some(
      (ref) => ref.id === service.id && ref.version === service.version,
    );
  requireThat(
    business &&
      (!extension?.services || equal(business.services, extension.services)) &&
      (!home(before) || retireHome ||
        home(candidate)?.contribution === home(before).contribution),
    "未保留原入口或签署的服务",
  );
  for (const [i, old] of a.businesses.entries()) {
    const next = b.businesses[i];
    requireThat(
      equal(old, next) ||
        (modify &&
          old.id === target &&
          old.id === next.id &&
          (retireHome || old.entry === next.entry) &&
          old.services.every(owns)),
      "未保留原业务和服务 " + old.id,
    );
  }
  const contract = ({ title, handler, ...spec }) => spec;
  for (const item of a.services) {
    const next = b.services.find(
      (s) => s.id === item.id && s.version === item.version,
    );
    requireThat(
      next &&
        (equal(item, next) ||
          (modify &&
            owns(item) &&
            item.handler &&
            next.handler &&
            equal(contract(item), contract(next)))),
      "同一版本的服务契约或权限发生变化 " + item.id,
    );
  }
  requireThat(
    b.services.every(
      (item) => owns(item) || a.services.some((old) => equal(old, item)),
    ) &&
      a.runtime?.entry.endsWith(".mjs") &&
      b.runtime?.entry.endsWith(".mjs") &&
      !b.runtime.project_connection &&
      equal(a.requires, b.requires),
    "升级扩大了权限或修改无关服务",
  );
  return {
    domain: a.id,
    version: b.version,
    baseline: change.digest,
    retained: a.businesses
      .filter((item) => item.id !== target)
      .map((item) => item.id),
    added: modify ? [] : [target],
    changed: modify ? [target] : [],
  };
}
