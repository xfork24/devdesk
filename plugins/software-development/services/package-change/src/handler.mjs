// software-development.package-change：受托交付，实现在共享库 delivery-observer。
import { observeDelivery } from "#shared/delivery-observer";

export const handlers = {
  "software-development.package-change": observeDelivery("software-development.package-change"),
};
