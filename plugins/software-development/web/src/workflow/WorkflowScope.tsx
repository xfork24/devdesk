import { DecisionForm } from "./manager/DecisionForm";
import { WorkflowTeamManager } from "./manager/WorkflowTeamManager";
import { ReadState, WorkflowInstanceView, useReading } from "@devdesk/web-kit";
import { type Request, Row } from "@devdesk/web-sdk";

export function WorkflowScope({
  projectId,
  ownerId = projectId,
  request,
  refresh,
  records,
  view,
  target,
  onDiscussion,
  tasks = [],
}: {
  projectId: string;
  ownerId?: string;
  request: Request;
  refresh: () => Promise<void>;
  records: Row[];
  view: string;
  target: Row;
  onDiscussion: (id: string, owner: string, turnId?: string) => void;
  tasks?: Row[];
}) {
  const knownRoots = records.filter(
    (record) =>
      record.type === "workflow_instance" &&
      record.data.parent_execution_id == null &&
      record.work_root !== false &&
      record.data.owner_id === ownerId,
  );
  const state = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: ownerId,
      view: knownRoots.length ? "owners" : undefined,
    },
    ownerId !== projectId &&
      (!knownRoots.length || (view === "manager" && tasks.length > 0)),
  );
  const destination = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: ownerId,
      instance_id: target.instance_id,
      execution_id: target.execution_id,
    },
    Boolean(target.instance_id && target.execution_id),
  );
  const roots = new Map<string, Row>();
  const startedTaskOwners = new Set<string>([
    ...records
      .filter((record) => record.type === "workflow_instance")
      .map((record) => record.data.owner_id),
    ...(state.value?.owners || []),
    ...(state.value?.records || []).map((entry: Row) => entry.owner_id),
  ]);
  for (const record of knownRoots) {
    roots.set(record.id, {
      ...record,
      _reading:
        ownerId === projectId
          ? record._reading
          : { ...record._reading, owner_kind: "feature", feature_id: ownerId },
    });
  }
  for (const entry of state.value?.records || []) {
    if (roots.has(entry.instance_id)) {
      const record = roots.get(entry.instance_id)!;
      roots.set(entry.instance_id, { ...record, _reading: entry });
    }
    if (
      (!entry.historical || entry.instance_id === target.instance_id) &&
      !entry.parent_execution_id &&
      !roots.has(entry.instance_id)
    ) {
      roots.set(entry.instance_id, {
        id: entry.instance_id,
        name: entry.instance_name,
        _reading: entry,
        data: { owner_id: entry.owner_id, steps: [], status: "queued" },
      });
    }
  }
  for (const entry of destination.value?.record
    ? [destination.value.record]
    : destination.value?.records || []) {
    const id = entry.root_instance_id || entry.instance_id;
    if (!roots.has(id))
      roots.set(id, {
        id,
        name: entry.instance_name,
        _reading: entry,
        data: { owner_id: ownerId, steps: [], status: "queued" },
      });
  }
  return (
    <>
      <ReadState {...state} />
      {[...roots.values()].map((record) =>
        view === "manager" ? (
          <WorkflowTeamManager
            key={record.id}
            {...{ request, record, projectId, ownerId, refresh }}
            unstartedTasks={tasks.filter(
              (task) =>
                !startedTaskOwners.has(task.id) &&
                (task.relations?.feature?.includes(record.data.owner_id) ||
                  task.feature_id === record.data.owner_id),
            )}
          />
        ) : (
          <WorkflowInstanceView
            key={record.id}
            renderConfirmation={({
              execution,
              ownerId: stepOwner,
              disabled,
              beginDraft,
              confirm,
            }) =>
              execution.step === "approval" ? (
                <DecisionForm
                  key={execution.outputs?.result}
                  projectId={projectId}
                  ownerId={stepOwner}
                  delivery={{ request, outputId: execution.outputs?.result }}
                  title="确认此版本结果"
                  disabled={disabled}
                  capture={beginDraft}
                  onDecide={(_, reason, signed) => confirm(reason, signed)}
                />
              ) : null
            }
            {...{
              request,
              record,
              projectId,
              ownerId,
              refresh,
              target,
              onDiscussion,
            }}
          />
        ),
      )}
      {state.value && !roots.size && (
        <p className="muted">当前 Feature 尚无已启动的工作流程。</p>
      )}
    </>
  );
}
