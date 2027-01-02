import { EffectRuling } from "./EffectRuling";
import {
  type ReactNode,
  useContext,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { ChevronRight } from "lucide-react";
import { displayText } from "../sdk/display-text";
import { ActionButton } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { type Request, type Row } from "../sdk/rpc-types";
import { ReadState } from "./reading";
import { decisionAuthor } from "./decision-author";
import { useReading } from "./reading-state";
import {
  isWorkflowInputFile,
  workflowReceiptSummary,
} from "./workflow-material";
import { useRuntimeRefresh } from "./useRuntimeRefresh";
import { WorkflowStepInput } from "./WorkflowStepInput";
import { DelegationAuthorizationPanel } from "./DelegationAuthorizationPanel";
import { failureCodeLabel } from "./failure-labels";
import { ManagerResume, type ResumeRuntime } from "./ManagerResume";
import { WorkflowReasonText } from "./WorkflowReasonText";
import { WorkflowReaderContext } from "./workflow-reader-context";
import { WorkflowReferences } from "./WorkflowReferences";
import { WorkflowStageProgress } from "./WorkflowStageProgress";

type Props = {
  nested?: boolean;
  showRecoveryDetails?: boolean;
  inlineReferences?: boolean;
  parentCancellationRequested?: boolean;
  request: Request;
  record: Row;
  projectId: string;
  refresh: () => Promise<void>;
  onDiscussion?: (id: string, owner: string, turnId?: string) => void;
  renderConfirmation?: (props: {
    execution: Row;
    ownerId: string;
    disabled: boolean;
    beginDraft: () => void;
    confirm: (reason: string, acknowledgements?: Row[]) => Promise<void>;
  }) => ReactNode;
  target?: Row;
  ownerId?: string;
};
type ActionBaseline = {
  target: string;
  revision: number;
  planRevision: string;
  controlVersion: number;
  stepRevision?: number;
  execution?: Row;
};
type StageNavigation = {
  key: string;
  hasSteps: boolean;
  visitedPages: number[];
};
const stepPageSize = 100;
const stateLabels: Record<string, string> = {
  queued: "等待前置",
  running: "执行中",
  waiting_input: "等待输入",
  waiting_confirmation: "等待人类确认",
  awaiting_acceptance: "等待接纳",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
  skipped: "已跳过",
  needs_reconciliation: "执行中断",
};
const approvalStatuses = ["waiting_confirmation", "awaiting_acceptance"];

// Rework advances round. Technical retries keep the round and replace the
// execution. Only a readiness receipt can tell us the remaining allowance.
function recoveryLabel(recovery: Row) {
  const { kind, remaining, status } = recovery;
  if (kind === "stopped_by_person") return "由人停止，需要时重试";
  if (status === "external_blocked") {
    return kind === "delegation_authorization"
      ? "等待研发委托授权"
      : "等待外部处理";
  }
  const stopped = status === "exhausted";
  const technical = ["technical_failure", "agent_diagnosis"].includes(kind);
  if (technical && Number.isSafeInteger(remaining)) {
    if (!stopped || remaining === 0)
      return "自动技术重试剩余 " + remaining + " 次";
    return "自动恢复已停止，技术重试剩余 " + remaining + " 次";
  }
  if (stopped) {
    if (kind === "review_rework") return "自动返工已停止";
    if (kind === "agent_output_repair") return "自动修订已停止";
    if (kind === "confirmation_blocked") return "自动核查返工已停止";
    return "自动恢复已停止";
  }
  return status === "needs_manager" ? "待团队主管恢复" : "";
}
const waitingStatuses = ["waiting_input", ...approvalStatuses];
/** A manager that does nothing more until a person resumes it. One the platform restarts
 * by itself is still on its way. */
const managerStopped = (manager: Row) =>
  manager.status === "active"
    ? manager.run_state === "needs_attention"
    : ["paused", "failed", "needs_reconciliation", "budget_exhausted"].includes(
        manager.status,
      ) && !["timeout_recovery", "rate_limited"].includes(manager.run_state);

const qualificationStatuses = [
  ...waitingStatuses,
  "queued",
  "failed",
  "needs_reconciliation",
];
// Collapsed stage rows still report where the work currently stands.
function stageStatus(executions: Row[]): { key: string; label: string } {
  const statuses = executions.map((row: Row) => row.execution.status);
  const pick = (key: string) => ({ key, label: stateLabels[key] || key });
  if (statuses.includes("failed")) return pick("failed");
  if (statuses.includes("needs_reconciliation"))
    return pick("needs_reconciliation");
  if (statuses.includes("running")) return pick("running");
  const waiting = statuses.find((status) => waitingStatuses.includes(status));
  if (waiting) return pick(waiting);
  if (
    statuses.length &&
    statuses.every((status) => ["completed", "skipped"].includes(status))
  )
    return pick("completed");
  return pick("queued");
}

function StepReferences({
  request,
  source,
  projectId,
  ownerId,
  platform,
  inlineReferences,
}: {
  request: Request;
  source: Row;
  projectId: string;
  ownerId: string;
  platform: boolean;
  inlineReferences: boolean;
}) {
  const materials = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: ownerId,
      instance_id: source.instance_id,
      execution_id: source.execution_id,
      ...(platform ? {} : { view: "material_references" }),
    },
    source.status !== "queued" || Boolean(source.retry_of),
  );
  const frozen = useReading(
    request,
    "query.execution_task",
    { project_id: projectId, turn_id: source.turn_id },
    Boolean(source.turn_id && !source.session_missing),
  );
  const task = frozen.value?.task?.task || frozen.value?.task;
  const inputs = new Map<string, Row>(
    (materials.value?.record?.input_materials || [])
      .filter(
        (material: Row) =>
          !task?.inputs || Object.hasOwn(task.inputs, material.port),
      )
      .map((material: Row) => [material.port, material]),
  );
  for (const [port, value] of Object.entries(task?.inputs || {})) {
    const origin = task.input_sources?.[port];
    const material = inputs.get(port);
    const id =
      origin?.source_output_id || origin?.binding?.material_ref || material?.id;
    if (!id && !isWorkflowInputFile(port, origin, value)) continue;
    inputs.set(port, {
      port,
      id,
      name:
        material?.name ||
        frozen.value?.input_material_names?.[id] ||
        (value as Row | undefined)?.name,
      owner_id: origin?.source_owner_id,
    });
  }
  return (
    <>
      <WorkflowReferences
        source={{
          ...source,
          input_materials: [...inputs.values()],
          retry_drafts:
            task?.runtime_context?.retry_drafts ??
            materials.value?.record?.retry_drafts,
        }}
        {...{ projectId, ownerId }}
        current="overview"
        inlineRequest={inlineReferences ? request : undefined}
        platformExecution={platform ? materials.value : undefined}
      />
      {source.session_missing && (
        <p className="muted">
          未保留此轮会话和冻结任务，可查看仍有记录的交付材料。
        </p>
      )}
      {materials.error && <ReadState {...materials} />}
      {frozen.error && <ReadState {...frozen} />}
    </>
  );
}

