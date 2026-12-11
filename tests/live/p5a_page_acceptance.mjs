// Inspect the exact proposed commit in a browser at the two acceptance viewports.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(
  new URL("../../web/package.json", import.meta.url),
);
const { chromium } = require("@playwright/test");
const [repository, revision, expectedTitle, output] = process.argv.slice(2);
assert.match(revision, /^[a-f0-9]{40}$/);
const html = execFileSync(
  "git",
  ["-C", repository, "show", `${revision}:index.html`],
  {
    encoding: "utf8",
  },
);
const browser = await chromium.launch({ headless: true });
const browserVersion = browser.version();
const observations = [];
try {
  for (const width of [320, 1280]) {
    const page = await browser.newPage({ viewport: { width, height: 800 } });
    const networkRequests = [];
    await page.route(/^https?:/, (route) => {
      networkRequests.push(route.request().url());
      return route.abort();
    });
    await page.setContent(html);
    const heading = page.locator("main > h1");
    const introduction = page.locator("main > h1 + p#welcome-intro");
    assert.equal(await page.title(), expectedTitle);
    assert.equal(await page.locator("html").getAttribute("lang"), "zh-CN");
    assert.equal(await heading.textContent(), "欢迎！");
    assert.equal(await page.locator("#welcome-intro").count(), 1);
    assert.equal(await introduction.isVisible(), true);
    assert.equal(
      await introduction.textContent(),
      "这是 DevDesk 的软件交付验收页面。",
    );
    const pageWidth = await page.evaluate(
      () => document.documentElement.scrollWidth,
    );
    assert.ok(pageWidth <= width, `Horizontal overflow at ${width}px`);
    assert.equal(await page.locator("script").count(), 0);
    assert.deepEqual(networkRequests, []);
    observations.push({
      width,
      pageWidth,
      externalRequests: networkRequests.length,
    });
    await page.close();
  }
} finally {
  await browser.close();
}
writeFileSync(
  output,
  JSON.stringify(
    { revision, expectedTitle, browserVersion, observations },
    null,
    2,
  ) + "\n",
);
