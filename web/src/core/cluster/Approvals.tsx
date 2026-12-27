// Everything the signed-in person may decide now, over all requests. A decision is bound to the
// version on the screen: it is read again before anything is sent, and the server checks the
// content once more.
import { useCallback, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import {
  attempt,
  consequence,
  headline,
  refusal,
  reissued,
  type Asked,
} from "./approval";
import { ApprovalCard, ApprovalFacts, Changes, Earlier } from "./ApprovalCard";
import { useCommand } from "./command";
import { pages, useSnapshot } from "./live";
import {
  Confirm,
  Moment,
  Outcome,
  Reading,
  Words,
  type Session,
} from "./parts";

const PAGE = 20;

export function Approvals({ session }: { session: Session }) {
  const { transport, live, actor } = session;
  const [wanted, setWanted] = useState(PAGE);
  const [asked, setAsked] = useState<Asked>();
  const [notice, setNotice] = useState("");
  const { seen, refresh } = live;

  const load = useCallback(
    async (signal: AbortSignal) => {
      const read = () =>
        pages(
          (cursor) =>
            transport.call("approvals", { cursor, limit: PAGE }, signal),
          wanted,
        );
      const answer = await reissued(transport, await read(), signal, read);
      seen(answer);
      return answer;
    },
    [transport, wanted, seen],
  );
  const list = useSnapshot(load, live.tick);
  const command = useCommand(refresh);

  /** The item as it is now, or nothing if it no longer waits for this person. */
  async function current(item: Row): Promise<Row | undefined> {
    const answer = await transport.call("approvals", {
      request_id: item.request_id,
    });
    return (answer.items as Row[]).find(
      (one) => one.kind === item.kind && one.key === item.key,
    );
  }

  async function submit(form: FormData) {
    if (!asked) return;
    const { item, action } = asked;
    const reason = String(form.get("reason") ?? "").trim();
    let stay = false;
    await command.start(async () => {
      const now = await current(item);
      if (!now || !now.decisions.includes(action)) {
        setNotice(
          `“${headline(item)}”在此期间已经不再等待您的决定，没有提交任何内容。`,
        );
        return undefined;
      }
      if (now.version !== item.version) {
        // The dialog now shows the new content, and it has to be confirmed again.
        stay = true;
        setAsked({ item: now, action, changed: true });
        return undefined;
      }
      setAsked(undefined);
      return attempt(transport, asked, reason);
    });
    if (!stay) setAsked(undefined);
    refresh();
  }

  function decide(item: Row, action: Asked["action"]) {
    setNotice("");
    command.dismiss();
    setAsked({ item, action });
  }

  async function answer(item: Row, payload: Row) {
    setNotice("");
    await command.start(async () => {
      const label = `答复 ${headline(item)}`;
      // The question and its version are part of the command, so an old one is refused.
      const { sha256: _shown, ...params } = payload;
      return {
        label,
        send: () =>
          transport.call("respond", { request_id: item.request_id, ...params }),
        done: (receipt) =>
          receipt.interaction?.interaction_id === payload.interaction_id
            ? "已记下您的一票，还在等其他审批人"
            : `答复已生效：${headline(item)}`,
      };
    });
  }

  return (
    <section aria-labelledby="approvals">
      <h2 id="approvals">
        {actor.role === "requester" ? "待我答复" : "待审批"}
      </h2>
      <p className="cluster-hint">
        {actor.role === "approver"
          ? "这里列出您现在可以决定的全部事项，最早受理的在前。数量按契约的计量单位显示，平台不换算。"
          : "这里列出正在等您答复的问题，最早受理的在前。"}
      </p>
      <Outcome command={command} />
      {notice && (
        <p className="cluster-outcome" role="status">
          {notice}
        </p>
      )}
      <Reading
        snapshot={list}
        empty={
          list.data?.items.length === 0 &&
          !list.data.next_cursor && (
            <p className="cluster-empty">现在没有等您处理的事项。</p>
          )
        }
      >
        {(data) => (
          <>
            {data.items.map((item: Row) => (
              <ApprovalCard
                key={item.kind + item.request_id + item.key}
                item={item}
                now={data.at}
                held={command.held}
                decide={(action) => decide(item, action)}
                answer={(payload) => answer(item, payload)}
              />
            ))}
            {data.next_cursor && (
              <button
                type="button"
                disabled={list.loading}
                onClick={() => setWanted(data.items.length + PAGE)}
              >
                继续加载
              </button>
            )}
          </>
        )}
      </Reading>
      {asked && (
        <Confirm
          title={`${asked.action === "approve" ? "批准" : "拒绝"} ${headline(asked.item)}`}
          action={asked.action === "approve" ? "确认批准" : "确认拒绝"}
          danger={asked.action === "reject"}
          disabled={command.held}
          close={() => setAsked(undefined)}
          submit={(form) => void submit(form)}
        >
          {asked.changed && (
            <p role="alert">
              内容在此期间已经变化，没有提交。下面是最新的内容，请重新确认。
            </p>
          )}
          <p>
            {asked.action === "approve"
              ? consequence(asked.item)
              : refusal(asked.item)}
          </p>
          {asked.action === "approve" && asked.item.kind !== "tool" && (
            <p>
              批准在 <Moment at={asked.item.valid_until} />{" "}
              前有效，只对这一份内容有效。
            </p>
          )}
          <Changes item={asked.item} />
          <Earlier item={asked.item} />
          <ApprovalFacts item={asked.item} now={list.data?.at} />
          {asked.action === "reject" && (
            <Words
              name="reason"
              label="拒绝原因"
              hint={
                asked.item.kind === "tool"
                  ? "会交给 Agent，并留在请求的记录里。"
                  : "会记入账本，发起人和管理员都能看到。"
              }
            />
          )}
        </Confirm>
      )}
    </section>
  );
}
