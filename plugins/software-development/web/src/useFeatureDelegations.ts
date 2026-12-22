import { useEffect, useState } from "react";
import type { Request } from "@devdesk/web-sdk";

export type Delegation = {
  revision: number;
  value: {
    id: string;
    source: string;
    root: string;
    status: string;
    target_owner?: string;
    diagnostic?: string;
    request: {
      entry: string;
      data?: { title?: string; initial_requirement?: string };
    };
  };
};

const featureType = "software-development.feature:1";
const awaitingFeature = new Set(["received", "ready", "admitted", "starting"]);

export function useFeatureDelegations(projectId: string, request: Request) {
  const [result, setResult] = useState<{
    projectId: string;
    inbox: Delegation[];
    error?: string;
  }>();
  const [refresh, setRefresh] = useState(0);
  const reload = () => setRefresh((previous) => previous + 1);

  useEffect(() => {
    const lifetime = new AbortController();
    let timer: number | undefined;
    async function read() {
      // Polled, so ask for the summary: a full record carries every sample
      // file of its acceptance cases.
      const get = (view: string) =>
        request(
          "query.workflow_delegation",
          { project_id: projectId, view, summary: true },
          { fresh: true, signal: lifetime.signal },
        );
      try {
        const [entries, incoming] = await Promise.all([
          get("entries"),
          get("received"),
        ]);
        if (lifetime.signal.aborted) return;
        const featureEntries = new Set<string>(
          entries.items
            .filter(
              (item: { value: { name: string; type_ref: string } }) =>
                item.value.type_ref === featureType,
            )
            .map((item: { value: { name: string } }) => item.value.name),
        );
        setResult({
          projectId,
          inbox: (incoming.items as Delegation[]).filter(({ value }) =>
            featureEntries.has(value.request.entry),
          ),
        });
      } catch (failure) {
        if (!lifetime.signal.aborted)
          setResult((previous) => ({
            projectId,
            inbox: previous?.projectId === projectId ? previous.inbox : [],
            error: String(failure),
          }));
      }
      if (!lifetime.signal.aborted) timer = window.setTimeout(read, 15000);
    }
    if (projectId) void read();
    return () => {
      lifetime.abort();
      window.clearTimeout(timer);
    };
  }, [projectId, request, refresh]);

  const inbox = result?.projectId === projectId ? result.inbox : [];
  return {
    inbox,
    pending: inbox.filter(({ value }) => awaitingFeature.has(value.status)),
    error: result?.projectId === projectId ? result.error : undefined,
    reload,
  };
}
