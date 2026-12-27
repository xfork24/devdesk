// YOUR PART. Which actions the target offers and who carries them out.
//
// The samples keep their books in the SQLite file of the target, so that `target.mjs` runs as it
// is. For a system behind an API start from remote.mjs. The README of the target explains
// both ways and what your system has to guarantee.
import * as goods from "./goods.mjs";
import * as money from "./money.mjs";
import * as records from "./records.mjs";

const parts = [money, goods, records];

/** Action -> `{apply}` or `{send, find}`. An action that is missing here is refused. */
export const actions = Object.assign({}, ...parts.map((part) => part.actions));

/** Runs at every start: tables, connections. */
export const prepare = (db) => parts.forEach((part) => part.prepare(db));

/** Every entry that took effect, read from the books themselves and not from the protocol's
 *  memory: `{key, action, receipt, units, original}`. The conformance tool counts them. */
export const ledger = (db) => parts.flatMap((part) => part.ledger(db));
