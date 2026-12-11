import type { Row } from "@devdesk/web-sdk";
import { workflowMaterialTitle } from "@devdesk/web-kit";

export const DIRECTORY_PAGE_SIZE = 40;

export function materialDirectoryParams(
  projectId: string,
  ownerId: string,
  search = "",
  offset = 0,
  target: Row = {},
): Row {
  return {
    project_id: projectId,
    owner_id: ownerId,
    search,
    execution_id: target.execution_id || undefined,
    view: "directory",
    include_default: !target.output_id || undefined,
    selected_output_id: target.output_id || undefined,
    offset,
    limit: DIRECTORY_PAGE_SIZE,
  };
}

export function materialWorkflow(row: Row) {
  const identity = row.workflow_ref?.split(":")[0];
  if (identity === "software-development.workflow-task-development")
    return "Task";
  if (identity === "software-development.workflow-feature-development")
    return "Feature";
}

export function materialDirectoryTitle(row: Row, group = false) {
  const name = workflowMaterialTitle(row);
  const scope = materialWorkflow(row);
  if (!scope) return name;

  const labels: Record<string, string | undefined> = {
    "Regression Test Receipt": {
      regression: `${scope} 源分支`,
      merge_regression: `${scope} 合入候选`,
    }[String(row.step)],
    "Workspace Snapshot": {
      source_workspace: "Feature 源码基线",
      workspace_current: "Feature 集成工作区",
      workspace: scope === "Task" ? "Task 基线" : undefined,
    }[String(row.step)],
    "Test Design": scope === "Task" ? "Task 独立测试" : undefined,
    "Code Checkpoint": checkpoint(scope, row.step),
    Diff: checkpoint(scope, row.step),
    "Test Report": {
      red: "Red",
      green: "Green",
    }[String(row.step)],
    "Source Branch Publication Receipt": `${scope} 源分支`,
    "Target Branch Baseline": scope === "Task" ? "Feature 分支" : "主分支",
    "Pull Request Record": scope,
    "Merge and Sync Receipt": scope,
  };
  const label =
    row.step === "review" && name.startsWith("Review Report")
      ? scope
      : labels[name];
  const detail =
    !group && name === "Diff" && row.port === "scope_diff"
      ? "范围差异"
      : undefined;
  return [name, label, detail].filter(Boolean).join(" · ");
}

function checkpoint(scope: string, step: unknown) {
  if (step === "tests_snapshot") return "独立测试";
  if (step === "implementation_snapshot") return "Task 实施";
  if (step === "workspace" && scope === "Feature") return "Feature 集成";
}
