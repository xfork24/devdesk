import { useState } from "react";
import { ActionButton } from "@devdesk/web-sdk";

export function PlatformIntake({
  project,
  repository,
  disabled,
  open,
}: {
  project: string;
  repository: string;
  disabled: boolean;
  open: (draft: string) => void;
}) {
  const [text, setText] = useState("");
  return (
    <details className="panel">
      <summary>从接入项目导入平台需求</summary>
      <p>
        目标项目 {project} · {repository}
        。请核对接入团队的确认记录与共享范围，已有需求请继续原 Feature。
      </p>
      <label>
        平台 Feature 草案
        <textarea
          rows={4}
          value={text}
          onChange={(e) => setText(e.currentTarget.value)}
        />
      </label>
      <ActionButton
        disabled={disabled || !text.trim()}
        onClick={() => open(text)}
      >
        预填新 Feature
      </ActionButton>
    </details>
  );
}
