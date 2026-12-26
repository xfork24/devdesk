import { useImprovementCounts } from "./improvement-counts";
import { useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DomainRoute } from "../sdk/context";
import type { Request } from "../sdk/rpc-types";
import { AgentLessons } from "./AgentLessons";
import { AllFindings, Findings, WaitingFindings } from "./ImprovementFindings";
import { ImprovementQueue } from "./ImprovementQueue";
import { ImprovementReceipt } from "./ImprovementReceipt";
import {
  ImprovementExecutionList,
  ImprovementExecutionView,
} from "./ImprovementExecutions";
import { useImprovementPreferences } from "./improvement-preferences";
import { useReading } from "./reading-state";
import { ReadState } from "./reading";

type Props = {
  request: Request;
  projectId: string;
  route: DomainRoute;
  directory?: boolean;
  readOnly?: boolean;
  revision?: number;
};
const tabs = [
  ["findings", "问题与诊断"],
  ["runs", "执行记录"],
  ["requests", "改进与验证"],
];

export function ImprovementWorkspace({
  request,
  projectId,
  route,
  directory,
  readOnly,
  revision: base = 0,
}: Props) {
  const [version, refresh] = useState(0);
  const revision = base + version;
  const reload = () => refresh((v) => v + 1);
  const counts = useImprovementCounts(request, projectId, true, revision);
  const p = route.params;
  const page = p.rsi_page || (directory ? "runs" : "findings");
  const common = { request, projectId, route, revision, readOnly };
  const change = (rsi_page: string) =>
    route.push({
      rsi_page,
      rsi_finding: null,
      rsi_run: null,
      rsi_request: null,
    });
  const run = p.rsi_run;
  return (
    <section className="improvement-panel panel" aria-label="系统改进">
      <div className="panel-heading">
        <h2>系统改进</h2>
        {counts.value && (
          <span>
            待您处理 {counts.value.waiting} 项 · 执行 {counts.value.executions}{" "}
            次
          </span>
        )}
        <ActionButton onClick={reload}>刷新改进</ActionButton>
      </div>
      {counts.error && <p role="alert">{counts.error}</p>}
      <div className="actions improvement-pages">
        {tabs.map(([id, title]) => (
          <ActionButton
            key={id}
            aria-pressed={page === id}
            onClick={() => change(id)}
          >
            {title}
          </ActionButton>
        ))}
      </div>
      {run ? (
        <ImprovementExecutionView {...common} root={run} />
      ) : p.rsi_finding || page !== "runs" ? (
        <Issues {...common} reload={reload} requests={page === "requests"} />
      ) : (
        <>
          {p.rsi_origin && (
            <ActionButton
              onClick={() =>
                route.push({
                  rsi_origin: null,
                  rsi_offset: null,
                  rsi_snapshot: null,
                })
              }
            >
              已限定来源工作 · 查看全部执行
            </ActionButton>
          )}
          <ImprovementExecutionList {...common} origin={p.rsi_origin} />
        </>
      )}
    </section>
  );
}

function Issues({
  request,
  projectId,
  route,
  revision = 0,
  requests,
  readOnly,
  reload,
}: Props & { requests: boolean; reload: () => void }) {
  const preferences = useImprovementPreferences(
    request,
    projectId,
    revision,
    reload,
  );
  const { rsi_finding: id, rsi_request: receipt } = route.params;
  const focused = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "finding", id },
    !!id,
    revision,
  );
  const shared = { request, projectId, revision };
  const open = (rsi_request: string | null) => route.push({ rsi_request });
  const findings = {
    ...shared,
    onChange: reload,
    allowed: !readOnly && preferences.allowed,
    target: String(preferences.data?.repair_project || ""),
  };
  const show = {
    ...findings,
    onHistory: (rsi_finding: string) =>
      route.push({ rsi_finding, history_offset: null, history_snapshot: null }),
  };
  if (id)
    return (
      <>
        <ActionButton onClick={() => route.push({ rsi_finding: null })}>
          返回{requests ? "改进与验证" : "问题列表"}
        </ActionButton>
        <ReadState {...focused} />
        {focused.value && <Findings {...findings} items={[focused.value]} />}
        <h3>历次诊断</h3>
        <ImprovementExecutionList
          {...shared}
          finding={id}
          readOnly={readOnly}
          route={route}
        />
      </>
    );
  if (requests)
    return (
      <>
        {receipt && (
          <section aria-label="改进回执">
            <ActionButton onClick={() => open(null)}>收起回执</ActionButton>
            <ImprovementReceipt
              key={receipt}
              readOnly={readOnly}
              request={request}
              projectId={projectId}
              id={receipt}
            />
          </section>
        )}
        <WaitingFindings {...show} title="修复与观察" status="in_progress" />
        <ImprovementQueue {...shared} open={open} />
        <AgentLessons readOnly={readOnly} {...shared} />
      </>
    );
  return (
    <>
      {preferences.error && <p role="alert">{preferences.error}</p>}
      {preferences.data &&
        (!preferences.data.observe || !preferences.data.diagnose) && (
          <p role="status">
            {!preferences.data.observe
              ? "已暂停自动发现问题"
              : "已暂停自动诊断"}
            ，可在项目设置中恢复。
          </p>
        )}
      <WaitingFindings {...show} status="human" />
      <WaitingFindings {...show} status="agent" title="待 Agent 处理" />
      <AllFindings {...show} />
    </>
  );
}

export function RelatedImprovements({
  route,
  root,
}: {
  route: DomainRoute;
  root: string;
}) {
  return (
    <ActionButton
      onClick={() =>
        route.push({
          tab: "improvement",
          rsi_page: "runs",
          rsi_origin: root,
          rsi_run: null,
          rsi_finding: null,
          rsi_kind: null,
          rsi_result: null,
          rsi_offset: null,
          rsi_snapshot: null,
          rsi_request: null,
        })
      }
    >
      关联的系统改进
    </ActionButton>
  );
}
