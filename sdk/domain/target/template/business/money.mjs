// Sample: an account that is charged and refunded. Each function runs inside the transaction
// that stores the receipt: both are committed, or neither.
import { Refused } from "../protocol/desk.mjs";

// A rule of the sample business, so that there is something to refuse.
const LARGEST_CHARGE = 1_000_000;

export const prepare = (db) =>
  db.exec(`create table if not exists money(
    receipt text primary key, key text not null unique, action text not null, subject text not null,
    units integer not null check(units>0), currency text not null, original text references money) strict`);

const enter = (db, call) =>
  db
    .prepare("insert into money values(?,?,?,?,?,?,?)")
    .run(call.receipt, call.key, call.action, call.subject, call.units, call.currency, call.original);

export const actions = {
  charge: {
    apply(db, call) {
      if (call.units > LARGEST_CHARGE) throw new Refused("超过单笔限额");
      enter(db, call);
    },
  },
  refund: {
    // The original entry is read and the refund written under one lock. That is what keeps two
    // refunds at the same moment from returning more than was paid.
    apply(db, call) {
      const paid = db.prepare("select * from money where receipt=? and action='charge'").get(call.original);
      if (!paid || paid.subject !== call.subject) throw new Refused("没有这笔原流水");
      if (paid.currency !== call.currency) throw new Refused("币种与原流水不同");
      const { returned } = db
        .prepare("select coalesce(sum(units),0) returned from money where original=?")
        .get(call.original);
      if (returned + call.units > paid.units) throw new Refused("超过原流水的可退余额");
      enter(db, call);
    },
  },
};

export const ledger = (db) => db.prepare("select key,action,receipt,units,original from money").all();
