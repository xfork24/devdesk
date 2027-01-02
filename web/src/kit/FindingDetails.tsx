import { useState } from "react";
import { ImprovementReceipt } from "./ImprovementReceipt";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import type { Row } from "../sdk/rpc-types";
import { Deployed } from "./FindingAction";
import {
  correctable,
  findingTime,
  useFinding,
  type FindingProps,
  type SendDecision,
} from "./finding-state";
import {
  findingCategories,
  findingJudges,
  findingSignals,
  findingStatuses,
  reason,
} from "./improvement-labels";
import { LinkedFindings, RepairStages } from "./FindingProgress";
import { useReading } from "./reading-state";

/** The step that went wrong as a workflow of its own, with its frozen inputs as a first case.
 * An evaluation policy can then compare the old and the new method on it. */
function Replay({ request, projectId, finding }: FindingProps) {
  const [open, setOpen] = useState(false);
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "replay", id: finding.id },
    open,
  );
  const view = read.value;
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>只重放这一步</summary>
      {read.error && <p role="alert">{read.error}</p>}
      {view && !view.replayable && <p role="status">不能重放：{view.reason}</p>}
      {view?.replayable && (
        <>
          <p>
            步骤 {view.step}{" "}
            可以只凭冻结输入重跑，只读，不影响业务。把下面的流程登记为评测流程，再加入
            {view.still_needed.join("和")}，即可比较改前与改后。
          </p>
          <details>
            <summary>单步流程</summary>
            <pre>{JSON.stringify(view.document, null, 2)}</pre>
          </details>
          <details>
            <summary>原问题用例</summary>
            <pre>{JSON.stringify(view.case, null, 2)}</pre>
          </details>
        </>
      )}
    </details>
  );
}

/** A request that stopped never repairs anything: the finding goes back to be handed over again.
 * The finding itself may know that it stopped, also when the other project cannot be read. */
function StoppedRepair({
  request,
  finding,
  send,
}: Pick<FindingProps, "request" | "finding"> & { send: SendDecision }) {
  const { status, repair } = finding.data;
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: repair?.project_id, id: repair?.request_id },
    status !== "watching" && Boolean(repair?.request_id && repair.project_id),
    status,
  );
  const work: Row | undefined = read.value?.data;
  const stopped =
    status === "repair_blocked" ||
    (status === "repairing" && work?.status === "blocked");
  if (!stopped) return null;
  const code: string | undefined =
    repair?.stop?.reason_code || work?.reason_code;
  const why = `修复请求已停止：${
    work?.reason || reason[code ?? ""] || code || "未说明原因"
  }`;
  return (
    <div>
      <p role="alert">{why}</p>
      <ActionButton
        type="button"
        onClick={() =>
          void send(finding, {
            action: "return",
            reason: why.slice(0, 600),
          })
        }
      >
        退回待处理，重新转交
      </ActionButton>
    </div>
  );
}