function StepActions({
  execution,
  platform,
  ownerId,
  onDiscussion,
  onRework,
  reworkUnavailable,
}: {
  execution: Row;
  platform: boolean;
  ownerId: string;
  onDiscussion: Props["onDiscussion"];
  onRework?: () => void;
  reworkUnavailable?: string;
}) {
  const reader = useContext(WorkflowReaderContext);
  const discussionUnavailable = execution.session_missing
    ? "历史归档未保留该轮会话。"
    : !execution.session_id
      ? "此执行没有关联的 Agent 会话。"
      : !onDiscussion && !reader
        ? "当前页面无法打开 Agent 讨论。"
        : undefined;
  return (
    <div className="actions workflow-step-actions">
      {!platform && (
        <ActionButton
          type="button"
          disabled={Boolean(discussionUnavailable)}
          title={discussionUnavailable}
          aria-description={discussionUnavailable}
          onClick={() =>
            onDiscussion
              ? onDiscussion(execution.session_id, ownerId, execution.turn_id)
              : reader?.({
                  kind: "round",
                  owner_id: ownerId,
                  session_id: execution.session_id,
                  turn_id: execution.turn_id,
                })
          }
        >
          打开Agent讨论
        </ActionButton>
      )}
      <ActionButton
        type="button"
        disabled={Boolean(reworkUnavailable) || !onRework}
        title={reworkUnavailable}
        aria-description={reworkUnavailable}
        onClick={onRework}
      >
        从此步骤返工
      </ActionButton>
    </div>
  );
}

function platformStep(execution: Row, executor?: string) {
  return (
    !execution.session_id &&
    ["tool", "workflow", "control"].includes(executor || "")
  );
}

