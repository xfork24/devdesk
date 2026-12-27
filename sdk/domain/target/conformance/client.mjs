// Calls the target the way the Adapter does: one POST, one signed answer, nothing repeated.
// Every signed answer is compared with all earlier ones, because a receipt is a promise.
import { request } from "node:https";
import { believed, read, sha256 } from "../template/protocol/statement.mjs";

// The defaults of the Adapter for a target that declares nothing (cluster/saga/wire.rs, lane.rs).
const PROBE = { after_ms: 5_500, pauses_ms: [500, 1_000, 2_000, 5_000, 10_000, 30_000], idle_ms: 60_000 };
const TRAFFIC = { concurrency: 4, interval_ms: 0 };
// The Adapter reads no longer answer than this.
const LONGEST_ANSWER = 200_000;

export const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** What the target has signed so far, and where it contradicts itself. */
class Record {
  #messages = new Map();
  #entries = new Map();
  #ends = new Map();
  problems = [];

  add({ message_id, key, evidence }) {
    const complain = (text) => this.problems.push(`${text}（业务键 ${key}，第 ${evidence.attempt} 次尝试）`);
    const facts = JSON.stringify([key, evidence]);
    if ((this.#messages.get(message_id) ?? facts) !== facts) complain(`消息编号 ${message_id} 用于不同的回执`);
    this.#messages.set(message_id, facts);
    if (!evidence.closed && evidence.verdict !== "applied") return;
    const { verdict, receipt, units } = evidence;
    if (verdict === "applied") {
      if ((this.#entries.get(receipt) ?? key) !== key) complain(`流水号 ${receipt} 同时属于另一个业务键`);
      this.#entries.set(receipt, key);
    }
    const end = verdict === "applied" ? `生效，流水 ${receipt}，数量 ${units}` : verdict;
    const place = verdict === "applied" ? key : `${key}#${evidence.attempt}`;
    const earlier = this.#ends.get(place);
    if (earlier && earlier !== end) complain(`先签署「${earlier}」，后签署「${end}」`);
    this.#ends.set(place, end);
  }
}

export class Client {
  #open = 0;
  #next = 0;
  #attempts = new Map();
  record = new Record();
  trace = [];

  constructor({ credential, ca, check }) {
    Object.assign(this, { credential, ca, check });
  }

  /** From now on the target is the one `route` describes. */
  adopt(route, certificate) {
    this.route = route;
    this.keys = believed(route);
    this.probe = certificate.capabilities.probe ?? PROBE;
    this.traffic = { ...TRAFFIC, ...certificate.capabilities.traffic };
    this.patience = Math.max(this.probe.after_ms, 5_000);
  }

  async #lane() {
    while (this.#open >= this.traffic.concurrency || Date.now() < this.#next) await pause(5);
    this.#open += 1;
    this.#next = Date.now() + this.traffic.interval_ms;
  }

  /** `{status, text}`, or `{lost}` when no answer came. `lose`: hang up once the call is out. */
  async #post(body, { lose = false, credential = this.credential, method = "POST" }) {
    await this.#lane();
    const headers = { "content-type": "application/json", ...(credential ? { authorization: `Bearer ${credential}` } : {}) };
    try {
      return await new Promise((resolve) => {
        const out = request(this.route.url, { method, ca: this.ca, headers, agent: false, timeout: this.patience }, (reply) => {
          const chunks = [];
          reply.on("data", (chunk) => chunks.push(chunk));
          reply.on("end", () => resolve({ status: reply.statusCode, text: Buffer.concat(chunks).toString() }));
          reply.on("error", (error) => resolve({ lost: error.message }));
        });
        out.on("timeout", () => out.destroy(new Error(`${this.patience} 毫秒内没有应答`)));
        out.on("error", (error) => resolve({ lost: error.message }));
        out.end(typeof body === "string" ? body : JSON.stringify(body), () => {
          // The bytes are with the target. Whatever it does now, nobody hears of it.
          if (lose) setTimeout(() => out.destroy(new Error("连接已由检查工具断开")), 20);
        });
      });
    } finally {
      this.#open -= 1;
    }
  }

  /** Why a signed answer is worth nothing, or the answer itself. */
  #judge(call, { text }) {
    let envelope;
    try {
      envelope = JSON.parse(text);
    } catch {
      return { invalid: "应答不是 JSON" };
    }
    const shape = this.check("SignedStatement", envelope);
    if (shape.length) return { invalid: `应答不是签名凭证：${shape.join("；")}` };
    if (text.length > LONGEST_ANSWER) return { invalid: `应答超过 ${LONGEST_ANSWER} 字节` };
    let statement;
    try {
      statement = read(envelope, this.keys, this.route.target);
    } catch (error) {
      return { invalid: error.message };
    }
    const problems = this.check("Receipt", statement);
    const { evidence, body } = statement;
    if (!problems.length) {
      if (statement.key !== call.key || statement.request !== call.request) problems.push("回执属于另一笔调用");
      if (evidence.digest !== call.digest) problems.push("回执的 digest 与调用不同");
      if (evidence.attempt > this.#attempts.get(call.key)) problems.push("回执的尝试次数从未发出过");
      if (evidence.verdict !== "applied" && evidence.attempt !== call.attempt) problems.push("否定回执属于另一次尝试");
      if (call.args && evidence.units > call.args.units) problems.push("生效数量大于请求数量");
      if (Buffer.byteLength(evidence.receipt) > 256) problems.push("流水号超过 256 字节");
      if (body !== undefined && evidence.verdict === "applied" && sha256(body) !== evidence.result_digest)
        problems.push("正文与 result_digest 不符");
    }
    if (problems.length) return { invalid: `签名回执无效：${problems.join("；")}` };
    this.record.add(statement);
    return { evidence, body, envelope };
  }

  /** One of `{evidence, body, envelope}`, `{refused}` (a status), `{lost}` and `{invalid}`. */
  async send(call, options = {}) {
    this.#attempts.set(call.key, Math.max(call.attempt, this.#attempts.get(call.key) ?? 0));
    const reply = await this.#post(call, options);
    const answer = reply.lost
      ? reply
      : reply.status !== 200
        ? { refused: reply.status }
        : this.#judge(call, reply);
    const { evidence } = answer;
    this.trace.push({
      op: call.op ?? "?", action: call.action, key: call.key, attempt: call.attempt,
      answer: evidence ? `${evidence.verdict} ${evidence.receipt} ${evidence.units ?? 0}` : JSON.stringify(answer),
    });
    if (answer.invalid) this.record.problems.push(`${answer.invalid}（业务键 ${call.key}）`);
    return answer;
  }
}
