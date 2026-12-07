// The core-owned pieces of a domain page, rendered by the page itself. The
// core no longer probes the page's DOM to place them.
import {
  useContext,
  useEffect,
  useId,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  FolderMinus,
  History,
  Library,
  PackageOpen,
  Settings,
} from "lucide-react";
import { ActionButton, ActionSelect } from "./ActionFeedback";
import { DomainProvider, useDomain, type DomainDestination } from "./context";
import { DomainStorageSettings } from "./DomainStorageSettings";
import { displayText } from "./display-text";
import type { Row } from "./rpc-types";
import {
  getConfigurationQueryEpoch,
  subscribeConfigurationQueries,
} from "./configuration-client";

/** The package's storage settings, wherever the page's own settings put them. */
export function DomainStorageSection() {
  const { epoch, request } = useDomain();
  return <DomainStorageSettings epoch={epoch} request={request} />;
}

/** Core operations on the current project. Nothing to do without a project. */
export function DomainProjectActions() {
  const context = useContext(DomainProvider);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  if (!context?.project.id) return null;
  const { epoch, project, request } = context;
  const remove = async () => {
    setBusy(true);
    setError("");
    try {
      await request("domain.project.remove", {
        epoch,
        project_id: project.id,
        command_id: crypto.randomUUID(),
      });
      project.select("");
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setBusy(false);
    }
  };
  return (
    <span className="domain-project-removal">
      <ActionButton
        type="button"
        disabled={busy}
        title="从工作台列表移除，保留项目数据"
        onClick={() => void remove()}
      >
        <FolderMinus size={15} aria-hidden="true" /> 移除项目
      </ActionButton>
      {error && (
        <span className="error" role="alert">
          {error}
        </span>
      )}
    </span>
  );
}

const directoryRead = {
  limit: 100,
  project_offset: 0,
} as const;

/** The current project's selection, with room for the page's own create action. */
export function ProjectSelector({
  create,
  onSelect,
}: {
  create?: ReactNode;
  onSelect?: (id: string) => void;
}) {
  const { project, request } = useDomain();
  const selectId = useId();
  // The directory is what the selects list; the boundary invalidates it when
  // a project is added, removed or reopened, here or by another client.
  const version = useSyncExternalStore(
    subscribeConfigurationQueries,
    getConfigurationQueryEpoch,
  );
  const [projects, setProjects] = useState<Row[]>();
  useEffect(() => {
    const controller = new AbortController();
    const load = request;
    void load(
      "query.project_directory",
      { ...directoryRead },
      { signal: controller.signal },
    ).then(
      (data: Row) => setProjects(data.projects ?? []),
      () => {},
    );
    return () => controller.abort();
  }, [request, version, project.id]);
  return (
    <div className="project-selector">
      <div className="project-selector-field">
        <label htmlFor={selectId}>当前项目</label>
        <ActionSelect
          id={selectId}
          value={project.id}
          onChange={(event) => (onSelect ?? project.select)(event.target.value)}
        >
          <option value="">
            {!projects?.length ? "尚无项目" : "选择项目"}
          </option>
          {(projects ?? []).map((row) => (
            <option key={row.id} value={row.id}>
              {displayText(row.title)}
            </option>
          ))}
        </ActionSelect>
      </div>
      {create}
    </div>
  );
}

// The core pages a domain page links back to. `view` values of the workbench shell.
const coreLinks: (readonly [string, string, typeof Library])[] = [
  ["core", "基础组件", Library],
  ["history", "历史记录", History],
  ["settings", "设置", Settings],
  ["packages", "领域管理", PackageOpen],
];

/** Navigation to the core pages: foundations, history, settings, package management. */
export function CoreLinks({ active }: { active?: string }) {
  const { navigate } = useDomain();
  const go = (view: string) => navigate({ view } satisfies DomainDestination);
  return (
    <nav aria-label="工作台导航">
      {coreLinks.map(([view, title, Icon]) => (
        <ActionButton
          key={view}
          className={active === view ? "nav active" : "nav"}
          aria-current={active === view ? "page" : undefined}
          onClick={() => go(view)}
        >
          <Icon size={18} /> {title}
        </ActionButton>
      ))}
    </nav>
  );
}
