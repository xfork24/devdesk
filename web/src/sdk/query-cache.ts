// Reject a discarded generation even when a loader cannot observe AbortSignal.
// There is one cancellation listener per transport, not one per reader.
function loadUntilAborted<T>(
  signal: AbortSignal,
  load: (signal: AbortSignal) => Promise<T>,
) {
  return new Promise<T>((resolve, reject) => {
    const aborted = () => reject(new DOMException("Aborted", "AbortError"));
    signal.addEventListener("abort", aborted, { once: true });
    Promise.resolve()
      .then(() => {
        signal.throwIfAborted();
        return load(signal);
      })
      .then(resolve, reject)
      .finally(() => signal.removeEventListener("abort", aborted));
  });
}

// Bounded, consumer-owned requests. Cancelling a consumer does not cancel another consumer's work.
export class QueryCache {
  private entries = new Map<
    string,
    {
      controller: AbortController;
      promise: Promise<unknown>;
      consumers: number;
      value?: unknown;
      resolved: boolean;
      expires: number;
      bytes: number;
    }
  >();
  // A saturated foreground cache queues keys in arrival order. A key can
  // have several independent consumers, but only one transport when admitted.
  private readonly waiting = new Map<string, Set<(cancel: boolean) => void>>();
  private bytes = 0;
  private readonly maxEntries: number;
  private readonly maxBytes: number;
  private readonly retainPending: boolean;
  constructor(
    maxEntries = 64,
    maxBytes = 8 * 1024 * 1024,
    retainPending = false,
  ) {
    this.maxEntries = maxEntries;
    this.maxBytes = maxBytes;
    this.retainPending = retainPending;
  }
  peek<T>(key: string): T | undefined {
    return this.entries.get(key)?.value as T | undefined;
  }
  evictResolved(key: string) {
    const entry = this.entries.get(key);
    if (entry?.resolved) {
      this.entries.delete(key);
      this.bytes -= entry.bytes;
    }
  }
  private advance() {
    const group = this.waiting.values().next().value;
    if (group) for (const start of [...group]) start(false);
  }
  clear() {
    for (const group of this.waiting.values())
      for (const start of group) start(true);
    this.waiting.clear();
    // An abort handler may immediately launch a replacement read.
    const discarded = this.entries;
    this.entries = new Map();
    this.bytes = 0;
    for (const entry of discarded.values()) entry.controller.abort();
  }
  read<T>(
    key: string,
    load: (signal: AbortSignal) => Promise<T>,
    signal?: AbortSignal,
    ttl = Infinity,
  ): Promise<T> {
    if (signal?.aborted)
      return Promise.reject(new DOMException("Aborted", "AbortError"));
    let entry = this.entries.get(key);
    if (entry && entry.expires <= Date.now()) {
      this.bytes -= entry.bytes;
      this.entries.delete(key);
      entry = undefined;
    }
    if (!entry) {
      if (this.entries.size >= this.maxEntries) {
        const old = [...this.entries].find(([, value]) => value.resolved);
        if (old) {
          this.entries.delete(old[0]);
          this.bytes -= old[1].bytes;
        } else if (this.retainPending)
          return Promise.reject(new Error("后台模型目录繁忙，请稍后重试"));
        else if (this.maxEntries <= 0)
          return load(signal || new AbortController().signal);
        else return this.enqueue(key, load, signal, ttl);
      }
      const controller = new AbortController();
      entry = {
        controller,
        promise: Promise.resolve(),
        consumers: 0,
        resolved: false,
        expires: Infinity,
        bytes: 0,
      };
      const current = entry;
      current.promise = loadUntilAborted(controller.signal, load)
        .then((value) => {
          if (controller.signal.aborted || this.entries.get(key) !== current)
            throw new DOMException("Aborted", "AbortError");
          // Even pure ASCII cannot fit when the UTF-16 length alone
          // exceeds the budget. Avoid allocating an additional UTF-8 copy.
          const serialized = JSON.stringify(value);
          const bytes =
            serialized && serialized.length * 2 > this.maxBytes
              ? this.maxBytes + 1
              : new TextEncoder().encode(serialized).length * 2;
          current.value = value;
          current.resolved = true;
          current.expires = Date.now() + ttl;
          current.bytes = bytes;
          this.bytes += bytes;
          this.prune(key);
          this.advance();
          return value;
        })
        .catch((error) => {
          if (this.entries.get(key) === current) {
            this.bytes -= current.bytes;
            this.entries.delete(key);
            this.advance();
          }
          throw error;
        });
      this.entries.set(key, current);
    }
    // Map order is LRU; unresolved entries with consumers are never evicted.
    this.entries.delete(key);
    this.entries.set(key, entry);
    const current = entry;
    current.consumers += 1;
    return new Promise<T>((resolve, reject) => {
      let done = false;
      const finish = () => {
        if (done) return false;
        done = true;
        signal?.removeEventListener("abort", abort);
        current.consumers -= 1;
        if (!this.retainPending && !current.consumers && !current.resolved) {
          current.controller.abort();
          if (this.entries.get(key) === current) {
            this.entries.delete(key);
            this.advance();
          }
        }
        return true;
      };
      const abort = () => {
        if (finish()) reject(new DOMException("Aborted", "AbortError"));
      };
      signal?.addEventListener("abort", abort, { once: true });
      current.promise.then(
        (value) => {
          if (finish()) resolve(value as T);
        },
        (error) => {
          if (finish()) reject(error);
        },
      );
    });
  }
  private enqueue<T>(
    key: string,
    load: (signal: AbortSignal) => Promise<T>,
    signal: AbortSignal | undefined,
    ttl: number,
  ): Promise<T> {
    const group = this.waiting.get(key) ?? new Set<(cancel: boolean) => void>();
    this.waiting.set(key, group);
    return new Promise<T>((resolve, reject) => {
      const abort = () => start(true);
      const start = (cancel: boolean) => {
        signal?.removeEventListener("abort", abort);
        group.delete(start);
        if (group.size === 0) this.waiting.delete(key);
        if (cancel) reject(new DOMException("Aborted", "AbortError"));
        else resolve(this.read(key, load, signal, ttl));
      };
      group.add(start);
      signal?.addEventListener("abort", abort, { once: true });
    });
  }
  private prune(keep: string) {
    for (const [key, entry] of this.entries) {
      if (this.entries.size <= this.maxEntries && this.bytes <= this.maxBytes)
        break;
      if (key !== keep && entry.resolved) {
        this.entries.delete(key);
        this.bytes -= entry.bytes;
      }
    }
    const entry = this.entries.get(keep);
    if (entry && entry.bytes > this.maxBytes) {
      this.entries.delete(keep);
      this.bytes -= entry.bytes;
    }
  }
}
