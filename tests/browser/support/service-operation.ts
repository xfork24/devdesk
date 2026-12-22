import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { Request } from "@playwright/test";

// Read both inline declarations and v3 services/<name>/service.json as the SDK does.
const layout = new URL("../../../sdk/domain/lib/layout.mjs", import.meta.url);
const { mergeServices } = await import(layout.href);
function readServices(name: string) {
  const root = new URL("../../../plugins/" + name + "/", import.meta.url);
  const manifest = JSON.parse(
    readFileSync(new URL("domain.json", root), "utf8"),
  );
  return mergeServices(fileURLToPath(root), manifest).sourceContracts;
}
const services = [
  ...readServices("software-development"),
  ...readServices("domain-onboarding"),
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
