import { useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";

const labels: Record<string, string> = {
  input: "补充说明",
  reason: "审批意见",
  suggestion: "单独提交改进建议（可选）",
  intent: "处理方式",
  supplement: "补充已确定的事实",
  change_requirements: "改变已签需求，停止旧修订",
  approve: "确认并签署",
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
};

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

export function ServiceDecision({
  item,
  request,
  scope,
  busy,
  submit,
}: {
  item: Row;
  request: Request;
  scope: Row;
  busy: boolean;
  submit: (payload: Row) => Promise<void>;
}) {
  const [uploading, setUploading] = useState(false);
  const [error, setError] = useState("");
  const [attempt] = useState(() => crypto.randomUUID());
  const i = item.interaction,
    properties = i.schema?.properties ?? {};
  const keys = Object.keys(properties);
  if (keys.some((k) => properties[k].type !== "string" && !properties[k].enum))
    return <p>请在相应业务页面核对材料后办理此待办。</p>;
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
          for (const k of keys) if (data.get(k)) answer[k] = data.get(k);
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
      {keys.map((k) => (
        <label key={k}>
          {labels[k] ?? k}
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
      ))}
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
