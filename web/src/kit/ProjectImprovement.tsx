import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { DiagnosisSettings } from "./DiagnosisSettings";
import { AgentLessons } from "./AgentLessons";
import { rememberedRequest } from "./experience-reference";
import { AllFindings, WaitingFindings } from "./ImprovementFindings";
import { ImprovementPolicyEditor } from "./ImprovementPolicyEditor";
import { ImprovementQueue } from "./ImprovementQueue";
import { ImprovementReceipt } from "./ImprovementReceipt";
import { ImprovementSharing } from "./ImprovementSharing";
import {
  useImprovementPreferences,
  type ImprovementPreferences,
} from "./improvement-preferences";
import { useImprovementPolicies, useReading } from "./reading-state";
import { ImprovementCoverage } from "./ImprovementCoverage";
import { SourceRepairGrant } from "./SourceRepairGrant";
import "./improvement.css";

interface PageProps {
  settingsOnly?: boolean;
  /** Set where the request reaches the projects of every package. */
  crossProject?: boolean;
  /** The finding a link leads to. */
  focus?: string;
  request: Request;
  projectId: string;
}

export function ProjectImprovement({
  request,
  projectId,
  ...options
}: PageProps) {
  return (
    <ProjectView
      {...options}
      key={projectId}
      request={request}
      projectId={projectId}
    />
  );
}

function RepairProject({
  request,
  projectId,
  preferences,
}: PageProps & { preferences: ImprovementPreferences }) {
  const [offset, setOffset] = useState(0);
  const chosen: string = preferences.data?.repair_project || "";
  const directory = useReading(request, "query.project_directory", {
    limit: 100,
    project_offset: offset,
  });
  const receiver = useReading(
    request,
    "query.workflow_improvement",
    { project_id: chosen, view: "receiver" },
    Boolean(chosen),
  );
  const projects: Row[] = directory.value?.projects || [];
  const total: number = directory.value?.total_projects || 0;
  return (
    <div className="improvement-receiver">
      <div className="actions">
        <label>
          平台和流程问题交给
          <select
            value={chosen}
            disabled={preferences.busy || !preferences.data}
            onChange={(event) =>
              void preferences.save({ repair_project: event.target.value })
            }
          >
            <option value="">暂不转交</option>
            {chosen && !projects.some((row) => row.id === chosen) && (
              <option value={chosen}>已选项目 {chosen}</option>
            )}
            {projects.map((row) => (
              <option key={row.id} value={row.id}>
                {row.title || row.id}
                {row.id === projectId && "（本项目）"}
              </option>
            ))}
          </select>
        </label>
        {total > 100 && (
          <ActionButton
            type="button"
            onClick={() => setOffset(offset + 100 < total ? offset + 100 : 0)}
          >
            {offset + 100 < total ? "更多项目" : "回到最前"}
          </ActionButton>
        )}
      </div>
      {directory.error && <p role="alert">{directory.error}</p>}
      {receiver.value?.authorized_selection_ref &&
        receiver.value.selection_ref !==
          receiver.value.authorized_selection_ref &&
        receiver.value.selection_ref && (
          <p role="status">
            接收项目已从配置{" "}
            {String(receiver.value.authorized_selection_ref).split(":").pop()}{" "}
            切换为 {String(receiver.value.selection_ref).split(":").pop()}
            。下次确认转交时将按新配置授权。
          </p>
        )}
      {receiver.error && <p role="alert">{receiver.error}</p>}
      {receiver.value?.reason && (
        <p role="alert">该项目还不能接收：{receiver.value.reason}</p>
      )}
      <p className="muted">
        选择存放平台源码的项目。接收所需的设置由平台自动填写，跨项目转交仍由您确认。
      </p>
    </div>
  );
}

