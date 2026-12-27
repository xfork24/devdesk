// A bank behind an API, as business/remote.mjs expects one: another party with books of its own.
// It takes its time, now and then hangs up after it has booked, and refuses a closed number.
import { createServer } from "node:http";

export async function startBank() {
  const orders = new Map();
  const closed = new Set();
  let asked = 0;
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  function book(order) {
    if (closed.has(order.number)) return { status: "declined", reason: "number is closed" };
    const known = orders.get(order.number);
    if (known) return known;
    const paid = [...orders.values()].find((entry) => entry.receipt === order.original);
    const returned = [...orders.values()].filter((entry) => entry.original === order.original && order.original);
    const balance = (paid?.units ?? 0) - returned.reduce((sum, entry) => sum + entry.units, 0);
    const right = !order.original || (paid?.subject === order.subject && paid.currency === order.currency && order.units <= balance);
    if (!right || order.units > 1_000_000) return { status: "declined", reason: "not allowed" };
    const entry = { ...order, status: "done", receipt: `bank-${orders.size + 1}` };
    orders.set(order.number, entry);
    return entry;
  }

  const server = createServer(async (request, response) => {
    let text = "";
    for await (const chunk of request) text += chunk;
    const order = text ? JSON.parse(text) : {};
    const reply = (value) => response.end(JSON.stringify(value));
    if (request.url === "/book") {
      asked += 1;
      const drop = asked % 7 === 0;
      await pause(asked % 3 === 0 ? 80 : 15);
      const entry = book(order);
      return drop ? request.socket.destroy() : reply(entry);
    }
    if (request.url === "/lookup") return reply(orders.get(order.number) ?? null);
    if (request.url === "/close") return closed.add(order.number), reply({});
    return reply([...orders.values()]);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${server.address().port}`, stop: () => server.close() };
}

/** business/index.mjs of a target that works with this bank. */
export const remoteBusiness = (url) => `
import { remoteMoney } from "./remote.mjs";
const ask = async (path, order) =>
  (await fetch("${url}" + path, { method: "POST", body: order && JSON.stringify(order) })).json();
const book = ({ number, key, action, subject, units, currency, original }) =>
  ask("/book", { number, key, action, subject, units, currency, original });
export const actions = remoteMoney({
  pay: book, refund: book,
  lookup: (number) => ask("/lookup", { number }),
  close: (number) => ask("/close", { number }),
});
export const prepare = () => {};
export const ledger = () => ask("/all");
`;
