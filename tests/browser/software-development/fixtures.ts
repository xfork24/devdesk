import { softwarePackage } from "../support/artifacts";
import { test as kernel } from "../support/kernel";

// Business regressions use the supported trusted inline mode. The sandbox suite
// installs the published archives directly and exercises the iframe transport.
export const test = kernel.extend({
  domainPackages: [softwarePackage],
  trustedInlinePackages: true,
});
export { expect } from "@playwright/test";
