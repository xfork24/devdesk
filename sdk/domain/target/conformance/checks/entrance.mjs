// Who may call, and what a call has to look like.
import { randomBytes } from "node:crypto";
import { applied, demand, sameEntry, told } from "../operations.mjs";

/** Whatever was wrong with `operation` changed nothing: it still takes effect, once. */
async function untouched(shop, operation) {
  const first = await shop.succeed(operation);
  sameEntry(await shop.send(operation), first, "重复投递");
}

export const checks = [
  {
    id: "credential",
    title: "没有有效凭据的调用不受理",
    expected: "缺少凭据、凭据错误时返回 4xx，不签署任何回执，也不产生业务效果",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      for (const [credential, name] of [[null, "没有凭据"], [randomBytes(32).toString("hex"), "未知凭据"]])
        for (const op of ["execute", "query"]) {
          const answer = await shop.client.send(operation.call(op), { credential });
          demand(answer.refused >= 400 && answer.refused < 500, `${name}的 ${op} 得到 ${told(answer)}`);
        }
      await untouched(shop, operation);
    },
  },
  {
    id: "malformed",
    title: "不符合协议的调用不受理",
    expected: "其他目标、其他版本、缺少字段或内外不一致的调用返回 4xx，不签署回执，也不占用业务键",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const call = operation.call("execute");
      const { args, ...without } = call;
      const wrong = {
        其他目标: { ...call, target: `${call.target}-other` },
        其他版本: { ...call, version: 3 },
        未知操作: { ...call, op: "cancel" },
        "没有 args": without,
        "args 属于其他业务键": { ...call, args: { ...args, key: `${args.key.slice(0, -1)}x` } },
        "不是 JSON": "{",
      };
      for (const [name, body] of Object.entries(wrong)) {
        const answer = await shop.client.send(body);
        demand(answer.refused >= 400 && answer.refused < 500, `${name}的调用得到 ${told(answer)}`);
      }
      await untouched(shop, operation);
    },
  },
  {
    id: "traffic",
    title: "同时处理声明数量的调用",
    expected: "按 capabilities.traffic 声明的并发数同时发出不同业务，每一笔都得到签名回执",
    async run({ shop, main }) {
      const many = Array.from({ length: shop.client.traffic.concurrency }, () => shop.operation(main));
      const answers = await Promise.all(many.map((operation) => shop.send(operation)));
      const silent = answers.filter((answer) => !answer.evidence);
      demand(!silent.length, `${many.length} 笔同时调用中有 ${silent.length} 笔没有回执：${silent.map(told).join("、")}`);
      for (const [n, answer] of answers.entries())
        if (!applied(answer)) await shop.succeed(many[n]);
    },
  },
];
