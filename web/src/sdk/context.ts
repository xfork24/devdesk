import { createContext, useContext } from "react";
import type { Request } from "./rpc-types";
import type { SidebarBridge } from "./sidebar-model";

export type Data = Record<string, unknown>;

export const READING_NAVIGATION = "devdesk-reading-navigation";

/** The current project. The core holds it and writes it to the URL. */
export type DomainProject = {
  /** Empty while no project is selected. */
  id: string;
  /** Switch to another project. The page remounts with the new project. */
  select: (id: string) => void;
};

/** The domain's own query parameters. `view` and `project_id` are the core's. */
export type DomainRoute = {
  /** This render's parameters. */
  params: Readonly<Record<string, string>>;
  /** Merge into the URL in place; `null` removes a key. */
  replace: (params: Record<string, string | null>) => void;
  /** Merge into the URL as a new history entry; `null` removes a key. */
  push: (params: Record<string, string | null>) => void;
};

/** Where `navigate` goes: a contribution of this package or a core page. */
export type DomainDestination = {
  view: string;
  /** Leave out to keep the current project when moving between contributions. */
  project?: string;
  params?: Record<string, string>;
};

export type DomainContext = {
  epoch: number;
  /** The page runs in an isolated iframe and uses its declared RPC capabilities. */
  isolated?: boolean;
  /** Whether the isolated bridge advertises a method. The Host still checks its scope. */
  canRequest?: (method: string) => boolean;
  /** Services that receive an entity. Only a declared workflow reply handler can receive supplements. */
  intakeServices?: ReadonlyArray<{
    type: string;
    workflowReplies: boolean;
    service: string;
    version: number;
  }>;
  contribution: string;
  project: DomainProject;
  route: DomainRoute;
  /** The same boundary the core pages use: timeouts, error shape, cache and invalidation. */
  request: Request;
  /** Call a handler of this package. A refusal throws an RpcError with its code and data. */
  invoke: (handler: string, input: Data) => Promise<unknown>;
  events: (projectId?: string) => EventSource;
  /** Recreate project event streams after the shell renews the Host session. */
  streamGeneration?: number;
  navigate: (target: DomainDestination) => void;
  /** Stop the connected Host; the shell unmounts the page and offers reconnection. */
  shutdown: () => Promise<void>;
  sidebar?: SidebarBridge;
  /** Enabled packages that explicitly accept requests from other packages.
   * The shell supplies the current source domain and project, never the caller. */
  receivers?: ReadonlyArray<{ id: string; action: string }>;
  openReceiver?: (id: string) => void;
  /** Ask the person, in the main workbench, for the authorizations this request
   * needs before it is accepted: the project that does the delegated part, its
   * services and its entry. A page cannot grant them itself. Resolves once the
   * person closes the prompt; nothing is submitted. */
  authorizeDelegation?: (
    request: DelegationRequest,
  ) => Promise<DelegationReadiness>;
};

export type DelegationRequest = {
  service: string;
  version: number;
  /** The form as it will be submitted. */
  input: Data;
};

export type DelegationReadiness = {
  /** The checks before acceptance find nothing missing. */
  ready: boolean;
  /** Every authorization is granted, also those an attended request may get later. */
  authorized: boolean;
};

export const DomainProvider = createContext<DomainContext | undefined>(
  undefined,
);

export function useDomain() {
  const context = useContext(DomainProvider);
  if (!context) throw new Error("领域页面必须由工作台挂载");
  return context;
}
