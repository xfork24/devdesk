// R6 synthetic, single pending question. No tool calls, completion or reviews.
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";

const dir = resolve(process.argv[2]);
assert.match(dir.split("/").at(-1), /^p5-questions-swap-[a-z0-9-]+$/);
assert.equal(resolve(dir, ".."), resolve("target/domain-onboarding"));
assert.equal(statSync(dir).mode & 0o077, 0);
assert(!process.env.DEVDESK_VERIFY_ACCESS_TOKEN);
const proof = resolve(dir, "proof");
function read(name) {
  return JSON.parse(readFileSync(resolve(proof, name + ".json")));
}
function save(name, value) {
  writeFileSync(
    resolve(proof, name + ".json"),
    JSON.stringify(value, null, 2),
    { mode: 0o600, flag: "wx" },
  );
}
function ready() {
  const r = JSON.parse(readFileSync(resolve(dir, "ready.json")));
  assert.match(r.url, /^http:\/\/127\.0\.0\.1:[1-9]\d*$/);
  return r;
}
const initial = ready(),
  first = read("first"),
  task = read("case");
assert.equal(task.editor, true);
assert.equal(initial.pid, first.pid);
assert.equal(first.roots[0], task.root);
assert(!existsSync(resolve(proof, "partial.json")));
assert(!existsSync(resolve(proof, "closed.json")));
const project = task.scopes[0],
  ticket = first.tickets[0];
const q = ticket.value.question;
assert.equal(ticket.value.status, "waiting_input");
assert.equal(q.via, first.tickets[1].value.id);
assert.equal(q.downstream, first.tickets[1].value.question.id);
const oldLogin = await sessionBody(initial.url);
const oldCookies = [];
const viewport = { width: 1450, height: 1040 };
async function login(page, url, credentials, expected) {
  const result = await page.request.post(url + "/session", {
    headers: { "content-type": "application/json" },
    data: credentials,
  });
  assert.equal(result.status(), 200);
  const identity = await (
    await page.request.get(
      url + "/session/audit?self=1&project_id=" + project.project_id,
    )
  ).json();
  assert.equal(identity.subject_id, expected);
  assert(identity.operator);
  assert.equal(identity.domain_id, "print-source");
  return identity.subject_id;
}
const params = { ...project, delegation_id: ticket.value.id };
async function send(page, url, method, args, headers = {}) {
  return page.request.post(url + "/rpc", {
    headers,
    data: { jsonrpc: "2.0", id: 1, method, params: args },
  });
}
async function unchanged(page, url) {
  const res = await send(page, url, "query.workflow_delegation", params);
  const body = await res.json();
  assert(!body.error, JSON.stringify(body.error));
  assert.deepEqual(body.result, ticket);
}
async function view(page, url) {
  page.setDefaultTimeout(30000);
  const query = new URLSearchParams({
    view: "operations",
    domain: "print-source",
    project_id: project.project_id,
  });
  await page.goto(url + "/?" + query);
  try {
    const panel = page.locator("details.workflow-delegations");
    await panel.locator("summary").first().click();
    const card = panel
      .locator("article")
      .filter({ has: page.getByLabel("补充答复") });
    await card.getByText(q.text, { exact: true }).waitFor();
    return card;
  } catch (e) {
    await page.screenshot({ path: resolve(proof, "view-error.png") });
    throw e;
  }
}
const firstBrowser = await chromium.launch();
let subject;
try {
  const page = await firstBrowser.newPage({ viewport });
  subject = await login(page, initial.url, oldLogin, "proof-origin");
  await unchanged(page, initial.url);
  const card = await view(page, initial.url);
  await card.getByLabel("补充答复").fill("未提交的原经办人草稿");
  await card.screenshot({ path: resolve(proof, "before.png") });
  oldCookies.push(...(await page.context().cookies(initial.url)));
  assert(oldCookies.length > 0);
} finally {
  await firstBrowser.close();
}
assert(!firstBrowser.isConnected());
save("closed", {
  subject,
  question: q.id,
  pid: initial.pid,
  closed: true,
  at: Date.now(),
});
console.log("Original browser closed without submitting", q.id);
const timeout = Date.now() + 600000;
let current;
while (Date.now() < timeout) {
  if (existsSync(resolve(dir, "ready.json"))) {
    const r = ready();
    if (r.prior_pid === initial.pid) {
      current = r;
      break;
    }
  }
  await pause(1000);
}
assert(
  current &&
    current.url !== initial.url &&
    current.host_sha256 === initial.host_sha256,
);
const secondBrowser = await chromium.launch();
try {
  const page = await secondBrowser.newPage({ viewport });
  const url = current.url;
  const rejected = await page.request.post(url + "/session", {
    headers: { "content-type": "application/json" },
    data: oldLogin,
  });
  assert.equal(rejected.status(), 401);
  const stale = await send(
    page,
    url,
    "workflow.delegation.answer",
    {
      ...params,
      expected_revision: ticket.revision,
      command_id: randomUUID(),
      question_id: q.id,
      input: "原经办人尝试补交",
      intent: "supplement",
      materials: [],
    },
    { Cookie: oldCookies.map((x) => x.name + "=" + x.value).join("; ") },
  );
  assert.equal(stale.status(), 401);
  save("lost-access", {
    login: rejected.status(),
    answer: stale.status(),
    question: q.id,
    pid: current.pid,
    at: Date.now(),
  });
  console.log("Former login and cookie denied");
  subject = await login(page, url, await sessionBody(url), "proof-replacement");
  await unchanged(page, url);
  const card = await view(page, url);
  const field = card.getByLabel("补充答复");
  assert.equal(await field.inputValue(), "");
  await field.fill("请根据新交接的 TXT 原文付印标题，不加引号。");
  const title = "交接校样 " + randomUUID().slice(0, 8);
  const watch = (method) =>
    page.waitForResponse(
      (r) =>
        r.url() === url + "/rpc" &&
        r.request().postDataJSON().method === method,
    );
  const committed = watch("material.commit");
  await card.locator("input[type=file]").setInputFiles({
    name: "title.txt",
    mimeType: "text/plain",
    buffer: Buffer.from(title),
  });
  assert(!(await (await committed).json()).error);
  await card.screenshot({ path: resolve(proof, "after.png") });
  const pending = watch("workflow.delegation.answer");
  await card.getByRole("button", { name: "提交答复" }).click();
  const response = await pending,
    body = await response.json();
  assert(!body.error, JSON.stringify(body.error));
  const cmd = response.request().postDataJSON().params;
  const receipt = body.result;
  save("partial", { cmd, title, receipt, at: Date.now() });
  assert.equal(cmd.question_id, q.id);
  assert.equal(cmd.delegation_id, ticket.value.id);
  assert.equal(cmd.expected_revision, ticket.revision);
  assert.equal(cmd.materials.length, 1);
  assert.equal(
    cmd.materials[0].sha256,
    createHash("sha256").update(title).digest("hex"),
  );
  assert.equal(receipt.value.answer.subject, subject);
  assert.equal(receipt.value.status, "answer_pending");
  await page.getByText("答复已收件，等待接收方应用").waitFor();
  console.log("Original question answered once by", subject);
} finally {
  await secondBrowser.close();
}
