import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

/** Sends one decision about a finding. Resolves to whether it was accepted. */
export type SendDecision = (finding: Row, decision: Row) => Promise<boolean>;

export interface FindingProps {
  request: Request;
  projectId: string;
  finding: Row;
}

export const findingTime = (at?: number): string =>
  at ? new Date(at).toLocaleString("zh-CN", { hour12: false }) : "未知";

/** One finding with its evidence, as a diagnosis reads it. */
export function useFinding({ request, projectId, finding }: FindingProps) {
  return useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "finding", id: finding.id },
    true,
    finding.revision,
  );
}

/** The parameter of the shared settings page that names the project to show. */
export const SETTINGS_PROJECT = "settings_project";
/** The finding of that project to open, with its hand-over form. */
export const SETTINGS_FINDING = "settings_finding";

/** The policy under which the source project accepts findings, saved on the way when it does
 * not exist yet or no longer fits. The person has just confirmed the hand-over. */
export async function acceptingPolicy(
  request: Request,
  target: string,
  preview?: Row,
): Promise<Row> {
  const offered = await request(
    "query.workflow_improvement",
    { project_id: target, view: "receiver" },
    { fresh: true },
  );
  if (
    preview &&
    (preview.selection_ref !== offered.selection_ref ||
      preview.revision !== offered.revision)
  )
    throw new Error("接收项目或授权已变化，请刷新后重新确认。");
  if (offered.reason) throw new Error(offered.reason);
  if (offered.ready) return offered;
  const saved = await request("workflow.improvement.configure", {
    project_id: target,
    command_id: crypto.randomUUID(),
    target,
    expected_revision: offered.revision,
    payload: { ...offered.policy, selection_ref: offered.selection_ref },
  });
  return { ...offered, revision: saved.revision };
}

/** A person may say which version has corrected it: nobody works on it yet. */
export const correctable = ({ status, failure_claim }: Row): boolean =>
  ["observing", "classified", "undiagnosed"].includes(status) && !failure_claim;

/** The one thing to do next with a finding. */
export type NextStep = "hand_over" | "learn" | "deployed" | "judge" | "dismiss";
export const nextLabels: Record<NextStep, string> = {
  hand_over: "交给源码项目修复",
  learn: "写成经验教训",
  deployed: "修复已上线",
  judge: "人工判断",
  dismiss: "已处理，不再提示",
};

/** The platform reports the end of this repair itself, until only its rollout is left. */
function followed(repair: Row["repair"]) {
  return (
    ["project_policy", "source_grant"].includes(repair?.by?.kind ?? "") &&
    !repair?.delivered
  );
}

export function nextStep({
  status,
  category,
  disposition,
  failure_claim,
  repair,
}: Row): NextStep | "" {
  if (status === "repairing")
    return followed(repair) ? "" : "deployed";
  if (status === "undiagnosed") return "judge";
  if (status !== "classified" || disposition !== "repair") return "";
  if (
    failure_claim &&
    (category === "platform" || category === "process" || category === "agent")
  )
    return "";
  if (category === "platform" || category === "process") return "hand_over";
  if (category === "agent") return "learn";
  return category === "external" ? "dismiss" : "judge";
}
