import {
  type Request,
  type Row,
  ActionButton,
  displayText,
} from "@devdesk/web-sdk";
import { useReading } from "@devdesk/web-kit";
import { useState } from "react";
import { deliveryReview } from "./delivery-review";

// The manager and the step card submit the same candidate-bound decisions.
// Each caller owns the frozen command baseline and supplies a fresh output key.
export function DecisionForm({
  projectId,
  ownerId,
  delivery,
  title,
  disabled,
  active = true,
  canReject = false,
  requireReason = false,
  capture,
  onDecide,
}: {
  projectId: string;
  ownerId: string;
  delivery?: { request: Request; outputId: string };
  title: string;
  disabled: boolean;
  active?: boolean;
  canReject?: boolean;
  requireReason?: boolean;
  capture: () => void;
  onDecide: (
    approved: boolean,
    reason: string,
    acknowledgements?: Row[],
  ) => Promise<void>;
}) {
  const [reason, setReason] = useState("");
  const [error, setError] = useState("");
  const [riskReasons, setRiskReasons] = useState<string[]>([]);
  const packet = useReading(
    delivery?.request as Request,
    "query.workflow_materials",
    { project_id: projectId, owner_id: ownerId, output_id: delivery?.outputId },
    Boolean(delivery?.outputId) && active,
  );
  const review = delivery
    ? deliveryReview(
        delivery.outputId,
        packet.value,
        active && !packet.error && !packet.loading,
        riskReasons,
      )
    : undefined;
  const issues = review?.issues || [];
  const blocked = review && !review.valid;
  async function decide(approved: boolean) {
    setError("");
    try {
      capture();
      if (!active || disabled || (approved && blocked)) return;
      await onDecide(approved, reason, approved ? review?.signed : undefined);
    } catch (e) {
      setError(String(e));
    }
  }
  if (!active) return null;
  return (
    <>
      {review && (
        <fieldset>
          <legend>本次交付核对</legend>
          {packet.loading && <p>正在读取确切签署材料…</p>}
          {packet.error && <p role="alert">{packet.error}</p>}
          {review.rows.map(({ label, revision, text }) => (
            <p key={label}>
              {label} <code>{revision}</code> · {text}
            </p>
          ))}
          {review.recommendation === "hold" && (
            <p role="alert">产品要求暂停。请退回处理并复评。</p>
          )}
          {issues.map((issue, index) => (
            <label key={index}>
              风险 {index + 1} · {issue}
              <textarea
                aria-label={`风险 ${index + 1} 的接受理由`}
                placeholder="如决定在本次候选范围内接受，请填写该风险的理由"
                value={riskReasons[index] || ""}
                onChange={(event) => {
                  capture();
                  const next = [...riskReasons];
                  next[index] = event.target.value;
                  setRiskReasons(next);
                }}
              />
            </label>
          ))}
        </fieldset>
      )}
      <label>
        {canReject ? "意见或修改要求" : "确认说明"}
        <textarea
          aria-label={canReject ? "意见或修改要求" : "确认说明"}
          value={reason}
          onChange={(e) => {
            capture();
            setReason(e.target.value);
          }}
        />
      </label>
      <div className="actions">
        <ActionButton
          disabled={
            disabled ||
            blocked ||
            ((requireReason || issues.length > 0) && !reason.trim())
          }
          onClick={() => void decide(true)}
        >
          {title}
        </ActionButton>
        {canReject && (
          <ActionButton
            disabled={disabled || !reason.trim()}
            onClick={() => void decide(false)}
          >
            退回并反馈意见
          </ActionButton>
        )}
      </div>
      {requireReason && (
        <p className="muted">完成条件未满足，手动批准必须填写理由。</p>
      )}
      {error && (
        <p role="alert" className="error">
          {displayText(error)}
        </p>
      )}
    </>
  );
}
