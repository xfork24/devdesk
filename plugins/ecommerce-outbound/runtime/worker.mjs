// Domain handlers for ecommerce-outbound.
// Zero dependencies, no filesystem/network I/O; loaded by the kernel worker bootstrap.

const MAX_PACKAGE_WEIGHT_KG = 30;
const MAX_PACKAGE_VOLUME_CM3 = 50000;
const RECEIPT_SCAN_STATUSES = new Set(["signed", "refused", "damaged"]);
const EXCEPTION_STATUSES = new Set([
  "exception",
  "damaged",
  "lost",
  "address_issue",
  "delayed",
]);

function reject(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function round2(value) {
  return Math.round((Number(value) + Number.EPSILON) * 100) / 100;
}

function entitiesOf(core, typeRef) {
  const list = Array.isArray(core?.entities) ? core.entities : [];
  return list
    .filter((entity) => entity?.type_ref === typeRef && entity?.data)
    .map((entity) => entity.data);
}

function stockBySku(core) {
  const map = new Map();
  for (const item of entitiesOf(core, "ecommerce-outbound.stock-item:1")) {
    if (typeof item.sku === "string" && item.sku.trim()) {
      map.set(item.sku, item);
    }
  }
  return map;
}

function beijingTime(instant = Date.now()) {
  const beijingOffsetMs = 8 * 60 * 60 * 1000;
  return new Date(instant + beijingOffsetMs).toISOString().replace("Z", "+08:00");
}

function deadlineAfterHours(iso, hours) {
  const base = Date.parse(iso);
  if (!Number.isFinite(base)) {
    throw reject("invalid_timestamp", `无效时间格式：${iso}`);
  }
  return beijingTime(base + hours * 3600 * 1000);
}

function mergeOrder(order, corrected) {
  if (!order || typeof order !== "object") {
    throw reject("invalid_order_structure", "订单结构不合法：缺少订单对象");
  }
  if (!corrected || typeof corrected !== "object") return order;
  const patch = {};
  for (const key of [
    "customer_name",
    "customer_phone",
    "service_level",
    "items",
    "discount",
    "shipping_fee",
    "total_amount",
    "payment_status",
    "notes",
  ]) {
    if (corrected[key] !== undefined && corrected[key] !== null) {
      patch[key] = corrected[key];
    }
  }
  return {
    ...order,
    ...patch,
    address:
      corrected.address && typeof corrected.address === "object"
        ? { ...(order.address || {}), ...corrected.address }
        : order.address,
    order_number: order.order_number,
    created_at: order.created_at,
  };
}

function validateOrderData(order, core) {
  if (!order || typeof order !== "object") {
    throw reject("invalid_order_structure", "订单结构不合法：缺少订单对象");
  }
  if (typeof order.order_number !== "string" || !order.order_number.trim()) {
    throw reject("invalid_order_structure", "订单结构不合法：缺少订单号");
  }
  if (typeof order.customer_name !== "string" || !order.customer_name.trim()) {
    throw reject("invalid_order_structure", "订单结构不合法：缺少客户姓名");
  }
  if (typeof order.customer_phone !== "string" || !order.customer_phone.trim()) {
    throw reject("invalid_order_structure", "订单结构不合法：缺少联系电话");
  }
  if (!order.address || typeof order.address !== "object") {
    throw reject("invalid_order_structure", "订单结构不合法：缺少收货地址对象");
  }
  if (!Array.isArray(order.items) || order.items.length === 0) {
    throw reject("invalid_order_structure", "订单结构不合法：商品明细为空");
  }
  if (
    typeof order.discount !== "number" ||
    order.discount < 0 ||
    typeof order.shipping_fee !== "number" ||
    order.shipping_fee < 0 ||
    typeof order.total_amount !== "number" ||
    order.total_amount < 0
  ) {
    throw reject("invalid_order_structure", "订单结构不合法：金额字段无效");
  }
  if (!["standard", "express"].includes(order.service_level)) {
    throw reject("invalid_order_structure", "订单结构不合法：服务等级不受支持");
  }

  let subtotal = 0;
  for (const item of order.items) {
    if (
      !item ||
      typeof item !== "object" ||
      typeof item.sku !== "string" ||
      !item.sku.trim() ||
      !Number.isInteger(item.quantity) ||
      item.quantity <= 0 ||
      typeof item.unit_price !== "number" ||
      item.unit_price < 0
    ) {
      throw reject("invalid_order_structure", "订单结构不合法：商品行字段无效");
    }
    subtotal += item.quantity * item.unit_price;
  }

  const issues = [];
  const computedTotal = round2(subtotal - order.discount + order.shipping_fee);
  if (Math.abs(computedTotal - round2(order.total_amount)) > 0.01) {
    issues.push({
      code: "amount_mismatch",
      field: "total_amount",
      message: `订单总额 ${order.total_amount} 与计算值 ${computedTotal} 不一致`,
      correctable: true,
    });
  }

  for (const part of ["province", "city", "district", "street"]) {
    if (typeof order.address[part] !== "string" || !order.address[part].trim()) {
      issues.push({
        code: "missing_address_field",
        field: `address.${part}`,
        message: `收货地址缺少 ${part}`,
        correctable: true,
      });
    }
  }

  if (order.payment_status !== "paid") {
    issues.push({
      code: "payment_not_settled",
      field: "payment_status",
      message: `支付状态为 ${order.payment_status || "unknown"}，尚未完成支付`,
      correctable: true,
    });
  }

  const catalog = stockBySku(core);
  const stockSummary = [];
  for (const item of order.items) {
    const stock = catalog.get(item.sku);
    if (!stock) {
      issues.push({
        code: "unknown_sku",
        field: `items.${item.sku}`,
        message: `商品 ${item.sku} 不在库存目录中`,
        correctable: false,
      });
      stockSummary.push({
        sku: item.sku,
        requested: item.quantity,
        available: 0,
        exists: false,
      });
      continue;
    }
    const available = (stock.warehouses || []).reduce(
      (sum, entry) => sum + (Number(entry.available_qty) || 0),
      0,
    );
    stockSummary.push({
      sku: item.sku,
      requested: item.quantity,
      available,
      exists: true,
    });
    if (available < item.quantity) {
      issues.push({
        code: "insufficient_stock",
        field: `items.${item.sku}`,
        message: `商品 ${item.sku} 可售库存 ${available} 小于订购数量 ${item.quantity}`,
        correctable: false,
      });
    }
  }

  return {
    valid: issues.length === 0,
    status: issues.length === 0 ? "passed" : "issues_found",
    order_number: order.order_number,
    computed_total: computedTotal,
    issues,
    stock_summary: stockSummary,
  };
}

function reviewIndicatesApproval(result) {
  if (typeof result === "string") {
    const trimmed = result.trim();
    if (!trimmed) return false;
    if (/结论[：:]\s*(拒绝|不通过|需补充|需要补充)/.test(trimmed)) return false;
    return /结论[：:]\s*通过|\bapproved?\b/i.test(trimmed);
  }
  if (result && typeof result === "object") {
    if (result.decision) return result.decision === "approve";
    if (typeof result.approved === "boolean") return result.approved;
  }
  return false;
}

function reportIndicatesPass(result) {
  if (typeof result === "string") {
    const trimmed = result.trim();
    if (!trimmed) return false;
    if (/结论[：:]\s*(不通过|拒绝|异常|失败)/.test(trimmed)) return false;
    return /结论[：:]\s*(通过|合格)|\bpass(ed)?\b/i.test(trimmed);
  }
  if (result && typeof result === "object") {
    if (typeof result.passed === "boolean") return result.passed;
    if (result.decision) return result.decision === "pass" || result.decision === "approve";
  }
  return false;
}

function chooseBoxSize(volumeCm3, weightKg) {
  if (volumeCm3 <= 5000 && weightKg <= 2) return "S";
  if (volumeCm3 <= 15000 && weightKg <= 8) return "M";
  if (volumeCm3 <= 30000 && weightKg <= 18) return "L";
  return "XL";
}

function maskName(name) {
  const text = String(name || "").trim();
  if (text.length <= 1) return "*";
  return `${text[0]}${"*".repeat(Math.min(text.length - 1, 3))}`;
}

function maskPhone(phone) {
  const digits = String(phone || "").trim();
  if (digits.length < 7) return "****";
  return `${digits.slice(0, 3)}****${digits.slice(-4)}`;
}

export const handlers = {
  "ecommerce-outbound.order.validate"(input, core) {
    const merged = mergeOrder(input?.order, input?.corrected_order);
    return validateOrderData(merged, core);
  },

  "ecommerce-outbound.order.accept"(input, core) {
    const merged = mergeOrder(input?.order, input?.corrected_order);
    const check = validateOrderData(merged, core);
    if (!check.valid) {
      throw reject(
        "corrected_order_invalid",
        `更正后的订单不合法：${check.issues.map((issue) => issue.message).join("；")}`,
      );
    }
    const catalog = stockBySku(core);
    const shipHours = merged.service_level === "express" ? 24 : 48;
    const promisedShipBy = deadlineAfterHours(merged.created_at, shipHours);
    return {
      sales_order_no: `SO-${merged.order_number}`,
      order_number: merged.order_number,
      customer_name: merged.customer_name,
      customer_phone: merged.customer_phone,
      service_level: merged.service_level,
      address: {
        province: merged.address.province.trim(),
        city: merged.address.city.trim(),
        district: merged.address.district.trim(),
        street: merged.address.street.trim(),
      },
      items: merged.items.map((item) => {
        const stock = catalog.get(item.sku);
        return {
          sku: item.sku,
          name: item.name || stock.name,
          quantity: item.quantity,
          reserved_qty: item.quantity,
          unit_price: item.unit_price,
          weight_kg: stock.weight_kg,
          volume_cm3: stock.volume_cm3,
          fragile: Boolean(stock.fragile),
        };
      }),
      total_amount: check.computed_total,
      promised_ship_by: promisedShipBy,
      accepted_at: beijingTime(),
    };
  },

  "ecommerce-outbound.order.authorize"(input) {
    const { operation, facts } = input || {};
    const check = facts?.order_check?.result;
    if (!check) {
      return { allowed: false, reason: "缺少订单校验事实" };
    }
    const hasUncorrectable =
      Array.isArray(check.issues) &&
      check.issues.some((issue) => issue.correctable !== true);
    if (check.valid !== true) {
      if (hasUncorrectable) {
        return { allowed: false, reason: "订单存在不可更正的校验问题，禁止生成销售订单" };
      }
      if (!facts?.corrected_order?.result) {
        return { allowed: false, reason: "订单校验未通过且缺少更正后的订单" };
      }
    }
    const review = facts?.order_review;
    if (!review || !reviewIndicatesApproval(review.result)) {
      return { allowed: false, reason: "订单审核未通过" };
    }
    if (!review.human_confirmation) {
      return { allowed: false, reason: "订单审核结论尚未经人工确认" };
    }
    if (operation === "$completion" && !facts?.sales_order?.result?.sales_order_no) {
      return { allowed: false, reason: "尚未生成销售订单" };
    }
    return { allowed: true };
  },

  "ecommerce-outbound.warehouse.allocate"(input, core) {
    const salesOrder = input?.sales_order;
    if (
      !salesOrder ||
      typeof salesOrder !== "object" ||
      typeof salesOrder.sales_order_no !== "string" ||
      !salesOrder.address?.province ||
      !Array.isArray(salesOrder.items) ||
      salesOrder.items.length === 0
    ) {
      throw reject("allocation_input_mismatch", "分配输入与销售订单不一致");
    }

    const activeWarehouses = entitiesOf(core, "ecommerce-outbound.warehouse:1").filter(
      (wh) => wh.active === true,
    );
    const warehouseByCode = new Map(activeWarehouses.map((wh) => [wh.code, wh]));
    const catalog = stockBySku(core);
    const province = salesOrder.address.province;

    const wholeCandidates = activeWarehouses
      .map((wh) => {
        let totalAvail = 0;
        const matched = [];
        for (const item of salesOrder.items) {
          const stock = catalog.get(item.sku);
          const slot = stock?.warehouses?.find((entry) => entry.warehouse_code === wh.code);
          if (!slot || (Number(slot.available_qty) || 0) < item.quantity) {
            return null;
          }
          totalAvail += Number(slot.available_qty) || 0;
          matched.push({
            sku: item.sku,
            name: item.name,
            requested_qty: item.quantity,
            allocated_qty: item.quantity,
            shortage_qty: 0,
            warehouse_code: wh.code,
            bin_location: slot.bin_location,
          });
        }
        return {
          code: wh.code,
          sameProvince: wh.province === province ? 1 : 0,
          totalAvail,
          lines: matched,
        };
      })
      .filter(Boolean)
      .sort(
        (a, b) =>
          b.sameProvince - a.sameProvince ||
          b.totalAvail - a.totalAvail ||
          a.code.localeCompare(b.code),
      );

    if (wholeCandidates.length > 0) {
      const winner = wholeCandidates[0];
      return {
        sales_order_no: salesOrder.sales_order_no,
        primary_warehouse: winner.code,
        split_warehouse: false,
        has_shortage: false,
        lines: winner.lines,
        shortages: [],
      };
    }

    const lines = [];
    const shortages = [];
    const warehousesUsed = new Set();
    for (const item of salesOrder.items) {
      const stock = catalog.get(item.sku);
      const slots = (stock?.warehouses || [])
        .filter((entry) => warehouseByCode.has(entry.warehouse_code) && entry.available_qty > 0)
        .map((entry) => ({
          ...entry,
          sameProvince:
            warehouseByCode.get(entry.warehouse_code).province === province ? 1 : 0,
        }))
        .sort(
          (a, b) =>
            b.sameProvince - a.sameProvince ||
            b.available_qty - a.available_qty ||
            a.warehouse_code.localeCompare(b.warehouse_code),
        );
      let remaining = item.quantity;
      for (const slot of slots) {
        if (remaining <= 0) break;
        const take = Math.min(remaining, slot.available_qty);
        remaining -= take;
        warehousesUsed.add(slot.warehouse_code);
        lines.push({
          sku: item.sku,
          name: item.name,
          requested_qty: take,
          allocated_qty: take,
          shortage_qty: 0,
          warehouse_code: slot.warehouse_code,
          bin_location: slot.bin_location,
        });
      }
      if (remaining > 0) {
        shortages.push({
          sku: item.sku,
          name: item.name,
          shortage_qty: remaining,
        });
        lines.push({
          sku: item.sku,
          name: item.name,
          requested_qty: remaining,
          allocated_qty: 0,
          shortage_qty: remaining,
          warehouse_code: slots[0]?.warehouse_code || "UNASSIGNED",
          bin_location: "N/A",
        });
      }
    }

    const primary = [...warehousesUsed].sort()[0] || "UNASSIGNED";
    return {
      sales_order_no: salesOrder.sales_order_no,
      primary_warehouse: primary,
      split_warehouse: warehousesUsed.size > 1,
      has_shortage: shortages.length > 0,
      lines,
      shortages,
    };
  },

  "ecommerce-outbound.warehouse.pick"(input) {
    const plan = input?.allocation_plan;
    if (!plan || !Array.isArray(plan.lines) || plan.lines.length === 0) {
      throw reject("invalid_allocation_plan", "缺少有效的库存分配计划");
    }
    const shortList = Array.isArray(input?.short_picks)
      ? input.short_picks
      : Array.isArray(input?.short_picks?.items)
        ? input.short_picks.items
        : [];
    const shortByKey = new Map();
    for (const entry of shortList) {
      if (
        !entry ||
        typeof entry.sku !== "string" ||
        !Number.isInteger(entry.short_qty) ||
        entry.short_qty < 0
      ) {
        throw reject("invalid_short_pick", "短拣数量非法：必须为非负整数");
      }
      const key = entry.warehouse_code
        ? `${entry.warehouse_code}:${entry.sku}`
        : entry.sku;
      shortByKey.set(key, entry);
    }

    const lines = [];
    for (const line of plan.lines) {
      const specific = shortByKey.get(`${line.warehouse_code}:${line.sku}`);
      const generic = shortByKey.get(line.sku);
      const override = specific || generic;
      const shortQty = override ? override.short_qty : 0;
      if (shortQty > line.allocated_qty) {
        throw reject(
          "invalid_short_pick",
          `短拣数量非法：${line.sku} 短拣 ${shortQty} 超过分配数量 ${line.allocated_qty}`,
        );
      }
      lines.push({
        sku: line.sku,
        warehouse_code: line.warehouse_code,
        bin_location: line.bin_location,
        allocated_qty: line.allocated_qty,
        picked_qty: line.allocated_qty - shortQty,
        short_qty: shortQty,
        ...(override?.reason ? { reason: String(override.reason) } : {}),
      });
    }

    return {
      sales_order_no: plan.sales_order_no,
      warehouse_code: plan.primary_warehouse,
      has_short_pick: lines.some((line) => line.short_qty > 0),
      lines,
    };
  },

  "ecommerce-outbound.warehouse.pack"(input) {
    const salesOrder = input?.sales_order;
    const pickRecord = input?.pick_record;
    if (!salesOrder?.items || !pickRecord?.lines) {
      throw reject("invalid_pack_input", "装箱输入缺少销售订单或实拣记录");
    }
    const itemMeta = new Map(salesOrder.items.map((item) => [item.sku, item]));
    const pickedUnits = [];
    for (const line of pickRecord.lines) {
      if (line.picked_qty <= 0) continue;
      const meta = itemMeta.get(line.sku);
      if (!meta) {
        throw reject("invalid_pack_input", `实拣商品 ${line.sku} 不在销售订单中`);
      }
      if (meta.weight_kg > MAX_PACKAGE_WEIGHT_KG) {
        throw reject(
          "overweight_item",
          `商品 ${line.sku} 单件重量 ${meta.weight_kg} kg 超过单箱上限 ${MAX_PACKAGE_WEIGHT_KG} kg`,
        );
      }
      if (meta.volume_cm3 > MAX_PACKAGE_VOLUME_CM3) {
        throw reject(
          "oversized_item",
          `商品 ${line.sku} 单件体积 ${meta.volume_cm3} cm³ 超过单箱上限 ${MAX_PACKAGE_VOLUME_CM3} cm³`,
        );
      }
      pickedUnits.push({
        sku: line.sku,
        quantity: line.picked_qty,
        weight_kg: meta.weight_kg,
        volume_cm3: meta.volume_cm3,
        fragile: Boolean(meta.fragile),
      });
    }

    if (pickedUnits.length === 0) {
      throw reject("nothing_to_pack", "实拣数量为零，无法装箱");
    }

    const packages = [];
    const packGroup = (units, fragile) => {
      let current = { weight_kg: 0, volume_cm3: 0, items: new Map() };
      const flush = () => {
        if (current.items.size === 0) return;
        const weight = round2(current.weight_kg);
        const volume = round2(current.volume_cm3);
        packages.push({
          package_no: `PKG-${salesOrder.order_number}-${packages.length + 1}`,
          box_size: chooseBoxSize(volume, weight),
          weight_kg: weight,
          volume_cm3: volume,
          fragile,
          items: [...current.items.entries()].map(([sku, quantity]) => ({
            sku,
            quantity,
          })),
        });
        current = { weight_kg: 0, volume_cm3: 0, items: new Map() };
      };
      for (const unit of units) {
        for (let i = 0; i < unit.quantity; i++) {
          if (
            current.items.size > 0 &&
            (current.weight_kg + unit.weight_kg > MAX_PACKAGE_WEIGHT_KG ||
              current.volume_cm3 + unit.volume_cm3 > MAX_PACKAGE_VOLUME_CM3)
          ) {
            flush();
          }
          current.weight_kg += unit.weight_kg;
          current.volume_cm3 += unit.volume_cm3;
          current.items.set(unit.sku, (current.items.get(unit.sku) || 0) + 1);
        }
      }
      flush();
    };

    packGroup(
      pickedUnits.filter((u) => u.fragile),
      true,
    );
    packGroup(
      pickedUnits.filter((u) => !u.fragile),
      false,
    );

    const totalWeight = round2(packages.reduce((s, p) => s + p.weight_kg, 0));
    const totalVolume = round2(packages.reduce((s, p) => s + p.volume_cm3, 0));
    return {
      sales_order_no: salesOrder.sales_order_no,
      warehouse_code: pickRecord.warehouse_code,
      package_count: packages.length,
      total_weight_kg: totalWeight,
      total_volume_cm3: totalVolume,
      packages,
    };
  },

  "ecommerce-outbound.warehouse.handover"(input) {
    const salesOrder = input?.sales_order;
    const packingList = input?.packing_list;
    if (
      !packingList ||
      !Array.isArray(packingList.packages) ||
      packingList.packages.length === 0
    ) {
      throw reject("packing_list_missing", "装箱单缺失或未包含任何包裹");
    }
    if (!salesOrder?.sales_order_no || !salesOrder?.promised_ship_by) {
      throw reject("invalid_sales_order", "交接输入缺少有效的销售订单");
    }
    const handoverDeadline = deadlineAfterHours(salesOrder.promised_ship_by, -2);
    return {
      shipment_no: `SH-${salesOrder.order_number}`,
      sales_order_no: salesOrder.sales_order_no,
      order_number: salesOrder.order_number,
      warehouse_code: packingList.warehouse_code,
      service_level: salesOrder.service_level,
      destination: salesOrder.address,
      recipient_name: salesOrder.customer_name,
      recipient_phone: salesOrder.customer_phone,
      packages: packingList.packages,
      total_weight_kg: packingList.total_weight_kg,
      promised_ship_by: salesOrder.promised_ship_by,
      handover_deadline: handoverDeadline,
      handover_at: beijingTime(),
    };
  },

  "ecommerce-outbound.warehouse.authorize"(input) {
    const { operation, facts } = input || {};
    const allocation = facts?.allocation?.result;
    if (!allocation || allocation.has_shortage === true) {
      return { allowed: false, reason: "库存分配存在缺货，不能交接发货" };
    }
    const pick = facts?.pick?.result;
    if (!pick || pick.has_short_pick === true) {
      return { allowed: false, reason: "实拣存在短拣，禁止交接发货；请返工重新分配或取消" };
    }
    const pack = facts?.pack?.result;
    if (!pack || !(pack.package_count >= 1)) {
      return { allowed: false, reason: "装箱单缺失或未成功装箱" };
    }
    const qc = facts?.qc;
    if (!qc || !reportIndicatesPass(qc.result)) {
      return { allowed: false, reason: "出库质检未通过" };
    }
    if (!qc.human_confirmation) {
      return { allowed: false, reason: "出库质检报告尚未经人工确认" };
    }
    if (operation === "$completion" && !facts?.shipment?.result?.shipment_no) {
      return { allowed: false, reason: "尚未生成发货交接单" };
    }
    return { allowed: true };
  },

  "ecommerce-outbound.logistics.select-carrier"(input, core) {
    const shipment = input?.shipment;
    if (!shipment?.destination?.province || !(shipment.total_weight_kg > 0)) {
      throw reject("invalid_shipment", "发货单缺少目的地或有效重量");
    }
    const carriers = entitiesOf(core, "ecommerce-outbound.carrier:1");
    const province = shipment.destination.province;
    const weight = shipment.total_weight_kg;
    const desired = shipment.service_level;

    const candidates = [];
    for (const carrier of carriers) {
      if (carrier.active !== true) continue;
      if (!Array.isArray(carrier.provinces) || !carrier.provinces.includes(province)) continue;
      if (carrier.max_weight_kg < weight) continue;
      for (const service of carrier.services || []) {
        if (service.max_weight_kg < weight) continue;
        candidates.push({
          carrier_code: carrier.code,
          carrier_name: carrier.name,
          service_level: service.level,
          level_match: service.level === desired ? 1 : 0,
          transit_hours: service.transit_hours,
          max_weight_kg: Math.min(carrier.max_weight_kg, service.max_weight_kg),
        });
      }
    }

    if (candidates.length === 0) {
      throw reject(
        "no_eligible_carrier",
        `没有可用承运商覆盖 ${province} 且支持 ${weight} kg`,
      );
    }

    candidates.sort(
      (a, b) =>
        b.level_match - a.level_match ||
        a.transit_hours - b.transit_hours ||
        b.max_weight_kg - a.max_weight_kg ||
        a.carrier_code.localeCompare(b.carrier_code),
    );
    const chosen = candidates[0];
    return {
      shipment_no: shipment.shipment_no,
      carrier_code: chosen.carrier_code,
      carrier_name: chosen.carrier_name,
      service_level: chosen.service_level,
      estimated_transit_hours: chosen.transit_hours,
      max_weight_kg: chosen.max_weight_kg,
      estimated_delivery_by: deadlineAfterHours(shipment.handover_at, chosen.transit_hours),
    };
  },

  "ecommerce-outbound.logistics.dispatch"(input) {
    const shipment = input?.shipment;
    const carrierPlan = input?.carrier_plan;
    if (!carrierPlan?.carrier_code || !carrierPlan?.service_level) {
      throw reject("carrier_plan_missing", "承运方案缺失，无法发运");
    }
    if (!shipment?.shipment_no || !Array.isArray(shipment.packages)) {
      throw reject("invalid_shipment", "发货单数据不完整");
    }
    return {
      shipment_no: shipment.shipment_no,
      waybill_no: `WB-${carrierPlan.carrier_code}-${shipment.shipment_no}`,
      carrier_code: carrierPlan.carrier_code,
      carrier_name: carrierPlan.carrier_name,
      service_level: carrierPlan.service_level,
      dispatched_at: beijingTime(),
      promised_delivery_by: carrierPlan.estimated_delivery_by,
      masked_recipient: {
        name: maskName(shipment.recipient_name),
        phone: maskPhone(shipment.recipient_phone),
        province: shipment.destination.province,
        city: shipment.destination.city,
      },
      package_count: shipment.packages.length,
    };
  },

  "ecommerce-outbound.logistics.track"(input) {
    const dispatchRecord = input?.dispatch_record;
    const events = input?.scan_events?.events;
    if (!dispatchRecord?.waybill_no) {
      throw reject("shipment_not_dispatched", "缺少发运记录");
    }
    if (!Array.isArray(events) || events.length === 0) {
      throw reject("missing_scan_events", "扫描事件列表为空");
    }

    let previousTime = -Infinity;
    const exceptionCodes = [];
    const timeline = [];
    for (const event of events) {
      const ts = Date.parse(event?.timestamp);
      if (!Number.isFinite(ts)) {
        throw reject("unordered_scan_events", `扫描事件时间格式无效：${event?.timestamp}`);
      }
      if (ts < previousTime) {
        throw reject(
          "unordered_scan_events",
          `扫描事件时间无序：${event.timestamp} 早于前序事件`,
        );
      }
      previousTime = ts;
      if (EXCEPTION_STATUSES.has(event.status)) {
        exceptionCodes.push(event.status);
      }
      timeline.push({
        timestamp: event.timestamp,
        location: event.location,
        status: event.status,
        ...(event.note ? { note: event.note } : {}),
      });
    }

    const promised = Date.parse(dispatchRecord.promised_delivery_by);
    const overdue = Number.isFinite(promised) && previousTime > promised;
    if (overdue && !exceptionCodes.includes("overdue")) {
      exceptionCodes.push("overdue");
    }
    const latest = timeline[timeline.length - 1];
    return {
      shipment_no: dispatchRecord.shipment_no,
      waybill_no: dispatchRecord.waybill_no,
      event_count: timeline.length,
      latest_status: latest.status,
      has_exception: exceptionCodes.length > 0,
      overdue,
      exception_codes: exceptionCodes,
      timeline,
    };
  },

  "ecommerce-outbound.logistics.deliver"(input) {
    const shipment = input?.shipment;
    const dispatchRecord = input?.dispatch_record;
    const tracking = input?.tracking_timeline;
    if (!dispatchRecord?.waybill_no || !dispatchRecord?.dispatched_at) {
      throw reject("shipment_not_dispatched", "发货单尚未发运，无法生成签收凭证");
    }
    if (!tracking || !Array.isArray(tracking.timeline) || tracking.timeline.length === 0) {
      throw reject("missing_tracking_timeline", "缺少在途跟踪时间线");
    }
    const latest = tracking.timeline[tracking.timeline.length - 1];
    if (!RECEIPT_SCAN_STATUSES.has(latest.status)) {
      throw reject("delivery_scan_pending", "尚无签收、拒收或破损的实际扫描结果，无法生成签收凭证");
    }
    return {
      receipt_no: `DR-${shipment.shipment_no}`,
      shipment_no: shipment.shipment_no,
      waybill_no: dispatchRecord.waybill_no,
      carrier_code: dispatchRecord.carrier_code,
      status: latest.status,
      signed_by: shipment.recipient_name,
      signed_at: latest.timestamp,
      proof_ref: `PROOF-${dispatchRecord.waybill_no}`,
      had_exception: Boolean(tracking.has_exception),
      ...(latest.note ? { notes: latest.note } : {}),
    };
  },

  "ecommerce-outbound.logistics.authorize"(input) {
    const { operation, facts } = input || {};
    const dispatch = facts?.dispatch?.result;
    if (!dispatch?.waybill_no || !dispatch?.dispatched_at) {
      return { allowed: false, reason: "发货单尚未完成发运" };
    }
    const tracking = facts?.tracking?.result;
    if (!tracking) {
      return { allowed: false, reason: "缺少在途跟踪时间线" };
    }
    if (tracking.has_exception === true) {
      const exceptionReport = facts?.exception_report;
      if (!exceptionReport || !exceptionReport.result) {
        return {
          allowed: false,
          reason: "在途存在异常且尚未产出异常处理报告，禁止签收放行",
        };
      }
      if (
        typeof exceptionReport.result === "string" &&
        /结论[：:]\s*(阻塞|中止|无法签收|拒绝)/.test(exceptionReport.result)
      ) {
        return {
          allowed: false,
          reason: "异常处理报告结论为阻断签收，请先返工补充后续扫描事件或取消",
        };
      }
    }
    if (!RECEIPT_SCAN_STATUSES.has(tracking.latest_status)) {
      return { allowed: false, reason: "尚无签收、拒收或破损的实际扫描结果，无法生成签收凭证" };
    }
    if (operation === "$completion") {
      const receipt = facts?.delivery_receipt;
      if (!receipt?.result?.receipt_no) {
        return { allowed: false, reason: "尚未生成签收凭证" };
      }
      if (!receipt.human_confirmation) {
        return { allowed: false, reason: "签收凭证尚未经人工确认" };
      }
    }
    return { allowed: true };
  },
};
