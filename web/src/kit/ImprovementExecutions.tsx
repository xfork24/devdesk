import { useContext, useState } from "react";
import { DomainProvider, type DomainRoute } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { useReading } from "./reading-state";
import { ReadState } from "./reading";
import { WorkflowReader } from "./WorkflowReader";
import { WorkflowReaderContext } from "./workflow-reader-context";
import { findingTime } from "./finding-state";
import {
  findingCategories,
  findingPlace,
  findingSignals,
  findingStatuses,
  progress,
} from "./improvement-labels";
import { ImprovementReceipt } from "./ImprovementReceipt";
import "./improvement.css";

const query = "query.workflow_improvement";
type Scope = { readOnly?: boolean; request: Request; projectId: string };
type Page = Scope & { route: DomainRoute; revision?: number };
const phases: Record<string, string> = {
  diagnosis: "问题诊断",
  proposal: "改进提案",
  evaluation: "评测",
  verification: "候选验证",
  review: "独立评审",
  delivery: "交付",
  feedback: "反馈",
  baseline: "基线验证",
};
const states: Record<string, string> = {
  completed: "已完成",
  running: "执行中",
  failed: "失败",
  cancelled: "已取消",
  pending: "待执行",
  unknown: "缺少回执",
  invalid_evidence: "证据引用校验失败",
  execution_failed: "执行失败",
};
function improvementTitle(row: Row) {
  if (!row.place)
    return row.title || phases[row.improvement_kind] || "系统改进";
  const signal = findingSignals[row.signal] || row.signal;
  if (row.summary) return findingPlace(row.place) + " · " + row.summary;
  const form = row.form?.replace(/^rework( · )?/, "").slice(0, 66);
  return [findingPlace(row.place), signal, form].filter(Boolean).join(" · ");
}
function result(row: Row) {
  if (row.result_status === "finished" && row.category === "unknown")
    return "诊断完成 · 归因待确认";
  if (row.result_status === "finished" && row.category)
    return "已归类 · " + (findingCategories[row.category] || row.category);
  return (
    states[row.result_status] ||
    progress[row.result_status] ||
    row.result_status
  );
}
function StepLinks({ step, projectId }: { step: Row; projectId: string }) {
  const open = useContext(WorkflowReaderContext);
  const target = {
    owner_id: projectId,
    instance_id: step.instance_id,
    execution_id: step.id,
    session_id: step.session_id,
    turn_id: step.turn_id,
  };
  return (
    <li>
      <strong>
        {step.step === "diagnose" ? "只读诊断" : step.step} ·{" "}
        {states[step.status] || step.status}
      </strong>
      <p>
        {step.harness && <>Harness {step.harness} · </>}
        {findingTime(step.started)}{" "}
        {step.finished && " — " + findingTime(step.finished)}
      </p>
      <div className="actions">
        <ActionButton onClick={() => open?.({ ...target, kind: "step" })}>
          执行与交付记录
        </ActionButton>
        {step.session_id && (
          <ActionButton onClick={() => open?.({ ...target, kind: "round" })}>
            讨论与工具调用
          </ActionButton>
        )}
        {step.turn_id && (
          <ActionButton
            onClick={() => open?.({ ...target, kind: "task-view" })}
          >
            冻结输入
          </ActionButton>
        )}
      </div>
    </li>
  );
}

