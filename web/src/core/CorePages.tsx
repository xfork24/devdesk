import { useCallback, useEffect, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { ConfigurationPage } from "../kit/ConfigurationPages";
import { ConfigurationScope } from "../kit/configuration-scope";
import { deferPage } from "../sdk/deferred-page";
import { KernelConnection } from "../kit/KernelConnection";
import { RuntimePreparationStatus } from "../kit/RuntimePreparationStatus";
import { RuntimeSettings } from "../kit/RuntimeSettings";
import { TemplateSettings } from "../kit/TemplateSettings";
import type { ResourceVersion, Row } from "../sdk/rpc-types";
import { standaloneRequest as request } from "../sdk/workbench-request";

const { Page: CallHistory } = deferPage(() =>
  import("../kit/Integrations").then((module) => module.CallHistory),
);

const coreConfigurationScope = { request, storageNamespace: "core" };

export function CorePages({
  page,
  onShutdown,
}: {
  page: "core" | "history" | "settings";
  onShutdown?: () => Promise<void>;
}) {
  if (page === "history")
    return (
      <>
        <header className="page-heading">
          <h1>历史记录</h1>
        </header>
        <CallHistory request={request} historyScope="global" />
      </>
    );
  return (
    <ConfigurationScope.Provider value={coreConfigurationScope}>
      <CoreConfiguration page={page} onShutdown={onShutdown} />
    </ConfigurationScope.Provider>
  );
}

function CoreConfiguration({
  page,
  onShutdown,
}: {
  page: "core" | "settings";
  onShutdown?: () => Promise<void>;
}) {
  const [data, setData] = useState<Row>();
  const [error, setError] = useState("");
  const refresh = useCallback(async () => {
    setData(await request("query.ui_bootstrap", {}, { fresh: true }));
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    const load = (fresh = false) =>
      void request(
        "query.ui_bootstrap",
        {},
        { fresh, signal: controller.signal },
      ).then(
        (next) => {
          if (!controller.signal.aborted) setData(next);
        },
        (failure: unknown) => {
          if (!controller.signal.aborted) setError(String(failure));
        },
      );
    load(false);
    const events = new EventSource("/events?tail=true&configuration=true");
    events.onmessage = (message) => {
      try {
        const value: Row = JSON.parse(message.data);
        if (
          value.kind === "resource.changed" ||
          /^(project|settings)\./.test(value.kind || "")
        )
          load(true);
      } catch {
        // Ignore malformed tail payloads.
      }
    };
    return () => {
      events.close();
      controller.abort();
    };
  }, []);

  if (error) return <p role="alert">{error}</p>;
  if (!data) return <p role="status">正在读取工作台…</p>;
  return (
    <>
      <RuntimePreparationStatus request={request} />
      {page === "core" ? (
        <ConfigurationPage
          group="foundations"
          request={request}
          installations={data.runtime_installations}
          refresh={refresh}
        />
      ) : (
        <>
          <header className="page-heading">
            <h1>设置</h1>
          </header>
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
            <ConcurrencySettings data={data} refresh={refresh} />
          </section>
          {onShutdown && <ShutdownSection onShutdown={onShutdown} />}
        </>
      )}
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
  refresh,
}: {
  data: Row;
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
        data.settings_versions.map(
          (version: ResourceVersion) => version.revision,
        ),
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
      <div>
        <h3>并发额度设置</h3>
        {limits.map(([id, label]) => (
          <p key={id}>
            <label>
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
          </p>
        ))}
        {feedback && (
          <p role={feedback.saved ? "status" : "alert"}>{feedback.text}</p>
        )}
      </div>
      <ActionButton disabled={busy}>保存额度</ActionButton>
    </ActionForm>
  );
}
