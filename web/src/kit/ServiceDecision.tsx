import { useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";
import { DecisionCard } from "./DecisionOpinion";

const labels: Record<string, string> = {
  input: "补充说明",
  reason: "审批意见",
  suggestion: "单独提交改进建议（可选）",
  intent: "处理方式",
  supplement: "补充已确定的事实",
  change_requirements: "改变已签需求，停止旧修订",
  approve: "确认并签署",
  reject: "拒绝",
  return: "退回修改",
  answer: "提交答复",
  confirm: "确认",
  requester: "申请人",
  reviewer: "复核人员",
  approver: "业务签署人",
  developer_authorizer: "研发授权人",
  release_approver: "上线负责人",
  supported: "符合预期",
  refuted: "反例推翻了假设",
  conditional: "需满足条件",
  insufficient: "依据不足",
  implementation: "退回实现",
  model: "退回业务设计",
  target: "退回到",
  retest: "复测用例",
};

type Props = {
  item: Row;
  request: Request;
  scope: Row;
  busy: boolean;
  submit: (payload: Row) => Promise<void>;
};

/** How an answer field is edited: free text, a fixed choice, a table of
 * text values keyed by name (for example "<row>:<field>"), or raw JSON. */
function fieldKind(schema: Row): "text" | "enum" | "map" | "json" {
  if (schema?.enum) return "enum";
  if (schema?.type === "string") return "text";
  if (
    schema?.type === "object" &&
    !schema.properties &&
    schema.additionalProperties?.type === "string"
  )
    return "map";
  return "json";
}

const awaited: Record<string, string> = {
  requester: "申请人",
  reviewer: "评审人",
  team: "负责团队",
};

/** A question that is answered outside this request. One that this request
 * takes is its own form on the page. */
export function ServiceAwaiting({ item }: { item: Row }) {
  const awaiting = item.progress?.awaiting;
  if (awaiting?.answer_at !== "team") return null;
  return (
    <section aria-label="待答复的问题" role="status">
      <p>
        正在等{awaited[awaiting.from] ?? "有关人员"}答复，答复位置：
        {awaiting.where}
      </p>
      <blockquote>{awaiting.question}</blockquote>
    </section>
  );
}

export function ServiceProgress({ item }: { item: Row }) {
  const p = item.progress;
  if (!p?.model_revision) return null;
  return (
    <section aria-label="办理进度">
      <p>
        模型第 {p.model_revision} 版 ·{" "}
        {[p.activity, p.waiting_for, p.responsible_role]
          .filter(Boolean)
          .join(" · ")}
      </p>
      {p.held?.map((row: Row, index: number) => (
        <div key={index} role="status">
          <p>{row.reason}</p>
          <ul>
            {row.items?.map((item: Row) => (
              <li key={item.id}>
                {item.reason}
                {item.responsible_step
                  ? "（" + item.responsible_step + "）"
                  : ""}
              </li>
            ))}
          </ul>
        </div>
      ))}
      {p.milestones?.length > 0 && <p>已完成 {p.milestones.join("、")}</p>}
      {p.changes?.length > 0 && <p>本版变更 {p.changes.join("、")}</p>}
      {p.open_questions?.length > 0 && (
        <p>待核实 {p.open_questions.join("、")}</p>
      )}
      {p.findings?.map((x: Row, i: number) => (
        <details key={i}>
          <summary>
            {x.activity} · 第 {x.model_revision} 版 ·{" "}
            {labels[x.conclusion] ?? x.conclusion}
          </summary>
          <p>{[...(x.findings ?? []), ...(x.limitations ?? [])].join(" ")}</p>
          {x.cases?.map((sample: Row, j: number) => (
            <p key={j}>
              样例 {j + 1} 预期 {JSON.stringify(sample.expected)} 实际{" "}
              {JSON.stringify(sample.actual)}
            </p>
          ))}
        </details>
      ))}
      {p.branches?.length > 0 && (
        <details>
          <summary>分支进展</summary>
          {p.branches.map((branch: Row, i: number) => (
            <p key={i}>
              {branch.name} · 第 {branch.revision} 轮 · {branch.status}
            </p>
          ))}
        </details>
      )}
      {item.result?.instructions && <p>{item.result.instructions}</p>}
      {item.effects?.length > 0 && (
        <details>
          <summary>已发生的影响</summary>
          <pre>{JSON.stringify(item.effects, null, 2)}</pre>
        </details>
      )}
    </section>
  );
}

/** A pending signature that carries the platform's opinion. */
function OpinionDecision({ item, busy, submit }: Props) {
  const [attempt] = useState(() => crypto.randomUUID());
  const i = item.interaction;
  const properties: Row = i.schema?.properties ?? {};
  const file = item.files?.find((f: Row) => f.file_id === i.data.file_id);
  return (
    <section aria-label={i.data.label}>
      <h4>
        {i.data.label} · {labels[i.role] ?? i.role}
      </h4>
      <p>{i.data.question}</p>
      <DecisionCard
        opinion={i.data.opinion}
        grants={i.data.grants}
        actions={i.actions}
        acceptLabel={i.data.accept_label}
        reasonLabel="审批意见"
        busy={busy}
        fields={
          <>
            {properties.target && (
              <label>
                {labels.target}
                <select name="target">
                  {properties.target.enum.map((v: string) => (
                    <option key={v} value={v}>
                      {labels[v] ?? v}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {properties.retest && (
              <label>
                {labels.retest}（可选，JSON）
                <textarea name="retest" rows={4} />
              </label>
            )}
          </>
        }
        evidence={
          <p>
            送审稿 {file?.name ?? ""} · SHA-256 {i.data.sha256}
          </p>
        }
        onDecide={async (action, reason, form) => {
          const answer: Row = reason ? { reason } : {};
          if (action === "return") {
            const target = form.get("target");
            if (target) answer.target = target;
            const retest = String(form.get("retest") ?? "").trim();
            if (retest) answer.retest = JSON.parse(retest);
          }
          await submit({
            interaction_id: i.interaction_id,
            revision: i.revision,
            action,
            command_id: attempt + "-" + action,
            answer,
            sha256: i.data.sha256,
          });
        }}
      />
    </section>
  );
}

export function ServiceDecision(props: Props) {
  return props.item.interaction.data?.opinion ? (
    <OpinionDecision {...props} />
  ) : (
    <InteractionForm {...props} />
  );
}

function InteractionForm({ item, request, scope, busy, submit }: Props) {
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState("");
  const [attempt] = useState(() => crypto.randomUUID());
  const i = item.interaction,
    properties: Row = i.schema?.properties ?? {};
  const keys = Object.keys(properties);
  // The handler may offer a prefilled answer in data.prefill, shaped like the
  // answer schema; the person edits it instead of retyping every value.
  const prefill: Row = i.data?.prefill ?? {};
  const [maps, setMaps] = useState<Record<string, Record<string, string>>>(() =>
    Object.fromEntries(
      keys
        .filter((k) => fieldKind(properties[k]) === "map")
        .map((k) => [k, { ...(prefill[k] ?? {}) }]),
    ),
  );
  const context = Object.fromEntries(
    Object.entries(i.data ?? {}).filter(
      ([k]) =>
        !["prefill", "label", "question", "sha256", "options"].includes(k),
    ),
  );
  return (
    <form
      onSubmit={async (event) => {
        event.preventDefault();
        if (uploading || busy) return;
        const action = (
          event.nativeEvent as SubmitEvent
        ).submitter?.getAttribute("value");
        const data = new FormData(event.currentTarget);
        setUploading(true);
        setError("");
        try {
          const answer: Row = {};
          for (const k of keys) {
            const kind = fieldKind(properties[k]);
            if (kind === "map") answer[k] = maps[k] ?? {};
            else if (kind === "json") {
              const text = String(data.get("json:" + k) ?? "").trim();
              if (text) answer[k] = JSON.parse(text);
            } else if (data.get(k)) answer[k] = data.get(k);
          }
          if (action === "return" && properties.reason && !answer.reason)
            throw Error("请填写退回依据。");
          const ids = [];
          for (const file of data.getAll("attachment"))
            if (file instanceof File && file.size) {
              const receipt = await request("bridge.service.upload", {
                ...scope,
                purpose: "input",
                file,
                command_id: crypto.randomUUID(),
              });
              ids.push(receipt.file_id);
            }
          await submit({
            interaction_id: i.interaction_id,
            revision: i.revision,
            action,
            command_id: attempt + "-" + action,
            answer,
            sha256: i.data.sha256,
            ...(ids.length ? { files: ids } : {}),
          });
        } catch (e) {
          setError(String(e));
        } finally {
          setUploading(false);
        }
      }}
    >
      <h4>
        {i.data.label ?? labels[i.role]} · {labels[i.role] ?? i.role}
      </h4>
      <p>{i.data.question}</p>
      {i.data.options?.length > 0 && (
        <p>可选方案 {i.data.options.join("、")}</p>
      )}
      {i.data.sha256 && <small>送审稿 SHA-256 {i.data.sha256}</small>}
      {Object.keys(context).length > 0 && (
        <details>
          <summary>待办内容</summary>
          <pre>{JSON.stringify(context, null, 2)}</pre>
        </details>
      )}
      {keys.map((k) =>
        fieldKind(properties[k]) === "map" ? (
          <fieldset key={k}>
            <legend>{properties[k].description ?? labels[k] ?? k}</legend>
            {Object.keys(maps[k] ?? {}).length === 0 && (
              <p>没有需要填写的项。</p>
            )}
            {Object.entries(maps[k] ?? {}).map(([entry, value]) => (
              <label key={entry}>
                {entry}
                <input
                  value={value}
                  onChange={(event) =>
                    setMaps({
                      ...maps,
                      [k]: { ...maps[k], [entry]: event.target.value },
                    })
                  }
                />
              </label>
            ))}
          </fieldset>
        ) : fieldKind(properties[k]) === "json" ? (
          <label key={k}>
            {properties[k].description ?? labels[k] ?? k}（JSON）
            <textarea
              name={"json:" + k}
              rows={6}
              defaultValue={
                k in prefill ? JSON.stringify(prefill[k], null, 2) : ""
              }
            />
          </label>
        ) : (
          <label key={k}>
            {labels[k] ?? properties[k].description ?? k}
            {properties[k].enum ? (
              <select name={k}>
                {properties[k].enum.map((v: string) => (
                  <option key={v} value={v}>
                    {labels[v] ?? v}
                  </option>
                ))}
              </select>
            ) : (
              <textarea
                name={k}
                required={i.schema.required?.includes(k)}
                maxLength={properties[k].maxLength}
              />
            )}
          </label>
        ),
      )}
      {i.attachments && (
        <label>
          补充材料
          <input name="attachment" type="file" multiple />
        </label>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        {i.actions.map((action: string) => (
          <button
            type="submit"
            key={action}
            value={action}
            disabled={busy || uploading}
          >
            {labels[action] ?? action}
          </button>
        ))}
      </div>
    </form>
  );
}
