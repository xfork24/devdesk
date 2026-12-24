import type { Request } from "../sdk/rpc-types";

/** A project that can take the delegated work, with the state of its entry. */
export type DelegationCandidate = {
  id: string;
  title: string;
  entry_ready?: boolean;
  entry_expected_revision?: number;
  entry_existing_sources?: string[];
  entry_type_ref?: string;
  entry_workflow_ref?: string;
};

type Binding = {
  service: string;
  version: number;
  target_service: string;
  target_version: number;
  /** The approved binding a re-authorization replaces. */
  expected_binding_id?: string | null;
};

type EntryPublication = {
  name: string;
  type_ref: string;
  workflow_ref: string;
  sources: string[];
  expected_revision: number;
};

/** Everything one approval grants: `projectId` may call these services of
 * `destination` and delegate to it through the entry. */
export type DelegationPlan = {
  projectId: string;
  destination: string;
  bindings: Binding[];
  /** Left out when the entry already serves the project. */
  entry?: EntryPublication;
};

export function entryPublication(
  name: string,
  candidate: Omit<DelegationCandidate, "id" | "title">,
  projectId: string,
): EntryPublication {
  return {
    name,
    type_ref: candidate.entry_type_ref ?? "",
    workflow_ref: candidate.entry_workflow_ref ?? "",
    sources: Array.from(
      new Set([...(candidate.entry_existing_sources ?? []), projectId]),
    ),
    expected_revision: candidate.entry_expected_revision ?? 0,
  };
}

/** Binds the services and publishes the entry. The Host accepts both only from
 * the main workbench. Repeating a finished step changes nothing. */
export async function authorizeDelegation(
  request: Request,
  plan: DelegationPlan,
  report: (step: string) => void = () => {},
) {
  for (const binding of plan.bindings) {
    report(
      `正在配置服务绑定 ${binding.service}:v${binding.version} → ${binding.target_service}:v${binding.target_version}…`,
    );
    await request("service.bind", {
      service: binding.service,
      version: binding.version,
      project_id: plan.projectId,
      enabled: true,
      target_project_id: plan.destination,
      target_service: binding.target_service,
      target_version: binding.target_version,
      ...(binding.expected_binding_id
        ? { expected_binding_id: binding.expected_binding_id }
        : {}),
    });
  }
  if (!plan.entry) return;
  const { expected_revision, ...entry } = plan.entry;
  report(`正在目标研发项目发布委托接单入口（${entry.name}）…`);
  await request("workflow.delegation.publish", {
    project_id: plan.destination,
    expected_revision,
    entry: {
      ...entry,
      automatic: true,
      origin_field: "origin",
      result_ports: ["result"],
      // Both projects live on this Host, so both teams belong to this
      // operator: they reference each other's evidence as is.
      trust: "internal",
    },
  });
}

type Action =
  | ({
      kind: "service.bind";
      project_id: string;
      bindings: {
        target_service: string;
        target_version: number;
        target_project_id: string | null;
        expected_binding_id: string | null;
      }[];
      projects: DelegationCandidate[];
    } & Pick<Binding, "service" | "version">)
  | {
      kind: "workflow.delegation.publish";
      entry: string;
      source_project_id: string;
      target_project_id: string | null;
      projects: DelegationCandidate[];
    };

/** One line of the Host's receipt of the checks before a request is accepted. */
export type PreflightItem = {
  id: string;
  title: string;
  status: string;
  detail: string;
  fix?: string;
  action?: Action;
};

/** An authorization that is still open. A request somebody attends may get it
 * later (`deferred`), but it can be granted before the request as well. */
export const grantable = ({ status, action }: PreflightItem) =>
  !!action && (status === "missing" || status === "deferred");

/** What the receipt says an approval can settle, and the rest. */
export type DelegationGaps = {
  projectId: string;
  /** Set when an earlier authorization already names the project. */
  fixed: string;
  candidates: DelegationCandidate[];
  bindings: Binding[];
  entry: string;
  others: PreflightItem[];
};

export function delegationGaps(
  projectId: string,
  items: readonly PreflightItem[],
): DelegationGaps {
  const gaps: DelegationGaps = {
    projectId,
    fixed: "",
    candidates: [],
    bindings: [],
    entry: "",
    others: [],
  };
  const known = new Map<string, DelegationCandidate>();
  for (const item of items) {
    const { action } = item;
    for (const project of action?.projects ?? [])
      known.set(project.id, project);
    if (item.status !== "missing" && !grantable(item)) continue;
    if (!action) gaps.others.push(item);
    else if (action.kind === "service.bind") {
      for (const { target_project_id, ...binding } of action.bindings) {
        gaps.fixed ||= target_project_id ?? "";
        gaps.bindings.push({
          service: action.service,
          version: action.version,
          ...binding,
        });
      }
    } else {
      gaps.entry = action.entry;
      gaps.fixed ||= action.target_project_id ?? "";
    }
  }
  gaps.candidates = [...known.values()];
  return gaps;
}

export const authorizationNeeded = (gaps: DelegationGaps) =>
  gaps.bindings.length > 0 || !!gaps.entry;

export function planFor(
  gaps: DelegationGaps,
  destination: string,
): DelegationPlan {
  const candidate = gaps.candidates.find(({ id }) => id === destination);
  return {
    projectId: gaps.projectId,
    destination,
    bindings: gaps.bindings,
    entry:
      gaps.entry && !candidate?.entry_ready
        ? entryPublication(gaps.entry, candidate ?? {}, gaps.projectId)
        : undefined,
  };
}
