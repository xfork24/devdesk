import {
  Activity,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { useDomain } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { ActionButton } from "../sdk/ActionFeedback";
import { ReadState } from "./reading";
import { useReading } from "./reading-state";
import { OrchestrationDiscussion } from "./OrchestrationDiscussion";
import { WorkPager } from "./WorkPager";
import { WorkflowInstanceView } from "./WorkflowInstanceView";
import { WorkflowOutputFiles } from "./WorkflowOutputFiles";
import {
  WorkflowServiceFiles,
  WorkflowSourceMaterials,
} from "./WorkflowSourceMaterials";
import { workflowRecordStatus } from "./workflow-record-data";
import { WorkflowReaderContent } from "./WorkflowReader";
import {
  WorkflowControllerDirectory,
  WorkflowControllerRecord,
} from "./WorkflowControllerRecords";
import { WorkflowExecutionDirectory } from "./WorkflowExecutionDirectory";
import { WorkflowMaterials } from "./WorkflowMaterials";
import { WorkflowPicker, WorkflowTabs } from "./WorkflowNavigation";
import {
  WorkflowReaderContext,
  discussionTarget,
  resetConversation,
  type Params,
  type WorkflowLocation,
} from "./workflow-reader-context";

const tabs = [
  ["manager", "团队主管"],
  ["overview", "工作流程"],
  ["documents", "材料"],
  ["records", "执行记录"],
] as const;
type Page = (typeof tabs)[number][0];
const clearDetail = {
  ...resetConversation,
  detail: null,
  evidence_page: null,
  evidence_owner: null,
  evidence_search: null,
  controller_page: null,
  execution_id: null,
  instance_id: null,
  session_id: null,
  session_missing: null,
  turn_id: null,
  output_id: null,
};

const indexOf = (value?: string) =>
  Math.max(0, Number.parseInt(value || "", 10) || 0);

function Records({
  record,
  open,
}: {
  record: Row;
  open: (target: WorkflowLocation) => void;
}) {
  const { project, request, route } = useDomain();
  const params = route.params;
  const scope = { project_id: project.id, owner_id: record.data.owner_id };
  const page = indexOf(params.evidence_page);
  const offset = indexOf(params.controller_page) * 100;
  const state = useReading(
    request,
    "query.workflow_executions",
    { ...scope, view: "directory", offset: page * 100, limit: 100 },
    true,
    record.revision,
  );
  const control = useReading(
    request,
    "query.workflow_contexts",
    { ...scope, kind: "controller", offset, limit: 100 },
    true,
    record.revision,
  );
  const progress = useReading(
    request,
    "query.workflow_progress",
    { project_id: project.id, id: record.id, stage_offset: 0 },
    true,
    record.revision,
  );
  const stages = new Map<string, string>(
    (progress.value?.stages || []).map((stage: Row) => [stage.key, stage.name]),
  );
  function groups(rows: Row[], nested = false) {
    const grouped = new Map<
      string,
      { id: string; name: string; entries: Row[] }
    >();
    for (const row of rows) {
      const id = (!nested && row.root_stage) || row.stage || "other";
      const group = grouped.get(id) ?? {
        id,
        name:
          stages.get(id) ||
          row.stage_name ||
          (id === "other" ? "其他执行" : id),
        entries: [] as Row[],
      };
      group.entries.push(row);
      grouped.set(id, group);
    }
    return [...grouped.values()];
  }
  const records: Row[] = (state.value?.records || []).filter(
    (row: Row) => row.execution_available ?? row.status !== "queued",
  );
  const controllers: Row[] = (control.value?.agents || [])
    .flatMap((agent: Row) =>
      agent.entries.map((row: Row) => ({
        ...row,
        actor: row.actor || agent.actor,
      })),
    )
    .filter((row: Row) => row.kind === "controller")
    .sort((a: Row, b: Row) => b.started - a.started);
  const selected =
    !params.execution_id && params.session_id && params.turn_id
      ? controllers.find(
          (row) =>
            row.turn_id === params.turn_id &&
            row.session_id === params.session_id,
        )
      : undefined;
  const target: WorkflowLocation | undefined = params.execution_id
    ? {
        kind: "step",
        owner_id: params.evidence_owner || scope.owner_id,
        instance_id: params.instance_id,
        execution_id: params.execution_id,
        session_id: params.session_id,
        turn_id: params.turn_id,
        session_missing: params.session_missing,
      }
    : params.turn_id && !params.session_id
      ? {
          kind: "task-view",
          owner_id: params.evidence_owner || scope.owner_id,
          turn_id: params.turn_id,
        }
      : records[0]
        ? {
            kind: "step",
            owner_id: scope.owner_id,
            instance_id: records[0].instance_id,
            execution_id: records[0].id,
          }
        : undefined;
  const active =
    selected || (!target && !params.turn_id ? controllers[0] : undefined);
  const pane = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (
      (params.execution_id || params.turn_id) &&
      window.matchMedia("(max-width: 850px)").matches
    )
      pane.current?.scrollIntoView({ block: "nearest" });
  }, [params.execution_id, params.turn_id]);
  return (
    <section aria-label="工作流执行记录">
      <h3>执行记录</h3>
      <ReadState {...state} />
      <ReadState {...control} />
      <div className="wf-reading-layout">
        <nav className="wf-reading-directory" aria-label="执行轮次目录">
          {(controllers.length > 0 || offset > 0 || control.value?.more) && (
            <WorkflowControllerDirectory
              rows={controllers}
              offset={offset}
              nextOffset={control.value?.more ? offset + 100 : undefined}
              selectedTurn={active?.turn_id}
              linkedTurn={params.turn_id}
              onPage={(next) =>
                route.push({
                  controller_page: next ? String(next / 100) : null,
                  session_id: null,
                  turn_id: null,
                })
              }
              onSelect={(row) =>
                route.push({
                  execution_id: null,
                  instance_id: row.instance_id,
                  session_missing: null,
                  session_id: row.session_id,
                  turn_id: row.turn_id,
                })
              }
            />
          )}
          <WorkflowExecutionDirectory
            records={records}
            ownerId={scope.owner_id}
            groups={groups}
            labels={workflowRecordStatus}
            selectedId={active ? undefined : target?.execution_id}
            linkedId={active ? undefined : target?.execution_id}
            onSelect={(row) =>
              open({
                kind: "step",
                owner_id: scope.owner_id,
                execution_id: row.id,
                instance_id: row.instance_id,
              })
            }
          />
          {state.value &&
            control.value &&
            !records.length &&
            !controllers.length && <p>本页暂无可查阅的执行记录。</p>}
          <WorkPager
            label="执行记录"
            page={page}
            more={state.value?.more}
            change={(next) =>
              route.push({
                ...clearDetail,
                detail: "records",
                evidence_page: next ? String(next) : null,
              })
            }
          />
        </nav>
        <div className="wf-reading-pane" ref={pane}>
          {active ? (
            <WorkflowControllerRecord
              row={active}
              projectId={project.id}
              ownerId={scope.owner_id}
              stepNames={new Map(records.map((row) => [row.id, row.step_name]))}
              materialNames={
                new Map(
                  records.flatMap((row) =>
                    (row.outputs ?? [])
                      .filter((out: Row) => out.name)
                      .map((out: Row) => [out.id, out.name]),
                  ),
                )
              }
            />
          ) : params.turn_id && params.session_id && !params.execution_id ? (
            control.value && (
              <p role="status">此编排轮次已移出当前目录页，请重新选择。</p>
            )
          ) : (
            target && (
              <WorkflowReaderContent
                key={JSON.stringify(target)}
                projectId={project.id}
                request={request}
                target={target}
              />
            )
          )}
        </div>
      </div>
    </section>
  );
}

