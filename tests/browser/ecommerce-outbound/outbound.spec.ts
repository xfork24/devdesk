import type { Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { softwarePackage } from "../support/artifacts";
import { test as kernelTest, expect } from "../support/kernel";

const repo = resolve(fileURLToPath(new URL("../../..", import.meta.url)));
const ecommercePackage = resolve(repo, "target/web/ecommerce-outbound.zip");

// Only ecommerce-outbound is installed; software-development is NOT installed.
const test = kernelTest.extend({
  domainPackages: [ecommercePackage],
  trustedInlinePackages: true,
});

async function openResourceForm(page: Page, label: string) {
  await page.getByRole("tab", { name: label, exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: label, exact: true });
  await panel
    .getByRole("button", { name: `新增${label}`, exact: true })
    .click();
  return panel.getByRole("form", { name: `新增${label}`, exact: true });
}

async function addDefaultResource(page: Page, label: string) {
  const form = await openResourceForm(page, label);
  await form.getByRole("button", { name: `新增${label}`, exact: true }).click();
  await expect(
    page
      .getByRole("tabpanel", { name: label, exact: true })
      .getByRole("status"),
  ).toContainText(`已保存${label}`);
}

kernelTest(
  "批量审阅领域 ZIP 时坏包不影响其他文件，安装需要逐项确认",
  async ({ page }) => {
    await page.goto("/?view=packages");
    const picker = page.getByLabel("领域 ZIP");
    await picker.setInputFiles([
      {
        name: "ecommerce-outbound.zip",
        mimeType: "application/zip",
        buffer: readFileSync(ecommercePackage),
      },
      {
        name: "invalid.zip",
        mimeType: "application/zip",
        buffer: Buffer.from("not a ZIP"),
      },
      {
        name: "software-development.zip",
        mimeType: "application/zip",
        buffer: readFileSync(softwarePackage),
      },
    ]);
    await page.getByRole("button", { name: "审阅权限", exact: true }).click();
    await expect(
      page.getByRole("alert", { name: "审阅失败的文件" }),
    ).toContainText("invalid.zip");
    const installed = page.getByRole("list", { name: "已安装的领域包" });
    await expect(installed.locator(".domain-package-row")).toHaveCount(0);
    for (const id of ["ecommerce-outbound", "software-development"]) {
      await page
        .getByRole("article", { name: new RegExp(`^审阅 ${id} `) })
        .getByRole("button", { name: "确认安装" })
        .click();
    }
    await expect(installed.locator(".domain-package-row")).toHaveCount(2);
    await expect(installed).toContainText("ecommerce-outbound");
    await expect(installed).toContainText("software-development");
    await expect(page.locator(".domain-management-summary")).toContainText(
      /已激活\s*0\s*个领域/,
    );
    await page.reload();
    await expect(installed.locator(".domain-package-row")).toHaveCount(2);
  },
);

test("忙碌的领域仍可与其他领域共存，强制操作只针对该领域", async ({
  page,
  kernel,
}) => {
  const installed = await kernel.rpc("domain.install", {
    archive: kernel
      .packageBytes(readFileSync(softwarePackage))
      .toString("base64"),
  });
  expect(installed.error).toBeUndefined();
  const initial = (await kernel.rpc("query.domain.active")).result!;
  const digest = (initial.active as { digest: string }).digest;
  const title = "正在处理订单的华东店";
  await page.goto("/");
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称").fill(title);
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await page.getByRole("heading", { name: "新建订单", exact: true }).click();
  const saving = page.waitForResponse(
    (response) =>
      response.request().postDataJSON()?.method === "domain.entity.put",
  );
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  const saved = await (await saving).json();
  expect(saved.error).toBeUndefined();
  const order = saved.result;
  const started = await kernel.rpc("domain.workflow.start", {
    epoch: initial.epoch,
    project_id: order.project_id,
    entity_id: order.id,
    expected_revision: order.revision,
    command_id: crypto.randomUUID(),
    workflow_ref: "ecommerce-outbound.workflow-order-placement:3",
    mode: "manual",
  });
  expect(started.error).toBeUndefined();
  const blockedRemoval = await kernel.rpc("domain.project.remove", {
    epoch: initial.epoch,
    project_id: order.project_id,
    command_id: crypto.randomUUID(),
  });
  expect(blockedRemoval.error).toMatchObject({
    data: { code: "domain_busy" },
    message: `请先结束项目「${title}」的在途领域工作流或核对仓库操作`,
  });

  const openPackages = () =>
    page.getByRole("button", { name: "领域管理", exact: true }).click();
  await openPackages();
  const list = page.getByRole("list", { name: "已安装的领域包" });
  const commerce = list.getByRole("listitem", { name: /^ecommerce-outbound / });
  const software = list.getByRole("listitem", {
    name: /^software-development /,
  });
  const forceCommerce = commerce.getByRole("checkbox", { name: "强制" });
  const forceSoftware = software.getByRole("checkbox", { name: "强制" });
  const activateSoftware = software.getByRole("button", { name: "激活" });
  const unloadCommerce = commerce.getByRole("button", { name: "卸载" });
  const deleteCommerce = commerce.getByRole("button", { name: "删除" });
  const error = page.getByRole("alert");
  await expect(forceCommerce).not.toBeChecked();
  await expect(deleteCommerce).toBeDisabled();
  await activateSoftware.click();
  await expect(page.getByRole("heading", { name: "工作总览" })).toBeVisible();

  await openPackages();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*2\s*个领域/,
  );
  await commerce.getByRole("button", { name: "打开" }).click();
  await expect(page.getByRole("heading", { name: "履约工作台" })).toBeVisible();
  const active = (await kernel.rpc("query.domain.active")).result!;
  const workflow = await kernel.rpc("query.domain.workflow", {
    domain_id: "ecommerce-outbound",
    epoch: active.epoch,
    project_id: order.project_id,
    execution_id: started.result?.execution_id,
  });
  expect(workflow.result?.runtime).toMatchObject({ status: "queued" });
  const stale = await kernel.rpc("domain.deactivate", {
    digest,
    epoch: Number(initial.epoch) - 1,
    force: true,
  });
  expect(stale.error).toMatchObject({
    data: { code: "domain_epoch_conflict" },
  });
  const invalid = await kernel.rpc("domain.deactivate", {
    digest,
    epoch: active.epoch,
    force: "true",
  });
  expect(invalid.error).toMatchObject({ data: { code: "invalid_params" } });

  await openPackages();
  await unloadCommerce.click();
  await expect(error).toContainText(`domain_busy · 请先结束项目「${title}」`);
  await forceCommerce.check();
  await expect(forceSoftware).not.toBeChecked();
  await unloadCommerce.click();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*1\s*个领域/,
  );
  await expect(commerce).toBeVisible();
  await expect(forceCommerce).not.toBeChecked();

  await commerce.getByRole("button", { name: "激活" }).click();
  await expect(page.getByRole("heading", { name: "履约工作台" })).toBeVisible();
  await openPackages();
  await expect(deleteCommerce).toBeDisabled();
  await forceCommerce.check();
  page.once("dialog", (dialog) => dialog.accept());
  await deleteCommerce.click();
  await expect(commerce).toHaveCount(0);
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*1\s*个领域/,
  );
  const reinstalled = await kernel.rpc("domain.install", {
    archive: kernel
      .packageBytes(readFileSync(ecommercePackage))
      .toString("base64"),
  });
  expect(reinstalled.result?.digest).toBe(digest);
  const empty = (await kernel.rpc("query.domain.active")).result!;
  const restored = await kernel.rpc("domain.activate", {
    digest,
    epoch: empty.epoch,
  });
  expect(restored.error).toBeUndefined();
  const preserved = await kernel.rpc("query.domain.workflow", {
    domain_id: "ecommerce-outbound",
    epoch: restored.result?.epoch,
    project_id: order.project_id,
    execution_id: started.result?.execution_id,
  });
  expect(preserved.result?.runtime).toMatchObject({ status: "queued" });
});

