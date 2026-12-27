// An isolated target with no access to DevDesk, PostgreSQL or the other targets.
// Test faults are controlled via a private file, never through the public wire.
import { DatabaseSync } from "node:sqlite";
import {
  generateKeyPairSync,
  createPrivateKey,
  createPublicKey,
  sign,
  randomUUID,
  createHash,
} from "node:crypto";
import { createServer } from "node:http";
import { readFileSync, writeFileSync, existsSync, unlinkSync } from "node:fs";
import { join } from "node:path";
const [dir, target, port, endpoint] = process.argv.slice(2);
const file = (name) => join(dir, name);
const read = (name) => JSON.parse(readFileSync(file(name)));
const save = (name, data) =>
  writeFileSync(file(name), JSON.stringify(data), { mode: 0o600 });
const secret = read("secret.json");
const pem = file("key.pem");
if (!existsSync(pem))
  writeFileSync(
    pem,
    generateKeyPairSync("ed25519").privateKey.export({
      format: "pem",
      type: "pkcs8",
    }),
    { mode: 0o600 },
  );
const pk = createPrivateKey(readFileSync(pem));
const public_key = createPublicKey(pk)
  .export({ format: "der", type: "spki" })
  .subarray(-32)
  .toString("base64");
function signed(v) {
  const bytes = Buffer.from(JSON.stringify(v));
  return {
    proof: bytes.toString("base64"),
    signature: sign(null, bytes, pk).toString("base64"),
  };
}
const db = new DatabaseSync(file("target.db"));
db.exec(`
pragma journal_mode=WAL;
pragma synchronous=FULL;
create table if not exists arrival(key text, attempt integer, action text, op text);
create table if not exists sealed(key text, attempt integer, digest text, evidence text, primary key(key,attempt));
create table if not exists fingerprints(key text primary key, fingerprint text);
create table if not exists account(key text primary key, currency text not null, fee integer check(fee>=0), manual_refunds integer check(manual_refunds>=0));
create table if not exists postings(key text primary key, receipt text unique, digest text, action text, subject text, units integer, original text, result text);
create table if not exists holds(key text primary key, subject text, revision integer, until_ms integer, state text);
create table if not exists orders(subject text primary key, revision integer, state text);
create table if not exists slots(item text primary key, qty integer check(qty>=0));
insert or ignore into slots values('A',10),('B',10);
`);
const get = (sql, ...args) => db.prepare(sql).get(...args);
const run = (sql, ...args) => db.prepare(sql).run(...args);
function apply(q, units) {
  const { action, subject, key, args, resource, original } = q;
  const now = Date.now();
  if (now >= q.expires_at) throw Error("expired");
  if (action === "reserve") {
    run(
      "update holds set state='expired',revision=revision+1 where state='held' and until_ms<=?",
      now,
    );
    if (get("select 1 from holds where state='held'") || resource.until <= now)
      throw Error("sold");
    run(
      "insert into holds values(?,?,1,?,'held')",
      key,
      subject,
      resource.until,
    );
  } else if (action === "renew" || action === "confirm") {
    const hold = get("select * from holds where key=?", resource.key);
    if (
      !hold ||
      hold.subject !== subject ||
      hold.state !== "held" ||
      hold.until_ms <= now ||
      hold.revision !== resource.revision
    )
      throw Error("expired");
    if (action === "renew" && resource.until <= hold.until_ms)
      throw Error("invalid renewal");
    run(
      "update holds set state=?,revision=revision+1,until_ms=? where key=?",
      action === "renew" ? "held" : "confirmed",
      resource.until,
      hold.key,
    );
  } else if (action === "release" || action === "return") {
    const hold = get("select * from holds where key=?", resource.key);
    if (
      !hold ||
      hold.subject !== subject ||
      (hold.state === "confirmed" && action !== "return")
    )
      throw Error("wrong hold");
    if (hold.state === "held" || hold.state === "confirmed")
      run(
        "update holds set state='released',revision=revision+1 where key=?",
        hold.key,
      );
  } else if (action === "charge") {
    run("insert into account values(?,?,0,0)", key, args.currency);
  } else if (action === "refund") {
    const p = get(
      "select * from postings where receipt=? and action='charge'",
      original,
    );
    const refunded = get(
      "select coalesce(sum(units),0) n from postings where original=? and action='refund'",
      original,
    ).n;
    const funds = p && get("select * from account where key=?", p.key);
    if (
      !p ||
      !funds ||
      funds.currency !== args.currency ||
      p.subject !== subject ||
      refunded + units + funds.fee + funds.manual_refunds > p.units
    )
      throw Error("excess");
  } else if (action === "record") {
    run("insert into orders values(?,1,'active')", subject);
  } else if (action === "void") {
    if (
      !run(
        "update orders set revision=revision+1,state='void' where subject=? and state='active'",
        subject,
      ).changes
    )
      throw Error("missing");
  } else if (action === "adjust" || action === "restore") {
    const set = args.payload.changes;
    if (!Array.isArray(set) || !set.length) throw Error("empty batch");
    for (const item of set) {
      if (
        !Number.isSafeInteger(item.delta) ||
        !run(
          "update slots set qty=qty+? where item=?",
          action === "restore" ? -item.delta : item.delta,
          item.item,
        ).changes
      )
        throw Error("invalid change");
    }
  } else if (action !== "charge" && action !== "ship")
    throw Error("unsupported");
}
function execute(q, fault) {
  const { key, attempt, digest, action, subject, original } = q;
  run("insert into arrival values(?,?,?,?)", key, attempt, action, q.op);
  db.exec("begin immediate");
  try {
    if (q.op === "execute") {
      const fp = createHash("sha256")
        .update(
          JSON.stringify([
            q.target,
            q.digest,
            q.action,
            q.subject,
            q.original,
            q.resource,
            q.args,
          ]),
        )
        .digest("hex");
      run("insert or ignore into fingerprints values(?,?)", key, fp);
      if (
        get("select fingerprint from fingerprints where key=?", key)
          .fingerprint !== fp
      )
        throw Error("idempotency_conflict");
    }
    const prior = get(
      "select * from sealed where key=? and attempt=?",
      key,
      attempt,
    );
    const posted = get("select * from postings where key=?", key);
    if (
      (prior && prior.digest !== digest) ||
      (posted && posted.digest !== digest)
    )
      throw Error("idempotency_conflict");
    if (prior) {
      const v = JSON.parse(prior.evidence);
      db.exec("commit");
      return v;
    }
    const units = Math.min(
      fault?.partial || q.args?.units || 0,
      q.args?.units || 0,
    );
    let v = {
      attempt,
      digest,
      verdict: "not_applied",
      closed: true,
      receipt: randomUUID(),
      units: 0,
    };
    if (posted) throw Error("already settled");
    if (q.op === "query" && !fault?.no_close) {
      // Sealing a negative and checking truth share one write lock: a delayed
      // execute for this attempt can never cross this tombstone.
    } else if (fault?.processing || (q.op === "query" && fault?.no_close)) {
      db.exec("commit");
      return {
        ...v,
        closed: false,
        verdict: fault.processing ? "processing" : "unknown",
      };
    } else if (q.op === "execute" && !fault?.negative) {
      db.exec("savepoint business");
      try {
        if (fault?.reject) throw Error("declined");
        if (
          !units ||
          q.args.key !== key ||
          q.args.digest !== digest ||
          q.args.target !== target
        )
          throw Error("misbound");
        apply(q, units);
        const result = JSON.stringify({
          action,
          subject,
          receipt: v.receipt,
          units,
        });
        run(
          "insert into postings values(?,?,?,?,?,?,?,?)",
          key,
          v.receipt,
          digest,
          action,
          subject,
          units,
          original || null,
          result,
        );
        v = {
          ...v,
          verdict: "applied",
          units,
          result_digest: createHash("sha256").update(result).digest("hex"),
        };
      } catch {
        db.exec("rollback to business");
        v.verdict = "rejected";
      }
      db.exec("release business");
    }
    run(
      "insert into sealed values(?,?,?,?)",
      key,
      attempt,
      digest,
      JSON.stringify(v),
    );
    db.exec("commit");
    return v;
  } catch (error) {
    db.exec("rollback");
    throw error;
  }
}
const server = createServer(async (req, res) => {
  if (
    req.headers.authorization !== "Bearer " + secret ||
    req.method !== "POST" ||
    req.url !== "/v2"
  )
    return res.writeHead(403).end();
  try {
    let body = "";
    for await (const chunk of req) body += chunk;
    const q = JSON.parse(body);
    if (
      q.version !== 2 ||
      q.target !== target ||
      !["execute", "query"].includes(q.op)
    )
      throw Error("bad protocol");
    const path = file(q.action + ".fault");
    const fault = existsSync(path) ? read(q.action + ".fault") : {};
    if (fault.once) unlinkSync(path);
    if (fault.delay)
      await new Promise((resolve) => setTimeout(resolve, fault.delay));
    const evidence = execute(q, fault);
    if (fault.lose) return req.socket.destroy();
    const result = get("select result from postings where key=?", q.key);
    if (fault.unsealed) evidence.closed = false;
    if (fault.conflict) evidence.receipt = fault.conflict;
    const reply = signed({
      version: 2,
      target,
      key: q.key,
      request: q.request,
      evidence,
      message_id: randomUUID(),
      body: fault.withhold_body ? undefined : result?.result,
    });
    save(q.key + ".json", reply);
    if (fault.missing) delete reply.proof;
    res
      .writeHead(200, { "content-type": "application/json" })
      .end(JSON.stringify(reply));
  } catch {
    res.writeHead(409).end();
  }
});
server.listen(+port, "127.0.0.1", () => {
  const scope = "orders",
    merchant = "acme",
    account = "main",
    recipient = "settlement",
    binding = "device." + target;
  const cert = {
    target,
    scope,
    merchant,
    account,
    recipient,
    binding,
    url: endpoint,
    version: 2,
    generation: 1,
    valid_until: Date.now() + 86400000,
    capabilities: {
      close_attempt: true,
      strong_lookup: true,
      idempotent: true,
      atomic: true,
      reservation: true,
      compensate: true,
      partial: true,
      result_lookup: true,
      conflict: "reject",
      retention_ms: 7200000,
      reversible_ms: 3600000,
    },
  };
  const route = {
    target,
    scope,
    merchant,
    account,
    recipient,
    binding,
    url: endpoint,
    generation: 1,
    public_key,
  };
  for (const cap of ["strong_lookup", "idempotent", "compensate"]) {
    save(cap + ".json", {
      ...route,
      ...signed({
        ...cert,
        capabilities: { ...cert.capabilities, [cap]: false },
      }),
    });
  }
  save("binding.json", { ...route, ...signed(cert) });
});
