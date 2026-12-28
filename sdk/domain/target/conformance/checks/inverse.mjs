// What was done can be taken back, once, and never more than there was.
import { applied, demand, sameEntry } from "../operations.mjs";

const refunds = { capability: "compensate", actions: ["charge", "refund"] };
const parts = { capability: "partial", actions: ["charge", "refund"] };

export const checks = [
  {
    id: "refund",
    title: "退款对应原流水，且只退一次",
    expected: "全额退款生效，重复投递不会再退。退清之后的退款被拒绝",
    needs: refunds,
    async run({ shop }) {
      const charge = shop.operation("charge");
      const paid = await shop.succeed(charge);
      const refund = shop.inverse("refund", charge, paid);
      const first = await shop.succeed(refund);
      sameEntry(await shop.send(refund), first, "重复投递退款");
      sameEntry(await shop.ask(refund), first, "查询退款");
      await shop.denied(shop.inverse("refund", charge, paid, { units: 1 }), "原流水已经退清");
    },
  },
  {
    id: "refund_limit",
    title: "退款不超过原流水",
    expected: "大于原额的退款得到 rejected，不占用可退余额，随后的足额退款仍可生效",
    needs: refunds,
    async run({ shop }) {
      const charge = shop.operation("charge");
      const paid = await shop.succeed(charge);
      const { units } = paid.evidence;
      await shop.denied(shop.inverse("refund", charge, paid, { units: units + 1 }), `原流水 ${units}，退款 ${units + 1}`);
      await shop.succeed(shop.inverse("refund", charge, paid));
    },
  },
  {
    id: "refund_origin",
    title: "退款核对原流水的归属",
    expected: "原流水不存在，或者业务对象、币种与原流水不同的退款被拒绝",
    needs: refunds,
    async run({ shop }) {
      const charge = shop.operation("charge");
      const paid = await shop.succeed(charge);
      const wrong = {
        原流水不存在: { original: "no-such-receipt" },
        业务对象不同: { subject: `${charge.subject}-other` },
        币种不同: { currency: `${charge.args.currency}X` },
      };
      for (const [why, facts] of Object.entries(wrong)) await shop.denied(shop.inverse("refund", charge, paid, facts), why);
      await shop.succeed(shop.inverse("refund", charge, paid));
    },
  },
  {
    id: "partial_refund",
    title: "分笔退款合计不超过原额",
    expected: "分两笔退清原流水，每笔各有流水号，此后再退任何数量都被拒绝",
    needs: parts,
    async run({ shop }) {
      const charge = shop.operation("charge");
      const paid = await shop.succeed(charge);
      const { units } = paid.evidence;
      demand(units >= 2, "samples.json 中 charge 的 units 至少为 2 才能分笔");
      const share = Math.floor(units * 0.4) || 1;
      await shop.succeed(shop.inverse("refund", charge, paid, { units: share }));
      await shop.denied(shop.inverse("refund", charge, paid, { units: units - share + 1 }), `已退 ${share}，再退 ${units - share + 1}`);
      await shop.succeed(shop.inverse("refund", charge, paid, { units: units - share }));
      await shop.denied(shop.inverse("refund", charge, paid, { units: 1 }), "原流水已经退清");
    },
  },
  {
    id: "refund_race",
    title: "同时到达的退款共用一份余额",
    expected: "几笔各超过半数的退款同时到达时，只有一笔生效",
    needs: parts,
    async run({ shop }) {
      const charge = shop.operation("charge");
      const paid = await shop.succeed(charge);
      const share = Math.floor(paid.evidence.units / 2) + 1;
      const rivals = Array.from({ length: Math.min(4, shop.client.traffic.concurrency) }, () => shop.inverse("refund", charge, paid, { units: share }));
      const answers = await Promise.all(rivals.map((rival) => shop.conclude(rival)));
      const done = answers.filter(applied).length;
      const total = answers.reduce((sum, answer) => sum + (answer.evidence.units ?? 0), 0);
      demand(total <= paid.evidence.units, `原流水 ${paid.evidence.units}，${done} 笔退款共生效 ${total}`);
      demand(done === 1, "余额足够一笔，却没有任何退款生效");
    },
  },
  {
    id: "void",
    title: "单据可以作废一次",
    expected: "作废引用原单据并生效，第二次作废被拒绝",
    needs: { capability: "compensate", actions: ["record", "void"] },
    async run({ shop }) {
      const record = shop.operation("record");
      const kept = await shop.succeed(record);
      await shop.succeed(shop.inverse("void", record, kept));
      await shop.denied(shop.inverse("void", record, kept), "原单据已经作废");
    },
  },
  {
    id: "group",
    title: "成组调整可以整组撤回",
    expected: "adjust 整组生效，restore 引用它撤回一次，第二次被拒绝",
    needs: { capability: "atomic", actions: ["adjust", "restore"] },
    async run({ shop }) {
      const adjust = shop.operation("adjust");
      const done = await shop.succeed(adjust);
      await shop.succeed(shop.inverse("restore", adjust, done));
      await shop.denied(shop.inverse("restore", adjust, done), "这组调整已经撤回");
    },
  },
];
