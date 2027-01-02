import {
  type Request,
  Row,
  displayText,
  ActionButton,
  runtimeDisplayKey,
} from "@devdesk/web-sdk";

import {
  managerAgentRetired,
  managerAnswers,
  managerLabel,
  managerResumable,
  takesStepInput,
} from "./manager-state";
import { ManagerInteraction, type WaitingStep } from "./ManagerInteraction";
import { ManagerDisclosure } from "./ManagerDisclosure";
import { ManagerDecisionHistory } from "./ManagerDecisionHistory";
import { RuntimeApproval } from "./RuntimeApproval";
import {
  InteractionQuestions,
  ManagerResume,
  type ResumeRuntime,
  WorkflowStepInput,
  WorkflowReasonText,
  useRuntimeRefresh,
} from "@devdesk/web-kit";
import {
  DiscussionLink,
  executionUrl,
  navigateReading,
  ReadingLink,
} from "@devdesk/web-kit";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";

import { MarkdownPreview, RevisionSelect } from "@devdesk/web-kit";
import { loadCatalog } from "@devdesk/web-kit";

type Props = {
  request: Request;
  instance: Row;
  projectId: string;
  refresh: () => Promise<void>;
  workspaceOnly?: boolean;
  shared?: WorkflowCollaboration;
  onRead?: (next: WorkflowCollaboration) => void;
  nested?: boolean;
  embedded?: boolean;
  /** With `embedded`: what was settled before the decisions and replies, shown ahead of them. */
  children?: ReactNode;
};

export type WorkflowCollaboration = {
  data: Row;
  reload: (fresh?: boolean) => Promise<void>;
};

type ManagerMessage = {
  id: string;
  session_id: string;
  turn_id: string;
  content_excerpt: string;
  truncated: boolean;
};

