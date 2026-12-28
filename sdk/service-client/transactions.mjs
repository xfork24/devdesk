// Transaction-only Control endpoints have a separate client because transport
// retries are unsafe at the external dispatch boundary.
import { ServiceError } from "./index.mjs";

function exactNumbers(_, value) {
  if (
    typeof value === "number" &&
    (!Number.isFinite(value) ||
      (Number.isInteger(value) && !Number.isSafeInteger(value)))
  ) {
    throw new RangeError("Transaction integer exceeds safe precision");
  }
  return value;
}

export function createTransactionClient({
  baseUrl,
  token,
  fetch: send = globalThis.fetch,
}) {
  if (!baseUrl || !token) throw new TypeError("baseUrl and token are required");
  const origin = new URL(baseUrl);
  if (
    !["https:", "http:"].includes(origin.protocol) ||
    origin.username ||
    origin.password ||
    origin.pathname !== "/" ||
    origin.search ||
    origin.hash
  ) {
    throw new TypeError("Expected a Control origin");
  }

  async function invoke(path, { body, lease, signal } = {}) {
    const response = await send(origin.origin + path, {
      method: body ? "POST" : "GET",
      headers: {
        authorization: `Bearer ${token}`,
        ...(body ? { "content-type": "application/json" } : {}),
        ...(lease ? { "x-lease": lease } : {}),
      },
      body: body ? JSON.stringify(body, exactNumbers) : undefined,
      redirect: "error",
      credentials: "omit",
      cache: "no-store",
      signal,
    });
    let result;
    try {
      result = JSON.parse(
        await response.text(),
        body ? exactNumbers : undefined,
      );
    } catch (error) {
      if (response.ok) throw error;
    }
    if (!response.ok || result?.error) {
      const data = result?.error?.data;
      throw new ServiceError(
        data?.code ?? "http_error",
        result?.error?.message ?? data?.code ?? `HTTP ${response.status}`,
        { status: response.status, data },
      );
    }
    if (!result || typeof result !== "object" || Array.isArray(result))
      throw new ServiceError("invalid_response", "Invalid Control response");
    return result;
  }

  return {
    openapi({ signal } = {}) {
      return invoke("/transactions/openapi.json", { signal });
    },
    async execute(requestId, body, { lease, signal, rpc = false } = {}) {
      if (
        !/^[a-zA-Z0-9_-]{1,256}$/.test(requestId) ||
        typeof requestId !== "string"
      )
        throw new TypeError("Invalid transaction request id");
      if (!body || typeof body !== "object" || Array.isArray(body))
        throw new TypeError("A transaction request is required");
      const response = await invoke(
        rpc ? "/rpc" : `/transactions/${requestId}`,
        {
          body: rpc
            ? {
                jsonrpc: "2.0",
                id: requestId,
                method: "service.transaction",
                params: { request_id: requestId, action: body },
              }
            : body,
          lease,
          signal,
        },
      );
      if (
        rpc &&
        (response.id !== requestId ||
          response.jsonrpc !== "2.0" ||
          !response.result ||
          typeof response.result !== "object" ||
          Array.isArray(response.result))
      )
        throw new ServiceError(
          "invalid_response",
          "Invalid transaction response",
        );
      const result = rpc ? response.result : response;
      if (
        "dispatch" in result &&
        (result.replay ||
          body.command?.kind !== "dispatch" ||
          !result.dispatch ||
          result.dispatch.key !== body.command.key ||
          result.attempt !== body.command.attempt)
      ) {
        throw new ServiceError(
          "invalid_dispatch",
          "Unexpected dispatch response",
        );
      }
      return result;
    },
  };
}
