// devdesk-domain ci / digests：仓库 CI 的全部步骤都在这里，模板只调用它。
//   ci [DIR] [--baseline ZIP|DIR] [--changed a,b] [--out FILE]   check → test → build → 摘要报告（R10）
//   digests [DIR|ZIP] [--baseline ZIP|DIR]                        只打印每个服务的两个摘要和对比
import { statSync } from "node:fs";
import { Failure } from "./sdk.mjs";
import { assemble } from "./package.mjs";
import { compareServices, serviceDigests } from "./service-digests.mjs";
import { teamArchive } from "./team-audit.mjs";

// 一个包（目录或 ZIP）的 { manifest, files }。目录按运行时包组装：页面不影响服务摘要，
// 而页面产物常常要另行构建。
export const packageOf = (target, sdk) => {
  const pkg = statSync(target).isDirectory() ? assemble(target, sdk, { strip: ["ui"] }) : teamArchive(target, sdk);
  return { manifest: pkg.manifest, files: pkg.files, layout: pkg.layout };
};

// R10：未列为修改的服务，契约摘要和代码摘要必须逐字节不变，也不能被删除。
// changed 列服务短名或完整 id。
export function r10Problems(report, manifest, changed) {
  const named = new Set(changed.map((item) => (item.includes(".") ? item : `${manifest.id}.${item}`)));
  const id = (key) => key.slice(0, key.lastIndexOf(":"));
  const problems = [];
  for (const key of report.removed)
    if (!named.has(id(key))) problems.push(`服务 ${key} 被删除，但没有列在 --changed 里`);
  for (const row of report.changed) {
    if (named.has(id(row.service))) continue;
    const why = [
      row.contract_changed && "契约",
      row.code_changed && (row.shared_changed ? `代码（共享库 ${row.shared_changed.join("、")}）` : "代码"),
    ].filter(Boolean).join("和");
    problems.push(`服务 ${row.service} 的${why}变了，但没有列在 --changed 里`);
  }
  return problems;
}

// 改动的服务必须在自己的 services/<短名>/ 目录里（包结构 v3）；内联在 domain.json 的
// services[] 里的旧写法只允许原样保留，不再接受改动。
export function layoutProblems(layout, manifest, changed) {
  const dirs = new Set((layout?.bundles ?? []).map((bundle) => bundle.directory));
  const prefix = `${manifest.id}.`;
  return changed
    .map((item) => (item.startsWith(prefix) ? item.slice(prefix.length) : item))
    .filter((short) => !dirs.has(`services/${short}`))
    .map(
      (short) =>
        `服务 ${short} 仍写在 domain.json 的 services[] 里（包结构 v2）。改动前把它搬到 services/${short}/（service.json + src/handler.mjs）：允许整体迁移时运行 devdesk-domain migrate --to v3；只改部分服务时只搬这一个，其他服务原样保留`,
    );
}

export function digestReport(current, baseline) {
  const report = { services: serviceDigests(current.manifest, current.files) };
  if (current.layout?.version === 3)
    report.bundles = current.layout.bundles.map(({ directory, shared }) => ({ directory, shared }));
  if (baseline) report.comparison = compareServices(baseline, current);
  return report;
}

export function runCi(directory, sdk, { checkPackage, testPackage, buildArchive, baseline, changed, outFile }) {
  checkPackage(directory, sdk);
  testPackage(directory, sdk);
  const built = buildArchive(directory, sdk, { outFile });
  const current = { manifest: built.assembled.manifest, files: built.assembled.files, layout: built.assembled.layout };
  const report = digestReport(current, baseline ? packageOf(baseline, sdk) : undefined);
  if (changed && !baseline) throw new Failure("--changed 需要 --baseline 基线包");
  if (changed) {
    const misplaced = layoutProblems(current.layout, current.manifest, changed);
    if (misplaced.length) throw new Failure(`改动的服务不是 v3 目录：\n  - ${misplaced.join("\n  - ")}`);
  }
  if (changed && report.comparison) {
    const problems = r10Problems(report.comparison, current.manifest, changed);
    if (problems.length) {
      console.log(JSON.stringify(report, null, 2));
      throw new Failure(`R10 未通过：\n  - ${problems.join("\n  - ")}`);
    }
  }
  return report;
}
