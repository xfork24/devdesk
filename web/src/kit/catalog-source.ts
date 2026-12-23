// Who made a catalog entry: an enabled package, the platform, or a person.
import type { Row } from "../sdk/rpc-types";

export type CatalogPackage = { id: string; title?: string | null };
export type CatalogSourceContextValue = {
  packages: readonly CatalogPackage[];
  /** The enabled package a record belongs to, or depends on. */
  ownerOf: (id: string) => string | undefined;
  projectTitle?: (projectId: string) => string | undefined;
};
export type SourceTag = {
  /** A package id, "core" or "custom". */
  key: string;
  label: string;
  title: string;
  /** The package a custom entry is built on. */
  depends?: string;
};

const PLATFORM = /^(builtin|engineering|core)-/;

/** Initials of each package id; colliding ids lengthen their last word until they differ. */
export function abbreviations(ids: readonly string[]): Record<string, string> {
  const words = (id: string) => id.split(/[-_.]+/).filter(Boolean);
  const label = (id: string, extra: number) => {
    const parts = words(id);
    const last = parts.at(-1) ?? id;
    const initials = parts.slice(0, -1).map((part) => part[0]);
    const tail = (parts.length > 1 ? 1 : 2) + extra;
    return (initials.join("") + last.slice(0, tail)).toUpperCase();
  };
  const longest = Math.max(0, ...ids.map((id) => id.length));
  const result: Record<string, string> = {};
  for (const id of ids) {
    const colliding = ids.filter((other) => label(other, 0) === label(id, 0));
    let extra = 0;
    while (
      extra < longest &&
      new Set(colliding.map((other) => label(other, extra))).size <
        colliding.length
    )
      extra++;
    result[id] = label(id, extra);
  }
  return result;
}

export function sourceOf(
  record: Row,
  { packages, ownerOf, projectTitle }: CatalogSourceContextValue,
): SourceTag {
  const identity: string = record.definition_id || record.id || "";
  const named = (id: string | undefined) =>
    packages.find((entry) => entry.id === id);
  const own = packages.find((entry) => identity.startsWith(`${entry.id}.`));
  if (own)
    return {
      key: own.id,
      label: abbreviations(packages.map(({ id }) => id))[own.id],
      title: `${own.title || own.id}（${own.id}）`,
    };
  if (record.platform || PLATFORM.test(identity))
    return { key: "core", label: "Core", title: "平台内置" };
  const depends = named(ownerOf(record.id));
  const project =
    typeof record.scope === "string" && record.scope.startsWith("project:")
      ? record.scope.slice("project:".length)
      : undefined;
  const origin = project
    ? `项目私有 · ${projectTitle?.(project) ?? project}`
    : "自建";
  return {
    key: "custom",
    label: "Custom",
    title: depends ? `${origin} · 依赖 ${depends.title || depends.id}` : origin,
    ...(depends ? { depends: depends.id } : {}),
  };
}

export function matchesSource(
  tag: Pick<SourceTag, "key" | "depends">,
  filter: string,
) {
  return !filter || tag.key === filter || tag.depends === filter;
}

/** The workflow entries each package starts from, and the authoring limits of the
 * package a definition belongs to. A package page reads only its own defaults. */
export function packageDefaults(defaults: Row, owner: string | undefined) {
  const packages: Row[] = defaults.packages ?? [];
  const entries: string[] = [defaults, ...packages].flatMap(
    (entry) => entry.workflow_ref ?? [],
  );
  const own = packages.find((entry) => entry.domain === owner);
  return { entries, authoring: (own ?? defaults).authoring as Row | undefined };
}