/** Strategies that compare an old and a new method, kept for people who write them. */
function Strategies({
  request,
  projectId,
  revision,
  reload,
}: PageProps & { revision: number; reload: () => void }) {
  const [name, setName] = useState("default");
  const directory = useImprovementPolicies(request, projectId, true, revision);
  const policy = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, policy_id: name },
    true,
    revision,
  );
  const names = [
    ...new Set(["default", ...directory.items.map((r) => r.policy_id), name]),
  ];
  const state = policy.value?.data
    ? policy.value.data.enabled
      ? "已启用"
      : "已停用"
    : "未配置";
  return (
    <section aria-label="对比试验策略">
      <h3>对比试验策略与个人工作方法</h3>
      <p className="muted">
        用固定用例比较新旧流程、Skill 或某个 Agent
        的工作方法。已启用策略按其授权决定是否需要人工批准。
      </p>
      {directory.error && <p role="alert">{directory.error}</p>}
      <div className="actions">
        <label>
          策略
          <select value={name} onChange={(e) => setName(e.target.value)}>
            {names.map((id) => (
              <option key={id} value={id}>
                {id === "default" ? "默认策略" : id}
              </option>
            ))}
          </select>
        </label>
        <ActionButton type="button" disabled={policy.loading} onClick={reload}>
          刷新策略
        </ActionButton>
      </div>
      <details>
        <summary>新建策略</summary>
        <ActionForm
          className="actions"
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            setName(String(form.get("policy_id")));
          }}
        >
          <label>
            策略名称
            <input required name="policy_id" pattern="[a-zA-Z0-9._\-]{1,64}" />
          </label>
          <ActionButton type="submit">打开策略</ActionButton>
        </ActionForm>
      </details>
      {policy.error && (
        <p role="alert">{policy.error} 请核对项目读取授权后刷新。</p>
      )}
      {policy.loading && <p role="status">正在读取改进策略…</p>}
      {policy.value && (
        <>
          <p role="status">
            {state} · 策略版本 {policy.value.revision}
          </p>
          <ImprovementPolicyEditor
            key={name + ":" + policy.value.revision}
            request={request}
            projectId={projectId}
            current={{ ...policy.value, policy_id: name }}
            reload={reload}
          />
        </>
      )}
    </section>
  );
}

function ProjectView({
  request,
  projectId,
  settingsOnly,
  crossProject,
  focus,
}: PageProps) {
  const [revision, refresh] = useState(0);
  const reload = () => refresh((n) => n + 1);
  const [advanced, setAdvanced] = useState(false);
  const [id, setId] = useState(() => rememberedRequest(projectId));
  const isolated = useContext(DomainProvider)?.isolated;
  const preferences = useImprovementPreferences(
    request,
    projectId,
    revision,
    reload,
  );
  const domain = useContext(DomainProvider);
  const queue = (
    <ImprovementQueue
      includeDiagnoses
      request={request}
      projectId={projectId}
      open={setId}
      revision={revision}
    />
  );
  const chooser = !isolated && preferences.allowed && (
    <RepairProject
      request={request}
      projectId={projectId}
      preferences={preferences}
    />
  );
  const findings = {
    request,
    projectId,
    revision,
    onChange: reload,
    allowed: preferences.allowed,
    crossProject,
    target: String(preferences.data?.repair_project || ""),
  };
  return (
    <section className="panel improvement-panel" aria-label="项目改进">
      <div className="panel-heading">
        <h2>{settingsOnly ? "系统改进配置" : "项目改进"}</h2>
        {!domain && (
          <a
            href={`/?${new URLSearchParams({ view: "operations", project_id: projectId, work_kind: "improvement" })}`}
          >
            查看系统改进
          </a>
        )}
        {settingsOnly && (
          <ActionButton
            onClick={() => domain?.route.push({ tab: "improvement" })}
          >
            查看系统改进
          </ActionButton>
        )}
        <DiagnosisSettings {...preferences} />
      </div>
      {preferences.error && <p role="alert">{preferences.error}</p>}
      {!settingsOnly && <WaitingFindings {...findings} focus={focus} />}
      {chooser}
      <ImprovementCoverage
        allowed={Boolean(preferences.allowed)}
        reload={reload}
        request={request}
        projectId={projectId}
        revision={revision}
      />
      <SourceRepairGrant
        request={request}
        projectId={projectId}
        preferences={preferences}
        revision={revision}
        reload={reload}
      />
      {!settingsOnly && (
        <AgentLessons
          request={request}
          projectId={projectId}
          revision={revision}
        />
      )}
      {!settingsOnly && id && (
        <section aria-label="改进回执">
          <ImprovementReceipt
            key={id}
            request={request}
            projectId={projectId}
            id={id}
          />
          <ActionButton type="button" onClick={() => setId("")}>
            收起回执
          </ActionButton>
        </section>
      )}
      {!settingsOnly && <AllFindings {...findings} />}
      <details onToggle={(event) => setAdvanced(event.currentTarget.open)}>
        <summary>高级</summary>
        {advanced && (
          <div className="improvement-advanced">
            <ImprovementSharing preferences={preferences} />
            {!settingsOnly && queue}
            <Strategies
              request={request}
              projectId={projectId}
              revision={revision}
              reload={reload}
            />
            <ActionForm
              className="actions"
              onSubmit={(event) => {
                event.preventDefault();
                const form = new FormData(event.currentTarget);
                const requestId = String(form.get("request")).trim();
                if (settingsOnly)
                  domain?.route.push({
                    tab: "improvement",
                    rsi_page: "requests",
                    rsi_request: requestId,
                    rsi_run: null,
                    rsi_finding: null,
                  });
                else setId(requestId);
              }}
            >
              <label>
                改进请求 ID
                <input name="request" key={id} required defaultValue={id} />
              </label>
              <ActionButton type="submit">打开请求</ActionButton>
            </ActionForm>
          </div>
        )}
      </details>
    </section>
  );
}
