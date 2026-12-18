import { readFileSync } from "node:fs";
import type { Request } from "@playwright/test";

function readPackage(name: string) {
  return JSON.parse(
    readFileSync(new URL("../../../plugins/" + name, import.meta.url), "utf8"),
  );
}
const services = [
  ...readPackage("software-development/domain.json").services,
  ...readPackage("domain-onboarding/domain.json").services,
];

// Test doubles model the selected resource, not the HTTP envelope. Decode
// against the package under test and reject unknown or misclassified methods.
export function operationCall(request: Request) {
  const call = request.postDataJSON();
  if (!["service.query", "service.command"].includes(call?.method)) return call;
  const { service, version, operation, input, ...scope } = call.params;
  const declaration = services.find(
    (item) => item.id === service && item.version === version,
  )?.operations[operation];
  if (
    !declaration ||
    declaration.effect ||
    call.method !== "service." + declaration.kind
  )
    throw Error("Undeclared workbench operation " + operation);
  return {
    ...call,
    method: declaration.target,
    params: { ...input, ...scope, ...declaration.fixed },
  };
}
