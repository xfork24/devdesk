// A reservation is confirmed or given back, or it lapses by the clock of the target.
import { applied, demand, sameEntry, told } from "../operations.mjs";
import { pause } from "../client.mjs";

const needs = { capability: "reservation", actions: ["reserve", "confirm", "release"] };
// Long enough for the calls of one check on a slow target.
const HOLD_MS = 60_000;

const until = (ms = HOLD_MS) => Date.now() + ms;
async function hold(shop, ms) {
  const operation = shop.operation("reserve", { expires_at: until(ms) });
  return { operation, answer: await shop.succeed(operation) };
}
/** A step on a reservation as the platform knows it. `undoes`: what a release or return takes back. */
const step = (shop, action, reserve, { undoes, ...resource } = {}) =>
  shop.operation(action, {
    subject: reserve.operation.subject, units: reserve.operation.args.units,
    resource: { ...reserve.operation.resource, ...resource },
    ...(undoes ? { reverse: undoes.operation.key, original: undoes.answer.evidence.receipt } : {}),
  });

export const checks = [
  {
    id: "confirm",
    title: "预留确认后不再失效",
    expected: "确认生效一次，重复投递得到原流水。确认之后不能再次确认，也不能按未确认的预留释放。退回之后释放仍然生效",
    needs,
    async run({ shop }) {
      const reserve = await hold(shop);
      const operation = step(shop, "confirm", reserve);
      const confirm = { operation, answer: await shop.succeed(operation) };
      sameEntry(await shop.send(operation), confirm.answer, "重复投递确认");
      const seen = { revision: 2, state: "confirmed" };
      await shop.denied(step(shop, "confirm", reserve, seen), "预留已经确认过");
      await shop.denied(step(shop, "release", reserve, { ...seen, undoes: reserve }), "预留已经确认");
      if (!shop.has("return")) return;
      await shop.succeed(step(shop, "return", reserve, { ...seen, undoes: confirm }));
      await shop.succeed(step(shop, "release", reserve, { ...seen, undoes: reserve }));
    },
  },
  {
    id: "release",
    title: "取消预留后不能再确认",
    expected: "释放生效，随后的确认被拒绝。对已释放的预留再次释放仍然生效，平台撤销续期和预留时各发一次",
    needs,
    async run({ shop }) {
      const reserve = await hold(shop);
      await shop.succeed(step(shop, "release", reserve, { undoes: reserve }));
      await shop.denied(step(shop, "confirm", reserve), "预留已经释放");
      await shop.succeed(step(shop, "release", reserve, { undoes: reserve }));
    },
  },
  {
    id: "confirm_race",
    title: "确认与释放同时到达时只有一个生效",
    expected: "同一预留的 confirm 与 release 同时到达，不会既确认又释放",
    needs,
    async run({ shop }) {
      const reserve = await hold(shop);
      const [confirmed, released] = await Promise.all([
        shop.conclude(step(shop, "confirm", reserve)),
        shop.conclude(step(shop, "release", reserve, { undoes: reserve })),
      ]);
      const done = [confirmed, released].filter(applied).length;
      demand(done === 1, `confirm 得到 ${told(confirmed)}，release 得到 ${told(released)}`);
    },
  },
  {
    id: "lapse",
    title: "预留到期自动失效",
    expected: "超过 resource.until 后确认被拒绝，释放仍然生效，平台据此结清",
    needs,
    async run({ shop, tolerance }) {
      const reserve = await hold(shop, tolerance + 1_000);
      await pause(reserve.operation.resource.until - Date.now() + tolerance);
      await shop.denied(step(shop, "confirm", reserve), "预留已经到期");
      await shop.succeed(step(shop, "release", reserve, { undoes: reserve }));
    },
  },
  {
    id: "renew",
    title: "预留可以续期",
    expected: "续期生效并延长到新的期限，修订号加一。超过原期限后确认仍然生效",
    needs: { capability: "reservation", actions: ["reserve", "renew", "confirm"] },
    async run({ shop, tolerance }) {
      const reserve = await hold(shop, tolerance + 1_000);
      const longer = until();
      await shop.succeed(step(shop, "renew", reserve, { until: longer }));
      await pause(reserve.operation.resource.until - Date.now() + tolerance);
      await shop.succeed(step(shop, "confirm", reserve, { revision: 2, until: longer }));
    },
  },
];
