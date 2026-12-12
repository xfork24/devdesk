import { useEffect, useState, useSyncExternalStore } from "react";
import {
  getConfigurationQueryEpoch,
  subscribeConfigurationQueries,
} from "../sdk/configuration-client";
import { standaloneRequest as request } from "../sdk/workbench-request";
import type { Row } from "../sdk/rpc-types";

// An unresolved project must never open a global discussion.
export function useDiscussionScope(scope: string, streamGeneration: number) {
  const epoch = useSyncExternalStore(
    subscribeConfigurationQueries,
    getConfigurationQueryEpoch,
  );
  const [projects, setProjects] = useState<Row[]>([]);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    async function read() {
      const rows = new Map<string, Row>();
      for (let offset = 0; !signal.aborted;) {
        const page = await request(
          "query.project_directory",
          { limit: 100, project_offset: offset },
          { signal, fresh: true },
        );
        if (signal.aborted) return;
        for (const p of page.projects) rows.set(p.id, p);
        offset += page.projects.length;
        if (offset >= page.total_projects) {
          setProjects([...rows.values()]);
          setError("");
          setLoading(false);
          return;
        }
        if (!page.projects.length)
          throw new Error("项目列表已变化，请刷新后重试");
      }
    }
    void read().catch((err) => {
      if (!signal.aborted) {
        setProjects([]);
        setError(String(err));
        setLoading(false);
      }
    });
    return () => controller.abort();
  }, [epoch, streamGeneration]);
  return {
    projects,
    project: projects.find((p) => p.id === scope),
    loading,
    error,
  };
}
