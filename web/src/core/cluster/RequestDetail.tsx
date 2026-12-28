// One request: why it stands where it stands, who has to act, what can be done, and what has
// happened inside and outside.
import { useCallback, useEffect, useRef } from "react";
import { serviceState } from "../../sdk/service-state";
import type { Row } from "../../sdk/rpc-types";
import {
  ManagerSection,
  ManagerSummary,
  ManagerTodo,
} from "../../kit/ManagerPage";
import { useCommand } from "./command";
import { Dispositions } from "./Dispositions";
import { History } from "./History";
import { useSnapshot } from "./live";
import { Operations } from "./Operations";
import { Facts, Json, Moment, Outcome, Reading, type Session } from "./parts";
import {
  amount,
  dispositions,
  elapsed,
  elsewhereText,
  knownError,
  statusText,
  statusTone,
  turnText,
} from "./wording";

/** Why it does not go on, in our words where we have some and in the server's otherwise. */
function Reason({ request }: { request: Row }) {
  const { handling, error } = request;
  const code = handling?.code ?? error?.code;
  if (!code) return null;
  const message = handling?.message ?? error?.message;
  return (
    <>
      <p className="cluster-reason">
        {message ?? knownError(code)}
        {handling?.retrying && " （平台会自动继续）"}
      </p>
      {knownError(code) && message !== knownError(code) && (
        <p>{knownError(code)}</p>
      )}
      <small>
        原因代码 <code>{code}</code>
        {error?.cause && (
          <>
            {" "}
            · 起因 <code>{error.cause}</code>
          </>
        )}
      </small>
    </>
  );
}

function Decided({ items }: { items: Row[] }) {
  return (
    <ul>
      {items.map((note, index) => (
        <li key={index}>
          <Moment at={note.at} /> {note.by}：
          {dispositions[note.action]?.title ?? note.action}，{note.reason}
        </li>
      ))}
    </ul>
  );
}

function Files({ request }: { request: Row }) {
  const files: Row[] = request.files ?? [];
  return (
    <>
      {files.map((file) => (
        <p key={file.file_id}>
          {file.name ?? file.filename} · {file.kind} · {file.size} B<br />
          <code>SHA-256 {file.sha256}</code>
        </p>
      ))}
      <Json title="输入" value={request.input} />
      <Json title="结果" value={request.result} />
    </>
  );
}

function Archive({ session, id }: { session: Session; id: string }) {
  const { transport } = session;
  const load = useCallback(
    (signal: AbortSignal) =>
      transport.call(
        "archive",
        { request_id: id, metadata_only: true },
        signal,
      ),
    [transport, id],
  );
  return (
    <Reading snapshot={useSnapshot(load, 0)}>
      {(entry) =>
        entry.sha256 ? (
          <p>
            已归档到版本 {entry.revision} · <code>SHA-256 {entry.sha256}</code>
          </p>
        ) : (
          <p>
            尚未归档
            {entry.code ? `，最近一次失败：${entry.code}` : "，后台会自动完成"}
          </p>
        )
      }
    </Reading>
  );
}

function Shown({
  session,
  review,
  command,
}: {
  session: Session;
  review: Row;
  command: ReturnType<typeof useCommand>;
}) {
  const { request, operations, elsewhere, at } = review;
  const admin = session.actor.role === "admin";
  const ended = serviceState(request.status).finished;
  return (
    <>
      <ManagerSummary
        label="调用概览"
        title={request.request_id}
        status={statusText(request.status)}
        tone={statusTone(request.status)}
      >
        <Reason request={request} />
        <Facts
          items={[
            ["现在等待", request.responsible && turnText(request.responsible)],
            [
              "已停留",
              !ended && (
                <>
                  {elapsed(request.since, at)}（自 <Moment at={request.since} />
                  ）
                </>
              ),
            ],
            [
              "下次尝试",
              request.next_attempt_at > 0 && (
                <Moment at={request.next_attempt_at} />
              ),
            ],
            ["已重试", request.attempts > 0 && `${request.attempts} 次`],
            ["执行节点", request.node],
            ["领取次数", request.epoch],
            [
              "执行租约至",
              request.status === "running" && (
                <Moment at={request.lease_until} />
              ),
            ],
            ["租约丢失", request.lease_losses > 0 && request.lease_losses],
            ["步骤", request.step],
            ["请求方", request.owner],
            ["服务", `${request.service} · v${request.version}`],
            ["受理时间", <Moment at={request.created_at} />],
          ].map(([name, value]) => [String(name), value || undefined])}
        />
        {request.settlement?.items && (
          <p>
            残留结案：
            {request.settlement.items
              .map(
                (left: Row) =>
                  `${amount(left.units, left.currency)}，责任人 ${left.responsible}`,
              )
              .join("；")}
          </p>
        )}
      </ManagerSummary>
      <ManagerTodo title="可以执行的处置">
        <Dispositions
          transport={session.transport}
          review={review}
          command={command}
        />
        {elsewhere.length > 0 && (
          <>
            <p>这个请求还可以：</p>
            <ul>
              {(elsewhere as Row[]).map((item) => (
                <li key={item.action}>{elsewhereText(item.action)}</li>
              ))}
            </ul>
          </>
        )}
      </ManagerTodo>
      {operations.length > 0 && (
        <ManagerSection
          title="业务操作与回执"
          note={`${operations.length} 笔`}
          open
        >
          <Operations items={operations} />
        </ManagerSection>
      )}
      {request.resolutions?.length > 0 && (
        <ManagerSection
          title="人工处置记录"
          note={`${request.resolutions.length} 条`}
          open
        >
          <Decided items={request.resolutions} />
        </ManagerSection>
      )}
      <ManagerSection
        title="执行时间线"
        note={`${request.revision} 条记录`}
        open
      >
        <History
          session={session}
          id={request.request_id}
          revision={request.revision}
        />
      </ManagerSection>
      <ManagerSection
        title="内容与文件"
        note={`${request.files?.length ?? 0} 个文件`}
      >
        <Files request={request} />
        {admin && ended && (
          <Archive session={session} id={request.request_id} />
        )}
      </ManagerSection>
    </>
  );
}

export function RequestDetail({
  session,
  id,
  close,
}: {
  session: Session;
  id: string;
  close: () => void;
}) {
  const { transport, live } = session;
  const { refresh } = live;
  const back = useRef<HTMLButtonElement>(null);
  useEffect(() => back.current?.focus(), []);
  const load = useCallback(
    async (signal: AbortSignal) => {
      const review = await transport.call("review", { request_id: id }, signal);
      // A single detail cannot acknowledge changes on the underlying list.
      return review;
    },
    [transport, id],
  );
  const review = useSnapshot(load, live.tick);
  const command = useCommand(refresh);
  return (
    <section aria-label={`调用 ${id}`}>
      <p>
        <button type="button" ref={back} onClick={close}>
          ← 返回列表
        </button>
      </p>
      <Outcome command={command} />
      <Reading snapshot={review}>
        {(data) => <Shown session={session} review={data} command={command} />}
      </Reading>
    </section>
  );
}
