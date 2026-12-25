import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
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
import "./improvement.css";

interface PageProps {
  request: Request;
  projectId: string;
}

export function ProjectImprovement({ request, projectId }: PageProps) {
  return (
    <ProjectView key={projectId} request={request} projectId={projectId} />
  );
}

function Switches({
  data,
  diagnosis,
  busy,
  allowed,
  save,
}: ImprovementPreferences) {
  const [draft, setDraft] = useState<string>();
  const pair = (item: Row) =>
    JSON.stringify({
      harness_ref: item.harness_ref,
      model_ref: item.model_ref,
    });
  const label = (item: Row) =>
    [item.harness_ref, item.model_ref]
      .map((id: string) =>
        id?.replace(/^builtin-(model|harness)-/, "").replace(/:\d+$/, ""),
      )
      .join(" / ");

  if (!data) return null;
  return (
    <div className="improvement-switches">
      <label className="improvement-check">
        <input
          type="checkbox"
          checked={Boolean(data.observe)}
          disabled={busy || !allowed}
          onChange={(event) => void save({ observe: event.target.checked })}
        />
        自动发现问题
      </label>
      <label className="improvement-check">
        <input
          type="checkbox"
          checked={Boolean(data.observe && data.diagnose)}
          disabled={busy || !allowed || !data.observe}
          onChange={(event) => void save({ diagnose: event.target.checked })}
        />
        自动诊断问题
      </label>
      {diagnosis && data.observe && data.diagnose && (
        <div>
          <label>
            只读诊断的运行环境
            <select
              disabled={busy || !allowed}
              value={
                draft ??
                (data.diagnosis_runtime ? pair(data.diagnosis_runtime) : "")
              }
              onChange={(event) => setDraft(event.target.value)}
            >
              <option value="">跟随项目主管</option>
              {(diagnosis.options ?? []).map((item: Row) => (
                <option key={pair(item)} value={pair(item)}>
                  {label(item)}
                </option>
              ))}
              {data.diagnosis_runtime &&
                !(diagnosis.options ?? []).some(
                  (item: Row) => pair(item) === pair(data.diagnosis_runtime),
                ) && (
                  <option disabled value={pair(data.diagnosis_runtime)}>
                    原组合不可用
                  </option>
                )}
            </select>
          </label>
          {draft !== undefined && (
            <button
              type="button"
              disabled={busy || !allowed}
              onClick={async () => {
                if (
                  await save({
                    diagnosis_runtime: draft ? JSON.parse(draft) : undefined,
                  })
                )
                  setDraft(undefined);
              }}
            >
              保存诊断设置
            </button>
          )}
          <p>
            {diagnosis.blocked ||
              "当前使用 " + label(diagnosis) + "，仅允许只读诊断。"}
          </p>
        </div>
      )}
    </div>
  );
}

/** Chooses the project that repairs platform and process findings, in the workbench only. */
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
      {receiver.error && <p role="alert">{receiver.error}</p>}
      {receiver.value?.reason && (
        <p role="alert">该项目还不能接收：{receiver.value.reason}</p>
      )}
      <p className="muted">
        选择存放平台源码的项目。接收所需的设置由平台自动填写，每次转交仍由您确认。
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
        的工作方法，验收通过才采用。日常使用不需要配置。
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

function ProjectView({ request, projectId }: PageProps) {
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
  const team = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "team" },
    true,
    revision,
  );
  // Work under way, or a decision that waits, belongs in sight. History does not.
  const underWay = ((team.value?.items || []) as Row[]).some(
    (row) => row.status !== "finished",
  );
  const queue = (
    <ImprovementQueue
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
    target: String(preferences.data?.repair_project || ""),
  };
  return (
    <section className="panel improvement-panel" aria-label="项目改进">
      <div className="panel-heading">
        <h2>项目改进</h2>
        <Switches {...preferences} />
      </div>
      {preferences.error && <p role="alert">{preferences.error}</p>}
      <WaitingFindings {...findings} />
      {chooser}
      <AgentLessons
        request={request}
        projectId={projectId}
        revision={revision}
      />
      {underWay && queue}
      {id && (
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
      <AllFindings {...findings} />
      <details onToggle={(event) => setAdvanced(event.currentTarget.open)}>
        <summary>高级</summary>
        {advanced && (
          <div className="improvement-advanced">
            <ImprovementSharing preferences={preferences} />
            {!underWay && queue}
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
                setId(String(form.get("request")).trim());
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
