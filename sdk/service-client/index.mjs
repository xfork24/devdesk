// DevDesk domain service client. Runs on Node 24 and in browsers (fetch, streams, crypto.subtle).
// It never holds anything but the bearer token it is given, and it only talks to /rpc and /service/*.
const RETRIED_STATUS = new Set([429, 503]);

export class ServiceError extends Error {
  constructor(code, message, { status = 0, retryAfterMs = 0, data } = {}) {
    super(message);
    this.name = "ServiceError";
    this.code = code;
    this.status = status;
    this.retryAfterMs = retryAfterMs;
    this.data = data;
  }
}

const hex = (buffer) =>
  [...new Uint8Array(buffer)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
export const sha256Hex = async (bytes) =>
  hex(await globalThis.crypto.subtle.digest("SHA-256", bytes));
const defaultSleep = (ms, signal) =>
  new Promise((resolve, reject) => {
    signal?.throwIfAborted();
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", abort);
      resolve();
    }, ms);
    function abort() {
      clearTimeout(timer);
      reject(signal.reason);
    }
    signal?.addEventListener("abort", abort, { once: true });
  });

/**
 * @param {object} options
 * @param {string} options.baseUrl  Host origin, e.g. http://127.0.0.1:4317
 * @param {string} options.token    ds_... bearer token
 * @param {{project_id: string, service: string, version: number}} options.scope
 */