test("电商侧栏统一导航样式，调整宽度后仍可创建店铺项目", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 850, height: 900 });
  await page.goto("/");
  const navigation = page.getByRole("navigation", { name: "电商出库导航" });
  await expect(navigation.getByRole("button")).toHaveText([
    "履约工作台",
    "履约设置",
  ]);
  const coreLink = page
    .getByRole("navigation", { name: "工作台导航", exact: true })
    .getByRole("button", { name: "基础组件", exact: true });
  const navigationColor = await coreLink.evaluate(
    (button) => getComputedStyle(button).color,
  );
  for (const name of ["履约工作台", "履约设置"]) {
    const item = navigation.getByRole("button", { name, exact: true });
    await expect(item.locator("svg")).toBeVisible();
    await expect(item).toHaveCSS("color", navigationColor);
    await expect(item).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  }

  const sidebar = page.locator(".sidebar");
  const start = sidebar.getByRole("button", {
    name: "新建店铺项目",
    exact: true,
  });
  const selector = sidebar.getByRole("combobox", { name: "当前项目" });
  await expect(start).toBeInViewport({ ratio: 1 });
  await expect(selector).toBeInViewport({ ratio: 1 });
  const selectorBox = (await selector.boundingBox())!;
  expect(selectorBox.x + selectorBox.width).toBeLessThan(
    (await start.boundingBox())!.x,
  );

  const separator = page.getByRole("separator", { name: "调整侧栏宽度" });
  const { x, y, width } = (await separator.boundingBox())!;
  const original = (await sidebar.boundingBox())!.width;
  await page.mouse.move(x + width / 2, y + 200);
  await page.mouse.down();
  await page.mouse.move(x + width / 2 + 80, y + 200, { steps: 4 });
  await page.mouse.up();
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );
  expect((await sidebar.boundingBox())!.width).toBe(original + 80);
  expect((await page.locator(".main").boundingBox())!.x).toBe(original + 80);
  await navigation
    .getByRole("button", { name: "履约工作台", exact: true })
    .click();
  await expect(page.getByRole("heading", { name: "履约工作台" })).toBeVisible();
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );
  await separator.press("ArrowLeft");
  await expect
    .poll(async () => (await sidebar.boundingBox())!.width)
    .toBeLessThan(original + 80);
  await separator.press("ArrowRight");
  await expect(separator).toHaveAttribute(
    "aria-valuenow",
    String(original + 80),
  );

  await separator.press("Home");
  const minimum = (await separator.getAttribute("aria-valuemin"))!;
  await expect(separator).toHaveAttribute("aria-valuenow", minimum);
  await expect(start).toBeInViewport({ ratio: 1 });
  await start.click();
  const title = sidebar.getByRole("textbox", { name: "店铺项目名称" });
  const submit = sidebar.getByRole("button", { name: "创建", exact: true });
  const cancel = sidebar.getByRole("button", { name: "取消", exact: true });
  await expect(title).toBeVisible();
  const submitBox = (await submit.boundingBox())!;
  const cancelBox = (await cancel.boundingBox())!;
  expect(submitBox.x + submitBox.width).toBeLessThan(cancelBox.x);
  await submit.click();
  await expect(sidebar.getByRole("alert")).toHaveText("请输入店铺项目名称");
  await cancel.click();
  await expect(title).toHaveCount(0);

  await start.click();
  const shopName = "华东旗舰店杭州滨江仓及上海配送中心";
  await title.fill(shopName);
  await sidebar.screenshot({
    path: info.outputPath("shop-project-sidebar.png"),
  });
  await submit.click();
  await expect(selector.locator("option:checked")).toHaveText(shopName);
  const selectedBox = (await selector.boundingBox())!;
  expect(selectedBox.x + selectedBox.width).toBeLessThan(
    (await start.boundingBox())!.x,
  );
  await page.reload();
  await expect(selector.locator("option:checked")).toHaveText(shopName);

  await page.setViewportSize({ width: 390, height: 850 });
  await expect(start).toBeInViewport({ ratio: 1 });
  await start.click();
  await expect(submit).toBeInViewport({ ratio: 1 });
  await expect(cancel).toBeInViewport({ ratio: 1 });
  await cancel.click();
  await expect(start).toBeVisible();
});

test("履约工作台取消后可重新发起、卸载领域与移除项目", async ({
  page,
  kernel,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));

  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "履约工作台", exact: true }),
  ).toBeVisible();

  // Reverse verification: no GitHub/repository/branch/PR prompts on empty state
  const emptyText = await page.locator("main").innerText();
  for (const forbidden of ["GitHub", "代码仓库", "分支队列", "Pull Request"]) {
    expect(emptyText).not.toContain(forbidden);
  }

  // Create title-only shop project (no repository connection)
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称", { exact: true }).fill("华东自营店");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "新建订单", exact: true }),
  ).toBeVisible();

  // Navigate to Outbound Settings and enter Warehouse, Carrier, Stock Item
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "履约设置", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "履约设置", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "移除项目", exact: true }),
  ).toBeVisible();

  await addDefaultResource(page, "仓库");
  await addDefaultResource(page, "承运商");
  await addDefaultResource(page, "库存商品");

  // Reverse verification on settings page
  const settingsText = await page.locator("main").innerText();
  for (const forbidden of ["GitHub", "打开仓库", "分支队列", "Pull Request"]) {
    expect(settingsText).not.toContain(forbidden);
  }
  await expect(page.getByRole("tablist", { name: "配置类别" })).toHaveCount(0);

  // Return to Orders Queue, create an order, and verify queue rendering
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "履约工作台", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "新建订单", exact: true }),
  ).toBeVisible();
  await page.getByRole("heading", { name: "新建订单", exact: true }).click();
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  await expect(
    page
      .getByRole("region", { name: "订单列表" })
      .getByText("ORD-20261129-001"),
  ).toBeVisible();

  const startButton = page
    .getByRole("region", { name: "订单列表" })
    .getByRole("button", { name: "发起下单流程", exact: true });
  async function startOrderWorkflow() {
    const starting = page.waitForResponse(
      (response) =>
        response.url().endsWith("/rpc") &&
        response.request().postDataJSON()?.method === "domain.workflow.start",
    );
    await startButton.click();
    const receipt = await (await starting).json();
    expect(receipt.error).toBeUndefined();
    return receipt.result;
  }
  const first = await startOrderWorkflow();
  await expect(
    page.getByRole("heading", { name: "履约工作台", exact: true }),
  ).toBeVisible();
  await expect(page.getByLabel("履约流程步骤")).toContainText("validate");
  await expect(page.getByLabel("履约流程步骤")).toContainText("completed");
  await expect(page.getByLabel("履约流程步骤")).toContainText("review");
  await expect(page.getByLabel("履约流程步骤")).toContainText("accept");

  const active = await kernel.rpc("query.domain.active");
  const digest = (active.result?.active as { digest: string }).digest;
  const workflowHeader = page
    .getByLabel("履约流程步骤")
    .locator(".eo-card-header");
  async function cancelOrderWorkflow() {
    await expect(
      page
        .getByLabel("履约流程步骤")
        .getByRole("alert", { name: "authentication_required" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "取消流程", exact: true }).click();
    await expect(page.getByText("已请求取消流程")).toBeVisible();
    await expect(workflowHeader).toContainText("cancelled");
  }
  await cancelOrderWorkflow();
  const second = await startOrderWorkflow();
  expect(second.owner_id).toBe(first.owner_id);
  expect(second.execution_id).not.toBe(first.execution_id);
  await expect(workflowHeader.getByRole("heading")).toHaveText(
    `流程实例 · ${second.execution_id.slice(0, 8)}`,
  );
  await cancelOrderWorkflow();

  const unloaded = await kernel.rpc("domain.deactivate", {
    digest,
    epoch: active.result?.epoch,
  });
  expect(unloaded.error).toBeUndefined();
  expect(unloaded.result?.active).toBeNull();
  const restored = await kernel.rpc("domain.activate", {
    digest,
    epoch: unloaded.result?.epoch,
  });
  expect(restored.error).toBeUndefined();
  await page.goto("/");
  await page
    .getByLabel("当前项目", { exact: true })
    .selectOption({ label: "华东自营店" });
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "履约设置", exact: true })
    .click();
  await page.getByRole("button", { name: "移除项目", exact: true }).click();
  await expect(page.getByLabel("当前项目", { exact: true })).toHaveValue("");

  expect(errors).toEqual([]);
});

