import { check } from "#shared/check";

export const handlers = { "order-check.stock": check("stock") };
