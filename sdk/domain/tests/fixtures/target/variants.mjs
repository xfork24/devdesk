// Targets that are wrong in one way each: the change to the template, and the check that has to
// find it. `run` passes further options to the tool.
const forgetful = [
  ["business/money.mjs", "key text not null unique", "key text not null"],
  ["business/goods.mjs", "key text primary key, subject", "key text, subject"],
  ["business/goods.mjs", "receipt text primary key, key text not null unique", "receipt text primary key, key text not null"],
];

export const VARIANTS = {
  forgets_keys_after_a_restart: {
    caught: "restart",
    edits: [
      ...forgetful,
      ["protocol/journal.mjs", "evidence text, body text, primary key(key,attempt)) strict;", "evidence text, body text, primary key(key,attempt)) strict;\ndelete from protocol_key; delete from protocol_attempt;"],
    ],
  },
  pays_every_delivery: {
    caught: "duplicate",
    edits: [
      ...forgetful,
      ["protocol/desk.mjs", "if (own?.evidence) return", 'if (own?.evidence && call.op === "query") return'],
      ["protocol/desk.mjs", "if (applied) return", 'if (applied && call.op === "query") return'],
      ["protocol/desk.mjs", "if (own) {", "if (own && !own.evidence) {"],
      ["protocol/journal.mjs", "insert into protocol_attempt", "insert or replace into protocol_attempt"],
    ],
  },
  pays_twice_and_signs_once: {
    caught: "books",
    edits: [
      ...forgetful,
      ["business/money.mjs", "      enter(db, call);\n    },\n  },\n  refund", "      enter(db, call);\n      enter(db, { ...call, receipt: `${call.receipt}-2` });\n    },\n  },\n  refund"],
    ],
  },
  signs_not_applied_without_closing: {
    caught: "query_first",
    edits: [
      ["protocol/desk.mjs", "    this.journal.receive(call, now);", '    if (call.op === "query") return { answer: { evidence: this.#negative(call, "not_applied"), body: null } };\n    this.journal.receive(call, now);'],
    ],
  },
  refunds_more_than_was_paid: {
    caught: "refund_limit",
    edits: [["business/money.mjs", "if (returned + call.units > paid.units)", "if (returned < 0)"]],
  },
  refunds_each_part_against_the_full_amount: {
    caught: "partial_refund",
    edits: [["business/money.mjs", "if (returned + call.units > paid.units)", "if (call.units > paid.units)"]],
  },
  accepts_an_unknown_credential: {
    caught: "credential",
    edits: [["protocol/server.mjs", "if (!credentials().some((known) => same(known, token)))", "if (!token)"]],
  },
  executes_an_expired_call: {
    caught: "expired",
    edits: [["protocol/desk.mjs", " || now >= call.expires_at", ""]],
  },
  calls_an_expired_call_refused: {
    caught: "expired",
    edits: [
      ["protocol/desk.mjs", 'this.journal.close(call, this.#negative(call, "not_applied")) };\n    const action', 'this.journal.close(call, this.#negative(call, call.op === "query" ? "not_applied" : "rejected")) };\n    const action'],
    ],
  },
  answers_other_content_with_the_old_receipt: {
    caught: "conflict",
    edits: [["protocol/journal.mjs", "if (known.frame !== frame", "if (false && known.frame !== frame"]],
  },
  confirms_a_lapsed_reservation: {
    caught: "lapse",
    edits: [["business/goods.mjs", " || hold.until_ms <= call.now", ""]],
  },
  renews_with_a_key_nobody_introduced: {
    caught: "renewal",
    edits: [["protocol/keys.mjs", "...(lineage.length ? { lineage } : {})", "..."+"{}"]],
  },
  forgets_but_claims_a_complete_history: {
    caught: "window",
    edits: [
      ["protocol/journal.mjs", "  receive(call, now) {", "  receive(call, now) {\n    this.db.prepare(\"delete from protocol_attempt where received_at < ?\").run(now - RETENTION);"],
      ["protocol/journal.mjs", "export class Conflict", "const RETENTION = 12_000;\nexport class Conflict"],
      ["protocol/journal.mjs", "    return this.db\n      .prepare(\"select * from protocol_attempt where key=? order by attempt\")\n      .all(key)", "    return this.db\n      .prepare(\"select * from protocol_attempt where key=? and received_at >= ? order by attempt\")\n      .all(key, Date.now() - RETENTION)"],
    ],
  },
  has_a_clock_one_minute_fast: {
    caught: "clock",
    edits: [["protocol/desk.mjs", "clock = Date.now", "clock = () => Date.now() + 60_000"]],
  },
  signs_with_an_unknown_key: {
    caught: "receipts",
    edits: [
      ["protocol/server.mjs", 'import { createHash, randomUUID, timingSafeEqual } from "node:crypto";', 'import { createHash, generateKeyPairSync, randomUUID, timingSafeEqual } from "node:crypto";'],
      ["protocol/server.mjs", "      signer(),\n", '      call.op === "query" ? generateKeyPairSync("ed25519").privateKey : signer(),\n'],
    ],
  },
  gives_up_on_the_bank_too_early: {
    caught: "query_during",
    remote: true,
    edits: [
      // Not in the books yet is taken for never, and nothing stops the request that is under way.
      ["business/remote.mjs", "    await api.close(call.number);\n", ""],
      ["protocol/desk.mjs", 'return busy ? { answer: this.#open(call) } : { ask: "find" };', 'return { ask: "find" };'],
      ["protocol/desk.mjs", "    if (this.#working.has(name)) return null;\n", ""],
    ],
  },
};
