import { useContext, useState } from "react";
import { DomainProvider } from "../sdk/context";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const lanes = { platform: "平台", workflow: "流程", skill: "Agent 技能" };

export function ImprovementCoverage({
  request,
  projectId,
  revision,
  allowed,
  reload,
}: {
  request: Request;
  projectId: string;
  revision: number;
  allowed: boolean;
  reload: () => void;
}) {
  const domain = useContext(DomainProvider);
  const canConfigure =
    allowed &&
    (!domain?.isolated ||
      domain.canRequest?.("workflow.improvement.configure"));
  const [open, setOpen] = useState(false);
  const { value, error, loading, retry } = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "coverage" },
    open,
    revision,
  );
  const grants: Row[] = value?.grants ?? [];
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>三类改进的授权与验证范围</summary>
      {open && (
        <>
          {error && <p role="alert">{error}</p>}
          {loading && <p role="status">正在核对项目配置…</p>}
          {value && (
            <>
              <p>
                当前入口 {value.root_workflow_refs?.join("、") || "未配置"}
                。这里只核对已保存的策略。模型、发布服务和实际效果仍须在运行中验证。
              </p>
              {Object.entries(lanes).map(([key, name]) => {
                const rows = grants.filter((r) => r.asset === key);
                return (
                  <section key={key} aria-label={name + "改进范围"}>
                    <h4>{name}</h4>
                    {key === "skill" &&
                      canConfigure &&
                      !rows.some((r) => r.sampling) && (
                        <BusinessApproval
                          key={value.selection_ref}
                          request={request}
                          project={projectId}
                          coverage={value}
                          reload={reload}
                        />
                      )}
                    {!rows.length && <p>未登记本类改进策略</p>}
                    {rows.map((r) => (
                      <div key={r.policy_id}>
                        <p>
                          <strong>{r.policy_id}</strong> · 修订 {r.revision} ·{" "}
                          {r.root} {r.step && " / " + r.step}
                        </p>
                        <p>
                          {r.reason || "策略校验通过"} ·{" "}
                          {r.sampling
                            ? `自动取样，${r.sampling.original ? "已保留首败" : "等待原例"}，${r.sampling.passed} 个通过任务`
                            : `${r.case_count} 个验证输入`}
                          {r.requires_decision ? " · 采用前须审批" : ""}
                        </p>
                        {r.evaluation_flow && (
                          <p>评价流程 {r.evaluation_flow}</p>
                        )}
                      </div>
                    ))}
                  </section>
                );
              })}
            </>
          )}
          <button type="button" onClick={retry} disabled={loading}>
            重新核对
          </button>
        </>
      )}
    </details>
  );
}

function BusinessApproval({
  request,
  project,
  coverage,
  reload,
}: {
  request: Request;
  project: string;
  coverage: Row;
  reload: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const roles: Row[] = coverage.roles ?? [];
  const ready = roles.filter(
    (role) =>
      !role.retired &&
      role.steps.filter((step: Row) => step.package_trial).length === 1,
  );
  if (!ready.length) return null;
  return (
    <>
      {ready.map((role) => {
        const step = role.steps.find((item: Row) => item.package_trial);
        return (
          <details key={role.agent_ref}>
            <summary>授权 {role.role} 从业务回执学习</summary>
            <p>
              {role.agent} · {step.workflow_ref} · {step.name} →{" "}
              {step.package_trial.step}
            </p>
            <p>
              仅使用本项目未来的独立验证回执。保留首败，另选两个留出和两个通过任务。每侧重复三次，共
              30 次。独立评审后仍需批准采用，其他项目和已启动的工作不变。
            </p>
            <ActionForm
              className="form-grid"
              onSubmit={async (event) => {
                event.preventDefault();
                if (busy) return;
                const fields = new FormData(event.currentTarget);
                setError("");
                setBusy(true);
                try {
                  await request("workflow.improvement.configure", {
                    project_id: project,
                    target: project,
                    command_id: crypto.randomUUID(),
                    expected_revision: 0,
                    payload: {
                      preset: "business",
                      selection_ref: coverage.selection_ref,
                      agent_ref: role.agent_ref,
                      reviewer_ref: fields.get("reviewer"),
                      max_tokens: Number(fields.get("tokens")),
                      max_elapsed_ms: Number(fields.get("minutes")) * 60000,
                    },
                  });
                  reload();
                } catch (e) {
                  setError(String(e));
                } finally {
                  setBusy(false);
                }
              }}
            >
              <label>
                独立评审岗位
                <ActionSelect name="reviewer" required defaultValue="">
                  <option value="">选择其他岗位</option>
                  {roles
                    .filter((r) => !r.retired && r.agent_ref !== role.agent_ref)
                    .map((r) => (
                      <option key={r.role_ref} value={r.agent_ref}>
                        {r.role} · {r.agent}
                      </option>
                    ))}
                </ActionSelect>
              </label>
              <label>
                评价 Token 上限
                <input
                  type="number"
                  name="tokens"
                  required
                  min={1}
                  defaultValue={1500000}
                />
              </label>
              <label>
                评价时间上限（分钟）
                <input
                  type="number"
                  name="minutes"
                  required
                  min={1}
                  defaultValue={240}
                />
              </label>
              {error && <p role="alert">{error}</p>}
              <ActionButton type="submit" disabled={busy}>
                批准自动取样与独立评价
              </ActionButton>
            </ActionForm>
          </details>
        );
      })}
    </>
  );
}
