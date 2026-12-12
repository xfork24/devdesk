import { useDiscussionScope } from "./DiscussionScope";
import { useEffect, useState } from "react";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { SelectRules } from "../kit/PlanningProgress";
import { RoleConversation } from "../kit/RoleConversation";
import { standaloneRequest as request } from "../sdk/workbench-request";
import type { Row } from "../sdk/rpc-types";
import type { DomainRoute } from "../sdk/context";

export function CoreDiscussion({
  analyst,
  route,
  refresh,
  streamGeneration,
}: {
  analyst: boolean;
  route: DomainRoute;
  refresh: () => Promise<void>;
  streamGeneration: number;
}) {
  const { session_id, turn_id } = route.params;
  const scope =
    (analyst
      ? route.params.analysis_project
      : route.params.discussion_project) || "";
  const choose = (value: string | null) =>
    analyst
      ? route.replace({ analysis_project: value })
      : route.push({
          discussion_project: value,
          session_id: null,
          turn_id: null,
        });
  const { projects, project, loading, error } = useDiscussionScope(
    scope,
    streamGeneration,
  );
  return (
    <>
      <header className="page-heading">
        {analyst && (
          <>
            <h1>领域业务分析师</h1>
            <p>
              从一个业务例子开始。说明谁在什么条件下做决定，成功和拒绝各举一例。可以随时补充材料或修订规则。
            </p>
          </>
        )}
        <label>
          {analyst ? "材料范围" : "讨论范围"}
          <ActionSelect
            value={scope}
            onChange={(e) => choose(e.target.value || null)}
          >
            <option value="">{analyst ? "独立讨论" : "全局 / 跨项目"}</option>
            {scope && !project && (
              <option value={scope} disabled>
                {loading ? "正在核对项目…" : "项目不可用"}
              </option>
            )}
            {projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.title}
              </option>
            ))}
          </ActionSelect>
        </label>
        {error && <p role="alert">{error}</p>}
      </header>
      {scope && !project ? (
        <p role="status">
          {loading ? "正在核对项目…" : "当前项目不可用，请检查材料范围。"}
        </p>
      ) : (
        <RoleConversation
          key={JSON.stringify([scope, session_id, turn_id])}
          project={project}
          request={request}
          streamGeneration={streamGeneration}
          refresh={refresh}
          {...(analyst
            ? {
                preferredAgentId: "builtin-devdesk-agent-domain-analyst",
                discussionRole: "builtin-devdesk-role-domain-analyst",
                renderReview: (session: string, turn: Row) => (
                  <Rules
                    key={session + turn.id}
                    session={session}
                    project={scope}
                  />
                ),
              }
            : {
                preferredAgentId: project
                  ? undefined
                  : "builtin-devdesk-agent-administrator",
                initialSession: session_id,
                initialTurn: turn_id,
                locateDiscussion: (session_id: string, turn_id: string) =>
                  route.push({ session_id, turn_id }),
              })}
        />
      )}
    </>
  );
}

function RuleChanges({ label, delta }: { label: string; delta?: Row }) {
  if (!delta) return null;
  return (
    <p>
      与{label}相比，{delta.goal && "目标有变更，"}
      {delta.questions && "待决问题有变更，"}
      变更规则 {delta.rule_ids.join("、") || "无"}。
      {delta.affected?.length > 0 && (
        <>需复核的交付 {delta.affected.join("、")}。</>
      )}
    </p>
  );
}

