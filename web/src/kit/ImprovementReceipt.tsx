import { useContext, useEffect, useRef, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { subscribeRuntime } from "../sdk/runtime-state";
import { useReading } from "./reading-state";
import { rememberedRequest } from "./experience-reference";
import { AgentWait } from "./AgentWait";
import { ImprovementNextStep } from "./ImprovementNextStep";
import { ReadableValue } from "./reading";
import { adoptionMode, progress, reason } from "./improvement-labels";

type Props = {
  request: Request;
  projectId: string;
  id: string;
  readOnly?: boolean;
  streamGeneration?: number;
  /** Shown with the finding it repairs, which carries the next steps of a stopped request. */
  inFinding?: boolean;
  onLocateExperience?: (entry: Row) => void;
};

function Evidence({ label, value }: { label: string; value: unknown }) {
  return value == null ? null : (
    <details>
      <summary>{label}</summary>
      <ReadableValue value={value} />
    </details>
  );
}

function Evaluation({ row }: { row: Row }) {
  const report = row.evaluation_report;
  const review = row.independent_review;
  const decisions: Record<string, string> = {
    eligible: "满足配对条件",
    rejected: "未通过",
    blocked: "已阻塞",
    inconclusive: "无法判定",
  };
  const reasons: Record<string, string> = {
    missing_metering: "缺少用量或费用记录",
    budget_exceeded: "超出预算",
    conditions_changed: "评价条件变化或有人介入",
    baseline_already_passes: "基线已通过",
    intermittent_baseline: "原问题未稳定复现",
    candidate_regression: "候选未通过全部用例",
    reproduced_and_resolved: "原问题已复现，候选通过全部用例",
  };
  if (!report && !review) return null;
  return (
    <>
      {report && (
        <section aria-label="配对评价">
          <p>
            {decisions[report.decision] || "待判定"} ·{" "}
            {reasons[report.reason] || report.reason}
          </p>
          <p>
            用时 {report.elapsed_ms} 毫秒 · 人工干预 {report.interventions} 次 ·
            Token {report.tokens ?? "未知"} · 费用{" "}
            {report.cost_micros == null
              ? "未知"
              : `${report.cost_micros / 1_000_000} ${report.currency}`}
          </p>
          {report.cases.map((c: Row) => (
            <p key={c.case}>
              {c.case} · 基线 {c.baseline.successes}/{c.baseline.attempts} →
              候选 {c.candidate.successes}/{c.candidate.attempts}
            </p>
          ))}
          <Evidence label="配对样本与置信区间" value={report} />
        </section>
      )}
      {review && (
        <section aria-label="独立评审">
          <p>
            独立评审{review.receipt?.approve === true ? "通过" : "未通过"} ·{" "}
            {review.output?.agent_revision_id}
          </p>
          <p>{review.receipt?.reason}</p>
          <Evidence label="只读评审原件与依据" value={review} />
        </section>
      )}
    </>
  );
}

function Attempt({ row }: { row: Row }) {
  return (
    <li>
      <strong>
        第 {row.attempt} 次尝试{row.rejection ? " · 已退回" : ""}
      </strong>
      {row.proposal_execution_id && <p>提案执行 {row.proposal_execution_id}</p>}
      <Evidence label="Agent 回复与提案产物" value={row.proposal_output} />
      {row.candidate_ref && (
        <p>
          候选修订 {row.candidate_ref} · 摘要 {row.candidate_digest}
        </p>
      )}
      <Evidence label="候选内容与修改依据" value={row.candidate} />
      <Evaluation row={row} />
      {[...(row.baseline_verification || []), ...(row.verification || [])].map(
        (test: Row, index) => (
          <details key={test.run_id || index}>
            <summary>
              {index < (row.baseline_verification?.length || 0)
                ? "基线"
                : "候选"}{" "}
              · {test.case} · {test.passed === true ? "通过" : "未通过"}
            </summary>
            <ReadableValue value={test} />
          </details>
        ),
      )}
      <Evidence label="拒绝原因与失败用例" value={row.rejection} />
    </li>
  );
}

function Decision({
  request,
  projectId,
  id,
  rollback,
  waitingRevision,
  reload,
}: {
  request: Request;
  projectId: string;
  id: string;
  rollback: boolean;
  waitingRevision?: number;
  reload: () => void;
}) {
  const [preview, setPreview] = useState<Row>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const command = useRef("");
  const domain = useContext(DomainProvider);
  const canRollback =
    !domain?.isolated || domain.canRequest?.("workflow.improvement.rollback");
  const action = rollback ? "rollback" : "adopt";
  async function inspect() {
    if (busy) return;
    setBusy(true);
    setError("");
    setPreview(undefined);
    try {
      const value = await request(
        "query.workflow_improvement",
        {
          project_id: projectId,
          id,
          view: rollback ? "rollback_preview" : "adoption_preview",
        },
        { fresh: true },
      );
      if (
        value.request_id !== id ||
        value.action !== action ||
        !value.preview_digest ||
        !Number.isInteger(value.policy_revision) ||
        !value.from_ref ||
        !value.to_ref
      )
        throw new Error("当前 Host 未提供匹配的预演回执，无法继续。");
      command.current = crypto.randomUUID();
      setPreview(value);
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }
  const canDecide =
    !domain?.isolated || domain.canRequest?.("workflow.improvement.decide");
  async function decide(decision: "accept" | "reject") {
    if (busy || !preview || !waitingRevision || !canDecide) return;
    setBusy(true);
    setError("");
    try {
      const receipt = await request("workflow.improvement.decide", {
        project_id: projectId,
        command_id: command.current + "-" + decision,
        target: id,
        expected_revision: waitingRevision,
        payload: { preview_digest: preview.preview_digest, decision },
      });
      if (
        receipt.request_id !== id ||
        receipt.decision !== decision ||
        receipt.preview_digest !== preview.preview_digest
      )
        throw new Error("决定回执与当前预演不一致");
      setPreview(undefined);
      reload();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }
  async function restore() {
    if (!rollback || !preview || !canRollback || busy) return;
    setBusy(true);
    setError("");
    try {
      const receipt = await request("workflow.improvement.rollback", {
        project_id: projectId,
        command_id: command.current,
        target: id,
        expected_revision: preview.policy_revision,
        payload: { preview_digest: preview.preview_digest },
      });
      if (
        receipt.request_id !== id ||
        receipt.preview_digest !== preview.preview_digest ||
        !receipt.selection_id
      )
        throw new Error("未收到当前请求的回退回执，请刷新核对。");
      setPreview(undefined);
      reload();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <ActionButton type="button" disabled={busy} onClick={inspect}>
        {rollback ? "预演回退" : "查看采用预演"}
      </ActionButton>
      {preview && (
        <section aria-label="预演差异">
          <p>
            生效修订 {preview.from_ref} → {preview.to_ref}
          </p>
          {preview.recheck_original && (
            <p>
              批准后先用新岗位在隔离流程中复验原例，仍计入本次预算。通过后等待后继业务实际使用。
            </p>
          )}
          {preview.asset === "platform" ? (
            <p role="status">
              批准后将重启 Host 并复跑原问题。端口 {preview.port}，数据集{" "}
              {preview.dataset_digest}，目标提交 {preview.source}，回退提交{" "}
              {preview.previous_source}。
            </p>
          ) : (
            <>
              <p>
                入口 {preview.entry_before || "未指定"} →{" "}
                {preview.entry_after || "未指定"}
              </p>
              <p>
                流程根 {(preview.roots_before || []).join("、") || "无"} →{" "}
                {(preview.roots_after || []).join("、") || "无"}
              </p>
            </>
          )}
          <Evidence label="权限变动与完整预演" value={preview} />
          {waitingRevision && canDecide && (
            <>
              <ActionButton
                type="button"
                disabled={busy}
                onClick={() => decide("accept")}
              >
                {preview.asset === "platform"
                  ? "批准切换并重启 Host"
                  : "采用此版本"}
              </ActionButton>
              <ActionButton
                type="button"
                disabled={busy}
                onClick={() => decide("reject")}
              >
                拒绝此版本
              </ActionButton>
            </>
          )}
          {rollback &&
            (canRollback ? (
              <ActionButton type="button" disabled={busy} onClick={restore}>
                确认按此预演回退
              </ActionButton>
            ) : (
              <p>当前领域未获回退权限，请由已授权的操作员处理。</p>
            ))}
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() => setPreview(undefined)}
          >
            关闭预演
          </ActionButton>
        </section>
      )}
      {error && (
        <p role="alert">{error} 请刷新进度并核对当前授权与选择版本。</p>
      )}
    </>
  );
}

function Publication({
  request,
  projectId,
  id,
  data,
  rolledBack,
}: Props & { data: Row; rolledBack: boolean }) {
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const [busy, setBusy] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [preview, setPreview] = useState<{
    revision: number;
    body: string;
    applies_when: string;
    digest: string;
  }>();
  const [error, setError] = useState("");
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, id, view: "experience" },
    allowed,
  );
  const current = read.value;
  if (!allowed || !current)
    return read.error ? <p role="alert">{read.error}</p> : null;
  const status = current.data.status;
  if (status === "imported") {
    const source = current.data.source_status;
    return (
      <div>
        <p>
          接收的共享版本 <code>{current.data.digest}</code>
        </p>
        <p role={source === "unavailable" ? "alert" : "status"}>
          {source === "withdrawn"
            ? "来源已停止分发。请复核本地版本，已采用的修订仍可使用。"
            : source === "published"
              ? "来源仍在提供此版本。本项目独立决定是否采用。"
              : "来源已撤销或无法核实。已阻止后续装载，请复核或回退。"}
        </p>
        <ActionButton type="button" onClick={() => read.retry()}>
          重新核对来源
        </ActionButton>
      </div>
    );
  }
  const reviewed = preview?.revision === current.revision ? preview : undefined;
  async function apply(
    publication: "preview" | "publish" | "withdraw" | "revoke",
  ) {
    if (publication === "publish" && !reviewed) return;
    if (busy || !current) return;
    setBusy(true);
    setError("");
    try {
      const receipt = await request("workflow.improvement.experience", {
        command_id: crypto.randomUUID(),
        project_id: projectId,
        target: id,
        expected_revision: current.revision,
        payload: {
          publication,
          candidate_digest: data.candidate_digest,
          ...(publication === "publish" && { export_digest: reviewed?.digest }),
        },
      });
      if (publication === "preview") {
        const item = receipt?.export;
        if (
          receipt?.revision !== current.revision ||
          typeof item?.digest !== "string" ||
          !item.digest ||
          typeof item.body !== "string" ||
          typeof item.applies_when !== "string"
        )
          throw new Error("预览无效，请重新核对版本");
        setPreview({
          revision: current.revision,
          digest: item.digest,
          body: item.body,
          applies_when: item.applies_when,
        });
        return;
      }
      setPreview(undefined);
      read.retry();
    } catch (e) {
      setPreview(undefined);
      read.retry();
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details
      open={expanded}
      onToggle={(event) => setExpanded(event.currentTarget.open)}
    >
      <summary>
        跨项目发布 ·{" "}
        {
          (
            {
              unpublished: "未发布",
              published: rolledBack ? "已回退，停止分发" : "已发布",
              withdrawn: "已撤回",
              revoked: "已风险撤销",
            } as Record<string, string>
          )[status]
        }
      </summary>
      {status === "unpublished" &&
        !rolledBack &&
        (reviewed ? (
          <section aria-label="共享内容预览">
            <p>请核实正文与适用条件中没有项目专用信息。接收方需独立验收。</p>
            <p>{reviewed.applies_when}</p>
            <pre>{reviewed.body}</pre>
            <p>
              版本摘要 <code>{reviewed.digest}</code>
            </p>
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => apply("publish")}
            >
              确认发布此版本
            </ActionButton>
          </section>
        ) : (
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() => apply("preview")}
          >
            预览共享内容
          </ActionButton>
        ))}
      {status !== "unpublished" && (
        <>
          <p>{current.data.applies_when}</p>
          <pre>{current.data.body}</pre>
          <p>
            版本摘要 <code>{current.data.digest}</code>
          </p>
        </>
      )}
      {status === "published" && (
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() => apply("withdraw")}
        >
          停止后续接收
        </ActionButton>
      )}
      {["published", "withdrawn"].includes(status) && (
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() => apply("revoke")}
        >
          风险撤销并阻止再次装载
        </ActionButton>
      )}
      {error && <p role="alert">{error}</p>}
    </details>
  );
}

