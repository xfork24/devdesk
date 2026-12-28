// The page follows the event feed of its service. An event only says that something changed; what
// is shown always comes from a fresh read. After a gap everything is read again.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { CallError, type Transport } from "./transport";

export type Live = {
  /** Changes whenever what is shown may be out of date. */
  tick: number;
  state: "live" | "waiting" | "ended";
  /** A snapshot already contains the events up to here. */
  seen: (answer: Row) => void;
  refresh: () => void;
};

const WAIT_S = 25;
const SETTLE_MS = 300;
const PAUSES_MS = [1_000, 2_000, 4_000, 8_000, 15_000];

function sleep(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    if (signal.aborted) return resolve();
    function finish() {
      clearTimeout(timer);
      signal.removeEventListener("abort", finish);
      resolve();
    }
    const timer = setTimeout(finish, ms);
    signal.addEventListener("abort", finish, { once: true });
  });
}

export function useLive(transport: Transport): Live {
  const [tick, setTick] = useState(0);
  const [state, setState] = useState<Live["state"]>("live");
  const cursor = useRef<number | undefined>(undefined);
  const refresh = useCallback(() => setTick((n) => n + 1), []);
  const seen = useCallback((answer: Row) => {
    const at = answer.feed_cursor;
    if (typeof at === "number" && cursor.current !== undefined)
      cursor.current = Math.max(cursor.current, at);
  }, []);

  useEffect(() => {
    const stop = new AbortController();
    const { signal } = stop;
    let failures = 0;
    async function turn() {
      if (cursor.current === undefined) {
        const now = await transport.call("approvals", { limit: 1 }, signal);
        if (signal.aborted) return;
        cursor.current = now.feed_cursor as number;
        refresh();
      }
      const from = cursor.current;
      const page = await transport.feed(from, WAIT_S, signal);
      if (signal.aborted) return;
      if (failures) refresh();
      failures = 0;
      setState("live");
      if (page.next_cursor !== from) {
        cursor.current = Math.max(cursor.current ?? 0, page.next_cursor);
        refresh();
        // A burst of events is one refresh, whose snapshot moves the position on.
        await sleep(SETTLE_MS, signal);
      }
    }
    async function follow() {
      while (!signal.aborted) {
        try {
          await turn();
        } catch (e) {
          if (signal.aborted) return;
          const code = e instanceof CallError ? e.code : "";
          if (code === "denied") {
            setState("ended");
            return;
          }
          // The database was replaced, so positions mean something else now.
          if (code === "resync_required") cursor.current = undefined;
          setState("waiting");
          await sleep(
            PAUSES_MS[Math.min(failures, PAUSES_MS.length - 1)],
            signal,
          );
          failures++;
          // Reading may work where the feed has no free place.
          if (code !== "no_answer") refresh();
        }
      }
    }
    cursor.current = undefined;
    void follow();
    return () => stop.abort();
  }, [transport, refresh]);

  return useMemo(
    () => ({ tick, state, seen, refresh }),
    [tick, state, seen, refresh],
  );
}

export type Snapshot<T> = {
  data?: T;
  code?: string;
  loading: boolean;
  reload: () => void;
};

/** Reads on every `tick` and whenever `load` changes. An answer that is still under way when the
 * next tick comes is not thrown away, so a busy service cannot keep the page empty. */
export function useSnapshot<T>(
  load: (signal: AbortSignal) => Promise<T>,
  tick: number,
): Snapshot<T> {
  const [shown, setShown] = useState<{ data?: T; code?: string }>({});
  const [loading, setLoading] = useState(true);
  const kick = useRef<() => void>(() => undefined);
  const last = useRef(tick);

  useEffect(() => {
    const stop = new AbortController();
    let running = false;
    let again = false;
    async function run() {
      if (running) {
        again = true;
        return;
      }
      running = true;
      do {
        again = false;
        setLoading(true);
        try {
          const data = await load(stop.signal);
          if (!stop.signal.aborted) setShown({ data });
        } catch (e) {
          const code = e instanceof CallError ? e.code : "no_answer";
          if (!stop.signal.aborted)
            setShown((old) =>
              code === "denied" ? { code } : { ...old, code },
            );
        }
      } while (again && !stop.signal.aborted);
      running = false;
      if (!stop.signal.aborted) setLoading(false);
    }
    kick.current = () => void run();
    setShown({});
    void run();
    return () => stop.abort();
  }, [load]);

  useEffect(() => {
    if (last.current === tick) return;
    last.current = tick;
    kick.current();
  }, [tick]);

  return { ...shown, loading, reload: useCallback(() => kick.current(), []) };
}

type ReadPage = (cursor: string | null, signal: AbortSignal) => Promise<Row>;
type Check = (
  answer: Row,
  signal: AbortSignal,
  reread: () => Promise<Row>,
) => Promise<Row>;

// Each click extends the current snapshot. On a tick rebuild the whole visible
// prefix, including empty filtered pages. A new filter creates a fresh reader.
export function usePages(
  read: ReadPage,
  live: Live,
  size: number,
  calls: number,
  check?: Check,
) {
  const { seen } = live;
  const pager = useMemo(() => {
    let previous: Row | undefined;
    let depth = 0;
    let more = false;
    async function load(signal: AbortSignal) {
      const append = more && previous?.next_cursor;
      more = false;
      const prefix = append ? previous : undefined;
      let loaded = 0;
      async function scan(start?: Row): Promise<Row> {
        let cursor = start?.next_cursor ?? null;
        const map = new Map<string, Row>();
        const insert = (item: Row) =>
          map.set(JSON.stringify([item.request_id, item.kind, item.key]), item);
        start?.items.forEach(insert);
        const wanted = map.size + size;
        let through = start?.feed_cursor;
        let answer: Row;
        loaded = start ? depth : 0;
        const limit = (start ? depth : 0) + calls;
        do {
          answer = await read(cursor, signal);
          signal.throwIfAborted();
          through = Math.min(through ?? Infinity, answer.feed_cursor);
          answer.items.forEach(insert);
          if (answer.next_cursor && cursor === answer.next_cursor)
            throw new CallError("invalid_cursor", "refused");
          cursor = answer.next_cursor;
          loaded++;
        } while (
          cursor &&
          (loaded < depth || (loaded < limit && map.size < wanted))
        );
        return {
          ...answer,
          items: Array.from(map.values()),
          feed_cursor: through,
        };
      }
      const initial = await scan(prefix);
      const answer = check
        ? await check(initial, signal, () => scan())
        : initial;
      signal.throwIfAborted();
      depth = loaded;
      previous = answer;
      if (Number.isFinite(answer.feed_cursor)) seen(answer);
      return answer;
    }
    return {
      load,
      extend: () => {
        more = true;
      },
    };
  }, [read, size, calls, check, seen]);
  const list = useSnapshot(pager.load, live.tick);
  return {
    ...list,
    more: () => {
      pager.extend();
      list.reload();
    },
  };
}
