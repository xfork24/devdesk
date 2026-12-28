// The scenes of runtime_desk.py on the built cluster page. The page is only used the way a person
// uses it. What others do meanwhile goes through the public interface, in `others`.
import fs from "node:fs";
import assert from "node:assert/strict";
import { chromium } from "playwright";

const { scene, url, scope, tokens, requests, out, correction } = JSON.parse(
  fs.readFileSync(0, "utf8"),
);
const browser = await chromium.launch();
const broken = [];

async function rpc(token, method, params) {
  const response = await fetch(url + "/rpc", {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: "Bearer " + token,
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const answer = await response.json();
  return answer.error ? { refused: answer.error.data.code } : answer.result;
}

const others = {
  async approve(token, request_id) {
    let items = [];
    // The adapter plans the operation a moment after the decision that asked for it.
    for (const end = Date.now() + 20_000; !items.length;) {
      if (Date.now() > end) throw Error("nothing to approve");
      const about = { ...scope, request_id };
      ({ items } = await rpc(token, "service.approvals", about));
    }
    const [{ key, digest, valid_until }] = items;
    const command = { kind: "approve", key, digest, until: valid_until };
    return rpc(token, "service.transaction", {
      request_id,
      action: { op: "command", command_id: crypto.randomUUID(), command },
    });
  },
  revoke: (principal) =>
    rpc(tokens.admin, "service.access.revoke", {
      ...scope,
      principal,
      role: "approver",
      expected_epoch: 1,
      command_id: crypto.randomUUID(),
    }),
};

async function open(token, context) {
  const page = await (context ?? (await browser.newContext())).newPage();
  page.setDefaultTimeout(20_000);
  page.on("pageerror", (error) => broken.push(String(error)));
  page.on("console", (message) => {
    if (/Content Security Policy|Warning:/.test(message.text()))
      broken.push(message.text());
  });
  page.on("request", (request) => {
    if (request.url().includes(token)) broken.push("a token in an address");
  });
  await page.goto(url + "/cluster.html");
  await page.getByLabel("项目").fill(scope.project_id);
  await page.getByLabel("服务", { exact: true }).fill(scope.service);
  await page.getByLabel("服务版本").fill(String(scope.version));
  await page.getByLabel("访问令牌").fill(token);
  await page.getByRole("button", { name: "进入工作台" }).click();
  await page.getByRole("button", { name: "断开连接" }).waitFor();
  return page;
}

async function shot(page, name) {
  for (const [size, width] of [
    ["wide", 1280],
    ["narrow", 390],
  ]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({
      path: `${out}/${name}-${size}.png`,
      fullPage: true,
    });
  }
  await page.setViewportSize({ width: 1280, height: 900 });
}

const says = (page, text) =>
  page.getByRole("status").filter({ hasText: text }).waitFor();
const card = (page, name, request) => {
  const cards = page.getByRole("article", { name });
  return request ? cards.filter({ hasText: request }) : cards;
};

async function decide(page, name, word, request) {
  const button = new RegExp("^" + word);
  await card(page, name, request).getByRole("button", { name: button }).click();
  return page.getByRole("dialog");
}

async function approve(page, name) {
  const dialog = await decide(page, name, "批准");
  await dialog.getByRole("button", { name: "确认批准" }).click();
  await says(page, "已批准 " + name);
}

// Use one real waiting approval as the row contract. Only page boundaries and
// the long poll are scripted, so the browser can deterministically hit sparse
// pages, repeated rows, a mid-scan change and the former 125/200 caps.
async function deepPages(approval) {
  const token = approval ? tokens.approver : tokens.admin;
  const method = approval ? "service.approvals" : "service.requests";
  const first = await rpc(token, method, { ...scope, limit: 1 });
  const sample = first.items[0];
  assert.ok(sample);
  const context = await browser.newContext();
  let shifted = false;
  let release;
  const changed = new Promise((resolve) => {
    release = resolve;
  });
  const size = approval ? 20 : 25;
  const rows = Array.from({ length: 301 }, (_, i) => ({
    ...sample,
    request_id: "page-" + i,
    key: "key-" + i,
  }));
  if (approval) rows[1].request_id = rows[0].request_id;
  const calls = [];
  await context.route("**/rpc", async (route) => {
    const { method: op, id, params } = route.request().postDataJSON();
    if (op !== "service.approvals" && op !== method) return route.continue();
    const cursor = Number(params.cursor ?? 0);
    const result = {
      actor: first.actor,
      items: [],
      feed_cursor: shifted ? 11 : 10,
      next_cursor: null,
      at: Date.now(),
    };
    if (op === method && params.limit === size) {
      calls.push(cursor);
      if (!cursor) result.next_cursor = "1";
      else {
        const offset = cursor - 1;
        result.items = rows.slice(offset, offset + size);
        if (offset > 0) result.items.unshift(rows[offset - 1]);
        if (offset + size < rows.length)
          result.next_cursor = String(cursor + size);
        if (!shifted && offset === size) {
          shifted = true;
          rows[0] = { ...rows[0], request_id: "page-updated" };
          result.feed_cursor = 11;
          release();
        }
      }
    }
    return route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });
  await context.route("**/service/feed?*", async (route) => {
    const from = Number(
      new URL(route.request().url()).searchParams.get("cursor"),
    );
    if (from === 10) await changed;
    else await new Promise((resolve) => setTimeout(resolve, 500));
    await route
      .fulfill({ json: { items: [], next_cursor: 11 } })
      .catch(() => {});
  });
  const page = await open(token, context);
  const more = page.getByRole("button", {
    name: approval ? "继续加载" : "继续查找更早的调用",
  });
  const elements = page.locator(
    approval ? "article.cluster-card" : ".cluster-row",
  );
  await elements.nth(size - 1).waitFor();
  await more.click();
  await page.getByText("page-updated", { exact: true }).first().waitFor();
  for (let i = 0; i < 25 && (await more.count()); i++) {
    const count = await elements.count();
    await more.click();
    await elements.nth(count).waitFor();
  }
  assert.equal(await elements.count(), 301);
  const ids = await elements.evaluateAll((list) =>
    list.map((el) => el.innerText.match(/page-(?:updated|[0-9]+)/)?.[0]),
  );
  assert.deepEqual(
    ids,
    rows.map((r) => r.request_id),
  );
  assert.ok(
    calls.length < 30,
    "a click must resume rather than rescan the prefix",
  );
  await context.close();
  return calls.length;
}

const scenes = {
  async inspection() {
    const page = await open(tokens.requester);
    const field = page.getByLabel(correction.key, { exact: true });
    assert.equal(await field.inputValue(), correction.before);
    assert.equal(await page.locator("fieldset input").count(), correction.count);
    await field.fill(correction.after);
    const sent = page.waitForRequest((request) =>
      request.method() === "POST" && request.url().endsWith("/rpc") &&
      request.postDataJSON()?.method === "service.respond");
    await page.getByRole("button", { name: "确认", exact: true }).click();
    const { params } = (await sent).postDataJSON();
    assert.equal(params.request_id, requests[0]);
    await says(page, "答复已生效");
    return { params };
  },
  async pagination() {
    return {
      requests: await deepPages(false),
      approvals: await deepPages(true),
    };
  },
  async approver() {
    const page = await open(tokens.approver);
    await card(page, "退款 4,000 CNY").waitFor();
    await shot(page, "approvals");
    const dialog = await decide(page, "退款 4,000 CNY", "批准");
    await shot(page, "approve");
    await dialog.getByRole("button", { name: "确认批准" }).click();
    await says(page, "已批准 退款 4,000 CNY");
    // The next questions come by themselves, once the bank has confirmed the one before.
    await approve(page, "退款 6,000 CNY");
    await approve(page, "释放预留 1 CNY");
    await page.getByText("现在没有等您处理的事项").waitFor();
    if (await page.getByRole("alert").count()) throw Error("an error is shown");
    return { approved: 3 };
  },

  async operator() {
    const page = await open(tokens.admin);
    await page.getByRole("button", { name: requests[0] }).waitFor();
    await shot(page, "attention");
    await page.getByRole("button", { name: requests[0] }).click();
    await page.getByText("逆向操作被拒绝或已过期").first().waitFor();
    await shot(page, "stalled");
    await page.getByRole("button", { name: "重新登记一笔退回…" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("数量").fill("4000");
    await dialog.getByLabel("原因").fill("银行确认可以分两笔退");
    await shot(page, "replace");
    await dialog.getByRole("button", { name: "登记退回" }).click();
    await says(page, "重新登记一笔退回");
    await others.approve(tokens.approver, requests[0]);
    // The rest of the money is the next question, and the page shows it without a reload. Before
    // the first refund is confirmed the question is a different one.
    await page.getByText("6,000 CNY", { exact: true }).first().waitFor();
    await page.getByText("按残留金额结案（收款）").waitFor();
    await page.getByRole("button", { name: "按残留金额结案…" }).click();
    await dialog.getByLabel("数量").fill("6000");
    await dialog.getByLabel("残留责任人").fill("财务 王");
    await dialog.getByLabel("原因").fill("客户同意抵扣下一单");
    await shot(page, "residual");
    await dialog.getByRole("button", { name: "确认残留" }).click();
    await says(page, "按残留金额结案");
    await page.getByText("由审批人在“待审批”中批准").waitFor();
    await others.approve(tokens.approver, requests[0]);
    await page.getByText("残留结案：6,000 CNY，责任人 财务 王").waitFor();
    await shot(page, "settled");
    await page.getByRole("button", { name: "服务状态" }).click();
    await page.getByText("可以执行", { exact: true }).waitFor();
    await shot(page, "state");
    await page.getByRole("button", { name: "暂停受理…" }).click();
    await dialog.getByLabel("原因").fill("银行夜间维护");
    await dialog.getByRole("button", { name: "确认暂停" }).click();
    await page.getByText("原因：银行夜间维护").waitFor();
    const { refused } = await rpc(tokens.requester, "service.submit", {
      ...scope,
      request_key: crypto.randomUUID(),
      input: {},
    });
    if (refused !== "service_paused") throw Error("not paused: " + refused);
    return { settled: requests[0] };
  },

  async decisions() {
    const [first, second] = requests;
    const page = await open(tokens.approver);
    const refund = "退款 4,000 CNY";
    let dialog = await decide(page, refund, "拒绝", first);
    await dialog.getByLabel("拒绝原因").fill("金额与申请不符");
    await shot(page, "reject");
    await dialog.getByRole("button", { name: "确认拒绝" }).click();
    await says(page, "已拒绝 " + refund);

    dialog = await decide(page, refund, "批准", second);
    await others.approve(tokens.deputy, second);
    await others.revoke("deputy");
    await dialog.getByRole("button", { name: "确认批准" }).click();
    await dialog.getByText("内容在此期间已经变化").waitFor();
    await dialog.getByText("批准人已失去审批权限").waitFor();
    await shot(page, "changed");
    await dialog.getByRole("button", { name: "返回" }).click();
    await card(page, refund).getByText("批准人已失去审批权限").waitFor();
    await shot(page, "again");

    // Whoever placed the order is offered nothing, and is refused if he asks anyway.
    const owner = await open(tokens.owner);
    await owner.getByText("现在没有等您处理的事项").waitFor();
    const [item] = (
      await rpc(tokens.approver, "service.approvals", {
        ...scope,
        request_id: second,
      })
    ).items;
    const { refused } = await rpc(tokens.owner, "service.transaction", {
      request_id: second,
      action: {
        op: "command",
        command_id: crypto.randomUUID(),
        command: {
          kind: "approve",
          key: item.key,
          digest: item.digest,
          until: item.valid_until,
        },
      },
    });
    if (refused !== "denied") throw Error("the owner could approve");

    await approve(page, refund);
    await others.revoke("approver");
    const since = Date.now();
    await page.getByText("权限已被收回").waitFor();
    const cleared = Date.now() - since;
    if (await page.getByRole("article").count()) throw Error("still shown");
    if (cleared > 3000) throw Error("shown for " + cleared + " ms");
    return { cleared_ms: cleared };
  },

  async dropped() {
    const page = await open(tokens.approver);
    let lost = 0;
    // The Control carries the command out, only its answer does not arrive.
    await page.route("**/rpc", async (route) => {
      const { method } = route.request().postDataJSON();
      if (method !== "service.transaction") return route.fallback();
      if (lost++) return route.fallback();
      await route.fetch();
      return route.abort("connectionreset");
    });
    const refund = "退款 4,000 CNY";
    const dialog = await decide(page, refund, "批准");
    await dialog.getByRole("button", { name: "确认批准" }).click();
    await page.getByText("结果未知").waitFor();
    await shot(page, "unknown");
    await page.getByRole("button", { name: "再次提交同一操作" }).click();
    await says(page, "已批准 " + refund);
    if (lost !== 2) throw Error("the command was not sent twice");

    const other = await open(tokens.approver);
    const rest = "退款 6,000 CNY";
    const asked = [await decide(page, rest, "批准")];
    asked.push(await decide(other, rest, "批准"));
    await Promise.all(
      asked.map((one) => one.getByRole("button", { name: "确认批准" }).click()),
    );
    const answers = await Promise.all(
      [page, other].map(async (tab) => {
        const seen = tab.getByText(/已批准 退款 6,000|已经不再等待您的决定/);
        return (await seen.first().textContent()).slice(0, 40);
      }),
    );
    return { lost: 1, answers };
  },
};

try {
  const seen = await scenes[scene]();
  if (broken.length) throw Error("the page complained: " + broken.join("; "));
  console.log(JSON.stringify(seen));
} catch (error) {
  if (broken.length) console.error(broken);
  for (const [n, context] of browser.contexts().entries())
    for (const page of context.pages())
      await page.screenshot({
        path: `${out}/failed-${scene}-${n}.png`,
        fullPage: true,
      });
  throw error;
} finally {
  await browser.close();
}