test("履约工作台按订单查询、翻页并在右侧切换三段流程", async ({
  page,
  kernel,
}) => {
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const shop = await kernel.rpc("domain.project.create", {
    epoch,
    title: "订单分栏验收",
    command_id: crypto.randomUUID(),
  });
  expect(shop.error).toBeUndefined();
  const projectId = String(shop.result?.id);
  const address = {
    province: "浙江省",
    city: "杭州市",
    district: "西湖区",
    street: "验收路 1 号",
  };
  const item = {
    sku: "SKU-WORKBENCH",
    name: "验收商品",
    quantity: 1,
    unit_price: 20,
  };
  const now = new Date().toISOString();
  const promised = new Date(Date.now() + 86400000).toISOString();
  const ownerId = (index: number) =>
    `00000000-0000-4000-8000-${String(index).padStart(12, "0")}`;
  async function put(type: string, id: string, data: object, relations = {}) {
    const reply = await kernel.rpc("domain.entity.put", {
      epoch,
      project_id: projectId,
      entity_id: id,
      expected_revision: 0,
      command_id: crypto.randomUUID(),
      type_ref: `ecommerce-outbound.${type}:1`,
      data,
      relations,
    });
    expect(reply.error).toBeUndefined();
  }
  for (let index = 1; index <= 22; index++) {
    await put("order", ownerId(index), {
      order_number: `PAGED-${String(Math.min(index, 21)).padStart(3, "0")}`,
      customer_name: index === 21 ? "查询%目标" : `客户 ${index}`,
      customer_phone: "00000000000",
      address,
      items: [item],
      service_level: "standard",
      discount: 0,
      shipping_fee: 0,
      total_amount: 20,
      payment_status: "paid",
      created_at: now,
    });
  }
  for (const [index, name] of [
    [21, "目标"],
    [22, "同号另一单"],
  ] as const) {
    await put(
      "sales-order",
      ownerId(index + 25),
      {
        sales_order_no: `SO-${name}`,
        order_number: "PAGED-021",
        customer_name: name,
        customer_phone: "00000000000",
        service_level: "standard",
        address,
        total_amount: 20,
        items: [
          {
            ...item,
            reserved_qty: 1,
            weight_kg: 1,
            volume_cm3: 100,
            fragile: false,
          },
        ],
        promised_ship_by: promised,
        accepted_at: now,
      },
      { order: [ownerId(index)] },
    );
  }
  await put(
    "shipment",
    ownerId(70),
    {
      shipment_no: "SH-目标",
      sales_order_no: "SO-目标",
      order_number: "PAGED-021",
      warehouse_code: "WH-TEST",
      service_level: "standard",
      destination: address,
      recipient_name: "验收收件人",
      recipient_phone: "00000000000",
      packages: [
        {
          package_no: "BOX-1",
          box_size: "S",
          weight_kg: 1,
          volume_cm3: 100,
          fragile: false,
          items: [{ sku: item.sku, quantity: 1 }],
        },
      ],
      total_weight_kg: 1,
      promised_ship_by: promised,
      handover_deadline: promised,
      handover_at: now,
    },
    { sales_order: [ownerId(46)] },
  );

  await page.goto(`/?view=ecommerce-outbound.orders&project_id=${projectId}`);
  const list = page.getByRole("region", { name: "订单列表" });
  const detail = page.getByRole("region", { name: "流程详情" });
  const pagination = list.getByRole("navigation", { name: "订单分页" });
  await expect(page.getByRole("heading", { name: "履约工作台" })).toBeVisible();
  const orderButtons = list.getByRole("button", { name: /^PAGED-/ });
  await expect(orderButtons).toHaveCount(20);
  const firstPage = await orderButtons.allTextContents();
  await pagination.getByRole("button", { name: "下一页" }).click();
  await expect(pagination).toContainText("第 2 页");
  await expect(orderButtons).toHaveCount(2);
  const lastPage = await orderButtons.allTextContents();
  expect([...firstPage, ...lastPage].sort()).toEqual(
    Array.from(
      { length: 22 },
      (_, i) => `PAGED-${String(Math.min(i + 1, 21)).padStart(3, "0")}`,
    ),
  );
  const nextPageCustomer = (await list
    .locator(".eo-order-heading > .eo-meta")
    .first()
    .textContent())!
    .trim()
    .split(" · ")[0];
  await expect(
    pagination.getByRole("button", { name: "下一页" }),
  ).toBeDisabled();
  await pagination.getByRole("button", { name: "上一页" }).click();
  await expect(orderButtons).toHaveText(firstPage);

  const search = list.getByRole("searchbox", { name: "订单号或客户姓名" });
  await search.fill(nextPageCustomer);
  await search.press("Enter");
  await expect(
    list.getByText(`${nextPageCustomer} · ¥20`, { exact: true }),
  ).toBeVisible();
  await search.fill("查询%目标");
  await search.press("Enter");
  const order = list.getByRole("button", { name: "PAGED-021", exact: true });
  await expect(order).toHaveAttribute("aria-expanded", "false");
  await order.press("Enter");
  await expect(order).toHaveAttribute("aria-expanded", "true");
  await expect(list).toContainText("SO-目标");
  await expect(list).toContainText("SH-目标");
  await expect(list).not.toContainText("SO-同号另一单");
  expect((await detail.boundingBox())!.x).toBeGreaterThan(
    (await list.boundingBox())!.x,
  );

  const deleteReferenced = list.getByRole("button", {
    name: "删除订单 PAGED-021",
    exact: true,
  });
  await deleteReferenced.click();
  const referencedConfirmation = list.getByRole("group", {
    name: "删除订单 PAGED-021",
  });
  await referencedConfirmation
    .getByRole("button", { name: "确认删除" })
    .click();
  await expect(
    page.getByRole("alert").filter({ hasText: "仍被其他领域对象引用" }),
  ).toBeVisible();
  await expect(order).toBeVisible();

  await list.getByRole("button", { name: "发起下单流程" }).click();
  await expect(detail.getByLabel("履约流程步骤")).toContainText("validate");
  await expect(deleteReferenced).toHaveCount(0);
  await expect(list).toContainText("已有履约记录，无法删除订单。");
  const owner = detail.locator("details").filter({ hasText: "工作流对象" });
  await expect(owner).toBeVisible();
  await expect(owner.locator("pre")).toBeHidden();
  await owner.locator("summary").click();
  await expect(owner.locator("pre")).toContainText(
    '"order_number": "PAGED-021"',
  );
  await expect(owner.locator("pre")).toBeVisible();
  await owner.locator("summary").click();
  await expect(owner.locator("pre")).toBeHidden();

  await list.getByRole("button", { name: "开始出库" }).click();
  await expect(detail.getByLabel("履约流程步骤")).toContainText("allocate");
  await expect(owner).toContainText("SO-目标");
  await expect(owner.locator("pre")).toBeHidden();
  await list.getByRole("button", { name: "开始配送" }).click();
  await expect(detail.getByLabel("履约流程步骤")).toContainText(
    "dispatch-plan",
  );
  await expect(owner).toContainText("SH-目标");
  await list.getByRole("button", { name: "库房处理流程", exact: true }).click();
  await expect(detail.getByLabel("履约流程步骤")).toContainText("allocate");
  await list.getByRole("button", { name: "下单流程", exact: true }).click();
  await expect(detail.getByLabel("履约流程步骤")).toContainText("validate");
  await order.click();
  await expect(order).toHaveAttribute("aria-expanded", "false");
  await expect(
    list.getByRole("button", { name: "下单流程", exact: true }),
  ).toHaveCount(0);
  await expect(detail.getByLabel("履约流程步骤")).toContainText("validate");

  await search.fill("PAGED-001");
  await search.press("Enter");
  const unusedOrder = list.getByRole("button", {
    name: "PAGED-001",
    exact: true,
  });
  const deleteUnused = list.getByRole("button", {
    name: "删除订单 PAGED-001",
    exact: true,
  });
  const unusedConfirmation = list.getByRole("group", {
    name: "删除订单 PAGED-001",
  });
  await unusedOrder.click();
  await deleteUnused.click();
  await unusedConfirmation.getByRole("button", { name: "取消" }).click();
  await expect(unusedOrder).toBeVisible();
  await deleteUnused.click();
  await unusedConfirmation.getByRole("button", { name: "确认删除" }).click();
  await expect(
    page.getByText("已删除订单 PAGED-001", { exact: true }),
  ).toBeVisible();
  await expect(unusedOrder).toHaveCount(0);
  await expect(page).not.toHaveURL(/order_id=/);
  await expect(detail.getByLabel("履约流程步骤")).toContainText("validate");
  await page.reload();
  await expect(list).toContainText("没有符合查询条件的订单。");
});

