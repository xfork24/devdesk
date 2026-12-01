import { OrdersQueuePage } from "./src/OrdersQueue";
import { FulfillmentWorkbenchPage } from "./src/FulfillmentWorkbench";
import { OutboundSettingsPage } from "./src/OutboundSettings";
import { OutboundWorkbenchPage } from "./src/OutboundWorkbench";

export function OrdersQueue() {
  return <OrdersQueuePage />;
}

export function FulfillmentWorkbench() {
  return <FulfillmentWorkbenchPage />;
}

export function OutboundSettings() {
  return <OutboundSettingsPage />;
}

export function OutboundWorkbench() {
  return <OutboundWorkbenchPage />;
}
