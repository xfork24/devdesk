import { useContext, useState } from "react";
import { DomainProvider } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { canResume } from "./service-view-data";

/** Lets a stopped request run on, with the reason the record keeps. Only the trusted
 * workbench may do that, so an isolated page leads to the request there. */
export function ServiceResume({
  item,
  projectId,
  service,
  version,
  busy,
  onResume,
}: {
  item: Row;
  projectId: string;
  service: string;
  version: number;
  busy: boolean;
  onResume: (payload: Row) => void;
}) {
  const domain = useContext(DomainProvider);
  const [reason, setReason] = useState("");
  if (!canResume(item)) return null;
  if (domain?.isolated)
    return (
      <div className="actions">
        <button
          type="button"
          onClick={() =>
            domain.navigate({
              view: "services",
              project: projectId,
              params: { service: `${service}@${version}`, tab: "requests" },
            })
          }
        >
          到“领域服务”恢复办理
        </button>
      </div>
    );
  return (
    <form
      aria-label="恢复办理"
      onSubmit={(event) => {
        event.preventDefault();
        if (busy || !reason.trim()) return;
        onResume({
          command_id: `resume-${item.request_id}-${item.revision}`,
          revision: item.revision,
          action: "resume",
          reason: reason.trim(),
        });
      }}
    >
      <label>
        恢复原因
        <textarea
          required
          value={reason}
          maxLength={600}
          placeholder="写明已排除的问题"
          onChange={(event) => setReason(event.target.value)}
        />
      </label>
      <button type="submit" disabled={busy || !reason.trim()}>
        恢复办理
      </button>
    </form>
  );
}
