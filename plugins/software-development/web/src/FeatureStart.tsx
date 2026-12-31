import { useState } from "react";
import {
  ActionButton,
  ActionSelect,
  type Request,
  type Row,
  displayText,
} from "@devdesk/web-sdk";
import { StartWithRules, useReading } from "@devdesk/web-kit";

const modes: Record<string, string> = {
  "agent-auto": "Agent 全自动调度",
  "agent-workflow": "工作流式 Agent 调度",
  rust: "Rust 自动调度",
  manual: "人工控制",
};

export function SchedulingOptions() {
  return Object.entries(modes).map(([key, label]) => (
    <option key={key} value={key}>
      {label}
    </option>
  ));
}

export function FeatureStart({
  request,
  project,
  owner,
  disabled,
  start,
}: {
  request: Request;
  project: string;
  owner: string;
  disabled: boolean;
  start: (payload: Row) => Promise<unknown>;
}) {
  const [mode, setMode] = useState("");
  const selection = useReading(request, "query.work_configuration", {
    project_id: project,
    owner_id: owner,
    view: "start",
  });
  const saved = selection.value?.configuration;
  const inherited = modes[saved?.data.orchestration?.mode];
  const source = saved?.type === "work_configuration" ? "工作" : "项目";
  const pin = { work_configuration_ref: saved?.id };
  return (
    <section className="panel" aria-label="启动 Feature">
      <div className="panel-heading">
        <div>
          <h3>Feature 尚未启动</h3>
          <p>本次选择只适用于此 Feature，启动后保留所选调度模式。</p>
        </div>
        {selection.loading ? (
          <p role="status">正在读取调度配置…</p>
        ) : !saved?.id || !inherited || selection.error ? (
          <p role="alert">
            {selection.error
              ? displayText(selection.error)
              : "请先在项目配置中保存执行规范和调度方式。"}
            <ActionButton onClick={selection.retry}>重新读取</ActionButton>
          </p>
        ) : (
          <label>
            本次调度方式
            <ActionSelect
              disabled={disabled}
              value={mode}
              onChange={(event) => setMode(event.target.value)}
            >
              <option value="">
                沿用{source}配置（{inherited}）
              </option>
              <SchedulingOptions />
            </ActionSelect>
          </label>
        )}
        <ActionButton
          className="primary"
          disabled={disabled || !saved?.id || !inherited}
          onClick={() =>
            void start({ ...pin, ...(mode && { mode }) }).catch(() => {})
          }
        >
          启动 Feature
        </ActionButton>
      </div>
      <StartWithRules
        project={project}
        disabled={disabled || !saved?.id || !inherited}
        start={(rule_handoff) =>
          start({ ...pin, mode: "agent-auto", rule_handoff })
        }
      />
    </section>
  );
}
