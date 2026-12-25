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

/** The personal lessons of this project's agents, with how their uses turned out. */
export function AgentLessons({
  request,
  projectId,
  revision,
}: {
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
  return (
    <section aria-label="经验教训">
      <h3>经验教训</h3>
      {page.error && <p role="alert">{page.error}</p>}
      {error && <p role="alert">{error}</p>}
      {page.value && !items.length && (
        <p role="status">还没有经人确认的经验教训</p>
      )}
      {items.map((row) => (
        <article key={row.id} className="panel">
          <strong>{row.data.title}</strong>
          <p>{row.data.lesson}</p>
          <p>
            {statuses[row.data.status] || row.data.status} · 用过{" "}
            {row.stats.used} 次，有用 {row.stats.helpful}，有害{" "}
            {row.stats.harmful}
          </p>
          {allowed && open[row.data.status] && (
            <div className="actions">
              {open[row.data.status].map((action) => (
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
        </article>
      ))}
    </section>
  );
}
