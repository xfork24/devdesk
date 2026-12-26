import type {
  TransactionRequest,
  TransactionResponse,
} from "./transaction-types";
export * from "./transaction-types";

export interface TransactionClient {
  /** Send exactly once. If the result is unknown, inspect and reconcile. */
  execute(
    requestId: string,
    body: TransactionRequest,
    options?: { rpc?: boolean; lease?: string; signal?: AbortSignal },
  ): Promise<TransactionResponse>;
  openapi(options?: { signal?: AbortSignal }): Promise<Record<string, unknown>>;
}

export function createTransactionClient(options: {
  baseUrl: string;
  token: string;
  fetch?: typeof fetch;
}): TransactionClient;
