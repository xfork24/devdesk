import { useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const lanes = { platform: "平台", workflow: "流程", skill: "Agent 技能" };

export function ImprovementCoverage({
  request,
  projectId,
  revision,
}: {
  request: Request;
  projectId: string;
  revision: number;
}) {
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
