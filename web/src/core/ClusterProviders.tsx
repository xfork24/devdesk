import type { FormEvent } from "react";
import type { Row } from "../sdk/rpc-types";
import { ManagerSection } from "../kit/ManagerPage";

const reasons: Record<string, string> = {
  selected: "已选用",
  eligible: "满足要求",
  lock: "不符合版本锁定",
  grant: "未获授权",
  busy: "不健康或容量不足",
  boundary: "部署位置不符",
  contract: "能力不符",
  budget: "超出剩余预算",
  transaction: "缺少防重或核对能力",
  quality: "质量证据不足",
};

export function ClusterProviders({
  current,
  busy,
  save,
}: {
  current: Row;
  busy: boolean;
  save: (changes: Row) => void;
}) {
  const { policy, binding } = current;
  const lock = policy.selection?.lock ?? {};
  const valid = [
    current.revision,
    policy.budget_micros,
    current.reserved_micros,
  ].every(Number.isSafeInteger);
  function update(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    const value = (key: string) => String(form.get(key) ?? "").trim();
    const next = {
      ...policy,
      enabled: form.has("enabled"),
      concurrency: Number(value("concurrency")),
      budget_micros: Number(value("budget")),
    };
    const pinned = Object.fromEntries(
      ["provider", "model", "revision"]
        .map((k) => [k, value(k)])
        .filter(([, v]) => v),
    );
    // Replacing legacy defaults with an explicit strategy changes fallback order.
    // Preserve implicit selection unless an administrator actually edits it.
    if (policy.selection || Object.keys(pinned).length || value("strategy")) {
      next.selection = {
        ...(policy.selection ?? {
          contract: "ocr/1",
          capabilities: ["image-input"],
          regions: ["local"],
        }),
        strategy: value("strategy") || "quality",
        lock: pinned,
      };
    }
    save(next);
  }
  return (
    <ManagerSection
      title="OCR 部署策略"
      note={"策略版本 " + current.revision}
      open
    >
      <p>
        运行 {current.running} / {policy.concurrency} · 已预留{" "}
        {current.reserved_micros} / {policy.budget_micros} 微单位
      </p>
      {binding ? (
        <>
          <p>
            已锁定 {binding.provider} · {binding.model} · {binding.revision}
            （策略版本 {binding.revision_id}）
          </p>
          {binding.state === "awaiting_receipt" && (
            <p role="alert">已发出识别请求，回执待核对。请勿重新提交。</p>
          )}
          <ul>
            {binding.candidates.map((c: Row) => (
              <li key={c.index}>
                {c.provider} · {c.model} / {c.revision} ·{" "}
                {c.deployment === "external" ? "外部服务" : "本地"}（{c.region}
                ） · {reasons[c.reason] ?? c.reason} · {c.latency_ms} ms ·{" "}
                {c.estimated_micros} 微单位
              </li>
            ))}
          </ul>
        </>
      ) : (
        <p>未读取到此调用步骤的绑定记录。可选填调用编号与步骤后重新读取。</p>
      )}
      {policy.selection && (
        <details>
          <summary>完整筛选条件</summary>
          <pre>{JSON.stringify(policy.selection, null, 2)}</pre>
        </details>
      )}
      {!valid && <p role="alert">数值超出浏览器可精确编辑的范围</p>}
      <form onSubmit={update}>
        <fieldset disabled={!valid || busy}>
          <legend>调整策略</legend>
          <label>
            <input
              type="checkbox"
              name="enabled"
              defaultChecked={policy.enabled}
            />{" "}
            启用 OCR
          </label>
          <label>
            项目并发
            <input
              type="number"
              name="concurrency"
              min={1}
              max={64}
              required
              defaultValue={policy.concurrency}
            />
          </label>
          <label>
            预算（微单位）
            <input
              type="number"
              name="budget"
              min={0}
              max={Number.MAX_SAFE_INTEGER}
              required
              defaultValue={policy.budget_micros}
            />
          </label>
          <label>
            选择依据
            <select
              name="strategy"
              defaultValue={
                policy.selection?.strategy ??
                (policy.selection ? "quality" : "")
              }
            >
              {!policy.selection && <option value="">保留默认顺序</option>}
              <option value="quality">质量优先</option>
              <option value="cost">成本优先</option>
              <option value="latency">延迟优先</option>
            </select>
          </label>
          <label>
            锁定提供方
            <input name="provider" defaultValue={lock.provider} />
          </label>
          <label>
            锁定模型
            <input name="model" defaultValue={lock.model} />
          </label>
          <label>
            锁定版本
            <input name="revision" defaultValue={lock.revision} />
          </label>
        </fieldset>
        <p>锁定条件留空表示不限制。修改策略可能使运行中的旧授权失效。</p>
        <button disabled={busy || !valid}>保存策略</button>
      </form>
    </ManagerSection>
  );
}
