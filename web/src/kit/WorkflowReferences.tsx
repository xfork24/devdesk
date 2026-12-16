import { WorkflowReaderContext } from "./workflow-reader-context";
import { useContext, useState } from "react";
import { OutputFiles } from "./WorkflowOutputFiles";
import { DeliveryOutput } from "./DeliveryContent";
import { MarkdownPreview } from "./configuration-ui";
import { workflowRecordStatus } from "./workflow-record-data";
import { displayText } from "../sdk/display-text";
import { useReading } from "./reading-state";
import { DomainProvider } from "../sdk/context";
import { type Request, type Row } from "../sdk/rpc-types";
import {
  DiscussionLink,
  ExecutionConversationLink,
  FrozenInputLink,
  RawJsonLink,
  ReadState,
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
  inlineRequest,
}: {
  source: Row;
  projectId: string;
  ownerId: string;
  current?: string;
  compact?: boolean;
  platformExecution?: Row;
  inlineRequest?: Request;
}) {
  const [preview, setPreview] = useState<{
    ownerId: string;
    outputId: string;
    title: string;
  }>();
  const openMaterial = inlineRequest
    ? (ownerId: string, outputId: string, title: string) =>
        setPreview({ ownerId, outputId, title })
    : undefined;
  const stepExecution = source.kind !== "controller" && source.execution_id;
  const discussionOwner = source.owner_id || ownerId;
  const domain = useContext(DomainProvider);
  const reader = useContext(WorkflowReaderContext);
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
      {current === "records" && source.step_history?.length > 0 && (
        <details className="step-round-history" open>
          <summary>同一步骤的前 {source.step_history.length} 轮</summary>
          <ol>
            {source.step_history.map((round: Row) => (
              <li key={round.execution_id}>
                <ReadingLink
                  detail="records"
                  projectId={projectId}
                  ownerId={discussionOwner}
                  target={{
                    instance_id: source.instance_id,
                    execution_id: round.execution_id,
                  }}
                >
                  第 {round.round} 轮 ·{" "}
                  {displayText(
                    workflowRecordStatus[round.status] || round.status,
                  )}
                </ReadingLink>
                {round.failure && (
                  <p>
                    失败原因 ·{" "}
                    {displayText(round.failure.message || round.failure.code)}
                  </p>
                )}
                {round.feedback?.map(
                  (item: Row) =>
                    item.reason && (
                      <p key={item.id}>反馈 · {displayText(item.reason)}</p>
                    ),
                )}
              </li>
            ))}
          </ol>
        </details>
      )}
      <nav className="reading-links" aria-label="关联视图">
        {!reader && stepExecution && current !== "overview" && (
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
                onOpen={openMaterial}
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
              onOpen={openMaterial}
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
              projectId={projectId}
              ownerId={discussionOwner}
              target={{
                ...target,
                session_missing: source.session_missing ? "yes" : undefined,
              }}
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
        {!compact &&
          !source.session_missing &&
          source.session_id &&
          current !== "discussion" && (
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
      {preview && inlineRequest && (
        <MaterialPreview
          key={JSON.stringify([projectId, preview.ownerId, preview.outputId])}
          request={inlineRequest}
          projectId={projectId}
          {...preview}
          close={() => setPreview(undefined)}
        />
      )}
    </div>
  );
}

export function MaterialPreview({
  request,
  projectId,
  ownerId,
  outputId,
  title,
  close,
}: {
  request: Request;
  projectId: string;
  ownerId: string;
  outputId: string;
  title: string;
  close?: () => void;
}) {
  const params = {
    project_id: projectId,
    owner_id: ownerId,
    output_id: outputId,
  };
  const state = useReading(request, "query.workflow_materials", params);
  const value = state.value;
  return (
    <section className="reading-body" aria-label="交付材料">
      <div className="actions">
        <strong>{displayText(title)}</strong>
        {close && (
          <button type="button" onClick={close}>
            收起材料
          </button>
        )}
        {value && <RawJsonLink inline source="material" params={params} />}
      </div>
      <ReadState {...state} />
      {value?.output && (
        <OutputFiles projectId={projectId} values={[value.output.value]} />
      )}
      {value?.document ? (
        <MarkdownPreview text={value.document.body} />
      ) : value?.output ? (
        <DeliveryOutput
          output={value.output}
          definitions={value.definitions ?? {}}
        />
      ) : (
        value && <p role="status">此记录没有可显示的交付正文。</p>
      )}
    </section>
  );
}
