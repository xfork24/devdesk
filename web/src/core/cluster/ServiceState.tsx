// The state of the deployment: what is wrong, which nodes can work, and whether new calls are
// taken. Pausing never touches a request that has been accepted.
import { useCallback, useEffect, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { ManagerSection, ManagerSummary } from "../../kit/ManagerPage";
import { useCommand } from "./command";
import { useSnapshot } from "./live";
import {
  Confirm,
  Facts,
  Json,
  Moment,
  Outcome,
  Reading,
  Words,
  type Session,
} from "./parts";
import { alertText, elapsed, errorText, knownError } from "./wording";

/** Nodes and alerts change without an event of a request. */
const EVERY_MS = 10_000;

function useClock(ms: number) {
  const [tick, setTick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => {
      if (!document.hidden) setTick((n) => n + 1);
    }, ms);
    const back = () => {
      if (!document.hidden) setTick((n) => n + 1);
    };
    document.addEventListener("visibilitychange", back);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", back);
    };
  }, [ms]);
  return tick;
}

function Nodes({ items, now }: { items: Row[]; now: unknown }) {
  if (!items.length)
    return (
      <p role="alert">
        没有执行节点在上报。已受理的请求会等待，直到有节点恢复。
      </p>
    );
  return (
    <ul className="cluster-rows">
      {items.map((node) => (
        <li
          key={node.node}
          className="cluster-row"
          data-tone={node.usable ? "done" : "stopped"}
        >
          <strong>{node.node}</strong>
          <span className="manager-badge">
            {node.usable ? "可以执行" : "不能执行"}
          </span>
          {!node.usable && (
            <>
              <p>
                {knownError(node.code) ?? "节点报告了问题"}（
                <code>{node.code}</code>），已持续 {elapsed(node.since, now)}
                。它不再领取请求，恢复后自动继续。
              </p>
              {node.message && (
                <details>
                  <summary>节点的说明</summary>
                  <p>{node.message}</p>
                </details>
              )}
            </>
          )}
          <small>
            最近上报 <Moment at={node.at} />
          </small>
        </li>
      ))}
    </ul>
  );
}

function Problems({ health }: { health: Row }) {
  const alerts: string[] = [...new Set(health.alerts as string[])];
  const jobs: Row[] = health.failing_jobs ?? [];
  return (
    <>
      {alerts.length === 0 && <p>没有告警。</p>}
      <ul className="cluster-alerts">
        {alerts.map((code) => (
          <li key={code}>
            {alertText(code)} <code>{code}</code>
          </li>
        ))}
      </ul>
      {jobs.length > 0 && (
        <details open>
          <summary>持续失败的后台任务（{jobs.length} 项）</summary>
          <ul>
            {jobs.map((job) => (
              <li key={job.kind + job.key}>
                {job.kind} · 调用 <code>{job.request_id}</code> · 失败{" "}
                {job.errors} 次 · {job.code} · 下次重试{" "}
                <Moment at={job.retry_at} />
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}

export function ServiceState({ session }: { session: Session }) {
  const { transport } = session;
  const clock = useClock(EVERY_MS);
  const load = useCallback(
    (signal: AbortSignal) => transport.call("health", {}, signal),
    [transport],
  );
  const state = useSnapshot(load, clock);
  const command = useCommand(state.reload);
  const [asked, setAsked] = useState<{ paused: boolean; revision: number }>();

  function change(form: FormData) {
    if (!asked) return;
    const params = {
      paused: asked.paused,
      expected_revision: asked.revision,
      reason: String(form.get("reason") ?? "").trim(),
      command_id: crypto.randomUUID(),
    };
    const label = asked.paused ? "暂停受理" : "恢复受理";
    void command.start(() => {
      setAsked(undefined);
      return Promise.resolve({
        label,
        send: () => transport.call("admission", params),
        done: () => label,
      });
    });
  }

  return (
    <section aria-labelledby="state">
      <h2 id="state">服务状态</h2>
      <Outcome command={command} />
      <Reading snapshot={state}>
        {(health) => {
          const { admission, paused_by_deployment } = health;
          const manual = admission?.paused === true;
          const paused = manual || paused_by_deployment;
          const revision = admission?.revision ?? 0;
          const { counters = {}, limits = {} } = health;
          return (
            <>
              <ManagerSummary
                label="受理状态"
                title="受理新调用"
                status={paused ? "已暂停" : "正在受理"}
                tone={paused ? "attention" : "done"}
              >
                {paused_by_deployment && (
                  <p>
                    部署配置中写明了暂停，只能修改配置并重启 Control 来恢复。
                  </p>
                )}
                {admission?.actor && (
                  <p>
                    {admission.actor} 于 <Moment at={admission.at} />{" "}
                    {manual ? "暂停" : "恢复"}受理
                    {admission.reason
                      ? `，原因：${admission.reason}`
                      : "，没有写明原因"}
                    。
                  </p>
                )}
                <p>
                  暂停只拒绝新的调用。已受理的 {health.active}{" "}
                  个请求继续执行，它们的审批、取消和退款都不受影响。
                </p>
                <button
                  type="button"
                  disabled={command.held}
                  onClick={() => {
                    command.dismiss();
                    setAsked({ paused: !manual, revision });
                  }}
                >
                  {manual ? "恢复受理…" : "暂停受理…"}
                </button>
              </ManagerSummary>
              <ManagerSection
                title="告警"
                note={
                  health.alerts.length ? `${health.alerts.length} 项` : "没有"
                }
                open
              >
                <Problems health={health} />
              </ManagerSection>
              <ManagerSection
                title="执行节点"
                note={`${health.runtimes.length} 个在上报`}
                open
              >
                <Nodes items={health.runtimes} now={health.at} />
              </ManagerSection>
              <ManagerSection title="负载" note={`${health.active} 个未结束`}>
                <Facts
                  items={[
                    [
                      "未结束的请求",
                      `${health.active}（上限 ${limits.queue_limit ?? "—"}）`,
                    ],
                    ["执行中", counters.running],
                    ["排队", counters.queued],
                    ["停下", counters.blocked],
                    ["发布版本", health.target],
                    ["服务包摘要", <code>{health.digest}</code>],
                  ]}
                />
                <Json
                  title="全部计数"
                  value={{ counters, ...health.progress }}
                />
              </ManagerSection>
              {asked && (
                <Confirm
                  title={asked.paused ? "暂停受理新调用" : "恢复受理新调用"}
                  action={asked.paused ? "确认暂停" : "确认恢复"}
                  danger={asked.paused}
                  disabled={command.held || asked.revision !== revision}
                  close={() => setAsked(undefined)}
                  submit={change}
                >
                  {asked.revision !== revision && (
                    <p role="alert">
                      受理状态在此期间已被改动，没有提交。请返回后按最新状态决定。
                    </p>
                  )}
                  <p>
                    {asked.paused
                      ? `所有 Control 立即拒绝新调用，请求方会收到“${errorText("service_paused")}”。已受理的 ${health.active} 个请求继续执行。`
                      : "所有 Control 重新受理新调用。"}
                  </p>
                  <Words
                    name="reason"
                    label="原因"
                    hint="会显示给以后查看服务状态的管理员。"
                  />
                </Confirm>
              )}
            </>
          );
        }}
      </Reading>
    </section>
  );
}
