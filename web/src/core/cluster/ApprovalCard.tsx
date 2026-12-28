// One thing a person may decide now, with what the decision does. Which decisions are possible
// comes from the server; an item without any says why.
import type { ReactNode } from "react";
import type { Row } from "../../sdk/rpc-types";
import { ServiceDecision } from "../../kit/ServiceDecision";
import { consequence, headline } from "./approval";
import { Facts, Json, Moment, type Fact } from "./parts";
import { amount, elapsed, errorText, reasonText } from "./wording";

export function Earlier({ item }: { item: Row }) {
  const before: Row[] = [
    ...(item.earlier ?? []).map((past: Row) => ({
      at: past.at,
      text: `${past.by} 批准过。${reasonText(past.reason)}`,
    })),
    ...(item.replaces ?? []).map((past: Row) => ({
      at: past.at,
      text: `此前登记的一笔 ${amount(past.units, past.currency)} 没有完成。${reasonText(past.ended)}${past.by ? `（${past.by}${past.reason ? `：${past.reason}` : ""}）` : ""}`,
    })),
  ];
  if (!before.length) return null;
  return (
    <div className="cluster-earlier">
      <strong>为什么又要批准</strong>
      <ul>
        {before.map((past, index) => (
          <li key={index}>
            {past.at ? (
              <>
                <Moment at={past.at} />{" "}
              </>
            ) : null}
            {past.text}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What a write of an agent does to each resource. */
export function Changes({ item }: { item: Row }) {
  if (item.kind !== "tool") return null;
  const count = (value: number) => value.toLocaleString("zh-CN");
  return (
    <table className="cluster-changes">
      <caption>写入的内容</caption>
      <thead>
        <tr>
          <th scope="col">资源</th>
          <th scope="col">现在</th>
          <th scope="col">改动</th>
          <th scope="col">写入后</th>
        </tr>
      </thead>
      <tbody>
        {item.changes.map((row: Row) => (
          <tr key={row.resource}>
            <th scope="row">{row.resource}</th>
            <td>{count(row.before)}</td>
            <td>{(row.delta > 0 ? "+" : "") + count(row.delta)}</td>
            <td>{count(row.after)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function ApprovalFacts({ item, now }: { item: Row; now: unknown }) {
  const { target = {}, original, parameters = [] } = item;
  const items: Fact[] = [
    ["工具用途", item.description],
    ...parameters.map(({ name, title, value }: Row): Fact => [
      title ? `参数：${title}` : `参数：${name}`,
      String(value),
    ]),
    ["Agent 的理由", item.kind === "tool" ? item.reason : undefined],
    [
      "提出的 Agent",
      item.agent && `${item.agent_principal}（岗位 ${item.agent}）`,
    ],
    ["目标", target.name],
    ["商户", target.merchant],
    ["账户", target.account],
    ["收款方", target.recipient],
    ["业务编号", item.subject],
    [
      "原交易",
      original && (
        <>
          <code>{original.receipt ?? "没有回执号"}</code> ·{" "}
          {amount(original.units, original.currency)} · 已退回{" "}
          {amount(original.returned, original.currency)}
        </>
      ),
    ],
    [
      "原交易所属调用",
      original && original.request_id !== item.request_id
        ? original.request_id
        : undefined,
    ],
    ["发起人", item.asked_by],
    [
      "等待自",
      <>
        <Moment at={item.since} />（{elapsed(item.since, now)}）
      </>,
    ],
    ["负责团队", item.team],
    [
      "批准有效期至",
      item.kind !== "tool" ? (
        <Moment at={item.valid_until} />
      ) : item.valid_until ? (
        <>
          <Moment at={item.valid_until} />
          ，或 Agent 提前移交
        </>
      ) : (
        "Agent 下一次移交"
      ),
    ],
    ["调用编号", <code>{item.request_id}</code>],
  ];
  return <Facts items={items} />;
}

export function ApprovalCard({
  item,
  now,
  held,
  decide,
  answer,
}: {
  item: Row;
  now: unknown;
  held: boolean;
  decide: (action: "approve" | "reject") => void;
  answer: (payload: Row) => Promise<void>;
}) {
  const title = headline(item);
  let body: ReactNode;
  if (item.kind === "question") {
    const { request } = item;
    // A handler need not name or describe its question.
    const interaction = {
      ...request.interaction,
      data: request.interaction.data ?? {},
      attachments: undefined,
    };
    body = (
      <>
        <ApprovalFacts item={item} now={now} />
        <Json title="请求内容" value={request.input} />
        {item.decisions.length > 0 && !item.expired && (
          <ServiceDecision
            key={item.version}
            item={{ ...request, interaction }}
            request={() => Promise.reject(new Error("此页不接收附件"))}
            scope={{}}
            busy={held}
            submit={answer}
          />
        )}
        {item.expired && (
          <p role="status">问题已过有效期，正在请服务器重新提出。</p>
        )}
      </>
    );
  } else {
    body = (
      <>
        <p className="cluster-consequence">{consequence(item)}</p>
        <Changes item={item} />
        <Earlier item={item} />
        <ApprovalFacts item={item} now={now} />
        <p className="cluster-scope">
          批准只对这一份内容有效，内容改变后要重新批准。内容摘要{" "}
          <code title={item.digest}>{String(item.digest).slice(0, 12)}</code>
        </p>
        <Json title="发给目标的完整内容" value={item.payload} />
        {item.decisions.length > 0 && (
          <div className="actions">
            {item.decisions.includes("reject") && (
              <button
                type="button"
                disabled={held}
                onClick={() => decide("reject")}
                aria-label={`拒绝 ${title}`}
              >
                拒绝
              </button>
            )}
            {item.decisions.includes("approve") && (
              <button
                type="button"
                className="primary"
                disabled={held}
                onClick={() => decide("approve")}
                aria-label={`批准 ${title}`}
              >
                批准
              </button>
            )}
          </div>
        )}
      </>
    );
  }
  return (
    <article className="cluster-card" aria-label={title}>
      <h3>
        {title}
        {item.direction === "reverse" && <small>退回原交易</small>}
      </h3>
      {item.blocked && (
        <p className="cluster-blocked">
          现在不能批准：{errorText(item.blocked)}
        </p>
      )}
      {body}
    </article>
  );
}