export function createServiceClient({
  baseUrl,
  token,
  scope,
  fetch: fetchImpl = globalThis.fetch,
  retry = {},
  sleep = defaultSleep,
}) {
  if (!baseUrl || !token || !scope)
    throw new TypeError("baseUrl, token and scope are required");
  const origin = baseUrl.replace(/\/+$/, "");
  const policy = { attempts: 4, baseDelayMs: 200, maxDelayMs: 5000, ...retry };
  const headers = (extra = {}) => ({
    authorization: `Bearer ${token}`,
    "x-devdesk-error-version": "2",
    ...extra,
  });

  const backoff = (attempt, error) =>
    Math.max(
      error?.retryAfterMs ?? 0,
      Math.min(policy.maxDelayMs, policy.baseDelayMs * 2 ** attempt),
    );

  if (!Number.isSafeInteger(policy.attempts) || policy.attempts < 1)
    throw new TypeError("retry.attempts must be a positive integer");
  async function withRetry(operation, signal) {
    for (let attempt = 0; ; attempt++) {
      signal?.throwIfAborted();
      try {
        return await operation();
      } catch (error) {
        signal?.throwIfAborted();
        const transient =
          error instanceof ServiceError
            ? RETRIED_STATUS.has(error.status) ||
              (error.status === 200 && error.data?.retryable === true)
            : !(error?.name === "AbortError");
        if (!transient || attempt + 1 >= policy.attempts) throw error;
        await sleep(backoff(attempt, error), signal);
      }
    }
  }

  async function failure(response) {
    let body;
    try {
      body = await response.json();
    } catch {
      body = null;
    }
    const error = body?.error ?? body;
    const retry = Number(response.headers.get("retry-after"));
    return new ServiceError(
      error?.data?.code ?? "http_error",
      error?.message ?? `HTTP ${response.status}`,
      {
        status: response.status,
        retryAfterMs: Number.isFinite(retry) ? retry * 1000 : 0,
        data: error?.data,
      },
    );
  }

  /** Calls service.<operation>. Resolves with the result; rejects with ServiceError. */
  function call(operation, params = {}, { signal } = {}) {
    return rpc(operation, params, signal, true);
  }

  async function rpc(operation, params, signal, retryAllowed) {
    const id = globalThis.crypto.randomUUID();
    const input = { ...params, ...scope };
    let body;
    try {
      body = JSON.stringify({
        jsonrpc: "2.0",
        id,
        method: "service." + operation,
        params: input,
      });
    } catch {
      throw new ServiceError("invalid_params", "请求无法编码");
    }
    const safe =
      ["get", "events", "requests", "approvals", "files"].includes(operation) ||
      (operation === "submit" && !!input.request_key) ||
      (operation === "upload.commit" && !!input.upload_id) ||
      (["upload.begin", "cancel", "answer", "respond"].includes(operation) &&
        !!input.command_id);
    const send = async () => {
      signal?.throwIfAborted();
      let response;
      try {
        response = await fetchImpl(origin + "/rpc", {
          method: "POST",
          headers: headers({ "content-type": "application/json" }),
          body,
          signal,
        });
      } catch (error) {
        signal?.throwIfAborted();
        if (safe || error?.name === "AbortError") throw error;
        throw new ServiceError("result_unknown", "结果未知，请先核对回执");
      }
      if (!response.ok) throw await failure(response);
      const reply = await response.json().catch(() => null);
      if (
        reply?.jsonrpc !== "2.0" ||
        reply.id !== id ||
        ("error" in reply
          ? "result" in reply || typeof reply.error?.message !== "string"
          : reply.result == null)
      ) {
        throw new ServiceError(
          safe ? "invalid_response" : "result_unknown",
          "应答格式或身份不符，请核对回执",
        );
      }
      if (reply.error)
        throw new ServiceError(
          reply.error.data?.code ?? "rpc_error",
          reply.error.message,
          {
            status: response.status,
            data: reply.error.data,
          },
        );
      return reply.result;
    };
    return safe && retryAllowed ? withRetry(send, signal) : send();
  }

  const query = (extra) =>
    new URLSearchParams({ ...scope, ...extra }).toString();

  /**
   * Chunks are keyed by upload id, offset and digest. A replay returns the
   * offset already stored by the Host. There is only one retry budget per chunk.
   */
  async function upload({
    name,
    bytes,
    commandId = globalThis.crypto.randomUUID(),
    signal,
  }) {
    const sha256 = await sha256Hex(bytes);
    const begin = (retryAllowed = true) =>
      rpc(
        "upload.begin",
        {
          name,
          size: bytes.byteLength,
          sha256,
          command_id: commandId,
          purpose: "input",
        },
        signal,
        retryAllowed,
      );
    let session = await begin();

    while (session.offset < bytes.byteLength) {
      const part = bytes.subarray(
        session.offset,
        session.offset + session.chunk_size,
      );
      if (!part.byteLength)
        throw new ServiceError("chunk_mismatch", "上传会话的分块大小无效");
      const receipt = await withRetry(async () => {
        const response = await fetchImpl(
          `${origin}/service/chunk?${query({
            upload_id: session.upload_id,
            offset: String(session.offset),
            sha256: await sha256Hex(part),
          })}`,
          {
            method: "POST",
            headers: headers({ "content-type": "application/octet-stream" }),
            body: part,
            signal,
          },
        );
        if (!response.ok) throw await failure(response);
        return response.json();
      }, signal).catch(async (error) => {
        // A lost final acknowledgement permits one read of the stored offset,
        // never another round of chunk retries.
        if (
          signal?.aborted ||
          error instanceof ServiceError ||
          error?.name === "AbortError"
        )
          throw error;
        const stored = await begin(false);
        if (
          stored.upload_id !== session.upload_id ||
          stored.offset <= session.offset
        )
          throw error;
        return stored;
      });
      // The Host answers with how much it holds. A replayed chunk it already has returns
      // the larger figure, and the upload continues from there.
      if (
        !Number.isSafeInteger(receipt?.offset) ||
        receipt.offset < session.offset + part.byteLength ||
        receipt.offset > bytes.byteLength
      ) {
        throw new ServiceError("chunk_mismatch", "上传分块位置不符");
      }
      session = { ...session, offset: receipt.offset };
    }
    return (
      await call("upload.commit", { upload_id: session.upload_id }, { signal })
    ).file_id;
  }

  /** Downloads a file and verifies it against the digest in its metadata. */
  async function download(request_id, file, { signal } = {}) {
    return withRetry(async () => {
      const response = await fetchImpl(
        `${origin}/service/file?${query({ request_id, file_id: file.file_id, revision: String(file.revision) })}`,
        { headers: headers(), signal },
      );
      if (!response.ok) throw await failure(response);
      const bytes = new Uint8Array(await response.arrayBuffer());
      if ((await sha256Hex(bytes)) !== file.sha256) {
        throw new ServiceError(
          "digest_mismatch",
          "下载的文件与登记的摘要不一致",
        );
      }
      return bytes;
    }, signal);
  }

  /**
   * Follows one request's events (SSE). Reconnects with the last seen id after a drop and
   * ends at the first terminal event, so the consumer never sees an event twice.
   */
  async function* events(request_id, { cursor = 0, signal } = {}) {
    let last = cursor;
    let reconnects = 0;
    for (;;) {
      if (signal?.aborted) return;
      let terminal = false;
      try {
        const response = await fetchImpl(
          `${origin}/service/events?${query({ request_id, cursor: String(last) })}`,
          {
            headers: headers({
              accept: "text/event-stream",
              "last-event-id": String(last),
            }),
            signal,
          },
        );
        if (!response.ok) throw await failure(response);
        if (response.status === 204) return;
        for await (const event of parseSse(response.body)) {
          if (signal?.aborted) return;
          const seq = Number(event.id);
          if (!Number.isSafeInteger(seq) || seq < 1)
            throw new Error("invalid event id");
          if (seq <= last) continue;
          const data = JSON.parse(event.data);
          if (
            data?.seq !== seq ||
            data.request_id !== request_id ||
            typeof data.type !== "string"
          )
            throw new Error("invalid event");
          last = seq;
          reconnects = 0;
          yield data;
          if (
            [
              "request.completed",
              "request.failed",
              "request.cancelled",
            ].includes(data.type)
          ) {
            terminal = true;
            break;
          }
        }
      } catch (error) {
        if (signal?.aborted || error?.name === "AbortError") return;
        const retryable =
          !(error instanceof ServiceError) || RETRIED_STATUS.has(error.status);
        if (!retryable || reconnects + 1 >= policy.attempts) throw error;
      }
      if (terminal) return;
      if (++reconnects >= policy.attempts)
        throw new ServiceError("stream_interrupted", "事件流在终态前断开", {
          data: { cursor: last },
        });
      try {
        await sleep(backoff(reconnects - 1, null), signal);
      } catch (error) {
        if (signal?.aborted) return;
        throw error;
      }
    }
  }

  /**
   * Follows every event of the scope the token can see, by one global cursor. `wait` holds
   * the call at the Host until there is news (at most 30 s).
   */
  async function* feed({ cursor = 0, waitSeconds = 20, signal } = {}) {
    let next = cursor;
    while (!signal?.aborted) {
      const page = await withRetry(async () => {
        const response = await fetchImpl(
          `${origin}/service/feed?${query({ cursor: String(next), wait: String(waitSeconds) })}`,
          { headers: headers({ "x-devdesk-feed-version": "2" }), signal },
        );
        if (!response.ok) throw await failure(response);
        return response.json();
      }, signal);
      if (page.compacted_through > next)
        throw new ServiceError(
          "resync_required",
          "历史已清理，请重新读取请求列表并从快照游标继续",
          { data: { compacted_through: page.compacted_through } },
        );
      const positions = page.item_cursors;
      if (
        !Array.isArray(page.items) ||
        !Number.isSafeInteger(page.next_cursor) ||
        page.next_cursor < next ||
        (page.items.length && page.next_cursor === next) ||
        (positions !== undefined &&
          (!Array.isArray(positions) ||
            positions.length !== page.items.length ||
            positions.some(
              (pos, i) =>
                !Number.isSafeInteger(pos) ||
                pos <= (i ? positions[i - 1] : next) ||
                pos > page.next_cursor,
            )))
      )
        throw new ServiceError("invalid_response", "事件页游标无效");
      for (const [i, item] of page.items.entries()) {
        if (signal?.aborted) return;
        // Old multi-item pages have no per-item position. Replay a prefix rather than skip a suffix.
        yield {
          event: item,
          cursor:
            positions?.[i] ??
            (i === page.items.length - 1 ? page.next_cursor : next),
        };
      }
      next = page.next_cursor;
    }
  }

  return { call, upload, download, events, feed };
}

