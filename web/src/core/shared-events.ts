import { EventTransport, type EventFrame } from "./event-transport";

export { directoryEvents, projectEvents } from "./event-transport";

class Subscription extends EventTarget {
  readonly CONNECTING = 0;
  readonly OPEN = 1;
  readonly CLOSED = 2;
  readonly withCredentials = false;
  readyState = this.CONNECTING;
  onopen: EventSource["onopen"] = null;
  onerror: EventSource["onerror"] = null;
  onmessage: EventSource["onmessage"] = null;

  constructor(readonly url: string) {
    super();
  }

  close() {
    if (this.readyState === this.CLOSED) return;
    this.readyState = this.CLOSED;
    unsubscribe(this);
  }

  receive({ kind, data, lastEventId }: EventFrame) {
    if (this.readyState === this.CLOSED) return;
    const event =
      data === undefined
        ? new Event(kind)
        : new MessageEvent(kind, {
            data,
            lastEventId,
            origin: location.origin,
          });
    const source = this as unknown as EventSource;
    if (kind === "open") {
      this.readyState = this.OPEN;
      this.onopen?.call(source, event);
    } else if (kind === "error") {
      this.readyState = this.CONNECTING;
      this.onerror?.call(source, event);
    } else if (kind === "message") {
      this.onmessage?.call(source, event as MessageEvent);
    }
    this.dispatchEvent(event);
  }
}

type Scope = {
  subscriptions: Set<Subscription>;
  close?: () => void;
  initial: EventFrame[];
};
const scopes = new Map<string, Scope>();
let worker: SharedWorker | undefined;
let local: EventTransport | undefined;
let heartbeat: ReturnType<typeof setInterval> | undefined;
let fallbackRefresh: ReturnType<typeof setInterval> | undefined;
let deadline: ReturnType<typeof setTimeout> | undefined;
let ready = false;
let lastReply = 0;

let pagePool: string | undefined;
function poolId() {
  if (pagePool) return pagePool;
  // getRandomValues also works in a same-origin HTTP deployment.
  const pool = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  try {
    const key = "devdesk.event.browser-pool";
    const stored = localStorage.getItem(key);
    if (stored && /^[0-9a-f]{32}$/.test(stored)) return (pagePool = stored);
    localStorage.setItem(key, pool);
  } catch {
    // Some browser privacy settings disable storage.
  }
  return (pagePool = pool);
}

function resetFrame(path: string): EventFrame {
  const project_id =
    new URL(path, location.origin).searchParams.get("project_id") ?? "global";
  return {
    kind: "message",
    data: JSON.stringify({ kind: "stream.reset", project_id }),
  };
}

function deliver(path: string, frame: EventFrame) {
  const scope = scopes.get(path);
  if (!scope) return;
  if (frame.kind === "error" || frame.kind === "open") {
    scope.initial = frame.kind === "open" ? [frame] : [];
  } else if (frame.kind === "domain") {
    scope.initial = [
      ...scope.initial.filter(({ kind }) => kind !== "domain"),
      frame,
    ];
  } else if (frame.kind === "message" && scope.initial[0]?.kind === "open") {
    scope.initial = [
      ...scope.initial.filter(({ kind }) => kind !== "message"),
      JSON.parse(frame.data!).kind === "stream.ready"
        ? frame
        : resetFrame(path),
    ];
  }
  scope.subscriptions.forEach((source) => source.receive(frame));
}

function disconnectWorker() {
  clearTimeout(deadline);
  clearInterval(heartbeat);
  worker?.port.postMessage(null);
  worker?.port.close();
  heartbeat = undefined;
  worker = undefined;
  ready = false;
}

function startLocal() {
  disconnectWorker();
  local ??= new EventTransport(poolId());
  for (const [path, scope] of scopes) {
    scope.close ??= local.subscribe(path, (frame) => deliver(path, frame));
  }
  fallbackRefresh ??= setInterval(() => {
    for (const [path, scope] of scopes) {
      // HTTP/1 can rotate saturated streams out for several attempts. While
      // this tab has no open source, use the ordinary sockets for scoped reads.
      if (scope.initial[0]?.kind !== "open") deliver(path, resetFrame(path));
    }
  }, 2000);
}

function stopFallbackRefresh() {
  clearInterval(fallbackRefresh);
  fallbackRefresh = undefined;
}

function sync() {
  if (worker && ready)
    worker.port.postMessage({ paths: [...scopes.keys()], pool: poolId() });
}

function connectWorker() {
  if (typeof SharedWorker !== "function") return startLocal();
  try {
    const next = new SharedWorker(
      new URL("./event-worker.ts", import.meta.url),
      {
        name: "devdesk-events",
      },
    );
    worker = next;
    next.onerror = () => {
      if (worker === next) startLocal();
    };
    next.port.onmessage = ({ data }) => {
      if (worker !== next) return;
      if (data.ready) {
        ready = true;
        sync();
        lastReply = Date.now();
        heartbeat = setInterval(() => {
          if (Date.now() - lastReply > 75_000) {
            startLocal();
            return;
          }
          sync();
        }, 20_000);
      } else if (data.synced) {
        lastReply = Date.now();
        clearTimeout(deadline);
      } else {
        deliver(data.path, data.frame);
      }
    };
    deadline = setTimeout(startLocal, 10_000);
  } catch {
    startLocal();
  }
}

function unsubscribe(source: Subscription) {
  const scope = scopes.get(source.url);
  if (!scope) return;
  scope.subscriptions.delete(source);
  if (scope.subscriptions.size) return;
  scope.close?.();
  scopes.delete(source.url);
  if (scopes.size) sync();
  else {
    disconnectWorker();
    stopFallbackRefresh();
  }
}

export function sharedEvents(
  path: string,
  lifetime?: AbortSignal,
): EventSource {
  const source = new Subscription(path);
  if (lifetime?.aborted) {
    source.close();
    return source as unknown as EventSource;
  }
  let scope = scopes.get(path);
  if (!scope) {
    scope = { subscriptions: new Set(), initial: [] };
    scopes.set(path, scope);
  }
  const initial = scope.initial;
  scope.subscriptions.add(source);
  queueMicrotask(() => initial.forEach((frame) => source.receive(frame)));
  if (local) {
    startLocal();
  } else if (!worker) {
    connectWorker();
  } else {
    sync();
  }
  if (lifetime) {
    const close = source.close.bind(source);
    source.close = () => {
      lifetime.removeEventListener("abort", source.close);
      close();
    };
    lifetime.addEventListener("abort", source.close, { once: true });
  }
  return source as unknown as EventSource;
}

window.addEventListener("pagehide", () => {
  disconnectWorker();
  stopFallbackRefresh();
  for (const scope of scopes.values()) {
    scope.close?.();
    scope.close = undefined;
  }
});
window.addEventListener("pageshow", (event) => {
  if (!event.persisted || !scopes.size) return;
  if (local) startLocal();
  else connectWorker();
});

// A tab's reads can fail while its shared worker stays online and consumes
// events. Re-read its scopes when the tab regains its network connection.
window.addEventListener("online", () => {
  for (const path of scopes.keys()) deliver(path, resetFrame(path));
});
