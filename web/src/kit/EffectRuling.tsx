import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";

export type Ruling = {
  resolution: "not_applied" | "applied";
  evidence: string;
};

/**
 * For a step that was cut off and whose effect the platform cannot establish. Only
 * somebody who looked at the target system can say whether it took effect.
 */
export function EffectRuling({
  busy,
  cancelling,
  onRule,
}: {
  busy: boolean;
  cancelling: boolean;
  onRule: (ruling: Ruling) => void | Promise<void>;
}) {
  const [resolution, setResolution] = useState<Ruling["resolution"] | "">("");
  const [evidence, setEvidence] = useState("");
  return (
    <details>
      <summary>人工核对结果</summary>
      <p className="muted">
        平台查不到中断前的操作是否生效时，请到目标系统核对，再在这里写明结果。
        {cancelling
          ? "提交后流程会继续完成取消。"
          : "确认未生效后可以重试，确认已生效则按返工处理，不会重复执行。"}
      </p>
      <label>
        核对结果
        <select
          value={resolution}
          onChange={(event) =>
            setResolution(event.target.value as Ruling["resolution"])
          }
        >
          <option value="">请选择</option>
          <option value="not_applied">没有生效</option>
          <option value="applied">已经生效</option>
        </select>
      </label>
      <label>
        核对依据
        <textarea
          maxLength={4096}
          value={evidence}
          onChange={(event) => setEvidence(event.target.value)}
        />
      </label>
      <ActionButton
        type="button"
        disabled={busy || !resolution || !evidence.trim()}
        onClick={() => {
          if (resolution)
            void onRule({ resolution, evidence: evidence.trim() });
        }}
      >
        提交核对结果
      </ActionButton>
    </details>
  );
}
