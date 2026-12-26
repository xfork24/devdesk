import { useContext, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const statuses: Record<string, string> = {
  candidate: "候选，未启用",
  active: "已启用",
  suspended: "已停用",
  superseded: "已被取代",
  retired: "已退役",
};
const actions: Record<string, string> = {
  activate: "启用",
  suspend: "停用",
  retire: "退役",
};
/** What a person can still do with a lesson in this status. */
const open: Record<string, string[]> = {
  candidate: ["activate", "retire"],
  active: ["suspend", "retire"],
  suspended: ["activate", "retire"],
};

function Lesson({
  row,
  allowed,
  change,
}: {
  row: Row;
  allowed: boolean;
  change: (row: Row, action: string) => Promise<void>;
}) {
  const { title, lesson, status } = row.data;
  return (
    <li className="finding">
      <p className="finding-title">{title}</p>
      <p>{lesson}</p>
      <p className="muted">
        {statuses[status] || status} · 用过 {row.stats.used} 次，有用{" "}
        {row.stats.helpful}，有害 {row.stats.harmful}
      </p>
      {allowed && open[status] && (
        <div className="actions">
          {open[status].map((action) => (
            <ActionButton
              key={action}
              type="button"
              onClick={() => change(row, action)}
            >
              {actions[action]}
            </ActionButton>
          ))}
        </div>
      )}
    </li>
  );
}

/** The personal lessons of this project's agents, with how their uses turned out. */
export function AgentLessons({
  request,
  projectId,
  revision,
  readOnly,
}: {
  readOnly?: boolean;
  request: Request;
  projectId: string;
  revision: number;
}) {
  const [saved, refresh] = useState(0);
  const [error, setError] = useState("");
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const page = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "lessons" },
    true,
    revision + saved,
  );
  async function change(row: Row, lesson: string) {
    setError("");
    try {
      await request("workflow.improvement.experience", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        target: row.id,
        expected_revision: row.revision,
        payload: { lesson },
      });
      refresh((n) => n + 1);
    } catch (failure) {
      setError(String(failure));
    }
  }
  const items: Row[] = page.value?.items || [];
  const active = items.filter((row) => row.data.status === "active");
  const others = items.filter((row) => row.data.status !== "active");
  const list = (rows: Row[]) => (
    <ul className="finding-list">
      {rows.map((row) => (
        <Lesson
          key={row.id}
          row={row}
          allowed={allowed && !readOnly}
          change={change}
        />
      ))}
    </ul>
  );
  return (
    <section aria-label="经验教训">
      <h3>生效中的经验教训（{active.length}）</h3>
      {page.error && <p role="alert">{page.error}</p>}
      {error && <p role="alert">{error}</p>}
      {page.value && !items.length && (
        <p role="status" className="muted">
          还没有经您确认的经验教训。
        </p>
      )}
      {active.length > 0 && list(active)}
      {others.length > 0 && (
        <details>
          <summary>未生效（{others.length}）</summary>
          {list(others)}
        </details>
      )}
    </section>
  );
}
