import { useContext } from "react";
import { DomainProvider } from "../sdk/context";
import { type Row } from "../sdk/rpc-types";
import {
  DiscussionLink,
  ExecutionConversationLink,
  FrozenInputLink,
  RawJsonLink,
  ReadingLink,
  RetryDraftLink,
  WorkflowMaterialLink,
} from "./reading";
import {
  executionReceiptFacts,
  materialTitle,
  workflowInputTitle,
} from "./workflow-material";

export function WorkflowReferences({
  source,
  projectId,
  ownerId,
  current,
  compact = false,
  platformExecution,
}: {
  source: Row;
  projectId: string;
  ownerId: string;
  current?: string;
  compact?: boolean;
  platformExecution?: Row;
}) {
  const stepExecution = source.kind !== "controller" && source.execution_id;
  const discussionOwner = source.owner_id || ownerId;
  const domain = useContext(DomainProvider);
  const route = new URLSearchParams(location.search);
  const featureId = domain?.isolated
    ? domain.project.id === projectId && domain.route.params.feature_id
    : route.get("project_id") === projectId && route.get("feature_id");
  const target = {
    instance_id: source.instance_id,
    execution_id: stepExecution || undefined,
    session_id: source.session_id,
    turn_id: source.turn_id,
  };
  const outputs: Row[] = Array.isArray(source.outputs)
    ? source.outputs
    : Object.entries(source.outputs || {}).map(([port, id]) => ({ id, port }));
  const { dispatch, receipt } = platformExecution
    ? executionReceiptFacts(platformExecution)
    : {};
  const rawScope = { project_id: projectId, owner_id: discussionOwner };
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
          (source.retry_drafts || []).map((draft: Row) => (
            <RetryDraftLink
              key={draft.id}
              draft={draft}
              {...{ projectId, ownerId }}
            />
          ))}
        {current !== "documents" &&
          (source.input_materials || []).map((input: Row) => {
            const name = workflowInputTitle(input.port, input.name);
            const inputOwner = input.owner_id || featureId || ownerId;
            return input.id ? (
              <WorkflowMaterialLink
                key={input.port}
                direction="input"
                name={name}
                projectId={projectId}
                ownerId={inputOwner}
                target={{ feature_id: inputOwner, output_id: input.id }}
              />
            ) : (
              <FrozenInputLink
                key={input.port}
                name={name}
                port={input.port}
                target={{
                  project_id: projectId,
                  owner_id: ownerId,
                  instance_id: source.instance_id,
                  execution_id: stepExecution,
                }}
              />
            );
          })}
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
        {dispatch && (
          <RawJsonLink
            inline
            source="record"
            params={{ ...rawScope, record_id: dispatch.id }}
            title="原始派发回执"
          />
        )}
        {receipt ? (
          <RawJsonLink
            inline
            source="record"
            params={{ ...rawScope, record_id: receipt.id }}
            title="原始执行回执"
          />
        ) : platformExecution?.record?.finished != null ? (
          <RawJsonLink
            inline
            source="execution"
            params={{
              ...rawScope,
              instance_id: source.instance_id,
              execution_id: stepExecution,
            }}
            title="原始执行结果"
          />
        ) : null}
        {!compact && source.session_id && current !== "discussion" && (
          <DiscussionLink
            projectId={projectId}
            ownerId={discussionOwner}
            taskId={
              source.parent_execution_id &&
              featureId &&
              featureId !== discussionOwner
                ? discussionOwner
                : undefined
            }
            sessionId={source.session_id}
            turnId={source.turn_id}
          >
            查看此轮会话
          </DiscussionLink>
        )}
        {!compact &&
          current === "records" &&
          stepExecution &&
          !source.session_id &&
          (source.execution_available ?? source.status !== "queued") && (
            <ExecutionConversationLink
              projectId={projectId}
              ownerId={discussionOwner}
              instanceId={source.instance_id}
              executionId={stepExecution}
            />
          )}
      </nav>
    </div>
  );
}
