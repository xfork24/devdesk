import { workflowRecordStatus } from "./workflow-record-data";
import {
  useContext,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { DomainProvider } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import type { Request, Row } from "../sdk/rpc-types";
import { RoleConversation } from "./RoleConversation";
import { MaterialPreview, WorkflowReferences } from "./WorkflowReferences";
import { AgentTaskView } from "./WorkflowTaskPreview";
import {
  LazyDetails,
  RawJsonLink,
  RawJsonReader,
  ReadableValue,
  ReadState,
} from "./reading";
import { useReading } from "./reading-state";

const CHANNELS: Record<string, string> = {
  workbench: "工作台",
  script: "运维脚本",
  api: "接口",
};

/** Which client a person signed through; older records do not say. */
function signedVia(channel: unknown): string | undefined {
  if (typeof channel !== "string") return undefined;
  return CHANNELS[channel] ?? channel;
}
import { workflowReceiptSummary } from "./workflow-material";
import {
  WorkflowReaderContext,
  type WorkflowLocation,
} from "./workflow-reader-context";

type Scope = { projectId: string; request: Request };
type Detail = Scope & { target: WorkflowLocation };
const names = {
  round: "Agent 讨论",
  step: "执行记录",
  delivery: "交付材料",
  "task-view": "冻结输入",
};
const time = (ms?: number) =>
  ms == null
    ? "未记录"
    : new Date(ms).toLocaleString("zh-CN", { hour12: false });

function FrozenTask({ projectId, request, target }: Detail) {
  const params = { project_id: projectId, turn_id: target.turn_id };
  const state = useReading(
    request,
    "query.execution_task",
    params,
    !!target.turn_id,
  );
  return (
    <>
      <ReadState {...state} />
      {state.value && (
        <>
          <AgentTaskView
            value={state.value}
            projectId={projectId}
            ownerId={target.owner_id}
          />
          <RawJsonLink source="task" params={params} />
        </>
      )}
    </>
  );
}

function Facts({ request, projectId, target, first }: { first: Row } & Detail) {
  const [offsets, setOffsets] = useState<number[]>([]);
  const offset = offsets.at(-1);
  const state = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: target.owner_id,
      instance_id: target.instance_id,
      execution_id: target.execution_id,
      fact_offset: offset,
    },
    offset != null,
  );
  const value = offset == null ? first : state.value;
  return (
    <>
      <ReadState {...state} />
      {value && !value.facts?.length && <p>暂无决定或回执记录。</p>}
      {value?.facts?.map((fact: Row) => (
        <section key={fact.id}>
          <h4>
            {displayText(fact.name)} · {time(fact.created_at)}
          </h4>
          {["workflow_decision", "workflow_confirmation"].includes(
            fact.type,
          ) ? (
            <ReadableValue
              value={{
                operation: fact.data.operation,
                actor: fact.data.actor,
                signed_via: signedVia(fact.data.operator?.channel),
                reason: fact.data.reason,
                override_completion: fact.data.override_completion,
              }}
            />
          ) : (
            <ReadableValue value={fact.data.receipt ?? fact.data} />
          )}
          <RawJsonLink
            source="record"
            params={{
              project_id: projectId,
              owner_id: target.owner_id,
              record_id: fact.id,
            }}
          />
        </section>
      ))}
      <div className="actions">
        {offset != null && (
          <button onClick={() => setOffsets(offsets.slice(0, -1))}>
            上一页决定与回执
          </button>
        )}
        {value?.facts_more && (
          <button
            onClick={() => setOffsets([...offsets, value.next_fact_offset])}
          >
            下一页决定与回执
          </button>
        )}
      </div>
    </>
  );
}

