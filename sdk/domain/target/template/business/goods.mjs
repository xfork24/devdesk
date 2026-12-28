// Sample: a warehouse with reservations. A reservation lapses by the clock of this machine.
import { Refused } from "../protocol/desk.mjs";

const IN_STOCK = 1_000;

export const prepare = (db) =>
  db.exec(`
    create table if not exists hold(
      key text primary key, subject text not null, units integer not null, revision integer not null,
      until_ms integer not null, state text not null) strict;
    create table if not exists movement(
      receipt text primary key, key text not null unique, action text not null, units integer not null,
      original text) strict;`);

const note = (db, call) =>
  db
    .prepare("insert into movement values(?,?,?,?,?)")
    .run(call.receipt, call.key, call.action, call.units, call.original);

const held = (db, call) => {
  const hold = db.prepare("select * from hold where key=?").get(call.resource?.key ?? "");
  if (!hold || hold.subject !== call.subject) throw new Refused("没有这项预留");
  return hold;
};

/** The reservation is still the one the caller has seen, and still running. */
const running = (db, call) => {
  const hold = held(db, call);
  if (hold.state !== "held" || hold.until_ms <= call.now) throw new Refused("预留已失效");
  if (hold.revision !== call.resource.revision) throw new Refused("预留已被修改");
  return hold;
};

const change = (db, call, state, until = null) => {
  db.prepare("update hold set state=?,until_ms=coalesce(?,until_ms),revision=revision+1 where key=?").run(
    state,
    until,
    call.resource.key,
  );
  note(db, call);
};

export const actions = {
  reserve: {
    apply(db, call) {
      const { taken } = db
        .prepare("select coalesce(sum(units),0) taken from hold where state='confirmed' or (state='held' and until_ms>?)")
        .get(call.now);
      if (taken + call.units > IN_STOCK) throw new Refused("库存不足");
      if (call.resource.until <= call.now) throw new Refused("预留期限已过");
      db.prepare("insert into hold values(?,?,?,1,?,'held')").run(call.key, call.subject, call.units, call.resource.until);
      note(db, call);
    },
  },
  renew: {
    apply(db, call) {
      if (call.resource.until <= running(db, call).until_ms) throw new Refused("续期没有延长预留");
      change(db, call, "held", call.resource.until);
    },
  },
  confirm: {
    apply(db, call) {
      running(db, call);
      change(db, call, "confirmed");
    },
  },
  release: {
    // One that has lapsed or was given back before is released again: a renewal and the
    // reservation itself are undone one by one, and the caller has to hear that nothing is held.
    apply(db, call) {
      if (held(db, call).state === "confirmed") throw new Refused("预留已确认");
      change(db, call, "released");
    },
  },
  return: {
    apply(db, call) {
      if (held(db, call).state !== "confirmed") throw new Refused("预留没有确认");
      change(db, call, "released");
    },
  },
};

export const ledger = (db) => db.prepare("select key,action,receipt,units,original from movement").all();
