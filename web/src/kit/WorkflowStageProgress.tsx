import { useCallback, useRef, useState } from "react";
import { ArrowRight } from "lucide-react";
import { ActionButton } from "../sdk/ActionFeedback";
import { type Request, type Row } from "../sdk/rpc-types";
import { useRuntimeRefresh } from "./useRuntimeRefresh";

type Counts = {
  total: number;
  completed: number;
  skipped?: number;
  running: number;
  waiting: number;
  failed: number;
};
type Progress = {
  project_id: string;
  record: { id: string };
  counts: Counts;
  stages: { key: string; name: string; counts: Counts }[];
  next_stage_offset: number | null;
};

function stageStatus(counts: Counts) {
  if (counts.failed) return { key: "failed", label: "需要处理" };
  if (counts.running) return { key: "running", label: "执行中" };
  if (counts.waiting) return { key: "waiting_input", label: "等待处理" };
  if (counts.total && counts.completed + (counts.skipped || 0) === counts.total)
    return { key: "completed", label: "已完成" };
  return { key: "queued", label: "等待前置" };
}

export function WorkflowStageProgress({
  request,
  record,
  projectId,
  onStageSelect,
}: {
  request: Request;
  record: Row;
  projectId: string;
  onStageSelect: (key: string, stepCount: number) => void;
}) {
  const [data, setData] = useState<Progress>();
  const [error, setError] = useState("");
  const [offset, setOffset] = useState(0);
  const epoch = useRef(0);
  const invalidate = useCallback(() => {
    epoch.current += 1;
  }, []);
  const load = useCallback(async () => {
    const ticket = ++epoch.current;
    const result: Progress = await request("query.workflow_progress", {
      project_id: projectId,
      id: record.id,
      stage_offset: offset,
    });
    if (ticket === epoch.current) {
      setData(result);
      setError("");
    }
  }, [request, projectId, record, offset]);
  useRuntimeRefresh(load, projectId, record.id, {
    invalidate,
    onError: (value) => setError(String(value)),
  });
  const current =
    data?.project_id === projectId && data.record.id === record.id
      ? data
      : undefined;
  return (
    <section className="workflow-progress-summary" aria-label="阶段进度">
      <p role="status">
        {current
          ? `${current.counts.completed} / ${current.counts.total} 步骤已完成${current.counts.skipped ? ` · 跳过 ${current.counts.skipped}` : ""}`
          : "正在读取阶段进度…"}
      </p>
      <ol className="workflow-progress-stages" aria-label="执行阶段进度">
        {current?.stages.map((stage, index) => {
          const status = stageStatus(stage.counts);
          return (
            <li className="workflow-progress-stage" key={stage.key}>
              <button
                type="button"
                className={`workflow-stage-row workflow-stage-progress workflow-status-${status.key}`}
                aria-controls={`workflow-stage-${record.id}-${stage.key}`}
                aria-label={`跳转到阶段：${stage.name}`}
                onClick={() => onStageSelect(stage.key, stage.counts.total)}
              >
                <strong>{stage.name}</strong>
                <span>
                  {stage.counts.completed} / {stage.counts.total} {status.label}
                  {stage.counts.skipped
                    ? ` · 跳过 ${stage.counts.skipped}`
                    : ""}
                </span>
              </button>
              {index < current.stages.length - 1 && (
                <ArrowRight
                  className="workflow-stage-arrow"
                  aria-hidden="true"
                />
              )}
            </li>
          );
        })}
      </ol>
      {offset > 0 || current?.next_stage_offset != null ? (
        <div className="actions" aria-label="阶段分页">
          <ActionButton
            disabled={offset === 0}
            onClick={() => setOffset(Math.max(0, offset - 20))}
          >
            上一页阶段
          </ActionButton>
          <ActionButton
            disabled={current?.next_stage_offset == null}
            onClick={() => setOffset(current!.next_stage_offset!)}
          >
            下一页阶段
          </ActionButton>
        </div>
      ) : null}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
