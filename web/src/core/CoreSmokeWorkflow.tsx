import { useEffect, useRef, useState } from "react";
import { DeliveryOutput } from "../kit/DeliveryContent";
import {
  ExecutionConversation,
  RawJsonLink,
  ReadingLink,
  ReadState,
} from "../kit/reading";
import { useReading } from "../kit/reading-state";
import { workflowMaterialTitle } from "../kit/workflow-material";
import { WorkflowInstanceView } from "../kit/WorkflowInstanceView";
import { ActionButton } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";
import type { DomainRoute } from "../sdk/context";
import { observeRuntimeEvent } from "../sdk/runtime-state";
import { standaloneRequest as request } from "../sdk/workbench-request";

import { projectEvents, sharedEvents } from "./shared-events";

const workflowRef = "builtin-devdesk-workflow-smoke:1";
const standardRef = "builtin-devdesk-standard-maintenance:1";

function SmokeReading({ params }: { params: DomainRoute["params"] }) {
  const {
    smoke_project: projectId,
    smoke_instance: instanceId,
    execution_id,
    output_id,
  } = params;
  const material = params.detail === "documents";
  const scope = { project_id: projectId, owner_id: projectId };
  const target = { instance_id: instanceId, execution_id };
  const query = material ? { ...scope, output_id } : { ...scope, ...target };
  const state = useReading(
    request,
    material ? "query.workflow_materials" : "query.workflow_executions",
    query,
    Boolean(material ? output_id : execution_id),
  );
  const value = state.value;
  return (
    <article
      className="panel smoke-reading reading-body"
      aria-label={material ? "测试回执" : "执行记录"}
    >
      <ReadingLink
        detail="overview"
        projectId={projectId}
        ownerId={projectId}
        target={target}
      >
        返回流程步骤
      </ReadingLink>
      <ReadState {...state} />
      {!state.loading && !state.error && !value?.record && (
        <p role="alert">找不到对应的基础测试记录。</p>
      )}
      {value?.record &&
        (material ? (
          <>
            <h1>{displayText(workflowMaterialTitle(value.record))}</h1>
            <p>
              {displayText(value.record.step_name)} · 第{" "}
              {displayText(value.record.round)} 轮
            </p>
            <DeliveryOutput
              output={value.output}
              definitions={value.definitions}
            />
            <RawJsonLink
              source="material"
              params={query}
              title="原始测试回执"
            />
          </>
        ) : (
          <ExecutionConversation value={value} params={query} />
        ))}
    </article>
  );
}

export function CoreSmokeWorkflow({
  route,
  refresh,
  streamGeneration,
}: {
  route: DomainRoute;
  refresh: () => Promise<void>;
  streamGeneration: number;
}) {
  const attempt = useRef<string>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const projectId = route.params.smoke_project;
  const instanceId = route.params.smoke_instance;
  const reading =
    route.params.tab === "execution" && route.params.detail !== "overview";

  useEffect(() => {
    if (!projectId || !instanceId) return;
    const events = sharedEvents(projectEvents(projectId));
    events.onmessage = (event) => {
      try {
        observeRuntimeEvent(projectId, JSON.parse(event.data));
      } catch {
        // A malformed tail event does not invalidate the current workflow.
      }
    };
    return () => events.close();
  }, [projectId, instanceId, streamGeneration]);

  async function start() {
    if (busy) return;
    const commandId = (attempt.current ??= crypto.randomUUID());
    setBusy(true);
    setError("");
    try {
      const project = await request("project.create", {
        command_id: `smoke-project:${commandId}`,
        payload: { title: "DevDesk 基础测试" },
      });
      const instance = await request("workflow.start", {
        project_id: project.id,
        target: project.id,
        expected_revision: 1,
        command_id: `smoke-run:${commandId}`,
        payload: {
          workflow_ref: workflowRef,
          standard_ref: standardRef,
          orchestration: { mode: "rust" },
        },
      });
      attempt.current = null;
      route.replace({
        tab: "workflows",
        smoke_project: project.id,
        smoke_instance: instance.id,
        detail: null,
        instance_id: null,
        execution_id: null,
        output_id: null,
      });
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      {reading && <SmokeReading params={route.params} />}
      <div hidden={reading}>
        <section className="panel" aria-label="DevDesk 基础测试">
          <div className="setting-row">
            <div>
              <h2>DevDesk 基础测试</h2>
              <p>在独立测试项目中生成一份回执，由你核对并确认。</p>
              {error && <p role="alert">{error}</p>}
            </div>
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => void start()}
            >
              运行基础测试
            </ActionButton>
          </div>
        </section>
        {projectId && instanceId && (
          <WorkflowInstanceView
            key={instanceId}
            request={request}
            record={{ id: instanceId, data: {} }}
            projectId={projectId}
            ownerId={projectId}
            target={
              route.params.detail === "overview" ? route.params : undefined
            }
            refresh={refresh}
          />
        )}
      </div>
    </>
  );
}
