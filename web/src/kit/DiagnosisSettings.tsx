import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Row } from "../sdk/rpc-types";
import { AgentWait } from "./AgentWait";
import { RevisionSelect } from "./configuration-ui";
import type { ImprovementPreferences } from "./improvement-preferences";

export function DiagnosisSettings({
  data,
  diagnosis,
  busy,
  allowed,
  save,
}: ImprovementPreferences) {
  const [draft, setDraft] = useState<string>();
  const [filter, setFilter] = useState("");
  const agents: Row[] = diagnosis?.agents ?? [];
  const legacy = !!data?.diagnosis_runtime;
  const saved = data?.diagnosis_agent_ref;
  const family = (id?: string) => id?.split(":").slice(0, -1).join(":");
  // The Host uses the newest revision of the chosen combination.
  const current =
    (saved && family(saved) === family(diagnosis?.agent_ref)
      ? diagnosis?.agent_ref
      : saved) ?? (legacy ? diagnosis?.agent_ref : "");
  const chosen = draft ?? current ?? "";
  const choices = agents.filter(
    (row) =>
      row.id === chosen ||
      [row.name, row.model_ref, row.harness_ref]
        .join(" ")
        .toLowerCase()
        .includes(filter.trim().toLowerCase()),
  );
  const effective = agents.find((row) => row.id === diagnosis?.agent_ref);
  if (!data) return null;
  return (
    <div className="improvement-switches">
      <label className="improvement-check">
        <input
          type="checkbox"
          checked={Boolean(data.observe)}
          disabled={busy || !allowed}
          onChange={(event) => void save({ observe: event.target.checked })}
        />
        自动发现问题
      </label>
      <label className="improvement-check">
        <input
          type="checkbox"
          checked={Boolean(data.observe && data.diagnose)}
          disabled={busy || !allowed || !data.observe}
          onChange={(event) => void save({ diagnose: event.target.checked })}
        />
        自动诊断问题
      </label>
      <label className="improvement-check">
        <input
          type="checkbox"
          checked={Boolean(data.observe && data.diagnose && data.auto_learn)}
          disabled={busy || !allowed || !data.observe || !data.diagnose}
          onChange={(event) => void save({ auto_learn: event.target.checked })}
        />
        岗位自身的问题，按诊断结论自动记为经验，不再逐条确认
      </label>
      {diagnosis && data.observe && data.diagnose && (
        <fieldset className="diagnosis-agent" disabled={busy || !allowed}>
          <legend>只读诊断</legend>
          <label className="improvement-check">
            <input
              type="checkbox"
              checked={Boolean(data.background_diagnosis)}
              onChange={(event) =>
                void save({ background_diagnosis: event.target.checked })
              }
            />
            允许业务运行期间进行只读诊断
          </label>
          <p className="muted">
            每个项目同时只诊断一个问题。通常等待十分钟无新增记录。开启后，同一问题持续出现满二十分钟也可排队诊断。关闭后只在项目空闲时诊断。
          </p>
          {agents.length > 5 && (
            <input
              type="search"
              aria-label="搜索诊断 Agent"
              placeholder="按名称、模型或 Harness 搜索"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
            />
          )}
          <RevisionSelect
            label="问题诊断 Agent"
            records={
              chosen && !agents.some((r) => r.id === chosen)
                ? [
                    ...choices,
                    {
                      id: chosen,
                      name: "原绑定不可用",
                      version: chosen.split(":").pop(),
                    },
                  ]
                : choices
            }
            catalogHistory={false}
            emptyLabel="平台默认"
            value={chosen}
            onChange={setDraft}
          />
          <p className="muted">
            {diagnosis.blocked ||
              (effective
                ? "当前生效 · " + effective.name + " · v" + effective.version
                : "尚无可用的诊断 Agent")}
            {effective && (
              <>
                {" "}
                · Harness {effective.harness_ref} · 模型 {effective.model_ref}
              </>
            )}
            {legacy && " · 沿用旧运行组合"}
          </p>
          <AgentWait wait={diagnosis.wait} />
          <p className="muted">
            仅用于后续只读诊断，使用所选模型的额度。平台默认固定使用 Codex 与
            GPT-6.3 Astra High，不随项目主管变化。
          </p>
          {(chosen || legacy) && (
            <ActionButton type="button" onClick={() => setDraft("")}>
              恢复平台默认
            </ActionButton>
          )}
          {draft !== undefined && (
            <ActionButton
              type="button"
              disabled={draft === current && !legacy}
              onClick={async () => {
                if (
                  await save({
                    diagnosis_agent_ref: draft || null,
                    diagnosis_runtime: undefined,
                  })
                ) {
                  setDraft(undefined);
                  setFilter("");
                }
              }}
            >
              保存诊断设置
            </ActionButton>
          )}
        </fieldset>
      )}
    </div>
  );
}
