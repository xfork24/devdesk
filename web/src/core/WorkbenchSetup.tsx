import { useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { PlanningProgress } from "../kit/PlanningProgress";
import type { Request } from "../sdk/rpc-types";
import { KernelConnection } from "../kit/KernelConnection";
import {
  message,
  rpc,
  type Directory,
  type Lifecycle,
} from "./workbench-domain";

export function DatasetSetup({
  lifecycle,
  onLifecycle,
  opened,
}: {
  lifecycle?: Lifecycle;
  onLifecycle: (next?: Lifecycle) => void;
  opened: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const initializing = lifecycle?.status === "initializing";
  return (
    <section className="panel">
      <div className="panel-heading">
        <h2>打开数据集</h2>
      </div>
      <ActionForm
        className="actions setting-row"
        onSubmit={async (event) => {
          event.preventDefault();
          if (busy || initializing) return;
          const path = new FormData(event.currentTarget).get("path");
          setBusy(true);
          setError("");
          try {
            const capabilities = await fetch("/capabilities").then((response) =>
              response.json(),
            );
            onLifecycle(capabilities.lifecycle);
            if (capabilities.setup_required) {
              const response = await fetch("/setup", {
                method: "POST",
                headers: { "content-type": "application/json" },
                body: JSON.stringify({
                  path,
                  command_id: crypto.randomUUID(),
                  instance_id: capabilities.lifecycle?.instance_id,
                  expected_revision: capabilities.lifecycle?.revision,
                }),
              });
              const result = await response.json();
              if (result.lifecycle) onLifecycle(result.lifecycle);
              if (result.lifecycle?.status === "initializing") return;
              if (result.error) throw new Error(result.error);
            }
            await opened();
          } catch (failure) {
            setError(message(failure));
          } finally {
            setBusy(false);
          }
        }}
      >
        <label>
          数据目录
          <input
            name="path"
            defaultValue="./data"
            disabled={busy || initializing}
            required
          />
        </label>
        <ActionButton className="primary" disabled={busy || initializing}>
          初始化 / 打开数据集
        </ActionButton>
      </ActionForm>
      {(initializing || busy) && (
        <p role="status">正在打开数据集，完成后将自动进入工作台。</p>
      )}
      {error && <p role="alert">{error}</p>}
      <KernelConnection />
    </section>
  );
}

const planningRequest: Request = (method, params, options) =>
  rpc(method, params, options?.signal);

export function WorkflowLookup({ directory }: { directory: Directory }) {
  const [planning, setPlanning] = useState<{
    project: string;
    owner: string;
    id: string;
  }>();
  const [run, setRun] = useState({ project_id: "", execution_id: "" });
  const [selection, setSelection] = useState({ workflow: "", mode: "" });
  const [value, setValue] = useState<unknown>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(action: () => Promise<void>) {
    setError("");
    setBusy(true);
    try {
      await action();
    } catch (reason) {
      setError(message(reason));
    } finally {
      setBusy(false);
    }
  }

  const workflows =
    directory.sources?.filter((row) => row.type === "workflow") ?? [];
  const workflow = selection.workflow || workflows[0]?.id || "";
  const needsOwner = Object.values(directory.entity_types ?? {}).some(
    (type) => type.workflows?.[workflow],
  );
  const canUseAgent = directory.agent_workflows?.includes(workflow) ?? false;
  const mode =
    selection.mode ||
    (needsOwner
      ? ""
      : (directory.defaults?.orchestration?.mode ?? "agent-auto"));
  const autoAvailable =
    directory.orchestration_modes?.includes("agent-auto") ?? false;
  const blocked =
    !needsOwner &&
    ((mode === "agent-workflow" && !canUseAgent) ||
      (mode === "agent-auto" &&
        !directory.agent_auto_workflows?.includes(workflow)));
  return (
    <section className="panel">
      <h2>领域工作流</h2>
      {autoAvailable && (
        <details>
          <summary>按项目目标全自动规划</summary>
          <p>
            沿用项目中已授权的角色和规范。未指定工作流的项目可以直接生成文档交付计划。
          </p>
          <form
            className="actions"
            onSubmit={(event) => {
              event.preventDefault();
              const form = new FormData(event.currentTarget);
              const project = String(form.get("project") || "").trim();
              const user_request = String(form.get("goal") || "").trim();
              void submit(async () => {
                const params = {
                  project_id: project,
                  domain_epoch: directory.epoch,
                };
                const state = await rpc<{
                  active_project: { revision: number };
                }>("query.workspace", params);
                const result = await rpc<{ id: string }>("workflow.start", {
                  ...params,
                  target: project,
                  expected_revision: state.active_project.revision,
                  command_id: crypto.randomUUID(),
                  payload: {
                    user_request,
                    orchestration: { mode: "agent-auto" },
                  },
                });
                setRun({ project_id: project, execution_id: result.id });
                setPlanning({ owner: project, project, id: result.id });
                setValue(undefined);
              });
            }}
          >
            <label>
              所属项目 ID
              <input name="project" required />
            </label>
            <label>
              交付目标
              <textarea name="goal" required />
            </label>
            <ActionButton disabled={busy}>生成并执行计划</ActionButton>
          </form>
        </details>
      )}
      {planning && (
        <PlanningProgress
          key={planning.id}
          projectId={planning.project}
          ownerId={planning.owner}
          request={planningRequest}
          onAdmitted={() =>
            void submit(async () => {
              setValue(
                await rpc("query.workflow_instance", {
                  project_id: planning.project,
                  id: planning.id,
                  domain_epoch: directory.epoch,
                }),
              );
              setPlanning(undefined);
            })
          }
        />
      )}
      {workflows.length > 0 && (
        <form
          className="actions"
          onSubmit={(event) => {
            event.preventDefault();
            const owner = new FormData(event.currentTarget);
            void submit(async () => {
              const receipt = await rpc<typeof run & { planning?: boolean }>(
                "domain.workflow.start",
                {
                  ...(directory.active?.id
                    ? { domain_id: directory.active.id }
                    : {}),
                  epoch: directory.epoch,
                  workflow_ref: workflow,
                  ...(selection.mode && { mode }),
                  ...(mode === "agent-auto" &&
                    !needsOwner && { user_request: owner.get("goal") }),
                  command_id: crypto.randomUUID(),
                  ...(needsOwner && {
                    project_id: owner.get("owner_project"),
                    entity_id: owner.get("owner_entity"),
                    expected_revision: Number(owner.get("owner_revision")),
                  }),
                },
              );
              setRun({
                project_id: receipt.project_id,
                execution_id: receipt.execution_id,
              });
              setPlanning(
                (receipt.planning ?? mode === "agent-auto")
                  ? {
                      owner: needsOwner
                        ? String(owner.get("owner_entity"))
                        : receipt.project_id,
                      project: receipt.project_id,
                      id: receipt.execution_id,
                    }
                  : undefined,
              );
              setValue(undefined);
            });
          }}
        >
          <label>
            工作流
            <select
              name="workflow_ref"
              value={workflow}
              onChange={(event) =>
                setSelection({ ...selection, workflow: event.target.value })
              }
            >
              {workflows.map((row) => (
                <option key={row.id} value={row.id}>
                  {row.name}
                </option>
              ))}
            </select>
          </label>
          <label>
            调度方式
            <select
              value={mode}
              onChange={(event) =>
                setSelection({ ...selection, mode: event.target.value })
              }
            >
              {needsOwner && <option value="">沿用工作或项目配置</option>}
              <option value="rust">Rust</option>
              <option value="manual">人工</option>
              {(needsOwner || canUseAgent || mode === "agent-workflow") && (
                <option value="agent-workflow">工作流式 Agent 调度</option>
              )}
              {(autoAvailable || mode === "agent-auto") && (
                <option value="agent-auto">Agent 全自动调度</option>
              )}
            </select>
          </label>
          {needsOwner && (
            <>
              <label>
                归属项目 ID
                <input name="owner_project" required />
              </label>
              <label>
                归属对象 ID
                <input name="owner_entity" required />
              </label>
              <label>
                归属对象修订
                <input name="owner_revision" min="1" type="number" required />
              </label>
            </>
          )}
          {mode === "agent-auto" && !needsOwner && (
            <label>
              交付目标
              <textarea name="goal" required />
            </label>
          )}
          {blocked && (
            <p role="alert">
              该工作流缺少可用的编排 Agent
              或规划工具，请检查绑定或选择其他调度方式。
            </p>
          )}
          <button disabled={busy || blocked}>启动工作流</button>
        </form>
      )}
      <form
        className="actions"
        onSubmit={(event) => {
          event.preventDefault();
          void submit(async () =>
            setValue(
              await rpc("query.domain.workflow", {
                epoch: directory.epoch,
                ...run,
              }),
            ),
          );
        }}
      >
        <label>
          项目 ID
          <input
            name="project_id"
            required
            value={run.project_id}
            onChange={(event) =>
              setRun({ ...run, project_id: event.target.value })
            }
          />
        </label>
        <label>
          执行 ID
          <input
            name="execution_id"
            required
            value={run.execution_id}
            onChange={(event) =>
              setRun({ ...run, execution_id: event.target.value })
            }
          />
        </label>
        <button disabled={busy}>读取执行</button>
      </form>
      {error && <p role="alert">{error}</p>}
      {value !== undefined && (
        <pre aria-label="领域执行结果">{JSON.stringify(value, null, 2)}</pre>
      )}
    </section>
  );
}