function Receipt({ request, projectId, row, readOnly }: Scope & { row: Row }) {
  const [raw, setRaw] = useState(false);
  const read = useReading(
    request,
    query,
    { project_id: projectId, id: row.improvement_request_id },
    !!row.improvement_request_id,
  );
  const d = read.value?.data;
  const judgement = d?.diagnosis?.judgement;
  const allocation = d?.allocations?.find(
    (a: Row) => a.root_instance_id === row.root_instance_id,
  );
  return (
    <>
      <ReadState {...read} />
      {(!row.improvement_request_id || (read.value && !d)) && (
        <p role="alert">关联请求不可读，仍可查看本次执行。</p>
      )}
      {d && (
        <>
          {row.improvement_kind === "diagnosis" ? (
            <>
              <h4>当次诊断结果</h4>
              {d.reason && <p>{d.reason}</p>}
              {judgement && (
                <>
                  <p>Agent 判断 · {judgement.cause}</p>
                  <p>建议 · {judgement.proposal}</p>
                  {judgement.citations?.map((v: Row, i: number) => (
                    <blockquote key={i}>
                      {v.quote} · {v.source}
                    </blockquote>
                  ))}
                </>
              )}
              <details>
                <summary>当次诊断依据</summary>
                <pre>{JSON.stringify(d.origin?.bundle, null, 2)}</pre>
              </details>
            </>
          ) : (
            <ImprovementReceipt
              request={request}
              projectId={projectId}
              id={row.improvement_request_id}
              readOnly={readOnly}
            />
          )}
          <details>
            <summary>执行身份与用量</summary>
            <p>
              根工作 {row.root_instance_id} · 请求 {row.improvement_request_id}
            </p>
            <p>Agent {row.steps?.[0]?.agent || row.agent_ref}</p>
            {allocation?.observations?.map((o: Row) => (
              <p key={o.turn_id}>
                {o.model_revision_id} · {o.turn_id}
              </p>
            ))}
            <p>
              Token {row.tokens?.toLocaleString() ?? "未知"} · 费用{" "}
              {allocation?.usage?.unknown_cost_turns === 0 &&
              Object.keys(allocation.usage.known_micros_by_currency || {})
                .length
                ? Object.entries(allocation.usage.known_micros_by_currency)
                    .map(([key, v]) => String(Number(v) / 1000000) + " " + key)
                    .join("、")
                : "未知"}
            </p>
          </details>
          <details onToggle={(e) => setRaw(e.currentTarget.open)}>
            <summary>原始回执</summary>
            {raw && (
              <pre>
                {JSON.stringify(
                  { diagnosis: d.diagnosis, allocation, reason: d.reason },
                  null,
                  2,
                )}
              </pre>
            )}
          </details>
        </>
      )}
    </>
  );
}

function Card({
  row,
  route,
  projectId,
  request,
  detail = false,
  readOnly,
}: Page & { row: Row; detail?: boolean }) {
  const domain = useContext(DomainProvider);
  const diagnosis = row.improvement_kind === "diagnosis";
  const go = (root: string) => route.push({ rsi_run: root });
  return (
    <article className="work-row improvement-run">
      <div className="work-row-heading">
        <strong>{improvementTitle(row)}</strong>
        <span data-status={row.result_status}>{result(row)}</span>
      </div>
      <p>
        {phases[row.improvement_kind] || row.improvement_kind}
        {diagnosis && row.attempt && " · 第 " + row.attempt + " 次"} · 工作流
        {states[row.status] || row.status} · {findingTime(row.created_at)}
      </p>
      {row.finding_id && (
        <p>
          出现 {row.occurrences} 次 · 当前问题
          {row.finding_status === "classified"
            ? "已有判断记录"
            : findingStatuses[row.finding_status] || row.finding_status}
        </p>
      )}
      {row.origin_root_id ? (
        <p>来源 · {row.origin_title || row.origin_root_id}</p>
      ) : (
        <p className="muted">来源工作未关联或暂不可读</p>
      )}
      {row.reason && !detail && <p>{row.reason}</p>}
      <div className="actions">
        {!detail && (
          <ActionButton onClick={() => go(row.root_instance_id)}>
            {diagnosis ? "执行记录与诊断结果" : "查看执行记录"}
          </ActionButton>
        )}
        {row.successor && (
          <ActionButton onClick={() => go(row.successor)}>
            查看后续诊断
          </ActionButton>
        )}
        {row.finding_id && (
          <ActionButton
            onClick={() =>
              route.push({
                rsi_finding: row.finding_id,
                history_offset: null,
                history_snapshot: null,
                rsi_run: null,
                rsi_page: "findings",
              })
            }
          >
            关联问题
          </ActionButton>
        )}
        {row.origin_root_id &&
          (domain ? (
            <ActionButton
              onClick={() =>
                domain.route.push({
                  tab: "execution",
                  root: row.origin_root_id,
                  feature_id: row.origin_owner_id,
                  detail: "overview",
                })
              }
            >
              来源工作
            </ActionButton>
          ) : (
            <a
              href={
                "?" +
                new URLSearchParams({
                  view: "operations",
                  project_id: projectId,
                  root: row.origin_root_id,
                })
              }
            >
              来源工作
            </a>
          ))}
      </div>
      {detail && (
        <>
          <Receipt {...{ request, projectId, row, readOnly }} />
          <WorkflowReader {...{ projectId, request }}>
            <ol>
              {row.steps?.map((step: Row) => (
                <StepLinks key={step.id} {...{ step, projectId }} />
              ))}
            </ol>
          </WorkflowReader>
          {row.truncated && <p>仅展示部分步骤</p>}
        </>
      )}
    </article>
  );
}

