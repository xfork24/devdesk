// The one sanctioned loose-record hatch: kernel JSON rows are structural data
// owned by the RPC contract, not the UI.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type Row = Record<string, any>;
export type OrchestrationMode =
  "manual" | "rust" | "agent-workflow" | "agent-auto";
export type RequestOptions = {
  signal?: AbortSignal;
  fresh?: boolean;
  prefetch?: boolean;
  shared?: boolean;
};
export type Request = (
  method: string,
  params?: Row,
  options?: RequestOptions,
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
) => Promise<any>;

export class RpcResponseTimeout extends Error {}

/** A refused call. The code and data are the kernel's; the message starts with the code. */
export class RpcError extends Error {
  constructor(
    readonly code: string,
    readonly detail: string,
    readonly data?: Row,
  ) {
    super([code, detail].filter(Boolean).join(" · "));
  }
}

export type ResourceVersion = {
  resource: { kind: string; id: string };
  revision: number;
};

export type HostVersion = { instance_id: string; revision: number };
