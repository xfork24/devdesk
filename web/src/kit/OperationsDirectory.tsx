import { useImprovementCounts } from "./improvement-counts";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DomainRoute } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { bindMaterialScope } from "../sdk/materials";
import { ReadState } from "./reading";
import { useReading } from "./reading-state";
import { ImprovementWorkspace } from "./ImprovementWorkspace";
import { WorkPager } from "./WorkPager";

type Domain = {
  id: string;
  epoch?: number;
  entry?: string;
  goal?: { id: string; title: string };
};
type Board = {
  projectId: string;
  request: Request;
  route: DomainRoute;
  names: ReadonlyMap<string, string>;
};
type DirectoryProps = {
  request: Request;
  domains: Domain[];
  route: DomainRoute;
  projectId: string;
  open: (id: string, domain: string, params: Record<string, string>) => void;
  renderBoard: (board: Board) => ReactNode;
};
const domainSize = 8;
const projectSize = 6;
const safePage = (value: string) =>
  Number.isSafeInteger(Number(value)) && Number(value) > 0 ? Number(value) : 0;

// Opening an overview must not start hundreds of parallel RPCs. Keep commands
// and deliberate detail reads out of the queue.
function limitReads(request: Request): Request {
  let active = 0;
  const queue: Array<() => void> = [];
  return async (method, params, options) => {
    if (!method.startsWith("query.")) return request(method, params, options);
    if (active >= 6) await new Promise<void>((resolve) => queue.push(resolve));
    else active++;
    try {
      options?.signal?.throwIfAborted();
      return await request(method, params, options);
    } finally {
      const next = queue.shift();
      if (next) next();
      else active--;
    }
  };
}

export function OperationsDirectory({
  request,
  domains,
  route,
  projectId,
  open,
  renderBoard,
}: DirectoryProps) {
  const [page, setPage] = useState(() => safePage(route.params.domains_page));
  const [revision, refresh] = useState(0);
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  const remember = useCallback((projects: Row[]) => {
    setNames((old) => {
      const next = new Map(old);
      for (const p of projects) next.set(p.id, p.title || p.id);
      return next;
    });
  }, []);
  const read = useMemo(() => limitReads(request), [request]);
  const count = Math.ceil(domains.length / domainSize);
  const current = Math.min(page, Math.max(0, count - 1));
  const visible = domains.slice(
    current * domainSize,
    (current + 1) * domainSize,
  );
  // The platform-only directory is independent from the activated packages.
  if (current === 0) visible.push({ id: "" });
  return (
    <div className="work-tree">
      <header className="page-heading">
        <h1>工作与待办</h1>
        <div className="actions improvement-pages">
          <ActionButton
            aria-pressed={route.params.work_kind !== "improvement"}
            onClick={() =>
              route.push({
                work_kind: "business",
                rsi_run: null,
                rsi_finding: null,
              })
            }
          >
            业务工作
          </ActionButton>
          <ActionButton
            aria-pressed={route.params.work_kind === "improvement"}
            onClick={() => route.push({ work_kind: "improvement" })}
          >
            系统改进
          </ActionButton>
        </div>
        <ActionButton onClick={() => refresh((r) => r + 1)}>
          刷新全部
        </ActionButton>
      </header>
      {visible.map((domain) => (
        <DomainSection
          key={JSON.stringify([domain.id, domain.epoch])}
          {...{
            domain,
            request: read,
            revision,
            names,
            remember,
            projectId,
            route,
            open,
            renderBoard,
          }}
          domainPage={current}
          hideEmpty={!domain.id && domains.length > 0}
        />
      ))}
      <WorkPager label="领域" page={current} count={count} change={setPage} />
    </div>
  );
}

