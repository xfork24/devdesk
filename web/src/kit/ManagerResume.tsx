import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";
import type { Request, Row } from "../sdk/rpc-types";

export type ResumeRuntime = "project" | "frozen";

function runtimeLabel(choice?: Row | null) {
  if (!choice) return "未记录";
  return `${choice.model_name || choice.model_ref} · ${choice.harness_name || choice.harness_ref}`;
}

function configurationLabel(reference?: string | null) {
  return reference ? `项目配置 ${reference}` : "启动时的配置";
}

/** What a resumed run would use, role by role, and what it really used so far. */
function RuntimeComparison({ view }: { view: Row }) {
  const roles: Row[] = view.roles || [];
  const changed = roles.filter((role) => role.changed);
  const sessions: Row[] = view.sessions || [];
  return (
    <>
      <table>
        <thead>
          <tr>
            <th scope="col">岗位</th>
            <th scope="col">原模型与 Harness</th>
            <th scope="col">项目当前配置</th>
          </tr>
        </thead>
        <tbody>
          {changed.map((role) => (
            <tr key={role.role_ref}>
              <th scope="row">
                {displayText(role.role_name || role.role_ref)}
                {role.orchestrator && "（团队主管）"}
              </th>
              <td>{runtimeLabel(role.from)}</td>
              <td>
                {role.problem
                  ? `无法解析：${role.problem}`
                  : runtimeLabel(role.to)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {roles.length > changed.length && (
        <p className="muted">
          另外 {roles.length - changed.length} 个岗位的模型不变。
        </p>
      )}
      {sessions.length > 0 && (
        <details>
          <summary>各会话实际使用的模型</summary>
          <ul>
            {sessions.map((row) => (
              <li key={`${row.session_id}:${row.execution_id || ""}`}>
                {displayText(row.name)}：{runtimeLabel(row)}。计划版本{" "}
                {row.source?.plan_revision_id}，
                {configurationLabel(row.source?.configuration_ref)}
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}

function WaitingList({ items }: { items: Row[] }) {
  if (!items.length) return null;
  return (
    <ul>
      {items.map((item, index) => (
        <li key={item.execution_id || `${item.kind}:${index}`}>
          {displayText(item.name)}：{item.reason}
        </li>
      ))}
    </ul>
  );
}

/**
 * Resumes a manager. When the project has saved another model or Harness since the run
 * was frozen, the person sees the difference first and chooses which one to go on with.
 */
export function ManagerResume({
  projectId,
  controllerId,
  request,
  busy,
  label = "恢复团队主管",
  onResume,
}: {
  projectId: string;
  controllerId: string;
  request: Request;
  busy: boolean;
  label?: string;
  onResume: (runtime: ResumeRuntime) => void | Promise<void>;
}) {
  const [view, setView] = useState<Row>();
  const [reading, setReading] = useState(false);
  const [error, setError] = useState("");
  const disabled = busy || reading;

  async function open() {
    setReading(true);
    setError("");
    try {
      const next = await request(
        "query.orchestration",
        { project_id: projectId, id: controllerId, view: "runtime" },
        { fresh: true },
      );
      if (next.changed) setView(next);
      else await onResume("project");
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setReading(false);
    }
  }
  async function choose(runtime: ResumeRuntime) {
    await onResume(runtime);
    setView(undefined);
  }

  const refusals: Row[] = view?.refusals || [];
  const waiting: Row[] = view?.waiting_for || [];
  return (
    <>
      <ActionButton
        type="button"
        disabled={disabled || Boolean(view)}
        onClick={() => void open()}
      >
        {label}
      </ActionButton>
      {error && <p role="alert">{error}</p>}
      {view && (
        <section
          className="panel"
          role="group"
          aria-label="选择恢复后使用的模型"
        >
          <h4>项目配置已改变，选择恢复后使用的模型</h4>
          <p className="muted">
            当前计划 {view.plan?.plan_revision_id || "尚未建立"} 使用
            {configurationLabel(view.plan?.configuration_ref)}
            {view.plan?.temporary && "，并有仅对本流程生效的临时覆盖"}
            。项目当前保存的是配置 {view.project_configuration?.id}。
            岗位、技能、权限、输入和已签决定都不变。
            {view.plan?.temporary && "按项目配置恢复会替换这次临时覆盖。"}
          </p>
          <RuntimeComparison view={view} />
          {refusals.length > 0 && (
            <div role="alert">
              <p>现在不能按项目当前配置恢复：</p>
              <WaitingList items={refusals} />
            </div>
          )}
          {!refusals.length && waiting.length > 0 && (
            <div role="status">
              <p>选择项目配置后，会等下面的工作到安全点再切换，不设时限：</p>
              <WaitingList items={waiting} />
            </div>
          )}
          <div className="actions">
            <ActionButton
              type="button"
              disabled={disabled || refusals.length > 0}
              onClick={() => void choose("project")}
            >
              按项目当前配置恢复
            </ActionButton>
            <ActionButton
              type="button"
              disabled={disabled}
              onClick={() => void choose("frozen")}
            >
              保持原模型恢复
            </ActionButton>
            <ActionButton
              type="button"
              disabled={disabled}
              onClick={() => setView(undefined)}
            >
              取消
            </ActionButton>
          </div>
        </section>
      )}
    </>
  );
}
