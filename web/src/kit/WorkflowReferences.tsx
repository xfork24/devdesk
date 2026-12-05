import { type Row } from "../sdk/rpc-types";
import { DiscussionLink, ReadingLink, WorkflowMaterialLink } from "./reading";
import { materialTitle } from "./workflow-material";

export function WorkflowReferences({
  source,
  projectId,
  ownerId,
  current,
  compact = false,
}: {
  source: Row;
  projectId: string;
  ownerId: string;
  current?: string;
  compact?: boolean;
}) {
  const stepExecution = source.kind !== "controller" && source.execution_id;
  const target = {
    instance_id: source.instance_id,
    execution_id: stepExecution || undefined,
    session_id: source.session_id,
    turn_id: source.turn_id,
  };
  const outputs: Row[] = Array.isArray(source.outputs)
    ? source.outputs
    : Object.entries(source.outputs || {}).map(([port, id]) => ({ id, port }));
  return (
    <div className="workflow-references">
      <nav className="reading-links" aria-label="关联视图">
        {stepExecution && current !== "overview" && (
          <ReadingLink
            detail="overview"
            {...{ projectId, ownerId }}
            target={target}
          >
            查看流程步骤
          </ReadingLink>
        )}
        {current !== "documents" &&
          (source.input_materials || []).map((input: Row) => (
            <WorkflowMaterialLink
              key={input.port}
              direction="input"
              name={materialTitle(input.name, undefined, input.port)}
              {...{ projectId, ownerId }}
              target={{ output_id: input.id }}
            />
          ))}
        {current !== "documents" &&
          outputs.map((output) => (
            <WorkflowMaterialLink
              key={output.id}
              direction="output"
              name={materialTitle(
                output.name || source.output_names?.[output.id],
                source.step_name || source.step,
                output.port,
              )}
              {...{ projectId, ownerId }}
              target={{ ...target, output_id: output.id }}
            />
          ))}
        {!compact &&
          stepExecution &&
          current !== "records" &&
          (source.execution_available ?? source.status !== "queued") && (
            <ReadingLink
              detail="records"
              {...{ projectId, ownerId }}
              target={target}
            >
              查看执行记录
            </ReadingLink>
          )}
        {!compact && source.session_id && current !== "discussion" && (
          <DiscussionLink
            projectId={projectId}
            ownerId={source.owner_id || ownerId}
            sessionId={source.session_id}
            turnId={source.turn_id}
          >
            查看此轮会话
          </DiscussionLink>
        )}
      </nav>
    </div>
  );
}
