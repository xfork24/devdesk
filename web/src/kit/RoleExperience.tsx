import { useEffect, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { useActionFeedback } from "../sdk/action-feedback";
import { displayText, shortId } from "../sdk/display-text";
import type { Request, Row } from "../sdk/rpc-types";
import { RsiExperience } from "./RsiExperience";
import { ExperienceSnapshot } from "./ExperienceSnapshot";
import { experienceExcerpt } from "./conversation-events";

import {
  experienceKey,
  experienceSelectionKey,
  experienceTitle,
} from "./experience-reference";

const pageSize = 10;
const experienceReferenceLimit = 20;
const filterDelayMs = 16;

type Props = {
  revision?: string;
  request: Request;
  projectId: string;
  roleId: string;
  workItemLabel?: string;
  currentInstance?: string;
  onLocate?: (entry: Row) => void;
  references: Row[];
  onReference?: (entry: Row) => void;
  onDeleted: (entry: Row) => void;
};
export function RoleExperience({
  request,
  revision,
  projectId,
  roleId,
  workItemLabel,
  currentInstance,
  onLocate,
  references,
  onReference,
  onDeleted,
}: Props) {
  const {
    error,
    setError,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [open, setOpen] = useState(false);
  const [names, setNames] = useState({ project: "", feature: "" });
  const [composing, setComposing] = useState(false);
  const [appliedNames, setAppliedNames] = useState(names);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [page, setPage] = useState(0);
  const [data, setData] = useState<Row>();
  const [listRevision, reload] = useState(0);
  const [expanded, setExpanded] = useState<Row>();
  const [detailResult, setDetailResult] = useState<{
    key: string;
    value?: Row;
    error?: string;
  }>();
  const [busy, setBusy] = useState(false);
  const scoped =
    projectId === "global" ? { scope: "global" } : { project_id: projectId };
  const selected = new Set(references.map(experienceSelectionKey));
  const editingNames = names !== appliedNames;

  useEffect(() => {
    if (!editingNames || composing) return;
    const timer = window.setTimeout(() => {
      setAppliedNames(names);
      setPage(0);
    }, filterDelayMs);
    return () => window.clearTimeout(timer);
  }, [composing, editingNames, names]);

  useEffect(() => {
    if (!open || !roleId || editingNames) return;
    const controller = new AbortController();
    const options = { signal: controller.signal };
    request(
      "query.role_experience",
      {
        ...(projectId === "global"
          ? { scope: "global" }
          : { project_id: projectId }),
        role_id: roleId,
        summary_only: true,
        project_name: appliedNames.project,
        feature_name: appliedNames.feature,
        from: from ? new Date(from).getTime() : undefined,
        to: to ? new Date(to).getTime() : undefined,
        offset: page * pageSize,
        limit: pageSize,
      },
      options,
    )
      .then((result) => {
        if (controller.signal.aborted) return;
        const lastPage = Math.max(0, Math.ceil(result.total / pageSize) - 1);
        if (page > lastPage) setPage(lastPage);
        setData(result);
      })
      .catch((e) => {
        if (!controller.signal.aborted) setError(String(e));
      });
    return () => controller.abort();
  }, [
    request,
    projectId,
    open,
    roleId,
    editingNames,
    appliedNames,
    from,
    to,
    page,
    revision,
    listRevision,
    setError,
  ]);

  useEffect(() => {
    if (!expanded) return;
    const key = experienceKey(expanded);
    const controller = new AbortController();
    request(
      "query.role_experience",
      {
        ...(projectId === "global"
          ? { scope: "global" }
          : { project_id: projectId }),
        role_id: roleId,
        snapshot_id: expanded.snapshot_id,
        source_project_id: expanded.project_id,
      },
      { signal: controller.signal },
    )
      .then((result) => {
        if (!controller.signal.aborted) setDetailResult({ key, value: result });
      })
      .catch((e) => {
        if (!controller.signal.aborted)
          setDetailResult({ key, error: String(e) });
      });
    return () => controller.abort();
  }, [expanded, roleId, projectId, request]);

  async function change(work: () => Promise<void>) {
    beginFeedback();
    setError("");
    setBusy(true);
    try {
      await work();
    } catch (e) {
      setError(String(e));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }

  function setName(field: keyof typeof names, value: string) {
    setNames((current) =>
      value === current[field] ? current : { ...current, [field]: value },
    );
  }

  const filters = (
    <div className="role-experience-filters">
      <label>
        项目名称
        <input
          value={names.project}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={(event) => {
            setName("project", event.currentTarget.value);
            setComposing(false);
          }}
          onChange={(e) => {
            captureFeedback();
            setName("project", e.target.value);
          }}
        />
      </label>
      {workItemLabel && (
        <label>
          {workItemLabel} 名称
          <input
            value={names.feature}
            onCompositionStart={() => setComposing(true)}
            onCompositionEnd={(event) => {
              setName("feature", event.currentTarget.value);
              setComposing(false);
            }}
            onChange={(e) => {
              captureFeedback();
              setName("feature", e.target.value);
            }}
          />
        </label>
      )}
      <label>
        起始时间
        <input
          type="datetime-local"
          value={from}
          onChange={(e) => {
            captureFeedback();

            setFrom(e.target.value);
            setPage(0);
          }}
        />
      </label>
      <label>
        截止时间
        <input
          type="datetime-local"
          value={to}
          onChange={(e) => {
            captureFeedback();

            setTo(e.target.value);
            setPage(0);
          }}
        />
      </label>
    </div>
  );
  return (
    <details
      className="experience-panel"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary onClick={() => setOpen(!open)}>角色经验</summary>
      <div className="agent-information-content">
        {!roleId ? (
          <p>选择角色后查看经验。</p>
        ) : (
          <>
            {filters}
            <p>
              {data ? `${displayText(data.total)} 条经验` : "正在读取角色经验…"}
            </p>
            {data?.records.map((entry: Row) => {
              const key = experienceKey(entry);
              const referenced = selected.has(experienceSelectionKey(entry));
              const open = expanded && experienceKey(expanded) === key;
              const resolved =
                open && detailResult?.key === key ? detailResult : undefined;
              const detail = resolved?.value;
              const detailError = resolved?.error;
              const snapshotMetadata = detail
                ? [
                    detail.entry.workflow_name,
                    detail.entry.binding?.model,
                    detail.entry.binding?.installation?.key?.provider,
                    detail.integrity === "verified" && "快照已核验",
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : "";
              const unavailable = entry.availability === "unavailable";
              const title = experienceTitle(entry);
              return (
                <article
                  key={key}
                  className={
                    referenced
                      ? "experience-entry referenced"
                      : "experience-entry"
                  }
                >
                  <strong>{displayText(title)}</strong>
                  <p>
                    {displayText(new Date(entry.captured_at).toLocaleString())}{" "}
                    {entry.agent_name && ` · ${displayText(entry.agent_name)}`}
                    {" · "}
                    {entry.discussion_turn_id
                      ? entry.kind === "conversation_completed"
                        ? "已完成"
                        : "已记录输入"
                      : displayText(
                          [
                            entry.kind,
                            entry.task_id && `Task ${shortId(entry.task_id)}`,
                          ]
                            .filter(Boolean)
                            .join(" · "),
                        )}
                  </p>
                  {unavailable && entry.metadata_excerpt && (
                    <p className="notice">
                      来源暂不可用，当前显示缓存的历史摘要。
                    </p>
                  )}
                  <div className="actions">
                    {onReference && (
                      <ActionButton
                        aria-pressed={referenced}
                        disabled={
                          busy ||
                          unavailable ||
                          (!referenced &&
                            references.length >= experienceReferenceLimit)
                        }
                        onClick={() => {
                          if (
                            referenced ||
                            entry.agent_instance_id === currentInstance
                          ) {
                            onReference(entry);
                            return;
                          }
                          return change(async () => {
                            const source =
                              detail ||
                              (await request("query.role_experience", {
                                ...scoped,
                                role_id: roleId,
                                source_project_id: entry.project_id,
                                snapshot_id: entry.snapshot_id,
                              }));
                            const excerpt = Array.from(
                              experienceExcerpt(source),
                            )
                              .slice(0, 1600)
                              .join("");
                            onReference({ ...entry, excerpt });
                          });
                        }}
                      >
                        {referenced ? "已引用" : "引用到当前讨论"}
                      </ActionButton>
                    )}
                    <ActionButton
                      aria-expanded={!!open}
                      disabled={unavailable}
                      onClick={() => {
                        setDetailResult(undefined);
                        setExpanded(open ? undefined : entry);
                      }}
                    >
                      {open ? "收起摘要与快照" : "展开摘要与快照"}
                    </ActionButton>
                    {onLocate && (
                      <ActionButton
                        disabled={busy || unavailable || !entry.session_id}
                        onClick={() =>
                          onLocate(open && detail ? detail.entry : entry)
                        }
                      >
                        定位来源工作
                      </ActionButton>
                    )}
                    <ActionButton
                      disabled={busy}
                      onClick={() => {
                        if (!window.confirm(`删除经验「${title}」？`)) return;
                        return change(async () => {
                          await request("experience.delete", {
                            ...scoped,
                            command_id: crypto.randomUUID(),
                            target: entry.snapshot_id,
                            expected_revision: 0,
                            payload: {
                              role_id: roleId,
                              agent_instance_id: entry.agent_instance_id,
                              snapshot_id: entry.snapshot_id,
                              source_project_id: entry.project_id,
                            },
                          });
                          onDeleted(entry);
                          if (open) setExpanded(undefined);
                          reload((version) => version + 1);
                        });
                      }}
                    >
                      删除经验
                    </ActionButton>
                  </div>
                  {open && (
                    <section
                      className="experience-detail"
                      aria-label="快照摘要"
                    >
                      {detailError ? (
                        <p role="alert" className="error">
                          {displayText(detailError)}
                        </p>
                      ) : !detail ? (
                        <p role="status">正在读取快照…</p>
                      ) : (
                        <>
                          <h3>{displayText(title)} · 快照摘要</h3>
                          {projectId &&
                            entry.project_id === projectId &&
                            entry.agent_revision_id &&
                            entry.work_owner?.kind !== "entity" && (
                              <RsiExperience
                                key={entry.snapshot_id}
                                request={request}
                                projectId={projectId}
                                entry={entry}
                              />
                            )}
                          {snapshotMetadata && (
                            <p>{displayText(snapshotMetadata)}</p>
                          )}
                          <ExperienceSnapshot
                            detail={detail}
                            request={request}
                          />
                        </>
                      )}
                    </section>
                  )}
                </article>
              );
            })}
            {data?.unavailable.map((p: Row) => (
              <p key={p.project_id} className="notice">
                {displayText(p.project_name)}：历史项目当前不可用
              </p>
            ))}
            {(page > 0 || data?.total > pageSize) && (
              <div className="actions" aria-label="经验分页">
                <ActionButton
                  disabled={!page}
                  onClick={() => setPage((p) => p - 1)}
                >
                  上一页
                </ActionButton>
                <span>
                  第 {page + 1} /{" "}
                  {Math.max(1, Math.ceil((data?.total || 0) / pageSize))} 页
                </span>
                <ActionButton
                  disabled={(page + 1) * pageSize >= (data?.total || 0)}
                  onClick={() => setPage((p) => p + 1)}
                >
                  下一页
                </ActionButton>
              </div>
            )}
          </>
        )}
        {error && (
          <p role="alert" className="error">
            {displayText(error)}
          </p>
        )}
      </div>
    </details>
  );
}
