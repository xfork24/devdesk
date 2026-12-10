import { useEffect, useState, useSyncExternalStore } from "react";
import { useDomain } from "./context";
import { displayText } from "./display-text";
import type { Row } from "./rpc-types";
import {
  getConfigurationQueryEpoch,
  subscribeConfigurationQueries,
} from "./configuration-client";

const directoryRead = {
  limit: 100,
  project_offset: 0,
} as const;

export function useProjectDirectory() {
  const { project, request } = useDomain();
  // The directory is what the selects list; the boundary invalidates it when
  // a project is added, removed or reopened, here or by another client.
  const version = useSyncExternalStore(
    subscribeConfigurationQueries,
    getConfigurationQueryEpoch,
  );
  const [projects, setProjects] = useState<Row[]>();
  useEffect(() => {
    const controller = new AbortController();
    const load = request;
    void load(
      "query.project_directory",
      { ...directoryRead },
      { signal: controller.signal },
    ).then(
      (data: Row) => {
        if (!controller.signal.aborted) setProjects(data.projects ?? []);
      },
      () => {},
    );
    return () => controller.abort();
  }, [request, version, project.id]);
  return (projects ?? []).map((row) => ({
    id: String(row.id),
    label: displayText(row.title),
  }));
}