// The same work selection survives a trip to the sidebar discussion and back.
export function WorkflowExecutionPages({
  records,
  refresh,
  discussion,
  Manager,
}: {
  Manager?: ComponentType<{ record?: Row; refresh: () => Promise<void> }>;
  records: Row[];
  refresh: () => Promise<void>;
  discussion?: ReactNode;
}) {
  const { route, project, request, canRequest } = useDomain();
  const p = route.params;
  const root = p.root;
  const record = records.find((item) => item.id === root);
  // An offline planner reserves the work ID before a workflow exists. A
  // direct manager visit must use its scoped planning record in that gap.
  const pending = Manager && p.detail === "manager" && !record;
  const fallback = useReading(
    request,
    "query.workflow_instance",
    { project_id: project.id, id: root, view: "status" },
    !record?.data?.owner_id && !pending,
  );
  const current = record?.data?.owner_id ? record : fallback.value?.record;
  const available = Manager ? tabs : tabs.slice(1);
  const [page, label] =
    available.find(([id]) => id === p.detail) ?? available[0];
  const panel = useId();
  const saved = useRef<Partial<Record<Page, Params>>>({});
  const [reload, setReload] = useState(0);
  useLayoutEffect(() => {
    if (p.detail === "discussion") {
      route.replace({
        tab: p.session_id ? "discussion" : "execution",
        detail: null,
        discussion_owner: p.evidence_owner || current?.data?.owner_id || null,
      });
      return;
    }
    if (!discussion)
      saved.current[page] = Object.fromEntries(
        Object.keys(clearDetail).map((key) => [key, p[key] || null]),
      );
  }, [page, p, discussion, route, current]);
  function open(location: WorkflowLocation) {
    if (location.kind === "round")
      return route.push(discussionTarget(p, location));
    const next = location.kind === "delivery" ? "documents" : "records";
    const from = saved.current[next];
    route.push({
      ...clearDetail,
      tab: "execution",
      detail: next,
      evidence_page: from?.evidence_page || null,
      evidence_search:
        next === "documents" ? from?.evidence_search || null : null,
      controller_page:
        next === "records" ? from?.controller_page || null : null,
      evidence_owner:
        location.owner_id !== current.data.owner_id ? location.owner_id : null,
      instance_id:
        location.kind === "step" ? location.instance_id || null : null,
      execution_id:
        location.kind === "step" ? location.execution_id || null : null,
      session_missing: location.session_missing || null,
      session_id:
        location.kind === "delivery" ? null : location.session_id || null,
      turn_id: location.kind === "delivery" ? null : location.turn_id || null,
      output_id: location.output_id || null,
    });
  }
  function selectWork(id: string) {
    route.push({
      ...clearDetail,
      service_id: null,
      service_request: null,
      manager_section: null,
      root: id || null,
      detail: id ? page : null,
    });
  }
  if (!current?.data?.owner_id || current.id !== root)
    return (
      <>
        <ActionButton onClick={() => selectWork("")}>返回工作列表</ActionButton>
        {Manager && page === "manager" ? (
          <Manager refresh={refresh} />
        ) : fallback.value ? (
          <p role="alert">未找到此工作的执行信息。</p>
        ) : (
          <ReadState {...fallback} />
        )}
      </>
    );
  const owner = current.data.owner_id;
  return (
    <WorkflowReaderContext.Provider value={open}>
      {discussion}
      <Activity mode={discussion ? "hidden" : "visible"}>
        <section aria-label="项目工作" className="execution-workspace">
          <div className="page-heading">
            <div>
              <h1>执行与交付</h1>
              <p>查看当前事项的进度、交付材料和执行记录。</p>
            </div>
          </div>
          <WorkflowPicker
            label="当前事项"
            placeholder="请选择事项"
            value={root}
            current={current}
            items={records.map(({ id, name }) => ({ id, name }))}
            onSelect={selectWork}
          >
            <span
              className="wf-status"
              data-status={current.data.paused ? "paused" : current.data.status}
            >
              {displayText(
                current.data.paused
                  ? "已暂停"
                  : workflowRecordStatus[current.data.status] ||
                      current.data.status,
              )}
            </span>
            <span className="muted">修订 {displayText(current.revision)}</span>
            <ActionButton onClick={() => selectWork("")}>
              返回工作列表
            </ActionButton>
            {page !== "overview" && (
              <ActionButton
                onClick={() => {
                  setReload((n) => n + 1);
                  void refresh();
                }}
              >
                刷新进度
              </ActionButton>
            )}
          </WorkflowPicker>
          <section className={page === "overview" ? "wf-overview" : "panel"}>
            <div
              className={
                page === "overview" ? "panel wf-overview-heading" : undefined
              }
            >
              <h2>{displayText(current.name || "执行与交付")}</h2>
              <WorkflowTabs
                value={page}
                tabs={available}
                panel={panel}
                reveal={p.execution_id || p.output_id || ""}
                onSelect={(next) => {
                  if (page !== next)
                    route.push(
                      saved.current[next] || { ...clearDetail, detail: next },
                    );
                }}
              />
            </div>
            <div id={panel} role="tabpanel" aria-label={label}>
              {Manager && (
                <Activity mode={page === "manager" ? "visible" : "hidden"}>
                  <Manager record={current} refresh={refresh} />
                  {(!canRequest || canRequest("query.orchestration")) && (
                    <OrchestrationDiscussion
                      projectId={project.id}
                      rootId={root}
                      ownerId={owner}
                      workflowStatus={current.data.status}
                      request={request}
                      refresh={refresh}
                      canInput={
                        !canRequest || canRequest("orchestration.input")
                      }
                      canTakeover={
                        !canRequest || canRequest("orchestration.takeover")
                      }
                      canResume={
                        !canRequest || canRequest("orchestration.resume")
                      }
                      onOpenSession={(sessionId, sessionOwner, turnId) =>
                        open({
                          kind: "round",
                          owner_id: sessionOwner || owner,
                          session_id: sessionId,
                          turn_id: turnId,
                        })
                      }
                    />
                  )}
                </Activity>
              )}
              <Activity mode={page === "overview" ? "visible" : "hidden"}>
                <WorkflowInstanceView
                  showRecoveryDetails
                  request={request}
                  projectId={project.id}
                  record={current}
                  refresh={refresh}
                />
              </Activity>
              {page === "documents" && (
                <>
                  <details className="wf-original-group">
                    <summary>原始材料与补件</summary>
                    <WorkflowSourceMaterials
                      owner={owner}
                      revision={current.revision}
                    />
                  </details>
                  {current.data.status === "completed" && (
                    <WorkflowOutputFiles executionId={root} />
                  )}
                  <WorkflowServiceFiles
                    owner={owner}
                    revision={current.revision}
                  />
                  <WorkflowMaterials
                    key={reload}
                    projectId={project.id}
                    request={request}
                    ownerId={p.evidence_owner || owner}
                    target={{ output_id: p.output_id }}
                    navigation={{
                      page: indexOf(p.evidence_page),
                      search: p.evidence_search || "",
                      changePage: (next) =>
                        route.push({
                          evidence_page: next ? String(next) : null,
                          output_id: null,
                        }),
                      changeSearch: (value) =>
                        route.replace({
                          evidence_search: value || null,
                          evidence_page: null,
                          output_id: null,
                        }),
                      select: (id) =>
                        open({
                          kind: "delivery",
                          owner_id: p.evidence_owner || owner,
                          output_id: id,
                        }),
                    }}
                  />
                </>
              )}
              {page === "records" && (
                <Records record={current} key={reload} open={open} />
              )}
            </div>
          </section>
        </section>
      </Activity>
    </WorkflowReaderContext.Provider>
  );
}
