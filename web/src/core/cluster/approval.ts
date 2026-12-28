// What an item that waits for a decision means, and the command that decides about it.
import type { Row } from "../../sdk/rpc-types";
import type { Attempt } from "./command";
import type { Transport } from "./transport";
import { amount, operationName } from "./wording";

export function headline(item: Row): string {
  if (item.kind === "tool") return `Agent 工具写入 ${item.tool}`;
  if (item.kind === "question")
    return item.request.interaction.data?.label ?? "等待答复的问题";
  return `${operationName(item)} ${amount(item.units, item.currency)}`;
}

/** What approving sets in motion outside, in one sentence. */
export function consequence(item: Row): string {
  if (item.kind === "tool")
    return "批准后，平台按下面列出的数量写入一次。数量在写入之前又有变化，或 Agent 移交了工作，都要重新批准。";
  const money = amount(item.units, item.currency);
  const target = item.target.name;
  const tries =
    item.attempts_left > 1
      ? `目标没有收到时最多派发 ${item.attempts_left} 次，用的是同一个业务键，不会重复生效。`
      : "只派发一次。";
  if (item.direction === "reverse")
    return `平台会要求 ${target} 从原交易中退回 ${money}。${tries}`;
  if (item.direction === "refund")
    return `平台会要求 ${target} 对一笔已经完成的交易退款 ${money}。${tries}`;
  return `平台会向 ${target} 发出“${operationName(item)}”，数量 ${money}。${tries}`;
}

export function refusal(item: Row): string {
  if (item.kind === "tool")
    return "不写入任何内容。Agent 会收到您填写的原因，本轮不能再提出同样的写入，可以换参数再提。";
  if (item.direction === "reverse")
    return "只关闭这一笔退回。钱或货仍在目标方，请求停下，由管理员决定重新登记还是按残留结案。";
  return item.ends_request
    ? "这笔操作不会发出，整个请求随之停止，已经生效的部分开始逐笔退回。"
    : "只关闭这一项，请求的其余部分继续。";
}

/** The answer to a question that has expired has to be asked for again. */
export async function reissued(
  transport: Transport,
  answer: Row,
  signal: AbortSignal,
  read: () => Promise<Row>,
) {
  const late = (answer.items as Row[]).filter((item) => item.expired);
  if (!late.length) return answer;
  for (const item of late)
    await transport.call("get", { request_id: item.request_id }, signal);
  return read();
}

export type Asked = {
  item: Row;
  action: "approve" | "reject";
  changed?: boolean;
};

function identity(action: string, item: Row) {
  // Two tabs of the same person send the same command, so it takes effect once.
  return `${action}:${item.key}:${item.revision}`;
}

export function attempt(
  transport: Transport,
  { item, action }: Asked,
  reason: string,
): Attempt {
  const { request_id, key, digest, revision } = item;
  const word = action === "approve" ? "批准" : "拒绝";
  if (item.kind === "tool") {
    // The digest covers the revision of the question, so a page that is behind decides nothing.
    const about = { request_id, round_id: item.round_id, call: key, digest };
    return {
      label: `${word} ${headline(item)}`,
      send: () =>
        action === "approve"
          ? transport.call("agent.approve_tool", about)
          : transport.call("agent.reject_tool", { ...about, reason }),
      done: () => `已${word} ${headline(item)}`,
    };
  }
  const command =
    action === "approve"
      ? { kind: "approve", key, digest, until: item.valid_until, revision }
      : { kind: "reject", key, digest, attempt: item.attempt, reason };
  return {
    label: `${word} ${headline(item)}`,
    send: () =>
      transport.transact(request_id, {
        op: "command",
        command_id: identity(action, item),
        command,
      }),
    done: () => `已${word} ${headline(item)}`,
  };
}
