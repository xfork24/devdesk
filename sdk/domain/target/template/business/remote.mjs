// Sample: the money is in another system behind an API, for example the bank itself. The call is
// stored before `send` runs. When its answer is lost, `find` asks that system what happened.
//
// `api` is what you write around your provider. Every function gets the number of the attempt,
// which your provider must accept as the caller's own order number and must never use twice:
//   pay({number, units, currency, ...})             -> {status, receipt, units}
//   refund({number, original, units, currency, ...}) -> {status, receipt, units}
//   lookup(number)  -> the same, from the primary books, or null if the number is unknown
//   close(number)   -> after it returns, a request under this number is refused for ever
// `status` is "done", "declined" or "running". An error means: nobody knows yet.
//
// To use it in index.mjs:  import { remoteMoney } from "./remote.mjs";
//                          export const actions = remoteMoney(myApi);
//                          export const prepare = () => {};
//                          export const ledger = () => myApi.entries();
import { Refused } from "../protocol/desk.mjs";

function outcome(order) {
  if (order.status === "declined") throw new Refused(order.reason ?? "对方拒绝");
  // `undefined` leaves the outcome open: the Adapter is told "processing" and asks again.
  if (order.status !== "done") return undefined;
  return { receipt: order.receipt, units: order.units };
}

export function remoteMoney(api) {
  async function find(call) {
    const order = await api.lookup(call.number);
    if (order) return outcome(order);
    // Not there yet is not the same as never. Close the number first, then look once more:
    // the request may have arrived in between.
    await api.close(call.number);
    const late = await api.lookup(call.number);
    // `null` is a promise that this attempt has had no effect and never will.
    return late ? outcome(late) : null;
  }
  return {
    charge: { send: async (call) => outcome(await api.pay(call)), find },
    refund: { send: async (call) => outcome(await api.refund(call)), find },
  };
}
