import { useDiscussionScope, useProjectRequest } from "./DiscussionScope";
import { ProjectPicker } from "./ProjectPicker";
import { useEffect, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { SelectRules } from "../kit/PlanningProgress";
import { RoleConversation } from "../kit/RoleConversation";
import type { Request, Row } from "../sdk/rpc-types";
import type { DomainRoute } from "../sdk/context";

export function CoreDiscussion({
  route,
  refresh,
  domains = [],
  openDiscussion,
  streamGeneration,
}: {
  route: DomainRoute;
  refresh: () => Promise<void>;
  domains?: readonly { id: string; epoch: number }[];
  openDiscussion?: (domain: string, project: string) => void;
  streamGeneration: number;
}) {
  const { session_id, turn_id } = route.params;
  const scope = route.params.discussion_project || "";
  const { projects, project, loading, error, retry } = useDiscussionScope(
    scope,
    streamGeneration,
    domains,
  );
  const projectRequest = useProjectRequest(project, domains);
  // A package's project is discussed on the package's own page.
  const choose = (next: Row | undefined) => {
    if (next?.domain && openDiscussion) openDiscussion(next.domain, next.id);
    else
      route.push({
        discussion_project: next?.id ?? null,
        session_id: null,
        turn_id: null,
      });
  };
  return (
    <>
      <header className="page-heading scope-heading">
        <ProjectPicker
          label="讨论范围"
          emptyLabel="全局 / 跨项目"
          packageScopes={!!openDiscussion}
          value={scope}
          projects={projects}
          domains={domains}
          loading={loading}
          error={error}
          onRetry={retry}
          onChoose={choose}
        />
      </header>
      {scope && !project ? (
        <p role="status">
          {loading ? "正在核对项目…" : "当前项目不可用，请检查材料范围。"}
        </p>
      ) : (
        <RoleConversation
          key={JSON.stringify([scope, session_id, turn_id])}
          project={project}
          request={projectRequest}
          streamGeneration={streamGeneration}
          refresh={refresh}
          initialRole={
            project ? undefined : "builtin-devdesk-role-administrator"
          }
          initialSession={session_id}
          initialTurn={turn_id}
          locateDiscussion={(session_id, turn_id) =>
            route.push({ session_id, turn_id })
          }
          renderReview={(session, turn, agent) =>
            agent === "builtin-devdesk-agent-domain-analyst:1" ? (
              <Rules
                key={session + turn.id}
                request={projectRequest}
                session={session}
                project={scope}
              />
            ) : null
          }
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

function Rules({
  request,
  session,
  project,
}: {
  request: Request;
  session: string;
  project: string;
}) {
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
  }, [generation, session, project, request]);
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
