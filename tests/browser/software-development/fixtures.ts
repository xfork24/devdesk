import { softwarePackage } from "../support/artifacts";
import { test as kernel } from "../support/kernel";

// The software development cases run on the software package: installed and activated
// on a formal Host, with its workbench as the page under test.
export const test = kernel.extend({
  domainPackages: [softwarePackage],
});
export { expect } from "@playwright/test";
