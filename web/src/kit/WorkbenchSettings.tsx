import { useState, type ReactNode } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import type { Request, ResourceVersion, Row } from "../sdk/rpc-types";
import { HostTuningSettings } from "./HostTuningSettings";
import { KernelConnection } from "./KernelConnection";
import { RuntimeSettings } from "./RuntimeSettings";
import { TemplateSettings } from "./TemplateSettings";

export function WorkbenchSettings({
  data,
  request,
  refresh,
  onShutdown,
  headingActions,
  projectSection,
  storageSection,
}: {
  data: Row;
  request: Request;
  refresh: () => Promise<void>;
  onShutdown?: () => Promise<void>;
  headingActions?: ReactNode;
  projectSection?: ReactNode;
  storageSection?: ReactNode;
}) {
  const guard = data.settings_versions.find(
    (v: ResourceVersion) =>
      v.resource.kind === "setting" && v.resource.id === "host_tuning",
  );
  return (
    <>
      <header className="page-heading scope-heading">
        <h1>设置</h1>
        {headingActions}
      </header>
      {projectSection}
      <section className="panel">
        <div className="panel-heading">
          <h2>数据与运行</h2>
        </div>
        <KernelConnection />
        <div className="setting-row">
          <div>
            <h3>数据目录</h3>
            <code>{data.data_root}</code>
          </div>
        </div>
        {storageSection}
      </section>
      <RuntimeSettings
        request={request}
        provider={data.default_harness}
        installations={data.runtime_installations}
        settingsVersions={data.settings_versions}
        refresh={refresh}
      />
      <section className="panel" aria-label="模板与额度设置">
        <TemplateSettings request={request} refresh={refresh} />
        <ConcurrencySettings data={data} request={request} refresh={refresh} />
      </section>
      {guard && data.host_tuning && (
        <HostTuningSettings
          profile={data.host_tuning}
          guard={guard}
          request={request}
          refresh={refresh}
        />
      )}
      {onShutdown && <ShutdownSection onShutdown={onShutdown} />}
    </>
  );
}

function ShutdownSection({ onShutdown }: { onShutdown: () => Promise<void> }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <>
      <div className="setting-row">
        <div>
          <h3>退出内核</h3>
          <p className="muted">
            未确认的运行在下次启动后标记中断，可显式重试。
          </p>
        </div>
        <ActionButton
          type="button"
          onClick={() => {
            setError("");
            setConfirming(true);
          }}
        >
          退出
        </ActionButton>
      </div>
      {confirming && (
        <section role="dialog" aria-modal="true" aria-label="退出当前内核">
          <h2>退出当前内核</h2>
          {error && <p role="alert">{error}</p>}
          <ActionButton
            type="button"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              setError("");
              try {
                await onShutdown();
              } catch (failure) {
                setError(String(failure));
              } finally {
                setBusy(false);
              }
            }}
          >
            确认
          </ActionButton>
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() => setConfirming(false)}
          >
            取消
          </ActionButton>
        </section>
      )}
    </>
  );
}

function ConcurrencySettings({
  data,
  request,
  refresh,
}: {
  data: Row;
  request: Request;
  refresh: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<{ saved: boolean; text: string }>();
  const limits = [
    ["global_concurrency", "全局并发额度"],
    ["default_project_concurrency", "单项目默认并发额度"],
  ] as const;
  return (
    <ActionForm
      className="setting-row"
      key={String(
        data.settings_versions
          .filter((v: ResourceVersion) =>
            limits.some(([id]) => id === v.resource.id),
          )
          .map((version: ResourceVersion) => version.revision),
      )}
      onSubmit={async (event) => {
        event.preventDefault();
        setBusy(true);
        setFeedback(undefined);
        const form = new FormData(event.currentTarget);
        try {
          await request("settings.update", {
            command_id: crypto.randomUUID(),
            preconditions: data.settings_versions.filter(
              (version: ResourceVersion) =>
                version.resource.kind === "setting" &&
                limits.some(([id]) => id === version.resource.id),
            ),
            payload: Object.fromEntries(
              limits.map(([id]) => [id, Number(form.get(id))]),
            ),
          });
          await refresh();
          setFeedback({ saved: true, text: "并发额度已保存" });
        } catch (failure) {
          setFeedback({ saved: false, text: String(failure) });
        } finally {
          setBusy(false);
        }
      }}
    >
      <div className="concurrency-settings">
        <h3>并发额度设置</h3>
        <p className="muted">
          这里控制 Agent 会话。全局额度保存后生效，单项目默认额度用于新建项目。
        </p>
        <div className="concurrency-fields">
          {limits.map(([id, label]) => (
            <label key={id}>
              {label}
              <input
                name={id}
                type="number"
                min={1}
                max={32}
                required
                defaultValue={data[id]}
              />
            </label>
          ))}
          <ActionButton disabled={busy}>保存额度</ActionButton>
        </div>
        {feedback && (
          <p role={feedback.saved ? "status" : "alert"}>{feedback.text}</p>
        )}
      </div>
    </ActionForm>
  );
}
