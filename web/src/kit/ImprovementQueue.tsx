import { useContext, useState } from "react";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { progress, reason } from "./improvement-labels";
import { useReading } from "./reading-state";

/** Improvement requests under way, and conflicts between strategies. */
export function ImprovementQueue({
  request,
  projectId,
  open,
  revision,
  includeDiagnoses,
}: {
  includeDiagnoses?: boolean;
  request: Request;
  projectId: string;
  open: (id: string) => void;
  revision: number;
}) {
  const domain = useContext(DomainProvider);
  const [view, setView] = useState("team");
  const [pages, setPages] = useState<string[]>([]);
  const page = useReading(
    request,
    "query.workflow_improvement",
    {
      project_id: projectId,
      view,
      ...(view === "team" && !includeDiagnoses && { exclude_diagnoses: true }),
      after: pages.at(-1),
    },
    true,
    revision,
  );
  const rows: Row[] = page.value?.items || [];
  return (
    <section className="improvement-queue" aria-label="改进请求与策略冲突">
      <div className="panel-heading">
        <h3>改进请求与策略冲突</h3>
        <div className="actions">
          <ActionSelect
            aria-label="改进内容"
            value={view}
            onChange={(e) => {
              setPages([]);
              setView(e.target.value);
            }}
          >
            <option value="team">进度与效果</option>
            <option value="decisions">待裁决的策略冲突</option>
          </ActionSelect>
          <ActionButton type="button" onClick={page.retry}>
            刷新进度
          </ActionButton>
        </div>
      </div>
      {page.error && <p role="alert">{page.error}</p>}
      {page.loading && <p role="status">正在读取改进进度…</p>}
      {page.value && !rows.length && (
        <p>{view === "team" ? "当前没有改进请求" : "当前没有待裁决的冲突"}</p>
      )}
      {rows.map((r) =>
        view === "decisions" ? (
          <p key={r.id}>
            冲突资产 {r.data.match.asset_key} · 同优先级策略{" "}
            {r.data.match.decision_required.join("、")}
            。请核对范围与优先级，修改策略后重新提交来源。原始记录 {r.id}
          </p>
        ) : (
          <article key={r.id}>
            <p>
              <ActionButton type="button" onClick={() => open(r.id)}>
                查看改进回执
              </ActionButton>{" "}
              {r.reverted ? "已回退" : progress[r.status] || r.status} ·{" "}
              {r.policy_id}
            </p>
            <details>
              <summary>请求与用量</summary>
              <p>
                {r.role_ref || r.agent_ref || r.proposer_ref} · {r.asset_key}
              </p>
              <p>
                第 {r.attempt} 次提案 · {r.runs} 次执行 · {r.turns ?? 0} 轮 ·{" "}
                {r.tokens ?? "未知"} tokens
              </p>
            </details>
            <p>
              {[
                r.generated && "已生成",
                r.verified && "已验证",
                r.adopted && "已采用",
                r.used && "已使用",
                r.acknowledged && "已签收",
                r.reverted && "已回退",
              ]
                .filter(Boolean)
                .join(" → ")}{" "}
              {r.outcome}
            </p>
            {r.reason_code && <p>{reason[r.reason_code] || r.reason_code}</p>}
            {r.status === "using" && !r.used && (
              <p>等待使用新修订的工作完成，请在详情核对采用版本。</p>
            )}
            {r.comparison && (
              <details>
                <summary>配对效果 · {r.comparison.holdouts} 个留出任务</summary>
                <p>
                  {!r.comparison.eligible_for_followup
                    ? "仅展示试验结果，未计入实际收益。"
                    : "已采用并签收。后续业务效果需另取未见任务复核。"}
                </p>
                {[r.comparison.baseline, r.comparison.candidate].map(
                  (v: Row, i) => (
                    <p key={i}>
                      {i ? "候选" : "基线"}通过 {v.passed}/{v.attempts} ·
                      原问题失败 {v.original_failures} 次 · 重试或返工{" "}
                      {v.interventions} 次 · 首步等待合计{" "}
                      {v.first_start_wait_ms ?? "未知"} ms · 耗时 {v.elapsed_ms}{" "}
                      ms · 费用{" "}
                      {v.cost_micros == null
                        ? "未知"
                        : v.cost_micros / 1000000 + " " + r.comparison.currency}
                    </p>
                  ),
                )}
                <p>
                  采用前 {r.previous_selection_id || "无"} → 采用后{" "}
                  {r.selection_id || "无"}
                </p>
                <p>
                  候选 {r.candidate_ref} · 独立评审 {r.reviewer_ref || "未完成"}
                </p>
                {r.release_probe && <p>发行制品复跑探针 {r.release_probe}</p>}
                <ol>
                  {[
                    ["来源", r.origin_run],
                    ["提案", r.proposal_run],
                    ["独立评审", r.review_run],
                    ["采用后执行", r.use_run],
                    ["反馈", r.feedback_run],
                  ]
                    .filter(([, id]) => id)
                    .map(([label, id]) => (
                      <li key={label}>
                        {label}{" "}
                        {domain?.isolated ? (
                          id
                        ) : (
                          <a
                            href={`/?${new URLSearchParams({ view: "operations", project_id: projectId, root: id })}`}
                          >
                            {id}
                          </a>
                        )}
                      </li>
                    ))}
                </ol>
              </details>
            )}
          </article>
        ),
      )}
      {(pages.length > 0 || page.value?.next_after) && (
        <div className="actions">
          <ActionButton
            type="button"
            disabled={!pages.length}
            onClick={() => setPages(pages.slice(0, -1))}
          >
            上一页
          </ActionButton>
          <ActionButton
            type="button"
            disabled={!page.value?.next_after}
            onClick={() => setPages([...pages, page.value?.next_after])}
          >
            下一页
          </ActionButton>
        </div>
      )}
    </section>
  );
}
