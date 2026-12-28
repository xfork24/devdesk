import type {
  ServiceEvent,
  ServiceFileMeta,
  ServiceSnapshot,
  ServiceReceipt,
} from "./types.js";
export * from "./types.js";

export class ServiceError extends Error {
  code: string;
  status: number;
  retryAfterMs: number;
  data?: unknown;
}

export interface ServiceScope {
  project_id: string;
  service: string;
  version: number;
}

export interface ClientOptions {
  baseUrl: string;
  token: string;
  scope: ServiceScope;
  fetch?: typeof fetch;
  retry?: { attempts?: number; baseDelayMs?: number; maxDelayMs?: number };
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
}

export interface ServiceClient {
  call(
    operation: "submit",
    params: Record<string, unknown>,
    options?: { signal?: AbortSignal },
  ): Promise<ServiceReceipt>;
  call(
    operation: "get",
    params: { request_id: string },
    options?: { signal?: AbortSignal },
  ): Promise<ServiceSnapshot>;
  call(
    operation: string,
    params?: Record<string, unknown>,
    options?: { signal?: AbortSignal },
  ): Promise<unknown>;
  upload(options: {
    name: string;
    bytes: Uint8Array;
    commandId?: string;
    signal?: AbortSignal;
  }): Promise<string>;
  download(
    requestId: string,
    file: ServiceFileMeta,
    options?: { signal?: AbortSignal },
  ): Promise<Uint8Array>;
  events(
    requestId: string,
    options?: { cursor?: number; signal?: AbortSignal },
  ): AsyncGenerator<ServiceEvent>;
  feed(options?: {
    cursor?: number;
    waitSeconds?: number;
    signal?: AbortSignal;
  }): AsyncGenerator<{ event: ServiceEvent; cursor: number }>;
}

export function createServiceClient(options: ClientOptions): ServiceClient;
export function sha256Hex(bytes: Uint8Array): Promise<string>;
export function parseSse(
  body: AsyncIterable<Uint8Array | string>,
): AsyncGenerator<{ id: string; event: string; data: string }>;

export function verifyWebhook(options: {
  secret: string;
  headers: Headers | Record<string, string | undefined>;
  body: string | Uint8Array;
  toleranceSeconds?: number;
  now?: () => number;
}): Promise<{
  id: string;
  type: string;
  request_id: string;
  seq: number;
  time_ms: number;
  data: ServiceEvent;
}>;
