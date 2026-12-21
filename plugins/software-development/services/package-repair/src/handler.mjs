// software-development.package-repair：受托交付，实现在共享库 delivery-observer。
import { observeDelivery } from "#shared/delivery-observer";

export const handlers = {
  "software-development.package-repair": observeDelivery("software-development.package-repair"),
};
