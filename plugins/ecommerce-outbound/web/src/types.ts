import type { Row } from "@devdesk/web-sdk";

export const DOMAIN_ID = "ecommerce-outbound";

export const ENTITY_TYPES = {
  order: "ecommerce-outbound.order:1",
  salesOrder: "ecommerce-outbound.sales-order:1",
  shipment: "ecommerce-outbound.shipment:1",
  deliveryReceipt: "ecommerce-outbound.delivery-receipt:1",
  warehouse: "ecommerce-outbound.warehouse:1",
  carrier: "ecommerce-outbound.carrier:1",
  stockItem: "ecommerce-outbound.stock-item:1",
} as const;

export const WORKFLOW_REFS = {
  orderPlacement: "ecommerce-outbound.workflow-order-placement:1",
  warehouseOperations: "ecommerce-outbound.workflow-warehouse-operations:2",
  logisticsDelivery: "ecommerce-outbound.workflow-logistics-delivery:2",
} as const;

export const CONTRIBUTIONS = {
  orders: "ecommerce-outbound.orders",
  fulfillment: "ecommerce-outbound.fulfillment",
  settings: "ecommerce-outbound.settings",
  workbench: "ecommerce-outbound.workbench",
} as const;

export type EntityItem = {
  id: string;
  project_id: string;
  type_ref: string;
  revision: number;
  data: Row;
  relations?: Record<string, string[]>;
  workflow?: {
    active?: boolean;
    last?: {
      id: string;
      status: string;
      workflow_ref?: string;
    } | null;
  };
};

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}
