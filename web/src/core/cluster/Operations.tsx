// The business operations of a request, each with what its target has said so far.
import type { Row } from "../../sdk/rpc-types";
import { Facts, Json, Moment } from "./parts";
import {
  amount,
  noteText,
  operationName,
  reasonText,
  stageText,
  verdictText,
} from "./wording";

function noteDetail(note: Row): string {
  const { detail = {} } = note;
  const parts = [
    detail.attempt && `第 ${detail.attempt} 次派发`,
    detail.number && `累计第 ${detail.number} 次查询`,
    detail.reason && reasonText(detail.reason),
    detail.units && `数量 ${detail.units}`,
    detail.responsible && `责任人 ${detail.responsible}`,
    detail.ticket && `工单 ${detail.ticket}`,
    detail.assignee && `责任人 ${detail.assignee}`,
  ];
  return parts.filter(Boolean).join("，");
}

function Evidence({ item }: { item: Row }) {
  const { audit } = item;
  if (!audit) return null;
  const evidence: Row[] = audit.evidence ?? [];
  const history: Row[] = audit.history ?? [];
  return (
    <>
      <h4>目标的回执</h4>
      {evidence.length === 0 && <p>还没有收到任何回执。</p>}
      <ul>
        {evidence.map((proof, index) => (
          <li key={index}>
            第 {proof.attempt} 次派发 · {verdictText(proof.verdict)}
            {proof.units > 0 && ` · 数量 ${proof.units}`}
            {proof.closed && " · 目标已关闭这次派发"} · 回执{" "}
            <code>{proof.receipt}</code>
          </li>
        ))}
      </ul>
      {item.stage === "sent" && (
        <p>
          已查询 {audit.probes} 次，下次查询 <Moment at={audit.next_probe} />
          。结果明确之前只查询，不会重发。
        </p>
      )}
      <details>
        <summary>经过（{history.length} 条）</summary>
        <ol className="cluster-events">
          {history.map((note) => (
            <li key={note.revision}>
              <Moment at={note.at} />
              <span>
                {noteText(note.kind)}
                {noteDetail(note) && `：${noteDetail(note)}`}
              </span>
              <small>{note.actor}</small>
            </li>
          ))}
        </ol>
      </details>
    </>
  );
}

export function Operations({ items }: { items: Row[] }) {
  return (
    <ul className="cluster-operations">
      {items.map((item) => (
        <li key={item.key} aria-label={operationName(item)}>
          <h4>
            {operationName(item)} {amount(item.units, item.currency)} ·{" "}
            {item.target} <small>{stageText(item.stage)}</small>
          </h4>
          <Facts
            items={[
              ["业务编号", item.subject],
              [
                "已生效",
                item.applied > 0 && amount(item.applied, item.currency),
              ],
              [
                "尚未收回",
                !item.settled &&
                  item.residual > 0 &&
                  amount(item.residual, item.currency),
              ],
              ["目标回执", item.receipt && <code>{item.receipt}</code>],
              [
                "对应原交易",
                item.original && <code>{item.original.receipt}</code>,
              ],
              ["已派发", item.attempt > 0 && `${item.attempt} 次`],
              ["负责团队", item.team],
              [
                "核对责任人",
                item.audit?.correction &&
                  `${item.audit.correction.assignee}（工单 ${item.audit.correction.ticket}）`,
              ],
              [
                "残留结案",
                item.audit?.waiver &&
                  `${amount(item.audit.waiver.units, item.currency)}，责任人 ${item.audit.waiver.responsible}，${item.audit.waiver.reason}`,
              ],
              [
                "拒绝",
                item.audit?.rejection &&
                  `${item.audit.rejection.principal}：${item.audit.rejection.reason}`,
              ],
            ].map(([name, value]) => [String(name), value || undefined])}
          />
          <Evidence item={item} />
          <Json title="账本中的记录" value={item.audit} />
        </li>
      ))}
    </ul>
  );
}
