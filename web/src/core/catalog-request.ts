// The request the outer catalog pages use. A Host read sees one domain package at a time,
// so an index without a project reads the platform and every enabled package and merges
// them. Every other call goes to the package that holds what it names.
import type { readCatalogPages } from "../sdk/catalog-pages";
import type { Request, RequestOptions, Row } from "../sdk/rpc-types";

export type CatalogDomain = {
  id: string;
  epoch: number;
  title?: string | null;
};
export type CatalogFailure = { domain: string; error: unknown };

type Options = {
  base: Request;
  domains: () => readonly CatalogDomain[];
  readPages: typeof readCatalogPages;
  refreshDomains?: () => Promise<unknown>;
  /** The selected project and the package it belongs to. */
  project?: { id: string; domain?: string };
  onFailures?: (failed: CatalogFailure[]) => void;
};

export type CatalogRequest = {
  request: Request;
  /** The enabled package a record belongs to, or depends on. */
  ownerOf: (id: string) => string | undefined;
};

const MERGED = new Set(["query.configuration_index", "query.integrations"]);
// Platform identities name no package; some are listed only inside packages that use them.
const PLATFORM = /^(builtin|engineering|core)-/;
// Fields holding what a person wrote, where a dotted word is not a reference.
const PROSE = new Set(["name", "title", "body", "instructions", "description"]);
const REFERENCE = /^[A-Za-z0-9][\w.-]*(:\d+)?$/;
// Where a link may point inside a catalog page; an earlier object must not linger.
const LINK_KEYS = [
  "config_object",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
  "permission_ref",
  "tool_ref",
  // A source filter could hide the linked object.
  "source",
];

/** The route changes of a link to another place on the shared catalog pages. */
export function catalogRoute(
  href: string,
): Record<string, string | null> | undefined {
  const params = new URLSearchParams(href);
  if (params.get("view") !== "core") return undefined;
  const project = params.get("project_id");
  params.delete("view");
  params.delete("project_id");
  return {
    ...Object.fromEntries(LINK_KEYS.map((key) => [key, null])),
    ...Object.fromEntries(params),
    catalog_project: project,
  };
}

function code(error: unknown) {
  return (error as { code?: unknown } | null)?.code;
}

