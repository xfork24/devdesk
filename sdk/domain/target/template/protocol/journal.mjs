// The durable memory of the target: which content belongs to a key, and how each attempt ended.
// It lives in the same SQLite file as the sample business, so both commit together.
// Another database works as well: keep the primary keys and the exclusive transaction.
import { DatabaseSync } from "node:sqlite";
import { sha256 } from "./statement.mjs";

const TABLES = `
pragma journal_mode=WAL;
pragma synchronous=FULL;
pragma busy_timeout=5000;
create table if not exists protocol_key(
  key text primary key, frame text not null, arguments text) strict;
create table if not exists protocol_attempt(
  key text not null, attempt integer not null, call text not null, received_at integer not null,
  evidence text, body text, primary key(key,attempt)) strict;
`;

export class Conflict extends Error {}

// The order of the fields in a call is not part of its content.
const canonical = (value) =>
  Array.isArray(value)
    ? value.map(canonical)
    : value && typeof value === "object"
      ? Object.fromEntries(Object.keys(value).sort().map((name) => [name, canonical(value[name])]))
      : value;
const fingerprint = (value) => sha256(JSON.stringify(canonical(value)));

export class Journal {
  constructor(file) {
    this.db = new DatabaseSync(file);
    this.db.exec(TABLES);
  }

  /** `work` runs alone and completely, or leaves nothing behind. It must not be asynchronous. */
  transaction(work) {
    this.db.exec("begin immediate");
    try {
      const result = work(this.db);
      this.db.exec("commit");
      return result;
    } catch (error) {
      this.db.exec("rollback");
      throw error;
    }
  }

  /** Undoes what `work` wrote if it throws, and nothing else of the transaction. */
  attempt(work) {
    this.db.exec("savepoint business");
    try {
      return work(this.db);
    } catch (error) {
      this.db.exec("rollback to business");
      throw error;
    } finally {
      this.db.exec("release business");
    }
  }

  /** One key has one content for ever. */
  claim(call) {
    const frame = fingerprint([call.target, call.digest, call.action, call.subject, call.original, call.resource]);
    const content = call.args && fingerprint(call.args);
    this.db.prepare("insert or ignore into protocol_key values(?,?,?)").run(call.key, frame, content);
    const known = this.db.prepare("select * from protocol_key where key=?").get(call.key);
    if (known.frame !== frame || (content && known.arguments && known.arguments !== content))
      throw new Conflict("同一业务键出现了不同内容");
    if (content && !known.arguments)
      this.db.prepare("update protocol_key set arguments=? where key=?").run(content, call.key);
  }

  attempts(key) {
    return this.db
      .prepare("select * from protocol_attempt where key=? order by attempt")
      .all(key)
      .map((row) => ({
        ...row,
        call: JSON.parse(row.call),
        evidence: row.evidence && JSON.parse(row.evidence),
      }));
  }

  /** Remembers a call before anything is done about it. */
  receive(call, now) {
    this.db
      .prepare("insert into protocol_attempt(key,attempt,call,received_at) values(?,?,?,?)")
      .run(call.key, call.attempt, JSON.stringify(call), now);
  }

  /** The end of an attempt. The first one stays, unless the business turns out to have taken
   *  effect after all: the truth goes out, and the platform hands the contradiction to a person. */
  close(call, evidence, body = null) {
    const own = () => this.attempts(call.key).find((row) => row.attempt === call.attempt);
    const earlier = own().evidence;
    if (!earlier || (evidence.verdict === "applied" && earlier.verdict !== "applied"))
      this.db
        .prepare("update protocol_attempt set evidence=?,body=? where key=? and attempt=?")
        .run(JSON.stringify(evidence), body, call.key, call.attempt);
    const kept = own();
    return { evidence: kept.evidence, body: kept.body, contradicts: earlier && earlier.verdict !== kept.evidence.verdict };
  }
}
