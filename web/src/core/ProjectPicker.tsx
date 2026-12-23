// The project a shared page is about, labelled with the package that owns it.
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import type { Row } from "../sdk/rpc-types";
import { abbreviations } from "../kit/catalog-source";
import { useDiscussionScope } from "./DiscussionScope";

/** The discussion scope above a package's own discussion page. */
export function DiscussionScopeBar({
  value,
  domains,
  streamGeneration,
  onGlobal,
  onProject,
}: {
  value: string;
  domains: readonly { id: string; epoch: number }[];
  streamGeneration: number;
  onGlobal: () => void;
  onProject: (project: Row) => void;
}) {
  const { projects, loading, error, retry } = useDiscussionScope(
    value,
    streamGeneration,
    domains,
  );
  return (
    <header className="page-heading">
      <ProjectPicker
        label="讨论范围"
        emptyLabel="全局 / 跨项目"
        value={value}
        projects={projects}
        domains={domains}
        loading={loading}
        error={error}
        onRetry={retry}
        onChoose={(next) => (next ? onProject(next) : onGlobal())}
      />
    </header>
  );
}

export function ProjectPicker({
  label,
  emptyLabel,
  value,
  projects,
  domains,
  loading,
  error,
  onRetry,
  onChoose,
}: {
  label: string;
  /** The choice that selects no project. */
  emptyLabel: string;
  value: string;
  projects: Row[];
  domains: readonly { id: string }[];
  loading: boolean;
  error?: string;
  onRetry?: () => void;
  onChoose: (project: Row | undefined) => void;
}) {
  const labels = abbreviations(domains.map(({ id }) => id));
  const known = projects.some((row) => row.id === value);
  return (
    <>
      <label>
        {label}
        <ActionSelect
          value={value}
          onChange={(event) =>
            onChoose(projects.find((row) => row.id === event.target.value))
          }
        >
          <option value="">{emptyLabel}</option>
          {value && !known && (
            <option value={value} disabled>
              {loading ? "正在核对项目…" : "项目不可用"}
            </option>
          )}
          {projects.map((row) => (
            <option key={row.id} value={row.id}>
              {labels[row.domain] ? `${labels[row.domain]} · ` : ""}
              {row.title || row.id}
            </option>
          ))}
        </ActionSelect>
      </label>
      {error && (
        <p role="alert">
          {error}{" "}
          {onRetry && (
            <ActionButton type="button" onClick={onRetry}>
              重试
            </ActionButton>
          )}
        </p>
      )}
    </>
  );
}
