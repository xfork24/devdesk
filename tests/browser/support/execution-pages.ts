import { expect, test, type Page } from "@playwright/test";

export async function captureWorkbench(page: Page, name: string) {
  if (!process.env.DEVDESK_CAPTURE_WORKFLOW_PAGES) return;
  const previous = page.viewportSize();
  try {
    for (const [width, height] of [
      [1440, 1000],
      [390, 844],
    ]) {
      await page.setViewportSize({ width, height });
      const iframe = page.locator("iframe.domain-sandbox-frame");
      const frame = (await iframe.count())
        ? (await (await iframe.elementHandle())?.contentFrame())!
        : page.mainFrame();
      await frame.evaluate(async () => {
        await document.fonts.ready;
        window.scrollTo(0, 0);
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        );
      });
      if (width === 390) {
        const focus =
          name.includes("material") || name.includes("records")
            ? ".wf-reading-layout, .sd-reading-layout"
            : name.includes("discussion")
              ? ".conversation-panel"
              : name.includes("overview")
                ? ".wf-tabs, .sd-detail-tabs"
                : "main";
        if (frame !== page.mainFrame())
          await iframe.evaluate((element) =>
            element.scrollIntoView({ block: "start" }),
          );
        await frame
          .locator(focus)
          .filter({ visible: true })
          .first()
          .evaluate((element) => element.scrollIntoView({ block: "start" }));
      }
      await page.screenshot({
        path: test
          .info()
          .outputPath(name + (width === 390 ? "-mobile" : "") + ".png"),
      });
      expect(
        await frame.evaluate(
          () => document.documentElement.scrollWidth - innerWidth,
        ),
        name + " page overflow",
      ).toBeLessThanOrEqual(1);
    }
  } finally {
    if (previous) await page.setViewportSize(previous);
  }
}
