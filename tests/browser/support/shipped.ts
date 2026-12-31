import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

type Source = {
  identity?: string;
  revision?: number;
  type?: string;
  [field: string]: unknown;
};

const root = fileURLToPath(new URL("../../../", import.meta.url));
const catalogs = new Map<string, Source[]>();

function catalog(name: string) {
  const known = catalogs.get(name);
  if (known) return known;
  const folder =
    name === "kernel"
      ? resolve(root, "kernel/core")
      : resolve(root, "plugins", name, "catalog");
  const sources = readdirSync(folder, { recursive: true, encoding: "utf8" })
    .filter((file) => file.endsWith(".json"))
    .map(
      (file) =>
        JSON.parse(readFileSync(resolve(folder, file), "utf8")) as Source,
    );
  catalogs.set(name, sources);
  return sources;
}

/** `identity:revision` of the newest revision the kernel or a package ships of `identity`.
 * Specs name what they use this way, so a revision bump needs no edit in them. */
export function shipped(identity: string) {
  const revisions = catalog(
    identity.startsWith("builtin-") ? "kernel" : identity.split(".")[0],
  )
    .filter((source) => source.identity === identity)
    .map((source) => source.revision ?? 0);
  if (!revisions.length) throw new Error(`no package ships ${identity}`);
  return `${identity}:${Math.max(...revisions)}`;
}

/** Every revision of a `kind` the kernel ships whose list `field` names `reference`, with
 * the place it names it, in the order the Host lists them. */
export function shippedUsers(kind: string, field: string, reference: string) {
  return catalog("kernel")
    .filter((source) => source.type === kind)
    .flatMap((source) => {
      const uses = (source[field] ?? []) as string[];
      const index = uses.indexOf(reference);
      return index < 0
        ? []
        : [[`${source.identity}:${source.revision}`, `/${field}/${index}`]];
    })
    .sort(([left], [right]) => (left < right ? -1 : 1));
}
