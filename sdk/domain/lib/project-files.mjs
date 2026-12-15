// Source helpers are shared by SDK scaffolding and managed Git delivery.
import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { Failure } from "./sdk.mjs";

function ignoreDist(directory) {
  const file = path.join(directory, ".gitignore");
  const stat = lstatSync(file, { throwIfNoEntry: false });
  if (stat && !stat.isFile()) throw new Failure(".gitignore 必须是普通文件");
  const old = stat ? readFileSync(file, "utf8") : "";
  if (!/^\/?dist\/?\r?$/m.test(old))
    appendFileSync(
      file,
      old && !old.endsWith("\n") ? "\n/dist/\n" : "/dist/\n",
    );
}

export function defaultArchive(directory, { id, version }) {
  // Do not adopt a parent Git repository for a newly scaffolded, untracked
  // package. In a monorepo all tracked packages share the root dist/.
  const git = (...args) =>
    spawnSync("git", args, { cwd: directory, encoding: "utf8" });
  const tracked = git("ls-files", "--error-unmatch", "--", "domain.json");
  const root = tracked.status === 0 && git("rev-parse", "--show-toplevel");
  const repo =
    root && root.status === 0 ? root.stdout.replace(/\r?\n$/, "") : directory;
  const dist = path.join(repo, "dist");
  ignoreDist(repo);
  mkdirSync(dist, { recursive: true });
  return path.join(dist, `${id}-${version}.zip`);
}

export function writeBuildFiles(directory) {
  for (const name of ["build.sh", "BUILD.md"]) {
    const dest = path.join(directory, name);
    if (lstatSync(dest, { throwIfNoEntry: false })) continue;
    writeFileSync(
      dest,
      readFileSync(new URL(`./project/${name}`, import.meta.url)),
      {
        flag: "wx",
        mode: name === "build.sh" ? 0o755 : 0o644,
      },
    );
  }
  ignoreDist(directory);
}
