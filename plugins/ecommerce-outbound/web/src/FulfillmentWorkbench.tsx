import { useCallback, useEffect, useState } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  displayText,
  useDomain,
  type Row,
} from "@devdesk/web-sdk";
import { MarkdownPreview } from "@devdesk/web-kit";
import { OutboundShell } from "./OutboundShell";
import {
  CONTRIBUTIONS,
  ENTITY_TYPES,
  errorMessage,
  type EntityItem,
} from "./types";

function statusClass(status: string): string {
  if (status === "completed") return "eo-status-badge eo-status-ok";
  if (status === "failed" || status === "cancelled")
    return "eo-status-badge eo-status-fail";
  if (status === "waiting_confirmation" || status === "waiting_input")
    return "eo-status-badge eo-status-warn";
  return "eo-status-badge";
}

export function FulfillmentWorkbenchPage() {
  const { epoch, events, navigate, project, request, route } = useDomain();
  const [entities, setEntities] = useState<EntityItem[]>([]);
  const [entity, setEntity] = useState<EntityItem>();
  const [workflow, setWorkflow] = useState<Row>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [confirmReason, setConfirmReason] = useState("人工核对通过");
  const [inputText, setInputText] = useState("");

  const entityId = route.params.entity_id || "";
  const executionId = route.params.execution_id || "";

  const loadList = useCallback(async () => {
    if (!project.id) return;
    try {
      const result = await request(
        "query.domain.entities",
        {
          epoch,
          project_id: project.id,
          types: [
            ENTITY_TYPES.order,
            ENTITY_TYPES.salesOrder,
            ENTITY_TYPES.shipment,
          ],
          limit: 100,
        },
        { fresh: true },
      );
      setEntities(Array.isArray(result?.records) ? result.records : []);
    } catch {
      // List load failure is surfaced via the primary view.
    }
  }, [epoch, project.id, request]);

  const loadDetail = useCallback(
    async (clearError = false) => {
      if (!project.id) return;
      if (clearError) setError("");
      try {
        if (entityId) {
          const loadedEntity = await request(
            "query.domain.entity",
            { epoch, project_id: project.id, entity_id: entityId },
            { fresh: true },
          );
          setEntity(loadedEntity as EntityItem);
        } else {
          setEntity(undefined);
        }
        if (executionId) {
          const loadedWorkflow = await request(
            "query.domain.workflow",
            { epoch, project_id: project.id, execution_id: executionId },
            { fresh: true },
          );
          setWorkflow(loadedWorkflow);
        } else {
          setWorkflow(undefined);
        }
      } catch (failure) {
        setError(errorMessage(failure));
      }
    },
    [entityId, epoch, executionId, project.id, request],
  );

  useEffect(() => {
    void loadList();
    void loadDetail();
  }, [loadDetail, loadList]);

  useEffect(() => {
    if (!project.id) return;
    const source = events(project.id);
    source.onmessage = () => {
      void loadDetail();
      void loadList();
    };
    return () => source.close();
  }, [events, loadDetail, loadList, project.id]);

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
          accept_result: approve,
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

  async function submitSupplement(step: Row) {
    if (!project.id || !workflow?.record) return;
    const text = inputText.trim();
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

  const steps: Row[] = workflow?.runtime?.steps || [];
  const workflowStatus: string = workflow?.runtime?.status || "";

  return (
    <OutboundShell
      active={CONTRIBUTIONS.fulfillment}
      title="履约工作台"
      subtitle="查看选中对象的流程步骤、封存产物、人工确认与补充输入。"
    >
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {message && <p role="status">{message}</p>}

      {!executionId && (
        <section className="eo-card" aria-label="选择履约流程">
          <h2>选择要查看的履约对象</h2>
          {entities.filter((e) => e.workflow?.active || e.workflow?.last)
            .length === 0 ? (
            <p className="eo-empty">
              当前店铺尚无已发起的履约流程，请先在「订单与出库队列」发起。
            </p>
          ) : (
            <ul className="eo-list">
              {entities
                .filter((e) => e.workflow?.active || e.workflow?.last)
                .map((item) => {
                  const ref = item.workflow?.last;
                  return (
                    <li className="eo-row" key={item.id}>
                      <div className="eo-row-top">
                        <strong>
                          {displayText(
                            item.data.order_number ||
                              item.data.sales_order_no ||
                              item.data.shipment_no ||
                              item.id,
                          )}
                        </strong>
                        <span className={statusClass(ref?.status || "")}>
                          {displayText(ref?.status)}
                        </span>
                      </div>
                      <div className="eo-actions">
                        <ActionButton
                          type="button"
                          onClick={() =>
                            route.replace({
                              entity_id: item.id,
                              execution_id: ref?.id || null,
                            })
                          }
                        >
                          打开流程
                        </ActionButton>
                      </div>
                    </li>
                  );
                })}
            </ul>
          )}
        </section>
      )}

      {entity && (
        <section className="eo-card" aria-label="归属对象摘要">
          <div className="eo-card-header">
            <h2>
              对象：{displayText(entity.type_ref)} ·{" "}
              {displayText(
                entity.data.order_number ||
                  entity.data.sales_order_no ||
                  entity.data.shipment_no ||
                  entity.id,
              )}
            </h2>
            <ActionButton
              type="button"
              onClick={() => navigate({ view: CONTRIBUTIONS.orders })}
            >
              返回队列
            </ActionButton>
          </div>
          <pre className="eo-json">{JSON.stringify(entity.data, null, 2)}</pre>
        </section>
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
              {workflowStatus &&
                !["completed", "cancelled", "failed"].includes(
                  workflowStatus,
                ) && (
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

          <div className="eo-step-list">
            {steps.map((step) => (
              <article className="eo-step-card" key={step.id || step.step}>
                <div className="eo-row-top">
                  <strong>{displayText(step.step)}</strong>
                  <span className={statusClass(step.status)}>
                    {displayText(step.status)}
                  </span>
                </div>
                {step.failure?.message && (
                  <p className="error" role="alert">
                    {displayText(step.failure.code)}：
                    {displayText(step.failure.message)}
                  </p>
                )}
                {step.outputs && Object.keys(step.outputs).length > 0 && (
                  <div>
                    {Object.entries(
                      step.outputs as Record<string, unknown>,
                    ).map(([port, value]) => (
                      <div key={port}>
                        <div className="eo-meta">产物端口：{port}</div>
                        {typeof value === "string" ? (
                          <MarkdownPreview text={value} />
                        ) : (
                          <pre className="eo-json">
                            {JSON.stringify(value, null, 2)}
                          </pre>
                        )}
                      </div>
                    ))}
                  </div>
                )}

                {step.status === "waiting_confirmation" && (
                  <ActionForm
                    className="eo-form"
                    onSubmit={(event) => {
                      event.preventDefault();
                      void confirmStep(step, true);
                    }}
                  >
                    <label className="eo-field eo-field-wide">
                      确认说明
                      <ActionInput
                        value={confirmReason}
                        onChange={(event) =>
                          setConfirmReason(event.target.value)
                        }
                      />
                    </label>
                    <div className="eo-actions">
                      <ActionButton type="submit" disabled={busy}>
                        人工确认通过
                      </ActionButton>
                      <ActionButton
                        type="button"
                        disabled={busy}
                        onClick={() => void confirmStep(step, false)}
                      >
                        人工拒绝
                      </ActionButton>
                    </div>
                  </ActionForm>
                )}

                {step.status === "waiting_input" && (
                  <ActionForm
                    className="eo-form"
                    onSubmit={(event) => {
                      event.preventDefault();
                      void submitSupplement(step);
                    }}
                  >
                    <label className="eo-field eo-field-wide">
                      人工补充输入
                      <ActionInput
                        placeholder="输入补充的地址、短拣或扫描事件信息"
                        value={inputText}
                        onChange={(event) => setInputText(event.target.value)}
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
            ))}
          </div>
        </section>
      )}
    </OutboundShell>
  );
}
