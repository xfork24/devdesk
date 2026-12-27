// Sample: vouchers that can be voided, and a group of stock changes that is applied as a whole.
import { Refused } from "../protocol/desk.mjs";

export const prepare = (db) => {
  db.exec(`
    create table if not exists voucher(
      receipt text primary key, key text not null unique, action text not null, subject text not null,
      units integer not null, original text unique) strict;
    create table if not exists shelf(item text primary key, qty integer not null check(qty>=0)) strict;
    insert or ignore into shelf values('A',100),('B',100);`);
};

const note = (db, call) =>
  db
    .prepare("insert into voucher values(?,?,?,?,?,?)")
    .run(call.receipt, call.key, call.action, call.subject, call.units, call.original);

const reverses = (db, call, action) => {
  const entry = db.prepare("select * from voucher where receipt=? and action=?").get(call.original, action);
  if (!entry || entry.subject !== call.subject) throw new Refused("没有这笔原单据");
  if (db.prepare("select 1 from voucher where original=?").get(call.original)) throw new Refused("原单据已撤销");
};

/** All lines or none: an error undoes the lines before it together with everything else. */
const move = (db, changes, sign) => {
  if (!Array.isArray(changes) || !changes.length) throw new Refused("没有调整明细");
  for (const { item, delta } of changes) {
    const row = Number.isSafeInteger(delta) && db.prepare("select qty from shelf where item=?").get(item);
    if (!row || row.qty + sign * delta < 0) throw new Refused(`无法调整 ${item}`);
    db.prepare("update shelf set qty=qty+? where item=?").run(sign * delta, item);
  }
};

export const actions = {
  record: { apply: note },
  void: {
    apply(db, call) {
      reverses(db, call, "record");
      note(db, call);
    },
  },
  adjust: {
    apply(db, call) {
      move(db, call.payload.changes, 1);
      note(db, call);
    },
  },
  restore: {
    apply(db, call) {
      reverses(db, call, "adjust");
      move(db, call.payload.changes, -1);
      note(db, call);
    },
  },
};

export const ledger = (db) => db.prepare("select key,action,receipt,units,original from voucher").all();
