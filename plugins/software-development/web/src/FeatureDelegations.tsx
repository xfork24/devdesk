import { useRef, useState } from "react";
import { ArrowDownLeft } from "lucide-react";
import { ActionButton, type Request, displayText } from "@devdesk/web-sdk";

import type { Delegation } from "./useFeatureDelegations";

export function PendingFeature({
  delegation,
  projectId,
  request,
  onChanged,
  onOpenSource,
}: {
  delegation: Delegation;
  projectId: string;
  request: Request;
  onChanged: () => void;
  onOpenSource: (project: string, root: string) => void;
}) {
  const { value, revision } = delegation;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [reason, setReason] = useState("");
  const attempt = useRef<{ fingerprint: string; id: string } | undefined>(
    undefined,
  );
  const pending = value.status === "received";
  async function decide(action: "accept" | "reject") {
    setBusy(true);
    setError("");
    try {
      const fingerprint = JSON.stringify([
        action,
        revision,
        action === "reject" ? reason.trim() : "",
      ]);
      if (attempt.current?.fingerprint !== fingerprint)
        attempt.current = { fingerprint, id: crypto.randomUUID() };
      await request(`workflow.delegation.${action}`, {
        project_id: projectId,
        command_id: attempt.current.id,
        delegation_id: value.id,
        expected_revision: revision,
        ...(action === "reject" ? { reason: reason.trim() } : {}),
      });
      onChanged();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <li>
      <div className="sd-queue-branch-row">
        <ArrowDownLeft size={17} aria-hidden="true" />
        <div className="sd-queue-branch-label">
          <strong>
            {displayText(
              String(value.request.data?.title || value.request.entry).replace(
                /\s*(?:[（(]\s*新建\s*[）)]|[-·/：:\s]+新建|新建)\s*$/,
                "",
              ) || value.request.entry,
            )}
          </strong>
          <span className="sd-queue-branch-ref">跨项目委托</span>
        </div>
        <span className="sd-badge">
          {pending ? "待接单" : "正在创建 Feature"}
        </span>
      </div>
      <details className="sd-queue-delegation-details">
        <summary>查看委托需求</summary>
        {value.request.data?.initial_requirement && (
          <p>{displayText(value.request.data.initial_requirement)}</p>
        )}
        <ActionButton onClick={() => onOpenSource(value.source, value.root)}>
          打开来源事项
        </ActionButton>
        {pending && (
          <div className="actions">
            <ActionButton disabled={busy} onClick={() => void decide("accept")}>
              接单
            </ActionButton>
            <details>
              <summary>拒绝委托</summary>
              <label>
                拒绝原因
                <input
                  maxLength={1024}
                  value={reason}
                  onChange={(event) => setReason(event.target.value)}
                />
              </label>
              <ActionButton
                disabled={busy || !reason.trim()}
                onClick={() => void decide("reject")}
              >
                确认拒绝
              </ActionButton>
            </details>
          </div>
        )}
        {(error || value.diagnostic) && (
          <p role="alert">{displayText(error || value.diagnostic)}</p>
        )}
      </details>
    </li>
  );
}
