// Deadlines, clocks, restarts, renewed certificates and the end of the target's memory.
import { believed, certificate, identity, read } from "../../template/protocol/statement.mjs";
import { pause } from "../client.mjs";
import { applied, demand, sameEntry, told } from "../operations.mjs";

/** What a target has to know for as long as it promised: one entry and one closed attempt. */
export async function plant({ shop, main }, facts) {
  const entry = shop.operation(main, facts);
  const paid = await shop.succeed(entry);
  const closed = shop.operation(main, facts);
  demand(!applied(await shop.settle(closed)), "查询从未到达的业务键得到了生效回执");
  return { entry, paid, closed };
}

async function remembered(shop, { entry, paid, closed }, when) {
  sameEntry(await shop.send(entry), paid, `${when}重复投递`);
  sameEntry(await shop.ask(entry), paid, `${when}查单`);
  const late = await shop.conclude(closed);
  demand(!applied(late), `${when}，此前已封闭的尝试又执行了：${told(late)}`);
  const other = await shop.client.send(entry.call("execute", { args: { ...entry.args, units: entry.args.units + 1 } }));
  demand(!other.evidence, `${when}，同一业务键的其他金额得到 ${told(other)}`);
}

/** The questions after the idempotency window. `calls` may come from the report of an earlier run. */
export async function afterWindow(client, { entry, closed, receipt }) {
  const late = await client.send(entry.execute);
  if (applied(late)) sameEntry(late, receipt, "防重期满后重复投递");
  const told_of_entry = await client.send(entry.query);
  if (applied(told_of_entry)) sameEntry(told_of_entry, receipt, "防重期满后查单");
  else
    demand(
      told_of_entry.evidence?.history_complete !== true,
      `目标签署 history_complete，却把已生效的流水 ${receipt.evidence.receipt} 答成 ${told(told_of_entry)}`,
    );
  const sealed = await client.send(closed.execute);
  demand(!applied(sealed), `防重期满后，早已封闭的尝试又执行了：${told(sealed)}`);
}

export const checks = [
  {
    id: "expired",
    title: "过期的调用不执行",
    expected: "expires_at 已过的调用得到 not_applied、closed 为 true。这不是业务拒绝，不能答 rejected，下一次尝试仍可生效",
    async run({ shop, main, tolerance }) {
      const operation = shop.operation(main, { expires_at: Date.now() - tolerance });
      const answer = await shop.conclude(operation);
      demand(!applied(answer), `过期 ${tolerance} 毫秒的调用仍然执行：${told(answer)}`);
      demand(answer.evidence.verdict === "not_applied", `过期的调用得到 ${told(answer)}，平台会据此终止整笔业务`);
      await shop.succeed(shop.again(operation, { expires_at: Date.now() + shop.lifetime }));
    },
  },
  {
    id: "clock",
    title: "容忍时钟偏差",
    expected: "目标只用自己的时钟与 expires_at 比较。在容许的偏差内，尚未过期的调用仍然执行",
    async run({ shop, main, tolerance }) {
      const answer = await shop.conclude(shop.operation(main, { expires_at: Date.now() + tolerance }));
      demand(applied(answer), `离期限还有 ${tolerance} 毫秒的调用得到 ${told(answer)}，目标时钟偏快或另设了时限`);
    },
  },
  {
    id: "restart",
    title: "重启后仍记得全部业务键",
    expected: "目标重启后，已生效的仍答原流水，已封闭的仍不执行，重启前刚送达的调用可以查清",
    needs: { command: "restart" },
    async run(context) {
      const { shop, main, commands } = context;
      const before = await plant(context);
      const cut = Array.from({ length: Math.min(3, shop.client.traffic.concurrency) }, () => shop.operation(main));
      const sent = Promise.all(cut.map((operation) => shop.send(operation, { lose: true })));
      await commands.restart();
      await sent;
      await remembered(shop, before, "重启后");
      for (const operation of cut) {
        const found = await shop.settle(operation);
        const again = await shop.send(operation);
        demand(applied(again) === applied(found), `重启后先查得 ${told(found)}，再投递得到 ${told(again)}`);
        if (applied(found)) sameEntry(again, found, "重启后再次投递");
      }
    },
  },
  {
    id: "renewal",
    title: "证书续期并更换密钥",
    expected: "续期后身份不变，lineage 用旧密钥交接到新公钥，旧回执继续可信，旧流水仍可查询和退款",
    needs: { command: "renew" },
    async run(context) {
      const { shop, commands, capabilities } = context;
      const old = shop.client.route;
      const before = await plant(context);
      const route = await commands.renew();
      demand(route.proof !== old.proof, "执行续期命令后，路由文件没有变化");
      demand(identity(route) === identity(old), "续期改变了目标身份：归属、账户、业务代次与密钥链的第一把公钥都不能变");
      const statement = certificate(route);
      demand(statement.valid_until > Date.now(), "新证书已经过期");
      if (route.public_key !== old.public_key && believed(route).includes(old.public_key))
        read(before.paid.envelope, believed(route), route.target);
      shop.client.adopt(route, statement);
      await remembered(shop, before, "续期后");
      if (before.entry.action === "charge" && capabilities.compensate === true && shop.has("refund"))
        await shop.succeed(shop.inverse("refund", before.entry, before.paid));
      if (route.public_key === old.public_key) return { unverified: "续期命令没有更换密钥，密钥链没有检查" };
    },
  },
  {
    id: "window",
    title: "防重期满后不作错误承诺",
    expected: "超过 retention_ms 后，迟到的调用不会再次执行。目标已不记得某个业务键时，否定回执不能带 history_complete",
    async run({ shop, main, capabilities, patience, window }) {
      if (window.error) throw window.error;
      const { entry, paid, closed } = window.planted;
      const wait = window.due - Date.now();
      if (wait > patience)
        return { unverified: `retention_ms 为 ${capabilities.retention_ms}，期满后用 --resume 检查，或把测试目标的声明临时改短` };
      await pause(wait);
      const calls = (operation) => ({ execute: operation.call("execute"), query: operation.call("query") });
      await afterWindow(shop.client, { entry: calls(entry), closed: calls(closed), receipt: paid });
      // Expired calls are refused by their own deadline. A new business still goes through.
      await shop.succeed(shop.operation(main));
    },
  },
];
