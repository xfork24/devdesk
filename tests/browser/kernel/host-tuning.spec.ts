import { test, expect } from "../support/kernel";

test("Host 启动参数独立保存，刷新保留待重启值，旧草稿不能覆盖新版本", async ({
  page,
  kernel,
}) => {
  await page.goto("/");
  await page.getByRole("button", { name: "设置", exact: true }).click();
  const panel = page.getByRole("region", { name: "Host 并发与资源" });
  const submit = panel.getByRole("button", { name: "保存启动参数" });
  const services = panel.getByLabel("领域服务总并发");
  await expect(panel.getByRole("spinbutton")).toHaveCount(13);
  const [bounds, first, save] = await Promise.all([
    panel.boundingBox(),
    panel.getByLabel("项目读连接").boundingBox(),
    submit.boundingBox(),
  ]);
  expect(first!.x - bounds!.x).toBeGreaterThanOrEqual(16);
  expect(first!.width).toBeLessThanOrEqual(160);
  expect(
    bounds!.x + bounds!.width - save!.x - save!.width,
  ).toBeGreaterThanOrEqual(16);
  expect(
    bounds!.y + bounds!.height - save!.y - save!.height,
  ).toBeGreaterThanOrEqual(16);
  await expect(submit).toBeDisabled();
  const initial = (await kernel.rpc("query.settings")).result!;
  const original = (initial.host_tuning as { active: Record<string, number> })
    .active;
  const next = original.service_slots === 12 ? 13 : 12;
  await panel.getByLabel("每包每入口保留数").fill("1000");
  await expect(panel.getByRole("alert")).toContainText("不能超过");
  await expect(submit).toBeDisabled();
  await panel.getByRole("button", { name: "填入推荐值" }).click();
  await expect(services).toHaveValue("8");
  await services.fill(String(next));
  await submit.click();
  await expect(panel.getByRole("status")).toContainText("启动参数已保存");
  await expect(panel).toContainText("项待重启");
  await page.reload();
  await expect(services).toHaveValue(String(next));
  const settings = (await kernel.rpc("query.settings")).result!;
  expect(settings.host_tuning).toMatchObject({
    active: original,
    saved: { service_slots: next },
  });
  await services.fill("15");
  const reply = await kernel.rpc("settings.update", {
    command_id: crypto.randomUUID(),
    preconditions: (settings.versions as { resource: { id: string } }[]).filter(
      (v) => v.resource.id === "host_tuning",
    ),
    payload: { host_tuning: { ...original, service_slots: 11 } },
  });
  expect(reply.error).toBeUndefined();
  if (await submit.isEnabled()) await submit.click();
  await expect(panel.getByRole("alert").first()).toContainText(
    /草稿|冲突|revision_conflict|版本/,
  );
  await expect(services).toHaveValue("15");
  await panel.getByRole("button", { name: "重新载入已存值" }).click();
  await expect(services).toHaveValue("11");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect
    .poll(() => panel.evaluate((el) => el.scrollWidth <= el.clientWidth + 1))
    .toBe(true);
});
