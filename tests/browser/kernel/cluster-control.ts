// A Control for the page tests: it answers in the shape of the real one, keeps what the test puts
// into it and records every call. The real cluster is tested in tests/entrypoints/runtime_desk.py.
import { randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";
import { expect, type Page, type Route } from "@playwright/test";

type Row = Record<string, any>;
type Reply = Row | ((params: Row, route: Route) => Row | Promise<Row | void>);

export const scope = { project_id: "demo", service: "reports", version: 2 };
const base = "https://control.test";

export const refuse = (code: string, status = 400, extra: Row = {}) => ({
  status,
  json: { error: { data: { code, ...extra } } },
});

export class Control {
  token = randomUUID();
  calls: { method: string; params: Row }[] = [];
  addresses: string[] = [];
  approvals: Row[] = [];
  replies: Record<string, Reply> = {};
  cursor = 10;
  denied = false;
  offline = false;
  private waiting: (() => void)[] = [];

  constructor(
    readonly page: Page,
    readonly role: string,
    readonly path = "",
  ) {}

  /** Something happened, so whoever follows the feed hears of it. */
  ring() {
    this.cursor++;
    for (const wake of this.waiting.splice(0)) wake();
  }

  sent(method: string) {
    return this.calls.filter((call) => call.method === method);
  }

  private async feed(route: Route, url: URL) {
    const from = Number(url.searchParams.get("cursor"));
    if (this.cursor === from)
      await new Promise<void>((resolve) => this.waiting.push(resolve));
    if (this.offline) return route.abort();
    if (this.denied) return route.fulfill(refuse("denied", 403));
    return route.fulfill({ json: { items: [], next_cursor: this.cursor } });
  }

  private async rpc(route: Route) {
    if (this.offline) return route.abort();
    const { method, params } = route.request().postDataJSON() as Row;
    this.calls.push({ method, params });
    if (this.denied) return route.fulfill(refuse("denied", 403));
    if (method !== "service.transaction") expect(params).toMatchObject(scope);
    let result: Row | void;
    const reply = this.replies[method];
    if (typeof reply === "function") result = await reply(params, route);
    else if (reply) result = reply;
    else if (method === "service.approvals") result = this.list(params);
    else throw new Error("Unexpected call " + method);
    if (result === undefined) return;
    return route.fulfill({ json: { jsonrpc: "2.0", id: 1, result } });
  }

  private list(params: Row) {
    const from = Number(params.cursor ?? 0);
    const limit = Number(params.limit ?? 50);
    const items = params.request_id
      ? this.approvals.filter((i) => i.request_id === params.request_id)
      : this.approvals.slice(from, from + limit);
    const more = !params.request_id && from + limit < this.approvals.length;
    return this.about({
      items,
      next_cursor: more ? String(from + limit) : null,
    });
  }

  about(answer: Row) {
    return {
      ...answer,
      actor: { principal: "zhang", role: this.role, expires_at: null },
      feed_cursor: this.cursor,
      at: Date.UTC(2026, 11, 28, 4),
    };
  }

  async open() {
    await this.page.route(base + "/**", async (route) => {
      const url = new URL(route.request().url());
      this.addresses.push(url.href);
      const inside = url.pathname.slice(this.path.length);
      if (!url.pathname.startsWith(this.path)) return route.abort();
      if (/^\/(cluster\.html|assets\/[\w.-]+)$/.test(inside))
        return route.fulfill({
          path: fileURLToPath(
            new URL("../../../web/dist/core" + inside, import.meta.url),
          ),
        });
      expect(route.request().headers().authorization).toBe(
        "Bearer " + this.token,
      );
      if (inside === "/service/feed") return this.feed(route, url);
      expect(inside).toBe("/rpc");
      return this.rpc(route);
    });
    await this.page.goto(base + this.path + "/cluster.html");
    await this.login();
  }

  async login() {
    const { page } = this;
    await page.getByLabel("项目").fill(scope.project_id);
    await page.getByLabel("服务", { exact: true }).fill(scope.service);
    await page.getByLabel("服务版本").fill(String(scope.version));
    await page.getByLabel("访问令牌").fill(this.token);
    await page.getByRole("button", { name: "进入工作台" }).click();
  }
}

/** A refund that waits for its approval. */
export function refund(n: number, more: Row = {}): Row {
  return {
    kind: "transaction",
    request_id: `request-${n}`,
    key: `key-${n}`,
    version: `version-${n}`,
    digest: `${n}`.repeat(64),
    revision: 1,
    attempt: 0,
    action: "refund",
    name: "charge",
    subject: `order-${n}`,
    team: "order-team",
    direction: "reverse",
    units: 4000 + n,
    currency: "CNY",
    target: { name: "bank", merchant: "m-1", account: "a-1", recipient: null },
    original: {
      receipt: "bank-77",
      units: 10000,
      currency: "CNY",
      returned: 0,
      request_id: `request-${n}`,
    },
    payload: { order: `order-${n}` },
    attempts_left: 3,
    valid_until: Date.UTC(2026, 11, 29),
    since: Date.UTC(2026, 11, 28, 3),
    asked_by: "li",
    earlier: [],
    replaces: [],
    blocked: null,
    decisions: ["approve", "reject"],
    ...more,
  };
}

/** A request that stands still because its refund was refused. */
export function stopped(more: Row = {}): Row {
  const operation = {
    key: "charge-1",
    name: "charge",
    action: "charge",
    target: "bank",
    units: 10000,
    currency: "CNY",
    applied: 10000,
    residual: 600,
    settled: false,
    stage: "applied",
    attempt: 1,
    revision: 9,
    receipt: "bank-77",
    audit: { evidence: [], history: [], probes: 0 },
  };
  return {
    request: {
      request_id: "request-1",
      status: "cancelling",
      revision: 30,
      service: "reports",
      version: 2,
      owner: "li",
      responsible: "counterparty",
      since: Date.UTC(2026, 11, 28, 3),
      created_at: Date.UTC(2026, 11, 28, 1),
      handling: {
        code: "undo_refused",
        message: "逆向操作被拒绝或已过期",
        actions: [],
      },
      files: [],
    },
    operations: [operation],
    actions: [
      {
        action: "accept_residual",
        method: "service.resolve",
        key: "charge-1",
        currency: "CNY",
        inputs: [
          { name: "units", type: "integer", exact: 600 },
          { name: "responsible", type: "text" },
          { name: "reason", type: "text" },
        ],
      },
    ],
    elsewhere: [],
    own_request: false,
    ...more,
  };
}
