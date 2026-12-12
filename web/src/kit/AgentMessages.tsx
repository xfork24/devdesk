import { useState } from "react";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { shortId } from "../sdk/display-text";
import type { Request, Row } from "../sdk/rpc-types";
import { SelectRules } from "./PlanningProgress";
import { selectedRules } from "./rule-reference";
import { useReading } from "./reading-state";

const actions: Record<string, string> = {
  question: "咨询",
  answer: "答复",
  suggestion: "建议",
  delegate: "委托",
  accept: "接单",
  reject: "拒绝",
  progress: "进度",
  result: "报告结果",
  cancel: "取消",
};
const time = (t: number) =>
  new Date(t).toLocaleString("zh-CN", { hour12: false });
type Props = {
  request: Request;
  project: string;
  session: Row;
  name: (revision: string) => string;
  locate: (session: string, turn: string) => void;
};

export function AgentMessages({
  request,
  project,
  session,
  name,
  locate,
}: Props) {
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState("");
  const [offset, setOffset] = useState(0);
  const record = useReading(
    request,
    "query.agent_messages",
    { project_id: project, session_id: session.id },
    open,
    session.revision,
  );
  const channel = record.value?.data?.channel;
  const selection = selectedRules(project);
  const rules = selection?.rules;
  const remote = channel?.peers?.find((p: Row) => p.host && p.host !== "local");
  const options = useReading(
    request,
    "query.sessions",
    { project_id: project, owner_id: project, offset, limit: 100 },
    open && record.value?.revision === 0,
  );
  const configure = async (payload: Row) => {
    setSaving(true);
    setFailure("");
    try {
      await request("agent.channel.configure", {
        project_id: project,
        command_id: crypto.randomUUID(),
        target: session.id,
        expected_revision: record.value?.revision,
        payload,
      });
      record.retry();
    } catch (error) {
      setFailure(String(error));
    } finally {
      setSaving(false);
    }
  };
  const participant = (sid: string) =>
    name(
      channel.peers.find((p: Row) => p.session_id === sid)?.agent_revision_id ||
        sid,
    );
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>Agent 双向通信</summary>
      <ActionButton
        type="button"
        disabled={saving || record.loading}
        onClick={record.retry}
      >
        刷新通信记录
      </ActionButton>
      {(record.error || options.error || failure) && (
        <p role="alert">{record.error || options.error || failure}</p>
      )}
      {record.loading && <p role="status">正在读取通信记录…</p>}
      {channel ? (
        <>
          <p>
            {channel.peers
              .map(
                (p: Row) =>
                  name(p.agent_revision_id) + " · " + shortId(p.session_id),
              )
              .join(" ↔ ")}
          </p>
          <p>
            {channel.revoked_at
              ? "已撤销 " + time(channel.revoked_at)
              : "授权截至 " + time(channel.expires_at)}{" "}
            · {channel.budget.allow_delegation ? "可委托" : "仅咨询"} · 最多{" "}
            {channel.budget.max_messages} 条消息、{channel.budget.max_turns}{" "}
            轮自动处理、{channel.budget.max_bytes} 字节
            {channel.budget.spend &&
              " · 估价上限 " +
                channel.budget.spend.max_micros / 1e6 +
                " " +
                channel.budget.spend.currency}
          </p>
          {!channel.revoked_at && (
            <ActionButton
              type="button"
              disabled={saving}
              onClick={() => configure({ revoke: true })}
            >
              撤销通信授权
            </ActionButton>
          )}
          {channel.rules && (
            <p>本次沟通基于已确认规则 {channel.rules.digest.slice(0, 12)}</p>
          )}
          <ol aria-label="双方通信记录">
            {channel.messages.map((r: Row) => (
              <li key={r.id} id={"peer-" + r.id}>
                <strong>
                  {participant(r.sender)} → {participant(r.recipient)} ·{" "}
                  {actions[r.message.kind]}
                </strong>{" "}
                · {time(r.sent_at)}
                <p>{r.message.text}</p>
                {channel.rules &&
                  !channel.revoked_at &&
                  channel.expires_at > Date.now() &&
                  r.message.kind === "answer" &&
                  !r.stopped && (
                    <SelectRules
                      project={project}
                      selection={{
                        rules: channel.rules,
                        reply: { session_id: r.recipient, message_id: r.id },
                      }}
                    />
                  )}
                {remote && (
                  <RemoteReceipt
                    row={r}
                    project={project}
                    data={record.value?.data}
                    saving={saving}
                    configure={configure}
                  />
                )}
                {!remote && "已收件 · "}
                {r.message.message_id}
                {r.message.reply_to && (
                  <a href={"#peer-" + r.message.reply_to}> 查看原请求</a>
                )}
                {remote?.session_id === r.sender ? (
                  <span>
                    对端 {remote.host} · 轮次 {shortId(r.turn_id)}
                  </span>
                ) : (
                  <ActionButton
                    type="button"
                    onClick={() => locate(r.sender, r.turn_id)}
                  >
                    发件轮次
                  </ActionButton>
                )}
                {r.stopped
                  ? "已停止 · " + r.stopped
                  : r.queued_for
                    ? "等待准入"
                    : null}
                {r.admitted_turn &&
                  remote?.session_id !==
                    (r.message.kind === "accept" ? r.sender : r.recipient) && (
                    <ActionButton
                      type="button"
                      onClick={() =>
                        locate(
                          r.message.kind === "accept" ? r.sender : r.recipient,
                          r.admitted_turn,
                        )
                      }
                    >
                      {r.message.kind === "accept" ? "工作已准入" : "已投递"} ·{" "}
                      {time(r.admitted_at)}
                    </ActionButton>
                  )}
                {remote?.session_id !== r.sender &&
                  r.message.materials.map((m: Row) => (
                    <ActionButton
                      type="button"
                      key={m.turn_id}
                      onClick={() => locate(m.session_id, m.turn_id)}
                      title={m.input_digest}
                    >
                      引用材料 · {shortId(m.input_digest)}
                    </ActionButton>
                  ))}
              </li>
            ))}
          </ol>
        </>
      ) : (
        record.value?.revision === 0 && (
          <ActionForm
            onSubmit={(e) => {
              e.preventDefault();
              const data = new FormData(e.currentTarget);
              const limit = Number(data.get("cost"));
              void configure({
                peer_session_id: data.get("peer"),
                ...(rules && data.has("rules") ? { rules } : {}),
                expires_at: Date.now() + 3600000,
                budget: {
                  max_messages: 16,
                  max_turns: 8,
                  max_bytes: 16384,
                  allow_delegation: data.has("delegate"),
                  ...(limit
                    ? {
                        spend: {
                          currency: "USD",
                          max_micros: Math.round(limit * 1e6),
                        },
                      }
                    : {}),
                },
              });
            }}
          >
            <p>
              仅连接同项目的两个普通会话。双方须使用只读沙箱、只读禁网
              Harness，且仅启用 Agent Message 工具。每个会话只可授权一次。
            </p>
            {rules && (
              <label>
                <input type="checkbox" name="rules" />
                与双方共享已确认规则及其引用的材料原文（摘要{" "}
                {rules.digest.slice(0, 12)}）
              </label>
            )}
            <label>
              对端会话
              <ActionSelect name="peer" key={offset} required defaultValue="">
                <option value="">请选择另一个 Agent 的会话</option>
                {options.value?.sessions
                  ?.filter(
                    (s: Row) =>
                      s.id !== session.id &&
                      s.runtime_binding?.agent_configuration?.tool_revisions?.includes(
                        "builtin-tool-agent-message:1",
                      ) &&
                      !s.workflow_context,
                  )
                  .map((s: Row) => (
                    <option key={s.id} value={s.id}>
                      {name(s.agent)} · {shortId(s.id)}
                    </option>
                  ))}
              </ActionSelect>
            </label>
            {offset > 0 && (
              <ActionButton
                type="button"
                onClick={() => setOffset(offset - 100)}
              >
                上一页
              </ActionButton>
            )}
            {options.value?.total > offset + 100 && (
              <ActionButton
                type="button"
                onClick={() => setOffset(offset + 100)}
              >
                下一页
              </ActionButton>
            )}
            <label>
              <input type="checkbox" name="delegate" />
              允许双方委托只读任务
            </label>
            <label>
              两个会话累计估价上限（美元，可选）
              <input type="number" min="0.000001" step="0.000001" name="cost" />
            </label>
            <p>
              1 小时内最多 16 条消息、8 轮自动处理、16
              KiB。设置费用上限后，缺少计价信息将阻止自动投递。
            </p>
            <ActionButton type="submit" disabled={saving || options.loading}>
              授权双向通信
            </ActionButton>
          </ActionForm>
        )
      )}
    </details>
  );
}