export function ImprovementReceipt({
  request,
  projectId,
  id,
  streamGeneration,
  readOnly,
  inFinding,
  onLocateExperience,
}: Props) {
  const { value, error, loading, retry } = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, id },
    true,
    streamGeneration,
  );
  const data = value?.id === id ? value.data : undefined;
  useEffect(() => {
    if (data) rememberedRequest(projectId, id);
  }, [data, projectId, id]);
  const watch =
    !data?.lifecycle?.archivable && data?.lifecycle?.observed_execution_id;
  useEffect(() => {
    if (!watch) return;
    return subscribeRuntime(projectId, watch, true, retry);
  }, [projectId, watch, retry]);
  const origin = data?.origin;
  const adopted = data?.adoption;
  const dailyAgent =
    origin?.manager?.agent_ref || data?.policy?.skill?.agent_ref;
  const rechecking =
    data?.status === "using" &&
    adopted?.recheck_original &&
    data?.recheck_receipt?.passed !== true;
  const awaitingWork =
    data?.status === "using" &&
    (data.policy?.skill?.evaluation_workflow_ref ||
      data.adoption?.observe_work) &&
    !data.use_execution_id;
  const rollback = value?.rollback;
  return (
    <section className="improvement-panel" aria-label="改进请求详情">
      <p>
        请求 <code>{id}</code> ·{" "}
        <ActionButton type="button" disabled={loading} onClick={retry}>
          刷新进度
        </ActionButton>
      </p>
      {loading && <p role="status">正在读取请求…</p>}
      {error && (
        <p role="alert">进度读取失败，{error}。重新连接后可刷新进度。</p>
      )}
      {value && !data && (
        <p role="alert">当前项目没有这条请求，请核对项目和请求 ID。</p>
      )}
      {data && (
        <>
          <p role="status">
            {rollback
              ? "已回退"
              : rechecking
                ? "正在用已采用的岗位复验原例"
                : awaitingWork
                  ? data.policy?.skill
                    ? "等待下一项工作使用新 Skill"
                    : "等待下一项工作使用已采用的流程"
                  : progress[data.status] || data.status}{" "}
            · 策略版本 {data.granted_policy_revision} · 提案人{" "}
            {data.policy?.proposer_ref} · 采用方式 {adoptionMode(data.policy)}
          </p>
          <AgentWait wait={value?.wait} />
          {dailyAgent && (
            <p>
              原执行 Agent {dailyAgent}
              {adopted?.agent_ref && <> → {adopted.agent_ref}</>}
            </p>
          )}
          {(data.reason_code || data.reason) && (
            <p>
              {data.reason} {reason[data.reason_code] || data.reason_code}
            </p>
          )}
          <ImprovementNextStep
            data={data}
            projectId={projectId}
            inFinding={inFinding}
          />
          <ol>
            <li>
              <strong>已登记请求</strong>
              <p>{origin?.input || origin?.kind}</p>
              {(origin?.experience || []).map(
                ({ reference, entry, digest }: Row) => (
                  <div key={reference.snapshot_id}>
                    <p>
                      原作者{" "}
                      {entry.agent_name || entry.agent_instance_id || "未记录"}{" "}
                      · {entry.agent_revision_id || "修订未记录"}
                    </p>
                    <p>
                      冻结快照 {reference.snapshot_id} · 摘要 {digest}
                    </p>
                    {reference.excerpt && (
                      <blockquote>{reference.excerpt}</blockquote>
                    )}
                    {onLocateExperience &&
                      entry.project_id === projectId &&
                      reference.source_project_id === projectId &&
                      entry.session_id && (
                        <ActionButton
                          type="button"
                          onClick={() => onLocateExperience(entry)}
                        >
                          打开经验来源
                        </ActionButton>
                      )}
                  </div>
                ),
              )}
              <Evidence label="触发来源与冻结引用" value={origin} />
            </li>
            {(data.rounds || []).map((row: Row) => (
              <Attempt row={row} key={row.attempt} />
            ))}
            {!data.rounds?.some((row: Row) => row.attempt === data.attempt) && (
              <Attempt row={data} />
            )}
            {data.delivery_scheduling ? (
              <li>
                <strong>本次交付实际调度</strong>
                <p>
                  {(
                    {
                      "agent-auto": "Agent 全自动调度",
                      "agent-workflow": "工作流式 Agent 调度",
                      rust: "Rust 自动调度",
                      manual: "人工控制（需手动派发）",
                    } as Record<string, string>
                  )[data.delivery_scheduling.mode] ||
                    data.delivery_scheduling.mode}
                  {" · 项目配置 "}
                  {data.delivery_scheduling.selection_ref}
                </p>
                <Evidence
                  label="查看冻结配置和岗位"
                  value={data.delivery_scheduling}
                />
              </li>
            ) : data.delivery_planning ? (
              <li>
                <strong>已登记全自动规划，尚未接纳交付计划</strong>
                <Evidence label="查看规划登记" value={data.delivery_planning} />
              </li>
            ) : null}
            {data.delivery_receipt && (
              <li>
                <Evidence
                  label="已交付 · 查看交付回执"
                  value={data.delivery_receipt}
                />
              </li>
            )}
            {adopted && (
              <li>
                <strong>已采用</strong>
                <p>
                  {adopted.previous_skill_ref || adopted.previous_workflow_ref}{" "}
                  → {adopted.skill_ref || adopted.workflow_ref}
                </p>
                <p>
                  授权人 {adopted.delegation?.delegator?.subject_id || "未记录"}{" "}
                  · 执行主体 {adopted.actor?.kind || "未记录"}
                </p>
                <Evidence
                  label="冻结的采用预演"
                  value={data.adoption_preview}
                />
                <Evidence label="采用、签署与委托依据" value={adopted} />
              </li>
            )}
            {data.recheck_receipt && (
              <li>
                <Evidence
                  label={
                    data.recheck_receipt.passed
                      ? "采用后原例复验通过"
                      : "采用后原例复验未通过"
                  }
                  value={data.recheck_receipt}
                />
              </li>
            )}
            {data.use_receipt && (
              <li>
                <Evidence
                  label={
                    data.use_receipt.decision_id
                      ? "后续工作已接纳"
                      : data.use_receipt.passed
                        ? "实际使用通过"
                        : "实际使用未通过"
                  }
                  value={data.use_receipt}
                />
              </li>
            )}
            {data.feedback_output && (
              <li>
                {data.feedback_output.agent_revision_id && (
                  <p>接收人 {data.feedback_output.agent_revision_id}</p>
                )}
                <Evidence label="已签收反馈" value={data.feedback_output} />
              </li>
            )}
            {rollback && (
              <li>
                <Evidence label="已回退 · 查看回执" value={rollback} />
              </li>
            )}
          </ol>
          {data.policy?.skill?.personal && (
            <>
              <p>
                个人方法 {data.policy.skill.personal.method_id} ·{" "}
                {data.policy.skill.agent_ref ? "自定义提案" : "本人提案"}
              </p>
              <Evidence
                label="工作方法、分类和适用条件"
                value={data.candidate}
              />
              <Evidence label="项目采用决定" value={data.adoption_decision} />
              {!readOnly &&
                ((data.policy.skill.personal.import_digest &&
                  data.candidate_ref) ||
                  (data.status === "finished" &&
                    adopted &&
                    data.independent_review?.receipt?.portable === true &&
                    data.candidate?.classification === "general")) && (
                  <Publication
                    key={JSON.stringify([projectId, id, data.candidate_digest])}
                    request={request}
                    projectId={projectId}
                    id={id}
                    data={data}
                    rolledBack={!!rollback}
                  />
                )}
            </>
          )}
          {!readOnly &&
            !rollback &&
            (data.asset !== "platform" ||
              data.status === "awaiting_decision") &&
            (adopted || data.candidate_ref) && (
              <Decision
                key={value?.revision}
                request={request}
                projectId={projectId}
                id={id}
                rollback={!!adopted}
                waitingRevision={
                  data.status === "awaiting_decision"
                    ? value?.revision
                    : undefined
                }
                reload={retry}
              />
            )}
        </>
      )}
    </section>
  );
}
