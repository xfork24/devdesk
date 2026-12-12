import { ActionButton, type Request, type Row } from "@devdesk/web-sdk";
import { useCallback, useEffect, useState } from "react";
import {
  preflightReview,
  preflightWorkflow,
} from "./workflow/manager/delivery-review";

// Reuse this immutable repository owner across users, reloads and package
// activations. A different saved configuration must not inherit its overrides.
async function repositoryOwner(
  project: string,
  saved: string,
  revision: string,
) {
  const data = new TextEncoder().encode(
    JSON.stringify([preflightWorkflow, project, saved, revision]),
  );
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  const id = Array.from(hash.slice(0, 16), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return id.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, "$1-$2-$3-$4-$5");
}

export function ProjectTestPreflight({
  epoch,
  request,
  projectId,
  repository,
  saved,
  revision,
  disabled,
}: {
  epoch: number;
  request: Request;
  projectId: string;
  repository: string;
  saved: Row;
  revision: string;
  disabled: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [run, setRun] = useState<Row>();
  const [error, setError] = useState("");
  const tests = saved.data.test_configuration;
  const verifySelection = useCallback(async () => {
    const params = { project_id: projectId };
    const [selection, discovery] = await Promise.all([
      request(
        "query.project_configuration",
        { ...params, view: "selection" },
        { fresh: true },
      ),
      request("query.project_test_configuration", params, { fresh: true }),
    ]);
    if (
      selection.configuration?.id !== saved.id ||
      discovery.revision !== revision ||
      JSON.stringify(selection.configuration?.data.test_configuration) !==
        JSON.stringify(tests)
    )
      throw new Error("项目配置或仓库版本已变化，请刷新项目设置并重新预检。");
  }, [projectId, request, revision, saved.id, tests]);

  useEffect(() => {
    if (busy) return;
    let generation = 0;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      const ticket = ++generation;
      clearTimeout(timer);
      try {
        const owner_id = await repositoryOwner(projectId, saved.id, revision);
        const params = { project_id: projectId };
        const view = await request(
          "query.workflow_instance",
          { ...params, owner_id },
          { fresh: true },
        );
        const record = view.record;
        if (ticket !== generation) return;
        if (!record) {
          setRun(undefined);
          setMessage("");
          return;
        }
        if (
          record.data.owner_id !== owner_id ||
          record.data.workflow_ref !== preflightWorkflow
        )
          throw new Error("未找到当前预检的执行记录，请刷新。");
        const completed = record.data.status === "completed";
        const [bootstrap] = completed
          ? await Promise.all([
              request("query.ui_bootstrap", params, { fresh: true }),
              verifySelection(),
            ])
          : [];
        if (ticket !== generation) return;
        setRun(record);
        setMessage(
          preflightReview(
            view,
            tests,
            revision,
            bootstrap?.runtime_installations,
          ),
        );
        if (
          !completed &&
          record.data.status !== "cancelled" &&
          (record.data.cancel_requested ||
            (record.data.status !== "blocked" &&
              !record.data.steps.some(
                (step: Row) => step.failure || step.status === "failed",
              )))
        )
          timer = setTimeout(refresh, 2000);
      } catch (failure) {
        if (ticket === generation)
          setMessage(
            failure instanceof Error ? failure.message : String(failure),
          );
      }
    }
    void refresh();
    window.addEventListener("focus", refresh);
    return () => {
      generation++;
      clearTimeout(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [busy, projectId, request, revision, saved.id, tests, verifySelection]);

  const running = run && !["completed", "cancelled"].includes(run.data.status);
  async function execute() {
    setBusy(true);
    setError("");
    setMessage("");
    try {
      if (running) {
        await request("workflow.cancel", {
          project_id: projectId,
          target: run.id,
          expected_revision: run.revision,
          command_id: crypto.randomUUID(),
          payload: { reason: "用户结束项目回归预检" },
        });
        return;
      }
      await verifySelection();
      const entity_id = await repositoryOwner(projectId, saved.id, revision);
      const scope = { epoch, project_id: projectId, entity_id };
      if (!run)
        await request("domain.entity.put", {
          ...scope,
          command_id: "project-preflight:" + entity_id,
          expected_revision: 0,
          type_ref: "software-development.repository:1",
          data: { path: repository, revision },
        });
      await request("domain.workflow.start", {
        ...scope,
        command_id: crypto.randomUUID(),
        expected_revision: 1,
        workflow_ref: preflightWorkflow,
        mode: "rust",
        inputs: { test_configuration: tests },
      });
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <ActionButton
        type="button"
        disabled={disabled || busy || (run?.data.cancel_requested && running)}
        onClick={() => void execute()}
      >
        {running ? "结束本次预检" : "运行已保存配方预检"}
      </ActionButton>
      <p role="status">
        项目回归 · {revision.slice(0, 12)} ·{" "}
        {error ||
          message ||
          (busy
            ? "正在提交…"
            : "预检在断网容器执行，不能替代源分支或合入候选测试。")}
      </p>
    </>
  );
}
