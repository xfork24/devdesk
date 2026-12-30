import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { readCatalogPages } from "../sdk/catalog-pages";
import { createCatalogRequest } from "./catalog-request";
import {
  getConfigurationQueryEpoch,
  subscribeConfigurationQueries,
} from "../sdk/configuration-client";
import { standaloneRequest as request } from "../sdk/workbench-request";
import type { Request, Row } from "../sdk/rpc-types";

type ScopeDomain = { id: string; epoch: number };

async function readProjects(params: Row, signal: AbortSignal) {
  const rows: Row[] = [];
  for (let offset = 0; !signal.aborted;) {
    const page = await request(
      "query.project_directory",
      { ...params, limit: 100, project_offset: offset },
      { signal, fresh: true },
    );
    if (signal.aborted) break;
    rows.push(...page.projects);
    offset += page.projects.length;
    if (offset >= page.total_projects) break;
    if (!page.projects.length) throw new Error("项目列表已变化，请刷新后重试");
  }
  return rows;
}

/** Every project, each marked with the enabled package that owns it. A read without a
 * domain lists only the projects no package owns, so each package is read as well. */
async function readOwnedProjects(
  domains: readonly ScopeDomain[],
  signal: AbortSignal,
) {
  // A package that cannot be read now leaves only its own projects out.
  const failed: string[] = [];
  const [unowned, ...owned] = await Promise.all([
    readProjects({}, signal),
    ...domains.map(async ({ id, epoch }) => {
      try {
        const rows = await readProjects(
          { domain_id: id, domain_epoch: epoch },
          signal,
        );
        return rows.map((row): Row => ({ ...row, domain: id }));
      } catch {
        failed.push(id);
        return [];
      }
    }),
  ]);
  const rows = new Map([unowned, ...owned].flat().map((row) => [row.id, row]));
  return { rows: [...rows.values()], failed };
}

/** The request for one project's reads and writes: the Host refuses a package's project
 * unless the call names that package. */
export function useProjectRequest(
  project: Row | undefined,
  domains: readonly ScopeDomain[] = [],
): Request {
  const latest = useRef(domains);
  latest.current = domains;
  const id: string | undefined = project?.id;
  const owner: string | undefined = project?.domain;
  const epochs = domains.map(({ id, epoch }) => `${id}@${epoch}`).join("|");
  return useMemo(
    () =>
      id && owner
        ? createCatalogRequest({
            base: request,
            domains: () => latest.current,
            readPages: readCatalogPages,
            project: { id, domain: owner },
          }).request
        : request,
    // A new package epoch needs a request that names it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [id, owner, epochs],
  );
}

/** The request of a page that acts on several projects at once. Each call goes to the
 * package that owns the project it names, and one that names none to the shown project's. */
export function useOwnedRequest(
  projects: readonly Row[],
  shown: string,
  domains: readonly ScopeDomain[],
): Request {
  const owners = JSON.stringify(
    projects.flatMap((row) => {
      const owner = domains.find(({ id }) => id === row.domain);
      return owner
        ? [[row.id, { domain_id: owner.id, domain_epoch: owner.epoch }]]
        : [];
    }),
  );
  return useMemo(() => {
    const scopes = new Map<string, Row>(JSON.parse(owners));
    return (method, params, options) =>
      request(
        method,
        { ...params, ...scopes.get(params?.project_id ?? shown) },
        options,
      );
  }, [owners, shown]);
}

// An unresolved project must never open a global discussion.
export function useDiscussionScope(
  scope: string,
  streamGeneration: number,
  domains: readonly ScopeDomain[] = [],
) {
  const epoch = useSyncExternalStore(
    subscribeConfigurationQueries,
    getConfigurationQueryEpoch,
  );
  const [projects, setProjects] = useState<Row[]>([]);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const domainKey = domains.map(({ id, epoch }) => `${id}@${epoch}`).join("|");
  const latest = useRef(domains);
  latest.current = domains;
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    async function read() {
      const { rows, failed } = await readOwnedProjects(latest.current, signal);
      if (signal.aborted) return;
      setProjects(rows);
      setError(failed.length ? `未读取到 ${failed.join("、")} 的项目。` : "");
      setLoading(false);
    }
    void read().catch((err) => {
      if (!signal.aborted) {
        setProjects([]);
        setError(String(err));
        setLoading(false);
      }
    });
    return () => controller.abort();
  }, [epoch, streamGeneration, domainKey, attempt]);
  return {
    projects,
    project: projects.find((p) => p.id === scope),
    loading,
    error,
    retry: () => setAttempt((n) => n + 1),
  };
}
