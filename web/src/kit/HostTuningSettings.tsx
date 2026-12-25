import { useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import type { Request, ResourceVersion } from "../sdk/rpc-types";

const groups = [
  {
    name: "项目数据库",
    description:
      "每个项目有独立的数据库。提交连接可以等待写入，同一数据库每次只有一个写事务。",
    fields: [
      ["project_readers", "项目读连接", 1, 128],
      ["project_submitters", "项目提交连接", 1, 32],
      ["host_connections", "Host 托管连接预算", 16, 4096],
      ["statement_cache", "每连接缓存语句数", 0, 2048],
      ["busy_ms", "项目单次等锁（毫秒）", 1, 500],
    ],
  },
  {
    name: "工作流与领域服务",
    description:
      "后台任务用于推进工作流等阶段。各领域包轮流取得服务执行机会，新请求会立即唤醒调度。",
    fields: [
      ["background_jobs", "后台阶段任务数", 1, 256],
      ["service_slots", "领域服务总并发", 1, 1000],
      ["service_tick_ms", "服务兜底轮询（毫秒）", 10, 2000],
      ["ledger_backoff_us", "账本单次退避上限（微秒）", 100, 100000],
    ],
  },
  {
    name: "Docker Worker 复用",
    description:
      "按包版本和入口复用容器，超出保留数时优先清理空闲容器。忙碌容器可能超过此数。",
    fields: [
      ["worker_total", "Worker 总保留数", 1, 1000],
      ["worker_per_entry", "每包每入口保留数", 1, 1000],
      ["worker_idle_seconds", "空闲回收（秒）", 1, 86400],
      ["worker_calls", "每个 Worker 最多调用次数", 1, 100000],
    ],
  },
] as const;
type Field = (typeof groups)[number]["fields"][number][0];
type Profile = Record<Field, number>;
type ProfileView = {
  active: Profile;
  saved: Profile;
  recommended: Profile;
  from_environment: boolean;
};
const fields = groups.flatMap((group) => [...group.fields]);
function strings(profile: Profile) {
  return Object.fromEntries(fields.map(([id]) => [id, String(profile[id])]));
}

export function HostTuningSettings({
  profile,
  guard,
  request,
  refresh,
}: {
  profile: ProfileView;
  guard: ResourceVersion;
  request: Request;
  refresh: () => Promise<void>;
}) {
  const [draft, setDraft] = useState<{
    values: Record<string, string>;
    version: ResourceVersion;
  }>();
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<{ saved: boolean; text: string }>();
  const values = draft?.values ?? strings(profile.saved);
  const pending = fields.filter(
    ([id]) => profile.saved[id] !== profile.active[id],
  ).length;
  const stale = draft && draft.version.revision !== guard.revision;
  const changed = fields.some(
    ([id]) => values[id] !== String(profile.saved[id]),
  );
  const error =
    Number(values.worker_per_entry) > Number(values.worker_total)
      ? "每入口保留数不能超过总保留数。"
      : Number(values.project_readers) + Number(values.project_submitters) + 8 >
          Number(values.host_connections)
        ? "连接预算须覆盖一个项目的全部读写连接，并留出至少 8 个全局与维护连接。"
        : "";
  function edit(next: Record<string, string>) {
    setFeedback(undefined);
    setDraft({ values: next, version: draft?.version ?? guard });
  }
  return (
    <section className="panel host-tuning" aria-label="Host 并发与资源">
      <div className="panel-heading">
        <h2>Host 并发与资源</h2>
        <span className={pending ? "notice" : "muted"}>
          {pending ? pending + " 项待重启" : "已生效"}
        </span>
      </div>
      <p className="muted">
        本数据集的所有领域包共用。输入框显示下次启动值，保存后需重启
        Host。推荐值适用于独享的 Apple M1（8 核、16 GiB）。
      </p>
      {profile.from_environment && (
        <p>
          当前沿用环境变量
          DEVDESK_SERVICE_CONCURRENCY。保存后，下次启动将优先使用本页配置。
        </p>
      )}
      <ActionForm
        onSubmit={async (event) => {
          event.preventDefault();
          if (!draft || error || stale || busy || !changed) return;
          setBusy(true);
          setFeedback(undefined);
          try {
            await request("settings.update", {
              command_id: crypto.randomUUID(),
              preconditions: [draft.version],
              payload: {
                host_tuning: Object.fromEntries(
                  fields.map(([id]) => [id, Number(values[id])]),
                ),
              },
            });
            setDraft(undefined);
            try {
              await refresh();
              setFeedback({
                saved: true,
                text: "启动参数已保存。重启 Host 后使用新值。",
              });
            } catch {
              setFeedback({
                saved: false,
                text: "已保存，刷新失败。请重新加载页面核对启动值。",
              });
            }
          } catch (failure) {
            setFeedback({ saved: false, text: String(failure) });
          } finally {
            setBusy(false);
          }
        }}
      >
        {groups.map((group) => (
          <fieldset disabled={busy} key={group.name}>
            <legend>{group.name}</legend>
            <p className="muted">{group.description}</p>
            <div className="tuning-grid">
              {group.fields.map(([id, label, min, max]) => (
                <label key={id}>
                  <span>{label}</span>
                  <input
                    aria-label={label}
                    name={id}
                    type="number"
                    step={1}
                    min={min}
                    max={max}
                    value={values[id]}
                    required
                    onChange={(event) =>
                      edit({ ...values, [id]: event.target.value })
                    }
                  />
                  <small
                    className={
                      profile.active[id] === profile.saved[id]
                        ? "muted"
                        : "notice"
                    }
                  >
                    当前 {profile.active[id]} · 已存 {profile.saved[id]} · 推荐{" "}
                    {profile.recommended[id]}
                  </small>
                </label>
              ))}
            </div>
          </fieldset>
        ))}
        {Number(values.service_slots) > profile.recommended.service_slots && (
          <p className="notice">
            服务并发超过本机推荐值。每个活跃请求可能启动容器，请留意
            CPU、内存和文件描述符余量。
          </p>
        )}
        {stale && (
          <p role="alert">
            启动参数已被其他页面修改。草稿仍保留，请核对后重新载入已存值。
          </p>
        )}
        {error && <p role="alert">{error}</p>}
        {feedback && (
          <p role={feedback.saved ? "status" : "alert"}>{feedback.text}</p>
        )}
        <div className="tuning-actions">
          <ActionButton
            type="button"
            disabled={busy || !!stale}
            onClick={() => edit(strings(profile.recommended))}
          >
            填入推荐值
          </ActionButton>
          <ActionButton
            type="button"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await refresh();
                setDraft(undefined);
                setFeedback(undefined);
              } catch (failure) {
                setFeedback({ saved: false, text: String(failure) });
              } finally {
                setBusy(false);
              }
            }}
          >
            重新载入已存值
          </ActionButton>
          <ActionButton
            className="primary"
            type="submit"
            disabled={busy || !!stale || !!error || !changed}
          >
            保存启动参数
          </ActionButton>
        </div>
      </ActionForm>
    </section>
  );
}
