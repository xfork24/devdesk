import { createContext, useContext } from "react";
import type { Request } from "./rpc-types";

export {
  Children,
  Component,
  Fragment,
  Suspense,
  cloneElement,
  createContext,
  createElement,
  forwardRef,
  isValidElement,
  lazy,
  memo,
  startTransition,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
export { default } from "react";
export { createPortal } from "react-dom";
export { jsx, jsxs } from "react/jsx-runtime";
export { DomainLayout, WorkbenchLayout } from "./workbench-layout";
export {
  ActionButton,
  ActionForm,
  ActionInput,
  ActionSelect,
} from "./ActionFeedback";
export * from "./action-feedback";

// The boundary's state and helpers. A page reads through `request`; these let it observe
// and refresh what the boundary holds, and share the display and read helpers with the core.
export {
  configurationIndexParams,
  getConfigurationSession,
  invalidateConfigurationQueries,
  invalidateModelCatalogs,
  observeConfigurationVersion,
  prefetchConfiguration,
  subscribeConfigurationSession,
} from "./configuration-client";
export { createRequest, standaloneRequest } from "./workbench-request";
export {
  observeRuntimeEvent,
  runtimeDisplayKey,
  subscribeRuntime,
} from "./runtime-state";
export { useCatalogGeneration } from "./template-catalog";
export { deferPage } from "./deferred-page";
export { ignoreCancelledRefresh, useReadRequest } from "./use-read-request";
export { displayText, shortId } from "./display-text";
export { noteAgentRevision } from "./discussion-role-options";
export { DomainStorageSettings } from "./DomainStorageSettings";

export type Data = Record<string, unknown>;
export { RpcError, RpcResponseTimeout } from "./rpc-types";
export type {
  HostVersion,
  RequestOptions,
  Request,
  ResourceVersion,
  Row,
} from "./rpc-types";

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
  contribution: string;
  project: DomainProject;
  route: DomainRoute;
  /** The same boundary the core pages use: timeouts, error shape, cache and invalidation. */
  request: Request;
  /** Call a handler of this package. A refusal throws an RpcError with its code and data. */
  invoke: (handler: string, input: Data) => Promise<unknown>;
  events: (projectId?: string) => EventSource;
  navigate: (target: DomainDestination) => void;
};

export const DomainProvider = createContext<DomainContext | undefined>(
  undefined,
);

export function useDomain() {
  const context = useContext(DomainProvider);
  if (!context) throw new Error("领域页面必须由工作台挂载");
  return context;
}
