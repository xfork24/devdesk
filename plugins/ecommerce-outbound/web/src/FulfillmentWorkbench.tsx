import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  displayText,
  useDomain,
  type Row,
} from "@devdesk/web-sdk";
import { failureCodeLabel, MarkdownPreview } from "@devdesk/web-kit";
import { ShipmentScanForm } from "./ShipmentScanForm";
import {
  CONTRIBUTIONS,
  WORKFLOW_REFS,
  errorMessage,
  type EntityItem,
} from "./types";

function statusClass(status: string): string {
  if (status === "completed") return "eo-status-badge eo-status-ok";
  if (status === "failed" || status === "cancelled")
    return "eo-status-badge eo-status-fail";
  if (
    ["needs_reconciliation", "waiting_confirmation", "waiting_input"].includes(
      status,
    )
  )
    return "eo-status-badge eo-status-warn";
  return "eo-status-badge";
}

function OutputPreview({
  port,
  material,
  load,
}: {
  port: string;
  material?: Row;
  load: () => Promise<boolean>;
}) {
  const [expanded, setExpanded] = useState(false);
  const [loading, setLoading] = useState(false);
  const panel = useId();

  async function toggle() {
    if (expanded || material) {
      setExpanded(!expanded);
      return;
    }
    setLoading(true);
    try {
      setExpanded(await load());
    } finally {
      setLoading(false);
    }
  }

  return (
    <>
      <ActionButton
        type="button"
        aria-controls={panel}
        aria-expanded={expanded}
        disabled={loading}
        onClick={() => void toggle()}
      >
        {expanded ? "收起产物" : "查看产物"} {port}
      </ActionButton>
      <div id={panel} hidden={!expanded}>
        {expanded &&
          material &&
          (typeof material.data?.value === "string" ? (
            <MarkdownPreview text={material.data.value} />
          ) : (
            <pre className="eo-json">
              {material.value_chunk ??
                JSON.stringify(material.data?.value, null, 2)}
            </pre>
          ))}
      </div>
    </>
  );
}