function StepRecord(props: Detail) {
  const { request, projectId, target } = props;
  const params = {
    project_id: projectId,
    owner_id: target.owner_id,
    execution_id: target.execution_id,
    instance_id: target.instance_id,
  };
  const state = useReading(request, "query.workflow_executions", params);
  const row = state.value?.record;
  if (!row) return <ReadState {...state} />;
  const missing =
    target.session_missing === "yes" || row.actor?.session_missing;
  const turnId = target.turn_id || row.turn_id;
  return (
    <article className="reading-body" aria-label="选中执行记录">
      <h3>
        {displayText(row.step_name)} · 第 {row.session_round ?? row.round} 轮
      </h3>
      <p>
        {row.instance_name && <>{displayText(row.instance_name)} · </>}
        {row.historical && "历史记录 · "}
        {displayText(workflowRecordStatus[row.status] || row.status)}
        {row.attempt > 1 && <> · 本轮第 {row.attempt} 次尝试</>}
      </p>
      <h4>执行身份与结果</h4>
      <p>
        责任角色 ·{" "}
        {displayText(
          row.responsible_role?.name || row.actor?.role_name || "未记录",
        )}
        · 实际执行 · {displayText(row.actor?.name || "未记录")}
      </p>
      <p className="muted">
        开始 {time(row.started)} · 结束 {time(row.finished)}
      </p>
      {workflowReceiptSummary(row.outcome) && (
        <p>{displayText(workflowReceiptSummary(row.outcome))}</p>
      )}
      {row.reason && <ReadableValue value={row.reason} />}
      <WorkflowReferences
        projectId={projectId}
        ownerId={target.owner_id}
        current="records"
        source={{
          ...row,
          execution_id: target.execution_id,
          session_missing: missing,
          turn_id: turnId,
          session_id: target.session_id || row.session_id,
        }}
      />
      {missing ? (
        <p>未保留此轮会话和冻结任务，可查看交付材料和回执。</p>
      ) : turnId ? (
        <LazyDetails summary="冻结输入">
          <FrozenTask {...props} target={{ ...target, turn_id: turnId }} />
        </LazyDetails>
      ) : (
        row.actor?.kind !== "agent" &&
        state.value?.execution?.inputs && (
          <LazyDetails summary="冻结输入">
            <ReadableValue value={state.value.execution.inputs} />
          </LazyDetails>
        )
      )}
      <LazyDetails summary="决定与回执">
        <Facts {...props} first={state.value!} />
      </LazyDetails>
      <RawJsonLink source="execution" params={params} />
    </article>
  );
}

export function WorkflowReaderContent({
  onWorkflowSelection,
  ...props
}: Detail & {
  onWorkflowSelection?: (session: string, turn: string) => void;
}) {
  const { projectId, request, target } = props;
  const domain = useContext(DomainProvider);
  switch (target.kind) {
    case "round":
      return (
        <RoleConversation
          workflowReader
          onWorkflowSelection={onWorkflowSelection}
          project={{ id: projectId }}
          request={request}
          initialOwner={target.owner_id}
          initialSession={target.session_id}
          initialTurn={target.turn_id}
          showWorkflowReferences
          refresh={async () => {}}
          streamGeneration={domain?.streamGeneration}
        />
      );
    case "step":
      return <StepRecord {...props} />;
    case "task-view":
      return <FrozenTask {...props} />;
    case "delivery":
      return (
        <MaterialPreview
          projectId={projectId}
          request={request}
          ownerId={target.owner_id}
          outputId={target.output_id!}
          title="交付材料"
        />
      );
  }
}

function ReaderDialog({
  back,
  close,
  stack,
  ...scope
}: Scope & { stack: WorkflowLocation[]; back: () => void; close: () => void }) {
  const current = stack.at(-1)!;
  const title = names[current.kind];
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const el = dialog.current!;
    el.showModal();
    return () => el.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-label={title}
      className="workflow-reader"
      onCancel={(e) => {
        e.preventDefault();
        back();
      }}
    >
      <header className="workflow-reader-bar">
        <strong>{title}</strong>
        {stack.length > 1 && <button onClick={back}>返回上一级</button>}
        <button onClick={close}>关闭</button>
      </header>
      {/* Keep the selected round and scroll position when following a link.
          A second visit to the same kind replaces the previous live reader
          so that only one conversation polls for updates. */}
      {stack.map((target, i) =>
        !stack.slice(i + 1).some((item) => item.kind === target.kind) ? (
          <div
            key={i}
            className="workflow-reader-content"
            hidden={target !== current}
          >
            <WorkflowReaderContent {...scope} target={target} />
          </div>
        ) : null,
      )}
    </dialog>
  );
}

export function WorkflowReader({
  children,
  ...scope
}: Scope & { children: ReactNode }) {
  const [stack, setStack] = useState<WorkflowLocation[]>([]);
  return (
    <WorkflowReaderContext.Provider
      value={(target) => setStack((prev) => [...prev, target])}
    >
      {children}
      {stack.length > 0 && (
        <ReaderDialog
          {...scope}
          stack={stack}
          back={() => setStack(stack.slice(0, -1))}
          close={() => setStack([])}
        />
      )}
    </WorkflowReaderContext.Provider>
  );
}

export function StandaloneReader({
  params,
  ...scope
}: Scope & { params: Row }) {
  const kind = params.read;
  if (!Object.hasOwn(names, kind))
    return <RawJsonReader request={scope.request} />;
  if (
    !params.owner_id ||
    !(kind === "step"
      ? params.execution_id
      : kind === "round"
        ? params.session_id
        : kind === "delivery"
          ? params.output_id
          : params.turn_id)
  )
    return <p role="alert">链接缺少记录编号。</p>;
  return (
    <WorkflowReader {...scope}>
      <WorkflowReaderContent
        {...scope}
        target={{ ...params, kind } as WorkflowLocation}
      />
    </WorkflowReader>
  );
}