export function WorkflowController({
  request,
  instance,
  projectId,
  refresh,
  workspaceOnly = false,
  shared,
  onRead,
  nested = false,
  embedded = false,
  children,
}: Props) {
  const [localData, setData] = useState<Row>();
  const candidate = shared?.data || localData;
  const data =
    candidate?._projectId === projectId &&
    candidate?._rootId === (instance.data.root_instance_id || instance.id)
      ? candidate
      : undefined;
  const [catalog, setCatalog] = useState<Row[]>([]);
  const [catalogError, setCatalogError] = useState("");
  const [managerAgent, setManagerAgent] = useState("");
  const [managerPermission, setManagerPermission] = useState("");
  const [input, setInput] = useState("");
  const drafts = useRef(new Map<string, { record?: Row; owner: Row }>());
  const attempts = useRef(
    new Map<string, { fingerprint: string; id: string }>(),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [readError, setReadError] = useState("");
  const epoch = useRef(0);
  const displayKey = useRef("");
  const currentRead = useRef<AbortController | undefined>(undefined);
  const invalidate = useCallback(() => {
    epoch.current += 1;
    currentRead.current?.abort();
  }, []);
  const rootId = instance.data.root_instance_id || instance.id;
  const waiting = ((data?.driverWaiting || []) as Row[]).filter(
    (item) =>
      item.instance_id === instance.id ||
      item.ancestor_instance_ids?.includes(instance.id),
  );
  const [decisionPages, setDecisionPages] = useState<number[]>([]);
  const decisionBefore = decisionPages.at(-1);
  const load: (fresh?: boolean) => Promise<void> = useCallback(
    async (fresh = false) => {
      const ticket = ++epoch.current;
      currentRead.current?.abort();
      const controller = new AbortController();
      currentRead.current = controller;
      const options = { fresh, signal: controller.signal };
      try {
        const orchestration = request(
          "query.orchestration",
          {
            ...(workspaceOnly
              ? { owner_id: projectId, workspace_only: true }
              : { root_instance_id: rootId }),
            project_id: projectId,
            view: "current",
            ...(decisionBefore === undefined
              ? {}
              : { decision_before: decisionBefore }),
          },
          options,
        );
        const driverSummary = workspaceOnly
          ? Promise.resolve({ driver: null } as Row)
          : request(
              "query.workflow_driver",
              { id: rootId, project_id: projectId, view: "summary" },
              options,
            );
        const [next, summary] = await Promise.all([
          orchestration,
          driverSummary,
        ]);
        const controllerRecord = next?.record?.data;
        const sessionId = controllerRecord?.session_id;
        const controllerStatus = controllerRecord?.status;
        const managerSession =
          sessionId &&
          [
            "paused",
            "needs_reconciliation",
            "failed",
            "budget_exhausted",
          ].includes(controllerStatus)
            ? await request(
                "query.session",
                { id: sessionId, project_id: projectId, limit: 1 },
                options,
              ).catch(() => undefined)
            : undefined;
        const managerHandoffBlocked = Boolean(
          managerSession?.active_turn ||
          managerSession?.executions?.some((e: Row) => !e.writer_revoked),
        );
        const publish = (driver: Row) => {
          if (ticket !== epoch.current) return;
          const value = {
            ...next,
            _projectId: projectId,
            _rootId: rootId,
            managerHandoffBlocked,
            driver: driver.driver,
            driverWaiting: driver.waiting || [],
            approvals: driver.approvals || [],
            runtimeApprovals: driver.runtime_approvals || [],
            runtimeQuestions: [
              ...(next.runtime_questions || []),
              ...(driver.runtime_questions || []),
            ],
          };
          const key = runtimeDisplayKey(value);
          if (displayKey.current !== key) {
            displayKey.current = key;
            setData(value);
            onRead?.({ data: value, reload: load });
          }
          setReadError("");
        };
        const approvalPending =
          summary.runtime_approval_pending ||
          summary.runtime_question_pending ||
          summary.workflow_approval_pending;
        const actionSteps = ((summary.waiting || []) as Row[])
          .filter((step) =>
            [
              "awaiting_acceptance",
              "needs_reconciliation",
              "failed",
              "waiting_input",
            ].includes(step.status),
          )
          .map(({ instance_id, execution_id, step_revision }) => ({
            instance_id,
            execution_id,
            step_revision,
          }));
        const needsDetails = approvalPending || actionSteps.length > 0;
        if (!needsDetails || !displayKey.current) publish(summary);
        if (!needsDetails || ticket !== epoch.current) return;
        const details = await request(
          "query.workflow_driver",
          {
            id: rootId,
            project_id: projectId,
            ...(approvalPending ? {} : { view: "actions", steps: actionSteps }),
          },
          options,
        );
        publish({
          ...summary,
          ...details,
          waiting: summary.waiting
            ? summary.waiting.map((item: Row) => {
                const detail = (details.waiting || []).find(
                  (candidate: Row) =>
                    candidate.execution_id === item.execution_id,
                );
                return {
                  ...item,
                  ...detail,
                  reason_truncated:
                    detail?.reason_truncated ??
                    (typeof detail?.reason === "string"
                      ? false
                      : item.reason_truncated),
                };
              })
            : details.waiting,
        });
      } catch (error) {
        if (controller.signal.aborted || ticket !== epoch.current) return;
        setReadError(String(error));
        throw error;
      } finally {
        if (currentRead.current === controller) currentRead.current = undefined;
      }
    },
    [request, rootId, projectId, workspaceOnly, onRead, decisionBefore],
  );
  useRuntimeRefresh(load, projectId, rootId, {
    enabled: !nested,
    root: true,
    invalidate,
    onError: (value) => setReadError(String(value)),
  });
  // Another Agent can take over from a manager that stopped.
  const stoppedManager =
    !workspaceOnly && managerResumable(data?.record?.data, data);
  useEffect(() => {
    if (!workspaceOnly && !stoppedManager) return;
    let active = true;
    setCatalog([]);
    setCatalogError("");
    void loadCatalog(request, projectId)
      .then((records) => {
        if (active) setCatalog(records);
      })
      .catch((e) => {
        if (active) setCatalogError(String(e));
      });
    return () => {
      active = false;
    };
  }, [request, projectId, workspaceOnly, stoppedManager]);
  const scopedDraft = (kind: string) => `${projectId}:${instance.id}:${kind}`;
  function captureDraft(kind: string) {
    const key = scopedDraft(kind);
    if (!drafts.current.has(key))
      drafts.current.set(key, {
        record: data?.record ? structuredClone(data.record) : undefined,
        owner: structuredClone(instance),
      });
  }
  async function submitDraft(method: string, params: Row) {
    const key = `${scopedDraft(method)}:${params.target}`;
    const fingerprint = JSON.stringify(params);
    if (attempts.current.get(key)?.fingerprint !== fingerprint)
      attempts.current.set(key, { fingerprint, id: crypto.randomUUID() });
    return request(method, {
      ...params,
      command_id: attempts.current.get(key)!.id,
    });
  }
  async function act(method: string, runtime?: ResumeRuntime) {
    setBusy(true);
    setError("");
    try {
      const original = drafts.current.get(scopedDraft(method)) || {
        record: data?.record,
        owner: instance,
      };
      let record = original.record;
      if (!record) {
        const opened = await request(
          workspaceOnly ? "manager.open" : "orchestration.open",
          {
            project_id: projectId,
            command_id: crypto.randomUUID(),
            target: original.owner.id,
            expected_revision: original.owner.revision,
            payload: {
              ...(managerAgent ? { agent_ref: managerAgent } : {}),
              ...(managerPermission
                ? { harness_permission_ref: managerPermission }
                : {}),
            },
          },
        );
        const loaded = await request("query.orchestration", {
          id: opened.id,
          project_id: projectId,
          view: "current",
        });
        record = loaded.record;
      }
      await submitDraft(method, {
        project_id: projectId,
        target: record.id,
        expected_revision: record.revision,
        payload: {
          epoch: record.data.epoch,
          ...(method === "orchestration.input"
            ? { input, message_source: { kind: "user" } }
            : {}),
          ...(method === "orchestration.resume"
            ? {
                ...(runtime ? { runtime } : {}),
                ...(managerAgent ? { agent_ref: managerAgent } : {}),
                ...(managerPermission
                  ? { harness_permission_ref: managerPermission }
                  : {}),
              }
            : {}),
        },
      });
      if (method === "orchestration.input") setInput("");
      drafts.current.delete(scopedDraft(method));
      attempts.current.delete(scopedDraft(method));
      await Promise.all([(shared?.reload || load)(), refresh()]);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function adoptManager() {
    setBusy(true);
    setError("");
    try {
      const original = drafts.current.get(scopedDraft("manager.open")) || {
        record: data?.record,
        owner: instance,
      };
      await submitDraft("manager.open", {
        project_id: projectId,
        target: projectId,
        expected_revision: original.owner.revision,
        payload: {
          controller_id: original.record?.id,
          expected_controller_revision: original.record?.revision || 0,
          epoch: original.record?.data.epoch || 0,
          ...(managerAgent ? { agent_ref: managerAgent } : {}),
          ...(managerPermission
            ? { harness_permission_ref: managerPermission }
            : {}),
        },
      });
      drafts.current.delete(scopedDraft("manager.open"));
      attempts.current.delete(scopedDraft("manager.open"));
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function resolveDecision(
    decision: Row,
    approved: boolean,
    opinion: string,
    acknowledgements?: Row[],
  ) {
    setBusy(true);
    setError("");
    try {
      await submitDraft("workflow.decision.resolve", {
        project_id: projectId,
        target: decision.id,
        expected_revision: decision.revision,
        payload: {
          approved,
          acknowledgements,
          reason:
            opinion.trim() ||
            (approved ? "用户批准当前确切请求" : "用户拒绝当前请求"),
        },
      });
      await Promise.all([(shared?.reload || load)(), refresh()]);
    } finally {
      setBusy(false);
    }
  }
  async function confirmStep(
    approval: Row,
    approved: boolean,
    opinion: string,
    acknowledgements?: Row[],
  ) {
    setBusy(true);
    try {
      await submitDraft(
        approved ? approval.operation : "workflow.step.rework",
        {
          project_id: projectId,
          target: approval.instance_id,
          expected_revision: approval.revision,
          payload: {
            ...approval.arguments,
            acknowledgements,
            reason: opinion.trim() || "用户确认当前版本结果",
          },
        },
      );
      await Promise.all([(shared?.reload || load)(), refresh()]);
    } finally {
      setBusy(false);
    }
  }
  async function reworkSource(item: Row) {
    const recovery = item.source_publication_recovery;
    if (
      !window.confirm(
        `若远端分支不存在，DevDesk 将发布原来已验证的提交。\n\n${recovery.branch}\n${recovery.revision}`,
      )
    )
      return;
    setBusy(true);
    setError("");
    try {
      await submitDraft("workflow.step.rework", {
        project_id: projectId,
        target: item.instance_id,
        expected_revision: item.revision,
        payload: {
          execution_id: item.execution_id,
          expected_step_revision: item.step_revision,
          plan_revision_id: item.plan_revision_id,
          control_version: item.control_version,
          reason: "用户在团队主管待办确认恢复原源分支发布",
        },
      });
      await Promise.all([(shared?.reload || load)(true), refresh()]);
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }
  async function manualRetryStep(item: Row) {
    setBusy(true);
    setError("");
    try {
      const result = await submitDraft("workflow.step.retry", {
        project_id: projectId,
        target: item.instance_id,
        expected_revision: item.revision,
        payload: {
          execution_id: item.execution_id,
          expected_step_revision: item.step_revision,
          plan_revision_id: item.plan_revision_id,
          control_version: item.control_version,
          reason: "用户在团队主管待办手动触发重试（不受自动重试额度限制）",
        },
      });
      if (result?.dispatch_required && result?.execution?.id) {
        try {
          await submitDraft("workflow.step.dispatch", {
            project_id: projectId,
            target: result.id || item.instance_id,
            expected_revision: result.revision ?? item.revision,
            payload: {
              step: result.execution.step,
              execution_id: result.execution.id,
              expected_step_revision: result.step_revision ?? 1,
              plan_revision_id:
                result.plan_revision_id ?? item.plan_revision_id,
              control_version: result.control_version ?? item.control_version,
              reason: "人工手动重试后立即派发执行",
            },
          });
        } catch (error) {
          setError(`重试已排队，暂未派发。 ${String(error)}`);
        }
      }
      await Promise.all([(shared?.reload || load)(true), refresh()]);
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }
  async function manualReworkStep(item: Row) {
    setBusy(true);
    setError("");
    try {
      await submitDraft("workflow.step.rework", {
        project_id: projectId,
        target: item.instance_id,
        expected_revision: item.revision,
        payload: {
          step: item.step,
          expected_step_revision: item.step_revision,
          plan_revision_id: item.plan_revision_id,
          control_version: item.control_version,
          reason: "用户在团队主管待办手动触发返工（不受自动额度限制）",
        },
      });
      await Promise.all([(shared?.reload || load)(true), refresh()]);
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }
  const controller = data?.record?.data;
  const inScope = (id: string | undefined) =>
    id ? id === instance.id : instance.id === rootId;
  const decisions: Row[] = (data?.decisions || []).filter((decision: Row) =>
    inScope(
      decision.definition_id || decision.data.request.arguments.instance_id,
    ),
  );
  const approvals: Row[] = (data?.approvals || []).filter((approval: Row) =>
    inScope(approval.instance_id),
  );
  // A step that waits for a confirmation is listed as a blocker only while no card below
  // asks for that same confirmation.
  const hasCard = (executionId: string) =>
    decisions.some(
      (decision) =>
        decision.current !== false &&
        decision.data.status === "pending" &&
        decision.data.request.arguments.execution_id === executionId,
    ) ||
    approvals.some(
      (approval) =>
        approval.arguments.execution_id === executionId &&
        (!["agent-workflow", "agent-auto"].includes(data?.driver?.data.mode) ||
          approval.human_required),
    );
  // The card takes the blocker's place, so it leads to the same step. The blockers are a
  // bounded list, so a card may ask about a step that is not among them.
  const waitingStep = (request: Row, ownerId?: string) => {
    const item = waiting.find(
      (row) => row.execution_id === request.execution_id,
    );
    if (item) return item as WaitingStep;
    if (!request.instance_id || !request.execution_id) return undefined;
    return {
      instance_id: request.instance_id,
      execution_id: request.execution_id,
      owner_id: ownerId,
    };
  };
  const blockers = waiting.filter(
    (item) =>
      item.status !== "waiting_confirmation" ||
      item.recovery ||
      !hasCard(item.execution_id),
  );
  const runtimeApprovals: Row[] = (data?.runtimeApprovals || []).filter(
    (item: Row) => inScope(item.instance_id),
  );
  const runtimeQuestions: Row[] = (data?.runtimeQuestions || []).filter(
    (item: Row) => inScope(item.instance_id),
  );
  const notices: Row[] = (data?.interactions || []).filter((notice: Row) =>
    inScope(notice.data.instance_id),
  );
  const inputRequests = ((data?.driverWaiting || []) as Row[]).filter(
    (item) => item.status === "waiting_input" && inScope(item.instance_id),
  );
  const currentInputNotice = notices.find(
    (notice) =>
      !notice.feedback?.length &&
      (notice.data.interaction?.evidence || []).some((reference: Row) =>
        inputRequests.some(
          (item) => item.execution_id === reference.execution_id,
        ),
      ),
  )?.id;
  const interactive =
    workspaceOnly || !["completed", "cancelled"].includes(instance.data.status);
  const managerRole = catalog.find(
    (row) => row.type === "role" && row.id === controller?.role_ref,
  );
  const managerAgents = catalog.filter(
    (row) =>
      row.type === "agent" &&
      !row.template_archived &&
      !row.retired &&
      (row.role_ref === controller?.role_ref ||
        (managerRole &&
          catalog.some(
            (role) =>
              role.type === "role" &&
              role.id === row.role_ref &&
              role.definition_id === managerRole.definition_id,
          ))),
  );
  const attention = managerLabel(controller) === "需要处理";
  const agentRetired = managerAgentRetired(controller, catalog);
  const waitingLabels: Record<string, string> = {
    waiting_input: "等待你的回答",
    waiting_confirmation: "等待确认当前产物",
    awaiting_acceptance: "等待接纳结果",
    failed: "执行失败",
    needs_reconciliation: "执行中断",
    queued: "等待执行条件",
  };
  const interactionCards = (
    <>
      {runtimeQuestions.map((question) => (
        <article
          key={`${question.id}:${question.revision}`}
          className="sd-manager-interaction"
          aria-label="Agent 澄清问题"
        >
          <h4>Agent 澄清问题</h4>
          {question.reason && <p>{displayText(question.reason)}</p>}
          <DiscussionLink
            projectId={projectId}
            ownerId={question.owner_id || controller?.owner_id || projectId}
            sessionId={question.session_id}
            turnId={question.turn_id}
          >
            查看执行会话
          </DiscussionLink>
          <InteractionQuestions
            interaction={question}
            onAnswer={async (answer) => {
              await request("interaction.answer", {
                project_id: projectId,
                command_id: crypto.randomUUID(),
                target: question.id,
                expected_revision: question.revision,
                payload: {
                  session_id: question.session_id,
                  turn_id: question.turn_id,
                  answer,
                },
              });
              await Promise.all([(shared?.reload || load)(true), refresh()]);
            }}
          />
        </article>
      ))}
      {decisions.map((decision: Row) => {
        const args = decision.data.request.arguments;
        const stepApproval = approvals.find(
          (approval: Row) =>
            approval.arguments.execution_id === args.execution_id,
        );
        return (
          <ManagerInteraction
            key={decision.id}
            basis={`${decision.id}:${decision.revision}`}
            stepOutputs={decision.data.request.arguments.outputs}
            waitingStep={waitingStep(
              {
                ...args,
                instance_id: decision.definition_id || args.instance_id,
              },
              stepApproval?.owner_id,
            )}
            delivery={
              (stepApproval?.arguments.step ?? args.step) === "approval"
                ? {
                    request,
                    outputId: decision.data.request.arguments.outputs?.result,
                  }
                : undefined
            }
            interaction={{
              ...(stepApproval?.interaction || {}),
              ...(decision.data.request.interaction || {}),
              rework_budgets: decision.rework_budgets,
              signed_reason: decision.signed_reason,
              supplemental_input:
                decision.data.request.operation === "workflow.step.input"
                  ? decision.data.request.arguments.input
                  : undefined,
              exception:
                decision.data.request.operation === "workflow.step.approve",
            }}
            projectId={projectId}
            ownerId={
              stepApproval?.owner_id || controller?.owner_id || projectId
            }
            status={
              decision.current === false && decision.data.status === "pending"
                ? "stale"
                : decision.data.status
            }
            busy={busy}
            requireReason={
              decision.data.request.operation === "workflow.step.approve"
            }
            onDecide={(approved, opinion, signed) =>
              resolveDecision(decision, approved, opinion, signed)
            }
          />
        );
      })}
      {decisionPages.length > 0 || data?.more?.decisions ? (
        <div className="actions">
          <ActionButton
            disabled={decisionPages.length === 0}
            onClick={() => setDecisionPages((pages) => pages.slice(0, -1))}
          >
            上一页待审批
          </ActionButton>
          <ActionButton
            disabled={data?.next_decision_before == null}
            onClick={() =>
              setDecisionPages((pages) => [
                ...pages,
                data!.next_decision_before,
              ])
            }
          >
            下一页待审批
          </ActionButton>
          <ActionButton
            disabled={decisionPages.length === 0}
            onClick={() => setDecisionPages([])}
          >
            最新待审批
          </ActionButton>
        </div>
      ) : null}
      {runtimeApprovals.map((interaction: Row) => (
        <RuntimeApproval
          key={interaction.id}
          request={request}
          interaction={interaction}
          projectId={projectId}
          ownerId={instance.data.owner_id || projectId}
          refresh={async () => {
            await Promise.all([(shared?.reload || load)(), refresh()]);
          }}
        />
      ))}
      {approvals
        .filter(
          (approval: Row) =>
            (!["agent-workflow", "agent-auto"].includes(
              data?.driver?.data.mode,
            ) ||
              approval.human_required) &&
            !(data?.decisions || []).some(
              (decision: Row) =>
                decision.current !== false &&
                decision.data.status === "pending" &&
                decision.data.request.arguments.execution_id ===
                  approval.arguments.execution_id,
            ),
        )
        .map((approval: Row) => (
          <ManagerInteraction
            key={approval.arguments.execution_id}
            basis={JSON.stringify([
              approval.instance_id,
              approval.operation,
              approval.arguments,
            ])}
            interaction={approval.interaction}
            stepOutputs={approval.arguments.outputs}
            waitingStep={waitingStep(
              { ...approval.arguments, instance_id: approval.instance_id },
              approval.owner_id,
            )}
            delivery={
              approval.arguments.step === "approval"
                ? {
                    request,
                    outputId: approval.arguments.outputs?.result,
                  }
                : undefined
            }
            projectId={projectId}
            ownerId={approval.owner_id}
            status="pending"
            busy={busy}
            requireReason={approval.operation === "workflow.step.approve"}
            onDecide={(approved, opinion, signed) =>
              confirmStep(approval, approved, opinion, signed)
            }
          />
        ))}
      {notices.map((notice: Row) => (
        <ManagerInteraction
          key={notice.id}
          interaction={notice.data.interaction}
          feedback={notice.feedback}
          projectId={projectId}
          ownerId={controller?.owner_id || projectId}
          busy={busy}
          awaitingInput={notice.id === currentInputNotice}
        />
      ))}
    </>
  );
  const hasHistory = !nested && !workspaceOnly && !!rootId && !!data;
  const hasLog = !!data?.messages?.length;
  const records = (
    <>
      {hasHistory && (
        <ManagerDecisionHistory
          key={JSON.stringify([projectId, rootId])}
          request={request}
          projectId={projectId}
          rootId={rootId}
          ownerId={instance.data.owner_id}
          revision={data.cursor}
        />
      )}
      {hasLog && (
        <ManagerDisclosure className="sd-manager-disclosure sd-manager-log">
          <summary>
            <strong>团队主管日志</strong>
            <span>{displayText(data.messages.length)} 条</span>
          </summary>
          <div className="sd-manager-disclosure-body">
            {data.messages
              .slice()
              .reverse()
              .map((m: ManagerMessage) => (
                <div key={m.id} className="notice">
                  <MarkdownPreview
                    text={m.content_excerpt + (m.truncated ? "…" : "")}
                  />
                  {m.truncated && (
                    <DiscussionLink
                      projectId={projectId}
                      ownerId={controller?.owner_id || instance.data.owner_id}
                      sessionId={m.session_id}
                      turnId={m.turn_id}
                    >
                      查看完整日志
                    </DiscussionLink>
                  )}
                </div>
              ))}
          </div>
        </ManagerDisclosure>
      )}
    </>
  );
  const panel = (
    <section
      aria-label={displayText(
        workspaceOnly ? "团队主管工作台" : "团队主管协作",
      )}
      className={embedded ? "sd-manager-collaboration" : "panel"}
      data-tone={
        controller &&
        (attention || !["active", "closed"].includes(controller.status))
          ? "stopped"
          : "active"
      }
    >
      <div className="manager-summary-head">
        <h3>
          {displayText(workspaceOnly ? "团队主管工作台" : "团队主管协作")}
        </h3>
        {(controller || data) && (
          <span className="manager-badge">
            {displayText(
              controller
                ? managerLabel(controller)
                : workspaceOnly
                  ? "发送消息后开始讨论"
                  : "会话尚未建立",
            )}
          </span>
        )}
        <div className="manager-links">
          {controller?.session_id && (
            <ActionButton
              type="button"
              onClick={() => {
                const params = new URLSearchParams(
                  executionUrl("context", projectId, controller.owner_id, {
                    session_id: controller.session_id,
                  }),
                );
                params.set("tab", "discussion");
                params.delete("detail");
                params.delete("task_id");
                navigateReading(`?${params}`);
              }}
            >
              与团队主管继续讨论
            </ActionButton>
          )}
          {interactive && controller?.status === "active" && (
            <ActionButton
              type="button"
              disabled={busy}
              title="主工作流和子流程由同一位团队主管协调，接管会影响整个 Feature"
              onClick={() => void act("orchestration.takeover")}
            >
              人工接管
            </ActionButton>
          )}
        </div>
      </div>
      {data?.history_warnings?.map((warning: Row, index: number) => (
        <p key={index} role="alert">
          历史记录 {warning.plan || warning.decision} 未能核实，已保留其余记录。
          {warning.reason}
        </p>
      ))}
      {readError && (
        <p role="status" className="notice" title={displayText(readError)}>
          暂时无法刷新经理状态，正在重试；当前显示为上次读取的状态。
        </p>
      )}
      {error && (
        <p className="error" role="alert">
          {displayText(error)}
        </p>
      )}
      {catalogError && (
        <p className="error" role="alert">
          配置选项暂不可用：{displayText(catalogError)}
        </p>
      )}
      {(controller?.reason || attention) && (
        <p role={attention ? "alert" : "status"}>
          {displayText(
            controller.reason || "团队主管没有可继续的动作，请回复或人工接管。",
          )}
        </p>
      )}
      {!data && <p role="status">正在读取经理状态…</p>}
      {!workspaceOnly &&
        (data?.driver?.data.reason || data?.driver?.data.reason_truncated) && (
          <p role="status">
            <WorkflowReasonText
              request={request}
              projectId={projectId}
              instanceId={rootId}
              revision={data.driver.revision}
              preview={
                typeof data.driver.data.reason === "string"
                  ? data.driver.data.reason
                  : data.driver.data.reason?.message
              }
              truncated={data.driver.data.reason_truncated}
            />
          </p>
        )}
      {blockers.length > 0 && (
        <section
          className="sd-manager-blockers"
          aria-label="当前阻塞点"
          aria-live="polite"
        >
          <h4>当前阻塞点</h4>
          <p className="muted">
            {["agent-workflow", "agent-auto"].includes(
              data?.driver?.data.mode,
            ) &&
            waiting.some((item) => item.status === "awaiting_acceptance") &&
            !waiting.some((item) => item.recovery) &&
            !waiting.some((item) =>
              ["waiting_input", "waiting_confirmation"].includes(item.status),
            ) &&
            runtimeApprovals.length === 0 &&
            !approvals.some((approval) => approval.human_required) &&
            !data?.more?.decisions &&
            decisionPages.length === 0 &&
            !decisions.some(
              (decision: Row) =>
                decision.current !== false &&
                decision.data.status === "pending",
            )
              ? "产物已完成，团队主管可自动接纳；你也可以在此核对并人工接纳。"
              : waiting.some(
                    (item) => item.recovery?.status === "needs_manager",
                  )
                ? "团队主管正在根据执行证据安排修复与重试。"
                : "在此补充步骤信息、确认产物，或回复团队主管讨论处理方案。"}
          </p>
          <ul aria-label="调度等待条件">
            {blockers.map((item) => {
              const recovery = item.source_publication_recovery;
              const platformMaterial =
                item.status === "waiting_input" &&
                (item.failure_code === "platform_material_needed" ||
                  item.recovery?.kind === "platform_material");
              const gate = (Object.values(item.actions || {}) as Row[]).find(
                (action) => item.waiting_for?.includes(action.code),
              );
              return (
                <li key={item.execution_id}>
                  <ManagerDisclosure
                    className="sd-manager-disclosure"
                    open={[
                      "waiting_input",
                      "failed",
                      "needs_reconciliation",
                      "awaiting_acceptance",
                    ].includes(item.status)}
                  >
                    <summary>
                      <strong>
                        {displayText(item.step_name || item.path || item.step)}{" "}
                        ·{" "}
                        {displayText(
                          item.status === "needs_reconciliation"
                            ? item.recovery?.status === "in_flight"
                              ? "正在恢复"
                              : "执行中断"
                            : item.recovery?.status === "exhausted"
                              ? "恢复额度已用完"
                              : platformMaterial
                                ? "等待平台材料"
                                : item.recovery?.status === "external_blocked"
                                  ? "需要外部协助"
                                  : item.recovery?.status === "in_flight"
                                    ? "正在恢复"
                                    : item.recovery?.status === "needs_manager"
                                      ? "待团队主管恢复"
                                      : item.status === "awaiting_acceptance" &&
                                          [
                                            "agent-workflow",
                                            "agent-auto",
                                          ].includes(data?.driver?.data.mode) &&
                                          !decisions.some(
                                            (d: Row) =>
                                              d.current !== false &&
                                              d.data.status === "pending" &&
                                              d.data.request.arguments
                                                .execution_id ===
                                                item.execution_id,
                                          )
                                        ? "待经理研判"
                                        : waitingLabels[item.status] ||
                                          item.status,
                        )}
                      </strong>
                    </summary>
                    <div className="sd-manager-disclosure-body">
                      <p>
                        <WorkflowReasonText
                          request={request}
                          projectId={projectId}
                          instanceId={item.instance_id}
                          executionId={item.execution_id}
                          revision={item.step_revision}
                          truncated={item.reason_truncated}
                          preview={
                            item.reason_truncated
                              ? item.reason
                              : ((item.status === "waiting_input" ||
                                  item.failure_code) &&
                                  item.reason) ||
                                gate?.reason ||
                                item.reason ||
                                "正在等待执行条件就绪。"
                          }
                        />
                        {item.failure_code && (
                          <>
                            {" "}
                            <code>{displayText(item.failure_code)}</code>
                          </>
                        )}
                      </p>
                      {platformMaterial && (
                        <p role="status">
                          {item.recovery?.status === "exhausted"
                            ? "原会话补充次数已用完，请在下方直接补充材料或说明。"
                            : "团队主管需要定位并转交已封存的原始材料，转交后继续执行。"}
                        </p>
                      )}
                      {item.status === "needs_reconciliation" && (
                        <ActionButton
                          type="button"
                          disabled={
                            busy ||
                            item.recovery?.status === "in_flight" ||
                            instance.data.cancel_requested ||
                            instance.data.paused
                          }
                          onClick={() => void manualRetryStep(item)}
                        >
                          重试此步骤
                        </ActionButton>
                      )}
                      {item.recovery &&
                        !platformMaterial &&
                        item.status !== "needs_reconciliation" && (
                          <>
                            <p role="status">
                              {item.recovery.reason ||
                                (item.recovery.human_required
                                  ? "自动重试已用完，可手动重试。"
                                  : "团队主管将安排原步骤重试。")}{" "}
                              本步骤已重试 {item.retry_count}/{item.retry_limit}{" "}
                              次。
                            </p>
                            {(item.recovery.status === "exhausted" ||
                              item.recovery.human_required) && (
                              <div className="actions">
                                {["failed", "cancelled"].includes(
                                  item.status,
                                ) && (
                                  <ActionButton
                                    type="button"
                                    disabled={busy}
                                    onClick={() => void manualRetryStep(item)}
                                  >
                                    {item.failure_code ===
                                    "child_execution_failed"
                                      ? "手动重试失败子步骤"
                                      : "手动重试"}
                                  </ActionButton>
                                )}
                                {[
                                  "completed",
                                  "failed",
                                  "cancelled",
                                  "waiting_confirmation",
                                  "awaiting_acceptance",
                                ].includes(item.status) &&
                                  item.failure_code !==
                                    "child_execution_failed" && (
                                    <ActionButton
                                      type="button"
                                      disabled={busy}
                                      onClick={() =>
                                        void manualReworkStep(item)
                                      }
                                    >
                                      从此步骤返工
                                    </ActionButton>
                                  )}
                              </div>
                            )}
                          </>
                        )}
                      {recovery && (
                        <>
                          <p>
                            {recovery.human_required
                              ? `团队主管已用完 ${recovery.limit} 次重试额度，等待人工返工。`
                              : `团队主管重试 ${recovery.attempts}/${recovery.limit}${recovery.pending ? " · 正在处理" : ""}`}
                          </p>
                          {recovery.error?.message && (
                            <p>
                              {displayText(recovery.error.message)}{" "}
                              <code>{displayText(recovery.error.code)}</code>
                            </p>
                          )}
                          {recovery.human_required && (
                            <ActionButton
                              type="button"
                              disabled={busy}
                              onClick={() => void reworkSource(item)}
                            >
                              从此步骤返工
                            </ActionButton>
                          )}
                        </>
                      )}
                      {takesStepInput(item) && (
                        <WorkflowStepInput
                          key={`${projectId}:${item.instance_id}:${item.execution_id}`}
                          request={request}
                          projectId={projectId}
                          item={item}
                          refresh={async () => {
                            await Promise.all([
                              (shared?.reload || load)(true),
                              refresh(),
                            ]);
                          }}
                        />
                      )}
                      {item.status === "awaiting_acceptance" &&
                        item.actions?.accept?.allowed === true &&
                        typeof item.input_digest === "string" &&
                        item.outputs &&
                        !decisions.some(
                          (decision: Row) =>
                            decision.current !== false &&
                            decision.data.status === "pending" &&
                            decision.data.request.arguments.execution_id ===
                              item.execution_id,
                        ) && (
                          <ManagerInteraction
                            projectId={projectId}
                            stepOutputs={item.outputs}
                            ownerId={
                              item.owner_id ||
                              instance.data.owner_id ||
                              projectId
                            }
                            basis={`${item.instance_id}:${item.execution_id}:${item.step_revision}:${item.input_digest}:${JSON.stringify(item.outputs)}`}
                            status="pending"
                            busy={busy}
                            interaction={{
                              title: `人工接纳：${item.step_name || item.step || "当前产物"}`,
                              background:
                                "团队主管可自动接纳该结果，也可由你核对后人工接纳。",
                              requested_action:
                                "核对本轮材料后确认；需要修改时填写意见并退回。",
                              review_summary: item.reason
                                ? item.reason +
                                  (item.reason_truncated ? "…" : "")
                                : undefined,
                              materials: item.materials || [],
                              evidence: [],
                            }}
                            onDecide={(approved, opinion) =>
                              confirmStep(
                                {
                                  instance_id: item.instance_id,
                                  revision: item.revision,
                                  operation: "workflow.step.accept",
                                  arguments: {
                                    plan_revision_id: item.plan_revision_id,
                                    control_version: item.control_version,
                                    step: item.step,
                                    execution_id: item.execution_id,
                                    expected_step_revision: item.step_revision,
                                    input_digest: item.input_digest,
                                    outputs: item.outputs,
                                  },
                                },
                                approved,
                                opinion,
                              )
                            }
                          />
                        )}
                      <ReadingLink
                        detail="overview"
                        projectId={projectId}
                        ownerId={
                          item.owner_id || instance.data.owner_id || projectId
                        }
                        target={{
                          instance_id: item.instance_id,
                          execution_id: item.execution_id,
                          feature_id: item.feature_id,
                          task_id: item.task_id,
                        }}
                      >
                        查看流程阻塞点
                      </ReadingLink>
                    </div>
                  </ManagerDisclosure>
                </li>
              );
            })}
          </ul>
        </section>
      )}
      {workspaceOnly && (
        <details open>
          <summary>工作台配置与沟通</summary>
          <div className="sd-manager-configuration-row">
            <RevisionSelect
              label={
                workspaceOnly ? "工作台 Agent 精确修订" : "经理 Agent 精确修订"
              }
              records={managerAgents}
              value={managerAgent}
              onChange={(value) => {
                captureDraft("orchestration.resume");
                captureDraft("manager.open");
                setManagerAgent(value);
              }}
            />
            <RevisionSelect
              label={workspaceOnly ? "工作台授权上下文" : "经理授权上下文"}
              records={catalog.filter(
                (row) => row.type === "permission_profile",
              )}
              value={managerPermission}
              onChange={(value) => {
                captureDraft("orchestration.resume");
                captureDraft("manager.open");
                setManagerPermission(value);
              }}
            />
            <ActionButton
              disabled={
                busy ||
                !data ||
                (!managerAgent && !managerPermission) ||
                (!workspaceOnly &&
                  ["active", "needs_reconciliation", "closed"].includes(
                    data?.record?.data.status,
                  )) ||
                Boolean(data?.managerHandoffBlocked)
              }
              onClick={() =>
                void (workspaceOnly
                  ? adoptManager()
                  : act("orchestration.resume"))
              }
            >
              {displayText(workspaceOnly ? "采用工作台配置" : "采用并恢复经理")}
            </ActionButton>
          </div>
          <p className="muted">
            默认使用项目配置中的编排
            Agent。更换组合前先暂停当前经理会话；后继会话使用所选配置。
          </p>
        </details>
      )}
      {interactionCards}
      {interactive &&
        controller &&
        !["active", "closed"].includes(controller.status) && (
          <>
            {controller.status === "needs_reconciliation" && (
              <>
                <p role="status" className="notice">
                  原团队主管轮次中断且结果未知，需先停止并核对原轮次；待原轮次与
                  worker 完全结束后才可恢复团队主管。
                </p>
                <ActionButton
                  type="button"
                  disabled={busy}
                  onClick={() => void act("orchestration.takeover")}
                >
                  停止中断轮次并接管
                </ActionButton>
              </>
            )}
            {controller.status !== "needs_reconciliation" &&
              (data?.managerHandoffBlocked ? (
                <p role="status" className="notice">
                  原团队主管轮次或 worker
                  仍在停止核对中，请稍候刷新，完全结束后将显示“恢复团队主管”。
                </p>
              ) : (
                <>
                  <ManagerResume
                    projectId={projectId}
                    controllerId={data?.record?.id ?? ""}
                    request={request}
                    busy={busy}
                    onResume={(runtime) => act("orchestration.resume", runtime)}
                  />
                  {stoppedManager && managerAgents.length > 0 && (
                    <details open={agentRetired}>
                      <summary>换一个 Agent 恢复团队主管</summary>
                      {agentRetired && (
                        <p role="alert">
                          原团队主管的 Agent 已停用，请另选一个后恢复。
                        </p>
                      )}
                      <div className="sd-manager-configuration-row">
                        <RevisionSelect
                          label="团队主管 Agent"
                          records={managerAgents}
                          value={managerAgent}
                          onChange={setManagerAgent}
                        />
                        <ActionButton
                          type="button"
                          disabled={busy || !managerAgent}
                          onClick={() => void act("orchestration.resume")}
                        >
                          用所选 Agent 恢复
                        </ActionButton>
                      </div>
                    </details>
                  )}
                </>
              ))}
          </>
        )}
      {(controller
        ? managerAnswers(controller)
        : workspaceOnly || waiting.length > 0) &&
        interactive && (
          <form
            className="sd-manager-reply"
            onSubmit={(e) => {
              e.preventDefault();
              void act("orchestration.input");
            }}
          >
            <label>
              {displayText(workspaceOnly ? "给团队主管的指令" : "回复团队主管")}
              <textarea
                aria-label={displayText(
                  workspaceOnly ? "给团队主管的指令" : "回复团队主管",
                )}
                rows={2}
                value={input}
                onChange={(e) => {
                  captureDraft("orchestration.input");
                  setInput(e.target.value);
                }}
                placeholder="回答经理的问题，或提供你的业务意见"
              />
            </label>
            <div className="actions">
              <ActionButton
                type="submit"
                disabled={
                  busy ||
                  !data ||
                  !input.trim() ||
                  ["completed", "cancelled"].includes(instance.data.status)
                }
              >
                {displayText(workspaceOnly ? "发送" : "发送回复")}
              </ActionButton>
            </div>
          </form>
        )}
      {!embedded && records}
    </section>
  );
  if (!embedded) return panel;
  return (
    <>
      {panel}
      {(children || hasHistory || hasLog) && (
        <section className="sd-manager-more-records" aria-label="过程记录">
          {children}
          {records}
        </section>
      )}
    </>
  );
}