export function createCatalogRequest({
  base,
  domains,
  readPages,
  refreshDomains,
  project,
  onFailures,
}: Options): CatalogRequest {
  // The packages each merged list last failed to read, so one list reading a package
  // does not clear what another could not.
  const failing = new Map<string, CatalogFailure[]>();
  // What each read listed: "" is the read without a domain.
  const seenBy = new Map<string, Set<string>>();
  const note = (domain: string, ids: string[]) => {
    for (const id of ids) {
      const scopes = seenBy.get(id) ?? new Set<string>();
      seenBy.set(id, scopes.add(domain));
    }
  };
  const packageOf = (id: string) =>
    domains().find((domain) => id.startsWith(`${domain.id}.`))?.id;
  const ownerOf = (id: string) => {
    const named = packageOf(id);
    if (named) return named;
    const scopes = seenBy.get(id);
    if (PLATFORM.test(id) || !scopes || scopes.has("") || scopes.size !== 1)
      return undefined;
    return [...scopes][0];
  };
  /** Where to read one record: its package, or a package that alone lists it. */
  const routeOf = (id: string) => {
    const owner = ownerOf(id);
    if (owner) return owner;
    const scopes = seenBy.get(id);
    return !scopes || scopes.has("") ? undefined : [...scopes][0];
  };

  const scoped = (params: Row, domain: string | undefined): Row => {
    const entry = domains().find(({ id }) => id === domain);
    return entry
      ? { ...params, domain_id: entry.id, domain_epoch: entry.epoch }
      : params;
  };

  /** A read retries once after a package switched; a write never repeats. */
  const send = async (
    method: string,
    params: Row,
    domain: string | undefined,
    options?: RequestOptions,
  ) => {
    try {
      return await base(method, scoped(params, domain), options);
    } catch (error) {
      if (
        !domain ||
        !refreshDomains ||
        !method.startsWith("query.") ||
        code(error) !== "domain_epoch_conflict"
      )
        throw error;
      await refreshDomains();
      return base(method, scoped(params, domain), options);
    }
  };

  const readAll = async (
    method: string,
    params: Row,
    domain: string | undefined,
    options?: RequestOptions,
  ) => {
    let origins: Row = {};
    let generation: number | undefined;
    let version: string | number | undefined;
    const records = await readPages<Row>(async (offset, seen) => {
      const page = await send(
        method,
        method === "query.configuration_index"
          ? { ...params, offset, index_version: seen }
          : { ...params, offset },
        domain,
        options,
      );
      origins = { ...origins, ...(page.template_sources ?? {}) };
      generation = page.catalog_generation ?? generation;
      version = page.index_version ?? page.catalog_generation;
      return { records: page.records, total: page.total, version };
    }, options?.signal);
    return { records, origins, generation, version };
  };

  const merge = async (
    method: string,
    params: Row,
    options?: RequestOptions,
  ) => {
    const offset = Number(params.offset) || 0;
    const enabled = [...domains()];
    const [platform, ...packages] = await Promise.allSettled([
      readAll(method, params, undefined, options),
      ...enabled.map(({ id }) => readAll(method, params, id, options)),
    ]);
    if (platform.status === "rejected") throw platform.reason;
    const reads = [{ domain: "", ...platform.value }];
    const failed: CatalogFailure[] = [];
    packages.forEach((result, index) => {
      const domain = enabled[index].id;
      if (result.status === "fulfilled")
        reads.push({ domain, ...result.value });
      else failed.push({ domain, error: result.reason });
    });
    options?.signal?.throwIfAborted();
    failing.set(`${method}:${params.kind ?? ""}`, failed);
    onFailures?.([
      ...new Map(
        [...failing.values()].flat().map((entry) => [entry.domain, entry]),
      ).values(),
    ]);
    const rows = new Map<string, Row>();
    let origins: Row = {};
    for (const read of reads) {
      note(
        read.domain,
        read.records.map((row) => row.id),
      );
      origins = { ...origins, ...read.origins };
      for (const row of read.records)
        if (!rows.has(row.id)) rows.set(row.id, row);
    }
    const records = [...rows.values()];
    return {
      records: records.slice(offset),
      total: records.length,
      index_version: reads.map((read) => String(read.version)).join("/"),
      catalog_generation: platform.value.generation,
      template_sources: origins,
    };
  };

  /** Reads a revision no list has shown yet, as a reloaded link does before its lists
   * arrive: from the platform, then from the packages. It is missing only when every
   * package said so; one that could not be read may hold it. */
  const lookUp = async (id: string, params: Row, options?: RequestOptions) => {
    const read = (domain?: string) =>
      send(
        "query.configuration_records",
        { ...params, refs: [id] },
        domain,
        options,
      );
    try {
      return await read();
    } catch (missing) {
      if (code(missing) !== "not_found") throw missing;
      const packages = [...domains()];
      const results = await Promise.allSettled(
        packages.map((domain) => read(domain.id)),
      );
      results.forEach((result, index) => {
        if (result.status === "fulfilled") note(packages[index].id, [id]);
      });
      const found = results.find((result) => result.status === "fulfilled");
      if (found) return found.value;
      const unread = results.find(
        (result) =>
          result.status === "rejected" && code(result.reason) !== "not_found",
      ) as PromiseRejectedResult | undefined;
      throw unread ? unread.reason : missing;
    }
  };

  /** Reads exact revisions from the reads that hold them, in the order asked. */
  const exact = async (params: Row, options?: RequestOptions) => {
    const refs = params.refs as string[];
    const unseen = refs.filter((id) => !packageOf(id) && !seenBy.has(id));
    const groups = new Map<string, string[]>();
    for (const id of refs) {
      if (unseen.includes(id)) continue;
      const domain = routeOf(id) ?? "";
      groups.set(domain, [...(groups.get(domain) ?? []), id]);
    }
    const results = await Promise.all([
      ...[...groups].map(([domain, group]) =>
        send(
          "query.configuration_records",
          { ...params, refs: group },
          domain || undefined,
          options,
        ),
      ),
      ...unseen.map((id) => lookUp(id, params, options)),
    ]);
    const found = new Map<string, Row>(
      results.flatMap((value) =>
        (value.records as Row[]).map((row) => [row.id, row] as const),
      ),
    );
    for (const row of found.values()) {
      const { owners } = named({ refs: row.refs, data: row.data });
      if (owners.size === 1) bound.set(row.id, [...owners][0]);
    }
    return {
      ...results[0],
      records: refs.flatMap((id) => found.get(id) ?? []),
    };
  };

  /** Every page of one read's project directory. */
  const readProjects = async (
    params: Row,
    domain: string | undefined,
    options?: RequestOptions,
  ) => {
    const rows: Row[] = [];
    for (;;) {
      const page = await send(
        "query.project_directory",
        { ...params, project_offset: rows.length, limit: 100 },
        domain,
        options,
      );
      rows.push(...page.projects);
      if (rows.length >= page.total_projects || !page.projects.length)
        return rows;
    }
  };

  /** A read without a domain lists only unowned projects, so every package is read. */
  const directory = async (params: Row, options?: RequestOptions) => {
    const [unowned, ...packages] = await Promise.allSettled([
      readProjects(params, undefined, options),
      ...domains().map(({ id }) => readProjects(params, id, options)),
    ]);
    if (unowned.status === "rejected") throw unowned.reason;
    const rows = [unowned, ...packages].flatMap((result) =>
      result.status === "fulfilled" ? result.value : [],
    );
    const all = [...new Map(rows.map((row) => [row.id, row])).values()];
    const offset = Number(params.project_offset) || 0;
    const limit = Number(params.limit) || 50;
    return {
      projects: all.slice(offset, offset + limit),
      total_projects: all.length,
    };
  };

  /** Who uses a platform or custom record, from every package. A package that cannot be
   * read fails the answer: an incomplete list could read as "unused". A read that does
   * not hold the revision has no users of it, so only all of them lacking it is an error. */
  const usage = async (params: Row, options?: RequestOptions) => {
    const scopes = [undefined, ...domains().map(({ id }) => id)];
    const results = await Promise.allSettled(
      scopes.map(async (domain) => {
        const users: Row[] = [];
        let version: string | undefined;
        for (;;) {
          const page = await send(
            "query.configuration_usage",
            { ...params, offset: users.length, index_version: version },
            domain,
            options,
          );
          version = page.index_version;
          users.push(...page.users);
          if (users.length >= page.total || !page.users.length)
            return { page, users, version };
        }
      }),
    );
    const reads = results.flatMap((result) => {
      if (result.status === "fulfilled") return [result.value];
      if (code(result.reason) !== "not_found") throw result.reason;
      return [];
    });
    if (!reads.length) throw (results[0] as PromiseRejectedResult).reason;
    const all = [
      ...new Map(
        reads.flatMap((read) =>
          read.users.map((user) => [JSON.stringify(user), user] as const),
        ),
      ).values(),
    ];
    const offset = Number(params.offset) || 0;
    const limit = Number(params.limit) || 100;
    return {
      ...reads[0].page,
      users: all.slice(offset, offset + limit),
      total: all.length,
      index_version: reads.map((read) => read.version).join("/"),
    };
  };

  // The package of records whose own content names it, as a workflow draft does: every
  // read lists a draft, but only its package can resolve what it refers to.
  const bound = new Map<string, string>();

  /** The packages of every record a value names. */
  const named = (subject: unknown) => {
    const owners = new Set<string>();
    const providers: Set<string>[] = [];
    const walk = (value: unknown) => {
      if (typeof value === "string") {
        if (!REFERENCE.test(value)) return;
        const owner = ownerOf(value) ?? bound.get(value);
        if (owner) owners.add(owner);
        else {
          const scopes = seenBy.get(value);
          if (scopes && !scopes.has("")) providers.push(scopes);
        }
      } else if (Array.isArray(value)) value.forEach(walk);
      else if (value && typeof value === "object")
        for (const [key, item] of Object.entries(value))
          if (!PROSE.has(key)) {
            walk(key);
            walk(item);
          }
    };
    walk(subject);
    return { owners, providers };
  };

  /** The package a call is about. What a definition now refers to decides; the record
   * being changed decides only when it names no package, or is a package's own. */
  const domainFor = ({ target, ...params }: Row) => {
    const { owners, providers } = named(params);
    const fixed = typeof target === "string" ? packageOf(target) : undefined;
    if (fixed) owners.add(fixed);
    if (!owners.size) named(target).owners.forEach((id) => owners.add(id));
    if (owners.size > 1)
      throw Object.assign(
        new Error(
          `引用了多个领域包的内容，无法保存在同一个定义里：${[...owners].join("、")}`,
        ),
        { code: "cross_domain_reference" },
      );
    if (owners.size) return [...owners][0];
    // Platform entries that only some packages provide: any one providing them all.
    return domains().find(
      ({ id }) =>
        providers.length > 0 && providers.every((scopes) => scopes.has(id)),
    )?.id;
  };

  /** The platform's defaults with each package's entry and authoring limits. */
  const defaults = async (params: Row, options?: RequestOptions) => {
    const enabled = [...domains()];
    const [platform, ...packages] = await Promise.allSettled(
      [undefined, ...enabled.map(({ id }) => id)].map((domain) =>
        send("query.configuration_defaults", params, domain, options),
      ),
    );
    if (platform.status === "rejected") throw platform.reason;
    return {
      ...platform.value,
      packages: packages.flatMap((result, index) =>
        result.status === "fulfilled"
          ? [
              {
                domain: enabled[index].id,
                workflow_ref: result.value.workflow_ref,
                authoring: result.value.authoring,
              },
            ]
          : [],
      ),
    };
  };

  const request: Request = async (method, params = {}, options) => {
    if (method === "query.project_directory" && !params.project_id)
      return directory(params, options);
    if (project) return send(method, params, project.domain, options);
    if (method === "query.configuration_defaults" && !params.project_id)
      return defaults(params, options);
    if (
      method === "query.configuration_usage" &&
      !params.project_id &&
      !ownerOf(params.id)
    )
      return usage(params, options);
    if (MERGED.has(method) && !params.project_id)
      return merge(method, params, options);
    if (method === "query.configuration_records" && !params.project_id)
      return exact(params, options);
    const domain = domainFor(params);
    const result = await send(method, params, domain, options);
    // A definition written from a package's records stays with that package.
    if (domain && !method.startsWith("query.")) {
      if (typeof params.target === "string") bound.set(params.target, domain);
      if (typeof result?.id === "string") {
        note(domain, [result.id]);
        bound.set(result.id, domain);
      }
    }
    return result;
  };

  return { request, ownerOf };
}