test("履约设置可在分类列表中新增、编辑和删除，并保护仓库关联", async ({
  page,
  kernel,
}) => {
  await page.goto("/");
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称").fill("出库资源维护店铺");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  const project = page.getByLabel("当前项目", { exact: true });
  await expect(project.locator("option:checked")).toHaveText(
    "出库资源维护店铺",
  );
  const projectId = await project.inputValue();
  await page
    .getByRole("navigation", { name: "电商出库导航" })
    .getByRole("button", { name: "履约设置", exact: true })
    .click();
  const tabs = page.getByRole("tablist", { name: "履约资源" });
  await expect(tabs.getByRole("tab")).toHaveText([
    "仓库",
    "承运商",
    "库存商品",
  ]);

  const panel = (label: string) =>
    page.getByRole("tabpanel", { name: label, exact: true });
  const resourceRow = (label: string, code: string) =>
    panel(label).getByRole("listitem").filter({ hasText: code });
  const edit = async (label: string, code: string) => {
    await tabs.getByRole("tab", { name: label, exact: true }).click();
    await resourceRow(label, code)
      .getByRole("button", { name: "编辑", exact: true })
      .click();
    return panel(label).getByRole("form", { name: `编辑${label}` });
  };
  const remove = async (label: string, code: string) => {
    await tabs.getByRole("tab", { name: label, exact: true }).click();
    await resourceRow(label, code)
      .getByRole("button", { name: "删除", exact: true })
      .click();
    return resourceRow(label, code).getByRole("group", {
      name: `删除 ${code}`,
    });
  };
  const active = await kernel.rpc("query.domain.active");
  const scope = { project_id: projectId, epoch: active.result?.epoch };
  async function stored(type: string) {
    const reply = await kernel.rpc("query.domain.entities", {
      ...scope,
      types: [`ecommerce-outbound.${type}:1`],
    });
    expect(reply.error).toBeUndefined();
    return reply.result?.records as Array<{
      id: string;
      revision: number;
      data: Record<string, unknown>;
      relations: Record<string, string[]>;
    }>;
  }

  await addDefaultResource(page, "仓库");
  const [originalWarehouse] = await stored("warehouse");
  const warehouse = await edit("仓库", "WH-HZ-01");
  await warehouse.getByLabel("仓库名称").fill("杭州东仓");
  await warehouse.getByRole("button", { name: "保存修改" }).click();
  await expect(resourceRow("仓库", "WH-HZ-01")).toContainText("杭州东仓");
  const stale = await kernel.rpc("domain.entity.delete", {
    ...scope,
    entity_id: originalWarehouse.id,
    expected_revision: originalWarehouse.revision,
    command_id: crypto.randomUUID(),
  });
  expect(stale.error).toMatchObject({ data: { code: "revision_conflict" } });

  await addDefaultResource(page, "承运商");
  const carrier = await edit("承运商", "SF-EXP");
  await carrier.getByLabel("承运商名称").fill("顺丰华东");
  await carrier
    .getByRole("group", { name: "运输服务 2" })
    .getByLabel("时效（小时）")
    .fill("72");
  await carrier.getByRole("button", { name: "保存修改" }).click();
  await expect(resourceRow("承运商", "SF-EXP")).toContainText("顺丰华东");
  expect((await stored("carrier"))[0].data.services).toMatchObject([
    { level: "express", transit_hours: 24 },
    { level: "standard", transit_hours: 72 },
  ]);

  await addDefaultResource(page, "库存商品");
  const stock = await edit("库存商品", "SKU-MUG-01");
  await stock.getByLabel("商品名称").fill("陶瓷杯套装");
  await stock.getByLabel("可用库存", { exact: true }).fill("12");
  await stock.getByRole("button", { name: "保存修改" }).click();
  await expect(resourceRow("库存商品", "SKU-MUG-01")).toContainText("可用 12");
  expect((await stored("stock-item"))[0].relations.warehouse).toEqual([
    originalWarehouse.id,
  ]);
  await page.reload();
  await expect(tabs.getByRole("tab", { name: "库存商品" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(resourceRow("库存商品", "SKU-MUG-01")).toContainText(
    "陶瓷杯套装",
  );

  await (
    await remove("仓库", "WH-HZ-01")
  )
    .getByRole("button", { name: "确认删除" })
    .click();
  await expect(
    panel("仓库").getByText("该对象仍被其他领域对象引用", { exact: false }),
  ).toBeVisible();
  await (
    await remove("承运商", "SF-EXP")
  )
    .getByRole("button", { name: "取消", exact: true })
    .click();
  await expect(resourceRow("承运商", "SF-EXP")).toContainText("顺丰华东");
  await (
    await remove("承运商", "SF-EXP")
  )
    .getByRole("button", { name: "确认删除" })
    .click();
  await expect(resourceRow("承运商", "SF-EXP")).toHaveCount(0);
  await (
    await remove("库存商品", "SKU-MUG-01")
  )
    .getByRole("button", { name: "确认删除" })
    .click();
  await expect(resourceRow("库存商品", "SKU-MUG-01")).toHaveCount(0);
  await (
    await remove("仓库", "WH-HZ-01")
  )
    .getByRole("button", { name: "确认删除" })
    .click();
  await expect(resourceRow("仓库", "WH-HZ-01")).toHaveCount(0);
  await page.reload();
  await expect(panel("仓库").getByText("暂无仓库")).toBeVisible();
  for (const type of ["carrier", "stock-item", "warehouse"])
    expect(await stored(type)).toEqual([]);
  const deleted = await kernel.rpc("query.domain.entity", {
    ...scope,
    entity_id: originalWarehouse.id,
  });
  expect(deleted.error).toMatchObject({ data: { code: "not_found" } });
});

test("审核启动失败后自动移交，确认需要外部登录后可以人工继续", async ({
  page,
  kernel,
}) => {
  await page.goto("/");
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称").fill("人工审核验收店铺");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "新建订单", exact: true }),
  ).toBeVisible();
  const nav = page.getByRole("navigation", { name: "电商出库导航" });
  await nav.getByRole("button", { name: "履约设置", exact: true }).click();
  await addDefaultResource(page, "库存商品");
  await nav.getByRole("button", { name: "履约工作台", exact: true }).click();
  await page.getByRole("heading", { name: "新建订单", exact: true }).click();
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  await page
    .getByRole("region", { name: "订单列表" })
    .getByRole("button", { name: "发起下单流程", exact: true })
    .click();

  const workflow = page.getByLabel("履约流程步骤");
  const step = (name: string) =>
    workflow
      .getByRole("article")
      .filter({ has: page.getByText(name, { exact: true }) });
  const review = step("review");
  await expect(step("validate")).toContainText("completed");
  await step("validate")
    .getByRole("button", { name: "查看产物 order_check" })
    .click();
  await expect(step("validate")).toContainText("ORD-20261129-001");
  await expect(
    review.getByRole("alert", { name: "authentication_required" }),
  ).toBeVisible({
    timeout: 30_000,
  });
  await expect(review).toContainText("failed");
  await expect(
    review.getByRole("button", { name: "重试此步骤" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "交回自动调度" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "交回自动调度" }).click();
  await expect(page.getByText("已交回自动调度")).toBeVisible();
  const route = new URL(page.url()).searchParams;
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const manager = async () => {
    const result = await kernel.rpc("query.orchestration", {
      domain_epoch: epoch,
      project_id: route.get("project_id"),
      root_instance_id: route.get("execution_id"),
      view: "current",
    });
    expect(result.error).toBeUndefined();
    return result.result?.record as {
      id: string;
      data: { epoch: number; status: string };
    };
  };
  const paused = await manager();
  expect(paused.data.status).toBe("paused");
  await page.getByRole("button", { name: "交给出库流程经理检查" }).click();
  await expect(page.getByText("已交给出库流程经理检查")).toBeVisible();
  const resumed = await manager();
  expect(resumed.id).toBe(paused.id);
  expect(resumed.data.epoch).toBeGreaterThan(paused.data.epoch);

  await review.getByRole("button", { name: "人工审核继续" }).click();
  await review
    .getByLabel("审核依据")
    .fill("按校验产物核对了订单地址、金额和库存。");
  const outputs = review.getByLabel("审核产物 JSON");
  await outputs.fill("{}");
  await review.getByRole("button", { name: "提交人工审核" }).click();
  await expect(
    page.getByRole("alert").filter({ hasText: "缺少实际输出" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "交回自动调度" }),
  ).toBeVisible();
  await outputs.fill(
    JSON.stringify({
      order_review: "结论：通过\n\n订单地址、金额和库存与校验结果一致。",
      corrected_order: { changed: false },
    }),
  );
  const receipt = page.waitForResponse(
    (response) =>
      response.url().endsWith("/rpc") &&
      response.request().postDataJSON()?.method ===
        "workflow.step.human_review",
  );
  await review.getByRole("button", { name: "提交人工审核" }).click();
  const submitted = await receipt;
  const { params } = submitted.request().postDataJSON();
  const accepted = await submitted.json();
  expect(accepted.error).toBeUndefined();
  await expect.poll(async () => (await manager()).data.status).toBe("paused");
  const read = await kernel.rpc("workflow.outputs.read", {
    domain_epoch: params.domain_epoch,
    project_id: params.project_id,
    id: params.target,
    ids: [accepted.result.execution.outputs.order_review],
  });
  const sealedOutputs = read.result?.outputs;
  expect(
    Array.isArray(sealedOutputs) && sealedOutputs[0].data.provenance.kind,
  ).toBe("human_review");
  await expect(review).toContainText("waiting_confirmation");
  const showReport = review.getByRole("button", {
    name: "查看产物 order_review",
  });
  const showCorrection = review.getByRole("button", {
    name: "查看产物 corrected_order",
  });
  const hideReport = review.getByRole("button", {
    name: "收起产物 order_review",
  });
  const hideCorrection = review.getByRole("button", {
    name: "收起产物 corrected_order",
  });
  const markdown = review.getByText("订单地址、金额和库存与校验结果一致。", {
    exact: true,
  });
  const json = review.getByText('"changed": false');
  await expect(showCorrection).toHaveAttribute("aria-expanded", "false");
  await showReport.click();
  await showCorrection.click();
  await expect(hideCorrection).toHaveAttribute("aria-expanded", "true");
  await expect(markdown).toBeVisible();
  await expect(json).toBeVisible();
  await hideCorrection.click();
  await expect(showCorrection).toHaveAttribute("aria-expanded", "false");
  await expect(json).toBeHidden();
  await expect(markdown).toBeVisible();
  await showCorrection.click();
  await expect(json).toBeVisible();
  await hideReport.click();
  await expect(markdown).toBeHidden();
  await expect(json).toBeVisible();
  await expect(step("accept")).toContainText("queued");
  await review.getByRole("button", { name: "确认此步骤" }).click();
  await expect(step("accept")).toContainText("completed");
  await expect(workflow.locator(".eo-card-header")).toContainText("completed");
});

test("旧出库质检自动接收原分配计划并保留人工确认", async ({ page, kernel }) => {
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const shop = await kernel.rpc("domain.project.create", {
    epoch,
    title: "旧版出库质检回归",
    command_id: crypto.randomUUID(),
  });
  expect(shop.error).toBeUndefined();
  const projectId = String(shop.result?.id);
  const workflowId = crypto.randomUUID();
  const allocateStepId = crypto.randomUUID();
  const allocationId = crypto.randomUUID();
  const inspectionId = crypto.randomUUID();
  const planRevisionId = crypto.randomUUID();
  const materialRef = `devdesk-material-input:${JSON.stringify({ source_id: allocationId, pointer: "", value_digest: "sealed" })}`;
  const transfers: unknown[] = [];
  let confirmed = false;
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const respond = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    switch (call.method) {
      case "query.domain.workflow":
        return respond({
          record: { id: workflowId, revision: 7 },
          step_revisions: { [inspectionId]: 5 },
          runtime: {
            status: "running",
            workflow_ref: "ecommerce-outbound.workflow-warehouse-operations:1",
            active_plan_revision_id: planRevisionId,
            control_version: 2,
            steps: [
              {
                id: allocateStepId,
                step: "allocate",
                status: "completed",
                outputs: { allocation_plan: allocationId },
              },
              transfers.length
                ? {
                    id: inspectionId,
                    step: "inspect",
                    status: "waiting_confirmation",
                  }
                : {
                    id: inspectionId,
                    step: "inspect",
                    status: "waiting_input",
                    failure: {
                      code: "platform_material_needed",
                      message: "需要原分配计划",
                    },
                  },
            ],
          },
        });
      case "query.workflow_driver_summary":
        return respond({});
      case "workflow.outputs.read":
        expect(call.params).toMatchObject({
          project_id: projectId,
          id: workflowId,
          ids: [allocationId],
        });
        return respond({
          outputs: [{ id: allocationId, input_ref: materialRef }],
        });
      case "workflow.step.input":
        transfers.push(call.params);
        return respond({ id: workflowId });
      case "workflow.step.confirm":
        confirmed = true;
        return respond({ id: workflowId });
      default:
        return route.fallback();
    }
  });

  await page.goto(
    `/?view=ecommerce-outbound.fulfillment&project_id=${projectId}&execution_id=${workflowId}`,
  );
  const inspect = page.locator(".eo-step-card").filter({ hasText: "inspect" });
  await expect(
    inspect.getByRole("button", { name: "确认此步骤" }),
  ).toBeVisible();
  await expect(inspect.getByLabel("人工补充输入")).toHaveCount(0);
  await page.getByRole("button", { name: "刷新状态" }).click();
  await expect(inspect).toContainText("waiting_confirmation");
  expect(transfers).toEqual([
    expect.objectContaining({
      project_id: projectId,
      target: workflowId,
      expected_revision: 7,
      payload: {
        step: "inspect",
        execution_id: inspectionId,
        expected_step_revision: 5,
        plan_revision_id: planRevisionId,
        control_version: 2,
        input: materialRef,
      },
    }),
  ]);
  expect(confirmed).toBe(false);
});

test("调度恢复阻塞时，物流扫描可核对后重试并接纳有效产物", async ({
  page,
  kernel,
}) => {
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const shop = await kernel.rpc("domain.project.create", {
    epoch,
    title: "物流扫描恢复回归",
    command_id: crypto.randomUUID(),
  });
  expect(shop.error).toBeUndefined();
  const projectId = String(shop.result?.id);
  const workflowId = crypto.randomUUID();
  const scanId = crypto.randomUUID();
  const outputId = crypto.randomUUID();
  const update = { status: "needs_reconciliation", reconciliation: "" };
  const commands: { method: string; params: object }[] = [];
  await page.route("**/rpc", (route) => {
    const call = route.request().postDataJSON();
    const respond = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    switch (call.method) {
      case "query.domain.workflow":
        return respond({
          record: { id: workflowId, revision: 10 },
          step_revisions: { [scanId]: 8 },
          step_reconciliations: update.reconciliation
            ? { [scanId]: { status: update.reconciliation } }
            : {},
          runtime: {
            status:
              update.status === "needs_reconciliation"
                ? update.status
                : "running",
            workflow_ref: "ecommerce-outbound.workflow-logistics-delivery:4",
            active_plan_revision_id: "scan-plan",
            control_version: 2,
            steps: [
              { id: "prior-dispatch", step: "dispatch", status: "completed" },
              {
                id: scanId,
                step: "scan",
                status: update.status,
                turn_id: "f4c359a8",
                input_digest: "frozen-scan-input",
                outputs:
                  update.status === "awaiting_acceptance"
                    ? { scan_events: outputId }
                    : {},
                failure:
                  update.status === "needs_reconciliation"
                    ? {
                        code: "agent_failed",
                        message: "实际 Agent 轮次失败",
                        effect: "unknown",
                      }
                    : undefined,
              },
            ],
          },
        });
      case "query.workflow_driver_summary":
        return respond({ driver: { data: { mode: "agent" } } });
      case "query.workflow_driver":
        return respond({
          waiting: [
            {
              execution_id: scanId,
              manager_assigned: true,
              recovery: {
                status: "blocked",
                reason: "调度 Agent 需先查询原执行的结果和副作用",
              },
              actions: {
                accept: { allowed: update.status === "awaiting_acceptance" },
              },
            },
          ],
        });
      case "workflow.step.retry":
        commands.push({ method: call.method, params: call.params });
        update.reconciliation = "inspecting";
        return respond({ id: workflowId });
      case "workflow.step.accept":
        commands.push({ method: call.method, params: call.params });
        update.status = "completed";
        return respond({ id: workflowId });
      default:
        return route.fallback();
    }
  });

  await page.goto(
    `/?view=ecommerce-outbound.fulfillment&project_id=${projectId}&execution_id=${workflowId}`,
  );
  const scan = page.locator(".eo-step-card").filter({ hasText: "scan" });
  const retry = scan.getByRole("button", { name: "重试此步骤" });
  const accept = scan.getByRole("button", { name: "确认此步骤" });
  const dispatch = page
    .locator(".eo-step-card")
    .filter({ hasText: "dispatch" });
  await expect(
    dispatch.getByRole("button", { name: "重试此步骤" }),
  ).toBeDisabled();
  await expect(
    dispatch.getByRole("button", { name: "确认此步骤" }),
  ).toBeDisabled();
  await expect(scan).toContainText("调度 Agent 需先查询原执行的结果和副作用");
  await expect(retry).toBeEnabled();
  await expect(accept).toBeDisabled();
  await retry.click();
  await expect(scan).toContainText("正在核对原执行结果");
  await expect(retry).toBeDisabled();
  await expect(accept).toBeDisabled();
  const target = {
    project_id: projectId,
    target: workflowId,
    expected_revision: 10,
    payload: {
      step: "scan",
      execution_id: scanId,
      plan_revision_id: "scan-plan",
      expected_step_revision: 8,
      control_version: 2,
    },
  };
  expect(commands).toMatchObject([
    { method: "workflow.step.retry", params: target },
  ]);

  update.reconciliation = "";
  update.status = "awaiting_acceptance";
  await page.getByRole("button", { name: "刷新状态" }).click();
  await expect(retry).toBeDisabled();
  await expect(accept).toBeEnabled();
  await accept.click();
  await expect(scan).toContainText("completed");
  expect(commands[1]).toMatchObject({
    method: "workflow.step.accept",
    params: {
      ...target,
      payload: {
        ...target.payload,
        input_digest: "frozen-scan-input",
        outputs: { scan_events: outputId },
      },
    },
  });
});

test("物流扫描按字段提交有最终结果的真实轨迹", async ({ page, kernel }) => {
  const epoch = (await kernel.rpc("query.domain.active")).result?.epoch;
  const shop = await kernel.rpc("domain.project.create", {
    epoch,
    title: "物流扫描录入回归",
    command_id: crypto.randomUUID(),
  });
  expect(shop.error).toBeUndefined();
  const projectId = String(shop.result?.id);
  const workflowId = crypto.randomUUID();
  const dispatchStep = crypto.randomUUID();
  const dispatchId = crypto.randomUUID();
  const scanId = crypto.randomUUID();
  let received = 0;
  await page.route("**/rpc", (route) => {
    const call = route.request().postDataJSON();
    const respond = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    switch (call.method) {
      case "query.domain.workflow":
        return respond({
          record: { id: workflowId, revision: 10 },
          step_revisions: { [scanId]: 8 },
          runtime: {
            status: "running",
            workflow_ref: "ecommerce-outbound.workflow-logistics-delivery:1",
            active_plan_revision_id: "scan-plan",
            control_version: 2,
            steps: [
              {
                id: dispatchStep,
                step: "dispatch",
                status: "completed",
                outputs: { dispatch_record: dispatchId },
              },
              {
                id: scanId,
                step: "scan",
                status: received ? "running" : "waiting_input",
                sequence: 2,
                reason: "请提供真实轨迹。",
              },
            ],
          },
        });
      case "query.workflow_driver_summary":
        return respond({});
      case "workflow.outputs.read":
        expect(call.params.ids).toEqual([dispatchId]);
        return respond({
          outputs: [
            {
              id: dispatchId,
              created_at: Date.parse("2026-12-07T10:45:58.199Z"),
              data: {
                value: {
                  waybill_no: "WB-LOCAL-DEMO",
                  carrier_name: "示例承运商",
                  dispatched_at: "2026-12-07T16:32:20.937Z",
                },
              },
            },
          ],
        });
      case "workflow.step.input":
        received += 1;
        return respond({ id: workflowId });
      default:
        return route.fallback();
    }
  });

  await page.goto(
    `/?view=ecommerce-outbound.fulfillment&project_id=${projectId}&execution_id=${workflowId}`,
  );
  const form = page.getByRole("form", { name: "录入物流扫描记录" });
  await expect(form).toContainText("用包裹面单或承运商后台的真实运单号");
  await expect(form).toContainText("系统发运编号 WB-LOCAL-DEMO");
  await expect(form).toContainText(
    "封存发运时间（北京时间）2026-12-08 00:32:20.937",
  );
  await expect(form.getByRole("status")).toContainText(
    "2026-12-07 18:45:58.199",
  );
  await expect(form).toContainText("上次处理说明：请提供真实轨迹。");
  await expect(page.getByLabel("人工补充输入")).toHaveCount(0);
  await form.getByLabel("扫描时间（北京时间）").fill("2026-12-07T18:47");
  await form.getByLabel("扫描地点").fill("杭州转运中心");
  await form.getByLabel("物流状态").selectOption("in_transit");
  await form.getByRole("button", { name: "提交扫描记录" }).click();
  await expect(form.getByRole("alert")).toContainText("最后一条记录还没有");
  expect(received).toBe(0);

  await form.getByRole("button", { name: "添加扫描记录" }).click();
  const last = form.getByRole("group", { name: "扫描记录 2" });
  await last.getByLabel("扫描时间（北京时间）").fill("2026-12-07T18:48:10");
  await last.getByLabel("扫描地点").fill("杭州签收点");
  await last.getByLabel("物流状态").selectOption("signed");
  await last.getByLabel("备注（选填）").fill("承运商已回传签收");
  const submission = page.waitForRequest(
    (request) =>
      request.url().endsWith("/rpc") &&
      request.postDataJSON()?.method === "workflow.step.input",
  );
  await form.getByRole("button", { name: "提交扫描记录" }).click();
  const { params } = (await submission).postDataJSON();
  expect(params).toMatchObject({
    project_id: projectId,
    target: workflowId,
    expected_revision: 10,
    payload: { execution_id: scanId, expected_step_revision: 8, step: "scan" },
  });
  expect(JSON.parse(params.payload.input.split("scan_events：")[1])).toEqual({
    events: [
      {
        timestamp: "2026-12-07T18:47:00+08:00",
        location: "杭州转运中心",
        status: "in_transit",
      },
      {
        timestamp: "2026-12-07T18:48:10+08:00",
        location: "杭州签收点",
        status: "signed",
        note: "承运商已回传签收",
      },
    ],
  });
  await expect(form).toHaveCount(0);
  expect(received).toBe(1);
});

test("履约工作台可发起由出库流程经理调度的订单", async ({ page, kernel }) => {
  await page.goto("/");
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称").fill("经理调度验收店铺");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await page.getByRole("heading", { name: "新建订单", exact: true }).click();
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  const mode = page.getByLabel("新流程调度", { exact: true });
  await expect(mode).toHaveValue("rust");
  await mode.selectOption("agent");
  const starting = page.waitForResponse(
    (response) =>
      response.url().endsWith("/rpc") &&
      response.request().postDataJSON()?.method === "domain.workflow.start",
  );
  await page.getByRole("button", { name: "发起下单流程", exact: true }).click();
  const response = await starting;
  expect(response.request().postDataJSON().params.mode).toBe("agent");
  const started = await response.json();
  expect(started.error).toBeUndefined();
  const { execution_id: workflowId, project_id: projectId } = started.result;
  const active = await kernel.rpc("query.domain.active");
  const driver = await kernel.rpc("query.workflow_driver", {
    domain_epoch: active.result?.epoch,
    project_id: projectId,
    id: workflowId,
  });
  expect(driver.error).toBeUndefined();
  expect(driver.result?.driver).toMatchObject({ data: { mode: "agent" } });
});

test("库存阻塞可修正并在原流程重新校验和审核", async ({ page, kernel }) => {
  await page.goto("/");
  await page
    .locator("main")
    .getByRole("button", { name: "新建店铺项目", exact: true })
    .click();
  await page.getByLabel("店铺项目名称").fill("库存校验验收店铺");
  await page.getByRole("button", { name: "创建", exact: true }).click();
  await page.getByRole("heading", { name: "新建订单", exact: true }).click();
  await page.getByRole("button", { name: "录入订单", exact: true }).click();
  const starting = page.waitForResponse(
    (response) =>
      response.url().endsWith("/rpc") &&
      response.request().postDataJSON()?.method === "domain.workflow.start",
  );
  await page.getByRole("button", { name: "发起下单流程", exact: true }).click();
  const started = await (await starting).json();
  expect(started.error).toBeUndefined();
  const { execution_id: workflowId, project_id: projectId } = started.result;
  const active = await kernel.rpc("query.domain.active");
  const epoch = active.result?.epoch;
  const workflow = page.getByLabel("履约流程步骤");
  const review = workflow
    .getByRole("article")
    .filter({ has: page.getByText("review", { exact: true }) });
  const acceptance = workflow
    .getByRole("article")
    .filter({ has: page.getByText("accept", { exact: true }) });
  const orderCheck = page.getByRole("region", { name: "订单校验结果" });
  await expect(orderCheck).toContainText("商品 SKU-MUG-01 不在库存目录中");
  await expect(
    review.getByRole("alert", { name: "authentication_required" }),
  ).toBeVisible();
  await expect(
    review.getByRole("button", { name: "人工审核继续" }),
  ).toHaveCount(0);

  async function readWorkflow() {
    const reply = await kernel.rpc("query.domain.workflow", {
      epoch,
      project_id: projectId,
      execution_id: workflowId,
    });
    expect(reply.error).toBeUndefined();
    return reply.result as {
      record: { revision: number };
      runtime: {
        active_plan_revision_id: string;
        control_version: number;
        steps: {
          id: string;
          step: string;
          input_digest: string;
          outputs: object;
        }[];
      };
      step_revisions: Record<string, number>;
    };
  }
  const approvedOutputs = {
    order_review: "结论：通过\n\n订单资料审核完成。",
    corrected_order: { changed: false },
  };
  async function submitReview(method: string, payload: object) {
    const state = await readWorkflow();
    const step = state.runtime.steps.find((item) => item.step === "review")!;
    const reply = await kernel.rpc(method, {
      domain_epoch: epoch,
      project_id: projectId,
      target: workflowId,
      expected_revision: state.record.revision,
      command_id: crypto.randomUUID(),
      payload: {
        ...payload,
        execution_id: step.id,
        expected_step_revision: state.step_revisions[step.id],
        plan_revision_id: state.runtime.active_plan_revision_id,
        control_version: state.runtime.control_version,
        input_digest: step.input_digest,
        outputs:
          method === "workflow.step.confirm" ? step.outputs : approvedOutputs,
      },
    });
    expect(reply.error).toBeUndefined();
  }
  // Reproduce an older workbench that permitted approval before the stock check was shown.
  await submitReview("workflow.step.human_review", {
    evidence: "验收旧版流程中已提交的审核",
  });
  await expect(review).toContainText("waiting_confirmation");
  await submitReview("workflow.step.confirm", {
    accept_result: true,
    reason: "验收旧版已确认的审核",
  });
  await expect(
    acceptance.getByRole("alert", { name: "domain_evidence_rejected" }),
  ).toBeVisible();
  await expect(
    acceptance.getByRole("button", { name: "重试此步骤" }),
  ).toBeDisabled();
  const original = await readWorkflow();
  const readSales = () =>
    kernel.rpc("query.domain.entities", {
      epoch,
      project_id: projectId,
      types: ["ecommerce-outbound.sales-order:1"],
    });
  expect((await readSales()).result?.records).toEqual([]);

  const inventory = page.getByRole("tabpanel", {
    name: "库存商品",
    exact: true,
  });
  const manageInventory = () =>
    orderCheck.getByRole("button", { name: "去维护库存" }).click();
  async function revalidate() {
    await inventory.getByRole("button", { name: "返回履约工作台" }).click();
    await orderCheck.getByRole("button", { name: "重新校验订单" }).click();
    await expect(page.getByText("已请求重新校验订单")).toBeVisible();
  }
  await manageInventory();
  const newStock = await openResourceForm(page, "库存商品");
  await expect(newStock.getByLabel("SKU 编码")).toHaveValue("SKU-MUG-01");
  await newStock.getByLabel("可用库存", { exact: true }).fill("1");
  await newStock.getByRole("button", { name: "新增库存商品" }).click();
  await expect(page.getByText("已保存库存商品 SKU-MUG-01")).toBeVisible();
  await revalidate();
  await expect(orderCheck).toContainText("可售库存 1 小于订购数量 2");
  expect((await readSales()).result?.records).toEqual([]);

  await manageInventory();
  await inventory.getByRole("button", { name: "编辑", exact: true }).click();
  await inventory.getByLabel("可用库存", { exact: true }).fill("2");
  await inventory.getByRole("button", { name: "保存修改" }).click();
  await expect(page.getByText("已保存库存商品 SKU-MUG-01")).toBeVisible();
  await revalidate();
  await review.getByRole("button", { name: "人工审核继续" }).click();
  const updated = await readWorkflow();
  expect(updated.runtime.steps.map((step) => step.id)).not.toEqual(
    original.runtime.steps.map((step) => step.id),
  );
  await expect(orderCheck).toHaveCount(0);
  await review.getByLabel("审核依据").fill("库存已经实际补齐并重新校验。");
  await review
    .getByLabel("审核产物 JSON")
    .fill(JSON.stringify(approvedOutputs));
  await review.getByRole("button", { name: "提交人工审核" }).click();
  await expect(acceptance).toContainText("queued");
  await review.getByRole("button", { name: "确认此步骤" }).click();
  await expect(workflow.locator(".eo-card-header")).toContainText("completed");
  expect((await readSales()).result?.records).toHaveLength(1);
});

test("电商讨论、流程、角色和基础组件都保留店铺与领域目录", async ({
  page,
  kernel,
}) => {
  const manager = "ecommerce-outbound.agent-outbound-manager:4";
  const active = await kernel.rpc("query.domain.active");
  const created = await kernel.rpc("domain.project.create", {
    epoch: active.result?.epoch,
    command_id: crypto.randomUUID(),
    title: "领域导航验收店铺",
  });
  expect(created.error).toBeUndefined();
  const project = String(created.result?.id);
  await page.goto(`/?view=ecommerce-outbound.orders&project_id=${project}`);
  const nav = page.getByRole("navigation", { name: "工作台导航", exact: true });
  await expect(nav.getByRole("button")).toHaveText([
    "角色讨论",
    "流程与规范",
    "角色与代理",
    "基础组件",
    "历史记录",
    "设置",
  ]);
  const main = page.locator("main");
  for (const name of [
    "角色讨论",
    "流程与规范",
    "角色与代理",
    "基础组件",
    "历史记录",
    "设置",
  ]) {
    await nav.getByRole("button", { name, exact: true }).click();
    await expect(
      main.getByRole("heading", {
        name,
        exact: true,
        level: name === "历史记录" || name === "设置" ? 1 : 2,
      }),
    ).toBeVisible();
    await expect(page).toHaveURL(/view=ecommerce-outbound\.workbench/);
    await expect(page.getByLabel("当前项目", { exact: true })).toHaveValue(
      project,
    );
    if (name === "角色讨论") {
      await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
        project,
      );
      await expect(page.getByLabel("Agent", { exact: true })).toHaveValue(
        manager,
      );
      await expect(
        main.getByRole("button", { name: "开始 / 续用讨论", exact: true }),
      ).toBeEnabled();
    }
    if (name === "流程与规范") {
      await expect(
        page.getByRole("tablist", { name: "配置类别" }).getByRole("tab"),
      ).toHaveText(["Workflow", "Delivery", "Spec", "Standard"]);
      await expect(
        main.getByRole("button", { name: "返回流程列表", exact: true }),
      ).toHaveCount(0);
      for (const title of ["下单流程", "库房操作流程", "物流配送流程"])
        await expect(
          main.getByRole("button", { name: new RegExp(title) }).first(),
        ).toBeVisible();
      await main.getByRole("tab", { name: "Standard", exact: true }).click();
      await expect(
        main.getByRole("combobox", { name: "查看 Standard", exact: true }),
      ).toHaveValue("ecommerce-outbound.standard-outbound-fulfillment:4");
    }
    if (name === "角色与代理") {
      await expect(
        main.getByRole("button", { name: /出库流程经理/ }).first(),
      ).toBeVisible();
      await main.getByRole("tab", { name: "Capability", exact: true }).click();
      await expect(
        main.getByRole("button", { name: /出库流程编排能力/ }).first(),
      ).toBeVisible();
      await main.getByRole("tab", { name: "Agent", exact: true }).click();
      await expect(
        main.getByRole("button", { name: /出库流程经理/ }).first(),
      ).toBeVisible();
    }
    if (name === "基础组件") {
      await main.getByRole("tab", { name: "Skills", exact: true }).click();
      await expect(
        main.getByRole("button", { name: /流程协同/ }).first(),
      ).toBeVisible();
      await main
        .getByRole("tab", { name: "Internal Tools", exact: true })
        .click();
      await main
        .getByRole("button", { name: /Logistics Deliver/ })
        .first()
        .click();
      await expect(main.getByLabel("内部工具详情")).toContainText(
        "ecommerce-outbound.logistics-deliver",
      );
      await page.reload();
      await expect(main.getByLabel("内部工具详情")).toContainText(
        "ecommerce-outbound.logistics-deliver",
      );
    }
  }
  await expect(
    main.getByRole("heading", { name: "领域数据目录", exact: true }),
  ).toBeVisible();
});

