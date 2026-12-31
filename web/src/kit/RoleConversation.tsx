import { DISCUSSION_NAMESPACE, type MaterialRef } from "../sdk/materials";
import {
  MaterialPicker,
  MaterialDownload,
  type SealMaterials,
} from "./MaterialPicker";
import { DomainProvider } from "../sdk/context";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import {
  byConversationStart,
  conversationTime,
} from "../sdk/conversation-time";
import { displayText, shortId } from "../sdk/display-text";
import { noteAgentRevision } from "../sdk/discussion-role-options";
import type { Request, Row } from "../sdk/rpc-types";
import { subscribeRuntime } from "../sdk/runtime-state";
import { useReadRequest } from "../sdk/use-read-request";
import { ReadableValue } from "./reading";
import {
  ConversationContent,
  ConversationTurnActivity,
  ConversationTurnResult,
} from "./ConversationContent";
import { InteractionQuestions } from "./InteractionQuestions";

import { ExecutionTaskDetails } from "./WorkflowTaskPreview";
import { loadCatalog } from "./configuration-state";
import { MarkdownField } from "./configuration-ui";

import { AgentMessages } from "./AgentMessages";
import { RoleExperience } from "./RoleExperience";
import { ImprovementReceipt } from "./ImprovementReceipt";
import {
  interactionMessages,
  conversationTimeline,
  isControllerPrompt,
} from "./conversation-events";
import {
  experienceKey,
  experienceSelectionKey,
  experienceTitle,
  rememberedRequest,
} from "./experience-reference";
import { configurationHref } from "./configuration-links";
import { ConfigurationLink } from "./ConfigurationLink";
import { permissionActionError } from "./permission-resources-state";
import { WorkflowReferences } from "./WorkflowReferences";
import { useReading, useImprovementPolicies } from "./reading-state";
import {
  Fragment,
  FormEvent,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

type Props = {
  project?: Row;
  relatedOwners?: readonly { record: Row; label: string }[];
  workItemLabel?: string;
  roleAliases?: Readonly<Record<string, string>>;
  preferredAgentId?: string;
  discussionRole?: string;
  sealMaterials?: SealMaterials;
  renderReview?: (
    session: string,
    latest: Row,
    agent: string,
  ) => import("react").ReactNode;
  showWorkflowReferences?: boolean;
  workflowReader?: boolean;
  allowControllerInput?: boolean;
  onStartRoleDiscussion?: (roleId: string, agentId?: string) => void;
  onWorkflowSelection?: (session: string, turn: string) => void;
  workflowHref?: (session: Row) => string | undefined;
  configurations?: Row[];
  onLocateExperience?: (entry: Row) => void;
  onDiscussionDeleted?: (session: string, turn?: string) => void;
  initialOwner?: string;
  initialRole?: string;
  initialAgent?: string;
  initialSession?: string;
  initialTurn?: string;
  locateDiscussion?: (session: string, turn: string) => void;
  request: Request;
  refresh: () => Promise<void>;
  streamGeneration?: number;
};
const globalOwner = { id: "global", title: "全局 / 跨项目", revision: 0 };
const discussionExecutionStatus: Readonly<Record<string, string>> = {
  blocked: "步骤受阻",
  cancelled: "步骤已取消",
  completed: "步骤已完成",
  failed: "步骤失败",
  rejected: "步骤被退回",
  running: "步骤执行中",
  waiting_confirmation: "步骤待确认",
};

function roleIdentity(ref: string | undefined) {
  return ref?.replace(/:[1-9]\d*$/, "") || "";
}

export function RoleConversation({
  project = globalOwner,
  relatedOwners = [],
  workItemLabel,
  roleAliases,
  preferredAgentId,
  discussionRole,
  renderReview,
  sealMaterials,
  showWorkflowReferences,
  workflowReader = false,
  allowControllerInput = false,
  onStartRoleDiscussion,
  workflowHref,
  onWorkflowSelection,
  configurations = [],
  onLocateExperience,
  onDiscussionDeleted,
  initialOwner,
  initialRole,
  initialAgent,
  initialSession,
  initialTurn,
  locateDiscussion,
  request: parentRequest,
  refresh,
  streamGeneration,
}: Props) {
  const request = useReadRequest(parentRequest);
  const {
    error,
    setError,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [owner, setOwner] = useState(initialOwner || project.id);
  const [catalog, setCatalog] = useState<Row[]>([]);
  const [defaultAgents, setDefaultAgents] = useState<Record<string, string>>(
    {},
  );
  const [selectedRole, setSelectedRole] = useState(initialRole || "");
  const [agent, setAgent] = useState(initialAgent || "");
  useEffect(() => {
    if (initialSession) return;
    if (initialRole) setSelectedRole(initialRole);
    if (initialAgent) setAgent(initialAgent);
  }, [initialRole, initialAgent, initialSession]);
  const [editing, setEditing] = useState<Row>();
  const [sessions, setSessions] = useState<Row[]>([]);
  const [sessionListError, setSessionListError] = useState("");
  const [conversationReadError, setConversationReadError] = useState("");
  const hostGeneration = useRef(streamGeneration);
  hostGeneration.current = streamGeneration;
  const [sessionId, setSessionId] = useState(initialSession || "");
  const [requestedTurnId, setTurnId] = useState(initialTurn || "");
  useEffect(() => {
    setTurnId(sessionId === initialSession ? initialTurn || "" : "");
  }, [sessionId, initialSession, initialTurn]);
  const sessionKey = JSON.stringify([project.id, owner, sessionId]);
  const [loadedConversation, setConversation] = useState<{
    sessionKey: string;
    turnId: string;
    detail: Row;
    events: Row[];
  }>();
  const visible =
    loadedConversation?.sessionKey === sessionKey
      ? loadedConversation
      : undefined;
  const detail = visible?.detail;
  const turnId = visible?.turnId ?? requestedTurnId;
  const switchingTurn = Boolean(visible && turnId !== requestedTurnId);
  const workflowContext = detail?.workflow_context;
  const executionSource = useReading(
    request,
    "query.workflow_executions",
    {
      project_id: project.id,
      owner_id: detail?.session.owner_id,
      instance_id: workflowContext?.instance_id,
      execution_id: workflowContext?.step_instance_id,
    },
    Boolean(
      showWorkflowReferences &&
      workflowContext?.step_instance_id &&
      project.id !== "global",
    ),
  );
  const inputMaterials: Record<string, Row> = Object.fromEntries(
    (executionSource.value?.record?.input_materials || []).map(
      (material: Row) => [material.id, material],
    ),
  );
  const materialOwner = detail?.session.feature_id || detail?.session.owner_id;
  const materialExecution = workflowContext?.step_instance_id;
  const materialInstance = workflowContext?.instance_id;
  const { value: materialIndex, retry: refreshMaterialIndex } = useReading(
    request,
    "query.workflow_materials",
    {
      project_id: project.id,
      owner_id: materialOwner,
      execution_id: materialExecution,
      limit: 100,
    },
    Boolean(project.id !== "global" && materialOwner && materialExecution),
    detail?.session.revision,
  );
  useEffect(() => {
    if (project.id === "global" || !materialInstance || !materialExecution)
      return;
    return subscribeRuntime(
      project.id,
      materialInstance,
      false,
      refreshMaterialIndex,
    );
  }, [project.id, materialInstance, materialExecution, refreshMaterialIndex]);
  const currentBinding =
    detail?.current_runtime_binding || detail?.session.runtime_binding;
  const events = visible?.events;
  const [input, setInput] = useState("");
  const [approvalNotice, setApprovalNotice] = useState("");
  const [submitted, setSubmitted] = useState<{ session: string; id: string }>();
  const improvementReceipt =
    submitted?.session === sessionKey
      ? submitted.id
      : sessionId
        ? rememberedRequest(sessionKey)
        : "";
  const messageDrafts = useRef(
    new Map<
      string,
      {
        input: string;
        revision: number;
        target: string;
        epoch?: number;
        approvalContext?: { id: string; revision: number }[];
        commandId: string;
        clientId: string;
        sent?: string;
      }
    >(),
  );

  const [experienceRefs, setExperienceRefs] = useState<Row[]>([]);
  const [filesByDraft, setFilesByDraft] = useState<
    Record<string, MaterialRef[]>
  >({});
  const [uploadDraft, setUploadDraft] = useState("");
  const [busy, setBusy] = useState(false);

  const [proposalJson, setProposalJson] = useState("");
  const manualSession = useRef(false);
  const [sessionAnchor, setSessionAnchor] = useState(initialSession || "");
  function clearSelectedSession() {
    manualSession.current = false;
    generation.current += 1;
    listGeneration.current += 1;
    setSessions([]);
    setSessionAnchor("");
    setSessionId("");
    setConversation(undefined);
    setInput("");
    setExperienceRefs([]);
    setSubmitted(undefined);
    cursor.current = 0;
  }
  const generation = useRef(0);
  const composer = useRef<HTMLFormElement>(null);
  const [historyRefresh, refreshHistory] = useState(0);
  const cursor = useRef(0);
  const listGeneration = useRef(0);
  const detailGeneration = useRef(0);
  const global = owner === "global";
  const domain = useContext(DomainProvider);
  const canReadImprovement =
    !workflowReader &&
    !global &&
    (!domain?.isolated || domain.canRequest?.("query.workflow_improvement"));
  const directory = useImprovementPolicies(
    request,
    project.id,
    canReadImprovement,
    streamGeneration,
  );
  const selectedOwner = global
    ? globalOwner
    : owner === project.id
      ? project
      : relatedOwners.find(({ record }) => record.id === owner)?.record;
  const runtime = configurations
    .filter(
      (r) =>
        r.type === "workflow_instance" &&
        r.data.owner_id === owner &&
        r.work_root !== false,
    )
    .at(-1);
  const plan = runtime?.data.plan?.document;
  const recommendedExecution = runtime?.data.steps?.find(
    (s: Row) =>
      ["running", "waiting_input", "waiting_confirmation"].includes(s.status) &&
      s.agent_revision_id,
  );
  const recommendation = recommendedExecution?.agent_revision_id;
  const recommended = plan?.steps?.find(
    (s: Row) => s.key === recommendedExecution?.step,
  );
  const composite = catalog.find((r) => r.id === agent && r.type === "agent");
  const capability = catalog.find((r) => r.id === composite?.capability_ref);
  const [exactCapability, setExactCapability] = useState<Row>();
  const capabilityRef = composite?.capability_ref;
  useEffect(() => {
    if (workflowReader || !capabilityRef || capability?.skills) return;
    const controller = new AbortController();
    request(
      "query.configuration_records",
      {
        refs: [capabilityRef],
        project_id: global ? undefined : project.id,
        local: !global,
      },
      { signal: controller.signal },
    )
      .then(({ records }) => {
        if (!controller.signal.aborted) setExactCapability(records[0]);
      })
      .catch(() => {});
    return () => controller.abort();
  }, [
    capabilityRef,
    capability?.skills,
    request,
    global,
    project.id,
    workflowReader,
  ]);
  const displayedCapability =
    exactCapability?.id === capabilityRef ? exactCapability : capability;
  const roles = useMemo(
    () =>
      catalog.filter(
        (r) =>
          r.type === "role" &&
          !r.archived &&
          (!discussionRole || r.definition_id === discussionRole),
      ),
    [catalog, discussionRole],
  );
  const roleOf = useCallback(
    (record: Row | undefined) => {
      const identity = roleIdentity(record?.role_ref);
      const packaged = roleAliases?.[identity];
      return packaged && roles.some((r) => r.definition_id === packaged)
        ? packaged
        : identity;
    },
    [roleAliases, roles],
  );
  const availableAgents = catalog.filter(
    (row) =>
      row.type === "agent" &&
      !row.archived &&
      (!global || row.scope === "global") &&
      roles.some((role) => role.definition_id === roleOf(row)) &&
      (!selectedRole || roleOf(row) === selectedRole),
  );
  // A preferred Agent names the role to open with. Which Agent of that role answers is
  // the role's default binding, so a change of the team's model needs no edit here.
  const preferred = availableAgents.find(
    (row) => row.definition_id === preferredAgentId,
  );
  const openingRole = selectedRole || roleOf(preferred);
  const preferredAgent =
    availableAgents.find((row) => row.id === recommendation) ||
    availableAgents.find((row) => row.id === defaultAgents[openingRole]) ||
    preferred ||
    availableAgents[0];
  const pinned = detail?.session.agent === agent || Boolean(sessionAnchor);
  // The Role control must agree with the default Agent before its selection effect runs.
  const agentRole = roleOf(composite);
  const roleId =
    (pinned && agentRole) ||
    selectedRole ||
    agentRole ||
    roleOf(preferredAgent) ||
    roles[0]?.definition_id ||
    "";
  const roleChoices =
    roles.some((r) => r.definition_id === roleId) || !roleId || !pinned
      ? roles
      : [...roles, { definition_id: roleId, name: roleId }];
  const agentChoices = catalog.filter(
    (row) =>
      row.type === "agent" &&
      roleOf(row) === roleId &&
      ((row.id === agent && pinned) ||
        (!row.archived && (!global || row.scope === "global"))),
  );
  const canOpen =
    composite &&
    !composite.archived &&
    agentChoices.some((row) => row.id === composite.id);
  useEffect(() => {
    if (!agent || catalog.some((r) => r.id === agent)) return;
    let current = true;
    request("query.agent_revision", {
      id: agent,
      project_id: global ? undefined : project.id,
    })
      .then((row) => {
        if (!current) return;
        noteAgentRevision(row);
        setCatalog((old) =>
          old.some((r) => r.id === row.id) ? old : [...old, row],
        );
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [agent, request, project.id, global, catalog]);
  useEffect(() => {
    if (detail?.session.id && detailGeneration.current === generation.current)
      setAgent(detail.session.agent);
  }, [detail?.session.agent, detail?.session.id]);
  useEffect(() => {
    if (workflowReader) return;
    const controller = new AbortController();
    void Promise.all([
      loadCatalog(
        request,
        global ? undefined : project.id,
        false,
        undefined,
        false,
        controller.signal,
      ),
      request(
        "query.configuration_defaults",
        { view: "selection" },
        { signal: controller.signal },
      ).catch(() => undefined),
    ])
      .then(([rows, defaults]) => {
        if (controller.signal.aborted) return;
        const bindings: Record<string, string> =
          defaults?.role_agent_bindings ?? {};
        setDefaultAgents(
          Object.fromEntries(
            Object.entries(bindings).map(([role, reference]) => [
              roleIdentity(role),
              reference,
            ]),
          ),
        );
        setCatalog(rows);
      })
      .catch((e) => {
        if (!controller.signal.aborted) setError(String(e));
      });
    return () => controller.abort();
  }, [request, project.id, global, setError, workflowReader]);
  const selectedAgentAvailable = availableAgents.some(
    (row) => row.id === agent,
  );
  useEffect(() => {
    if (sessionId || sessionAnchor || selectedAgentAvailable) return;
    if (preferredAgent) setAgent(preferredAgent.id);
  }, [preferredAgent, selectedAgentAvailable, sessionAnchor, sessionId]);
  const orderedTurns = useMemo<Row[]>(
    () => [...(detail?.turns || [])].sort(byConversationStart),
    [detail?.turns],
  );
  const active =
    detail?.active_turn ||
    orderedTurns.find(
      (t) => !["completed", "failed", "cancelled"].includes(t.status),
    );
  const lastCompleted = orderedTurns.find((t) => t.status === "completed");
  const formalOutput = Boolean(
    detail?.formal_execution ||
    (detail?.output_contract?.id &&
      detail.output_contract.id !== "proposal-content/v1"),
  );
  const formalWorkflowHref = detail && workflowHref?.(detail.session);
  const controller = detail?.controller;
  const acceptsExperience = !formalOutput && !controller;
  const activePolicies = directory.items.filter(
    (p) =>
      p.enabled &&
      (!p.matching?.sources || p.matching.sources.includes("discussion")) &&
      (!p.matching?.expires_at || p.matching.expires_at > Date.now()),
  );
  const selected = activePolicies.find(
    (p) =>
      [p.proposer_ref, p.skill_agent_ref, p.manager_agent_ref].includes(
        detail?.session.agent,
      ) && detail?.session.agent,
  );
  const improvement =
    selected ||
    activePolicies.find((p) =>
      agentChoices.some((a) => a.id === p.proposer_ref && !a.archived),
    );
  const improvementRef = selected
    ? detail?.session.agent
    : improvement?.proposer_ref;
  const handoffTargets = ["workflow", "platform"].filter((kind) =>
    activePolicies.some(
      (p) => p.matching?.accept_handoff && p.asset_key?.startsWith(kind + ":"),
    ),
  );
  const improvementSubject = improvement?.asset_key?.startsWith("platform:")
    ? "平台能力"
    : improvement?.asset_key?.startsWith("skill:") ||
        improvement?.asset_key?.startsWith("method:")
      ? "Skill"
      : "流程";
  const improvementAgent = canReadImprovement
    ? agentChoices.find((row) => row.id === improvementRef && !row.archived)
    : undefined;
  const isImprovementSession = Boolean(
    improvementAgent && detail?.session.agent === improvementAgent.id,
  );
  const requiresContinuation =
    detail?.permission_status?.requires_successor === true ||
    ["requires_successor", "closed", "needs_reconciliation"].includes(
      detail?.session.lifecycle,
    );
  const selectedTurn = detail?.turns.find((turn: Row) => turn.id === turnId);
  const continuationAgent =
    currentBinding?.agent_configuration?.agent_instance_id ||
    detail?.agent_instance_id;
  const continuationReady =
    !switchingTurn &&
    (!active || active.status === "needs_reconciliation") &&
    Boolean(continuationAgent);
  const canDeleteHistory = acceptsExperience && !active && !switchingTurn;
  const anchoredTurn = sessionId === initialSession ? initialTurn : undefined;
  const messageKey = `${project.id}:${owner}:${sessionId}`;
  const fileOwner = global ? DISCUSSION_NAMESPACE : project.id;
  const purpose = global ? "discussion:" + sessionId : "discussion";
  const files = acceptsExperience ? (filesByDraft[messageKey] ?? []) : [];
  const uploading = uploadDraft === messageKey;
  useEffect(() => {
    setInput(messageDrafts.current.get(messageKey)?.input ?? "");
  }, [messageKey]);
  const changeInput = (value: string) => {
    const previous = messageDrafts.current.get(messageKey);
    if (detail && !previous)
      messageDrafts.current.set(messageKey, {
        input: value,
        revision: controller?.revision ?? detail.session.revision,
        target: controller?.id ?? sessionId,
        epoch: controller?.data.epoch,
        approvalContext: (detail.approval_context || []).map(
          (decision: Row) => ({ id: decision.id, revision: decision.revision }),
        ),
        commandId: crypto.randomUUID(),
        clientId: crypto.randomUUID(),
      });
    else if (previous) previous.input = value;
    setInput(value);
  };

  const scopedRequest = useCallback(
    (method: string, params: Row = {}, signal?: AbortSignal) =>
      request(
        method,
        {
          ...params,
          ...(global ? { scope: "global" } : { project_id: project.id }),
        },
        { signal },
      ),
    [request, project.id, global],
  );
  const command = (
    method: string,
    target: string | undefined,
    expected_revision: number | undefined,
    payload: Row = {},
    commandId: string = crypto.randomUUID(),
  ) =>
    scopedRequest(method, {
      command_id: commandId,
      target,
      expected_revision,
      payload,
    });
  const recommendedStepId =
    agent === recommendation ? recommendedExecution?.id : undefined;
  const loadSessions = useCallback(
    async (anchor = sessionAnchor, removed?: string) => {
      if (!anchor && !agent) return;
      const current = ++listGeneration.current;
      const result = await scopedRequest("query.sessions", {
        owner_id: owner,
        workflow_session_id: anchor || undefined,
        include_step_history: anchor ? true : undefined,
        step_execution_id: anchor ? undefined : recommendedStepId,
        agent: anchor ? undefined : agent || undefined,
      });
      if (current === listGeneration.current) {
        setSessionListError("");
        const visible = (result.sessions as Row[])
          .filter((row) => row.id !== removed)
          .sort(byConversationStart);
        setSessions(visible);
        // A deep link pins the requested session before role/instance discovery.
        // Neither a recommended worker nor a newer session may replace it.
        if (anchor) {
          if (!manualSession.current) setSessionId(anchor);
          return;
        }
        if (!manualSession.current) {
          const latest = visible.find((s: Row) => s.agent === agent);
          setSessionId(latest?.id || "");
        }
      }
    },
    [scopedRequest, owner, sessionAnchor, agent, recommendedStepId],
  );
  const latestLoadSessions = useRef(loadSessions);
  latestLoadSessions.current = loadSessions;
  useEffect(() => {
    ++generation.current;
    ++listGeneration.current;
    manualSession.current = false;
    const initial = owner === initialOwner ? initialSession || "" : "";
    setSessionAnchor(initial);
    setSessionId(initial);
    setConversation(undefined);
    setSessions([]);
    setExperienceRefs([]);
    cursor.current = 0;
  }, [global, project.id, owner, initialOwner, initialSession]);
  useEffect(() => {
    let stopped = false;
    async function read() {
      try {
        await loadSessions();
      } catch (error) {
        if (!stopped) setSessionListError(String(error));
      }
    }
    void read();
    return () => {
      stopped = true;
    };
  }, [loadSessions, streamGeneration]);
  useEffect(() => {
    const current = ++generation.current;
    cursor.current = 0;
    setConversationReadError("");
    if (!sessionId) return;
    const controller = new AbortController();
    let stopped = false;
    let inFlight = false;
    let actionCursor = 0;
    let replyCursor = 0;
    let firstPage = true;
    let observedHost = hostGeneration.current;
    let observedFinish: number | null | undefined;
    let activeTurnRunning = false;
    let timer = 0;
    async function poll() {
      captureFeedback();

      if (inFlight) return;
      inFlight = true;
      try {
        if (hostGeneration.current !== observedHost) {
          observedHost = hostGeneration.current;
          actionCursor = 0;
          replyCursor = 0;
        }
        let more = true;
        while (more && !stopped) {
          const value = await scopedRequest(
            "query.session",
            {
              id: sessionId,
              cursor: cursor.current,
              action_cursor: actionCursor,
              reply_cursor: replyCursor,
              limit: 100,
              anchor_turn_id: requestedTurnId || anchoredTurn,
              events_turn_id: requestedTurnId || undefined,
              compact_completed_events: requestedTurnId ? true : undefined,
            },
            controller.signal,
          );
          if (stopped || current !== generation.current) return;
          detailGeneration.current = current;
          setConversationReadError("");
          const latestFinish =
            (value.turns as Row[]).find((turn) => turn.finished != null)
              ?.finished ?? null;
          if (observedFinish !== undefined && latestFinish !== observedFinish) {
            void latestLoadSessions.current().catch((error) => {
              if (!stopped) setSessionListError(String(error));
            });
          }
          observedFinish = latestFinish;
          activeTurnRunning = Boolean(value.active_turn);
          const actions = value.controller_actions;
          const replies = value.controller_replies;
          const incoming: Row[] = [
            ...value.events,
            ...(actions?.events || []),
            ...(replies?.events || []),
            ...interactionMessages(value.interactions || []),
          ];
          const replace = firstPage;
          firstPage = false;
          setConversation((previous) => {
            const old =
              !replace && previous?.sessionKey === sessionKey
                ? previous.events
                : [];
            const known = new Set(old.map((event) => event.id));
            const additions = incoming.filter((event) => !known.has(event.id));
            const changed = new Map<string, Row>(
              [...(actions?.events || []), ...(replies?.events || [])].map(
                (event: Row) => [event.id, event],
              ),
            );
            const existing = changed.size
              ? old.map((event) => changed.get(event.id) || event)
              : old;
            return {
              sessionKey,
              turnId: requestedTurnId,
              detail: value,
              events: additions.length ? [...existing, ...additions] : existing,
            };
          });
          actionCursor = actions?.next_cursor ?? actionCursor;
          replyCursor = replies?.next_cursor ?? replyCursor;
          cursor.current = value.next_cursor;
          more =
            value.events.length === 100 ||
            actions?.more === true ||
            replies?.more === true;
        }
      } catch (e) {
        if (!stopped && current === generation.current)
          setConversationReadError(String(e));
      } finally {
        inFlight = false;
      }
      const nextDelay = activeTurnRunning ? 500 : 1200;
      if (!stopped) timer = window.setTimeout(poll, nextDelay);
    }
    void poll();
    return () => {
      stopped = true;
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [
    sessionId,
    scopedRequest,
    captureFeedback,
    historyRefresh,
    anchoredTurn,
    requestedTurnId,
    sessionKey,
  ]);
  async function action(work: () => Promise<void>) {
    captureFeedback();

    beginFeedback();
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (e) {
      setError(permissionActionError(e));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  async function open(forceNew = false, improvementAgentRef?: string) {
    captureFeedback();

    if (!selectedOwner || (!canOpen && !improvementAgentRef)) return;
    const opening = improvementAgentRef || agent;
    if (!forceNew && recommendedExecution && opening === recommendation) {
      if (recommendedExecution.session_id) {
        setSessionId(recommendedExecution.session_id);
        return;
      }
      setError("步骤会话正在由 Workflow 调度，请稍后查看执行状态。");
      return;
    }
    if (!forceNew && detail?.session.agent === opening) {
      if (requiresContinuation) return continueDiscussion();
      composer.current?.scrollIntoView({ block: "nearest" });
      return;
    }
    manualSession.current = true;
    await action(async () => {
      const result = await command(
        "session.open",
        owner,
        selectedOwner.revision,
        {
          agent: opening,
          ...(forceNew ? { force_new: true } : {}),
        },
      );
      await loadSessions();
      if (improvementAgentRef) setAgent(improvementAgentRef);
      else if (sessionId && result.id !== sessionId) setExperienceRefs([]);
      setSessionId(result.id);
    });
  }
  function continueDiscussion(turn?: Row) {
    if (!detail || !continuationReady) return;
    if (!turn && !requiresContinuation && acceptsExperience) {
      setTurnId("");
      composer.current?.scrollIntoView({ block: "nearest" });
      return;
    }
    const source = detail.session;
    return action(async () => {
      const result = await command(
        "session.open",
        source.owner_id,
        source.revision,
        {
          agent_instance_id: continuationAgent,
          continue_from: {
            session_id: source.id,
            ...(turn ? { turn_id: turn.id, turn_revision: turn.revision } : {}),
          },
        },
      );
      if (input.trim()) {
        messageDrafts.current.set(`${project.id}:${owner}:${result.id}`, {
          input,
          revision: result.revision,
          target: result.id,
          commandId: crypto.randomUUID(),
          clientId: crypto.randomUUID(),
        });
        messageDrafts.current.delete(messageKey);
      }
      manualSession.current = true;
      setTurnId("");
      setSessionAnchor(result.id);
      setSessionId(result.id);
    });
  }

  function deleteDiscussion(turn?: Row) {
    if (!detail || !canDeleteHistory) return;
    const source = detail.session;
    const title = turn
      ? `轮次 ${shortId(turn.id)}`
      : `会话 ${shortId(source.id)}`;
    if (!window.confirm(`从角色讨论中删除${title}？`)) return;
    return action(async () => {
      await command(
        turn ? "conversation.delete_turn" : "session.delete",
        source.id,
        source.revision,
        turn ? { turn_id: turn.id, turn_revision: turn.revision } : {},
      );
      generation.current += 1;
      setTurnId("");
      if (turn) {
        refreshHistory((version) => version + 1);
      } else {
        messageDrafts.current.delete(messageKey);
        manualSession.current = false;
        setSessionId("");
        setSessionAnchor("");
        setSessions((rows) => rows.filter((row) => row.id !== source.id));
        setExperienceRefs([]);
        await loadSessions("", source.id);
      }
      onDiscussionDeleted?.(source.id, turn?.id);
    });
  }

  async function send(event: FormEvent) {
    captureFeedback();

    event.preventDefault();
    if (!detail || uploading || !input.trim()) return;
    const basis = messageDrafts.current.get(messageKey) ?? {
      input,
      revision: controller?.revision ?? detail.session.revision,
      target: controller?.id ?? sessionId,
      epoch: controller?.data.epoch,
      approvalContext: (detail.approval_context || []).map((decision: Row) => ({
        id: decision.id,
        revision: decision.revision,
      })),
      commandId: crypto.randomUUID(),
      clientId: crypto.randomUUID(),
      sent: undefined as string | undefined,
    };
    const references = acceptsExperience ? experienceRefs : [];
    const submitter = (event.nativeEvent as SubmitEvent)
      .submitter as HTMLButtonElement | null;
    const handoff = handoffTargets.find(
      (k) => submitter?.value === "handoff-" + k,
    );
    const improvement =
      !!handoff || submitter?.value === "workflow-improvement";
    if (
      improvement &&
      ((!handoff && !isImprovementSession) ||
        !references.length ||
        files.length > 0)
    )
      return;
    const fingerprint = JSON.stringify({
      input,
      files,
      references,
      improvement,
      handoff,
    });
    if (basis.sent && basis.sent !== fingerprint) {
      basis.commandId = crypto.randomUUID();
      basis.clientId = crypto.randomUUID();
    }
    basis.sent = fingerprint;
    messageDrafts.current.set(messageKey, basis);
    await action(async () => {
      if (controller) {
        const result = await command(
          "orchestration.input",
          basis.target,
          basis.revision,
          {
            epoch: basis.epoch,
            input,
            message_source: { kind: "user" },
            approval_context: basis.approvalContext || [],
          },
          basis.commandId,
        );
        setApprovalNotice(
          result.approval?.status === "approved"
            ? "已登记人工批准并处理当前结果，后续步骤由流程驱动继续执行。"
            : "",
        );
        messageDrafts.current.delete(messageKey);
        setInput("");
        await refresh();
        return;
      }
      const attachments =
        files.length && sealMaterials && !global
          ? await sealMaterials(fileOwner, files, basis.commandId)
          : files;
      const result = await command(
        "conversation.send",
        basis.target,
        basis.revision,
        {
          client_message_id: basis.clientId,
          input,
          ...(attachments.length ? { materials: attachments } : {}),
          ...(improvement ? { workflow_improvement: true } : {}),
          ...(handoff ? { improvement_handoff: handoff } : {}),
          ...(references.length
            ? {
                experience_refs: references.map((entry) => ({
                  source_project_id: entry.project_id,
                  snapshot_id: entry.snapshot_id,
                  ...(entry.excerpt ? { excerpt: entry.excerpt } : {}),
                })),
              }
            : {}),
        },
        basis.commandId,
      );
      if (
        result.effective_session_id &&
        result.effective_session_id !== sessionId
      ) {
        await loadSessions();
        setSessionId(result.effective_session_id);
      }
      messageDrafts.current.delete(messageKey);
      setInput("");
      setFilesByDraft((old) => {
        const next = { ...old };
        delete next[messageKey];
        return next;
      });
      if (result.workflow_improvement_id) {
        const id = result.workflow_improvement_id;
        const session = JSON.stringify([
          project.id,
          owner,
          result.effective_session_id || sessionId,
        ]);
        rememberedRequest(project.id, id);
        rememberedRequest(session, id);
        setSubmitted({ session, id });
      }
    });
  }
  function removeReference(entry: Row) {
    setExperienceRefs((old) =>
      old.filter(
        (row) => experienceSelectionKey(row) !== experienceSelectionKey(entry),
      ),
    );
  }
  const references = acceptsExperience && experienceRefs.length > 0 && (
    <section
      className="notice experience-references"
      aria-label="当前讨论引用的经验"
    >
      <strong>当前讨论引用的经验</strong>
      <ul>
        {experienceRefs.map((entry) => {
          const title = experienceTitle(entry);
          return (
            <li key={experienceKey(entry)}>
              <span>{displayText(title)}</span>
              <ActionButton
                disabled={busy}
                aria-label={`清除引用 ${title}`}
                onClick={() => removeReference(entry)}
              >
                清除引用
              </ActionButton>
            </li>
          );
        })}
      </ul>
      {improvementAgent &&
        experienceRefs.some((entry) => entry.project_id !== project.id) && (
          <p role="alert">
            改进反馈只接受当前项目的经验。请移除其他项目的引用。
          </p>
        )}
      {improvementAgent && !isImprovementSession && (
        <ActionButton
          disabled={busy}
          onClick={() => open(true, improvementAgent.id)}
        >
          携经验与改进 Agent 对话
        </ActionButton>
      )}
    </section>
  );
  const hasController = Boolean(controller);
  const controllerReplyName =
    detail?.agent_name ||
    catalog.find(
      (row) => row.type === "agent" && row.id === detail?.session.agent,
    )?.name;
  const controllerConversation = useMemo(
    () => hasController || events?.some(isControllerPrompt) || false,
    [events, hasController],
  );
  const conversation = useMemo(
    () =>
      conversationTimeline(
        events || [],
        controllerConversation,
        materialIndex?.records,
      ),
    [events, controllerConversation, materialIndex?.records],
  );
  const logRef = useRef<HTMLDivElement | null>(null);
  const stickLogToBottom = useRef(true);
  const timeline = conversation.filter(
    (item) =>
      !turnId ||
      (item.kind === "activity" ? item.turnId : item.event.turn_id) === turnId,
  );
  const lastTimelineItem = timeline.at(-1);
  const lastStreamSignature =
    lastTimelineItem?.kind === "message"
      ? `${timeline.length}:${lastTimelineItem.event.id}:${String(lastTimelineItem.event.content ?? "").length}:${String(lastTimelineItem.event.thinking?.content ?? "").length}`
      : `${timeline.length}:${lastTimelineItem?.events?.length ?? 0}`;
  useEffect(() => {
    stickLogToBottom.current = true;
  }, [sessionKey, turnId]);
  useEffect(() => {
    const log = logRef.current;
    if (!log) return;
    const readerHost = log.closest<HTMLElement>(".workflow-reader-content");
    const scroller: HTMLElement | null = readerHost ?? log;
    const onScroll = () => {
      stickLogToBottom.current =
        scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <=
        24;
    };
    scroller.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      scroller.removeEventListener("scroll", onScroll);
    };
  }, [detail, sessionKey, turnId]);
  useEffect(() => {
    const log = logRef.current;
    if (!stickLogToBottom.current || !log) return;
    const scroller =
      log.closest<HTMLElement>(".workflow-reader-content") ?? log;
    const frame = window.requestAnimationFrame(() => {
      if (!stickLogToBottom.current) return;
      scroller.scrollTop = scroller.scrollHeight;
    });
    return () => window.cancelAnimationFrame(frame);
  }, [lastStreamSignature, detail, sessionKey, turnId]);
  const indexedOutputs: Row[] = materialIndex?.records || [];
  const outputMaterials: Row[] = indexedOutputs.length
    ? indexedOutputs
    : executionSource.value?.record?.outputs || [];
  const lastReplyByTurn = new Map<string, string>();
  const lastItemByTurn = new Map<string, number>();
  const messagesByTurn = new Map<string, Row[]>();
  for (const [index, item] of timeline.entries()) {
    const itemTurn =
      item.kind === "activity" ? item.turnId : item.event.turn_id;
    if (itemTurn) {
      lastItemByTurn.set(itemTurn, index);
      if (item.kind === "message") {
        const messages = messagesByTurn.get(itemTurn);
        if (messages) messages.push(item.event);
        else messagesByTurn.set(itemTurn, [item.event]);
      }
    }
    if (
      item.kind !== "activity" &&
      item.event.kind === "assistant" &&
      !item.event.controller_message?.record_id &&
      !item.event.controller_message?.reply &&
      !item.event.controller_message?.action &&
      !item.event.id.startsWith("interaction:") &&
      item.event.turn_id
    ) {
      lastReplyByTurn.set(item.event.turn_id, item.event.id);
    }
  }
  const visibleTurns = new Map<string, Row>(
    detail ? detail.turns.map((turn: Row) => [turn.id, turn]) : [],
  );
  const deliveryReceipts = new Map<string, Row>(
    (detail?.delivery_receipts || []).map((receipt: Row) => [
      receipt.turn_id,
      receipt,
    ]),
  );
  const sessionPicker = (
    <>
      {" "}
      <label>
        已有会话
        <ActionSelect
          aria-label="讨论会话"
          disabled={busy}
          value={sessionId}
          onChange={(e) => {
            captureFeedback();
            manualSession.current = true;
            setExperienceRefs([]);
            onWorkflowSelection?.(e.target.value, "");
            return setSessionId(e.target.value);
          }}
        >
          {!workflowReader && <option value="">选择会话</option>}
          {sessions
            .filter(
              (s) =>
                s.same_step_history || s.id === sessionId || s.agent === agent,
            )
            .map((s) => (
              <option key={s.id} value={s.id}>
                {displayText(s.runtime_binding.installation.key.provider)} ·{" "}
                {displayText(s.agent)} ·{" "}
                {displayText(
                  discussionExecutionStatus[s.execution_status] || s.lifecycle,
                )}{" "}
                · {displayText(shortId(s.id))} · {conversationTime(s)}
              </option>
            ))}
        </ActionSelect>
      </label>
      {error && (
        <div className="error" role="alert">
          {displayText(error)}
        </div>
      )}
      {sessionListError && (
        <p className="error" role="alert">
          读取会话列表失败 · {displayText(sessionListError)}
        </p>
      )}
      {conversationReadError && (
        <p className="error" role="alert">
          读取会话失败 · {displayText(conversationReadError)}
        </p>
      )}
      {sessionId && !detail && !conversationReadError && (
        <p role="status">正在读取会话…</p>
      )}
    </>
  );
  const turnPicker = detail && (
    <label>
      <span>
        讨论轮次
        {switchingTurn && !conversationReadError && (
          <small className="muted" role="status">
            {" "}
            · 正在读取所选轮次…
          </small>
        )}
      </span>
      <ActionSelect
        aria-label="讨论轮次"
        value={requestedTurnId}
        onChange={(event) => {
          setTurnId(event.target.value);
          onWorkflowSelection?.(sessionId, event.target.value);
        }}
      >
        <option value="">全部轮次</option>
        {requestedTurnId &&
          !(detail.turns || []).some(
            (turn: Row) => turn.id === requestedTurnId,
          ) && (
            <option value={requestedTurnId}>
              定位轮次 · {displayText(requestedTurnId)}
            </option>
          )}
        {orderedTurns.map((turn) => (
          <option key={turn.id} value={turn.id}>
            {displayText(turn.id)} · {displayText(turn.status)} ·{" "}
            {conversationTime(turn)}
          </option>
        ))}
      </ActionSelect>
    </label>
  );
  const stepLinks =
    detail &&
    (workflowContext?.step_instance_id && showWorkflowReferences ? (
      <>
        <p className="muted">
          此会话绑定流程步骤；这里查看 Agent
          对话，执行记录中可查看同一轮次的冻结输入、决定和回执。
        </p>
        <WorkflowReferences
          source={{
            ...executionSource.value?.record,
            ...workflowContext,
            execution_id: workflowContext.step_instance_id,
            session_id: detail.session.id,
            turn_id: turnId || executionSource.value?.record?.turn_id,
            outputs: (executionSource.value?.record?.outputs || []).filter(
              (output: Row) => !turnId || output.turn_id === turnId,
            ),
          }}
          projectId={project.id}
          ownerId={
            detail.session.feature_id || detail.session.owner_id || project.id
          }
          current="discussion"
        />
      </>
    ) : !workflowContext?.step_instance_id ? (
      <p className="muted">
        {displayText(
          controller
            ? "团队主管编排会话：用于统筹和人类交互，不是工作步骤的执行会话。"
            : "独立角色讨论：未绑定流程步骤，因此没有对应的流程执行或步骤上下文。",
        )}
      </p>
    ) : null);
  const messages = detail && (
    <div
      ref={logRef}
      role="log"
      aria-label="讨论记录"
      className="conversation-log"
      inert={switchingTurn}
    >
      {timeline.map((item, index) => {
        const itemTurn =
          item.kind === "activity" ? item.turnId : item.event.turn_id;
        const turn =
          itemTurn && lastItemByTurn.get(itemTurn) === index
            ? visibleTurns.get(itemTurn)
            : undefined;
        const result = turn && (
          <>
            {turn.materials?.length > 0 && (
              <details open>
                <summary>本轮材料（{turn.materials.length}）</summary>
                {turn.materials.map((file: MaterialRef) => (
                  <MaterialDownload key={file.material_id} material={file} />
                ))}
              </details>
            )}
            {turn.general_experience?.length > 0 && (
              <details className="muted">
                <summary>
                  本轮已发送 {turn.general_experience.length} 条通用经验 ·
                  仅供参考
                </summary>
                <p>这些观察来自同一 Agent，未改变本项目的 Skill 或授权。</p>
                <ul>
                  {turn.general_experience.map((item: Row) => (
                    <li key={item.rsi_reference.digest}>
                      {item.summary}{" "}
                      <small>
                        v{item.rsi_reference.revision} ·{" "}
                        {item.rsi_reference.digest.slice(0, 12)}
                      </small>
                    </li>
                  ))}
                </ul>
              </details>
            )}
            {workflowContext && (
              <ConversationTurnResult
                turn={turn}
                receipt={deliveryReceipts.get(turn.id)}
                messages={messagesByTurn.get(turn.id) || []}
                projectId={project.id}
              />
            )}
          </>
        );
        if (item.kind === "activity") {
          return (
            <Fragment key={`activity:${item.events[0].id}`}>
              <ConversationTurnActivity
                kind={item.activityKind}
                turnId={item.turnId}
                events={item.events}
                projectId={global ? undefined : project.id}
                sessionId={sessionId}
                controller={controllerConversation}
                controllerReplyName={controllerReplyName}
              />
              {result}
            </Fragment>
          );
        }
        const e = item.event;
        return (
          <Fragment key={e.id}>
            <ConversationContent
              event={e}
              projectId={global ? undefined : project.id}
              sessionId={sessionId}
              controller={controllerConversation}
              controllerReplyName={controllerReplyName}
              ownerId={detail.session.owner_id || owner}
              featureId={detail.session.feature_id}
              inputMaterials={inputMaterials}
              activeTurnId={detail.active_turn?.id}
              outputs={
                lastReplyByTurn.get(e.turn_id) === e.id
                  ? outputMaterials.filter(
                      (output) =>
                        output.turn_id === e.turn_id &&
                        (!output.session_id || output.session_id === sessionId),
                    )
                  : undefined
              }
            />
            {result}
          </Fragment>
        );
      })}
    </div>
  );
  // A workflow link pins a formal session. Keep the same timeline, receipts
  // and round selector, while allowing direct replies to an active controller
  // or jumping into an independent discussion with the step's role.
  if (workflowReader) {
    const stepRoleId = roleIdentity(
      executionSource.value?.record?.responsible_role?.id ||
        composite?.role_ref,
    );
    return (
      <section className="conversation-panel" aria-label="流程会话">
        <div className="panel-heading">
          <h3>
            {displayText(
              executionSource.value?.record?.actor?.name ||
                composite?.name ||
                detail?.session.agent ||
                "会话记录",
            )}
            {controllerConversation ? " · 流程调度" : ""}
          </h3>
          {onStartRoleDiscussion && detail && !controller && (
            <ActionButton
              type="button"
              onClick={() =>
                onStartRoleDiscussion(stepRoleId, detail.session.agent)
              }
            >
              与该角色发起独立讨论
            </ActionButton>
          )}
        </div>
        <div className="workflow-session-selectors">
          {sessionPicker}
          {turnPicker}
        </div>
        {stepLinks}
        {executionSource.error && (
          <p role="alert">{displayText(executionSource.error)}</p>
        )}
        {detail &&
          !switchingTurn &&
          !timeline.length &&
          !conversationReadError && (
            <p role="status">此轮未留存可显示的消息。</p>
          )}
        {messages}
        {allowControllerInput && detail && controller && (
          <>
            <ActionForm ref={composer} onSubmit={send}>
              <MarkdownField
                label="回复团队主管"
                disabled={
                  !["active", "budget_exhausted"].includes(
                    controller.data.status,
                  )
                }
                value={input}
                onChange={(value) => {
                  captureFeedback();
                  changeInput(value);
                }}
                required
                maxLength={65536}
                rows={4}
              />
              <ActionButton
                className="primary"
                disabled={
                  busy ||
                  !input.trim() ||
                  !["active", "budget_exhausted"].includes(
                    controller.data.status,
                  )
                }
              >
                发送
              </ActionButton>
            </ActionForm>
            <p className="muted">
              消息会交给团队主管（调度者）处理。仅有一个待审批事项时，明确回复“确认”会登记为你对当前版本的批准；多个事项请到对应流程页面分别确认。
            </p>
            {detail.approval_context?.length > 0 && (
              <p role="status">
                当前待审批：
                {displayText(
                  detail.approval_context
                    .map(
                      (decision: Row) =>
                        decision.data.request.interaction?.title || "流程审批",
                    )
                    .join("、"),
                )}
              </p>
            )}
            {approvalNotice && <p role="status">{approvalNotice}</p>}
          </>
        )}
      </section>
    );
  }
  return (
    <div className="panel conversation-panel">
      <div className="panel-heading">
        <div>
          <h2>角色讨论</h2>
          <p className="muted">
            选择角色及其 Agent 开始讨论，并查看该角色积累的经验。
          </p>
        </div>
      </div>
      <div className="actions">
        {!discussionRole && !locateDiscussion && (
          <label>
            讨论范围
            <ActionSelect
              aria-label="讨论范围"
              disabled={busy}
              value={owner}
              onChange={(e) => {
                captureFeedback();
                clearSelectedSession();
                setSelectedRole("");
                setAgent("");
                setOwner(e.target.value);
              }}
            >
              <option value="global">全局 / 跨项目</option>
              {project.id !== "global" && (
                <option value={project.id}>
                  项目 · {displayText(project.title)}
                </option>
              )}
              {relatedOwners.map(({ record, label }) => (
                <option key={record.id} value={record.id}>
                  {label} · {displayText(record.title)}
                </option>
              ))}
            </ActionSelect>
          </label>
        )}
        <label>
          角色
          <ActionSelect
            aria-label="讨论角色"
            disabled={busy || !roleChoices.length}
            value={roleId}
            onChange={(e) => {
              if (e.target.value === roleId) return;
              captureFeedback();
              clearSelectedSession();
              setSelectedRole(e.target.value);
              setAgent("");
            }}
          >
            <option value="" disabled>
              请选择角色
            </option>
            {roleChoices.map((role) => (
              <option key={role.definition_id} value={role.definition_id}>
                {displayText(role.name)}
              </option>
            ))}
          </ActionSelect>
        </label>
        <label>
          Agent
          <ActionSelect
            aria-label="Agent"
            disabled={busy || !agentChoices.length}
            value={agent}
            onChange={(e) => {
              if (e.target.value === agent) return;
              captureFeedback();
              clearSelectedSession();
              setSelectedRole(roleId);
              setAgent(e.target.value);
            }}
          >
            <option value="" disabled>
              请选择 Agent
            </option>
            {agentChoices.map((row) => (
              <option key={row.id} value={row.id}>
                {displayText(row.name)} v{displayText(row.version)}
              </option>
            ))}
          </ActionSelect>
        </label>
        <div className="discussion-agent-info" aria-label="Agent信息">
          {composite && (
            <section aria-label="Agent能力">
              <h3>Agent能力</h3>
              <div className="agent-information-content">
                <p>
                  {["model_ref", "harness_ref"]
                    .map((key) => {
                      const id = displayedCapability?.[key];
                      return catalog.find((row) => row.id === id)?.name || id;
                    })
                    .filter(Boolean)
                    .join(" · ")}
                </p>
                <div className="agent-capability-lists">
                  {(
                    [
                      ["skills", "Skills"],
                      ["tools", "Tools"],
                      ["spec_refs", "Agent Specs"],
                    ] as const
                  ).map(([key, label]) => (
                    <div key={key}>
                      <strong>{displayText(label)}</strong>
                      <ul>
                        {(displayedCapability?.[key] || []).map(
                          (id: string) => (
                            <li key={id}>
                              {displayText(
                                catalog.find((row) => row.id === id)?.name ||
                                  id,
                              )}
                              <ConfigurationLink
                                href={configurationHref(
                                  catalog.find((row) => row.id === id) || {
                                    id,
                                    type:
                                      key === "skills"
                                        ? "skill"
                                        : key === "tools"
                                          ? "tool"
                                          : "spec",
                                  },
                                  global ? undefined : project.id,
                                )}
                                label={`查看 ${catalog.find((row) => row.id === id)?.name || id}`}
                              />
                              {currentBinding?.agent_configuration
                                ?.integration_lock?.unbound_reasons?.[id] && (
                                <span>
                                  {" · "}
                                  {displayText(
                                    currentBinding.agent_configuration
                                      .integration_lock.unbound_reasons[id],
                                  )}
                                </span>
                              )}
                            </li>
                          ),
                        )}
                      </ul>
                    </div>
                  ))}
                </div>
              </div>
            </section>
          )}
          {(!discussionRole || roleId === discussionRole) &&
            detail &&
            lastCompleted &&
            !detail.active_turn &&
            renderReview?.(sessionId, lastCompleted, detail.session.agent)}
          {global &&
            !active &&
            detail?.assistant_reviews?.map((item: Row) => (
              <section
                className="panel"
                aria-label="Host 操作预览"
                key={item.operation_id}
              >
                <h3>等待批准 · {item.reference}</h3>
                <p>
                  由 Host 保存，批准后将按以下参数执行。有效期至{" "}
                  {new Date(item.expires).toLocaleTimeString()}。
                </p>
                <details open>
                  <summary>目标、材料与参数</summary>
                  <pre
                    style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
                  >
                    {JSON.stringify(
                      {
                        operation_id: item.operation_id,
                        revision: item.revision,
                        request: item.review,
                        materials: item.materials ?? undefined,
                        dependencies: item.dependencies ?? undefined,
                        drafts: item.drafts,
                        release: item.release,
                        improvement: item.improvement,
                      },
                      null,
                      2,
                    )}
                  </pre>
                </details>
                <button
                  type="button"
                  disabled={!!input || busy || Date.now() >= item.expires}
                  onClick={() => changeInput("/approve " + item.operation_id)}
                >
                  填入批准指令
                </button>
                <small> 发送后生效</small>
              </section>
            ))}
          <RoleExperience
            revision={lastCompleted?.id}
            key={`${global ? "global" : project.id}:${roleId}`}
            request={request}
            projectId={global ? "global" : project.id}
            roleId={roleId}
            workItemLabel={workItemLabel}
            currentInstance={continuationAgent}
            references={experienceRefs}
            onReference={
              !acceptsExperience || busy
                ? undefined
                : (entry) => {
                    const key = experienceSelectionKey(entry);
                    setExperienceRefs((old) =>
                      old.some((row) => experienceSelectionKey(row) === key)
                        ? old.filter(
                            (row) => experienceSelectionKey(row) !== key,
                          )
                        : [...old, entry],
                    );
                  }
            }
            onDeleted={removeReference}
            onLocate={onLocateExperience}
          />
        </div>
        <ActionButton
          disabled={busy || !selectedOwner || !canOpen}
          onClick={() => open()}
        >
          开始 / 续用讨论
        </ActionButton>
        <ActionButton
          disabled={
            busy || !selectedOwner || !canOpen || (!formalOutput && !!active)
          }
          onClick={() => open(true)}
        >
          新建 Session
        </ActionButton>
      </div>
      {recommended && (
        <p className="notice">
          工作流推荐：{displayText(recommended.name)} ·{" "}
          {displayText(catalog.find((r) => r.id === recommendation)?.name)}
          。目标：
          {displayText(recommended.task_instructions)}；产物：
          {displayText(
            Object.keys(recommended.outputs || {}).join("、") || "未声明",
          )}
        </p>
      )}
      {!detail && references}
      {locateDiscussion &&
        !global &&
        detail &&
        detail.session.owner_id === project.id &&
        currentBinding?.agent_configuration?.tool_revisions?.includes(
          "builtin-tool-agent-message:1",
        ) &&
        !detail?.formal_execution && (
          <AgentMessages
            key={sessionId}
            request={request}
            project={project.id}
            session={detail.session}
            name={(ref) => catalog.find((r) => r.id === ref)?.name || ref}
            locate={locateDiscussion}
          />
        )}
      {detail?.experience_reads?.length > 0 && (
        <details>
          <summary>Agent 在本次讨论中读取的经验</summary>
          {(detail?.experience_reads || []).map((entry: Row) => (
            <p key={entry.id}>
              {displayText(
                entry.source
                  ? experienceTitle(entry.source)
                  : entry.method === "agent.experience.read"
                    ? "读取经验快照"
                    : "检索历史经验",
              )}
              {" · "}
              {displayText(
                entry.status === "succeeded"
                  ? "已读取"
                  : ["prepared", "running"].includes(entry.status)
                    ? "读取中"
                    : "读取失败",
              )}
              {displayText(
                entry.error?.message ? `：${entry.error.message}` : "",
              )}
            </p>
          ))}
        </details>
      )}
      {sessionPicker}
      {detail && (
        <>
          <section aria-label="会话与流程关联">
            <p>
              会话 ID：<code>{displayText(detail.session.id)}</code>
            </p>
            {turnPicker}
            <div className="actions">
              <ActionButton
                disabled={busy || !continuationReady}
                onClick={() => continueDiscussion()}
              >
                继续此会话
              </ActionButton>
              {selectedTurn && (
                <ActionButton
                  disabled={busy || !continuationReady}
                  onClick={() => continueDiscussion(selectedTurn)}
                >
                  从此轮次继续
                </ActionButton>
              )}
              {acceptsExperience && (
                <>
                  <ActionButton
                    disabled={busy || !canDeleteHistory}
                    onClick={() => deleteDiscussion()}
                  >
                    删除会话
                  </ActionButton>
                  {selectedTurn && (
                    <ActionButton
                      disabled={busy || !canDeleteHistory}
                      onClick={() => deleteDiscussion(selectedTurn)}
                    >
                      删除此轮次
                    </ActionButton>
                  )}
                </>
              )}
            </div>
            {requiresContinuation && (
              <p className="notice">
                此会话需要通过后继会话续聊。点击继续此会话会继承已保存的上下文。
              </p>
            )}
            {stepLinks}
          </section>
          {detail.session.predecessor &&
          detail.predecessor_available !== false ? (
            <p className="muted">
              本次讨论继承了前序上下文。
              <ActionButton
                type="button"
                onClick={() => {
                  captureFeedback();
                  manualSession.current = true;
                  return setSessionId(detail.session.predecessor);
                }}
              >
                查看前序讨论
              </ActionButton>
            </p>
          ) : null}
          {sessions
            .filter((s) => s.predecessor === sessionId)
            .map((s, index) => (
              <ActionButton
                type="button"
                key={s.id}
                onClick={() => {
                  captureFeedback();
                  manualSession.current = true;
                  return setSessionId(s.id);
                }}
              >
                查看后续讨论 {index + 1}
              </ActionButton>
            ))}
          <p className="muted">
            {displayText(currentBinding.installation.key.provider)} ·{" "}
            {displayText(
              currentBinding.model_connection?.provider ||
                currentBinding.agent_configuration?.model_provider ||
                (currentBinding.installation.key.provider === "dsh"
                  ? "deepseek"
                  : currentBinding.installation.key.provider === "pi"
                    ? "pi-deepseek"
                    : currentBinding.installation.key.provider === "claude_code"
                      ? "anthropic"
                      : "openai"),
            )}{" "}
            · {displayText(currentBinding.model)} ·{" "}
            {displayText(detail.session.lifecycle)} · 原生会话{" "}
            {displayText(detail.session.external_session || "尚未启动")}
          </p>
          {currentBinding.model_connection && (
            <p className="muted">
              模型地址{" "}
              <code>
                {displayText(currentBinding.model_connection.endpoint)}
              </code>{" "}
              · 容器地址{" "}
              <code>
                {displayText(currentBinding.model_connection.worker_endpoint)}
              </code>
            </p>
          )}
          <details>
            <summary>本次会话的冻结权限</summary>
            {detail.permission_status ? (
              <div>
                <p>
                  权限状态：
                  {displayText(
                    (
                      {
                        adopted: "已采用当前绑定",
                        pending: "当前工作结束后切换",
                        ready_to_switch: "下一轮将切换到新绑定",
                        unconfigured: "目标权限未就绪",
                        needs_reconciliation:
                          "原会话尚未停止，暂时无法切换权限",
                      } as Record<string, string>
                    )[detail.permission_status.status] ||
                      detail.permission_status.status,
                  )}
                </p>
                {detail.permission_status.reason ? (
                  <p role="alert">
                    {displayText(detail.permission_status.reason)}
                  </p>
                ) : null}
                {detail.permission_status.pending_command ? (
                  <ActionButton
                    disabled={busy}
                    onClick={() => {
                      captureFeedback();
                      return action(async () => {
                        const result = await scopedRequest(
                          "conversation.send",
                          detail.permission_status.pending_command,
                        );
                        await loadSessions();
                        setSessionId(result.effective_session_id || sessionId);
                        setInput("");
                      });
                    }}
                  >
                    恢复权限切换与原输入
                  </ActionButton>
                ) : null}
              </div>
            ) : null}
            {currentBinding.permissions ? (
              <ReadableValue value={currentBinding.permissions} />
            ) : (
              <p>
                当前会话缺少版本化 Permission
                快照；继续使用原运行锁，执行保证以历史回执为准。
              </p>
            )}
          </details>
          {!global && !controllerConversation && (
            <ExecutionTaskDetails
              key={detail.session.id}
              request={request}
              projectId={project.id}
              turns={detail.turns || []}
            />
          )}
          {detail.executions
            .filter((e: Row) => e.status === "cleanup_failed")
            .map((e: Row) => (
              <p key={e.id} className="notice">
                执行实例 {displayText(e.id)} 已停止，清理失败。
                <ActionButton
                  disabled={
                    busy ||
                    (domain?.isolated &&
                      !domain.canRequest?.("execution.retry_cleanup"))
                  }
                  onClick={() => {
                    captureFeedback();
                    return action(async () => {
                      await command("execution.retry_cleanup", e.id, undefined);
                    });
                  }}
                >
                  重试清理
                </ActionButton>
              </p>
            ))}
          {detail.session.predecessor && (
            <p>
              继承自 {displayText(detail.session.predecessor)}，上下文快照{" "}
              {displayText(detail.session.snapshot_id)}
            </p>
          )}
          {references}
          {messages}
          {active && (
            <p role="status">
              当前轮次：{displayText(active.status)} · 输入
              {displayText(active.consumed ? "已消费" : "尚未确认消费")}{" "}
              <ActionButton
                disabled={busy}
                onClick={() => {
                  captureFeedback();
                  return action(async () => {
                    await command(
                      "conversation.cancel",
                      active.id,
                      active.revision,
                    );
                  });
                }}
              >
                停止当前轮次
              </ActionButton>
            </p>
          )}
          {detail.interactions
            .filter((i: Row) => i.status === "pending")
            .map((i: Row) => (
              <div className="notice" key={`${i.id}:${i.revision}`}>
                <h3>
                  {displayText(
                    i.kind === "tool_approval"
                      ? "运行时工具审批"
                      : "Agent 澄清问题",
                  )}
                </h3>
                <p>{displayText(i.reason)}</p>
                {i.tool && <pre>{displayText(i.tool)}</pre>}
                {i.kind === "agent_question" && (
                  <InteractionQuestions
                    interaction={i}
                    projectId={fileOwner}
                    purpose={purpose}
                    onAnswer={async (answer, materials) => {
                      await command("interaction.answer", i.id, i.revision, {
                        session_id: sessionId,
                        turn_id: i.turn_id,
                        answer,
                        ...(materials?.length ? { materials } : {}),
                      });
                    }}
                  />
                )}
                {i.kind === "tool_approval" && (
                  <div className="actions">
                    {["allowed_once", "rejected", "cancelled"].map(
                      (decision) => (
                        <ActionButton
                          key={decision}
                          disabled={busy}
                          onClick={() => {
                            captureFeedback();
                            return action(async () => {
                              await command(
                                "interaction.answer",
                                i.id,
                                i.revision,
                                {
                                  session_id: sessionId,
                                  turn_id: i.turn_id,
                                  answer: {
                                    kind: "tool_approval",
                                    outcome: decision,
                                  },
                                },
                              );
                            });
                          }}
                        >
                          {displayText(
                            (
                              {
                                allowed_once: "仅允许本次",
                                rejected: "拒绝",
                                cancelled: "取消",
                              } as Row
                            )[decision],
                          )}
                        </ActionButton>
                      ),
                    )}
                  </div>
                )}
              </div>
            ))}
          <ActionForm ref={composer} onSubmit={send}>
            <MarkdownField
              label="讨论输入"
              disabled={formalOutput && !controller}
              value={input}
              onChange={(value) => {
                captureFeedback();
                changeInput(value);
              }}
              required
              maxLength={65536}
              rows={5}
            />
            {acceptsExperience && sessionId && (
              <MaterialPicker
                key={messageKey}
                projectId={fileOwner}
                purpose={purpose}
                label="添加讨论材料"
                accept={sealMaterials && !global ? "" : undefined}
                paged={!!sealMaterials && !global}
                disabled={busy || !!active || requiresContinuation}
                value={files}
                onChange={(next) =>
                  setFilesByDraft((old) => ({ ...old, [messageKey]: next }))
                }
                onBusyChange={(v) => {
                  if (v) changeInput(input);
                  setUploadDraft((prev) =>
                    v ? messageKey : prev === messageKey ? "" : prev,
                  );
                }}
              />
            )}
            <ActionButton
              className="primary"
              disabled={
                busy ||
                uploading ||
                (controller
                  ? !["active", "budget_exhausted"].includes(
                      controller.data.status,
                    )
                  : formalOutput || !!active || requiresContinuation)
              }
            >
              发送
            </ActionButton>
            {acceptsExperience &&
              experienceRefs.length > 0 &&
              handoffTargets.map((kind) => (
                <ActionButton
                  key={kind}
                  value={"handoff-" + kind}
                  disabled={
                    busy ||
                    uploading ||
                    files.length > 0 ||
                    !!active ||
                    requiresContinuation ||
                    experienceRefs.length > 5 ||
                    experienceRefs.some(
                      (entry) =>
                        entry.project_id !== project.id ||
                        entry.agent_revision_id !== detail?.session.agent,
                    )
                  }
                >
                  {kind === "workflow" ? "转交主管改进流程" : "转交平台负责人"}
                </ActionButton>
              ))}
            {isImprovementSession && experienceRefs.length > 0 && (
              <ActionButton
                value="workflow-improvement"
                disabled={
                  busy ||
                  uploading ||
                  files.length > 0 ||
                  !!active ||
                  requiresContinuation ||
                  experienceRefs.length > 5 ||
                  experienceRefs.some(
                    (entry) => entry.project_id !== project.id,
                  )
                }
              >
                发送为{improvementSubject}改进反馈
              </ActionButton>
            )}
          </ActionForm>
          {canReadImprovement && improvementReceipt && (
            <details key={improvementReceipt} className="improvement-panel">
              <summary>已登记改进反馈 · 查看请求详情</summary>
              <ImprovementReceipt
                request={request}
                projectId={project.id}
                id={improvementReceipt}
                streamGeneration={streamGeneration}
                onLocateExperience={onLocateExperience}
              />
            </details>
          )}
          {controller && (
            <p className="muted">
              消息会交给流程经理处理。仅有一个待审批事项时，明确回复“确认”会登记为你对当前版本的批准；多个事项请到对应流程页面分别确认。
            </p>
          )}
          {controller && detail.approval_context?.length > 0 && (
            <p role="status">
              当前待审批：
              {displayText(
                detail.approval_context
                  .map(
                    (decision: Row) =>
                      decision.data.request.interaction?.title || "流程审批",
                  )
                  .join("、"),
              )}
            </p>
          )}
          {controller && approvalNotice && (
            <p role="status">{approvalNotice}</p>
          )}
          {formalOutput && !controller && (
            <p className="muted">
              该会话用于正式执行或校验。请在对应流程步骤查看模型结论并人工确认。
              {formalWorkflowHref && (
                <a href={formalWorkflowHref}>返回当前工作流</a>
              )}
            </p>
          )}
          <details
            hidden={
              global ||
              formalOutput ||
              (domain?.isolated && !domain.canRequest?.("proposal.create"))
            }
          >
            <summary>结构化提案与采纳</summary>
            <p className="muted">
              选择已配置的交付类型并保存结构化材料。采纳会校验来源轮次、目标版本和内容结构。
            </p>
            <textarea
              aria-label="结构化提案 JSON"
              value={proposalJson}
              onChange={(e) => {
                captureFeedback();
                return setProposalJson(e.target.value);
              }}
              placeholder={
                '{"delivery_ref":"交付类型修订 ID","title":"标题","value":"材料正文","input_refs":[]}'
              }
            />
            <div className="actions">
              <ActionButton
                disabled={busy || !lastCompleted}
                onClick={() => {
                  if (!lastCompleted) return;
                  captureFeedback();
                  return action(async () => {
                    await command("proposal.extract", undefined, undefined, {
                      turn_id: lastCompleted.id,
                      target: owner,
                    });
                  });
                }}
              >
                从完成的回答提取
              </ActionButton>
              <ActionButton
                disabled={busy || !lastCompleted || !proposalJson.trim()}
                onClick={() => {
                  if (!lastCompleted) return;
                  captureFeedback();
                  return action(async () => {
                    await command(
                      editing ? "proposal.revise" : "proposal.create",
                      editing?.id,
                      editing?.revision,
                      {
                        turn_id: lastCompleted.id,
                        target: owner,
                        content: JSON.parse(proposalJson),
                      },
                    );
                    setEditing(undefined);
                    setProposalJson("");
                  });
                }}
              >
                {displayText(editing ? "保存草稿的新修订" : "保存编辑后的提案")}
              </ActionButton>
            </div>
            {detail.proposals.map((p: Row) => (
              <article key={p.id}>
                <h3>
                  {displayText(p.content.title)} · {displayText(p.status)}
                </h3>
                <p className="muted">
                  目标版本 {displayText(p.expected_revision)} · 输入修订{" "}
                  {displayText(p.dependencies.join(", ") || "无")} · 来源 Turn{" "}
                  {displayText(p.turn_id)}
                </p>
                {p.supersedes && (
                  <details>
                    <summary>查看修订前内容</summary>
                    <pre>
                      {displayText(
                        JSON.stringify(
                          detail.proposals.find(
                            (v: Row) => v.id === p.supersedes,
                          )?.content || { id: p.supersedes },
                          null,
                          2,
                        ),
                      )}
                    </pre>
                  </details>
                )}
                <pre>{displayText(JSON.stringify(p.content, null, 2))}</pre>
                <div className="actions">
                  <ActionButton
                    disabled={busy || p.status !== "draft"}
                    onClick={() => {
                      captureFeedback();

                      setEditing({ id: p.id, revision: p.revision });
                      setProposalJson(JSON.stringify(p.content, null, 2));
                    }}
                  >
                    编辑为新修订
                  </ActionButton>
                  <ActionButton
                    disabled={busy || p.status !== "draft"}
                    onClick={() => {
                      captureFeedback();
                      return action(async () => {
                        await command("proposal.adopt", p.id, p.revision);
                        await refresh();
                      });
                    }}
                  >
                    采纳
                  </ActionButton>
                  <ActionButton
                    disabled={busy || p.status !== "draft"}
                    onClick={() => {
                      captureFeedback();
                      return action(async () => {
                        await command("proposal.reject", p.id, p.revision);
                      });
                    }}
                  >
                    拒绝
                  </ActionButton>
                </div>
              </article>
            ))}
          </details>
        </>
      )}
    </div>
  );
}
