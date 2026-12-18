const filled = (value) => typeof value === "string" && value.trim().length > 0;

export const handlers = {
  "p4-order-intake.validate-order"({ order }) {
    const details = order["order-data"];
    const findings = [];
    if (!filled(details["shipping-address"])) findings.push("缺收货地址");
    if (!filled(details.product)) findings.push("缺商品");
    if (!Number.isInteger(details.quantity)) findings.push("缺有效数量");
    return { "order-number": order["order-number"], passed: findings.length === 0, findings };
  },

  "p4-order-intake.reject-order"({ check }) {
    const error = new Error(check.findings.join("，"));
    error.code = "order_fields_missing";
    throw error;
  },

  "p4-order-intake.create-sale"({ order, check, review }) {
    const number = order["order-number"];
    if (check.passed !== true || review.approved !== true ||
        check["order-number"] !== number || review["order-number"] !== number) {
      throw new Error("按原订单核对校验与审核证据失败");
    }
    return { "sales-order-number": `SO-${number}`, "order-number": number };
  },
};
