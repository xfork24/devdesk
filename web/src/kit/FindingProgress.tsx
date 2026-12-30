import type { Request, Row } from "../sdk/rpc-types";
import { AgentWait } from "./AgentWait";
import { nextStep } from "./finding-state";
import {
  findingCategories,
  findingPlace,
  findingRelations,
  findingStatuses,
  progress,
  reason,
} from "./improvement-labels";
import { useReading } from "./reading-state";

type StageState = "done" | "current" | "stopped" | "todo";
const stateLabels: Record<StageState, string> = {
  done: "已完成",
  current: "进行中",
  stopped: "已停下",
  todo: "未开始",
};

interface Stage {
  name: string;
  by: string;
  detail?: string;
}

/** The request states before the source is changed, and those after it is delivered. */
const PROPOSING = ["pending", "proposing"];
const DELIVERED = ["using", "notifying", "finished"];

/** Where the repair of an accepted request stands, as an index into the stages. */
function repairStage(request?: Row): number {
  if (!request || PROPOSING.includes(request.status)) return 3;
  if (DELIVERED.includes(request.status)) return 5;
  if (request.status === "blocked" && !request.delivery_execution_id) return 3;
  return 4;
}

function position(data: Row, request?: Row): [number, StageState] {
  switch (data.status) {
    case "undiagnosed":
      return [1, "stopped"];
    case "classified":
      return [2, "current"];
    case "repairing":
      return [
        repairStage(request),
        request?.status === "blocked" ? "stopped" : "current",
      ];
    case "repair_blocked":
      return [repairStage(request), "stopped"];
    case "watching":
      return [6, "current"];
    case "closed":
      return data.repair?.deployed_at ? [7, "done"] : [2, "stopped"];
    default:
      return [1, "current"];
  }
}

const judge = (data: Row): string => {
  if (data.judged?.by === "rule") return "程序（错误码规则）";
  if (data.judged?.by === "operator") return "操作员";
  return "DevDesk 管家（只读诊断）";
};

/** Every stage of a repair from the source, who carries it out and where it stands now. */
export function RepairStages({
  request,
  projectId,
  data,
}: {
  request: Request;
  projectId: string;
  data: Row;
}) {
  const { repair } = data;
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: repair?.project_id, id: repair?.request_id },
    Boolean(repair?.request_id && repair.project_id),
    data.status,
  );
  // The name of the source project; without it the page still shows the identity.
  const sources = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "source_projects" },
    Boolean(repair?.project_id),
  );
  const named = Object.values(
    (sources.value || {}) as Record<string, Row>,
  ).find((entry) => entry?.project_id === repair?.project_id);
  const accepted: Row | undefined = read.value?.data;
  const source = ["platform", "process"].includes(data.category);
  // A finding that is put aside or not repaired in the source has no repair to follow.
  if (data.status === "ignored" || (data.judged && !source)) return null;
  const [at, state] = position(data, accepted);
  const steps: Stage[] = [
    { name: "登记", by: "程序", detail: `出现 ${data.count} 次` },
    {
      name: "归因分组",
      by: judge(data),
      detail: data.judged?.agent_ref || data.diagnosis_agent_ref,
    },
    {
      name: "确定源码项目",
      by: "程序",
      detail:
        (named ? `${named.title}（${named.repository}）` : undefined) ||
        repair?.project_id ||
        (nextStep(data) === "hand_over" ? "等您转交" : undefined),
    },
    {
      name: "提案立项",
      by: "DevDesk 管家（平台改进）",
      detail: accepted?.policy?.proposer_ref,
    },
    {
      name: "修改与独立评审",
      by: "源码项目的研发流程",
      detail: accepted?.delivery_execution_id,
    },
    { name: "反馈与上线", by: "DevDesk 管家、操作员", detail: repair?.version },
    {
      name: "观察是否复发",
      by: "程序",
      detail: repair?.deployed_at
        ? `之后正常 ${repair.clean || 0} 次`
        : undefined,
    },
  ];
  return (
    <section aria-label="修复进度">
      <h4>修复进度</h4>
      <ol className="finding-stages">
        {steps.map((step, index) => {
          const now: StageState =
            index < at ? "done" : index === at ? state : "todo";
          return (
            <li
              key={step.name}
              data-state={now}
              aria-current={index === at ? "step" : undefined}
            >
              <strong>{step.name}</strong> · {stateLabels[now]} · {step.by}
              {step.detail && now !== "todo" && (
                <span className="muted"> · {step.detail}</span>
              )}
            </li>
          );
        })}
      </ol>
      {accepted && data.status !== "closed" && (
        <p role="status">
          修复请求：{progress[accepted.status] || accepted.status}
          {accepted.reason_code &&
            ` · ${reason[accepted.reason_code] || accepted.reason_code}`}
        </p>
      )}
      <AgentWait wait={read.value?.wait} />
      {read.error && (
        <p className="muted">
          修复在项目 {repair?.project_id} 里进行，这个页面读不到它的进度。
          <a
            href={`/?${new URLSearchParams({ view: "operations", project_id: String(repair?.project_id), work_kind: "improvement" })}`}
            target="_top"
          >
            查看修复项目
          </a>
        </p>
      )}
    </section>
  );
}

/** The number people name a finding by; with somewhere to go it leads to the finding. */
export function FindingNumber({
  id,
  number,
  onOpen,
}: {
  id: string;
  number?: number;
  onOpen?: (id: string) => void;
}) {
  if (!number) return null;
  return onOpen ? (
    <button
      type="button"
      className="finding-number"
      aria-label={`打开问题 #${number}`}
      onClick={() => onOpen(id)}
    >
      #{number}
    </button>
  ) : (
    <span className="finding-number">#{number}</span>
  );
}

/** The numbers of the related findings, one line under the finding itself. */
export function RelatedNumbers({
  linked,
  onOpen,
}: {
  linked: Row[];
  onOpen?: (id: string) => void;
}) {
  const numbered = linked.filter(({ number }) => number);
  if (!numbered.length) return null;
  return (
    <p className="muted">
      关联问题：
      {numbered.map((row, index) => (
        <span key={row.finding_id}>
          {index > 0 && "、"}
          <FindingNumber
            id={row.finding_id}
            number={row.number}
            onOpen={onOpen}
          />{" "}
          {findingRelations[row.relation]}
        </span>
      ))}
    </p>
  );
}

/** The findings that belong together with this one, and why. */
export function LinkedFindings({
  data,
  linked,
  onOpen,
}: {
  data: Row;
  linked: Row[];
  onOpen?: (id: string) => void;
}) {
  return (
    <>
      {data.corrected && (
        <p role="status">
          原来的诊断已更正：{data.corrected.reason}
          。真正的原因由关联的问题处理，这一条不用再处理。
        </p>
      )}
      {linked.length > 0 && (
        <section aria-label="关联问题">
          <h4>关联问题（{linked.length}）</h4>
          <ul>
            {linked.map((row) => (
              <li key={row.finding_id}>
                <FindingNumber
                  id={row.finding_id}
                  number={row.number}
                  onOpen={onOpen}
                />{" "}
                <strong>{findingRelations[row.relation]}</strong> ·{" "}
                {row.cause || row.form || row.signal}
                <span className="muted">
                  {" "}
                  · {findingCategories[row.category] || "未归类"} ·{" "}
                  {findingPlace(row.place)} ·{" "}
                  {row.corrected
                    ? "诊断已更正，不需要处理"
                    : findingStatuses[row.status] || row.status}
                  {row.reason && ` · 依据：${row.reason}`}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}
