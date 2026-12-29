import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures";

const AUTHORIZATION = "https://claude.ai/oauth/authorize?fixture=login";
type Reply = { result: unknown } | { error: object };

async function fixture(
  page: Page,
  answer: (method: string, params: Record<string, string>) => Reply | undefined,
) {
  const calls: { method: string; params: Record<string, string> }[] = [];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    const reply = answer(call.method, call.params);
    if (!reply) return route.fallback();
    calls.push({ method: call.method, params: call.params });
    await route.fulfill({ json: { jsonrpc: "2.0", id: call.id, ...reply } });
  });
  return calls;
}

test("Claude 网页登录打开官方授权页，提交授权码后显示账户", async ({
  page,
  context,
}, info) => {
  await context.route("https://claude.ai/**", (route) =>
    route.fulfill({
      body: "Official authorization fixture",
      contentType: "text/html",
    }),
  );
  let accepted = false;
  const calls = await fixture(page, (method) => {
    if (method === "claude_code.auth.status")
      return { result: { authenticated: false, pending: false } };
    if (method === "claude_code.auth.start")
      return { result: { loginId: "login-1", authUrl: AUTHORIZATION } };
    if (method !== "claude_code.auth.submit") return undefined;
    return accepted
      ? {
          result: {
            authenticated: true,
            pending: false,
            account: {
              email: "operator@example.com",
              subscription_type: "max",
            },
          },
        }
      : {
          error: {
            message: "官方登录没有完成，请重新开始网页登录",
            data: { code: "authentication_failed" },
          },
        };
  });
  await page.goto("/?tab=settings");
  const start = page.getByRole("button", { name: "Claude 网页登录" });
  const code = page.getByLabel("Claude 授权码");
  const submit = page.getByRole("button", { name: "提交授权码" });
  await expect(page.getByText("尚未登录 Claude 账户")).toBeVisible();
  await expect(code).toHaveCount(0);

  const opened = page.waitForEvent("popup");
  await start.click();
  await expect(await opened).toHaveURL(AUTHORIZATION);
  await expect(
    page.getByRole("link", { name: "打开 Claude 官方授权网页" }),
  ).toHaveAttribute("href", AUTHORIZATION);
  await expect(submit).toBeDisabled();
  await code.fill("wrong#state");
  await submit.click();
  // The CLI takes one code, so a rejected one ends this login.
  await expect(page.getByText(/官方登录没有完成/).first()).toBeVisible();
  await expect(code).toHaveCount(0);

  accepted = true;
  await start.click();
  await expect(code).toHaveValue("");
  await code.fill(" right#state ");
  await page.screenshot({ path: info.outputPath("claude-login.png") });
  await submit.click();
  await expect(
    page.getByText("当前账户：operator@example.com · max"),
  ).toBeVisible();
  await expect(code).toHaveCount(0);
  expect(
    calls.filter((call) => call.method === "claude_code.auth.submit"),
  ).toMatchObject([
    { params: { login_id: "login-1", code: "wrong#state" } },
    { params: { login_id: "login-1", code: "right#state" } },
  ]);
});

test("刷新后恢复待完成的 Claude 登录，取消指向原登录；非官方地址不显示", async ({
  page,
}) => {
  let authUrl = AUTHORIZATION;
  const calls = await fixture(page, (method) => {
    if (method === "claude_code.auth.status")
      return {
        result: {
          authenticated: false,
          pending: true,
          pending_login: { loginId: "pending-original", authUrl },
        },
      };
    return method === "claude_code.auth.cancel"
      ? { result: { cancelled: true } }
      : undefined;
  });
  await page.goto("/?tab=settings");
  const link = page.getByRole("link", { name: "打开 Claude 官方授权网页" });
  await expect(link).toHaveAttribute("href", AUTHORIZATION);
  await page.getByRole("button", { name: "取消 Claude 登录" }).click();
  await expect(link).toHaveCount(0);
  expect(
    calls.find((call) => call.method === "claude_code.auth.cancel")?.params,
  ).toMatchObject({ login_id: "pending-original" });

  authUrl = "https://claude.ai.example.com/oauth/authorize";
  await page.reload();
  await expect(page.getByText("尚未登录 Claude 账户")).toBeVisible();
  await expect(link).toHaveCount(0);
});
