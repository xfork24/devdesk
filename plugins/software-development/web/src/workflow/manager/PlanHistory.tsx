import { useEffect, useRef, useState } from "react";
import {
  type Request,
  type Row,
  ActionButton,
  displayText,
} from "@devdesk/web-sdk";
import { ReadingLink } from "@devdesk/web-kit";

import { ManagerDisclosure } from "./ManagerDisclosure";
import { planEntries } from "./plan-history";

interface PlanHistoryProps {
  request: Request;
  projectId: string;
  instanceId: string;
  ownerId: string;
  /** Why the plan looks the way it does, for a plan the manager drew up. */
  reason?: string;
  /** Whether the plan was changed or a step was done again. */
  changed: boolean;
}

/** Why the work is planned this way, and what was changed or done again since. */
export function PlanHistory({
  request,
  projectId,
  instanceId,
  ownerId,
  reason,
  changed,
}: PlanHistoryProps) {
  const [rows, setRows] = useState<Row[]>();
  const [before, setBefore] = useState<number>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const lifetime = useRef(0);
  useEffect(
    () => () => {
      lifetime.current += 1;
    },
    [],
  );
  const load = async (from?: number) => {
    const ticket = lifetime.current;
    setLoading(true);
    setError("");
    try {
      const value = await request("query.workflow_instance", {
        project_id: projectId,
        id: instanceId,
        view: "history",
        ...(from === undefined ? {} : { history_before: from }),
      });
      if (ticket !== lifetime.current) return;
      const page: Row[] = value.history || [];
      setRows((known) =>
        from === undefined ? page : [...(known || []), ...page],
      );
      setBefore(value.next_history_before ?? undefined);
    } catch (failure) {
      if (ticket === lifetime.current) setError(String(failure));
    } finally {
      if (ticket === lifetime.current) setLoading(false);
    }
  };
  if (!reason && !changed) return null;
  // The records are read newest first, and told in the order things happened.
  const entries = planEntries(rows || []).reverse();
  return (
    <ManagerDisclosure
      className="sd-manager-history"
      onToggle={(event) => {
        if (event.currentTarget.open && changed && !loading) void load();
      }}
    >
      <summary>
        <strong>{changed ? "计划调整与返工" : "计划说明"}</strong>
      </summary>
      {reason && <p>{displayText(reason)}</p>}
      {error && (
        <p role="alert">
          {displayText(error)}{" "}
          <ActionButton onClick={() => void load()}>重新读取</ActionButton>
        </p>
      )}
      {loading && !rows && <p role="status">正在读取调整与返工记录…</p>}
      {before !== undefined && (
        <ActionButton disabled={loading} onClick={() => void load(before)}>
          更早的记录
        </ActionButton>
      )}
      {entries.length > 0 && (
        <ol aria-label="计划调整与返工">
          {entries.map((entry) => (
            <li key={entry.id}>
              <strong>{displayText(entry.title)}</strong>
              {entry.time && <small>{entry.time}</small>}
              {entry.reason && <p>{displayText(entry.reason)}</p>}
              {entry.steps.length > 0 && (
                <p className="muted">
                  受影响的步骤：{displayText(entry.steps.join("、"))}
                </p>
              )}
              {entry.skipped.length > 0 && (
                <p className="muted">
                  不再执行的步骤：{displayText(entry.skipped.join("、"))}
                </p>
              )}
              {entry.executionId && (
                <ReadingLink
                  detail="records"
                  projectId={projectId}
                  ownerId={ownerId}
                  target={{
                    instance_id: instanceId,
                    execution_id: entry.executionId,
                  }}
                >
                  查看这次执行
                </ReadingLink>
              )}
            </li>
          ))}
        </ol>
      )}
    </ManagerDisclosure>
  );
}
