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
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        reject(signal.reason ?? new Error("aborted"));
      },
      { once: true },
    );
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

  // Retry what the Host marks as retryable (429, 503) and network failures, also when it cannot
  // tell whether the call was applied. Every service method carries a request key or command
  // id, so a repeat of a call that did land is answered with the original result rather than
  // applied twice.
  async function withRetry(operation, signal) {
    for (let attempt = 0; ; attempt++) {
      try {
        return await operation();
      } catch (error) {
        const transient =
          error instanceof ServiceError
            ? RETRIED_STATUS.has(error.status) || error.data?.retryable === true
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
    return withRetry(async () => {
      const response = await fetchImpl(`${origin}/rpc`, {
        method: "POST",
        headers: headers({ "content-type": "application/json" }),
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: globalThis.crypto.randomUUID(),
          method: `service.${operation}`,
          params: { ...params, ...scope },
        }),
        signal,
      });
      if (!response.ok) throw await failure(response);
      const body = await response.json();
      if (body.error) {
        throw new ServiceError(
          body.error.data?.code ?? "rpc_error",
          body.error.message,
          {
            status: response.status,
            data: body.error.data,
          },
        );
      }
      return body.result;
    }, signal);
  }

  const query = (extra) =>
    new URLSearchParams({ ...scope, ...extra }).toString();

  /**
   * Uploads one file in chunks and returns its file_id. A broken connection resumes from the
   * offset the Host holds (upload.begin with the same command id returns it), so no byte is
   * sent twice after a drop and nothing is committed until the whole file arrived.
   */
  async function upload({
    name,
    bytes,
    commandId = globalThis.crypto.randomUUID(),
    signal,
  }) {
    const sha256 = await sha256Hex(bytes);
    const begin = () =>
      call(
        "upload.begin",
        {
          name,
          size: bytes.byteLength,
          sha256,
          command_id: commandId,
          purpose: "input",
        },
        { signal },
      );
    let session = await begin();
    let stalls = 0;
    while (session.offset < bytes.byteLength) {
      const part = bytes.subarray(
        session.offset,
        session.offset + session.chunk_size,
      );
      try {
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
        }, signal);
        // The Host answers with how much it holds. A replayed chunk it already has returns
        // the larger figure, and the upload continues from there.
        if (!(receipt.offset >= session.offset + part.byteLength)) {
          throw new ServiceError("chunk_mismatch", "上传分块位置不符");
        }
        session = { ...session, offset: receipt.offset };
        stalls = 0;
      } catch (error) {
        if (error?.name === "AbortError" || ++stalls >= policy.attempts)
          throw error;
        // Ask the Host where the file really ends, then continue from there.
        session = await begin();
      }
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
        for await (const event of parseSse(response.body)) {
          reconnects = 0;
          const seq = Number(event.id);
          if (!(seq > last)) continue;
          last = seq;
          const data = JSON.parse(event.data);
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
        if (error?.name === "AbortError") return;
        const retryable =
          !(error instanceof ServiceError) || RETRIED_STATUS.has(error.status);
        if (!retryable || ++reconnects >= policy.attempts) throw error;
      }
      if (terminal) return;
      await sleep(backoff(reconnects, null), signal);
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
          { headers: headers(), signal },
        );
        if (!response.ok) throw await failure(response);
        return response.json();
      }, signal);
      for (const item of page.items)
        yield { event: item, cursor: page.next_cursor };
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
