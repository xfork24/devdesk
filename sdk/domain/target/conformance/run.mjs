// Runs every requirement against one target and says for each whether it is met.
import { readFileSync } from "node:fs";
import { certificate, Untrusted } from "../template/protocol/statement.mjs";
import { Client } from "./client.mjs";
import { checks as books } from "./checks/books.mjs";
import { checks as entrance } from "./checks/entrance.mjs";
import { checks as inverse } from "./checks/inverse.mjs";
import { checks as keys } from "./checks/keys.mjs";
import { checks as reservation } from "./checks/reservation.mjs";
import { afterWindow, checks as time, plant } from "./checks/time.mjs";
import { Workshop } from "./operations.mjs";

export const CHECKS = [...entrance, ...keys, ...inverse, ...reservation, ...time, ...books];
const OPTIONAL = ["compensate", "partial", "reservation", "atomic"];
// What a run books first and most often. None of these needs an earlier entry.
const LEADING = ["charge", "record", "ship", "adjust", "reserve"];
const LIFETIME_MS = 600_000;
const COMMANDS = { restart: "--restart", renew: "--renew", ledger: "--ledger" };

/** The tool must not start here. */
export class Unfit extends Error {}

/** It must not go on either: this is not, or no longer, a target for tests. */
class Forbidden extends Unfit {}

/** The certificate of `route`, if the target is one that may be tested. */
export function admit(route, check) {
  const shape = check("Route", route);
  if (shape.length) throw new Unfit(`路由不符合协议：\n  ${shape.join("\n  ")}`);
  let statement;
  try {
    statement = certificate(route);
  } catch (error) {
    throw error instanceof Untrusted ? new Unfit(`证书不可信：${error.message}`) : error;
  }
  const wrong = check("Certificate", statement);
  if (wrong.length) throw new Unfit(`证书不符合协议：\n  ${wrong.join("\n  ")}`);
  if (statement.environment !== "test")
    throw new Forbidden(
      `拒绝运行：证书${statement.environment ? `写明这是 ${statement.environment} 目标` : "没有写明 environment"}。` +
        '检查会真实登记扣款和退款，只能对签署了 "environment": "test" 的目标运行',
    );
  if (statement.valid_until <= Date.now()) throw new Unfit("证书已经过期，请先续期");
  return statement;
}

export function admitSamples(samples, check) {
  const wrong = [];
  if (typeof samples.currency !== "string") wrong.push("缺少 currency");
  for (const part of ["actions", "refused"])
    for (const [action, sample] of Object.entries(samples[part] ?? {}))
      if (check("Action", action).length) wrong.push(`${part}.${action} 不是协议中的动作`);
      else if (!sample.payload || typeof sample.payload !== "object") wrong.push(`${part}.${action} 缺少 payload`);
  if (!LEADING.some((action) => samples.actions?.[action])) wrong.push(`actions 至少要有 ${LEADING.join("、")} 之一`);
  if (wrong.length) throw new Unfit(`样例文件不可用：${wrong.join("；")}`);
}

/** Why a check does not run, or null. */
function skipped({ needs = {} }, { capabilities, samples, commands }) {
  if (needs.capability && capabilities[needs.capability] !== true)
    return { status: "not_declared", reason: `证书没有声明 ${needs.capability}` };
  const missing = (needs.actions ?? []).filter((action) => !samples.actions[action]);
  if (missing.length) return { status: "not_declared", reason: `样例中没有 ${missing.join("、")}` };
  if (needs.refused && !Object.keys(samples.refused ?? {}).length)
    return { status: "unverified", reason: "样例中没有 refused，无法检查业务拒绝" };
  if (needs.command && !commands[needs.command])
    return { status: "unverified", reason: `没有给出 ${COMMANDS[needs.command]}` };
  return null;
}

async function verdict(check, context) {
  const skip = skipped(check, context);
  if (skip) return skip;
  try {
    const left = await check.run(context);
    return left?.unverified ? { status: "unverified", reason: left.unverified } : { status: "pass" };
  } catch (error) {
    if (error instanceof Forbidden) throw error;
    return { status: "fail", reason: error.message, calls: context.shop.client.trace.slice(-12) };
  }
}

