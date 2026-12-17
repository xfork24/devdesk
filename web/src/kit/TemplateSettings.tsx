import { displayText } from "../sdk/display-text";
import { useEffect, useMemo, useRef, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { RpcResponseTimeout, type Request, type Row } from "../sdk/rpc-types";
import { observeCatalogGeneration } from "../sdk/template-catalog";

const names: Record<string, string> = {
  role: "Role",
  skill: "Skill",
  spec: "Spec",
  standard: "Standard",
  workflow: "Workflow",
  workflow_draft: "流程草稿",
  delivery_type: "Delivery",
  capability: "Capability",
  agent: "Agent",
  model: "Model",
  harness: "Harness",
  sandbox: "Sandbox",
  tool: "Tools",
  integration: "MCP / HTTP 接入",
  integration_binding: "接入绑定",
  permission_profile: "Permission",
};
type ResetCommand = { command_id: string; payload: Row };

type ResetProgress = {
  phase:
    | "idle"
    | "global_committed"
    | "applying"
    | "completed"
    | "retryable_failure";
  applied?: number;
  total?: number;
};

type DomainTemplateSummary = {
  id: string;
  version: string;
  bundle_version: string;
  bundle_hash: string;
  counts?: Record<string, number>;
};

export function TemplateSettings({
  request,
  refresh,
}: {
  request: Request;
  refresh: () => Promise<void>;
}) {
  const [catalog, setCatalog] = useState<Row>();
  const [targetDomain, setTargetDomain] = useState("");
  const [preview, setPreview] = useState<Row>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [progress, setProgress] = useState<ResetProgress>();
  const [pending, setPending] = useState<ResetCommand>();
  const dialog = useRef<HTMLDialogElement>(null);
  const domains: DomainTemplateSummary[] = useMemo(
    () => (Array.isArray(catalog?.domains) ? catalog.domains : []),
    [catalog],
  );
  const selectedDomain = domains.find((d) => d.id === targetDomain);
  const activeBundleVersion =
    selectedDomain?.bundle_version ?? catalog?.bundle_version ?? "读取中…";
  useEffect(() => {
    let active = true;
    void request("query.template_catalog", {}, { fresh: true })
      .then((value) => {
        if (active) setCatalog(value);
      })
      .catch((e) => {
        if (active) setError(String(e));
      });
    return () => {
      active = false;
    };
  }, [request]);
  useEffect(() => {
    if (targetDomain && !domains.some((d) => d.id === targetDomain)) {
      setTargetDomain("");
    }
  }, [domains, targetDomain]);
  useEffect(() => {
    const controller = new AbortController();
    const commandId = pending?.command_id;
    let timer: number | undefined;
    async function poll() {
      let retry = busy && commandId !== undefined;
      try {
        const value: ResetProgress = await request(
          "query.template_reset_progress",
          commandId ? { command_id: commandId } : {},
          { fresh: true, signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        const applying =
          value.phase === "global_committed" || value.phase === "applying";
        retry = applying || (retry && value.phase === "idle");
        setProgress(value);
      } catch {
        // The reset request displays command failures. Keep polling a request in flight.
      }
      if (retry && !controller.signal.aborted)
        timer = window.setTimeout(poll, 500);
    }
    void poll();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [busy, pending?.command_id, request]);
  function previewParams() {
    return targetDomain ? { target_domain_id: targetDomain } : {};
  }
  async function openPreview() {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      const value = await request(
        "query.template_reset_preview",
        previewParams(),
      );
      setPreview(value);
      if (!dialog.current?.open) dialog.current?.showModal();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function applyReset(preserveCustom: boolean, retry?: ResetCommand) {
    if (busy) return;
    const basis = preview;
    dialog.current?.close();
    setPreview(undefined);
    setBusy(true);
    setError("");
    setMessage("");
    let command = retry;
    try {
      if (!command) {
        const preview = preserveCustom
          ? await request("query.template_reset_preview", previewParams())
          : basis;
        if (!preview) return;
        command = {
          command_id: crypto.randomUUID(),
          payload: {
            expected_catalog_generation: preview.generation,
            catalog_fingerprint: preview.catalog_fingerprint,
            bundle_hash: preview.bundle_hash,
            ...(preserveCustom ? { preserve_custom: true } : {}),
            ...(targetDomain ? { target_domain_id: targetDomain } : {}),
          },
        };
      }
      setPending(command);
      const result = await request("configuration.templates.reset", command);
      setPending(undefined);
      if (!preserveCustom) {
        const params = new URLSearchParams(location.search);
        params.delete("standard_id");
        params.delete("standard_history");
        history.replaceState(null, "", `?${params}`);
      }
      observeCatalogGeneration(result.generation);
      setMessage(
        preserveCustom
          ? result.changed
            ? "默认配置已恢复，自定义定义和已保存项目选择保留。"
            : "已是当前默认配置，自定义定义保留。"
          : result.changed
            ? `模板定义已恢复默认，共 ${Object.values(result.counts as Record<string, number>).reduce((a, b) => a + b, 0)} 项。`
            : "模板定义已是当前默认版本。",
      );
      try {
        setCatalog(
          await request("query.template_catalog", {}, { fresh: true }),
        );
        await refresh();
      } catch {
        setError("重置已提交，页面刷新失败，请重新载入。");
      }
    } catch (e) {
      setError(String(e));
      if (command && !(e instanceof RpcResponseTimeout)) {
        try {
          const status: ResetProgress = await request(
            "query.template_reset_progress",
            { command_id: command.command_id },
            { fresh: true },
          );
          if (status.phase === "idle") setPending(undefined);
        } catch {
          // A replay with the original command can verify the outcome.
        }
      }
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="setting-row">
      <div>
        <h3>模板定义</h3>
        <p className="muted">
          默认版本 {displayText(activeBundleVersion)}
          。编辑内容保存在数据库副本中，可恢复应用发布的完整默认定义。
        </p>
        <p className="muted">
          可在弹窗中选择保留自定义定义并恢复默认配置，或完全重置配置。
        </p>
        {domains.length > 0 && (
          <label className="field-inline">
            <span>重置范围</span>
            <select
              aria-label="重置范围"
              disabled={busy || Boolean(pending)}
              value={targetDomain}
              onChange={(event) => {
                setTargetDomain(event.target.value);
                setMessage("");
                setError("");
              }}
            >
              <option value="">
                全部模板（核心默认 ·{" "}
                {displayText(catalog?.bundle_version ?? "core")}）
              </option>
              {domains.map((domain) => (
                <option key={domain.id} value={domain.id}>
                  {domain.id} ({domain.version})
                </option>
              ))}
            </select>
          </label>
        )}
        {progress?.phase === "retryable_failure" ? (
          <p role="status">
            模板定义已提交，{progress.applied} / {progress.total}{" "}
            个库已更新，其余库等待重试。
          </p>
        ) : progress?.phase === "applying" ||
          progress?.phase === "global_committed" ? (
          <p role="status">
            正在应用模板定义，{progress.applied} / {progress.total} 个库已更新。
          </p>
        ) : busy && pending ? (
          <p role="status">正在更新模板定义…</p>
        ) : null}
        {message && <p role="status">{displayText(message)}</p>}
        {error && !preview && (
          <p role="alert" className="error">
            {displayText(error)}
          </p>
        )}
      </div>
      <ActionButton
        disabled={busy}
        onClick={() =>
          pending
            ? applyReset(pending.payload.preserve_custom === true, pending)
            : openPreview()
        }
      >
        {pending && !busy ? "核对重置结果" : "重置模板定义"}
      </ActionButton>
      <dialog
        ref={dialog}
        className="template-reset-dialog"
        aria-labelledby="template-reset-title"
        onCancel={(event) => {
          if (busy) event.preventDefault();
          else {
            setPreview(undefined);
            setError("");
          }
        }}
      >
        <h2 id="template-reset-title">确认重置模板定义</h2>
        <p>
          {preview?.target_domain_id ? (
            <>
              将领域包 <code>{displayText(preview.target_domain_id)}</code>{" "}
              的全局与对应项目模板定义恢复为默认版本{" "}
              {displayText(preview?.bundle_version)}
              。该领域包的自建定义、自定义修订与流程草稿将被删除，失效的项目配置绑定将清除，其他领域与核心默认不受影响。
            </>
          ) : (
            <>
              将当前数据集的全局与项目模板定义恢复为默认版本{" "}
              {displayText(preview?.bundle_version)}
              。自建定义、自定义修订、流程草稿和配置历史将被删除，失效的项目配置绑定将清除。
            </>
          )}
        </p>
        <p>
          项目、仓库、执行记录、会话、经验和登录凭据保留；受影响的项目需要重新配置。
        </p>
        <p>
          “恢复默认配置”更新默认配置并保留自定义定义；“重置配置”完全恢复为预定义配置。
        </p>
        <p>
          自建或已修改定义 {displayText(preview?.custom_count ?? 0)}{" "}
          项；未发布流程草稿 {displayText(preview?.draft_count ?? 0)}{" "}
          项；已有配置的项目{" "}
          {displayText(preview?.pinned_projects?.length ?? 0)} 个。
        </p>
        <ul>
          {[
            ...new Set([
              ...Object.keys(preview?.current_counts ?? {}),
              ...Object.keys(preview?.restore_counts ?? {}),
            ]),
          ]
            .filter((kind) => names[kind])
            .map((kind) => (
              <li key={kind}>
                {displayText(names[kind])}：当前{" "}
                {displayText(preview?.current_counts?.[kind] ?? 0)} 项 → 默认{" "}
                {displayText(preview?.restore_counts?.[kind] ?? 0)} 项
              </li>
            ))}
        </ul>
        {error && (
          <p role="alert" className="error">
            {displayText(error)}
          </p>
        )}
        <div className="actions">
          <ActionButton
            disabled={busy}
            onClick={() => {
              dialog.current?.close();
              setPreview(undefined);
              setError("");
            }}
          >
            取消
          </ActionButton>
          <ActionButton disabled={busy} onClick={() => applyReset(true)}>
            恢复默认配置
          </ActionButton>
          <ActionButton
            className="primary"
            disabled={busy}
            onClick={() => applyReset(false)}
          >
            {displayText(busy ? "正在重置…" : "重置配置")}
          </ActionButton>
        </div>
      </dialog>
    </div>
  );
}
