import type { useDomain } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { loadCatalog, mergeConfigurationRecords } from "./configuration-state";

type Request = ReturnType<typeof useDomain>["request"];

const KINDS = [
  "workflow",
  "agent",
  "role",
  "capability",
  "model",
  "harness",
] as const;

/** Everything a project's settings can name. A saved Standard may be an older revision. */
export async function loadTeamCatalog(
  request: Request,
  projectId: string,
  signal: AbortSignal,
): Promise<Row[]> {
  const lists = await Promise.all([
    loadCatalog(request, projectId, true, "standard", true, signal),
    ...KINDS.map((kind) =>
      loadCatalog(request, projectId, false, kind, false, signal),
    ),
  ]);
  return lists.flat();
}

/**
 * The catalog lists the newest revision of each definition. A selection may name an older
 * one, which is read by its exact reference, down to the model each Agent runs on.
 */
export async function withSelected(
  request: Request,
  projectId: string,
  records: Row[],
  selection: Row,
  signal: AbortSignal,
): Promise<Row[]> {
  const pin = async (known: Row[], refs: unknown[]) => {
    const ids = new Set(known.map((row) => row.id));
    const missing = [...new Set(refs)].filter(
      (ref): ref is string => typeof ref === "string" && !!ref && !ids.has(ref),
    );
    if (!missing.length) return known;
    const found = await request(
      "query.configuration_records",
      { refs: missing, project_id: projectId, local: true },
      { signal },
    );
    // A reference nobody can read is not asked for again.
    return found.records.length
      ? mergeConfigurationRecords(known, found.records)
      : known;
  };
  const bound = Object.values(selection.role_agent_bindings ?? {});
  const agents = await pin(records, bound);
  const capabilities = await pin(
    agents,
    agents
      .filter((row) => bound.includes(row.id))
      .map((row) => row.capability_ref),
  );
  const used = new Set(
    agents
      .filter((row) => bound.includes(row.id))
      .map((row) => row.capability_ref),
  );
  return pin(
    capabilities,
    [
      ...capabilities.filter((row) => used.has(row.id)),
      ...Object.values<Row>(selection.role_runtime_bindings ?? {}),
    ].flatMap((row) => [row.model_ref, row.harness_ref]),
  );
}