/** A promise in the certificate that no check could look at is not met. */
function untested(results, capabilities) {
  return results.map((result) => {
    const { capability } = result.needs ?? {};
    const claimed = OPTIONAL.includes(capability) && capabilities[capability] === true;
    const group = results.filter((other) => other.needs?.capability === capability);
    if (!claimed || !group.every((other) => other.status === "not_declared")) return result;
    return { ...result, status: "fail", reason: `证书声明了 ${capability}，但${result.reason}，无法检查` };
  });
}

const summary = (results) => {
  const count = (status) => results.filter((result) => result.status === status).length;
  return { pass: count("pass"), fail: count("fail"), unverified: count("unverified"), not_declared: count("not_declared") };
};
const strip = (results) =>
  results.map(({ id, title, status, reason, expected, calls }) => ({ id, title, status, reason, expected, calls }));

/** Two keys whose window runs out while everything else is checked. */
async function plantWindow(context) {
  const { capabilities, tolerance } = context;
  try {
    const planted = await plant(context, { expires_at: Date.now() + capabilities.retention_ms });
    // By now both keys are with the target. Its clock may be behind.
    return { due: Date.now() + capabilities.retention_ms + tolerance, planted };
  } catch (error) {
    return { error };
  }
}

/** What a later run needs to look at the same two keys once the window has passed. */
function keepWindow({ window }) {
  if (!window?.planted) return undefined;
  const { entry, paid, closed } = window.planted;
  const calls = (operation) => ({ execute: operation.call("execute"), query: operation.call("query") });
  return { due: window.due, entry: calls(entry), closed: calls(closed), receipt: { evidence: paid.evidence } };
}

/** `options`: route, credential, ca, samples, commands, check, only, patience, tolerance, tell. */
export async function examine(options) {
  const { route, samples, commands, check, only, patience, tolerance, tell = () => {} } = options;
  const statement = admit(route, check);
  admitSamples(samples, check);
  const { capabilities } = statement;
  const client = new Client({ credential: options.credential, ca: options.ca, check });
  client.adopt(route, statement);
  const shop = new Workshop({ client, samples, lifetime: Math.min(LIFETIME_MS, capabilities.retention_ms) });
  const main = LEADING.find((action) => samples.actions[action]);
  const context = { shop, samples, commands, capabilities, patience, tolerance, main };
  const chosen = CHECKS.filter(({ id }) => !only || only.includes(id));
  if (chosen.some(({ id }) => id === "window")) context.window = await plantWindow(context);
  const results = [];
  for (const requirement of chosen) {
    client.trace = [];
    const { id, title, expected, needs } = requirement;
    const result = { id, title, ...(await verdict(requirement, context)), expected, needs };
    results.push(result);
    tell(result);
  }
  const final = only ? results : untested(results, capabilities);
  final.filter((result, n) => result !== results[n]).forEach(tell);
  return { target: statement, summary: summary(final), results: strip(final), window: keepWindow(context) };
}

/** Only the question after the window, with the keys of an earlier report. */
export async function resume({ route, credential, ca, check, file, tell = () => {} }) {
  const { window } = JSON.parse(readFileSync(file, "utf8"));
  if (!window) throw new Unfit(`${file} 中没有等待检查的防重期`);
  if (Date.now() < window.due) throw new Unfit(`防重期到 ${new Date(window.due).toISOString()} 才满`);
  const statement = admit(route, check);
  const client = new Client({ credential, ca, check });
  client.adopt(route, statement);
  const { title, expected } = CHECKS.find(({ id }) => id === "window");
  let outcome = { status: "pass" };
  try {
    await afterWindow(client, window);
  } catch (error) {
    outcome = { status: "fail", reason: error.message, calls: client.trace };
  }
  const result = { id: "window", title, ...outcome, expected };
  tell(result);
  return { target: statement, summary: summary([result]), results: strip([result]) };
}
