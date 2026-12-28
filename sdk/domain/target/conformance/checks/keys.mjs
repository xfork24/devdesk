// One key takes effect at most once, and a question always gets the truth.
import { applied, conclusive, demand, sameEntry, told } from "../operations.mjs";
import { pause } from "../client.mjs";

const ROUNDS = 12;

/** All conclusive answers about one attempt say the same. */
function agree(answers, last) {
  for (const answer of answers.filter(conclusive)) {
    const same = applied(answer) === applied(last);
    demand(same, `查单先得到 ${told(answer)}，最后得到 ${told(last)}：未生效的结论没有封闭这次尝试`);
    if (applied(answer)) sameEntry(answer, last, "查单");
  }
}

export const checks = [
  {
    id: "duplicate",
    title: "重复投递只生效一次",
    expected: "同一次尝试无论先后还是同时送达多少次，都只有一笔流水，每个回执的流水号和数量相同",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const first = await shop.succeed(operation);
      sameEntry(await shop.send(operation), first, "再次投递");
      const other = shop.operation(main);
      const together = Array.from({ length: Math.min(8, shop.client.traffic.concurrency * 2) }, () => shop.send(other));
      const answers = await Promise.all(together);
      const last = await shop.succeed(other);
      agree(answers, last);
    },
  },
  {
    id: "conflict",
    title: "同一业务键不接受其他内容",
    expected: "业务键相同而金额、载荷、业务对象或 digest 不同时返回 4xx，原流水不变",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const first = await shop.succeed(operation);
      const call = operation.call("execute");
      const digest = `${call.digest.slice(1)}${call.digest[0] === "0" ? "1" : "0"}`;
      const more = { ...call.args, units: call.args.units + 1 };
      const changed = {
        金额: { args: more },
        载荷: { args: { ...call.args, payload: { ...call.args.payload, note: "changed" } } },
        业务对象: { subject: `${call.subject}-other` },
        "digest ": { digest, args: { ...call.args, digest } },
        "新尝试中的金额": { attempt: 2, args: more },
      };
      for (const [name, change] of Object.entries(changed)) {
        const answer = await shop.client.send({ ...call, ...change });
        demand(answer.refused >= 400 && answer.refused < 500, `${name.trim()}不同的调用得到 ${told(answer)}`);
      }
      const asked = await shop.client.send({ ...operation.call("query"), digest });
      demand(asked.refused >= 400 && asked.refused < 500, `digest 不同的查单得到 ${told(asked)}`);
      sameEntry(await shop.ask(operation), first, "冲突之后查单");
    },
  },
  {
    id: "applied_is_final",
    title: "已生效的业务键不会在新尝试中再次生效",
    expected: "业务键生效后，尝试次数更大的调用得到原流水，或者返回 4xx",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const first = await shop.succeed(operation);
      const answer = await shop.send(shop.again(operation));
      if (!answer.refused) sameEntry(answer, first, "新的尝试");
      sameEntry(await shop.ask(operation), first, "之后查单");
    },
  },
  {
    id: "refusal",
    title: "业务拒绝有明确结论",
    expected: "samples.json 中 refused 的调用得到 rejected，closed 为 true，再次投递和查单结论不变",
    needs: { refused: true },
    async run({ shop }) {
      for (const [action, sample] of Object.entries(shop.samples.refused)) {
        const { operation } = await shop.denied(shop.operation(action, {}, sample), `样例中应当被拒的 ${action}`);
        for (const answer of [await shop.send(operation), await shop.ask(operation)])
          demand(answer.evidence?.verdict === "rejected", `拒绝之后得到 ${told(answer)}`);
      }
    },
  },
  {
    id: "query_first",
    title: "查单封闭从未到达的尝试",
    expected: "查询没有到达过的业务键得到 not_applied、closed 为 true。迟到的首次投递不再生效，下一次尝试可以正常生效",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const asked = await shop.ask(operation);
      demand(asked.evidence?.verdict === "not_applied", `查询从未到达的业务键得到 ${told(asked)}`);
      const late = await shop.send(operation);
      demand(!applied(late), `签署「未生效」之后，迟到的首次投递仍然执行：${told(late)}`);
      const after = await shop.settle(operation);
      demand(!applied(after), `签署「未生效」之后，迟到的首次投递仍然执行：${told(after)}`);
      const next = shop.again(operation);
      const done = await shop.succeed(next);
      sameEntry(await shop.send(next), done, "重复投递新的尝试");
      const old = await shop.send(operation);
      if (applied(old)) sameEntry(old, done, "旧尝试再次迟到");
    },
  },
  {
    id: "query_after",
    title: "查单返回原回执",
    expected: "生效后每次查单都得到 applied，流水号和数量与原回执相同",
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const first = await shop.succeed(operation);
      for (let n = 0; n < 3; n += 1) sameEntry(await shop.ask(operation), first, "查单");
    },
  },
  {
    id: "result_body",
    title: "回执与查单都附带结果正文",
    expected: "生效回执带正文和 result_digest，此后每次查单返回同一份正文",
    needs: { capability: "result_lookup" },
    async run({ shop, main }) {
      const operation = shop.operation(main);
      const first = await shop.succeed(operation);
      demand(first.body !== undefined && first.evidence.result_digest, "生效回执没有正文或 result_digest");
      const asked = await shop.ask(operation);
      demand(asked.body === first.body, "查单没有返回原正文");
    },
  },
  {
    id: "query_during",
    title: "执行期间查单不会得出相反结论",
    expected: "执行与查单同时到达时，或者查单先封闭、执行不生效，或者执行生效。处理中的应答不能标为 closed",
    async run({ shop, main }) {
      for (let n = 0; n < ROUNDS; n += 1) {
        const operation = shop.operation(main);
        const answers = [];
        const keep = (answer) => answers.push(answer);
        const execute = shop.send(operation).then(keep);
        for (const wait of [n % 4, 5, 20]) {
          await pause(wait);
          keep(await shop.ask(operation));
        }
        await execute;
        const last = await shop.settle(operation);
        agree(answers, last);
        // Whatever the target was still doing had time to surface.
        agree([last], await shop.settle(operation));
      }
    },
  },
  {
    id: "lost_answer",
    title: "应答丢失后可以查清",
    expected: "请求送达后连接断开，查单得到明确结论。已生效时再次投递仍是原流水，未生效时迟到的投递不再执行",
    async run({ shop, main }) {
      for (let n = 0; n < 3; n += 1) {
        const operation = shop.operation(main);
        await shop.send(operation, { lose: true });
        const found = await shop.settle(operation);
        const again = await shop.send(operation);
        agree([again], found);
        if (applied(found)) sameEntry(await shop.ask(operation), found, "再次查单");
      }
    },
  },
];