export function ImprovementExecutionView(props: Page & { root: string }) {
  const { projectId, request, root, route, revision } = props;
  const read = useReading(
    request,
    query,
    { project_id: projectId, view: "execution", root_instance_id: root },
    true,
    revision,
  );
  return (
    <section className="improvement-runs" aria-label="改进执行详情">
      <div className="actions">
        <ActionButton onClick={() => route.push({ rsi_run: null })}>
          返回列表
        </ActionButton>
        <ActionButton onClick={read.retry}>刷新执行</ActionButton>
      </div>
      <ReadState {...read} />
      {read.value && <Card key={root} {...props} row={read.value} detail />}
    </section>
  );
}

export function ImprovementExecutionList(
  props: Page & { finding?: string; origin?: string },
) {
  const { request, projectId, route, revision, finding, origin } = props;
  const p = route.params;
  const offsetKey = finding ? "history_offset" : "rsi_offset";
  const snapshotKey = finding ? "history_snapshot" : "rsi_snapshot";
  const offset = Number(p[offsetKey]) || 0;
  const limit = 10;
  const read = useReading(
    request,
    query,
    {
      project_id: projectId,
      view: "executions",
      finding_id: finding,
      origin_root_id: origin,
      limit,
      improvement_kind: finding ? undefined : p.rsi_kind || undefined,
      result_status: finding ? undefined : p.rsi_result || undefined,
      ...(offset ? { offset, snapshot: Number(p[snapshotKey]) } : {}),
    },
    true,
    revision,
  );
  const reset = { [offsetKey]: null, [snapshotKey]: null };
  return (
    <section aria-label="改进执行记录" className="improvement-runs">
      <div className="actions">
        {!finding && (
          <>
            <ActionSelect
              aria-label="执行类型"
              value={p.rsi_kind || ""}
              onChange={(e) =>
                route.push({
                  ...reset,
                  rsi_kind: e.currentTarget.value || null,
                })
              }
            >
              <option value="">全部类型</option>
              {Object.entries(phases).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </ActionSelect>
            <ActionSelect
              aria-label="执行结果"
              value={p.rsi_result || ""}
              onChange={(e) =>
                route.push({
                  ...reset,
                  rsi_result: e.currentTarget.value || null,
                })
              }
            >
              <option value="">全部结果</option>
              {Object.entries({ ...progress, ...states }).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </ActionSelect>
          </>
        )}
        <ActionButton onClick={read.retry}>刷新执行记录</ActionButton>
      </div>
      <ReadState {...read} />
      {read.value && !read.value.items?.length && <p>当前没有匹配的改进执行</p>}
      {read.value?.items?.map((row: Row) => (
        <Card {...props} key={row.root_instance_id} row={row} />
      ))}
      <div className="actions">
        {offset > 0 && (
          <ActionButton onClick={() => route.push(reset)}>
            返回执行首页
          </ActionButton>
        )}
        {offset > limit && (
          <ActionButton
            onClick={() => route.push({ [offsetKey]: String(offset - limit) })}
          >
            上一页执行
          </ActionButton>
        )}
        {read.value?.next_offset != null && (
          <ActionButton
            onClick={() =>
              route.push({
                [offsetKey]: String(read.value?.next_offset),
                [snapshotKey]: String(read.value?.snapshot),
              })
            }
          >
            下一页执行
          </ActionButton>
        )}
      </div>
    </section>
  );
}
