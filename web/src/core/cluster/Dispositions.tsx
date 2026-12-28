// What an administrator, or the requester, can do about a request now. The server lists the
// actions and what each asks for; this file only puts the answers into the command.
import { useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import type { Command } from "./command";
import { answersOf, current, disposition, named, wording } from "./disposition";
import { Confirm, Words } from "./parts";
import type { Transport } from "./transport";
import { amount, inputText, moment, stageText } from "./wording";

function Input({ input, currency }: { input: Row; currency: unknown }) {
  const label = inputText(input.name);
  if (input.type === "text") return <Words name={input.name} label={label} />;
  if (input.type === "time")
    return (
      <label>
        {label}
        <input name={input.name} type="datetime-local" required />
      </label>
    );
  if (input.name === "limit")
    return (
      <label>
        {label}
        <input
          name={input.name}
          type="number"
          required
          min={1}
          step={1}
          defaultValue={10}
        />
        <small>到目前为止已查询 {input.min - 1} 次。</small>
      </label>
    );
  if (input.exact !== undefined)
    return (
      <label>
        {label}
        <input
          name={input.name}
          type="number"
          required
          min={input.exact}
          max={input.exact}
          step={1}
          autoComplete="off"
        />
        <small>
          账本中尚未收回 {amount(input.exact, currency)}
          。请照此数量填写，服务器会再核对一次。
        </small>
      </label>
    );
  return (
    <label>
      {label}
      <input
        name={input.name}
        type="number"
        required
        min={input.min}
        max={input.max}
        step={1}
        defaultValue={input.value ?? input.min}
      />
      {input.max !== undefined && (
        <small>最多 {amount(input.max, currency)}</small>
      )}
    </label>
  );
}

/** What the end of the request does not take back by itself. */
function Leaves({ review, items }: { review: Row; items: Row[] }) {
  if (!items.length) return <p>这个请求在外部没有已生效或结果未知的操作。</p>;
  return (
    <div className="cluster-earlier">
      <strong>目前留在外部的操作</strong>
      <ul>
        {items.map((item) => (
          <li key={item.key}>
            {named(review, item.key)} {amount(item.units, item.currency)}（
            {item.target}）：{stageText(item.stage)}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function Dispositions({
  transport,
  review,
  command: held,
}: {
  transport: Transport;
  review: Row;
  command: Command;
}) {
  const [offer, setOffer] = useState<{ offer: Row; revision: number }>();
  const { request, actions, own_request, actor } = review;
  // What was asked about has changed meanwhile, so the question is asked again.
  const changed = offer && offer.revision !== request.revision;
  const shown = offer && wording(offer.offer);
  const subject = offer && named(review, offer.offer.key);
  if (!actions.length)
    return (
      <p>
        {own_request && actor.role === "admin"
          ? "这笔业务由您提交，由别的管理员处置。"
          : "现在没有您可以执行的动作。"}
      </p>
    );
  return (
    <>
      <ul className="cluster-actions">
        {(actions as Row[]).map((item) => {
          const { title, effect } = wording(item);
          const about = named(review, item.key);
          return (
            <li key={item.action + (item.key ?? "")}>
              <div>
                <strong>
                  {title}
                  {about && `（${about}）`}
                  {item.subject && ` · ${item.subject}`}
                </strong>
                <p>{effect}</p>
              </div>
              <button
                type="button"
                disabled={held.held}
                onClick={() => {
                  held.dismiss();
                  setOffer({ offer: item, revision: request.revision });
                }}
              >
                {title}…
              </button>
            </li>
          );
        })}
      </ul>
      {offer && shown && (
        <Confirm
          key={offer.offer.action}
          title={subject ? `${shown.title}（${subject}）` : shown.title}
          action={shown.confirm}
          danger={["cancel", "accept_residual"].includes(offer.offer.action)}
          disabled={held.held || changed}
          close={() => setOffer(undefined)}
          submit={(form) => {
            void held.start(async () => {
              const { review: now, offer: open } = await current(
                transport,
                review,
                offer.offer,
              ).finally(() => setOffer(undefined));
              return disposition(transport, now, open, answersOf(open, form));
            });
          }}
        >
          {changed && (
            <p role="alert">
              请求在此期间已经变化（{moment(request.since)}
              ），没有提交。请返回后按最新状态重新选择。
            </p>
          )}
          <p>{shown.effect}</p>
          {offer.offer.action === "cancel" && (
            <Leaves review={review} items={offer.offer.leaves} />
          )}
          {offer.offer.covers && (
            <p>
              涉及的操作：
              {offer.offer.covers.map((one: Row) => one.name).join("、")}
            </p>
          )}
          {(offer.offer.inputs as Row[]).map((input) => (
            <Input
              key={input.name}
              input={input}
              currency={offer.offer.currency}
            />
          ))}
        </Confirm>
      )}
    </>
  );
}
