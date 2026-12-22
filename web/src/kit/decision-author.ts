import type { Row } from "../sdk/rpc-types";

/** Who took a decision. A manager deciding under a silent grant is never shown
 * as a person's signature. Accepts a decision's `decided_by` or the actor of a
 * stored confirmation. */
export function decisionAuthor(by?: Row) {
  const actor = by?.actor ?? by;
  if (!actor?.kind) return undefined;
  if (actor.kind !== "delegate")
    return { delegate: false, label: "人工决定", detail: actor.subject ?? "" };
  const person = actor.on_behalf_of?.subject_id ?? actor.on_behalf_of;
  return {
    delegate: true,
    label: "主管受托决定",
    detail: typeof person === "string" ? "授权人 " + person : "",
  };
}
