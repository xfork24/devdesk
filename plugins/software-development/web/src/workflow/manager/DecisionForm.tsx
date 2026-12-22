import { type Request, type Row, displayText } from "@devdesk/web-sdk";
import {
  type AcceptanceOpinion,
  DecisionCard,
  useReading,
} from "@devdesk/web-kit";
import { useState } from "react";
import { deliveryReview, packetOpinion } from "./delivery-review";

// The manager and the step card submit the same candidate-bound decisions.
// Each caller owns the frozen command baseline and supplies a fresh output key.
export function DecisionForm({
  projectId,
  ownerId,
  delivery,
  opinion: recorded,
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
  /** The opinion the Host attached to this decision. */
  opinion?: AcceptanceOpinion;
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
  const [riskReasons, setRiskReasons] = useState<string[]>([]);
  const packet = useReading(
    delivery?.request as Request,
    "query.workflow_materials",
    { project_id: projectId, owner_id: ownerId, output_id: delivery?.outputId },
    Boolean(delivery?.outputId) && active,
  );
  // An item the accepting side has to check later needs no reason here: the
  // opinion already makes it a condition of that step.
  const settled = (issue: string) =>
    recorded?.deferred.find((row) => row.item === issue);
  const readable = active && !packet.error && !packet.loading;
  const issues: string[] =
    packet.value?.output?.value?.inputs?.product_acceptance?.open_issues ?? [];
  const reasons = issues.map((issue, index) =>
    settled(issue)
      ? "列为委托方验收（H2）的必查事项"
      : riskReasons[index] || "",
  );
  const review = delivery
    ? deliveryReview(delivery.outputId, packet.value, readable, reasons)
    : undefined;
  const opinion =
    recorded ??
    (review && readable
      ? packetOpinion(review, packet.value?.output?.value?.inputs)
      : undefined);
  const unsettled = (review?.issues ?? []).filter((issue) => !settled(issue));
  if (!active) return null;
  return (
    <DecisionCard
      opinion={opinion}
      actions={canReject ? ["approve", "return"] : ["approve"]}
      acceptLabel={title}
      returnLabel="退回并反馈意见"
      reasonLabel={canReject ? "意见或修改要求" : "确认说明"}
      busy={disabled}
      blocked={review && !review.valid}
      reasonRequired={requireReason || unsettled.length > 0}
      expanded
      onEdit={capture}
      onDecide={async (action, reason) => {
        capture();
        const approved = action === "approve";
        await onDecide(approved, reason, approved ? review?.signed : undefined);
      }}
      notice={
        <>
          {review && (
            <fieldset>
              <legend>本次交付核对</legend>
              {packet.loading && <p>正在读取确切签署材料…</p>}
              {packet.error && <p role="alert">{displayText(packet.error)}</p>}
              {review.rows.map(({ label, revision, text }) => (
                <p key={label}>
                  {label} <code>{revision}</code> · {text}
                </p>
              ))}
              {review.recommendation === "hold" && (
                <p role="alert">产品要求暂停。请退回处理并复评。</p>
              )}
              {review.issues.map((issue, index) =>
                settled(issue) ? null : (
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
                ),
              )}
            </fieldset>
          )}
          {requireReason && (
            <p className="muted">完成条件未满足，手动批准必须填写理由。</p>
          )}
        </>
      }
    />
  );
}
