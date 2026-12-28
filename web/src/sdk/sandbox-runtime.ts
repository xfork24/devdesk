import { connectMaterialBridge } from "./materials";
import {
  READING_NAVIGATION,
  type Data,
  type DelegationReadiness,
  type DomainContext,
  type DomainDestination,
} from "./context";
import { RpcError, type Request } from "./rpc-types";
import { createRequest } from "./workbench-request";
import type { SidebarAction, SidebarBridge } from "./sidebar-model";

/** Answered by the shell itself, after the person decided; never sent to the Host. */
export const AUTHORIZE_DELEGATION = "bridge.delegation.authorize";

export type SandboxState = {
  epoch: number;
  contribution: string;
  project: string;
  params: Record<string, string>;
  streamGeneration: number;
  rpcMethods?: readonly string[];
  intakeServices?: DomainContext["intakeServices"];
  receivers?: ReadonlyArray<{ id: string; action: string }>;
};

type Bus = {
  context: (state: SandboxState) => DomainContext;
  state: SandboxState;
};

export function connectSandbox(
  port: MessagePort,
  initial: SandboxState,
  onState: (state: SandboxState) => void,
): Bus {
  let next = 0;
  const calls = new Map<
    number,
    {
      finish: (value: unknown) => void;
      fail: (reason?: unknown) => void;
    }
  >();
  const subscriptions = new Map<number, DomainEventSource>();
  const methods = new Set(initial.rpcMethods);

  function send(msg: Data) {
    port.postMessage(msg);
  }

  function followLink(href: string, newTab: boolean) {
    let url: URL;
    try {
      url = new URL(href, location.href);
    } catch {
      return false;
    }
    if (
      url.origin === location.origin &&
      (url.pathname === location.pathname || url.pathname === "/") &&
      url.search
    ) {
      send({ type: "follow-link", href: url.search, newTab });
      return true;
    }
    if (url.protocol === "https:" && url.origin !== location.origin) {
      send({ type: "follow-link", href: url.href, newTab: true });
      return true;
    }
    return false;
  }

  function onLinkClick(event: MouseEvent) {
    if (
      !event.isTrusted ||
      event.defaultPrevented ||
      event.altKey ||
      (event.button !== 0 && event.button !== 1) ||
      !(event.target instanceof Element)
    )
      return;
    const link = event.target.closest<HTMLAnchorElement>("a[href]");
    if (!link || link.hasAttribute("download")) return;
    const newTab =
      link.target === "_blank" ||
      event.button === 1 ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey;
    if (followLink(link.href, newTab)) event.preventDefault();
  }

  document.addEventListener("click", onLinkClick);
  document.addEventListener("auxclick", onLinkClick);
  window.addEventListener(READING_NAVIGATION, (event) => {
    if (
      event instanceof CustomEvent &&
      typeof event.detail === "string" &&
      followLink(event.detail, false)
    )
      event.preventDefault();
  });

  let sidebarListener: ((action: SidebarAction) => void) | undefined;
  const sidebar: SidebarBridge = {
    publish: (menu) => send({ type: "sidebar", menu }),
    listen(listener) {
      sidebarListener = listener;
      return () => {
        if (sidebarListener === listener) sidebarListener = undefined;
      };
    },
  };

  const transport: Request = (method, params = {}, options = {}) =>
    new Promise((resolve, reject) => {
      const signal = options.signal;
      if (signal?.aborted) {
        reject(signal.reason);
        return;
      }
      if (calls.size >= 32) {
        reject(new RpcError("busy", "领域页面请求数量已达上限"));
        return;
      }
      const id = ++next;
      const abort = () => {
        calls.delete(id);
        send({ type: "cancel", id });
        reject(signal?.reason);
      };
      const cleanup = () => {
        calls.delete(id);
        signal?.removeEventListener("abort", abort);
      };
      calls.set(id, {
        finish(value) {
          cleanup();
          resolve(value);
        },
        fail(error) {
          cleanup();
          reject(error);
        },
      });
      signal?.addEventListener("abort", abort, { once: true });
      send({ type: "request", id, method, params });
    });

  connectMaterialBridge(transport);
  const request = createRequest(transport);
  port.onmessage = ({ data }) => {
    if (data?.type === "context") onState(data.state);
    if (data?.type === "sidebar-action") sidebarListener?.(data.action);
    if (data?.type === "reply") {
      const call = calls.get(data.id);
      if (data.error)
        call?.fail(
          new RpcError(data.error.code, data.error.message, data.error.data),
        );
      else call?.finish(data.value);
    }
    if (data?.type === "source")
      subscriptions
        .get(data.id)
        ?.receive(data.event, data.data, data.lastEventId);
  };
  port.start();

  const events = (projectId?: string) => {
    const id = ++next;
    const source = new DomainEventSource(() => {
      subscriptions.delete(id);
      send({ type: "close-events", id });
    });
    subscriptions.set(id, source);
    send({ type: "events", id, projectId });
    return source as unknown as EventSource;
  };

  const navigate = (target: DomainDestination) =>
    send({ type: "navigate", target });
  const select = (project: string) => send({ type: "select-project", project });
  type RouteChanges = Record<string, string | null>;
  const replace = (params: RouteChanges) =>
    send({ type: "route", params, push: false });
  const push = (params: RouteChanges) =>
    send({ type: "route", params, push: true });

  return {
    state: initial,
    context: (state) => ({
      epoch: state.epoch,
      isolated: true,
      canRequest: (method) => methods.has(method),
      intakeServices: initial.intakeServices,
      contribution: state.contribution,
      project: { id: state.project, select },
      route: { params: state.params, replace, push },
      request,
      invoke: (handler, input) =>
        request("query.domain.invoke", { handler, input }),
      events,
      streamGeneration: state.streamGeneration,
      navigate,
      receivers: state.receivers,
      openReceiver: (receiver) => send({ type: "open-receiver", receiver }),
      authorizeDelegation: (input) =>
        transport(AUTHORIZE_DELEGATION, input) as Promise<DelegationReadiness>,
      sidebar,
      shutdown: async () => {
        throw new RpcError("permission_denied", "领域页面无权退出内核");
      },
    }),
  };
}

class DomainEventSource extends EventTarget {
  readonly CONNECTING = 0;
  readonly OPEN = 1;
  readonly CLOSED = 2;
  readonly url = "/events";
  readonly withCredentials = false;
  readyState: number = this.CONNECTING;
  onopen: ((event: Event) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;

  constructor(private readonly unsubscribe: () => void) {
    super();
  }

  close() {
    if (this.readyState === this.CLOSED) return;
    this.readyState = this.CLOSED;
    this.unsubscribe();
  }

  receive(kind: string, data?: string, lastEventId?: string) {
    if (this.readyState === this.CLOSED) return;
    if (kind === "stream-rejected") {
      this.close();
      const error = new MessageEvent("error", { data });
      this.onerror?.(error);
      this.dispatchEvent(error);
      return;
    }
    if (kind === "message" || kind === "stream-deferred") {
      const event = new MessageEvent(kind, { data, lastEventId });
      if (kind === "message") this.onmessage?.(event);
      this.dispatchEvent(event);
      return;
    }
    const event = new Event(kind);
    if (kind === "open") {
      this.readyState = this.OPEN;
      this.onopen?.(event);
    } else if (kind === "error") {
      this.readyState = this.CONNECTING;
      this.onerror?.(event);
    }
    this.dispatchEvent(event);
  }
}
