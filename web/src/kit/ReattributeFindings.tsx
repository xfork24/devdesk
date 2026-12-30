import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Request, Row } from "../sdk/rpc-types";

/** What a diagnosis may look at again: its own conclusions, and what it could not conclude. */
const reopens = ({ data }: Row): boolean =>
  !data.failure_claim &&
  (data.status === "undiagnosed" ||
    (data.status === "classified" && data.judged?.by === "diagnosis"));

/** Sends the waiting findings back to the diagnosis one at a time, so that it can see which
 * of them share a cause. What a person judged stays as it is. */
export function ReattributeFindings({
  request,
  projectId,
  items,
  onChange,
}: {
  request: Request;
  projectId: string;
  items: Row[];
  onChange: () => void;
}) {
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState("");
  const ids: string[] = items.filter(reopens).map(({ id }) => id);
  if (!ids.length && !error) return null;
  async function start() {
    setError("");
    try {
      const left: string[] = [];
      for (const id of ids) {
        // Each one that leaves its cause changes the others, so they are read anew.
        const page = await request(
          "query.workflow_improvement",
          { project_id: projectId, view: "findings", status: "waiting" },
          { fresh: true },
        );
        const finding = page.items.find((row: Row) => row.id === id);
        if (!finding || !reopens(finding)) continue;
        try {
          await request("workflow.improvement.experience", {
            project_id: projectId,
            command_id: crypto.randomUUID(),
            target: id,
            expected_revision: finding.revision,
            payload: { finding: { action: "diagnose" } },
          });
        } catch (failure) {
          // One that moved on meanwhile must not hold up the others.
          left.push(String(failure));
        }
      }
      if (left.length)
        setError(`${left.length} 条没有送回诊断，请再试一次：${left[0]}`);
      setAsked(false);
    } catch (failure) {
      setError(String(failure));
    }
    onChange();
  }
  return (
    <div className="actions">
      <ActionButton
        type="button"
        aria-expanded={asked}
        onClick={() => setAsked(!asked)}
      >
        重新归因
      </ActionButton>
      {asked && (
        <>
          <p>
            {ids.length}{" "}
            条问题会回到诊断队列，由管家逐条重新判断根因和关联，会调用模型。人工判断过的不受影响。
          </p>
          <ActionButton type="button" className="primary" onClick={start}>
            确认重新归因
          </ActionButton>
        </>
      )}
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
