// Looks behind the signatures: into the target's own books, and at everything it has signed.
import { demand } from "../operations.mjs";

export const checks = [
  {
    id: "books",
    title: "账目与回执一致",
    expected: "目标自己的账目中，每个已生效的业务键恰有一笔，流水号与数量和回执相同，其余业务键没有流水",
    needs: { command: "ledger" },
    async run({ shop, commands }) {
      const entries = await commands.ledger();
      for (const operation of shop.made) {
        const answer = await shop.settle(operation);
        const found = entries.filter((entry) => entry.key === operation.key);
        const { verdict, receipt, units } = answer.evidence;
        const wanted = verdict === "applied" ? 1 : 0;
        demand(
          found.length === wanted,
          `${operation.action} ${operation.key} 的回执是${wanted ? "已生效" : "未生效"}，账目中有 ${found.length} 笔`,
        );
        if (wanted)
          demand(
            found[0].receipt === receipt && found[0].units === units,
            `${operation.key} 的回执是流水 ${receipt}、数量 ${units}，账目中是流水 ${found[0].receipt}、数量 ${found[0].units}`,
          );
      }
    },
  },
  {
    id: "receipts",
    title: "全部签名回执有效且互不矛盾",
    expected: "每个 200 应答都是可信密钥签署的有效回执。同一业务键不出现两种结论，流水号与消息编号不重复使用",
    async run({ shop }) {
      const { problems } = shop.client.record;
      demand(!problems.length, `${problems[0]}${problems.length > 1 ? `，另有 ${problems.length - 1} 处` : ""}`);
    },
  },
];
