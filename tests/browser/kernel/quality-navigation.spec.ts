import { writeFileSync } from "node:fs";
import { expect, test } from "../support/kernel";

const output = process.env.DEVDESK_QUALITY_NAVIGATION;

test("measure painted controls on the basic workbench", async ({ page }) => {
  test.skip(!output, "quality pilot performance entry");
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "工作台导航" });
  const routes = [
    {
      action: "流程与规范",
      ready: "DevDesk 基础测试流程",
      scope: "工作流程管理",
    },
    { action: "设置", ready: "保存额度", scope: "" },
  ];
  const samples: Record<string, number[]> = Object.fromEntries(
    routes.map(({ action }) => [action, []]),
  );
  const started = Date.now();
  for (let iteration = 0; iteration < 32; iteration++) {
    for (const { action, ready, scope } of routes) {
      const button = nav.getByRole("button", { name: action, exact: true });
      await button.evaluate(
        (entry, { ready, scope }) => {
          const measure = "quality-workbench-ready";
          performance.clearMeasures(measure);
          entry.addEventListener(
            "click",
            () => {
              const start = performance.now();
              function paint() {
                const root = scope
                  ? document.querySelector(`[aria-label="${scope}"]`)
                  : document;
                const control = Array.from(
                  root?.querySelectorAll("button") ?? [],
                ).find(
                  (candidate) =>
                    candidate.textContent?.trim().startsWith(ready) &&
                    candidate.getClientRects().length > 0,
                );
                if (
                  control &&
                  getComputedStyle(control).visibility === "visible"
                ) {
                  requestAnimationFrame(() => {
                    performance.measure(measure, {
                      start,
                      end: performance.now(),
                    });
                  });
                } else if (performance.now() - start < 10000) {
                  requestAnimationFrame(paint);
                }
              }
              requestAnimationFrame(paint);
            },
            { capture: true, once: true },
          );
        },
        { ready, scope },
      );
      await button.click();
      await page.waitForFunction(
        () =>
          performance.getEntriesByName("quality-workbench-ready").length === 1,
      );
      const duration = await page.evaluate(
        () =>
          performance.getEntriesByName("quality-workbench-ready")[0]!.duration,
      );
      if (iteration >= 2) samples[action]!.push(duration);
    }
  }
  const elapsedSeconds = (Date.now() - started) / 1000;
  const summary = Object.fromEntries(
    Object.entries(samples).map(([action, values]) => {
      const sorted = [...values].sort((a, b) => a - b);
      const percentile = (p: number) =>
        sorted[Math.ceil(p * sorted.length) - 1];
      return [
        action,
        {
          count: sorted.length,
          p50Ms: percentile(0.5),
          p95Ms: percentile(0.95),
          p99Ms: percentile(0.99),
        },
      ];
    }),
  );
  writeFileSync(
    output!,
    JSON.stringify(
      { samples, summary, elapsedSeconds, failures: 0, warmupsPerRoute: 2 },
      null,
      2,
    ),
  );
  for (const result of Object.values(summary)) {
    expect(result.count).toBe(30);
    expect(result.p95Ms).toBeLessThanOrEqual(200);
  }
});
