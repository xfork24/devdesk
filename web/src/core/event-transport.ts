export type EventFrame = {
  kind: "open" | "error" | "message" | "domain" | "stream-deferred";
  data?: string;
  lastEventId?: string;
};

export const directoryEvents = "/domain-events?tail=true";

export function projectEvents(project?: string, epoch?: number) {
  const query = new URLSearchParams({ tail: "true", configuration: "true" });
  if (project) query.set("project_id", project);
  if (epoch !== undefined) query.set("domain_epoch", String(epoch));
  return `/events?${query}`;
}

type Listener = (frame: EventFrame) => void;

export class EventTransport {
  private readonly streams = new Map<
    string,
    {
      listeners: Set<Listener>;
      close: () => void;
      current: () => EventFrame[];
    }
  >();

  constructor(private readonly pool: string) {}

  subscribe(path: string, listener: Listener) {
    let stream = this.streams.get(path);
    if (!stream) {
      const listeners = new Set<Listener>();
      stream = {
        listeners,
        ...this.connect(path, (frame) =>
          listeners.forEach((send) => send(frame)),
        ),
      };
      this.streams.set(path, stream);
    }
    const entry = stream;
    const initial = entry.current();
    entry.listeners.add(listener);
    queueMicrotask(() => {
      if (entry.listeners.has(listener)) initial.forEach(listener);
    });
    return () => {
      entry.listeners.delete(listener);
      if (entry.listeners.size) return;
      entry.close();
      this.streams.delete(path);
    };
  }

  private connect(path: string, emit: Listener) {
    const url = new URL(path, location.origin);
    const project = url.searchParams.get("project_id") ?? "global";
    url.searchParams.set("browser_pool", this.pool);
    let source: EventSource;
    let retry: ReturnType<typeof setTimeout>;
    let delay = 500;
    let opened = false;
    let deferred = false;
    let closed = false;
    let cursor: string | undefined;
    let ready: EventFrame | undefined;
    let directory: EventFrame | undefined;
    const open = () => {
      deferred = false;
      source = new EventSource(url.pathname + url.search);
      source.onopen = () => {
        opened = true;
        deferred = false;
        emit({ kind: "open" });
      };
      source.onmessage = (message) => {
        let value;
        try {
          value = JSON.parse(message.data);
        } catch {
          return;
        }
        if (value?.project_id !== project || typeof value.kind !== "string")
          return;
        if (message.lastEventId) {
          const separator = message.lastEventId.lastIndexOf(":");
          if (message.lastEventId.slice(0, separator) !== project) return;
          const next = message.lastEventId.slice(separator + 1);
          if (!/^\d+$/.test(next)) return;
          if (
            value.kind !== "stream.reset" &&
            value.kind !== "stream.ready" &&
            value.kind !== "configuration.changed" &&
            cursor !== undefined &&
            BigInt(next) <= BigInt(cursor)
          )
            return;
          cursor = next;
        }
        if (value.kind === "stream.ready" && Number.isSafeInteger(value.cursor))
          cursor = String(value.cursor);
        delay = 500;
        // A late subscriber performs its own authoritative read. The current
        // cursor and configuration clock let it reuse a read it just completed.
        if (value.configuration_version || value.kind.startsWith("stream.")) {
          ready = {
            kind: "message",
            data: JSON.stringify({
              ...value,
              kind:
                value.kind === "stream.reset" ? "stream.reset" : "stream.ready",
            }),
          };
        } else if (ready && typeof value.id === "number") {
          ready = {
            kind: "message",
            data: JSON.stringify({
              ...JSON.parse(ready.data!),
              cursor: value.id,
            }),
          };
        }
        emit({
          kind: "message",
          data: message.data,
          lastEventId: message.lastEventId,
        });
      };
      source.addEventListener("domain", (event) => {
        delay = 500;
        directory = { kind: "domain", data: (event as MessageEvent).data };
        emit(directory);
      });
      source.addEventListener("stream-deferred", () => {
        deferred = true;
        emit({ kind: "stream-deferred" });
        // A tab can still use the ordinary HTTP slots while it waits for SSE.
        // Treat a deferred stream as a hint to read the authoritative scope.
        emit({
          kind: "message",
          data: JSON.stringify({ kind: "stream.reset", project_id: project }),
        });
      });
      source.onerror = () => {
        opened = false;
        ready = undefined;
        directory = undefined;
        source.close();
        if (!closed) {
          if (cursor !== undefined) url.searchParams.set("cursor", cursor);
          // EventSource does not expose the retry interval or let us set
          // Last-Event-ID on a fresh object. Carry our scoped cursor explicitly.
          retry = setTimeout(open, deferred ? 1500 : delay);
          if (!deferred) delay = Math.min(delay * 2, 5000);
        }
        emit({ kind: "error" });
      };
    };
    open();
    return {
      close() {
        closed = true;
        clearTimeout(retry);
        source.close();
      },
      current(): EventFrame[] {
        if (!opened) return [];
        return [
          { kind: "open" },
          ...(directory ? [directory] : []),
          ...(ready ? [ready] : []),
        ];
      },
    };
  }
}