/** Minimal SSE parser: yields { id, event, data } per blank-line-terminated block. */
export async function* parseSse(body) {
  const decoder = new TextDecoder();
  let buffer = "";
  for await (const chunk of body) {
    buffer +=
      typeof chunk === "string"
        ? chunk
        : decoder.decode(chunk, { stream: true });
    let end;
    while ((end = buffer.search(/\r?\n\r?\n/)) !== -1) {
      const block = buffer.slice(0, end);
      buffer = buffer.slice(end).replace(/^\r?\n\r?\n/, "");
      const event = { id: "", event: "message", data: "" };
      for (const line of block.split(/\r?\n/)) {
        if (!line || line.startsWith(":")) continue;
        const colon = line.indexOf(":");
        const field = colon < 0 ? line : line.slice(0, colon);
        const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
        if (field === "data") event.data += (event.data ? "\n" : "") + value;
        else if (field === "id" || field === "event") event[field] = value;
      }
      if (event.data) yield event;
    }
  }
}

/**
 * Verifies a webhook delivery. `body` is the raw request body exactly as received.
 * Throws unless the signature matches and the timestamp is within `toleranceSeconds`.
 */
export async function verifyWebhook({
  secret,
  headers,
  body,
  toleranceSeconds = 300,
  now = () => Date.now(),
}) {
  const get = (name) =>
    typeof headers.get === "function"
      ? headers.get(name)
      : headers[name.toLowerCase()];
  const timestamp = Number(get("x-devdesk-timestamp"));
  const signature = get("x-devdesk-signature") ?? "";
  if (
    !Number.isInteger(timestamp) ||
    Math.abs(now() / 1000 - timestamp) > toleranceSeconds
  ) {
    throw new ServiceError("webhook_stale", "webhook 时间戳缺失或已过期");
  }
  const raw = typeof body === "string" ? new TextEncoder().encode(body) : body;
  const key = await globalThis.crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const message = new Uint8Array([
    ...new TextEncoder().encode(`${timestamp}.`),
    ...raw,
  ]);
  const expected = `v1=${hex(await globalThis.crypto.subtle.sign("HMAC", key, message))}`;
  // Constant-time comparison of equal-length strings.
  let diff = expected.length ^ signature.length;
  for (let i = 0; i < expected.length; i++)
    diff |= expected.charCodeAt(i) ^ (signature.charCodeAt(i) || 0);
  if (diff !== 0)
    throw new ServiceError("webhook_signature", "webhook 签名不匹配");
  return JSON.parse(new TextDecoder().decode(raw));
}
