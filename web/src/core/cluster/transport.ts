// How the cluster pages talk to a Control. The token stays in this closure and in the
// Authorization header, never in an address. A write whose answer got lost is neither a success
// nor a failure, so every error says what is known about it.
import type { Row } from "../../sdk/rpc-types";

export type Scope = { project_id: string; service: string; version: number };

/** `refused`: nothing happened. `not_applied`: nothing happened, and the same command may be
 * sent again. `unknown`: it may have happened. */
export type Outcome = "refused" | "not_applied" | "unknown";

export class CallError extends Error {
  constructor(
    readonly code: string,
    readonly outcome: Outcome,
  ) {
    super(code);
    this.name = "CallError";
  }
}

export interface Transport {
  call(method: string, params?: Row, signal?: AbortSignal): Promise<Row>;
  transact(request_id: string, action: Row): Promise<Row>;
  feed(cursor: number, wait: number, signal: AbortSignal): Promise<Row>;
}

const PATIENCE_MS = 20_000;

/** The Control may be published below a path, alone or as one service of a catalog. */
export function pageBase(address: string): URL {
  const base = new URL(".", address);
  base.search = "";
  base.hash = "";
  return base;
}

/** What an answer other than 200 says about the call. */
export function refusal(status: number, body: unknown): CallError {
  const data = (body as Row | undefined)?.error?.data;
  if (typeof data?.code === "string") {
    if (data.outcome === "unknown" || data.code === "request_failed")
      return new CallError(data.code, "unknown");
    return new CallError(data.code, data.retryable ? "not_applied" : "refused");
  }
  // Somebody between the page and the Control answered.
  if (status === 401 || status === 403)
    return new CallError("denied", "refused");
  if (status === 429) return new CallError("busy", "not_applied");
  if (status >= 500) return new CallError("no_answer", "unknown");
  return new CallError("http_" + status, "refused");
}

export function createTransport(
  base: URL,
  token: string,
  scope: Scope,
  patience = PATIENCE_MS,
): Transport {
  async function send(
    path: string,
    init: RequestInit,
    limit: number,
    signal?: AbortSignal,
  ): Promise<Row> {
    const timeout = AbortSignal.timeout(limit);
    let response: Response;
    let body: unknown;
    try {
      response = await fetch(new URL(path, base), {
        ...init,
        headers: { ...init.headers, authorization: "Bearer " + token },
        redirect: "error",
        cache: "no-store",
        credentials: "omit",
        signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
      });
      const text = await response.text();
      try {
        body = JSON.parse(text);
      } catch {
        body = undefined;
      }
    } catch {
      throw new CallError("no_answer", "unknown");
    }
    if (!response.ok) throw refusal(response.status, body);
    if (!body || typeof body !== "object")
      throw new CallError("no_answer", "unknown");
    return body as Row;
  }

  async function rpc(method: string, params: Row, signal?: AbortSignal) {
    const answer = await send(
      "rpc",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
      },
      patience,
      signal,
    );
    if (answer.error) throw refusal(200, answer);
    return answer.result as Row;
  }

  return {
    call: (method, params, signal) =>
      rpc("service." + method, { ...scope, ...params }, signal),
    transact: (request_id, action) =>
      rpc("service.transaction", { request_id, action }),
    feed(cursor, wait, signal) {
      const query = new URLSearchParams({
        project_id: scope.project_id,
        service: scope.service,
        version: String(scope.version),
        cursor: String(cursor),
        wait: String(wait),
      });
      return send(
        "service/feed?" + query,
        {},
        wait * 1000 + PATIENCE_MS,
        signal,
      );
    },
  };
}
