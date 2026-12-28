// Finds requests by what a person has in hand, and opens one of them.
import { useCallback, useState, type FormEvent } from "react";
import type { Row } from "../../sdk/rpc-types";
import { pages, useSnapshot } from "./live";
import { Moment, Reading, type Session } from "./parts";
import { RequestDetail } from "./RequestDetail";
import {
  elapsed,
  knownError,
  statusText,
  statusTone,
  STATUSES,
  turnText,
} from "./wording";

const PAGE = 25;
/** Whoever runs the deployment sees first what does not go on without a person here. */
const ATTENTION = ["operator", "developer", "counterparty", "compensator"];
const TURNS = [
  "operator",
  "developer",
  "counterparty",
  "approver",
  "compensator",
  "reviewer",
  "requester",
  "agent",
  "platform",
];

function time(value: FormDataEntryValue | null): number | undefined {
  const at = value ? new Date(String(value)).getTime() : NaN;
  return Number.isFinite(at) ? at : undefined;
}

function query(form: FormData): Row {
  const text = (name: string) =>
    String(form.get(name) ?? "").trim() || undefined;
  const turn = text("responsible");
  return {
    request_id: text("request_id"),
    request_key: text("request_key"),
    owner: text("owner"),
    status: text("status"),
    responsible: turn === "attention" ? ATTENTION : turn,
    since: time(form.get("since")),
    until: time(form.get("until")),
  };
}

function Filters({
  admin,
  apply,
}: {
  admin: boolean;
  apply: (by: Row) => void;
}) {
  return (
    <form
      className="cluster-filters"
      role="search"
      onSubmit={(event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        apply(query(new FormData(event.currentTarget)));
      }}
    >
      <label>
        调用编号
        <input name="request_id" autoComplete="off" />
      </label>
      <label>
        调用键
        <input name="request_key" autoComplete="off" />
      </label>
      {admin && (
        <label>
          请求方
          <input name="owner" autoComplete="off" />
        </label>
      )}
      <label>
        状态
        <select name="status">
          <option value="">全部</option>
          {STATUSES.map((status) => (
            <option key={status} value={status}>
              {statusText(status)}
            </option>
          ))}
        </select>
      </label>
      <label>
        等待谁
        <select name="responsible">
          <option value="">不限</option>
          <option value="attention">需要人工处置</option>
          {TURNS.map((turn) => (
            <option key={turn} value={turn}>
              {turnText(turn)}
            </option>
          ))}
        </select>
      </label>
      <label>
        受理不早于
        <input name="since" type="datetime-local" />
      </label>
      <label>
        受理早于
        <input name="until" type="datetime-local" />
      </label>
      <button className="primary">查找</button>
    </form>
  );
}

function RequestRow({
  item,
  now,
  open,
}: {
  item: Row;
  now: unknown;
  open: () => void;
}) {
  return (
    <li className="cluster-row" data-tone={statusTone(item.status)}>
      <button type="button" className="cluster-link" onClick={open}>
        {item.request_id}
      </button>
      <span className="manager-badge">{statusText(item.status)}</span>
      {item.disputed && <span className="cluster-flag">回执有争议</span>}
      <p>
        {item.message ? (
          <>
            {knownError(item.code) ?? item.message}
            {item.retrying && "（平台会自动继续）"}
          </>
        ) : (
          item.responsible && `等待${turnText(item.responsible)}`
        )}
      </p>
      <small>
        {item.responsible && (
          <>
            {turnText(item.responsible)} · 已停留 {elapsed(item.since, now)}{" "}
            ·{" "}
          </>
        )}
        {item.owner} 提交于 <Moment at={item.created_at} />
        {item.next_attempt_at > 0 && (
          <>
            {" "}
            · 下次尝试 <Moment at={item.next_attempt_at} />
          </>
        )}
        {item.node && <> · 节点 {item.node}</>}
      </small>
    </li>
  );
}

export function Requests({
  session,
  attention = false,
}: {
  session: Session;
  /** Only what does not go on by itself. */
  attention?: boolean;
}) {
  const { transport, live, actor } = session;
  const { seen } = live;
  const [by, setBy] = useState<Row>(
    attention ? { responsible: ATTENTION } : {},
  );
  const [wanted, setWanted] = useState(PAGE);
  const [chosen, setChosen] = useState<string>();
  const load = useCallback(
    async (signal: AbortSignal) => {
      const answer = await pages(
        (cursor) =>
          transport.call("requests", { ...by, cursor, limit: PAGE }, signal),
        wanted,
        5,
      );
      seen(answer);
      return answer;
    },
    [transport, by, wanted, seen],
  );
  const list = useSnapshot(load, live.tick);
  if (chosen)
    return (
      <RequestDetail
        session={session}
        id={chosen}
        close={() => setChosen(undefined)}
      />
    );
  return (
    <section aria-labelledby="requests">
      <h2 id="requests">{attention ? "需要处置的调用" : "调用查询"}</h2>
      {!attention && (
        <Filters
          admin={actor.role === "admin"}
          apply={(next) => {
            setWanted(PAGE);
            setBy(next);
            list.reload();
          }}
        />
      )}
      <Reading
        snapshot={list}
        empty={
          list.data?.items.length === 0 &&
          !list.data.next_cursor && (
            <p className="cluster-empty">
              {attention
                ? "没有停下来等待人工处置的调用。"
                : "没有符合条件的调用。"}
            </p>
          )
        }
      >
        {(data) => (
          <>
            <ul className="cluster-rows">
              {data.items.map((item: Row) => (
                <RequestRow
                  key={item.request_id}
                  item={item}
                  now={data.at}
                  open={() => setChosen(item.request_id)}
                />
              ))}
            </ul>
            {data.next_cursor && (
              <button
                type="button"
                disabled={list.loading}
                onClick={() => setWanted(data.items.length + PAGE)}
              >
                继续查找更早的调用
              </button>
            )}
          </>
        )}
      </Reading>
    </section>
  );
}
