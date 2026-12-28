import { useEffect, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";

// Never schedule the next poll until the current request has settled.
// The owner remounts the hook whenever the project, contract or request changes.
export function useServiceRequests(
  open: boolean,
  request: Request,
  projectId: string,
  service: string,
  version: number,
  selectedRequest?: string,
) {
  const [items, setItems] = useState<Row[]>([]);
  const [cursor, setCursor] = useState<number>();
  const [history, setHistory] = useState<(number | undefined)[]>([]);
  const [next, setNext] = useState<number>();
  const [refresh, setRefresh] = useState(0);
  const [offline, setOffline] = useState("");
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => {
      try {
        const page = selectedRequest
          ? {
              items: [
                await request(
                  "service.get",
                  {
                    project_id: projectId,
                    service,
                    version,
                    request_id: selectedRequest,
                  },
                  { fresh: true, signal: controller.signal },
                ),
              ],
            }
          : await request(
              "service.list_requests",
              { project_id: projectId, service, version, cursor, limit: 10 },
              { fresh: true, signal: controller.signal },
            );
        if (controller.signal.aborted) return;
        if (!page.items.length && history.length) {
          setCursor(history.at(-1));
          setHistory(history.slice(0, -1));
          return;
        }
        setItems(page.items);
        setNext(page.next_cursor ?? undefined);
        setOffline("");
      } catch (error) {
        if (!controller.signal.aborted) setOffline(String(error));
      }
      if (!controller.signal.aborted) timer = setTimeout(load, 5000);
    };
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [
    open,
    request,
    projectId,
    service,
    version,
    refresh,
    cursor,
    history,
    selectedRequest,
  ]);

  return {
    items,
    offline,
    remove: (id: string) =>
      setItems((current) => current.filter((item) => item.request_id !== id)),
    refresh: () => setRefresh((n) => n + 1),
    previous: history.length
      ? () => {
          setCursor(history.at(-1));
          setHistory(history.slice(0, -1));
        }
      : undefined,
    next:
      next !== undefined
        ? () => {
            setHistory([...history, cursor]);
            setCursor(next);
          }
        : undefined,
  };
}
