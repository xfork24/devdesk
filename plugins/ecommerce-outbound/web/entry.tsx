import { OrdersQueuePage } from "./src/OrdersQueue";
import { FulfillmentWorkbenchPage } from "./src/FulfillmentWorkbench";
import { OutboundSettingsPage } from "./src/OutboundSettings";

export function OrdersQueue() {
  return <OrdersQueuePage />;
}

export function FulfillmentWorkbench() {
  return <FulfillmentWorkbenchPage />;
}

export function OutboundSettings() {
  return <OutboundSettingsPage />;
}
