import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const bootstrap = path.join(repo, "sdk/domain/worker/bootstrap.mjs");
const entry = path.join(repo, "plugins/ecommerce-outbound/runtime/worker.mjs");

function invoke(handler, input, core = undefined) {
  const payload = {
    jsonrpc: "2.0",
    id: "t1",
    method: "invoke",
    params: { handler, input, ...(core ? { core } : {}) },
  };
  const result = spawnSync(process.execPath, [bootstrap, entry], {
    input: JSON.stringify(payload),
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  const parsed = JSON.parse(result.stdout.trim());
  if ("error" in parsed) {
    return {
      ok: false,
      error: {
        code: parsed.error?.data?.code,
        message: parsed.error?.message,
        refused: parsed.error?.data?.refused,
      },
    };
  }
  return { ok: true, result: parsed.result };
}

function handshake() {
  const result = spawnSync(process.execPath, [bootstrap, entry], {
    input: JSON.stringify({ jsonrpc: "2.0", id: "h0", method: "describe" }),
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  const parsed = JSON.parse(result.stdout.trim());
  return { ok: !("error" in parsed), result: parsed.result };
}

const sampleWarehouses = [
  {
    id: "wh-hz",
    type_ref: "ecommerce-outbound.warehouse:1",
    data: { code: "WH-HZ", name: "杭州仓", province: "浙江省", city: "杭州市", active: true },
  },
  {
    id: "wh-sh",
    type_ref: "ecommerce-outbound.warehouse:1",
    data: { code: "WH-SH", name: "上海仓", province: "上海市", city: "上海市", active: true },
  },
];

const sampleStock = [
  {
    id: "sku-mug",
    type_ref: "ecommerce-outbound.stock-item:1",
    data: {
      sku: "SKU-MUG-01",
      name: "陶瓷保温杯",
      unit_price: 120,
      weight_kg: 0.5,
      volume_cm3: 1200,
      fragile: true,
      warehouses: [
        { warehouse_code: "WH-HZ", available_qty: 20, bin_location: "A-01" },
        { warehouse_code: "WH-SH", available_qty: 50, bin_location: "B-02" },
      ],
    },
  },
  {
    id: "sku-book",
    type_ref: "ecommerce-outbound.stock-item:1",
    data: {
      sku: "SKU-BOOK-01",
      name: "精装笔记本",
      unit_price: 40,
      weight_kg: 0.4,
      volume_cm3: 800,
      fragile: false,
      warehouses: [
        { warehouse_code: "WH-HZ", available_qty: 15, bin_location: "A-05" },
      ],
    },
  },
];

const sampleCarriers = [
  {
    id: "ca-sf",
    type_ref: "ecommerce-outbound.carrier:1",
    data: {
      code: "SF",
      name: "顺丰速运",
      active: true,
      provinces: ["浙江省", "上海市"],
      max_weight_kg: 30,
      services: [
        { level: "express", transit_hours: 24, max_weight_kg: 20 },
        { level: "standard", transit_hours: 48, max_weight_kg: 30 },
      ],
    },
  },
  {
    id: "ca-off",
    type_ref: "ecommerce-outbound.carrier:1",
    data: {
      code: "OFF",
      name: "停用承运商",
      active: false,
      provinces: ["浙江省"],
      max_weight_kg: 50,
      services: [{ level: "express", transit_hours: 12, max_weight_kg: 50 }],
    },
  },
];

const validOrder = {
  order_number: "ORD-1001",
  customer_name: "林青",
  customer_phone: "13800138000",
  service_level: "express",
  address: {
    province: "浙江省",
    city: "杭州市",
    district: "余杭区",
    street: "文一西路 969 号",
  },
  items: [
    { sku: "SKU-MUG-01", name: "陶瓷保温杯", quantity: 2, unit_price: 120 },
    { sku: "SKU-BOOK-01", name: "精装笔记本", quantity: 1, unit_price: 40 },
  ],
  discount: 10,
  shipping_fee: 12,
  total_amount: 282,
  payment_status: "paid",
  created_at: "2026-11-29T08:00:00.000Z",
};

test("describe lists all 13 ecommerce-outbound handlers", () => {
  const reply = handshake();
  assert.equal(reply.ok, true);
  assert.equal(reply.result.handlers.length, 13);
});

test("order.validate and order.accept cover valid, correctable, and rejected paths", () => {
  const ok = invoke("ecommerce-outbound.order.validate", { order: validOrder }, { entities: sampleStock });
  assert.equal(ok.ok, true);
  assert.equal(ok.result.valid, true);
  assert.equal(ok.result.computed_total, 282);

  const badStruct = invoke("ecommerce-outbound.order.validate", { order: { order_number: "" } }, { entities: sampleStock });
  assert.equal(badStruct.ok, false);
  assert.equal(badStruct.error.code, "invalid_order_structure");

  const broken = {
    ...validOrder,
    address: { ...validOrder.address, district: "" },
    total_amount: 999,
  };
  const withIssues = invoke("ecommerce-outbound.order.validate", { order: broken }, { entities: sampleStock });
  assert.equal(withIssues.ok, true);
  assert.equal(withIssues.result.valid, false);
  assert.deepEqual(
    withIssues.result.issues.map((i) => i.code).sort(),
    ["amount_mismatch", "missing_address_field"],
  );

  // Accept rejects if corrected order is still invalid
  const stillBad = invoke(
    "ecommerce-outbound.order.accept",
    { order: broken, corrected_order: { changed: true, address: { district: "" } } },
    { entities: sampleStock },
  );
  assert.equal(stillBad.ok, false);
  assert.equal(stillBad.error.code, "corrected_order_invalid");

  // Accept succeeds when corrected order resolves all issues
  const acceptanceStarted = Date.now();
  const accepted = invoke(
    "ecommerce-outbound.order.accept",
    {
      order: broken,
      corrected_order: { changed: true, address: { district: "余杭区" }, total_amount: 282 },
    },
    { entities: sampleStock },
  );
  assert.equal(accepted.ok, true);
  assert.equal(accepted.result.sales_order_no, "SO-ORD-1001");
  assert.equal(accepted.result.items[0].reserved_qty, 2);
  assert.equal(accepted.result.items[0].fragile, true);
  assert.match(accepted.result.accepted_at, /\+08:00$/);
  const acceptedAt = Date.parse(accepted.result.accepted_at);
  assert.ok(acceptedAt >= acceptanceStarted && acceptedAt <= Date.now());
  assert.equal(
    Date.parse(accepted.result.promised_ship_by),
    Date.parse(broken.created_at) + 24 * 60 * 60 * 1000,
  );
});

test("order.authorize enforces check, approval, confirmation, and completion facts", () => {
  const baseFacts = {
    order_check: { result: { valid: true, issues: [] } },
    order_review: { result: "审核意见：无风险。\n\n结论：通过", human_confirmation: "appr-1" },
    corrected_order: { result: { changed: false } },
  };
  assert.equal(
    invoke("ecommerce-outbound.order.authorize", {
      contract: "order-acceptance",
      operation: "ecommerce-outbound.order-accept",
      context: { order_number: "ORD-1001" },
      facts: baseFacts,
    }).result.allowed,
    true,
  );
  assert.equal(
    invoke("ecommerce-outbound.order.authorize", {
      contract: "order-acceptance",
      operation: "ecommerce-outbound.order-accept",
      context: { order_number: "ORD-1001" },
      facts: {
        ...baseFacts,
        order_review: { result: "结论：通过" },
      },
    }).result.allowed,
    false,
  );
  assert.equal(
    invoke("ecommerce-outbound.order.authorize", {
      contract: "order-acceptance",
      operation: "ecommerce-outbound.order-accept",
      context: { order_number: "ORD-1001" },
      facts: {
        ...baseFacts,
        order_review: { result: "结论：拒绝", human_confirmation: "appr-1" },
      },
    }).result.allowed,
    false,
  );
});

test("warehouse.allocate, pick, pack, handover, and authorize cover happy & error branches", () => {
  const so = invoke("ecommerce-outbound.order.accept", { order: validOrder }, { entities: sampleStock }).result;

  const alloc = invoke(
    "ecommerce-outbound.warehouse.allocate",
    { sales_order: so },
    { entities: [...sampleWarehouses, ...sampleStock] },
  );
  assert.equal(alloc.ok, true);
  // Same-province WH-HZ preferred over higher-stock WH-SH
  assert.equal(alloc.result.primary_warehouse, "WH-HZ");
  assert.equal(alloc.result.has_shortage, false);

  const badAlloc = invoke("ecommerce-outbound.warehouse.allocate", { sales_order: {} }, { entities: [] });
  assert.equal(badAlloc.ok, false);
  assert.equal(badAlloc.error.code, "allocation_input_mismatch");

  const picked = invoke("ecommerce-outbound.warehouse.pick", {
    allocation_plan: alloc.result,
    short_picks: { items: [] },
  });
  assert.equal(picked.ok, true);
  assert.equal(picked.result.has_short_pick, false);

  const badPick = invoke("ecommerce-outbound.warehouse.pick", {
    allocation_plan: alloc.result,
    short_picks: [{ sku: "SKU-MUG-01", short_qty: 99 }],
  });
  assert.equal(badPick.ok, false);
  assert.equal(badPick.error.code, "invalid_short_pick");

  const packed = invoke("ecommerce-outbound.warehouse.pack", {
    sales_order: so,
    pick_record: picked.result,
  });
  assert.equal(packed.ok, true);
  // Fragile mug and non-fragile book are packed into 2 separate packages
  assert.equal(packed.result.package_count, 2);
  assert.equal(packed.result.packages.some((p) => p.fragile), true);
  assert.equal(packed.result.packages.some((p) => !p.fragile), true);

  const overweight = invoke("ecommerce-outbound.warehouse.pack", {
    sales_order: { ...so, items: [{ ...so.items[0], weight_kg: 35 }] },
    pick_record: picked.result,
  });
  assert.equal(overweight.ok, false);
  assert.equal(overweight.error.code, "overweight_item");

  const handoverStarted = Date.now();
  const shipment = invoke("ecommerce-outbound.warehouse.handover", {
    sales_order: {
      ...so,
      accepted_at: new Date(handoverStarted + 60 * 60 * 1000).toISOString(),
    },
    packing_list: packed.result,
  });
  assert.equal(shipment.ok, true);
  assert.equal(shipment.result.shipment_no, "SH-ORD-1001");
  const handoverAt = Date.parse(shipment.result.handover_at);
  assert.match(shipment.result.handover_at, /\+08:00$/);
  assert.ok(handoverAt >= handoverStarted && handoverAt <= Date.now());
  assert.ok(Date.parse(shipment.result.handover_deadline) <= Date.parse(so.promised_ship_by));

  const badHandover = invoke("ecommerce-outbound.warehouse.handover", {
    sales_order: so,
    packing_list: { packages: [] },
  });
  assert.equal(badHandover.ok, false);
  assert.equal(badHandover.error.code, "packing_list_missing");

  const authOk = invoke("ecommerce-outbound.warehouse.authorize", {
    contract: "warehouse-handover",
    operation: "ecommerce-outbound.warehouse-handover",
    context: { sales_order_no: so.sales_order_no },
    facts: {
      allocation: { result: alloc.result },
      pick: { result: picked.result },
      pack: { result: packed.result },
      qc: { result: "核对一致。\n\n结论：通过", human_confirmation: "qc-appr-1" },
    },
  });
  assert.equal(authOk.result.allowed, true);

  const shortPick = invoke("ecommerce-outbound.warehouse.pick", {
    allocation_plan: alloc.result,
    short_picks: [{ sku: "SKU-MUG-01", short_qty: 1, reason: "货架破损" }],
  });
  const authShort = invoke("ecommerce-outbound.warehouse.authorize", {
    contract: "warehouse-handover",
    operation: "ecommerce-outbound.warehouse-handover",
    context: { sales_order_no: so.sales_order_no },
    facts: {
      allocation: { result: alloc.result },
      pick: { result: shortPick.result },
      pack: { result: packed.result },
      qc: { result: "结论：通过", human_confirmation: "qc-appr-1" },
    },
  });
  assert.equal(authShort.result.allowed, false);
});

test("logistics.select-carrier, dispatch, track, deliver, and authorize cover happy & error branches", () => {
  const so = invoke("ecommerce-outbound.order.accept", { order: validOrder }, { entities: sampleStock }).result;
  const alloc = invoke("ecommerce-outbound.warehouse.allocate", { sales_order: so }, { entities: [...sampleWarehouses, ...sampleStock] }).result;
  const picked = invoke("ecommerce-outbound.warehouse.pick", { allocation_plan: alloc }).result;
  const packed = invoke("ecommerce-outbound.warehouse.pack", { sales_order: so, pick_record: picked }).result;
  const shipment = invoke("ecommerce-outbound.warehouse.handover", { sales_order: so, packing_list: packed }).result;

  const carrierPlan = invoke("ecommerce-outbound.logistics.select-carrier", { shipment }, { entities: sampleCarriers });
  assert.equal(carrierPlan.ok, true);
  assert.equal(carrierPlan.result.carrier_code, "SF");

  const noCarrier = invoke(
    "ecommerce-outbound.logistics.select-carrier",
    { shipment: { ...shipment, destination: { ...shipment.destination, province: "西藏自治区" } } },
    { entities: sampleCarriers },
  );
  assert.equal(noCarrier.ok, false);
  assert.equal(noCarrier.error.code, "no_eligible_carrier");

  const dispatchStarted = Date.now();
  const dispatched = invoke("ecommerce-outbound.logistics.dispatch", {
    shipment: {
      ...shipment,
      handover_at: new Date(dispatchStarted + 60 * 60 * 1000).toISOString(),
    },
    carrier_plan: carrierPlan.result,
  });
  assert.equal(dispatched.ok, true);
  const dispatchedAt = Date.parse(dispatched.result.dispatched_at);
  assert.match(dispatched.result.dispatched_at, /\+08:00$/);
  assert.ok(dispatchedAt >= dispatchStarted && dispatchedAt <= Date.now());
  assert.equal(dispatched.result.waybill_no, "WB-SF-SH-ORD-1001");
  assert.equal(dispatched.result.masked_recipient.phone, "138****8000");

  const pickedUpAt = "2026-12-07T10:46:00Z";
  const latestScanAt = "2026-12-07T18:48:10+08:00";
  const historicalDispatch = {
    ...dispatched.result,
    dispatched_at: "2026-12-07T18:45:58.187+08:00",
    promised_delivery_by: "2026-12-08T18:45:58.187+08:00",
  };

  const badDispatch = invoke("ecommerce-outbound.logistics.dispatch", { shipment, carrier_plan: {} });
  assert.equal(badDispatch.ok, false);
  assert.equal(badDispatch.error.code, "carrier_plan_missing");

  const tracked = invoke("ecommerce-outbound.logistics.track", {
    dispatch_record: historicalDispatch,
    scan_events: {
      events: [
        { timestamp: pickedUpAt, location: "杭州集散中心", status: "picked_up" },
        { timestamp: latestScanAt, location: "杭州余杭网点", status: "signed" },
      ],
    },
  });
  assert.equal(tracked.ok, true);
  assert.equal(tracked.result.has_exception, false);

  const unordered = invoke("ecommerce-outbound.logistics.track", {
    dispatch_record: dispatched.result,
    scan_events: {
      events: [
        { timestamp: latestScanAt, location: "网点", status: "signed" },
        { timestamp: pickedUpAt, location: "中心", status: "picked_up" },
      ],
    },
  });
  assert.equal(unordered.ok, false);
  assert.equal(unordered.error.code, "unordered_scan_events");

  const receipt = invoke("ecommerce-outbound.logistics.deliver", {
    shipment,
    dispatch_record: dispatched.result,
    tracking_timeline: tracked.result,
  });
  assert.equal(receipt.ok, true);
  assert.equal(receipt.result.receipt_no, "DR-SH-ORD-1001");
  assert.equal(receipt.result.status, "signed");
  assert.equal(receipt.result.signed_at, latestScanAt);

  const badDeliver = invoke("ecommerce-outbound.logistics.deliver", {
    shipment,
    dispatch_record: {},
    tracking_timeline: tracked.result,
  });
  assert.equal(badDeliver.ok, false);
  assert.equal(badDeliver.error.code, "shipment_not_dispatched");

  // Authorize passes cleanly when no exception (exception_report omitted)
  assert.equal(
    invoke("ecommerce-outbound.logistics.authorize", {
      contract: "logistics-delivery",
      operation: "ecommerce-outbound.logistics-deliver",
      context: { shipment_no: shipment.shipment_no },
      facts: { dispatch: { result: dispatched.result }, tracking: { result: tracked.result } },
    }).result.allowed,
    true,
  );

  // Authorize rejects when exception exists without exception_report
  const excTracked = invoke("ecommerce-outbound.logistics.track", {
    dispatch_record: dispatched.result,
    scan_events: {
      events: [
        { timestamp: pickedUpAt, location: "中心", status: "picked_up" },
        { timestamp: latestScanAt, location: "网点", status: "address_issue", note: "电话无人接听" },
      ],
    },
  }).result;
  assert.equal(excTracked.has_exception, true);
  assert.equal(
    invoke("ecommerce-outbound.logistics.authorize", {
      contract: "logistics-delivery",
      operation: "ecommerce-outbound.logistics-deliver",
      context: { shipment_no: shipment.shipment_no },
      facts: { dispatch: { result: dispatched.result }, tracking: { result: excTracked } },
    }).result.allowed,
    false,
  );
  // Authorize rejects $completion without human_confirmation
  assert.equal(
    invoke("ecommerce-outbound.logistics.authorize", {
      contract: "logistics-delivery",
      operation: "$completion",
      context: { shipment_no: shipment.shipment_no },
      facts: {
        dispatch: { result: dispatched.result },
        tracking: { result: tracked.result },
        delivery_receipt: { result: receipt.result },
      },
    }).result.allowed,
    false,
  );
  // Authorize allows $completion with human_confirmation
  assert.equal(
    invoke("ecommerce-outbound.logistics.authorize", {
      contract: "logistics-delivery",
      operation: "$completion",
      context: { shipment_no: shipment.shipment_no },
      facts: {
        dispatch: { result: dispatched.result },
        tracking: { result: tracked.result },
        delivery_receipt: { result: receipt.result, human_confirmation: "sign-1" },
      },
    }).result.allowed,
    true,
  );
});
