import {
  type Request,
  Row,
  displayText,
  ActionButton,
  runtimeDisplayKey,
} from "@devdesk/web-sdk";

import { ManagerInteraction } from "./ManagerInteraction";
import { ManagerDisclosure } from "./ManagerDisclosure";
import { ManagerDecisionHistory } from "./ManagerDecisionHistory";
import { RuntimeApproval } from "./RuntimeApproval";
import {
  WorkflowStepInput,
  WorkflowReasonText,
  useRuntimeRefresh,
} from "@devdesk/web-kit";
import { DiscussionLink, ReadingLink } from "@devdesk/web-kit";
import { StandardDiff } from "@devdesk/web-kit";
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
        const publish = (driver: Row) => {
          if (ticket !== epoch.current) return;
          const value = {
            ...next,
            _projectId: projectId,
            _rootId: rootId,
            driver: driver.driver,
            driverWaiting: driver.waiting || [],
            approvals: driver.approvals || [],
            runtimeApprovals: driver.runtime_approvals || [],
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
          summary.runtime_approval_pending || summary.workflow_approval_pending;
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
  useEffect(() => {
    if (!workspaceOnly) return;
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
  }, [request, projectId, workspaceOnly]);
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
  async function act(method: string) {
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
          ...(method === "orchestration.input" ? { input } : {}),
          ...(method === "orchestration.resume"
            ? {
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
          reason: "用户在团队经理待办确认恢复原源分支发布",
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
          reason: "用户在团队经理待办手动触发重试（不受自动重试额度限制）",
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
              control_version:
                result.control_version ?? item.control_version,
              reason: "人工手动重试后立即派发执行",
            },
          });
        } catch {
          // Retry successor is already queued; fall through to refresh UI.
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
          reason: "用户在团队经理待办手动触发返工（不受自动额度限制）",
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
  const runtimeApprovals: Row[] = (data?.runtimeApprovals || []).filter(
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
      (row.role_ref === controller?.role_ref ||
        (managerRole &&
          catalog.some(
            (role) =>
              role.type === "role" &&
              role.id === row.role_ref &&
              role.definition_id === managerRole.definition_id,
          ))),
  );
  const statuses: Record<string, string> = {
    active: "协作中",
    paused: "已接管",
    failed: "暂不可用",
    needs_reconciliation: "需要核对",
    budget_exhausted: "等待恢复",
    closed: "已结束",
  };
  const waitingLabels: Record<string, string> = {
    waiting_input: "等待你的回答",
    waiting_confirmation: "等待确认当前产物",
    awaiting_acceptance: "等待接纳结果",
    failed: "执行失败",
    needs_reconciliation: "执行结果需要核对",
    queued: "等待执行条件",
  };
  const interactionCards = (
    <>
      {decisions.map((decision: Row) => (
        <ManagerInteraction
          key={decision.id}
          basis={`${decision.id}:${decision.revision}`}
          interaction={{
            ...(data?.approvals?.find(
              (approval: Row) =>
                approval.arguments.execution_id ===
                decision.data.request.arguments.execution_id,
            )?.interaction || {}),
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
          ownerId={controller?.owner_id || projectId}
          status={
            decision.current === false && decision.data.status === "pending"
              ? "stale"
              : decision.data.status
          }
          busy={busy}
          requireReason={
            decision.data.request.operation === "workflow.step.approve"
          }
          onDecide={(approved, opinion) =>
            resolveDecision(decision, approved, opinion)
          }
        />
      ))}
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
            (data?.driver?.data.mode !== "agent" || approval.human_required) &&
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
            projectId={projectId}
            ownerId={approval.owner_id}
            status="pending"
            busy={busy}
            requireReason={approval.operation === "workflow.step.approve"}
            onDecide={(approved, opinion) =>
              confirmStep(approval, approved, opinion)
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
  return (
    <section
      aria-label={displayText(
        workspaceOnly ? "团队经理工作台" : "团队经理协作",
      )}
      className={embedded ? "sd-manager-collaboration" : "panel"}
    >
      <h3>{displayText(workspaceOnly ? "团队经理工作台" : "团队经理协作")}</h3>
      {!workspaceOnly && (
        <p className="muted">
          在此处理当前流程的待确认事项。主工作流与子流程由同一位团队经理协调，接管或恢复团队经理会影响整个
          Feature。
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
      {waiting.length > 0 && (
        <section
          className="sd-manager-blockers"
          aria-label="当前阻塞点"
          aria-live="polite"
        >
          <h4>当前阻塞点</h4>
          <p className="muted">
            {data?.driver?.data.mode === "agent" &&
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
              ? "产物已完成，团队经理可自动接纳；你也可以在此核对并人工接纳。"
              : waiting.some(
                    (item) => item.recovery?.status === "needs_manager",
                  )
                ? "团队经理正在根据执行证据安排修复与重试。"
                : "在此补充步骤信息、确认产物，或回复团队经理讨论处理方案。"}
          </p>
          <ul aria-label="调度等待条件">
            {waiting.map((item) => {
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
                          item.recovery?.status === "exhausted"
                            ? "恢复额度已用完"
                            : platformMaterial
                              ? "等待平台材料"
                              : item.recovery?.status === "external_blocked"
                                ? "需要外部协助"
                                : item.recovery?.status === "in_flight"
                                  ? "正在核对原执行"
                                  : item.recovery?.status === "needs_manager"
                                    ? "待团队经理恢复"
                                    : item.status === "awaiting_acceptance" &&
                                        data?.driver?.data.mode === "agent" &&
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
                            ? "原会话的补充轮次已用完，请核对团队经理的恢复记录。"
                            : "团队经理需要定位并转交已封存的原始材料，转交后继续执行。"}
                        </p>
                      )}
                      {item.recovery && !platformMaterial && (
                        <>
                          <p role="status">
                            {item.recovery.reason ||
                              (item.recovery.human_required
                                ? "自动恢复已用完相关步骤的重试额度，请核对失败报告与已尝试的修复；手动重试不受自动额度限制。"
                                : "团队经理将核对失败原因并安排原步骤重试。")}{" "}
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
                                    onClick={() => void manualReworkStep(item)}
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
                              ? `团队经理已用完 ${recovery.limit} 次重试额度，等待人工返工。`
                              : `团队经理重试 ${recovery.attempts}/${recovery.limit}${recovery.pending ? " · 正在处理" : ""}`}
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
                      {item.status === "waiting_input" &&
                        !platformMaterial &&
                        !item.recovery && (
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
                                "团队经理可自动接纳该结果，也可由你核对后人工接纳。",
                              requested_action:
                                "核对本轮材料后确认；需要修改时填写意见并退回。",
                              completed_work:
                                (!item.reason_truncated && item.reason) ||
                                "当前步骤已产出结果，等待接纳。",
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
                (!workspaceOnly && data?.record?.data.status === "active")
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
      <p>
        {displayText(
          controller
            ? statuses[controller.status] || controller.status
            : data
              ? workspaceOnly
                ? "发送消息后开始讨论"
                : "团队经理会话尚未建立"
              : "",
        )}
      </p>
      {controller?.reason && (
        <p role="status">{displayText(controller.reason)}</p>
      )}
      {controller?.session_id && (
        <p>
          <DiscussionLink
            projectId={projectId}
            ownerId={controller.owner_id}
            sessionId={controller.session_id}
          >
            与团队经理继续讨论
          </DiscussionLink>
        </p>
      )}
      {(workspaceOnly || waiting.length > 0) && interactive && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void act("orchestration.input");
          }}
        >
          <label>
            {displayText(workspaceOnly ? "给团队经理的指令" : "回复团队经理")}
            <textarea
              aria-label={displayText(
                workspaceOnly ? "给团队经理的指令" : "回复团队经理",
              )}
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
      {interactive && controller && (
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() =>
            void act(
              controller.status === "active"
                ? "orchestration.takeover"
                : "orchestration.resume",
            )
          }
        >
          {displayText(
            controller.status === "active" ? "人工接管" : "恢复团队经理",
          )}
        </ActionButton>
      )}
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
      {interactionCards}
      {!nested && !workspaceOnly && rootId && data && (
        <ManagerDecisionHistory
          key={JSON.stringify([projectId, rootId])}
          request={request}
          projectId={projectId}
          rootId={rootId}
          ownerId={instance.data.owner_id}
          revision={data.cursor}
        />
      )}
      {!!data?.messages?.length && (
        <ManagerDisclosure className="sd-manager-disclosure sd-manager-log">
          <summary>
            <strong>团队经理日志</strong>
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
    </section>
  );
}

export function WorkflowPlanChanges(
  props: Props & { children?: ReactNode; readOnly?: boolean },
) {
  const [activated, setActivated] = useState(false);
  const [exact, setExact] = useState<Row>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const epoch = useRef(0);
  useEffect(
    () => () => {
      epoch.current += 1;
    },
    [],
  );
  const loadExact = async () => {
    const ticket = ++epoch.current;
    setLoading(true);
    setError("");
    try {
      const detail = await props.request("query.workflow_instance", {
        project_id: props.projectId,
        id: props.instance.id,
      });
      if (ticket === epoch.current) setExact(detail.record);
    } catch (error) {
      if (ticket === epoch.current) setError(String(error));
    } finally {
      if (ticket === epoch.current) setLoading(false);
    }
  };
  return (
    <details
      className={props.embedded ? "sd-manager-plan-changes" : "panel"}
      onToggle={(event) => {
        if (event.currentTarget.open && !activated && !props.readOnly) {
          setActivated(true);
          if (props.instance.data.plan?.document) setExact(props.instance);
          else void loadExact();
        }
      }}
    >
      <summary>调整当前运行计划</summary>
      {!props.readOnly && activated && loading && (
        <p role="status">正在读取确切执行计划…</p>
      )}
      {!props.readOnly && error && <p role="alert">{error}</p>}
      {!props.readOnly && activated && !exact && !loading && (
        <ActionButton onClick={() => void loadExact()}>
          重新读取执行计划
        </ActionButton>
      )}
      {!props.readOnly && exact && (
        <WorkflowPlanChangeEditor
          {...props}
          key={exact.revision}
          instance={exact}
          refresh={async () => {
            await props.refresh();
            await loadExact();
          }}
        />
      )}
      {props.children}
    </details>
  );
}

function WorkflowPlanChangeEditor({
  request,
  instance,
  projectId,
  refresh,
}: Props) {
  const runtime = instance.data;
  const plan = runtime.plan.document;
  const [kind, setKind] = useState("edit");
  const [selected, setSelected] = useState("");
  const [task, setTask] = useState("");
  const [dependencies, setDependencies] = useState<string[]>([]);
  const [reason, setReason] = useState("");
  const [material, setMaterial] = useState("");
  const [sourcePort, setSourcePort] = useState("");
  const [newName, setNewName] = useState("");
  const [requirement, setRequirement] = useState("completion");
  const [preview, setPreview] = useState<Row>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const commands = useRef(
    new Map<string, { fingerprint: string; id: string }>(),
  );
  function submit(method: string, payload: Row) {
    const params = {
      project_id: projectId,
      target: instance.id,
      expected_revision: instance.revision,
      payload,
    };
    const fingerprint = JSON.stringify(params);
    if (commands.current.get(method)?.fingerprint !== fingerprint)
      commands.current.set(method, { fingerprint, id: crypto.randomUUID() });
    return request(method, {
      ...params,
      command_id: commands.current.get(method)!.id,
    });
  }
  useEffect(() => {
    setPreview(undefined);
  }, [runtime.active_plan_revision_id]);
  function choose(value: string) {
    setSelected(value);
    setPreview(undefined);
    const step = plan.steps.find((s: Row) => s.key === value);
    setTask(step?.task_instructions || "");
    setDependencies(step?.dependencies || []);
  }
  async function inspectChange() {
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      const step = plan.steps.find((s: Row) => s.key === selected);
      let operation: Row;
      if (kind === "bypass") {
        const substitutions: Row = {};
        if (material.trim()) {
          const [key, port] = sourcePort.split(".");
          const definition = plan.steps.find((s: Row) => s.key === key)
            ?.outputs?.[port];
          if (!definition) throw new Error("请选择替代材料对应的交付项");
          const imported = await submit("workflow.materials.import", {
            plan_revision_id: runtime.active_plan_revision_id,
            delivery_ref: definition.delivery_ref,
            value: material,
            source: "用户提供的替代材料",
            reason,
          });
          substitutions[sourcePort] = {
            type: "material",
            material_ref: imported.id,
          };
        }
        operation = { type: "bypass_stage", stage: selected, substitutions };
      } else if (kind === "remove")
        operation = { type: "remove_step", node_id: step.node_id };
      else if (kind === "waive")
        operation = {
          type: "waive",
          node_id: step.node_id,
          requirement,
        };
      else
        operation = {
          type: "upsert_step",
          step: {
            ...step,
            ...(kind === "add"
              ? {
                  key: `step_${crypto.randomUUID().slice(0, 8)}`,
                  node_id: "",
                  name: newName.trim(),
                }
              : {}),
            task_instructions:
              step.executor.type === "agent" ? task : undefined,
            dependencies,
          },
        };
      const changeset = {
        plan_revision_id: runtime.active_plan_revision_id,
        reason,
        operations: [operation],
      };
      const next = await request("query.workflow_change_preview", {
        project_id: projectId,
        id: instance.id,
        changeset,
      });
      setPreview(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function apply() {
    if (!preview) return;
    setBusy(true);
    setError("");
    try {
      await submit("workflow.change.apply", {
        plan_revision_id: runtime.active_plan_revision_id,
        changeset: preview.changeset,
        preview_hash: preview.preview_hash,
      });
      setPreview(undefined);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const choices = kind === "bypass" ? plan.stages : plan.steps;
  return (
    <>
      <label>
        调整方式
        <select
          aria-label="计划调整方式"
          value={kind}
          onChange={(e) => {
            setKind(e.target.value);
            choose("");
          }}
        >
          <option value="edit">修改任务及依赖</option>
          <option value="add">基于现有步骤新增</option>
          <option value="bypass">绕过阶段</option>
          <option value="remove">移除步骤</option>
          <option value="waive">例外接纳完成条件</option>
        </select>
      </label>
      <label>
        {kind === "bypass" ? "阶段" : "步骤"}
        <select
          aria-label="计划调整对象"
          value={selected}
          onChange={(e) => choose(e.target.value)}
        >
          <option value="">请选择</option>
          {choices.map((s: Row) => (
            <option key={s.node_id || s.key} value={s.key}>
              {s.name}
            </option>
          ))}
        </select>
      </label>
      {kind === "add" && (
        <label>
          新增步骤名称
          <input
            aria-label="新增步骤名称"
            value={newName}
            onChange={(e) => {
              setNewName(e.target.value);
              setPreview(undefined);
            }}
          />
        </label>
      )}
      {kind === "waive" && (
        <label>
          豁免要求
          <select
            aria-label="豁免要求"
            value={requirement}
            onChange={(e) => {
              setRequirement(e.target.value);
              setPreview(undefined);
            }}
          >
            <option value="completion">当前完成条件</option>
            <option value="tests">候选测试要求</option>
            <option value="confirmation">人工确认要求</option>
          </select>
        </label>
      )}
      {["edit", "add"].includes(kind) && selected && (
        <>
          <label>
            任务说明
            <textarea
              value={task}
              onChange={(e) => {
                setTask(e.target.value);
                setPreview(undefined);
              }}
            />
          </label>
          <fieldset>
            <legend>前置依赖</legend>
            {plan.steps
              .filter((s: Row) => s.key !== selected)
              .map((s: Row) => (
                <label key={s.key}>
                  <input
                    type="checkbox"
                    checked={dependencies.includes(s.key)}
                    onChange={(e) => {
                      setDependencies((old) =>
                        e.target.checked
                          ? [...old, s.key]
                          : old.filter((key) => key !== s.key),
                      );
                      setPreview(undefined);
                    }}
                  />
                  {s.name}
                </label>
              ))}
          </fieldset>
        </>
      )}
      {kind === "bypass" && (
        <>
          <label>
            替代交付项
            <select
              value={sourcePort}
              onChange={(e) => {
                setSourcePort(e.target.value);
                setPreview(undefined);
              }}
            >
              <option value="">无需替代材料</option>
              {plan.steps
                .filter((s: Row) => s.stage === selected)
                .flatMap((s: Row) =>
                  Object.keys(s.outputs || {}).map((port) => (
                    <option key={`${s.key}.${port}`} value={`${s.key}.${port}`}>
                      {s.name} · {port}
                    </option>
                  )),
                )}
            </select>
          </label>
          <label>
            替代材料正文
            <textarea
              value={material}
              onChange={(e) => {
                setMaterial(e.target.value);
                setPreview(undefined);
              }}
            />
          </label>
        </>
      )}
      <label>
        调整理由
        <textarea
          aria-label="计划调整理由"
          value={reason}
          onChange={(e) => {
            setReason(e.target.value);
            setPreview(undefined);
          }}
        />
      </label>
      <ActionButton
        type="button"
        disabled={
          busy ||
          !selected ||
          !reason.trim() ||
          (kind === "add" && !newName.trim())
        }
        onClick={() => void inspectChange()}
      >
        预览影响
      </ActionButton>
      {preview?.standard_diff ? (
        <StandardDiff diff={preview.standard_diff} />
      ) : null}
      {preview && (
        <div role="status">
          <p>
            受影响步骤：{preview.affected.join("、") || "无"}；需要停止：
            {preview.must_stop.length} 项。
          </p>
          <p>
            绕过：{preview.bypassed.join("、") || "无"}。原执行记录和报告保留。
          </p>
          {!!preview.budget_updates?.length && (
            <p>
              延长子流程预算：{preview.budget_updates.join("、")}
              。保留当前调用和原合同。
            </p>
          )}
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() => void apply()}
          >
            应用此计划调整
          </ActionButton>
        </div>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </>
  );
}