function DomainSection({
  domain,
  request,
  revision,
  names,
  remember,
  projectId,
  route,
  domainPage,
  hideEmpty,
  open,
  renderBoard,
}: Omit<DirectoryProps, "domains"> & {
  domain: Domain;
  revision: number;
  names: ReadonlyMap<string, string>;
  remember: (ps: Row[]) => void;
  domainPage: number;
  hideEmpty: boolean;
}) {
  const [expanded, setExpanded] = useState(true);
  const [page, setPage] = useState(() =>
    domain.id === route.params.projects_domain
      ? safePage(route.params.projects_page)
      : 0,
  );
  const { id, epoch } = domain;
  const scoped = useCallback<Request>(
    (method, params, opts) =>
      request(
        method,
        epoch == null
          ? params
          : { ...params, domain_id: id, domain_epoch: epoch },
        opts,
      ),
    [request, id, epoch],
  );
  const list = useReading(
    scoped,
    "query.project_directory",
    { limit: projectSize, project_offset: page * projectSize },
    true,
    revision,
  );
  const total = list.value?.total_projects;
  useEffect(() => {
    if (list.value) remember(list.value.projects);
  }, [list.value, remember]);
  useEffect(() => {
    if (total != null && page > 0 && page * projectSize >= total)
      setPage(Math.max(0, Math.ceil(total / projectSize) - 1));
  }, [page, total]);
  if (hideEmpty && total === 0) return null;
  const label = id || "平台项目";
  return (
    <details
      className="work-domain panel"
      open={expanded}
      onToggle={(e) => setExpanded(e.currentTarget.open)}
    >
      <summary>
        <strong>{label}</strong>
        <span>{total == null ? "读取中" : `${total} 个项目`}</span>
      </summary>
      <ReadState {...list} />
      {total === 0 && <p className="work-empty">暂无项目</p>}
      {list.value?.projects.map((project: Row) => (
        <ProjectSection
          key={project.id}
          {...{ project, domain, request: scoped, names, renderBoard }}
          revision={revision}
          improvement={route.params.work_kind === "improvement"}
          showImprovements={() => route.push({ work_kind: "improvement" })}
          initial={project.id === projectId ? route.params : {}}
          openRoot={(params) =>
            open(project.id, id, {
              ...params,
              domains_page: String(domainPage),
              projects_domain: id,
              projects_page: String(page),
            })
          }
        />
      ))}
      <WorkPager
        label="项目"
        page={page}
        count={Math.ceil((total ?? 0) / projectSize)}
        change={setPage}
      />
    </details>
  );
}

function ProjectSection({
  project,
  domain,
  request,
  initial,
  improvement,
  showImprovements,
  revision,
  names,
  openRoot,
  renderBoard,
}: {
  project: Row;
  domain: Domain;
  request: Request;
  improvement: boolean;
  showImprovements: () => void;
  revision: number;
  initial: DomainRoute["params"];
  names: ReadonlyMap<string, string>;
  openRoot: (params: Record<string, string>) => void;
  renderBoard: DirectoryProps["renderBoard"];
}) {
  const [expanded, setExpanded] = useState(true);
  const [params, setParams] = useState(initial);
  const id = project.id;
  const counts = useImprovementCounts(request, id, !improvement, revision);
  const epoch = domain.epoch;
  useEffect(() => {
    if (epoch == null) return;
    const lifetime = new AbortController();
    bindMaterialScope(id, epoch, lifetime.signal);
    return () => lifetime.abort();
  }, [id, epoch]);
  const write: DomainRoute["push"] = (changes) => {
    const next = { ...params };
    for (const [key, value] of Object.entries(changes)) {
      if (value == null) delete next[key];
      else next[key] = value;
    }
    next.work_kind = improvement ? "improvement" : "business";
    if (
      next.root ||
      (improvement && (next.rsi_run || next.rsi_finding || next.rsi_request))
    )
      openRoot(next);
    else setParams(next);
  };
  return (
    <details
      className="work-project"
      open={expanded}
      onToggle={(e) => setExpanded(e.currentTarget.open)}
    >
      <summary>
        <strong>{project.title || id}</strong>
      </summary>
      {!improvement && !!counts.value?.waiting && (
        <ActionButton onClick={showImprovements}>
          系统改进 · 待您处理 {counts.value.waiting} 项 · 执行{" "}
          {counts.value.executions} 次
        </ActionButton>
      )}
      {improvement && domain.entry && (
        <a
          className="work-goal"
          href={`/?${new URLSearchParams({ domain: domain.id, view: domain.entry, project_id: id, tab: "improvement" })}`}
        >
          进入项目
        </a>
      )}
      {!improvement && domain.goal && (
        <a
          className="work-goal"
          href={`/?${new URLSearchParams({ domain: domain.id, view: domain.goal.id, tab: "overview", project_id: id })}`}
        >
          按目标开始 · {domain.goal.title}
        </a>
      )}
      {improvement ? (
        <ImprovementWorkspace
          directory
          revision={revision}
          projectId={id}
          request={request}
          route={{ params, push: write, replace: write }}
        />
      ) : (
        renderBoard({
          projectId: id,
          request,
          names,
          route: { params, push: write, replace: write },
        })
      )}
    </details>
  );
}
