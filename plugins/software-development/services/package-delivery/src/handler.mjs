// software-development.package-delivery：受托交付，实现在共享库 delivery-observer。
import { observeDelivery } from "#shared/delivery-observer";

export const handlers = {
  "software-development.package-delivery": observeDelivery("software-development.package-delivery"),
};
