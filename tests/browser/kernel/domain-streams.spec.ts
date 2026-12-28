import { expect, test } from "../support/kernel";
import { intakePackage } from "../support/artifacts";

test.use({
  forceDomainIframe: true,
  offlineDocker: true,
  domainPackages: [intakePackage],
});

test("iframe 的第五条订阅明确关闭，释放一个名额后可重新申请", async ({
  page,
}) => {
  await page.goto("/?domain=intake-register");
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByRole("button", { name: "检查订阅上限" }).click();
  await expect(frame.getByText("第 5 条已拒绝，释放后可订阅")).toBeVisible();
});