function Rules({ session, project }: { session: string; project: string }) {
  const [preview, setPreview] = useState<Row>();
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [generation, reload] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.discussion_rules",
      {
        id: session,
        ...(project ? { project_id: project } : { scope: "global" }),
      },
      { signal: controller.signal, fresh: true },
    )
      .then((value) => {
        if (!controller.signal.aborted) {
          setPreview(value);
          setError("");
        }
      })
      .catch((err) => {
        if (!controller.signal.aborted) {
          setPreview(undefined);
          setError(String(err));
        }
      });
    return () => controller.abort();
  }, [generation, session, project]);
  if (error)
    return (
      <p role="alert">
        {error}{" "}
        <ActionButton type="button" onClick={() => reload((n) => n + 1)}>
          重新核对
        </ActionButton>
      </p>
    );
  if (!preview) return <p role="status">正在核对最新规则…</p>;
  const { basis, digest, confirmation } = preview;
  const { draft, issues, sources } = basis.rules;
  async function confirm() {
    if (
      !preview ||
      !window.confirm(
        `确认这 ${draft.rules.length} 条规则？\n材料范围 ${project || "独立讨论"}\n摘要 ${digest}\n此操作仅冻结规则。`,
      )
    )
      return;
    setSaving(true);
    try {
      await request("conversation.confirm_rules", {
        ...(project ? { project_id: project } : { scope: "global" }),
        command_id: crypto.randomUUID(),
        target: session,
        expected_revision: preview.revision,
        payload: { digest },
      });
      setPreview(undefined);
      reload((n) => n + 1);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }
  return (
    <section aria-label="最新业务规则" className="business-rules">
      <h3>最新业务规则</h3>
      <p>{draft.goal}</p>
      {basis.domain_id && (
        <p>
          业务编号 {basis.domain_id} · 版本 {basis.domain_revision}
        </p>
      )}
      <RuleChanges label="最近可见的确认版" delta={preview.changes} />
      <RuleChanges label="上一轮未确认草稿" delta={preview.draft_changes} />
      {!confirmation && (preview.changes || preview.draft_changes) && (
        <p>本轮须单独确认。</p>
      )}
      {draft.rules.map((r: Row, index: number) => (
        <article key={index}>
          <strong>
            规则 {index + 1} ·{" "}
            {{ read: "读取", propose: "提出建议", write: "写入" }[
              r.permission as string
            ] || "权限待确认"}
          </strong>
          <p>{r.accept}</p>
          <p>
            业务角色 {r.role} · 执行版本 {r.role_ref || "按标识匹配项目授权"}
          </p>
          <p>
            人工决定 {r.decision_by || "无"} · 前置规则{" "}
            {(basis.rules.dependencies?.[r.id] ?? r.needs).join("、") || "无"}
          </p>
          {r.within_minutes && <p>处理时限 {r.within_minutes} 分钟</p>}
          <p>正例 {r.positive}</p>
          <p>拒绝条件 {r.reject}</p>
          <p>反例 {r.negative}</p>
          <p>例外处理 {r.exception}</p>
          <details>
            <summary>规则标识与状态</summary>
            <p>
              {r.id} · {r.role} · {r.object} · {r.from} → {r.to}，交付{" "}
              {r.delivery}
            </p>
          </details>
          <blockquote>{r.source}</blockquote>
          {r.material && (
            <p>
              材料版本 {r.material.version} · 责任人 {r.material.owner}
              {r.material.expires_at && (
                <> · 截止 {new Date(r.material.expires_at).toLocaleString()}</>
              )}
            </p>
          )}
          <p>
            使用范围{" "}
            {r.material?.scope === "package" ? "可写入领域包" : "仅限当前范围"}
          </p>
          <details>
            <summary>材料原文与来源</summary>
            轮次 {sources[r.id]?.turn_id}
            ，材料摘要 {sources[r.id]?.input_digest}
          </details>
        </article>
      ))}
      {issues.length > 0 && (
        <div role="status">
          <h4>需要澄清</h4>
          <ul>
            {issues.map((issue: string, i: number) => (
              <li key={i}>{issue}</li>
            ))}
          </ul>
        </div>
      )}
      <details>
        <summary>查看 DSL 与版本依据</summary>
        <p>本轮摘要 {digest}</p>
        {preview.changes && <p>最近可见的确认摘要 {preview.changes.digest}</p>}
        {preview.draft_changes && (
          <p>未确认草稿轮次 {preview.draft_changes.turn_id}</p>
        )}
        <pre>{JSON.stringify(basis, null, 2)}</pre>
      </details>
      {confirmation ? (
        <>
          <p role="status">已确认 · {confirmation.subject_id}</p>
          {project && (
            <SelectRules
              project={project}
              selection={{ rules: { session_id: session, digest } }}
            />
          )}
        </>
      ) : (
        <ActionButton
          type="button"
          disabled={saving || issues.length > 0}
          onClick={confirm}
        >
          确认当前规则
        </ActionButton>
      )}
    </section>
  );
}