export function WorkflowInstanceView({
  request,
  record,
  nested = false,
  showRecoveryDetails = false,
  inlineReferences = false,
  parentCancellationRequested = false,
  projectId,
  refresh,
  onDiscussion,
  renderConfirmation,
  target = {},
  ownerId,
}: Props) {
  const { error, setError, capture, beginFeedback, endFeedback } =
    useActionFeedback();
  const [data, setData] = useState<Row>(),
    [busy, setBusy] = useState(false);
  const [reasons, setReasons] = useState<Record<string, string>>({});
  const [childOffset, setChildOffset] = useState(0);
  const [stepOffset, setStepOffset] = useState(0);
  const [stageNavigation, setStageNavigation] = useState<StageNavigation>();
  const stageElements = useRef(new Map<string, HTMLElement>());
  const drafts = useRef(new Map<string, ActionBaseline>());
  const attempts = useRef(
    new Map<string, { fingerprint: string; id: string }>(),
  );
  const storageKey = `devdesk:v5:runtime:${projectId}:${record.id}`;
  const [open, setOpen] = useState<Record<string, boolean>>(() => {
    try {
      return JSON.parse(localStorage.getItem(storageKey) || "{}");
    } catch {
      return {};
    }
  });
  const opened = useRef(open);
  opened.current = open;
  const epoch = useRef(0);
  const focusedTarget = useRef("");
  const locatedTarget = useRef("");
  const invalidate = useCallback(() => {
    epoch.current += 1;
  }, []);
  const load = useCallback(
    async (fresh = false) => {
      const current = ++epoch.current;
      const focusKey = `${target.instance_id || ""}:${target.execution_id || ""}`;
      const locate =
        target.instance_id &&
        target.execution_id &&
        locatedTarget.current !== focusKey;
      const firstPage = await request(
        "query.workflow_instance",
        {
          id: record.id,
          project_id: projectId,
          view: "status",
          child_offset: childOffset,
          step_offset: stepOffset,
          step_limit: stepPageSize,
          ...(locate
            ? {
                focus_instance_id: target.instance_id,
                focus_execution_id: target.execution_id,
              }
            : {}),
        },
        { fresh },
      );
      const pages: Row[] = [firstPage];
      const totalSteps = Number(firstPage.step_total || 0);
      if (
        totalSteps > (firstPage.runtime?.steps?.length || 0) &&
        totalSteps <= 1000
      ) {
        const loadedOffset = Number(firstPage.step_offset || 0);
        const offsets: number[] = [];
        for (let offset = 0; offset < totalSteps; offset += stepPageSize) {
          if (offset !== loadedOffset) offsets.push(offset);
        }
        const extra = await Promise.all(
          offsets.map((offset) =>
            request(
              "query.workflow_instance",
              {
                id: record.id,
                project_id: projectId,
                view: "status",
                child_offset: childOffset,
                step_offset: offset,
                step_limit: stepPageSize,
              },
              { fresh },
            ),
          ),
        );
        pages.push(...extra);
      }
      const stepById = new Map<string, Row>();
      const planStepByKey = new Map<string, Row>();
      const mergedRevisions: Row = {};
      const mergedReconciliations: Row = {};
      const mergedCompletion: Row = {};
      const mergedSourceRework: Row = {};
      const mergedActors: Row = {};
      for (const page of pages) {
        for (const step of page.runtime?.steps || []) {
          stepById.set(step.id, step);
        }
        for (const step of page.plan?.steps || []) {
          planStepByKey.set(step.node_id || step.key, step);
        }
        Object.assign(mergedRevisions, page.step_revisions || {});
        Object.assign(mergedReconciliations, page.step_reconciliations || {});
        Object.assign(mergedCompletion, page.completion_status || {});
        Object.assign(mergedSourceRework, page.source_publication_rework || {});
        Object.assign(mergedActors, page.actors || {});
      }
      const result: Row =
        pages.length === 1
          ? firstPage
          : {
              ...firstPage,
              step_offset: 0,
              next_step_offset: null,
              runtime: {
                ...firstPage.runtime,
                steps: [...stepById.values()],
              },
              plan: firstPage.plan
                ? {
                    ...firstPage.plan,
                    steps: [...planStepByKey.values()],
                  }
                : firstPage.plan,
              step_revisions: mergedRevisions,
              step_reconciliations: mergedReconciliations,
              completion_status: mergedCompletion,
              source_publication_rework: mergedSourceRework,
              actors: mergedActors,
            };
      const completionStatus = { ...result.completion_status };
      const qualifiedSteps = new Set<string>();
      await Promise.all(
        (result.runtime?.steps || [])
          .filter(
            (step: Row) =>
              qualificationStatuses.includes(step.status) &&
              (opened.current["step:" + step.id] ||
                (approvalStatuses.includes(step.status) &&
                  !parentCancellationRequested &&
                  !result.runtime.cancel_requested &&
                  result.runtime.status !== "cancelled")),
          )
          .map(async (step: Row) => {
            const qualified = await request(
              "query.workflow_instance",
              {
                id: record.id,
                project_id: projectId,
                execution_id: step.id,
                view: "qualification",
              },
              { fresh },
            );
            if (qualified.completion_status?.[step.id]) {
              completionStatus[step.id] = qualified.completion_status[step.id];
              qualifiedSteps.add(step.id);
            }
          }),
      );
      // Work whose manager stopped moves no more, and a signature can outlive the
      // manager that must accept it. The page then offers to resume that manager.
      const rootId = result.runtime?.root_instance_id || record.id;
      let failedManager: Row | undefined;
      if (
        !result.runtime?.paused &&
        !result.runtime?.cancel_requested &&
        !["completed", "cancelled"].includes(result.runtime?.status)
      ) {
        const manager = await request(
          "query.orchestration",
          {
            project_id: projectId,
            root_instance_id: rootId,
            view: "current",
          },
          { fresh },
        ).catch(() => undefined);
        if (
          manager?.record?.data?.root_instance_id === rootId &&
          managerStopped(manager.record.data)
        )
          failedManager = manager.record;
      }
      if (epoch.current === current) {
        if (locate) {
          locatedTarget.current = focusKey;
          setStepOffset(result.step_offset || 0);
          setChildOffset(result.child_offset || 0);
        }
        setData({
          ...result,
          completion_status: completionStatus,
          qualifiedSteps,
          failedManager,
          _projectId: projectId,
        });
      }
    },
    [
      request,
      record.id,
      projectId,
      parentCancellationRequested,
      childOffset,
      stepOffset,
      target.instance_id,
      target.execution_id,
    ],
  );
  useRuntimeRefresh(load, projectId, record.id, {
    invalidate,
    onError: (value) => setError(String(value)),
  });
  const openedSteps = JSON.stringify(
    Object.keys(open).filter((key) => key.startsWith("step:") && open[key]),
  );
  useEffect(() => {
    if (openedSteps !== "[]")
      void load().catch((value) => setError(String(value)));
  }, [openedSteps, load, setError]);

  useEffect(() => {
    try {
      localStorage.setItem(storageKey, JSON.stringify(open));
    } catch {}
  }, [storageKey, open]);
  const activeData =
    data?._projectId === projectId && data?.record?.id === record.id
      ? data
      : undefined;
  const runtime = activeData?.runtime || record.data,
    current = activeData?.record || record,
    plan = activeData?.plan || runtime.plan?.document;
  const cancellationRequested =
    parentCancellationRequested ||
    runtime.cancel_requested === true ||
    runtime.status === "cancelled";
  useEffect(() => {
    if (
      !stageNavigation ||
      !activeData ||
      (activeData.step_offset ?? 0) !== stepOffset
    )
      return;
    const hasLoadedSteps = activeData.plan?.steps?.some(
      (step: Row) => step.stage === stageNavigation.key,
    );
    if (stageNavigation.hasSteps && !hasLoadedSteps) {
      const visited = new Set([...stageNavigation.visitedPages, stepOffset]);
      for (
        let offset = 0;
        offset < activeData.step_total;
        offset += stepPageSize
      ) {
        if (!visited.has(offset)) {
          setStageNavigation({
            ...stageNavigation,
            visitedPages: [...visited],
          });
          setStepOffset(offset);
          return;
        }
      }
    }
    const element = stageElements.current.get(stageNavigation.key);
    if (!element || open[`stage:${stageNavigation.key}`] === false) return;
    element.scrollIntoView({
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches
        ? "auto"
        : "smooth",
      block: "start",
    });
    element
      .querySelector<HTMLButtonElement>(".workflow-stage-toggle")
      ?.focus({ preventScroll: true });
    setStageNavigation(undefined);
  }, [stageNavigation, activeData, stepOffset, open]);
  function selectStage(key: string, stepCount: number) {
    setOpen((previous) => ({ ...previous, [`stage:${key}`]: true }));
    setStageNavigation({ key, hasSteps: stepCount > 0, visitedPages: [] });
  }
  const draftKey = (executionId: string) =>
    `${projectId}:${record.id}:${executionId}`;
  function baseline(execution?: Row): ActionBaseline {
    return {
      target: current.id,
      revision: current.revision,
      planRevision: runtime.active_plan_revision_id,
      controlVersion: runtime.control_version,
      stepRevision: execution
        ? activeData?.step_revisions?.[execution.id]
        : undefined,
      execution: execution
        ? {
            id: execution.id,
            step: execution.step,
            input_digest: execution.input_digest,
            outputs: execution.outputs,
          }
        : undefined,
    };
  }
  function beginDraft(execution: Row) {
    const key = draftKey(execution.id);
    if (!drafts.current.has(key)) drafts.current.set(key, baseline(execution));
  }
  const historical = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: projectId,
      owner_id: ownerId || runtime.owner_id,
      instance_id: record.id,
      execution_id: target.execution_id,
    },
    Boolean(
      activeData &&
      target.execution_id &&
      target.instance_id === record.id &&
      !runtime.steps.some((step: Row) => step.id === target.execution_id),
    ),
  );
  useEffect(() => {
    if (!target.execution_id) {
      focusedTarget.current = "";
      return;
    }
    if (!activeData) return;
    const focus = `${record.id}:${target.instance_id}:${target.execution_id}`;
    if (focusedTarget.current === focus) return;
    const selected = activeData.runtime.steps.find(
      (step: Row) => step.id === target.execution_id,
    );
    const next: Record<string, boolean> = {};
    if (selected) {
      const definition = activeData.plan?.steps?.find(
        (step: Row) => step.key === selected.step,
      );
      if (definition) next[`stage:${definition.stage}`] = true;
      next[`step:${selected.id}`] = true;
    } else if (target.instance_id && target.instance_id !== record.id) {
      for (const child of (activeData.children || []).filter(
        (child: Row) => child.id === activeData.focus?.child_id,
      )) {
        const parent = activeData.runtime.steps.find(
          (step: Row) => step.id === child.data.parent_execution_id,
        );
        const definition = activeData.plan?.steps?.find(
          (step: Row) => step.key === parent?.step,
        );
        if (definition) next[`stage:${definition.stage}`] = true;
        if (parent) next[`step:${parent.id}`] = true;
        next[child.id] = true;
      }
    }
    if (!Object.keys(next).length) return;
    focusedTarget.current = focus;
    setOpen((current) =>
      Object.keys(next).some((key) => !current[key])
        ? { ...current, ...next }
        : current,
    );
  }, [target.execution_id, target.instance_id, record.id, activeData]);
  useEffect(() => {
    if (!target.execution_id || !open[`step:${target.execution_id}`]) return;
    const element = document.getElementById(
      `workflow-execution-${target.execution_id}`,
    );
    if (!element) return;
    element.scrollIntoView({ block: "center" });
    element
      .querySelector<HTMLButtonElement>(".workflow-step-toggle")
      ?.focus({ preventScroll: true });
  }, [target.execution_id, open]);
  async function retryManager(manager: Row, runtime: ResumeRuntime) {
    setBusy(true);
    setError("");
    try {
      await request("orchestration.resume", {
        project_id: projectId,
        target: manager.id,
        expected_revision: manager.revision,
        command_id: crypto.randomUUID(),
        payload: { epoch: manager.data.epoch, runtime },
      });
      await load(true);
      await refresh();
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }
  async function act(method: string, payload: Row = {}, execution?: Row) {
    capture();
    beginFeedback();
    setBusy(true);
    setError("");
    try {
      const executionId = execution?.id || payload.execution_id || "";
      const retrying = method === "workflow.step.retry";
      const original =
        (!retrying && drafts.current.get(draftKey(executionId))) ||
        baseline(execution);
      const originalPayload = { ...payload };
      if (original.execution) {
        for (const key of ["step", "execution_id", "input_digest", "outputs"])
          if (key in originalPayload)
            originalPayload[key] =
              original.execution[key === "execution_id" ? "id" : key];
      }
      const params = {
        project_id: projectId,
        target: original.target,
        expected_revision: original.revision,
        payload: {
          ...originalPayload,
          plan_revision_id: original.planRevision,
          control_version: original.controlVersion,
          ...(original.stepRevision !== undefined
            ? { expected_step_revision: original.stepRevision }
            : {}),
        },
      };
      const key = `${draftKey(executionId)}:${method}`;
      const fingerprint = JSON.stringify(params);
      if (attempts.current.get(key)?.fingerprint !== fingerprint)
        attempts.current.set(key, { fingerprint, id: crypto.randomUUID() });
      const result = await request(method, {
        ...params,
        command_id: attempts.current.get(key)!.id,
      });
      attempts.current.delete(key);
      drafts.current.delete(draftKey(executionId));
      if (
        method === "workflow.step.retry" &&
        result?.dispatch_required &&
        result?.execution?.id
      ) {
        try {
          await request("workflow.step.dispatch", {
            project_id: projectId,
            target: result.id || original.target,
            expected_revision: result.revision ?? original.revision,
            command_id: crypto.randomUUID(),
            payload: {
              step: result.execution.step,
              execution_id: result.execution.id,
              expected_step_revision: result.step_revision ?? 1,
              plan_revision_id:
                result.plan_revision_id ?? original.planRevision,
              control_version:
                result.control_version ?? original.controlVersion,
              reason: "人工手动重试并立即派发",
            },
          });
        } catch (error) {
          setError(`重试已排队，暂未派发。 ${String(error)}`);
        }
      }
      setReasons((previous) => {
        const next = { ...previous };
        delete next[executionId];
        return next;
      });
      await load(true);
      await refresh();
    } catch (error) {
      // Older hosts reject a second command from a stale tab. Refresh
      // the authoritative qualification instead of leaving a second form.
      if (
        method === "workflow.step.confirm" &&
        String(error).includes("该确切执行与产物已有确认")
      ) {
        drafts.current.delete(draftKey(execution?.id || payload.execution_id));
        await load(true).catch((readError) => setError(String(readError)));
      } else {
        setError(String(error));
      }
    } finally {
      setBusy(false);
      endFeedback();
    }
  }
  const toggle = (key: string, defaultOpen = false) =>
    setOpen((previous) => ({
      ...previous,
      [key]: !(previous[key] ?? defaultOpen),
    }));
  if (!activeData)
    return (
      <section className="panel" aria-label="当前工作流">
        <p role="status">正在读取步骤与操作…</p>
        {error ? <p role="alert">{error}</p> : null}
      </section>
    );
  return (
    <section
      className={`panel workflow-instance${nested ? " workflow-instance-child" : ""}`}
      aria-label={displayText(nested ? "子流程进度" : "当前工作流")}
    >
      <div className="panel-heading">
        <div>
          <h3>{displayText(current.name || "工作流程")}</h3>
          <p>
            {displayText(stateLabels[runtime.status] || runtime.status)}
            {displayText(runtime.paused ? " · 已暂停" : "")}
            {cancellationRequested &&
              runtime.status !== "cancelled" &&
              " · 已请求取消"}
          </p>
        </div>
        <div className="actions">
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() =>
              void load(true).catch((error) => setError(String(error)))
            }
          >
            刷新进度
          </ActionButton>
          {!cancellationRequested && runtime.status !== "completed" ? (
            <>
              <ActionButton
                type="button"
                disabled={busy}
                onClick={() =>
                  void act(
                    runtime.paused ? "workflow.resume" : "workflow.pause",
                  )
                }
              >
                {displayText(runtime.paused ? "恢复流程" : "暂停流程")}
              </ActionButton>
              <ActionButton
                type="button"
                disabled={
                  busy ||
                  !runtime.steps.every((s: Row) =>
                    ["completed", "skipped"].includes(s.status),
                  )
                }
                onClick={() =>
                  void act("workflow.complete", {
                    reason: "用户确认完成当前流程",
                  })
                }
              >
                完成流程
              </ActionButton>
              <ActionButton
                type="button"
                disabled={busy}
                onClick={() => void act("workflow.cancel")}
              >
                停止流程
              </ActionButton>
            </>
          ) : null}
        </div>
      </div>
      {!nested && activeData?.failedManager && !cancellationRequested && (
        <section className="panel" role="status" aria-label="团队主管已停下">
          <p>
            <strong>团队主管已停下，恢复后流程才会继续。</strong>
            {activeData.failedManager.data.reason &&
              ` 停因：${displayText(activeData.failedManager.data.reason)}`}
          </p>
          <div className="actions">
            <ManagerResume
              projectId={projectId}
              controllerId={activeData.failedManager.id}
              request={request}
              busy={busy}
              onResume={(runtime) =>
                retryManager(activeData.failedManager, runtime)
              }
            />
          </div>
        </section>
      )}
      {!nested && (
        <WorkflowStageProgress
          request={request}
          record={current}
          projectId={projectId}
          onStageSelect={selectStage}
        />
      )}
      {historical.loading && <ReadState {...historical} />}
      {historical.error && <ReadState {...historical} />}
      {historical.value?.record && (
        <article className="workflow-step-runtime" aria-label="历史流程步骤">
          <h4>
            {displayText(historical.value.record.step_name)} · 历史执行第{" "}
            {displayText(historical.value.record.round)} 轮
          </h4>
          <p>
            {displayText(
              historical.value.record.reason || historical.value.record.status,
            )}
          </p>
          <p className="muted">
            此步骤属于原计划{" "}
            {displayText(historical.value.record.plan_revision_id)}
            ，下方展示当前流程。
          </p>
          <WorkflowReferences
            source={{
              ...historical.value.record,
              execution_id: historical.value.record.id,
            }}
            projectId={projectId}
            ownerId={ownerId || runtime.owner_id}
            current="overview"
            inlineRequest={inlineReferences ? request : undefined}
            platformExecution={
              platformStep(
                historical.value.record,
                historical.value.record.actor?.kind,
              )
                ? historical.value
                : undefined
            }
          />
          <StepActions
            execution={historical.value.record}
            platform={platformStep(
              historical.value.record,
              historical.value.record.actor?.kind,
            )}
            ownerId={historical.value.record.owner_id || runtime.owner_id}
            onDiscussion={onDiscussion}
            reworkUnavailable="请从当前计划中的步骤发起返工。"
          />
        </article>
      )}
      {(plan?.stages || []).map((stage: Row) => {
        const definitions = plan.steps.filter(
          (step: Row) => step.stage === stage.key,
        );
        const executions = definitions
          .map((definition: Row) => ({
            definition,
            execution: runtime.steps?.find(
              (execution: Row) => execution.step === definition.key,
            ),
          }))
          .filter((row: Row) => row.execution);
        const completed = executions.filter((row: Row) =>
          ["completed", "skipped"].includes(row.execution.status),
        ).length;
        const status = stageStatus(executions);
        const stageKey = `stage:${stage.key}`;
        const stageOpen = open[stageKey] ?? true;
        return (
          <section
            id={`workflow-stage-${record.id}-${stage.key}`}
            ref={(element) => {
              if (element) stageElements.current.set(stage.key, element);
              else stageElements.current.delete(stage.key);
            }}
            className={`workflow-stage-row workflow-status-${status.key}`}
            key={stage.key}
          >
            <ActionButton
              type="button"
              className="workflow-stage-toggle"
              aria-expanded={stageOpen}
              onClick={() => toggle(stageKey, true)}
            >
              <ChevronRight aria-hidden="true" />
              <strong>{displayText(stage.name)}</strong>
              <span>
                {displayText(completed)} /{" "}
                {displayText(
                  executions.length < definitions.length
                    ? `${executions.length}（本页，共 ${definitions.length} 步）`
                    : executions.length,
                )}{" "}
                · {displayText(status.label)}
              </span>
            </ActionButton>
            {stageOpen ? (
              <div className="workflow-stage-body">
                {stage.description ? (
                  <p className="muted workflow-reason-text">
                    {displayText(stage.description)}
                  </p>
                ) : null}
                {executions.map(({ definition, execution }: Row) => {
                  const completion =
                    activeData?.completion_status?.[execution.id];
                  const sourceRework =
                    activeData?.source_publication_rework?.[execution.id];
                  const recoveringSource = [
                    "rework_source_publication",
                    "retry_source_publication",
                  ].includes(execution.reconciliation?.resolution);
                  const unmet = completion?.satisfied === false;
                  const recovery = completion?.recovery;
                  const past =
                    showRecoveryDetails &&
                    (["completed", "cancelled"].includes(runtime.status) ||
                      ["completed", "skipped"].includes(execution.status));
                  const retryPending = [
                    "prepared",
                    "inspecting",
                    "retry_ready",
                  ].includes(execution.reconciliation?.status);
                  const reconciling =
                    execution.status === "needs_reconciliation";
                  const readyVersion = approvalStatuses.includes(
                    execution.status,
                  );
                  const confirmation = completion?.confirmation;
                  const alreadySigned = Boolean(
                    confirmation ||
                    (definition.confirmation === "human" &&
                      completion?.human_satisfied === true),
                  );
                  const showApproval =
                    readyVersion &&
                    !alreadySigned &&
                    !cancellationRequested &&
                    (!recovery ||
                      (recovery.kind === "review_rework" &&
                        recovery.status === "exhausted" &&
                        recovery.allow_human_approval === true));
                  const canSubmit =
                    !busy && activeData.qualifiedSteps.has(execution.id);
                  const confirm = (reason: string, acknowledgements?: Row[]) =>
                    act(
                      unmet
                        ? "workflow.step.approve"
                        : definition.confirmation === "human"
                          ? "workflow.step.confirm"
                          : "workflow.step.accept",
                      {
                        step: execution.step,
                        execution_id: execution.id,
                        input_digest: execution.input_digest,
                        outputs: execution.outputs,
                        accept_result: completion?.human_can_accept === true,
                        reason,
                        acknowledgements,
                      },
                      execution,
                    );
                  const customConfirmation =
                    showApproval &&
                    definition.confirmation === "human" &&
                    !unmet
                      ? renderConfirmation?.({
                          execution,
                          ownerId: runtime.owner_id,
                          disabled: !canSubmit,
                          beginDraft: () => beginDraft(execution),
                          confirm,
                        })
                      : null;
                  // Only the platform knows whether a person's retry would be refused.
                  const retryRefused =
                    recovery?.human_retry === false ||
                    (recovery?.status === "external_blocked" &&
                      recovery.human_retry !== true);
                  const platformMaterial =
                    execution.status === "waiting_input" &&
                    (execution.failure?.code === "platform_material_needed" ||
                      recovery?.kind === "platform_material");
                  const humanSatisfied =
                    completion?.human_satisfied ??
                    (definition.confirmation !== "human" || !!confirmation);
                  const stepKey = `step:${execution.id}`;
                  const stepOpen = !!open[stepKey];
                  const reworkUnavailable = cancellationRequested
                    ? "流程已请求取消，无法返工。"
                    : busy
                      ? "正在提交工作流操作。"
                      : ![
                            "completed",
                            "failed",
                            "cancelled",
                            "waiting_confirmation",
                            "awaiting_acceptance",
                          ].includes(execution.status)
                        ? `步骤当前为「${stateLabels[execution.status] || execution.status}」，暂时无法返工。`
                        : recovery &&
                            !["exhausted", "external_blocked"].includes(
                              recovery.status,
                            )
                          ? activeData.failedManager
                            ? "团队主管已停下，请先在页面上方恢复主管。"
                            : "该步骤仍在恢复流程中。"
                          : qualificationStatuses.includes(execution.status) &&
                              !activeData.qualifiedSteps.has(execution.id)
                            ? stepOpen
                              ? "正在核对该步骤的返工条件。"
                              : "展开步骤后核对返工条件。"
                            : undefined;
                  const children = (activeData?.children || []).filter(
                    (child: Row) =>
                      child.data.parent_execution_id === execution.id,
                  );
                  return (
                    <article
                      key={execution.id}
                      id={`workflow-execution-${execution.id}`}
                      aria-current={
                        target.execution_id === execution.id
                          ? "step"
                          : undefined
                      }
                      aria-label={displayText(`步骤 · ${definition.name}`)}
                      className={`workflow-step-runtime workflow-status-${execution.status}`}
                    >
                      <ActionButton
                        type="button"
                        className="workflow-step-toggle"
                        aria-expanded={stepOpen}
                        onClick={() => toggle(stepKey)}
                      >
                        <ChevronRight aria-hidden="true" />
                        <strong>{displayText(definition.name)}</strong>
                        <span
                          className={`workflow-badge workflow-status-${execution.status}`}
                        >
                          {displayText(
                            readyVersion && alreadySigned
                              ? "已确认，待接纳"
                              : retryPending
                                ? cancellationRequested
                                  ? "正在停止"
                                  : execution.status === "queued"
                                    ? "重试已排队"
                                    : "正在恢复"
                                : reconciling
                                  ? cancellationRequested
                                    ? "停止未完成"
                                    : "执行中断"
                                  : recovery?.status === "external_blocked" &&
                                      recovery.kind !== "stopped_by_person"
                                    ? recovery?.kind ===
                                      "delegation_authorization"
                                      ? "等待研发委托授权"
                                      : "等待外部处理"
                                    : showRecoveryDetails
                                      ? stateLabels[execution.status] ||
                                        execution.status
                                      : recovery?.status === "exhausted"
                                        ? "自动重试额度已用完"
                                        : recovery?.status === "needs_manager"
                                          ? "待团队主管恢复"
                                          : stateLabels[execution.status] ||
                                            execution.status,
                          )}
                        </span>
                      </ActionButton>
                      <p className="workflow-step-summary">
                        {execution.responsible_role?.name && (
                          <>{displayText(execution.responsible_role.name)} · </>
                        )}
                        {displayText(
                          activeData?.actors?.[execution.id]?.name ||
                            definition.executor?.type ||
                            "执行方式未记录",
                        )}{" "}
                        · {showRecoveryDetails ? "步骤第 " : "第 "}
                        {displayText(execution.round)} 轮
                        {showRecoveryDetails && (
                          <>
                            {execution.retry_of && " · 本轮重试"}
                            {execution.round > 1 &&
                              "（返工进入新一轮，技术重试沿用本轮）"}
                            {!past &&
                              !reconciling &&
                              recovery &&
                              recoveryLabel(recovery) &&
                              " · " + recoveryLabel(recovery)}
                          </>
                        )}
                        {execution.status === "completed" &&
                        workflowReceiptSummary(execution.outcome) ? (
                          <>
                            {" "}
                            ·{" "}
                            {displayText(
                              workflowReceiptSummary(execution.outcome),
                            )}
                          </>
                        ) : (
                          (execution.reason || execution.reason_truncated) && (
                            <>
                              {" · "}
                              <WorkflowReasonText
                                request={request}
                                projectId={projectId}
                                instanceId={record.id}
                                executionId={execution.id}
                                revision={
                                  activeData?.step_revisions?.[execution.id]
                                }
                                preview={execution.reason}
                                truncated={execution.reason_truncated}
                                active={stepOpen}
                              />
                            </>
                          )
                        )}
                        {execution.status === "running" &&
                          completion?.waiting?.reason && (
                            <>
                              {" · "}
                              {displayText(completion.waiting.reason)}
                            </>
                          )}
                        {execution.failure_code && (
                          <>
                            {" "}
                            <span
                              className="workflow-badge"
                              title={displayText(execution.failure_code)}
                            >
                              {displayText(
                                failureCodeLabel(execution.failure_code),
                              )}
                            </span>
                          </>
                        )}
                      </p>
                      {execution.reconciliation && (
                        <p
                          role={
                            [
                              "unresolved",
                              "conflicted",
                              "retry_failed",
                            ].includes(execution.reconciliation.status)
                              ? "alert"
                              : "status"
                          }
                          className="workflow-step-summary"
                        >
                          {[
                            "unresolved",
                            "conflicted",
                            "retry_failed",
                          ].includes(execution.reconciliation.status) ? (
                            <>
                              {cancellationRequested
                                ? "停止未完成，"
                                : recoveringSource
                                  ? "发布未完成，"
                                  : "重试未启动，"}
                              <WorkflowReasonText
                                request={request}
                                projectId={projectId}
                                instanceId={record.id}
                                executionId={execution.id}
                                revision={execution.reconciliation.revision}
                                field="reconciliation_message"
                                preview={
                                  execution.reconciliation.error?.message ||
                                  (execution.reconciliation.error
                                    ?.message_truncated
                                    ? ""
                                    : "上次执行没有返回结果，请重试")
                                }
                                truncated={Boolean(
                                  execution.reconciliation.error
                                    ?.message_truncated,
                                )}
                                active={stepOpen}
                              />
                              {execution.reconciliation.error?.code &&
                                execution.reconciliation.error.code !==
                                  "needs_reconciliation" && (
                                  <span
                                    title={displayText(
                                      execution.reconciliation.error.code,
                                    )}
                                  >
                                    {`（${displayText(failureCodeLabel(execution.reconciliation.error.code))}）`}
                                  </span>
                                )}
                            </>
                          ) : execution.reconciliation.status ===
                            "completed" ? (
                            "已恢复原执行结果"
                          ) : recoveringSource ? (
                            "正在恢复原源分支发布…"
                          ) : cancellationRequested ? (
                            "正在停止原执行…"
                          ) : (
                            "正在恢复此步骤…"
                          )}
                        </p>
                      )}
                      <StepActions
                        execution={{
                          ...execution,
                          session_missing:
                            activeData?.actors?.[execution.id]?.session_missing,
                        }}
                        platform={platformStep(
                          execution,
                          activeData?.actors?.[execution.id]?.kind ||
                            definition.executor?.type,
                        )}
                        ownerId={runtime.owner_id}
                        onDiscussion={onDiscussion}
                        reworkUnavailable={reworkUnavailable}
                        onRework={() =>
                          void act(
                            "workflow.step.rework",
                            {
                              execution_id: execution.id,
                              reason: "用户从此步骤发起返工",
                            },
                            execution,
                          )
                        }
                      />
                      {!showApproval &&
                        readyVersion &&
                        !alreadySigned &&
                        !cancellationRequested &&
                        completion?.confirmation_blocked_reason && (
                          <p className="error" role="alert">
                            {recovery?.status === "needs_manager"
                              ? `当前版本未通过确认前校验：${displayText(
                                  completion.confirmation_blocked_reason,
                                )}。已交由团队主管核查并安排返工，确认无误后再提交人类审批。`
                              : `当前版本无法审批通过：${displayText(
                                  completion.confirmation_blocked_reason,
                                )}。请点击「从此步骤返工」修订后再确认。`}
                          </p>
                        )}
                      {showApproval && (
                        <div
                          className="workflow-step-approval workflow-step-inline-input"
                          role="group"
                          aria-label="步骤审批"
                        >
                          {customConfirmation ?? (
                            <>
                              {completion?.confirmation_blocked_reason ? (
                                <p className="error" role="alert">
                                  当前版本无法审批通过：
                                  {displayText(
                                    completion.confirmation_blocked_reason,
                                  )}
                                  。请点击「从此步骤返工」修订后再确认。
                                </p>
                              ) : unmet ? (
                                <p className="muted" role="status">
                                  本步骤自动验收条件尚未满足；请先展开核对产物，确认无误再填写手动批准理由，或点击「从此步骤返工」。
                                </p>
                              ) : null}
                              <label>
                                {displayText(
                                  unmet
                                    ? "手动批准理由（必填）"
                                    : definition.confirmation === "human"
                                      ? "确认说明"
                                      : "接纳说明",
                                )}
                                <textarea
                                  disabled={Boolean(
                                    completion?.confirmation_blocked_reason,
                                  )}
                                  value={reasons[execution.id] || ""}
                                  onChange={(event) => {
                                    beginDraft(execution);
                                    setReasons((previous) => ({
                                      ...previous,
                                      [execution.id]: event.target.value,
                                    }));
                                  }}
                                />
                              </label>
                              <ActionButton
                                type="button"
                                disabled={
                                  !canSubmit ||
                                  Boolean(
                                    completion?.confirmation_blocked_reason,
                                  ) ||
                                  (unmet && !reasons[execution.id]?.trim())
                                }
                                onClick={() =>
                                  void confirm(reasons[execution.id] || "")
                                }
                              >
                                {displayText(
                                  unmet
                                    ? "手动 Approve 此版本"
                                    : definition.confirmation === "human"
                                      ? "确认此版本结果"
                                      : "接纳此版本结果",
                                )}
                              </ActionButton>
                            </>
                          )}
                        </div>
                      )}
                      {stepOpen ? (
                        <div className="workflow-step-body">
                          {definition.confirmation === "human" &&
                            completion &&
                            execution.status === "waiting_confirmation" &&
                            !humanSatisfied && (
                              <div role="status">
                                <p>
                                  {completion.pending
                                    ? "正在汇总完成条件，可先查看产物。"
                                    : unmet
                                      ? "本步骤验收未通过，需要先返工。"
                                      : "本步骤验收已通过，请核对产物并确认此版本，后续步骤将等待你的确认。"}
                                </p>
                              </div>
                            )}
                          <StepReferences
                            inlineReferences={inlineReferences}
                            key={`${execution.id}:${execution.status}`}
                            request={request}
                            source={{
                              owner_kind: record._reading?.owner_kind,
                              session_missing:
                                activeData?.actors?.[execution.id]
                                  ?.session_missing,
                              ...execution,
                              step_name: definition.name,
                              output_names: activeData?.output_names,
                              execution_id: execution.id,
                              instance_id: current.id,
                              owner_id: runtime.owner_id,
                            }}
                            projectId={projectId}
                            ownerId={ownerId || runtime.owner_id}
                            platform={platformStep(
                              execution,
                              activeData?.actors?.[execution.id]?.kind ||
                                definition.executor?.type,
                            )}
                          />
                          <div className="actions">
                            {execution.status === "queued" && (
                              <ActionButton
                                type="button"
                                disabled={
                                  busy ||
                                  retryPending ||
                                  runtime.paused ||
                                  cancellationRequested ||
                                  recovery?.status === "external_blocked"
                                }
                                title={
                                  recovery?.status === "external_blocked"
                                    ? displayText(
                                        recovery.reason ||
                                          "请先完成下方外部授权",
                                      )
                                    : undefined
                                }
                                onClick={() =>
                                  void act(
                                    "workflow.step.dispatch",
                                    {
                                      step: execution.step,
                                      execution_id: execution.id,
                                    },
                                    execution,
                                  )
                                }
                              >
                                执行步骤
                              </ActionButton>
                            )}
                            {(reconciling ||
                              ["failed", "cancelled"].includes(
                                execution.status,
                              )) && (
                              <ActionButton
                                type="button"
                                disabled={
                                  busy ||
                                  retryPending ||
                                  sourceRework?.pending ||
                                  cancellationRequested ||
                                  retryRefused
                                }
                                title={
                                  retryRefused
                                    ? displayText(
                                        recovery.reason ||
                                          "现在不能重试，原因见下方说明",
                                      )
                                    : undefined
                                }
                                onClick={() => {
                                  void act(
                                    "workflow.step.retry",
                                    {
                                      execution_id: execution.id,
                                      reason:
                                        "用户选择重试，接受重新执行可能造成的重复操作",
                                    },
                                    execution,
                                  );
                                }}
                              >
                                重试此步骤
                              </ActionButton>
                            )}
                            {reconciling &&
                              runtime.cancel_requested === true &&
                              !["completed", "cancelled"].includes(
                                runtime.status,
                              ) && (
                                <ActionButton
                                  type="button"
                                  disabled={busy || retryPending}
                                  onClick={() =>
                                    void act(
                                      "workflow.step.retry",
                                      {
                                        execution_id: execution.id,
                                        reason: "流程已取消，继续处理停止请求",
                                      },
                                      execution,
                                    )
                                  }
                                >
                                  重试停止
                                </ActionButton>
                              )}
                            {readyVersion &&
                              alreadySigned &&
                              completion?.human_can_accept === false &&
                              !cancellationRequested &&
                              activeData?.failedManager && (
                                <ManagerResume
                                  projectId={projectId}
                                  controllerId={activeData.failedManager.id}
                                  request={request}
                                  busy={busy}
                                  label="重试团队主管"
                                  onResume={(runtime) =>
                                    retryManager(
                                      activeData.failedManager,
                                      runtime,
                                    )
                                  }
                                />
                              )}
                            {readyVersion && !recovery && (
                              <ActionButton
                                type="button"
                                disabled={
                                  busy ||
                                  retryPending ||
                                  cancellationRequested ||
                                  !humanSatisfied
                                }
                                onClick={() =>
                                  void act(
                                    "workflow.step.accept",
                                    {
                                      step: execution.step,
                                      execution_id: execution.id,
                                      input_digest: execution.input_digest,
                                      outputs: execution.outputs,
                                      reason: "用户接纳此版本",
                                    },
                                    execution,
                                  )
                                }
                              >
                                接纳此版本
                              </ActionButton>
                            )}
                          </div>
                          {reconciling &&
                            !cancellationRequested &&
                            !retryPending && (
                              <p className="muted">
                                {sourceRework
                                  ? `如果远端分支 ${sourceRework.branch} 不存在，重试会发布原提交 ${sourceRework.revision}。`
                                  : "重试会沿用本轮输入，保留已有结果和工作区改动。部分外部操作可能重复。"}
                              </p>
                            )}
                          {reconciling &&
                            !past &&
                            runtime.paused &&
                            !cancellationRequested && (
                              <p role="status">
                                流程已暂停，核对也停下了。点击“恢复流程”后继续核对
                              </p>
                            )}
                          {reconciling &&
                            !past &&
                            !retryPending &&
                            (recovery?.human_required === true ||
                              cancellationRequested) && (
                              <>
                                {recovery?.reason && (
                                  <p role="status">
                                    {displayText(recovery.reason)}
                                  </p>
                                )}
                                <EffectRuling
                                  key={execution.id}
                                  busy={busy}
                                  cancelling={cancellationRequested}
                                  onRule={(ruling) =>
                                    act(
                                      "workflow.step.reconcile",
                                      {
                                        step: execution.step,
                                        execution_id: execution.id,
                                        reason: "人工核对中断前的操作结果",
                                        ...ruling,
                                      },
                                      execution,
                                    )
                                  }
                                />
                              </>
                            )}
                          {platformMaterial && !past && (
                            <div role="status">
                              <p>
                                <strong>等待补充平台材料</strong>
                                {recovery?.status === "exhausted"
                                  ? " · 自动转交次数已用完，请直接在下方输入说明或上传所需文件后继续执行。"
                                  : " · 调度 Agent 正在核对已封存材料；你也可以直接在下方输入说明或上传文件以补充材料。"}
                              </p>
                              {(execution.failure?.message ||
                                execution.reason ||
                                recovery?.reason) && (
                                <p className="workflow-reason-text">
                                  所需材料与说明：
                                  {displayText(
                                    execution.failure?.message ||
                                      execution.reason ||
                                      recovery?.reason,
                                  )}
                                </p>
                              )}
                            </div>
                          )}
                          {recovery?.status === "external_blocked" &&
                          recovery?.kind === "delegation_authorization" &&
                          recovery?.delegation &&
                          !past &&
                          !cancellationRequested ? (
                            <DelegationAuthorizationPanel
                              request={request}
                              projectId={projectId}
                              reason={recovery.reason}
                              details={recovery.delegation}
                              canRetry={["failed", "cancelled"].includes(
                                execution.status,
                              )}
                              disabled={busy}
                              onAuthorized={async () => {
                                await Promise.all([load(true), refresh()]);
                              }}
                              onRetry={() =>
                                act(
                                  "workflow.step.retry",
                                  {
                                    execution_id: execution.id,
                                    reason:
                                      "已完成研发委托授权，重试并派发步骤",
                                  },
                                  execution,
                                )
                              }
                            />
                          ) : (
                            recovery &&
                            !past &&
                            !platformMaterial &&
                            !reconciling && (
                              <p role="status">
                                {recovery.reason
                                  ? `${displayText(recovery.reason)} `
                                  : ""}
                                {recovery.status === "exhausted"
                                  ? retryRefused
                                    ? "自动重试已用完。同样的重试会再次被拒绝，请返工或先修正上游。"
                                    : "自动重试已用完，可手动重试。"
                                  : recovery.reason
                                    ? ""
                                    : "调度 Agent 将安排修复和重试。"}
                              </p>
                            )
                          )}
                          {execution.status === "waiting_input" &&
                          !cancellationRequested ? (
                            <WorkflowStepInput
                              key={`${projectId}:${record.id}:${execution.id}`}
                              request={request}
                              projectId={projectId}
                              item={{
                                instance_id: current.id,
                                revision: current.revision,
                                plan_revision_id:
                                  runtime.active_plan_revision_id,
                                control_version: runtime.control_version,
                                step_revision:
                                  activeData?.step_revisions?.[execution.id],
                                execution_id: execution.id,
                                step: execution.step,
                              }}
                              refresh={async () => {
                                await Promise.all([load(true), refresh()]);
                              }}
                            />
                          ) : null}
                          {showApproval && (
                            <>
                              {unmet ? (
                                <p role="status">
                                  {recovery?.status === "exhausted"
                                    ? "自动返工额度已用完。可点击「从此步骤返工」人工触发或要求团队主管返工，也可填写理由签署当前版本的人工例外（原评审报告会保留）。"
                                    : "校验未通过，完成条件尚未满足。可以返工，或填写理由后手动批准，原校验报告会保留。"}
                                </p>
                              ) : null}
                              {!unmet &&
                                definition.confirmation !== "human" && (
                                  <p className="muted">
                                    此步骤由团队主管自动接纳，无需人工确认；也可在此手动接纳当前结果。
                                  </p>
                                )}
                            </>
                          )}
                          {readyVersion &&
                            alreadySigned &&
                            completion?.human_can_accept === false &&
                            !cancellationRequested && (
                              <p role="status">
                                {activeData?.failedManager
                                  ? "团队主管已停下。恢复团队主管后继续，已有确认仍然有效。"
                                  : "已提交确认，等待团队主管接纳。"}
                              </p>
                            )}
                          {confirmation ? (
                            <p role="status">
                              {displayText(
                                confirmation.override_completion
                                  ? confirmation.approval_basis
                                    ? "评审未通过，用户已例外批准"
                                    : "已手动批准，原完成条件未满足"
                                  : decisionAuthor(confirmation)?.delegate
                                    ? "主管受托决定"
                                    : "已人工确认",
                              )}
                              {displayText(
                                confirmation.reason
                                  ? `：${confirmation.reason}`
                                  : "",
                              )}
                            </p>
                          ) : null}
                          {children.map((child: Row) => (
                            <div className="workflow-child" key={child.id}>
                              <ActionButton
                                type="button"
                                className="workflow-child-toggle"
                                aria-expanded={!!open[child.id]}
                                aria-label={displayText(
                                  `子流程 · ${child.name} · ${stateLabels[child.data.status] || child.data.status} · ${open[child.id] ? "折叠" : "展开"}`,
                                )}
                                onClick={() => toggle(child.id)}
                              >
                                <ChevronRight aria-hidden="true" />
                                <strong>
                                  子流程 · {displayText(child.name)}
                                </strong>
                                <span
                                  className={`workflow-badge workflow-status-${child.data.status}`}
                                >
                                  {displayText(
                                    stateLabels[child.data.status] ||
                                      child.data.status,
                                  )}
                                </span>
                              </ActionButton>
                              {open[child.id] ? (
                                <div className="workflow-inline-subflow">
                                  <WorkflowInstanceView
                                    nested
                                    showRecoveryDetails={showRecoveryDetails}
                                    inlineReferences={inlineReferences}
                                    parentCancellationRequested={
                                      cancellationRequested
                                    }
                                    target={target}
                                    request={request}
                                    record={{
                                      ...child,
                                      _reading: record._reading,
                                    }}
                                    ownerId={ownerId}
                                    projectId={projectId}
                                    refresh={refresh}
                                    onDiscussion={onDiscussion}
                                    renderConfirmation={renderConfirmation}
                                  />
                                </div>
                              ) : null}
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </article>
                  );
                })}
              </div>
            ) : null}
          </section>
        );
      })}
      {stepOffset > 0 || activeData.next_step_offset != null ? (
        <div className="actions">
          <span>
            步骤 {stepOffset + 1}–
            {Math.min(stepOffset + stepPageSize, activeData.step_total)} /{" "}
            {activeData.step_total}
          </span>
          <ActionButton
            disabled={stepOffset === 0}
            onClick={() =>
              setStepOffset(Math.max(0, stepOffset - stepPageSize))
            }
          >
            上一页步骤
          </ActionButton>
          <ActionButton
            disabled={activeData.next_step_offset == null}
            onClick={() => setStepOffset(activeData.next_step_offset)}
          >
            下一页步骤
          </ActionButton>
        </div>
      ) : null}
      {childOffset > 0 || activeData.children_more ? (
        <div className="actions">
          {childOffset > 0 ? (
            <ActionButton
              onClick={() => setChildOffset(Math.max(0, childOffset - 100))}
            >
              上一页子流程
            </ActionButton>
          ) : null}
          {activeData.children_more ? (
            <ActionButton
              onClick={() => setChildOffset(activeData.next_child_offset)}
            >
              下一页子流程
            </ActionButton>
          ) : null}
        </div>
      ) : null}
      {error ? (
        <p role="alert" className="error">
          {displayText(error)}
        </p>
      ) : null}
    </section>
  );
}