export function FulfillmentDetail({
  entityId,
  executionId,
  refreshVersion,
}: {
  entityId: string;
  executionId: string;
  refreshVersion: number;
}) {
  const { epoch, navigate, project, request, route } = useDomain();
  const readVersion = useRef(0);
  const [entity, setEntity] = useState<EntityItem>();
  const [workflow, setWorkflow] = useState<Row>();
  const [driver, setDriver] = useState<Row>();
  const [stepReadiness, setStepReadiness] = useState<Record<string, Row>>({});
  const [materials, setMaterials] = useState<Record<string, Row>>({});
  const [orderCheck, setOrderCheck] = useState<{ id: string; value: Row }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [confirmReason, setConfirmReason] = useState("人工核对通过");
  const [inputText, setInputText] = useState("");
  const [allocationRetry, setAllocationRetry] = useState(0);
  const [allocationTransfer, setAllocationTransfer] = useState<{
    inspectionId: string;
    allocationId: string;
    error?: string;
  }>();
  const [humanReview, setHumanReview] = useState<{
    workflow: Row;
    step: Row;
    evidence: string;
    outputs: string;
    confirmNotApplied: boolean;
  }>();

  const steps: Row[] = workflow?.runtime?.steps || [];
  const isOrderPlacement =
    workflow?.runtime?.workflow_ref === WORKFLOW_REFS.orderPlacement;
  const isLogistics =
    workflow?.record?.id === executionId &&
    typeof workflow.runtime?.workflow_ref === "string" &&
    workflow.runtime.workflow_ref.startsWith(
      "ecommerce-outbound.workflow-logistics-delivery:",
    );
  const dispatchId: string | undefined = isLogistics
    ? steps.find(
        (step) => step.step === "dispatch" && step.status === "completed",
      )?.outputs?.dispatch_record
    : undefined;
  const validation = isOrderPlacement
    ? steps.find((step) => step.step === "validate")
    : undefined;
  const orderCheckId: string | undefined = validation?.outputs?.order_check;
  const legacyInspection =
    workflow?.record?.id === executionId &&
    workflow.runtime?.workflow_ref ===
      "ecommerce-outbound.workflow-warehouse-operations:1"
      ? steps.find(
          (step) =>
            step.step === "inspect" &&
            step.status === "waiting_input" &&
            step.failure?.code === "platform_material_needed",
        )
      : undefined;
  const inspectionId: string | undefined = legacyInspection?.id;
  const originalAllocation = legacyInspection
    ? steps.find(
        (step) => step.step === "allocate" && step.status === "completed",
      )?.outputs?.allocation_plan
    : undefined;
  const allocationId =
    typeof originalAllocation === "string" ? originalAllocation : undefined;
  const activeAllocationTransfer =
    allocationTransfer?.inspectionId === inspectionId &&
    allocationTransfer?.allocationId === allocationId
      ? allocationTransfer
      : undefined;
  const allocationSent = Boolean(
    activeAllocationTransfer && !activeAllocationTransfer.error,
  );
  const workflowRevision = workflow?.record?.revision;
  const inspectionRevision = inspectionId
    ? workflow?.step_revisions?.[inspectionId]
    : undefined;
  const planRevisionId = workflow?.runtime?.active_plan_revision_id;
  const controlVersion = workflow?.runtime?.control_version;
  const workflowStatus: string = workflow?.runtime?.status || "";
  const canReconcile =
    workflowStatus && !["completed", "cancelled"].includes(workflowStatus);
  const workflowPaused = workflow?.runtime?.paused;
  const cancelling = canReconcile && workflow?.runtime?.cancel_requested;
  const canControl = canReconcile && !cancelling;

  const fetchOutput = useCallback(
    async (id: string) => {
      const result = await request("workflow.outputs.read", {
        project_id: project.id,
        id: executionId,
        ids: [id],
        max_bytes: 65536,
      });
      return result.outputs?.[0];
    },
    [executionId, project.id, request],
  );

  useEffect(() => {
    if (!orderCheckId || !executionId || !project.id) return;
    let current = true;
    void fetchOutput(orderCheckId)
      .then((result) => {
        if (current && result?.data?.value) {
          setOrderCheck({ id: orderCheckId, value: result.data.value });
        }
      })
      .catch(() => {
        // The step's explicit output action can retry this read and show the error.
      });
    return () => {
      current = false;
    };
  }, [executionId, fetchOutput, orderCheckId, project.id]);

  const loadDetail = useCallback(
    async (clearError = false) => {
      if (!project.id) return;
      const version = ++readVersion.current;
      if (clearError) setError("");
      const readEntity = (id: string) =>
        request(
          "query.domain.entity",
          { epoch, project_id: project.id, entity_id: id },
          { fresh: true },
        );
      try {
        const [loadedWorkflow, driverSummary, selectedEntity] =
          await Promise.all([
            request(
              "query.domain.workflow",
              { epoch, project_id: project.id, execution_id: executionId },
              { fresh: true },
            ),
            request(
              "query.workflow_driver_summary",
              { project_id: project.id, id: executionId },
              { fresh: true },
            ),
            entityId ? readEntity(entityId).catch(() => undefined) : undefined,
          ]);
        if (readVersion.current !== version) return;
        const blocked = (loadedWorkflow.runtime?.steps || [])
          .filter((step: Row) =>
            [
              "failed",
              "needs_reconciliation",
              "waiting_input",
              "awaiting_acceptance",
            ].includes(step.status),
          )
          .map((step: Row) => ({
            instance_id: executionId,
            execution_id: step.id,
            step_revision: loadedWorkflow.step_revisions?.[step.id],
          }))
          .filter((step: Row) => typeof step.step_revision === "number");
        const readiness = blocked.length
          ? await request(
              "query.workflow_driver",
              {
                project_id: project.id,
                id: executionId,
                view: "actions",
                steps: blocked,
              },
              { fresh: true },
            ).catch(() => undefined)
          : undefined;
        if (readVersion.current !== version) return;
        setWorkflow(loadedWorkflow);
        setDriver(driverSummary.driver?.data);
        setStepReadiness(
          Object.fromEntries(
            (readiness?.waiting || []).map((item: Row) => [
              item.execution_id,
              item,
            ]),
          ),
        );
        const owner = loadedWorkflow.record?.data?.owner_id;
        const loadedEntity =
          typeof owner === "string" && owner !== entityId
            ? await readEntity(owner)
            : selectedEntity;
        if (readVersion.current === version)
          setEntity(loadedEntity as EntityItem | undefined);
      } catch (failure) {
        if (readVersion.current === version) setError(errorMessage(failure));
      }
    },
    [entityId, epoch, executionId, project.id, request],
  );

  useEffect(() => {
    if (
      !project.id ||
      !inspectionId ||
      !allocationId ||
      allocationSent ||
      workflowPaused ||
      !canControl ||
      workflowRevision === undefined ||
      inspectionRevision === undefined ||
      !planRevisionId ||
      controlVersion === undefined
    )
      return;

    let current = true;
    void (async () => {
      const output = await fetchOutput(allocationId);
      if (!current) return;
      if (
        output?.id !== allocationId ||
        typeof output.input_ref !== "string" ||
        !output.input_ref
      ) {
        throw new Error("原分配计划缺少平台转交凭据");
      }
      await request("workflow.step.input", {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: executionId,
        expected_revision: workflowRevision,
        payload: {
          step: "inspect",
          execution_id: inspectionId,
          expected_step_revision: inspectionRevision,
          plan_revision_id: planRevisionId,
          control_version: controlVersion,
          input: output.input_ref,
        },
      });
      if (current) {
        setAllocationTransfer({ inspectionId, allocationId });
        await loadDetail();
      }
    })().catch(async (failure) => {
      if (!current) return;
      await loadDetail();
      if (current)
        setAllocationTransfer({
          inspectionId,
          allocationId,
          error: errorMessage(failure),
        });
    });
    return () => {
      current = false;
    };
  }, [
    allocationId,
    allocationRetry,
    allocationSent,
    canControl,
    controlVersion,
    executionId,
    fetchOutput,
    inspectionId,
    inspectionRevision,
    loadDetail,
    planRevisionId,
    project.id,
    request,
    workflowPaused,
    workflowRevision,
  ]);

  useEffect(() => {
    void loadDetail();
  }, [loadDetail, refreshVersion]);

  async function confirmStep(step: Row, approve: boolean) {
    if (!project.id || !workflow?.record) return;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const stepRevision = workflow.step_revisions?.[step.id];
      await request("workflow.step.confirm", {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: workflow.record.id,
        expected_revision: workflow.record.revision,
        payload: {
          step: step.step,
          execution_id: step.id,
          input_digest: step.input_digest,
          outputs: step.outputs,
          accept_result: approve && driver?.mode !== "agent",
          plan_revision_id: workflow.runtime?.active_plan_revision_id,
          control_version: workflow.runtime?.control_version,
          ...(stepRevision !== undefined
            ? { expected_step_revision: stepRevision }
            : {}),
          reason:
            confirmReason.trim() || (approve ? "人工确认通过" : "人工拒绝"),
        },
      });
      setMessage(
        approve ? `已确认步骤 ${step.step}` : `已拒绝步骤 ${step.step}`,
      );
      await loadDetail();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function submitSupplement(step: Row, value = inputText) {
    if (!project.id || !workflow?.record) return;
    const text = value.trim();
    if (!text) {
      setError("请输入要补充的内容");
      return;
    }
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const stepRevision = workflow.step_revisions?.[step.id];
      await request("workflow.step.input", {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: workflow.record.id,
        expected_revision: workflow.record.revision,
        payload: {
          step: step.step,
          execution_id: step.id,
          input: text,
          plan_revision_id: workflow.runtime?.active_plan_revision_id,
          control_version: workflow.runtime?.control_version,
          ...(stepRevision !== undefined
            ? { expected_step_revision: stepRevision }
            : {}),
        },
      });
      setInputText("");
      setMessage(`已提交步骤 ${step.step} 的人工补充`);
      await loadDetail();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function cancelWorkflow() {
    if (!project.id || !workflow?.record) return;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      await request("workflow.cancel", {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: workflow.record.id,
        expected_revision: workflow.record.revision,
        payload: {
          reason: "人工取消履约流程",
          plan_revision_id: workflow.runtime?.active_plan_revision_id,
          control_version: workflow.runtime?.control_version,
        },
      });
      setMessage("已请求取消流程");
      await loadDetail();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function runRecovery(
    method: string,
    current: Row,
    payload: Row,
    success: string,
    step?: Row,
  ) {
    if (!project.id || !current.record) return false;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const result = await request(method, {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: current.record.id,
        expected_revision: current.record.revision,
        payload: {
          ...payload,
          plan_revision_id: current.runtime?.active_plan_revision_id,
          control_version: current.runtime?.control_version,
          ...(step && {
            step: step.step,
            execution_id: step.id,
            expected_step_revision: current.step_revisions?.[step.id],
          }),
        },
      });
      if (
        method === "workflow.step.retry" &&
        result?.dispatch_required &&
        result.execution?.id
      ) {
        try {
          await request("workflow.step.dispatch", {
            project_id: project.id,
            command_id: crypto.randomUUID(),
            target: result.id || current.record.id,
            expected_revision: result.revision ?? current.record.revision,
            payload: {
              step: result.execution.step,
              execution_id: result.execution.id,
              expected_step_revision: result.step_revision ?? 1,
              plan_revision_id:
                result.plan_revision_id ??
                current.runtime?.active_plan_revision_id,
              control_version:
                result.control_version ?? current.runtime?.control_version,
              reason: "人工重试并派发履约步骤",
            },
          });
        } catch (failure) {
          setMessage("重试已排队，暂未派发");
          setError(errorMessage(failure));
          await loadDetail(false);
          return true;
        }
      }
      setMessage(success);
      await loadDetail();
      return true;
    } catch (failure) {
      setError(errorMessage(failure));
      await loadDetail(false);
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function submitHumanReview(draft: NonNullable<typeof humanReview>) {
    const evidence = draft.evidence.trim();
    if (!evidence) {
      setError("请填写实际审核依据");
      return;
    }
    if (draft.confirmNotApplied) {
      if (
        await runRecovery(
          "workflow.step.reconcile",
          draft.workflow,
          { resolution: "not_applied", evidence },
          "已提交人工核对，请等待核对结果",
          draft.step,
        )
      )
        setHumanReview(undefined);
      return;
    }
    let outputs: unknown;
    try {
      outputs = JSON.parse(draft.outputs);
      if (!outputs || typeof outputs !== "object" || Array.isArray(outputs))
        throw new Error("需要 JSON 对象");
    } catch {
      setError("审核产物需要填写为有效的 JSON 对象");
      return;
    }
    if (
      await runRecovery(
        "workflow.step.human_review",
        draft.workflow,
        {
          input_digest: draft.step.input_digest,
          evidence,
          outputs,
        },
        "人工审核已提交，请核对产物并确认",
        draft.step,
      )
    )
      setHumanReview(undefined);
  }

  async function readOutput(id: string) {
    if (!project.id || !executionId) return false;
    setError("");
    try {
      const output = await fetchOutput(id);
      if (!output) throw new Error("未找到此产物");
      setMaterials((current) => ({ ...current, [id]: output }));
      return true;
    } catch (failure) {
      setError(errorMessage(failure));
      return false;
    }
  }

  const needsAttention = steps.some(
    (step) =>
      ["needs_reconciliation", "failed"].includes(step.status) ||
      (step.status === "waiting_input" &&
        step.failure?.code === "platform_material_needed" &&
        (step !== legacyInspection ||
          !allocationId ||
          allocationSent ||
          Boolean(activeAllocationTransfer?.error))),
  );
  const currentCheck = orderCheckId
    ? (materials[orderCheckId]?.data?.value ??
      (orderCheck?.id === orderCheckId ? orderCheck.value : undefined))
    : undefined;
  const orderIssues: Row[] = Array.isArray(currentCheck?.issues)
    ? currentCheck.issues
    : [];
  const stockIssues = orderIssues.filter((issue) =>
    ["unknown_sku", "insufficient_stock"].includes(issue.code),
  );
  const stockBlocked = stockIssues.length > 0;
  const review = isOrderPlacement
    ? steps.find((step) => step.step === "review")
    : undefined;
  const acceptance = isOrderPlacement
    ? steps.find((step) => step.step === "accept")
    : undefined;
  const evidenceRejected =
    acceptance?.failure?.code === "domain_evidence_rejected";
  const safeToRecheck =
    canControl &&
    validation?.status === "completed" &&
    review &&
    !["running", "needs_reconciliation"].includes(review.status) &&
    review.failure?.effect !== "unknown" &&
    (acceptance?.status === "queued" ||
      (acceptance?.status === "failed" &&
        acceptance.failure?.effect === "not_applied"));

  return (
    <div className="eo-step-list">
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {message && <p role="status">{message}</p>}

      {!workflow && !error && <p role="status">正在加载流程详情…</p>}
      {entity && (
        <details className="eo-card eo-disclosure">
          <summary>
            <h2>工作流对象</h2>
            <span className="eo-meta">
              {displayText(
                entity.data.shipment_no ||
                  entity.data.sales_order_no ||
                  entity.data.order_number ||
                  entity.id,
              )}
              {" · "}
              {displayText(entity.type_ref)}
            </span>
          </summary>
          <pre className="eo-json">{JSON.stringify(entity.data, null, 2)}</pre>
        </details>
      )}

      {workflow && (
        <section className="eo-card" aria-label="履约流程步骤">
          <div className="eo-card-header">
            <h2>流程实例 · {displayText(workflow.record?.id)}</h2>
            <div className="eo-actions">
              <span className={statusClass(workflowStatus)}>
                {displayText(workflowStatus)}
              </span>
              <ActionButton
                type="button"
                disabled={busy}
                onClick={() => void loadDetail()}
              >
                刷新状态
              </ActionButton>
              {canControl &&
                workflow.plan?.orchestrator_role_ref &&
                (needsAttention || driver?.mode === "agent") && (
                  <ActionButton
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      const mode = driver?.mode === "agent" ? "rust" : "agent";
                      void runRecovery(
                        "workflow.driver.select",
                        workflow,
                        { mode, expected_driver_epoch: driver?.epoch ?? 0 },
                        mode === "agent"
                          ? "已交给出库流程经理检查"
                          : "已交回自动调度",
                      );
                    }}
                  >
                    {driver?.mode === "agent"
                      ? "交回自动调度"
                      : "交给出库流程经理检查"}
                  </ActionButton>
                )}
              {canControl && (
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() => void cancelWorkflow()}
                >
                  取消流程
                </ActionButton>
              )}
            </div>
          </div>

          {cancelling && (
            <p role="status">
              正在取消流程。待核对的步骤需先确认原执行结果，取消完成后可回队列重新发起。
            </p>
          )}
          {workflowStatus === "cancelled" && (
            <p role="status">流程已取消。可在左侧订单下重新发起。</p>
          )}
          {orderIssues.length > 0 && (
            <div
              className="eo-step-card"
              role="region"
              aria-label="订单校验结果"
            >
              <strong>订单校验发现问题</strong>
              <ul>
                {orderIssues.map((issue, index) => (
                  <li key={`${issue.code}:${issue.field}:${index}`}>
                    {issue.message}
                  </li>
                ))}
              </ul>
              {stockBlocked && canControl && (
                <>
                  <p>
                    请在履约设置中补齐商品资料和实际库存，再重新校验。已有审核结论将保留在历史中，新的校验结果需要重新审核。
                  </p>
                  <div className="eo-actions">
                    <ActionButton
                      type="button"
                      onClick={() => {
                        const field = stockIssues[0].field;
                        navigate({
                          view: CONTRIBUTIONS.settings,
                          params: {
                            entity_id: entity?.id || entityId,
                            execution_id: executionId,
                            ...(route.params.order_id
                              ? { order_id: route.params.order_id }
                              : {}),
                            ...(route.params.order_search
                              ? { order_search: route.params.order_search }
                              : {}),
                            ...(stockIssues.length === 1 &&
                            typeof field === "string" &&
                            field.startsWith("items.")
                              ? { sku: field.slice("items.".length) }
                              : {}),
                          },
                        });
                      }}
                    >
                      去维护库存
                    </ActionButton>
                    {safeToRecheck && (
                      <ActionButton
                        type="button"
                        disabled={busy}
                        onClick={() =>
                          void runRecovery(
                            "workflow.step.rework",
                            workflow,
                            {
                              reason: "库存资料已修正，重新校验订单并重新审核",
                            },
                            "已请求重新校验订单",
                            validation,
                          )
                        }
                      >
                        重新校验订单
                      </ActionButton>
                    )}
                  </div>
                </>
              )}
            </div>
          )}
          {evidenceRejected &&
            !stockBlocked &&
            currentCheck &&
            safeToRecheck &&
            review?.status === "completed" && (
              <div className="eo-actions">
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    void runRecovery(
                      "workflow.step.rework",
                      workflow,
                      { reason: "接单证据未通过，重新审核订单" },
                      "已请求重新审核订单",
                      review,
                    )
                  }
                >
                  重新审核订单
                </ActionButton>
              </div>
            )}
          <div className="eo-step-list">
            {steps.map((step) => {
              const definition = workflow.plan?.steps?.find(
                (item: Row) => item.key === step.step,
              );
              const reconciliation = workflow.step_reconciliations?.[step.id];
              const reconciling = [
                "prepared",
                "inspecting",
                "retry_ready",
              ].includes(reconciliation?.status);
              const needsReconciliation =
                step.status === "needs_reconciliation";
              const stockBlocksReview = stockBlocked && step.step === "review";
              const transfersAllocation = legacyInspection === step;
              const materialRequested =
                step.failure?.code === "platform_material_needed";
              const readiness = stepReadiness[step.id];
              const recovery = readiness?.recovery;
              const managerRecovering =
                ["failed", "needs_reconciliation", "waiting_input"].includes(
                  step.status,
                ) &&
                readiness?.human_input_requested !== true &&
                readiness?.manager_assigned === true &&
                ["needs_manager", "in_flight", "blocked"].includes(
                  recovery?.status,
                );
              const scanStep = isLogistics && step.step === "scan";
              const scanWaiting =
                canControl &&
                step.status === "waiting_input" &&
                !materialRequested;
              const canReview =
                canControl &&
                !managerRecovering &&
                !stockBlocksReview &&
                definition?.executor?.type === "agent" &&
                definition.confirmation === "human" &&
                ["needs_reconciliation", "failed"].includes(step.status) &&
                !step.session_id &&
                !step.turn_id &&
                (step.failure?.code === "authentication_required" ||
                  (step.status === "failed" &&
                    step.failure?.effect === "not_applied"));
              const canConfirmNotApplied =
                needsReconciliation &&
                reconciliation?.status === "unresolved" &&
                step.session_id &&
                step.turn_id;
              const canRetry =
                canControl &&
                !stockBlocksReview &&
                !(step.step === "accept" && evidenceRejected) &&
                (needsReconciliation ||
                  (["failed", "cancelled"].includes(step.status) &&
                    (readiness?.actions?.retry?.allowed === true ||
                      step.failure?.effect === "not_applied")));
              const completion = workflow.completion_status?.[step.id];
              const needsHumanConfirmation =
                canControl &&
                step.status === "waiting_confirmation" &&
                completion?.human_satisfied !== true;
              const canAccept =
                canControl &&
                !stockBlocksReview &&
                ((step.status === "awaiting_acceptance" &&
                  readiness?.actions?.accept?.allowed === true) ||
                  (step.status === "waiting_confirmation" &&
                    completion?.satisfied === true &&
                    completion?.human_satisfied === true));
              const canConfirm =
                canAccept || (needsHumanConfirmation && !stockBlocksReview);
              const canInspectCancellation = cancelling && needsReconciliation;
              const draft =
                humanReview?.workflow.record.id === workflow.record.id &&
                humanReview?.step.id === step.id
                  ? humanReview
                  : undefined;
              const showHumanReview =
                canReconcile &&
                !reconciling &&
                !draft &&
                (canReview || canConfirmNotApplied);
              return (
                <article className="eo-step-card" key={step.id || step.step}>
                  <div className="eo-row-top">
                    <strong>{displayText(step.step)}</strong>
                    <span className={statusClass(step.status)}>
                      {scanStep && scanWaiting
                        ? "等待物流扫描记录"
                        : displayText(step.status)}
                    </span>
                  </div>
                  {step.failure?.message &&
                    !(transfersAllocation && allocationId) && (
                      <p
                        className="error"
                        role="alert"
                        title={displayText(step.failure.code)}
                      >
                        {displayText(failureCodeLabel(step.failure.code))}：
                        {displayText(step.failure.message)}
                      </p>
                    )}
                  {step.status === "needs_reconciliation" && step.turn_id && (
                    <p>
                      待核对的是原执行轮次 {displayText(step.turn_id)}
                      。系统会检查输入是否发出、有无结果回执，以及原轮次有没有调用工具或写入外部数据。
                    </p>
                  )}
                  {canControl &&
                    !stockBlocksReview &&
                    step.failure?.code === "authentication_required" && (
                      <p>
                        可在「设置」完成 Codex 登录后重试
                        {canReview ? "，或提交人工审核结论。" : "。"}
                      </p>
                    )}
                  {reconciling && <p role="status">正在核对原执行结果</p>}
                  {managerRecovering && !reconciling && (
                    <p role="status">
                      {recovery?.reason ||
                        "出库流程经理正在核对原执行和可用材料。"}
                    </p>
                  )}
                  {reconciliation?.error?.message && (
                    <p role="status">
                      {displayText(reconciliation.error.message)}
                    </p>
                  )}
                  <ActionForm
                    className="eo-form"
                    onSubmit={(event) => {
                      event.preventDefault();
                      if (!canConfirm || busy || reconciling) return;
                      if (needsHumanConfirmation) {
                        void confirmStep(step, true);
                      } else {
                        void runRecovery(
                          "workflow.step.accept",
                          workflow,
                          {
                            input_digest: step.input_digest,
                            outputs: step.outputs,
                            reason: "用户核对并确认此步骤成功",
                          },
                          "已确认此步骤成功",
                          step,
                        );
                      }
                    }}
                  >
                    {needsHumanConfirmation && (
                      <label className="eo-field eo-field-wide">
                        确认说明
                        <ActionInput
                          value={confirmReason}
                          onChange={(event) =>
                            setConfirmReason(event.target.value)
                          }
                        />
                      </label>
                    )}
                    <div className="eo-actions">
                      <ActionButton
                        type="button"
                        disabled={busy || reconciling || !canRetry}
                        onClick={() =>
                          void runRecovery(
                            "workflow.step.retry",
                            workflow,
                            { reason: "从履约工作台重试此步骤" },
                            needsReconciliation
                              ? "已请求核对原执行并重试此步骤"
                              : "已请求重试此步骤",
                            step,
                          )
                        }
                      >
                        重试此步骤
                      </ActionButton>
                      <ActionButton
                        type="submit"
                        disabled={busy || reconciling || !canConfirm}
                        title={
                          needsReconciliation
                            ? "原执行还没有可确认的结果"
                            : undefined
                        }
                      >
                        确认此步骤
                      </ActionButton>
                      {needsHumanConfirmation && (
                        <ActionButton
                          type="button"
                          disabled={busy}
                          onClick={() => void confirmStep(step, false)}
                        >
                          人工拒绝
                        </ActionButton>
                      )}
                      {canInspectCancellation && (
                        <ActionButton
                          type="button"
                          disabled={busy || reconciling}
                          onClick={() =>
                            void runRecovery(
                              "workflow.step.reconcile",
                              workflow,
                              { resolution: "inspect" },
                              "已请求核对原执行结果",
                              step,
                            )
                          }
                        >
                          核对执行结果
                        </ActionButton>
                      )}
                      {showHumanReview && (
                        <ActionButton
                          type="button"
                          disabled={busy}
                          onClick={() =>
                            setHumanReview({
                              workflow,
                              step,
                              evidence: "",
                              outputs: "",
                              confirmNotApplied: Boolean(canConfirmNotApplied),
                            })
                          }
                        >
                          {canConfirmNotApplied
                            ? cancelling
                              ? "人工核对取消结果"
                              : "人工核对未生效"
                            : "人工审核继续"}
                        </ActionButton>
                      )}
                    </div>
                  </ActionForm>
                  {canControl && needsReconciliation && (
                    <p className="eo-meta">
                      重试会先核对原执行。原结果可用时，可在这里确认此步骤成功。
                    </p>
                  )}
                  {draft &&
                    canReconcile &&
                    (draft.confirmNotApplied
                      ? canConfirmNotApplied
                      : canReview) &&
                    !reconciling && (
                      <ActionForm
                        className="eo-form"
                        onSubmit={(event) => {
                          event.preventDefault();
                          void submitHumanReview(draft);
                        }}
                      >
                        {draft.confirmNotApplied && (
                          <p className="eo-field-wide">
                            在外部系统确认原操作未生效后，填写核对依据。结果仍不明确时保留待核对状态。
                          </p>
                        )}
                        <label className="eo-field eo-field-wide">
                          审核依据
                          <textarea
                            required
                            value={draft.evidence}
                            onChange={(event) =>
                              setHumanReview({
                                ...draft,
                                evidence: event.target.value,
                              })
                            }
                          />
                        </label>
                        {!draft.confirmNotApplied && (
                          <>
                            <label className="eo-field eo-field-wide">
                              审核产物 JSON
                              <textarea
                                required
                                rows={5}
                                spellCheck={false}
                                value={draft.outputs}
                                onChange={(event) =>
                                  setHumanReview({
                                    ...draft,
                                    outputs: event.target.value,
                                  })
                                }
                              />
                            </label>
                            <p className="eo-field-wide">
                              所需产物端口：
                              {Object.entries(definition.outputs ?? {})
                                .filter(([, port]) => (port as Row).required)
                                .map(([name]) => name)
                                .join("、")}
                            </p>
                          </>
                        )}
                        <div className="eo-actions">
                          <ActionButton type="submit" disabled={busy}>
                            {draft.confirmNotApplied
                              ? "确认未生效"
                              : "提交人工审核"}
                          </ActionButton>
                          <ActionButton
                            type="button"
                            disabled={busy}
                            onClick={() => setHumanReview(undefined)}
                          >
                            取消人工审核
                          </ActionButton>
                        </div>
                      </ActionForm>
                    )}
                  {step.outputs && Object.keys(step.outputs).length > 0 && (
                    <div>
                      {Object.entries(
                        step.outputs as Record<string, unknown>,
                      ).map(([port, value]) => (
                        <div key={port}>
                          <div className="eo-meta">产物端口：{port}</div>
                          {typeof value === "string" ? (
                            <OutputPreview
                              key={value}
                              port={port}
                              material={materials[value]}
                              load={() => readOutput(value)}
                            />
                          ) : (
                            <pre className="eo-json">
                              {JSON.stringify(value, null, 2)}
                            </pre>
                          )}
                        </div>
                      ))}
                    </div>
                  )}

                  {canControl && transfersAllocation && !managerRecovering && (
                    <>
                      {allocationSent ? (
                        <p>
                          原库存分配计划已转交。如果质检仍在等待，请交给出库流程经理核对后续缺少的材料。
                        </p>
                      ) : allocationId ? (
                        workflowPaused ? (
                          <p>流程恢复后会自动转交已封存的库存分配计划。</p>
                        ) : activeAllocationTransfer?.error ? (
                          <div role="alert">
                            <p>
                              自动转交库存分配计划失败。
                              {activeAllocationTransfer.error}
                            </p>
                            <ActionButton
                              type="button"
                              onClick={() => {
                                setAllocationTransfer(undefined);
                                setAllocationRetry((attempt) => attempt + 1);
                              }}
                            >
                              重试转交库存分配计划
                            </ActionButton>
                          </div>
                        ) : (
                          <p role="status">
                            正在自动转交已封存的库存分配计划，质检将在收到后继续。
                          </p>
                        )
                      ) : (
                        <p>
                          当前流程缺少已封存的库存分配计划，请检查库存分配步骤的产物。
                        </p>
                      )}
                    </>
                  )}
                  {canControl && scanStep && !managerRecovering && (
                    <ShipmentScanForm
                      dispatchId={dispatchId}
                      readOutput={fetchOutput}
                      active={Boolean(scanWaiting)}
                      busy={busy}
                      reason={scanWaiting ? step.reason : undefined}
                      onSubmit={(input) => void submitSupplement(step, input)}
                    />
                  )}
                  {canControl &&
                    step.status === "waiting_input" &&
                    materialRequested &&
                    !transfersAllocation && (
                      <p>
                        当前步骤需要已有的平台原件，由出库流程经理核对并转交。
                      </p>
                    )}
                  {canControl &&
                    step.status === "waiting_input" &&
                    !materialRequested &&
                    !managerRecovering &&
                    !scanStep && (
                      <ActionForm
                        className="eo-form"
                        onSubmit={(event) => {
                          event.preventDefault();
                          void submitSupplement(step);
                        }}
                      >
                        {step.reason && (
                          <p className="eo-field-wide">
                            {displayText(step.reason)}
                          </p>
                        )}
                        <label className="eo-field eo-field-wide">
                          人工补充输入
                          <ActionInput
                            value={inputText}
                            onChange={(event) =>
                              setInputText(event.target.value)
                            }
                          />
                        </label>
                        <div className="eo-actions">
                          <ActionButton type="submit" disabled={busy}>
                            提交补充输入
                          </ActionButton>
                        </div>
                      </ActionForm>
                    )}
                </article>
              );
            })}
          </div>
        </section>
      )}
    </div>
  );
}
