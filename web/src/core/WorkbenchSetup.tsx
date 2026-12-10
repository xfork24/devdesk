import { useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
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

export function WorkflowLookup({ directory }: { directory: Directory }) {
  const [run, setRun] = useState({ project_id: "", execution_id: "" });
  const [selection, setSelection] = useState({ workflow: "", mode: "rust" });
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
    canUseAgent || selection.mode !== "agent" ? selection.mode : "rust";
  return (
    <section className="panel">
      <h2>领域工作流</h2>
      {workflows.length > 0 && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const owner = new FormData(event.currentTarget);
            void submit(async () => {
              const receipt = await rpc<typeof run>("domain.workflow.start", {
                ...(directory.active?.id
                  ? { domain_id: directory.active.id }
                  : {}),
                epoch: directory.epoch,
                workflow_ref: workflow,
                mode,
                command_id: crypto.randomUUID(),
                ...(needsOwner && {
                  project_id: owner.get("owner_project"),
                  entity_id: owner.get("owner_entity"),
                  expected_revision: Number(owner.get("owner_revision")),
                }),
              });
              setRun(receipt);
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
              <option value="rust">Rust</option>
              <option value="manual">人工</option>
              {canUseAgent && <option value="agent">Agent</option>}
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
          <button disabled={busy}>启动工作流</button>
        </form>
      )}
      <form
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
