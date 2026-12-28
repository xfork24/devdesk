// A handler supplies business facts only. Routing, privileges and compensation
// come from the signed declaration, the deployment and the original receipt.
function item(input) {
  if (
    !input ||
    Object.keys(input).some(
      (k) => !["key", "payload", "units", "expires_at"].includes(k),
    )
  )
    throw new TypeError("Invalid transaction fields");
  const { key, payload, units, expires_at } = input;
  if (
    typeof key !== "string" ||
    !key ||
    key.trim() !== key ||
    new TextEncoder().encode(key).length > 256 ||
    !payload ||
    typeof payload !== "object" ||
    Array.isArray(payload) ||
    ![units, expires_at].every((n) => Number.isSafeInteger(n) && n > 0)
  )
    throw new TypeError("Invalid transaction item");
  return { key, payload, units, expires_at };
}
export function transaction(operation, facts) {
  if (typeof operation !== "string" || !operation.trim())
    throw new TypeError("Missing transaction operation");
  const effect = { kind: "transaction", operation };
  if (!Array.isArray(facts)) return { ...effect, ...item(facts) };
  const items = facts.map(item);
  if (
    !items.length ||
    items.length > 128 ||
    new Set(items.map((v) => v.key)).size !== items.length
  )
    throw new TypeError("Invalid independent batch");
  return { ...effect, items };
}
