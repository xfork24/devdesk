import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const observations = {
  data_compatibility: "数据迁移时核对旧数据读写",
  exceptional_cases: "澄清需求时列出待确认的例外",
  stale_inputs: "交接时核对输入版本",
  independent_checks: "验收时独立检查实际产物",
  retry_effects: "重试前核对原操作回执",
};
const preferences = {
  observe: "持续观察本项目运行中的问题（只读）",
  diagnose: "用 GPT 只读诊断发现的问题",
  provide: "向同一 Agent 提供已分类的通用观察",
  receive: "参考同一 Agent 在其他项目的通用观察",
  auto_reflect: "新个人策略默认在匹配失败时反思",
  auto_adopt: "新个人策略默认在独立验收通过后采用",
};

type Props = {
  request: Request;
  projectId: string;
  entry?: Row;
  onChange?: () => void;
};
export function RsiExperience({ request, projectId, entry, onChange }: Props) {
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const [revision, refresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const target = entry?.snapshot_id || projectId;
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "experience", id: target },
    allowed,
    revision,
  );
  if (!allowed) return null;
  const current = read.value;
  if (!current) return read.error ? <p role="alert">{read.error}</p> : null;
  const data = current.data;
  async function apply(payload: Row) {
    if (busy || !current) return;
    setBusy(true);
    try {
      const result = await request("workflow.improvement.experience", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        target,
        expected_revision: current.revision,
        payload,
      });
      setMessage("已保存 · 版本 " + result.revision);
      refresh((n) => n + 1);
      onChange?.();
    } catch (e) {
      setMessage(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details>
      <summary>
        {entry
          ? data.classification === "general"
            ? "通用经验 · 仅提供概括"
            : "经验范围 · 仅本项目"
          : "跨项目经验与新策略默认值"}
      </summary>
      <p>
        {entry
          ? "原文、来源和分类依据留在本项目。只勾选可独立成立的通用观察，未勾选的内容留在本项目。"
          : "接收经验仅供参考。更改默认值只影响以后新建的个人策略。已有授权保持原样。"}
      </p>
      <ActionForm
        key={current.revision}
        onSubmit={(e) => {
          e.preventDefault();
          const form = new FormData(e.currentTarget);
          const selected = form.getAll("observations");
          void apply(
            entry
              ? {
                  agent_ref: entry.agent_revision_id,
                  reason: form.get("reason"),
                  observations: selected,
                }
              : {
                  preferences: {
                    ...Object.fromEntries(
                      Object.keys(preferences).map((k) => [k, form.has(k)]),
                    ),
                    blocked: selected,
                  },
                },
          );
        }}
      >
        {!entry && (
          <div className="actions">
            {Object.entries(preferences).map(([key, label]) => (
              <label key={key}>
                <input type="checkbox" name={key} defaultChecked={data[key]} />
                {label}
              </label>
            ))}
          </div>
        )}
        <p>{entry ? "可供本人参考的观察" : "本项目屏蔽的观察"}</p>
        <div className="actions">
          {Object.entries(observations).map(([key, label]) => (
            <label key={key}>
              <input
                type="checkbox"
                name="observations"
                value={key}
                defaultChecked={(entry
                  ? data.observations
                  : data.blocked
                )?.includes(key)}
              />
              {label}
            </label>
          ))}
        </div>
        {entry && (
          <label>
            分类依据
            <input
              required
              name="reason"
              maxLength={512}
              defaultValue={data.reason}
            />
          </label>
        )}
        <div className="actions">
          <ActionButton type="submit" disabled={busy}>
            {entry ? "保存分类" : "保存经验设置"}
          </ActionButton>
          {entry && data.classification === "general" && (
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => apply({ withdraw: true })}
            >
              撤回通用观察
            </ActionButton>
          )}
        </div>
      </ActionForm>
      {message && <p role="status">{message}</p>}
    </details>
  );
}
