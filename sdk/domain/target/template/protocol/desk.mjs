// Decides what a call means before the business sees it. One attempt ends once, and its end is
// stored before it is signed. Two kinds of business are supported, see README.md:
//   apply(db, call)          writes to this database, in the transaction that stores the end
//   send(call), find(call)   talk to another system; the call is stored first, asked about later
import { randomUUID } from "node:crypto";
import { Conflict, Journal } from "./journal.mjs";
import { sha256 } from "./statement.mjs";

/** The business says no, for good. Every other error leaves the outcome open. */
export class Refused extends Error {}

export class Desk {
  #working = new Set();

  /** `patience`: how long a caller waits for an answer, in milliseconds. */
  constructor({ file, actions, historyComplete, patience, clock = Date.now, log = console.error }) {
    this.journal = new Journal(file);
    Object.assign(this, { actions, historyComplete, patience, clock, log });
  }

  /** `{evidence, body}` for one valid call. */
  async handle(call) {
    const { answer, ask } = this.journal.transaction((db) => this.#decide(db, call));
    if (answer) return answer;
    const work = this.#carry(call, ask);
    const late = new Promise((resolve) => setTimeout(resolve, this.patience, null).unref());
    return (await Promise.race([work, late])) ?? this.#open(call);
  }

  #decide(db, call) {
    this.journal.claim(call);
    const known = this.journal.attempts(call.key);
    const own = known.find((row) => row.attempt === call.attempt);
    if (own?.evidence) return { answer: own };
    const applied = known.find((row) => row.evidence?.verdict === "applied");
    if (applied) return { answer: applied };
    if (own) {
      const busy = this.#working.has(`${call.key}/${call.attempt}`);
      return busy ? { answer: this.#open(call) } : { ask: "find" };
    }
    if (known.some((row) => !row.evidence)) throw new Conflict("前一次尝试还没有结论");
    const now = this.clock();
    this.journal.receive(call, now);
    const superseded = known.some((row) => row.attempt > call.attempt);
    // Asked about before it arrived, overtaken or too late: closed for ever, without effect.
    if (call.op === "query" || superseded || now >= call.expires_at)
      return { answer: this.journal.close(call, this.#negative(call, "not_applied")) };
    const action = this.actions[call.action];
    if (!action) return { answer: this.journal.close(call, this.#negative(call, "rejected")) };
    if (action.send) return { ask: "send" };
    return { answer: this.#apply(db, call, action, now) };
  }

  #apply(db, call, action, now) {
    try {
      const facts = this.#facts(call, now);
      return this.#applied(call, this.journal.attempt(() => action.apply(db, facts)) ?? {}, facts);
    } catch (error) {
      return this.#refused(call, error);
    }
  }

  /** `send` for a new call, `find` for one whose answer was lost with the process or the line. */
  async #carry(stored, ask) {
    const row = this.journal.attempts(stored.key).find((r) => r.attempt === stored.attempt);
    const name = `${stored.key}/${stored.attempt}`;
    if (this.#working.has(name)) return null;
    this.#working.add(name);
    try {
      const facts = this.#facts(row.call, this.clock());
      const outcome = await this.actions[row.call.action][ask](facts);
      if (outcome === undefined) return null;
      return this.journal.transaction(() =>
        outcome === null
          ? this.journal.close(row.call, this.#negative(row.call, "not_applied"))
          : this.#applied(row.call, outcome, facts),
      );
    } catch (error) {
      if (error instanceof Refused) return this.journal.transaction(() => this.#refused(row.call, error));
      this.log(`${row.call.action} ${stored.key}: ${error.message}`);
      return null;
    } finally {
      this.#working.delete(name);
    }
  }

  /** What the business gets to see. `number` is new for every attempt, `key` is not. */
  #facts(call, now) {
    const { payload, units, currency, reverse } = call.args;
    const { key, attempt, action, subject, original, resource, expires_at } = call;
    const number = `${key}-${attempt}`;
    return { key, number, action, subject, original, resource, reverse, payload, units, currency, now, expires_at, receipt: randomUUID() };
  }

  #applied(call, outcome, facts) {
    const { receipt = facts.receipt, units = facts.units } = outcome;
    if (!Number.isSafeInteger(units) || units < 1 || units > facts.units)
      throw new Error(`业务返回了无效的数量 ${units}`);
    const body = JSON.stringify(outcome.result ?? { action: call.action, subject: call.subject, receipt, units });
    const evidence = { digest: call.digest, attempt: call.attempt, verdict: "applied", receipt, units, closed: true, result_digest: sha256(body) };
    const end = this.journal.close(call, evidence, body);
    if (end.contradicts) this.log(`需要人工核对：${call.action} ${call.key} 已签署未生效，业务却生效了，流水 ${receipt}`);
    return end;
  }

  #refused(call, error) {
    if (!(error instanceof Refused)) throw error;
    this.log(`${call.action} ${call.key}: 拒绝，${error.message}`);
    return this.journal.close(call, this.#negative(call, "rejected"));
  }

  #negative({ digest, attempt }, verdict) {
    const evidence = { digest, attempt, verdict, receipt: randomUUID(), units: 0, closed: true };
    return this.historyComplete ? { ...evidence, history_complete: true } : evidence;
  }

  #open({ digest, attempt }) {
    return { evidence: { digest, attempt, verdict: "processing", receipt: randomUUID(), units: 0, closed: false }, body: null };
  }
}
