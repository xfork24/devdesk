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
export type { DomainSidebar } from "./sidebar-model";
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
  getConfigurationQueryEpoch,
  getConfigurationSession,
  invalidateConfigurationQueries,
  invalidateModelCatalogs,
  observeConfigurationVersion,
  prefetchConfiguration,
  subscribeConfigurationQueries,
  subscribeConfigurationSession,
} from "./configuration-client";
export { createRequest, standaloneRequest } from "./workbench-request";
export {
  observeRuntimeEvent,
  runtimeDisplayKey,
  subscribeRuntime,
} from "./runtime-state";
export { useCatalogGeneration } from "./template-catalog";
export { SHARED_TABS, sharedDestination } from "./shared-pages";
export { deferPage } from "./deferred-page";
export { ignoreCancelledRefresh, useReadRequest } from "./use-read-request";
export { displayText, shortId } from "./display-text";
export {
  byConversationFinish,
  byConversationStart,
  conversationTime,
} from "./conversation-time";
export { noteAgentRevision } from "./discussion-role-options";
export { RpcError, RpcResponseTimeout } from "./rpc-types";
export type {
  HostVersion,
  OrchestrationMode,
  RequestOptions,
  Request,
  ResourceVersion,
  Row,
} from "./rpc-types";

// The page context and the slots the core provides for it.
export * from "./context";
export {
  CoreLinks,
  DomainProjectActions,
  DomainStorageSection,
  ProjectSelector,
} from "./slots";

// A civil date for <input type="date">. An ISO timestamp represents UTC,
// which may fall on a different calendar day in the user's time zone.
export function localDateInputValue(date = new Date()): string {
  const two = (value: number) => String(value).padStart(2, "0");
  return [
    String(date.getFullYear()).padStart(4, "0"),
    two(date.getMonth() + 1),
    two(date.getDate()),
  ].join("-");
}

export type Data = Record<string, unknown>;
export {
  uploadMaterial,
  readMaterial,
  readMaterialRange,
  downloadMaterial,
  type MaterialRef,
  type MaterialUploadOptions,
} from "./materials";

export type * from "./material-processing";
