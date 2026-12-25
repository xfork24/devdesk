import { useDomain } from "../sdk/context";
import type { MaterialRef } from "../sdk/materials";
import type { Row } from "../sdk/rpc-types";
import { ManagerFiles } from "./ManagerPage";
import { MaterialDownload } from "./MaterialPicker";
import { useReading } from "./reading-state";

// Structured deliveries can embed result materials. Only offer a download for
// a complete reference in this project. The transfer bridge rechecks the
// authoritative metadata and hashes the received bytes before saving.
function collectFiles(projectId: string, values: unknown[]): MaterialRef[] {
  const files = new Map<string, MaterialRef>();
  const pending = [...values];
  while (pending.length) {
    const value = pending.pop();
    if (!value || typeof value !== "object") continue;
    const ref = value as MaterialRef;
    if (
      ["result", "package", "domain-package", "trial"].includes(ref.purpose) &&
      ref.project_id === projectId &&
      typeof ref.material_id === "string" &&
      ref.material_id &&
      typeof ref.name === "string" &&
      ref.name &&
      typeof ref.media_type === "string" &&
      Number.isSafeInteger(ref.revision) &&
      ref.revision > 0 &&
      Number.isSafeInteger(ref.size) &&
      ref.size >= 0 &&
      typeof ref.sha256 === "string" &&
      /^[a-f0-9]{64}$/.test(ref.sha256)
    ) {
      files.set(ref.material_id, ref);
    } else {
      for (const item of Object.values(value)) pending.push(item);
    }
  }
  return [...files.values()];
}

/** The files one delivery carries, listed with its text. */
export function OutputFiles({
  projectId,
  values,
}: {
  projectId: string;
  values: unknown[];
}) {
  const files = collectFiles(projectId, values);
  if (!files.length) return null;
  return (
    <section aria-label="输出产物" className="actions">
      <strong>输出产物</strong>
      {files.map((file) => (
        <MaterialDownload key={file.material_id} material={file} />
      ))}
    </section>
  );
}

/** The files a finished run delivered, as one part of the documents page. */
export function WorkflowOutputFiles({ executionId }: { executionId: string }) {
  const { request, epoch, project, canRequest } = useDomain();
  const { value } = useReading(
    request,
    "query.domain.workflow",
    {
      project_id: project.id,
      epoch,
      execution_id: executionId,
    },
    !!canRequest?.("query.domain.workflow") &&
      !!canRequest("material.describe"),
  );
  if (
    value?.record?.id !== executionId ||
    value.runtime?.status !== "completed"
  )
    return null;
  const values = (value.runtime.steps as Row[]).flatMap((step) =>
    step.status === "completed"
      ? Object.values<string>(step.outputs ?? {}).map(
          (id) => value.outputs?.[id]?.value,
        )
      : [],
  );
  const files = collectFiles(project.id, values);
  if (!files.length) return null;
  return (
    <details className="wf-original-group">
      <summary>输出产物</summary>
      <ManagerFiles
        files={files.map((file) => ({
          id: file.material_id,
          name: file.name,
          actions: <MaterialDownload material={file} compact />,
        }))}
      />
    </details>
  );
}
