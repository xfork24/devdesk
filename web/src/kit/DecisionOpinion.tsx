import { type ReactNode, useState } from "react";
import type { Row } from "../sdk/rpc-types";
import { decisionAuthor } from "./decision-author";
import "./decision-opinion.css";

/** What the platform and the independent reviewers found at one decision point
 * (`schemas/acceptance-opinion.schema.json`). A page may receive the public form,
 * without reviewers and subject. */
export type AcceptanceOpinion = {
  decision_point?: string;
  conclusion: "accept" | "reject" | "needs_decision";
  reasons: string[];
  criteria: {
    id: string;
    title?: string;
    verdict: "passed" | "failed" | "not_reviewed";
    evidence: string[];
  }[];
  blocking: { id: string; reason: string; responsible_step?: string }[];
  deferred: { item: string; owner_step?: string }[];
};

const conclusions = {
  accept: "建议接纳",
  reject: "不接纳，由主管返工",
  needs_decision: "需要你决定",
};
const verdicts = { passed: "通过", failed: "不通过", not_reviewed: "未核对" };

export function DecisionAuthor({ by }: { by?: Row }) {
  const author = decisionAuthor(by);
  if (!author) return null;
  return (
    <span
      className={
        "decision-author" + (author.delegate ? " decision-author-delegate" : "")
      }
    >
      {[author.label, author.detail].filter(Boolean).join(" · ")}
    </span>
  );
}

export function DecisionOpinion({ opinion }: { opinion: AcceptanceOpinion }) {
  const { criteria = [], deferred = [], blocking = [], reasons = [] } = opinion;
  const passed = criteria.filter((row) => row.verdict === "passed").length;
  return (
    <section
      className={"decision-opinion decision-opinion-" + opinion.conclusion}
      aria-label="验收意见"
    >
      <p className="decision-opinion-conclusion">
        <strong>{conclusions[opinion.conclusion]}</strong>
        {criteria.length > 0 && (
          <span>
            {" "}
            · 判据 {passed}/{criteria.length} 通过
          </span>
        )}
      </p>
      {reasons.length > 0 && (
        <ul>
          {reasons.map((reason, index) => (
            <li key={index}>{reason}</li>
          ))}
        </ul>
      )}
      {deferred.length > 0 && (
        <div>
          <p>留到后续核对，未通过时不能继续</p>
          <ul>
            {deferred.map((row, index) => (
              <li key={index}>
                {row.item}
                {row.owner_step ? "（" + row.owner_step + "）" : ""}
              </li>
            ))}
          </ul>
        </div>
      )}
      {criteria.length > 0 && (
        <details open={blocking.length > 0}>
          <summary>逐条判据与依据</summary>
          <table>
            <thead>
              <tr>
                <th>判据</th>
                <th>结论</th>
                <th>依据</th>
              </tr>
            </thead>
            <tbody>
              {criteria.map((row) => (
                <tr key={row.id} data-verdict={row.verdict}>
                  <td>
                    {row.title ?? row.id}
                    {row.title && <small> {row.id}</small>}
                  </td>
                  <td>{verdicts[row.verdict]}</td>
                  <td>{row.evidence.filter(Boolean).join("；")}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      )}
    </section>
  );
}

export type DecisionAction = "approve" | "return" | "explain" | "answer";

type CardProps = {
  opinion?: AcceptanceOpinion;
  /** Shown before the buttons: what accepting also grants. */
  grants?: string;
  actions: string[];
  acceptLabel?: string;
  returnLabel?: string;
  reasonLabel?: string;
  busy?: boolean;
  /** Accepting is not possible now, for the reason in `notice`. */
  blocked?: boolean;
  /** A reason has to accompany an acceptance. */
  reasonRequired?: boolean;
  notice?: ReactNode;
  /** Links to the evidence of the decision. */
  evidence?: ReactNode;
  /** Extra fields of a return, read from the form data. */
  fields?: ReactNode;
  /** Keep the area for a return open. */
  expanded?: boolean;
  onEdit?: () => void;
  onDecide: (
    action: DecisionAction,
    reason: string,
    form: FormData,
  ) => Promise<void>;
  children?: ReactNode;
};

/** One decision on every page: the opinion on top, one button to accept, the
 * ways to return or to ask below it, then the details. */
export function DecisionCard({
  opinion,
  grants,
  actions,
  acceptLabel = "接纳",
  returnLabel = "退回修改",
  reasonLabel = "意见",
  busy,
  blocked,
  reasonRequired,
  notice,
  evidence,
  fields,
  expanded,
  onEdit,
  onDecide,
  children,
}: CardProps) {
  const [reason, setReason] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const has = (action: DecisionAction) => actions.includes(action);
  const waiting = busy || sending;
  const others = has("return") || has("explain") || has("answer");
  // An opinion that asks for an answer cannot simply be accepted.
  const accepts = has("approve") && opinion?.conclusion !== "reject";
  const reasonField = (
    <label>
      {reasonLabel}
      <textarea
        name="reason"
        aria-label={reasonLabel}
        value={reason}
        maxLength={2000}
        onChange={(event) => {
          onEdit?.();
          setReason(event.target.value);
        }}
      />
    </label>
  );
  return (
    <form
      className="decision-card"
      onSubmit={async (event) => {
        event.preventDefault();
        if (waiting) return;
        const button = (event.nativeEvent as SubmitEvent).submitter;
        const action = button?.getAttribute("value") as DecisionAction | null;
        if (!action || !actions.includes(action)) return;
        const form = new FormData(event.currentTarget);
        if (action !== "approve" && !reason.trim()) {
          setError(
            action === "return"
              ? "请填写退回依据。"
              : action === "answer"
                ? "请填写答复。"
                : "请写明需要说明什么。",
          );
          return;
        }
        setSending(true);
        setError("");
        try {
          await onDecide(action, reason.trim(), form);
        } catch (e) {
          setError(e instanceof Error ? e.message : String(e));
        } finally {
          setSending(false);
        }
      }}
    >
      {opinion && <DecisionOpinion opinion={opinion} />}
      {grants && <p className="decision-grants">{grants}</p>}
      {notice}
      {/* Without a way to return, the reason of an acceptance needs its own place. */}
      {accepts && !others && (expanded || reasonRequired) && reasonField}
      {accepts && (
        <div className="actions">
          <button
            type="submit"
            value="approve"
            className="primary"
            disabled={waiting || blocked || (reasonRequired && !reason.trim())}
          >
            {acceptLabel}
          </button>
        </div>
      )}
      {others && (
        <details open={expanded || has("answer") || undefined}>
          <summary>
            {has("answer")
              ? "答复或退回"
              : has("explain")
                ? "退回或要求说明"
                : "填写意见或退回"}
          </summary>
          {reasonField}
          {has("return") && fields}
          <div className="actions">
            {has("answer") && (
              <button type="submit" value="answer" disabled={waiting}>
                提交答复
              </button>
            )}
            {has("return") && (
              <button
                type="submit"
                value="return"
                disabled={waiting || !reason.trim()}
              >
                {returnLabel}
              </button>
            )}
            {has("explain") && (
              <button type="submit" value="explain" disabled={waiting}>
                请主管说明
              </button>
            )}
          </div>
        </details>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {evidence && (
        <section aria-label="依据">
          <h5>依据</h5>
          {evidence}
        </section>
      )}
      {children}
    </form>
  );
}
