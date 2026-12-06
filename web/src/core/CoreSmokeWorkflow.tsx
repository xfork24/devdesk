import { useEffect, useRef, useState } from "react";
import { WorkflowInstanceView } from "../kit/WorkflowInstanceView";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DomainRoute } from "../sdk/context";
import { observeRuntimeEvent } from "../sdk/runtime-state";
import { standaloneRequest as request } from "../sdk/workbench-request";

const workflowRef = "builtin-devdesk-workflow-smoke:1";
const standardRef = "builtin-devdesk-standard-maintenance:1";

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

  useEffect(() => {
    if (!projectId || !instanceId) return;
    const params = new URLSearchParams({ project_id: projectId, tail: "true" });
    const events = new EventSource(`/events?${params}`);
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
      route.replace({ smoke_project: project.id, smoke_instance: instance.id });
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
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
          refresh={refresh}
        />
      )}
    </>
  );
}
