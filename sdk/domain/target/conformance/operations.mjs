// Builds the operations of a run from the samples of the target, and follows one to its end.
import { randomUUID } from "node:crypto";
import { sha256 } from "../template/protocol/statement.mjs";
import { pause } from "./client.mjs";

/** A requirement is not met. `message` says what happened. */
export class Failure extends Error {}

export const demand = (condition, message) => {
  if (!condition) throw new Failure(message);
};

// A refusal has to come within the attempts a contract declares by default.
const REFUSED_BY = 3;

const VERDICTS = {
  applied: "已生效", not_applied: "未生效", rejected: "拒绝", processing: "处理中", unknown: "未知",
};
export const told = (answer) =>
  answer.evidence
    ? `「${VERDICTS[answer.evidence.verdict]}」${answer.evidence.verdict === "applied" ? `（流水 ${answer.evidence.receipt}，数量 ${answer.evidence.units}）` : ""}`
    : answer.refused
      ? `HTTP ${answer.refused}`
      : (answer.lost ?? answer.invalid);

export const conclusive = (answer) =>
  answer.evidence !== undefined && (answer.evidence.closed || answer.evidence.verdict === "applied");
export const applied = (answer) => answer.evidence?.verdict === "applied";

const fill = (value, facts) => {
  if (Array.isArray(value)) return value.map((item) => fill(item, facts));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([name, item]) => [name, fill(item, facts)]));
  const [, name] = /^\{(subject|units)\}$/.exec(value) ?? [];
  return name ? facts[name] : value;
};

/** One business operation. Its key stays, its attempts count up. */
class Operation {
  constructor(facts) {
    Object.assign(this, { request: randomUUID(), attempt: 1 }, facts);
  }
  call(op, changes = {}) {
    const { target, action, request, attempt, key, digest, subject, original, resource, expires_at } = this;
    return { version: 2, op, target, action, request, attempt, key, digest, args: op === "execute" ? this.args : null, subject, original, resource, expires_at, ...changes };
  }
}

export class Workshop {
  #count = 0;
  made = [];

  constructor({ client, samples, lifetime }) {
    Object.assign(this, { client, samples, lifetime, run: randomUUID().slice(0, 8) });
  }

  has = (...actions) => actions.every((action) => this.samples.actions[action]);

  /** `facts` replaces what the sample says: subject, units, original, resource, expires_at. */
  operation(action, facts = {}, sample = this.samples.actions[action]) {
    const subject = facts.subject ?? `conformance-${this.run}-${++this.#count}`;
    const units = facts.units ?? sample.units ?? 1;
    const target = this.client.route.target;
    const key = sha256(randomUUID());
    const expires_at = facts.expires_at ?? Date.now() + this.lifetime;
    const resource = facts.resource ?? (action === "reserve" ? { key, revision: 1, until: expires_at, state: "held" } : null);
    const payload = fill(sample.payload, { subject, units });
    const content = { key, target, payload, units, currency: facts.currency ?? this.samples.currency, reverse: facts.reverse ?? null };
    const digest = sha256(JSON.stringify([content, subject, facts.original, resource]));
    const made = new Operation({
      target, action, key, digest, subject, original: facts.original ?? null, resource, expires_at,
      args: { ...content, digest },
    });
    this.made.push(made);
    return made;
  }

  /** The operation that takes back `units` of `entry`, which the target answered with `answer`. */
  inverse(action, entry, answer, facts = {}) {
    return this.operation(action, {
      subject: entry.subject, original: answer.evidence.receipt, reverse: entry.key, units: answer.evidence.units, ...facts,
    });
  }

  /** The same business once more, after the attempt before it is proven closed. */
  again(operation, changes = {}) {
    const next = new Operation({ ...operation, attempt: operation.attempt + 1, ...changes });
    this.made[this.made.indexOf(operation)] = next;
    return next;
  }

  send = (operation, options) => this.client.send(operation.call("execute"), options);
  ask = (operation) => this.client.send(operation.call("query"));

  /** Asks on the schedule of the target until the outcome is proven. */
  async settle(operation) {
    const { pauses_ms, idle_ms } = this.client.probe;
    let answer;
    for (const wait of [0, ...pauses_ms, idle_ms, idle_ms]) {
      await pause(wait);
      answer = await this.ask(operation);
      if (conclusive(answer)) return answer;
      demand(!answer.invalid, answer.invalid);
    }
    throw new Failure(`按声明的查单节奏问完仍没有结论，最后得到 ${told(answer)}`);
  }

  async conclude(operation) {
    const answer = await this.send(operation);
    return conclusive(answer) ? answer : this.settle(operation);
  }

  /** The operation takes effect, or the check cannot go on. */
  async succeed(operation) {
    const answer = await this.conclude(operation);
    demand(applied(answer), `正常的 ${operation.action} 没有生效，得到 ${told(answer)}`);
    return answer;
  }

  /** The business does not do it, and says so for good. The target may lose the answer of its own
   *  business and close the attempt, but it has to come to a refusal like the platform expects. */
  async denied(operation, why) {
    for (let current = operation, n = 1; ; current = this.again(current), n += 1) {
      const answer = await this.conclude(current);
      demand(!applied(answer), `${why}，目标却签署了 ${told(answer)}`);
      if (answer.evidence.verdict === "rejected") return { operation: current, answer };
      demand(n < REFUSED_BY, `${why}，目标连续 ${n} 次答 ${told(answer)}，平台会不断重试，应答 rejected`);
    }
  }
}

export const sameEntry = (answer, first, when) => {
  demand(applied(answer), `${when}得到 ${told(answer)}，原流水是 ${first.evidence.receipt}`);
  demand(
    answer.evidence.receipt === first.evidence.receipt && answer.evidence.units === first.evidence.units,
    `${when}得到另一笔流水 ${answer.evidence.receipt}，原流水是 ${first.evidence.receipt}`,
  );
};
