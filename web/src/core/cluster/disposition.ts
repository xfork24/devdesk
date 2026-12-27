// An offer of the server and the command that takes it up. The server decides what is possible;
// here the answers of a person are only put where the command expects them.
import type { Row } from "../../sdk/rpc-types";
import type { Attempt } from "./command";
import { CallError, type Transport } from "./transport";
import { dispositions, operationName } from "./wording";

export type Answers = Record<string, string | number>;

export function wording(offer: Row) {
  return (
    dispositions[offer.action] ?? {
      title: offer.action,
      effect: "",
      confirm: "提交",
    }
  );
}

/** The operation an action is about, in words. */
export function named(review: Row, key: unknown): string {
  const item = (review.operations as Row[]).find((one) => one.key === key);
  return item ? operationName(item) : "";
}

/** The offer as it stands now. Asking the target again counts on the operation without changing
 * what was decided about; any other change means the person has to look again. */
export async function current(transport: Transport, seen: Row, offer: Row) {
  const { request_id, revision } = seen.request;
  const review = await transport.call("review", { request_id });
  const open = (review.actions as Row[]).find(
    (one) => one.action === offer.action && one.key === offer.key,
  );
  if (!open || review.request.revision !== revision)
    throw new CallError("stale", "refused");
  return { review, offer: open };
}

/** The command as the server expects it. Its identity is made once, when it is first sent. */
export function disposition(
  transport: Transport,
  review: Row,
  offer: Row,
  answers: Answers,
): Attempt {
  const { request_id, revision } = review.request;
  const { title } = wording(offer);
  const command_id = crypto.randomUUID();
  const { reason, ...rest } = answers;
  const about = named(review, offer.key);
  const label = about ? `${title}（${about}）` : title;
  const done = () => label;
  if (offer.method === "service.transaction") {
    const { action: kind, key } = offer;
    const action = {
      op: "command",
      command_id,
      command: {
        kind,
        key,
        revision: offer.revision,
        ...rest,
        ...(reason === undefined ? {} : { reason }),
      },
    };
    return { label, done, send: () => transport.transact(request_id, action) };
  }
  if (offer.method === "service.cancel")
    return {
      label,
      done,
      send: () => transport.call("cancel", { request_id, command_id }),
    };
  const { units, responsible } = rest;
  const detail =
    offer.action === "accept_residual"
      ? { responsible, items: [{ key: offer.key, units }] }
      : { key: offer.key, units };
  const params = {
    request_id,
    revision,
    command_id,
    action: offer.action,
    reason,
    ...detail,
  };
  return { label, done, send: () => transport.call("resolve", params) };
}

export function answersOf(offer: Row, form: FormData): Answers {
  const found: Answers = {};
  for (const input of offer.inputs as Row[]) {
    const value = String(form.get(input.name) ?? "").trim();
    // A person says how many more; the server counts from the first.
    if (input.name === "limit")
      found[input.name] = input.min - 1 + Number(value);
    else if (input.type === "integer") found[input.name] = Number(value);
    else if (input.type === "time")
      found[input.name] = new Date(value).getTime();
    else found[input.name] = value;
  }
  return found;
}
