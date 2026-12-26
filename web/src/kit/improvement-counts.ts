import type { Request } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

export function useImprovementCounts(
  request: Request,
  projectId: string,
  enabled = true,
  revision = 0,
) {
  return useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "work_counts" },
    enabled && !!projectId,
    revision,
  );
}