/** Judges a finding by hand, or corrects the diagnosis. */
export function Judge({ finding, send }: { finding: Row; send: SendDecision }) {
  const { category, disposition } = finding.data;
  return (
    <ActionForm
      className="form-grid"
      onSubmit={(event) => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        void send(finding, {
          action: "judge",
          category: form.get("category"),
          disposition: form.get("disposition"),
          reason: String(form.get("reason")).trim(),
        });
      }}
    >
      <label>
        类别
        <select name="category" defaultValue={category || "platform"}>
          {Object.entries(findingCategories).map(([key, label]) => (
            <option key={key} value={key}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        处置
        <select name="disposition" defaultValue={disposition || "repair"}>
          <option value="repair">需要修复</option>
          <option value="none">不处理</option>
        </select>
      </label>
      <label>
        理由
        <input required name="reason" maxLength={600} />
      </label>
      <ActionButton type="submit">保存判断</ActionButton>
    </ActionForm>
  );
}

/** Where the repairs of a finding stand. */
function Repairs({ data }: { data: Row }) {
  const { repair } = data;
  const past: Row[] = data.repairs || [];
  return (
    <>
      {past.map((row) => (
        <p key={row.round}>
          {row.returned
            ? `第 ${row.round} 次转交没有完成，${findingTime(row.returned.at)} 退回：${row.returned.reason}`
            : `第 ${row.round} 次修复（${row.version}）没有根治，${findingTime(row.recurred_at)} 再次出现`}
        </p>
      ))}
      {repair && (
        <p>
          {repair.lesson_id
            ? `经验教训 ${repair.lesson_id}`
            : repair.request_id
              ? `修复请求 ${repair.request_id}，项目 ${repair.project_id}`
              : "直接在源码修复"}
          {repair.version &&
            ` · 版本 ${repair.version}，${findingTime(repair.deployed_at)} 上线，之后正常 ${repair.clean || 0} 次`}
          {repair.closed &&
            ` · ${repair.closed.by?.kind === "improvement_request" ? "核查后无需改动" : "人工结束"}：${repair.closed.reason}`}
        </p>
      )}
    </>
  );
}

/** What stands behind a finding, and the rarer things a person can do with it. */
export function FindingDetails({
  request,
  projectId,
  finding,
  send,
  allowed,
  onOpen,
}: FindingProps & {
  send: SendDecision;
  allowed: boolean;
  onOpen?: (id: string) => void;
}) {
  const { data } = finding;
  const read = useFinding({ request, projectId, finding });
  const evidence: Row[] = read.value?.evidence || [];
  const running = ["repairing", "repair_blocked", "watching"].includes(
    data.status,
  );
  return (
    <div className="finding-details">
      <dl>
        <dt>现象</dt>
        <dd>
          {findingSignals[data.signal] || data.signal}
          {data.form && `：${data.form}`}
        </dd>
        <dt>判断</dt>
        <dd>
          {data.judged
            ? `${findingCategories[data.category] || data.category} · ${
                data.disposition === "none" ? "不处理" : "需要修复"
              } · ${data.judged.finding_id ? "随同因问题一起判断" : findingJudges[data.judged.by] || data.judged.by}`
            : findingStatuses[data.status] || data.status}
        </dd>
        {data.proposal && (
          <>
            <dt>建议</dt>
            <dd>{data.proposal}</dd>
          </>
        )}
        <dt>时间</dt>
        <dd>
          首次 {findingTime(data.first)}，最近 {findingTime(data.last)}
        </dd>
      </dl>
      <LinkedFindings
        data={data}
        linked={read.value?.linked || []}
        onOpen={onOpen}
      />
      <RepairStages request={request} projectId={projectId} data={data} />
      <Repairs data={data} />
      {data.status === "classified" &&
        data.disposition === "repair" &&
        data.failure_claim && (
          <p role="status">
            已命中失败策略。
            {data.failure_claim.requests?.length === 1
              ? `关联请求 ${data.failure_claim.requests[0]}`
              : data.failure_claim.requests?.length
                ? "多个改进请求命中，请核对策略范围。"
                : "尚无可关联的请求，请查看触发门槛、冷却期和策略冲突。"}
          </p>
        )}
      {data.repair?.by?.kind === "project_policy" &&
        data.repair.project_id === projectId && (
          <>
            <p>
              {data.repair.route === "failure_policy"
                ? "已关联原失败策略的请求"
                : "已按项目授权自动立项"}{" "}
              · 授权修订 {data.repair.by.policy_revision}
            </p>
            <ImprovementReceipt
              request={request}
              projectId={projectId}
              id={data.repair.request_id}
              inFinding
              readOnly={!allowed}
              streamGeneration={finding.revision}
            />
            {data.repair.proof && (
              <details>
                <summary>
                  原请求签收与观察证据（{data.repair.clean ?? 0} / 3）
                </summary>
                <p>签收回执 {data.repair.proof.feedback}</p>
                <ol>
                  {(data.repair.confirmed_runs ?? []).map((r: Row) => (
                    <li key={r.instance_id}>
                      {findingTime(r.at)} · {r.workflow_ref} · {r.instance_id}
                    </li>
                  ))}
                </ol>
              </details>
            )}
          </>
        )}
      {read.error && <p role="alert">{read.error}</p>}
      {!read.value && !read.error && <p role="status">正在读取证据…</p>}
      {evidence.length > 0 && (
        <ul>
          {evidence.map((row) => (
            <li key={row.id}>
              {findingTime(row.at)} · 记录 {row.evidence}
            </li>
          ))}
          {read.value?.next_after && <li>较早的证据未在此列出</li>}
        </ul>
      )}
      {!["platform", "external"].includes(data.category) && (
        <Replay request={request} projectId={projectId} finding={finding} />
      )}
      {allowed && running && (
        <ActionForm
          className="actions"
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            void send(finding, {
              action: "close",
              reason: String(form.get("reason")).trim(),
            });
          }}
        >
          <label>
            结束理由
            <input required name="reason" maxLength={600} />
          </label>
          <ActionButton type="submit">结束观察</ActionButton>
        </ActionForm>
      )}
      {allowed && running && (
        <StoppedRepair request={request} finding={finding} send={send} />
      )}
      {allowed && correctable(data) && (
        <details>
          <summary>标记为已修复</summary>
          <p className="muted">
            适用于没有转交、直接在源码修好的问题。同一根因的问题一起标记，再次出现会自动重新打开。
          </p>
          <Deployed finding={finding} send={send} />
        </details>
      )}
      {allowed && !running && data.status !== "diagnosing" && (
        <details>
          <summary>改判或重新诊断</summary>
          <Judge finding={finding} send={send} />
          <ActionButton
            type="button"
            onClick={() => send(finding, { action: "diagnose" })}
          >
            重新诊断
          </ActionButton>
        </details>
      )}
    </div>
  );
}