function RemoteReceipt({
  row: r,
  project,
  data,
  saving,
  configure,
}: {
  row: Row;
  project: string;
  data: Row;
  saving: boolean;
  configure: (payload: Row) => Promise<void>;
}) {
  const incoming = data.inbox?.[r.id];
  const proof = incoming || data.outbox?.[r.id];
  const ch = data.channel;
  const local = ch.peers[0].session_id;
  const link = selectedRules(project);
  const active = !ch.revoked_at && !r.stopped && ch.expires_at > Date.now();
  const review = incoming?.review?.decision;
  const replies: Row[] = ch.messages.filter(
    (m: Row) => m.message.reply_to === r.id,
  );
  const accepted =
    r.message.kind === "delegate" &&
    replies.some(
      (a) =>
        a.message.kind === "accept" &&
        !a.stopped &&
        (data.inbox?.[a.id] || data.outbox?.[a.id]?.state === "received"),
    ) &&
    !replies.some((a) => ["reject", "cancel"].includes(a.message.kind));
  if (!proof) return <p>等待投递回执</p>;
  return (
    <>
      <p>
        跨端
        {incoming
          ? "已收件"
          : proof.state === "received"
            ? "已送达"
            : proof.state === "rejected"
              ? "已拒绝"
              : "等待对端确认"}{" "}
        · 摘要 {shortId(proof.digest)} {proof.reason}
      </p>
      {incoming?.excerpts?.map((s: string, i: number) => (
        <blockquote key={i}>{s}</blockquote>
      ))}
      {review && (
        <p>
          {review.accepted ? "本地已签收" : "本地已拒绝"} · {review.reason}
        </p>
      )}
      {active && incoming && !review && r.message.kind === "result" && (
        <ActionForm
          className="actions"
          onSubmit={(e) => {
            e.preventDefault();
            const button = (e.nativeEvent as SubmitEvent).submitter;
            const reason = String(
              new FormData(e.currentTarget).get("reason"),
            ).trim();
            if (!(button instanceof HTMLButtonElement) || !reason) return;
            void configure({
              result_review: {
                message_id: r.id,
                digest: proof.digest,
                accepted: button.value === "accept",
                reason,
              },
            });
          }}
        >
          <label>
            本地核验依据
            <input required maxLength={2048} name="reason" />
          </label>
          <ActionButton disabled={saving} type="submit" value="accept">
            签收结果
          </ActionButton>
          <ActionButton disabled={saving} type="submit" value="reject">
            拒绝结果
          </ActionButton>
        </ActionForm>
      )}
      {active &&
        link &&
        (accepted || review?.accepted) &&
        (incoming || proof.state === "received") && (
          <SelectRules
            project={project}
            selection={{
              ...link,
              peer: {
                session_id: local,
                message_id: r.id,
                digest: proof.digest,
              },
            }}
          />
        )}
    </>
  );
}
