import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { observations } from "./improvement-labels";
import { useReading } from "./reading-state";

type Props = {
  request: Request;
  projectId: string;
  entry: Row;
};

/** Decides what of one stored experience may be offered outside its project. */
export function RsiExperience({ request, projectId, entry }: Props) {
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const [revision, refresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const target = entry.snapshot_id;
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
    } catch (e) {
      setMessage(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details>
      <summary>
        {data.classification === "general"
          ? "通用经验 · 仅提供概括"
          : "经验范围 · 仅本项目"}
      </summary>
      <p>
        原文、来源和分类依据留在本项目。只勾选可独立成立的通用观察，未勾选的内容留在本项目。
      </p>
      <ActionForm
        key={current.revision}
        onSubmit={(e) => {
          e.preventDefault();
          const form = new FormData(e.currentTarget);
          void apply({
            agent_ref: entry.agent_revision_id,
            reason: form.get("reason"),
            observations: form.getAll("observations"),
          });
        }}
      >
        <p>可供本人参考的观察</p>
        <div className="actions">
          {Object.entries(observations).map(([key, label]) => (
            <label key={key}>
              <input
                type="checkbox"
                name="observations"
                value={key}
                defaultChecked={data.observations?.includes(key)}
              />
              {label}
            </label>
          ))}
        </div>
        <label>
          分类依据
          <input
            required
            name="reason"
            maxLength={512}
            defaultValue={data.reason}
          />
        </label>
        <div className="actions">
          <ActionButton type="submit" disabled={busy}>
            保存分类
          </ActionButton>
          {data.classification === "general" && (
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