test("卸载保留领域包，确认删除才移除，重新导入可打开原项目", async ({
  page,
  kernel,
}) => {
  const active = await kernel.rpc("query.domain.active");
  const created = await kernel.rpc("domain.project.create", {
    epoch: active.result?.epoch,
    command_id: crypto.randomUUID(),
    title: "保留的店铺项目",
  });
  expect(created.error).toBeUndefined();
  await page.goto("/?view=packages");
  const item = page.getByRole("listitem", { name: /^ecommerce-outbound / });
  const activate = item.getByRole("button", { name: "激活", exact: true });
  const unload = item.getByRole("button", { name: "卸载", exact: true });
  const remove = item.getByRole("button", { name: "删除", exact: true });
  await expect(item.getByRole("button")).toHaveText([
    "打开",
    "激活",
    "卸载",
    "删除",
  ]);
  await expect(remove).toBeDisabled();
  await unload.click();
  await expect(page.locator(".domain-management-summary")).toContainText(
    /已激活\s*0\s*个领域/,
  );
  await expect(activate).toBeEnabled();
  await page.reload();
  await expect(activate).toBeEnabled();
  await activate.click();
  await expect(
    page.getByRole("heading", { name: "履约工作台", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await unload.click();
  await expect(remove).toBeEnabled();
  page.once("dialog", (dialog) => dialog.dismiss());
  await remove.click();
  await expect(item).toBeVisible();
  page.once("dialog", (dialog) => dialog.accept());
  await remove.click();
  await expect(item).toHaveCount(0);
  await page.getByLabel("领域 ZIP").setInputFiles({
    name: "ecommerce-outbound.zip",
    mimeType: "application/zip",
    buffer: kernel.packageBytes(readFileSync(ecommercePackage)),
  });
  await page.getByRole("button", { name: "审阅权限", exact: true }).click();
  await page
    .getByRole("article", { name: /^审阅 ecommerce-outbound / })
    .getByRole("button", { name: "确认安装" })
    .click();
  await activate.click();
  const project = page.getByLabel("当前项目", { exact: true });
  await project.selectOption({ label: "保留的店铺项目" });
  await expect(project).toHaveValue(String(created.result?.id));
});
